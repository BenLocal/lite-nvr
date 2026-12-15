//! Periodic record-segment retention cleanup. The policy lives in the KV config
//! (`record_cleanup`, editable from the dashboard Settings page) and is applied
//! by a background worker. Check the free-space reserve every minute and
//! apply age and size limits on the configured retention schedule.

use std::{path::Path, time::Duration};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use nvr_db::record_segment::{self, RecordSegment};

use crate::db::app_db_conn;

/// KV config key for the retention policy.
const CLEANUP_KEY: &str = "record_cleanup";
/// Delay before the first pass so startup isn't contended.
const STARTUP_DELAY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanupConfig {
    /// Master switch; when false the worker does nothing.
    pub enabled: bool,
    /// Delete segments older than this many days. 0 disables the age rule.
    pub max_age_days: u32,
    /// Keep the total recording size under this many GiB, pruning the oldest
    /// segments first. 0 disables the size rule.
    pub max_total_gb: u32,
    pub min_free_gb: u32,
    pub orphan_merge_hours: u32,
    pub missing_index_hours: u32,
    pub remove_empty_dirs: bool,
    /// How often the worker runs, in minutes (clamped to >= 1).
    pub interval_minutes: u32,
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_age_days: 0,
            max_total_gb: 0,
            interval_minutes: 60,
            min_free_gb: 10,
            orphan_merge_hours: 24,
            missing_index_hours: 24,
            remove_empty_dirs: true,
        }
    }
}

impl CleanupConfig {
    /// Normalize user input (clamp the run interval to a sane minimum).
    pub fn sanitized(mut self) -> Self {
        self.interval_minutes = self.interval_minutes.max(1);
        self
    }
}

pub async fn load_config() -> Result<CleanupConfig> {
    let conn = app_db_conn()?;
    Ok(
        nvr_db::config::get_json::<CleanupConfig>(CLEANUP_KEY, &conn)
            .await?
            .unwrap_or_default(),
    )
}

pub async fn save_config(cfg: &CleanupConfig) -> Result<()> {
    let conn = app_db_conn()?;
    nvr_db::config::set_json(CLEANUP_KEY, cfg, &conn).await
}

/// Spawn the retention worker; it runs until `cancel` fires. The cadence is read
/// from the config each cycle so changes take effect without a restart.
pub fn spawn_worker(cancel: CancellationToken) {
    tokio::spawn(async move {
        log::info!("record cleanup: worker started");
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(STARTUP_DELAY) => {}
        }
        let mut next_retention = tokio::time::Instant::now();
        loop {
            let now = tokio::time::Instant::now();
            match load_config().await {
                Ok(cfg) => {
                    let scheduled = now >= next_retention;
                    if scheduled {
                        next_retention =
                            now + Duration::from_secs(u64::from(cfg.interval_minutes.max(1)) * 60);
                    }
                    if cfg.enabled
                        && (scheduled || cfg.min_free_gb > 0)
                        && let Err(e) = run_once(&cfg, scheduled).await
                    {
                        log::warn!("record cleanup: pass failed: {e:#}");
                    }
                }
                Err(e) => log::warn!("record cleanup: config unavailable: {e:#}"),
            }
            tokio::select! {
                _ = cancel.cancelled() => {
                    log::info!("record cleanup: worker stopped");
                    return;
                }
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
            }
        }
    });
}

const GIB: u64 = 1 << 30;

fn space_deficit(reserve: u64, available: u64, capacity: u64) -> Result<u64> {
    anyhow::ensure!(
        reserve == 0 || reserve < capacity,
        "free-space reserve exceeds filesystem capacity"
    );
    Ok(reserve.saturating_sub(available))
}

async fn run_once(cfg: &CleanupConfig, scheduled: bool) -> Result<()> {
    let root = crate::config::config().record_dir();
    let conn = app_db_conn()?;
    let mut removed = 0usize;
    let mut freed: u64 = 0;

    // 1) Age rule: drop everything older than the cutoff.
    if scheduled && cfg.max_age_days > 0 {
        let mut expired = record_segment::list_older_than_days(cfg.max_age_days, &conn).await?;
        expired.retain(|s| Path::new(&s.file_path).starts_with(&root));
        let result = remove_checked(&expired, &conn, None, Some(&root)).await?;
        freed = freed.saturating_add(result.freed);
        removed += result.removed;
    }

    let deficit = if cfg.min_free_gb > 0 {
        let disk = crate::storage::disk_space(&root)?;
        match space_deficit(
            u64::from(cfg.min_free_gb) * GIB,
            disk.available,
            disk.capacity,
        ) {
            Ok(bytes) => bytes,
            Err(error) => {
                if scheduled {
                    log::warn!("record cleanup: {error}");
                }
                0
            }
        }
    } else {
        0
    };
    let cap = if scheduled {
        u64::from(cfg.max_total_gb) * GIB
    } else {
        0
    };
    if deficit > 0 || (cap > 0 && record_segment::total_size(&conn).await? > cap) {
        let mut segments = record_segment::list(&conn).await?;
        segments.reverse();
        let result = prune_for_space(segments, &root, &conn, cap, deficit).await?;
        if result.freed < deficit {
            log::warn!("record cleanup: insufficient eligible recordings for free-space reserve");
        }
        freed = freed.saturating_add(result.freed);
        removed += result.removed;
    }

    if removed > 0 {
        log::info!(
            "record cleanup: removed {removed} segment(s), freed ~{} MiB",
            freed / (1024 * 1024)
        );
    }
    Ok(())
}

