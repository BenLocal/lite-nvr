use super::{AtFlags, FileType, OwnedFd, Path, PathBuf, Report, Result, child, fs, visit};
use crate::{cleanup::CleanupConfig, record_merge::GATE};
use nvr_db::{
    config,
    record_merge_task::{self as tasks, Status},
    record_segment,
};
use std::{collections::HashMap, ffi::OsStr, path::Component};
use tokio_util::sync::CancellationToken;

const MISSING: &str = "record_missing_since";

pub(super) fn remove_empty(parent: &OwnedFd, name: &OsStr, report: &mut Report) -> Result<()> {
    match fs::unlinkat(parent, name, AtFlags::REMOVEDIR) {
        Ok(()) => report.directories += 1,
        Err(rustix::io::Errno::NOTEMPTY | rustix::io::Errno::EXIST | rustix::io::Errno::NOENT) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

// Keep the merge gate only while examining the merge subtree. A retry can reuse a task ID.
pub(super) fn clean_merges(
    root: &OwnedFd,
    conn: &turso::Connection,
    policy: &CleanupConfig,
    report: &mut Report,
    stop: &CancellationToken,
) -> Result<()> {
    if policy.orphan_merge_hours == 0 {
        return Ok(());
    }
    let fd = child(root, "record-merges".as_ref())?;
    let _gate = GATE.blocking_lock();
    let statuses = tokio::runtime::Handle::current().block_on(tasks::statuses(conn))?;
    let cutoff = chrono::Utc::now().timestamp() - i64::from(policy.orphan_merge_hours) * 3600;
    visit(&fd, |name, kind, _, modified| {
        anyhow::ensure!(!stop.is_cancelled(), "storage cleanup cancelled");
        if kind != FileType::Directory {
            return Ok(());
        }
        let Some(id) = name.to_str().filter(|id| uuid::Uuid::parse_str(id).is_ok()) else {
            return Ok(());
        };
        let state = statuses.get(id).copied();
        if state.is_some_and(Status::active) {
            return Ok(());
        }
        let result = (|| -> Result<()> {
            let dir = child(&fd, name)?;
            visit(&dir, |file, kind, _, mtime| {
                if kind != FileType::RegularFile
                    || (state == Some(Status::Completed) && file == "recording.mp4")
                {
                    return Ok(());
                }
                if policy.orphan_merge_hours == 0 || mtime > cutoff {
                    return Ok(());
                }
                match fs::unlinkat(&dir, file, AtFlags::empty()) {
                    Ok(()) => report.removed += 1,
                    Err(rustix::io::Errno::NOENT) => {}
                    Err(error) => return Err(error.into()),
                }
                Ok(())
            })?;
            if policy.remove_empty_dirs && state != Some(Status::Completed) && modified <= cutoff {
                remove_empty(&fd, name, report)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            report.errors += 1;
            log::warn!("merge folder {id}: {error:#}");
        }
        Ok(())
    })
}

// Never infer absence from a permission error, symlink, or an inaccessible volume.
fn absent(records: &OwnedFd, relative: &Path) -> Result<bool> {
    anyhow::ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "invalid recording path"
    );
    let mut dir = rustix::io::dup(records)?;
    let mut parts = relative.iter().peekable();
    while let Some(name) = parts.next() {
        match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => return Ok(true),
            Err(e) => return Err(e.into()),
            Ok(_) if parts.peek().is_none() => return Ok(false),
            Ok(_) => dir = child(&dir, name)?,
        }
    }
    Ok(false)
}

pub(super) async fn missing_indexes(
    root: &Path,
    fd: &OwnedFd,
    conn: &turso::Connection,
    unseen: &HashMap<PathBuf, String>,
    hours: u32,
    now: i64,
) -> Result<usize> {
    let previous = config::get_json::<HashMap<String, i64>>(MISSING, conn)
        .await?
        .unwrap_or_default();
    let records = child(fd, "records".as_ref())?;
    let base = root.join("records");
    let mut pending = HashMap::new();
    let mut due = Vec::new();
    if hours > 0 {
        for (path, id) in unseen {
            let Ok(relative) = path.strip_prefix(&base) else {
                continue;
            };
            if !absent(&records, relative)? {
                continue;
            }
            let since = previous.get(id).copied().unwrap_or(now);
            if now.saturating_sub(since) >= i64::from(hours) * 3600 {
                due.push(id.clone());
            }
            pending.insert(id.clone(), since);
        }
    }
    let mut deleted = Vec::new();
    if !due.is_empty() {
        let _gate = GATE.lock().await;
        let tasks = tasks::active(conn).await?;
        let protected = crate::cleanup::protection(&tasks);
        for seg in record_segment::list_by_ids(&due, conn).await? {
            let path = Path::new(&seg.file_path);
            if !protected(&seg)
                && unseen.get(path) == Some(&seg.id)
                && absent(&records, path.strip_prefix(&base)?)?
            {
                pending.remove(&seg.id);
                deleted.push(seg.id);
            }
        }
        record_segment::delete_ids(&deleted, conn).await?;
    }
    if pending != previous {
        config::set_json(MISSING, &pending, conn).await?;
    }
    Ok(deleted.len())
}