// Count only existing archives on this volume. Missing rows must not cause extra deletions.
async fn prune_for_space(
    mut segments: Vec<RecordSegment>,
    root: &Path,
    conn: &turso::Connection,
    cap: u64,
    deficit: u64,
) -> Result<RemovalSummary> {
    let base = root.to_owned();
    let (segments, total) = tokio::task::spawn_blocking(move || {
        let mut total = 0u64;
        segments.retain(|seg| {
            let path = Path::new(&seg.file_path);
            let Ok(Some(bytes)) = crate::storage::archive_bytes(&base, path, false) else {
                return false;
            };
            total = total.saturating_add(bytes);
            true
        });
        (segments, total)
    })
    .await?;
    let excess = if cap == 0 {
        0
    } else {
        total.saturating_sub(cap)
    };
    remove_checked(&segments, conn, Some(deficit.max(excess)), Some(root)).await
}

pub(crate) struct RemovalSummary {
    pub removed: usize,
    pub freed: u64,
    pub failed: usize,
}

pub(crate) fn protection(
    tasks: &[nvr_db::record_merge_task::Task],
) -> impl Fn(&RecordSegment) -> bool + '_ {
    let protected: std::collections::HashSet<_> = tasks
        .iter()
        .flat_map(|task| task.segment_ids.iter())
        .collect();
    move |seg| {
        protected.contains(&seg.id)
            || tasks.iter().any(|task| {
                task.segment_ids.is_empty()
                    && task.device_id == seg.stream
                    && task.time_range.is_some_and(|range| {
                        seg.start_time < range.end as u64
                            && seg.start_time as f64 + f64::from(seg.duration) > range.start as f64
                    })
            })
    }
}

/// Automatic cleanup leaves missing rows for the delayed index check.
pub(crate) async fn remove_checked(
    segments: &[RecordSegment],
    conn: &turso::Connection,
    bytes_to_free: Option<u64>,
    auto_root: Option<&Path>,
) -> Result<RemovalSummary> {
    let _guard = crate::record_merge::GATE.lock().await;
    let tasks = nvr_db::record_merge_task::active(conn).await?;
    let in_use = protection(&tasks);
    anyhow::ensure!(
        auto_root.is_some() || !segments.iter().any(&in_use),
        "所选录像正在等待合并或合并中，请先取消任务"
    );
    let mut ids = Vec::new();
    let mut freed: u64 = 0;
    let mut failed = 0;
    for seg in segments {
        if bytes_to_free.is_some_and(|limit| freed >= limit) {
            break;
        }
        if in_use(seg) {
            continue;
        }
        match remove_file(seg, auto_root).await {
            Ok(None) => {
                if auto_root.is_none() {
                    ids.push(seg.id.clone());
                }
            }
            Ok(Some(bytes)) => {
                ids.push(seg.id.clone());
                freed = freed.saturating_add(bytes);
            }
            Err(error) => {
                failed += 1;
                log::warn!("record delete '{}' failed: {error:#}", seg.id);
            }
        }
    }
    record_segment::delete_ids(&ids, conn).await?;
    Ok(RemovalSummary {
        removed: ids.len(),
        freed,
        failed,
    })
}

async fn remove_file(segment: &RecordSegment, auto_root: Option<&Path>) -> Result<Option<u64>> {
    let path = &segment.file_path;
    if let Some(root) = auto_root {
        let root = root.to_owned();
        let path = path.clone();
        return tokio::task::spawn_blocking(move || {
            crate::storage::archive_bytes(&root, Path::new(&path), true)
        })
        .await?;
    }
    use anyhow::Context;
    if path.is_empty() {
        anyhow::bail!("record segment has no file path");
    }
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(Some(segment.file_size as u64)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("delete recording file '{path}'")),
    }
}

#[cfg(test)]
#[path = "cleanup_test.rs"]
mod cleanup_test;
