//! Single-consumer persistent queue. All transitions and source removal share
//! the gate. Probing and remuxing run outside it.
mod remux;
use crate::db::app_db_conn;
use anyhow::{Context, Result, ensure};
use nvr_db::{
    record_merge_task::{self as db, Status, Task, TimeRange},
    record_segment::{self, RecordSegment},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tokio::{
    fs,
    sync::{Mutex, Notify},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) struct Active {
    id: String,
    cancel: CancellationToken,
    progress: Arc<AtomicU8>,
}
pub(crate) static GATE: Mutex<Option<Active>> = Mutex::const_new(None);
static WAKE: Notify = Notify::const_new();

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn directory(task: &Task) -> Result<PathBuf> {
    let root = crate::config::config().merge_dir();
    Ok(root.join(Uuid::parse_str(&task.id)?.to_string()))
}

async fn clear(task: &Task) -> Result<()> {
    match fs::remove_dir_all(directory(task)?).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn filename(input: &str) -> Result<String> {
    let name = input.trim();
    ensure!(
        !name.is_empty()
            && name.len() <= 240
            && !name.contains(['/', '\\'])
            && !name.chars().any(char::is_control),
        "文件名为空、过长或含非法字符"
    );
    if name.to_ascii_lowercase().ends_with(".mp4") {
        ensure!(name.len() > 4, "请输入文件名");
        Ok(name.to_owned())
    } else {
        Ok(format!("{name}.mp4"))
    }
}

// ZLM may start several TS files in the same wall-clock second.
fn source_key(record: &RecordSegment) -> (u64, Option<u64>, chrono::DateTime<chrono::Utc>, &str) {
    let sequence = record
        .file_name
        .strip_suffix(".ts")
        .and_then(|stem| stem.rsplit_once('_'))
        .and_then(|(_, suffix)| suffix.parse().ok());
    (record.start_time, sequence, record.create_time, &record.id)
}

async fn sources(
    conn: &turso::Connection,
    device: &str,
    ids: &[String],
) -> Result<Vec<RecordSegment>> {
    ensure!(!ids.is_empty(), "所选时段没有录像");
    let mut records = record_segment::list_by_ids(ids, conn).await?;
    ensure!(records.len() == ids.len(), "录像片段重复或已删除");
    records.sort_by(|a, b| source_key(a).cmp(&source_key(b)));
    for r in &records {
        ensure!(r.stream == device, "只能合并同一设备的片段");
        ensure!(
            fs::metadata(&r.file_path)
                .await
                .is_ok_and(|m| m.is_file() && m.len() > 0),
            "录像文件缺失或为空"
        );
    }
    Ok(records)
}

pub enum Selection {
    Segments(Vec<String>),
    Range { start: i64, end: i64 },
}

pub async fn create(device_id: String, selection: Selection, input: String) -> Result<Task> {
    let file_name = filename(&input)?;
    let _guard = GATE.lock().await;
    let conn = app_db_conn()?;
    let device_name = nvr_db::device::get(&device_id, &conn)
        .await?
        .context("设备不存在")?
        .name;
    let (records, time_range) = match selection {
        Selection::Segments(ids) => {
            ensure!(ids.len() >= 2, "请至少选择两个录像片段");
            (sources(&conn, &device_id, &ids).await?, None)
        }
        Selection::Range { start, end } => {
            ensure!(start >= 0 && end > start, "结束时间必须晚于开始时间");
            (Vec::new(), Some(TimeRange { start, end }))
        }
    };
    let task = Task {
        id: Uuid::new_v4().to_string(),
        device_id,
        device_name,
        time_range,
        duration: records.iter().map(|s| f64::from(s.duration)).sum(),
        segment_ids: records.into_iter().map(|s| s.id).collect(),
        file_name,
        file_size: 0,
        progress: 0,
        status: Status::Pending,
        error_message: None,
        created_at: now(),
        started_at: None,
        finished_at: None,
        expires_at: None,
        download_url: None,
    };
    db::save(&conn, &task).await?;
    WAKE.notify_one();
    Ok(task)
}

pub async fn rename(id: &str, input: String) -> Result<Task> {
    let file_name = filename(&input)?;
    let guard = GATE.lock().await;
    let conn = app_db_conn()?;
    let mut task = db::get(&conn, id).await?;
    task.file_name = file_name;
    db::save(&conn, &task).await?;
    show_progress(&mut task, &guard);
    Ok(task)
}

fn show_progress(task: &mut Task, active: &Option<Active>) {
    if let Some(a) = active
        && a.id == task.id
    {
        task.progress = a.progress.load(Ordering::Relaxed);
    }
}

pub async fn list() -> Result<Vec<Task>> {
    let mut tasks = db::list(&app_db_conn()?).await?;
    let guard = GATE.lock().await;
    for t in &mut tasks {
        show_progress(t, &guard);
    }
    Ok(tasks)
}

pub async fn get(id: &str) -> Result<Task> {
    let mut task = db::get(&app_db_conn()?, id).await?;
    show_progress(&mut task, &*GATE.lock().await);
    Ok(task)
}

pub async fn retry(id: &str) -> Result<Task> {
    let _guard = GATE.lock().await;
    let conn = app_db_conn()?;
    let mut t = db::get(&conn, id).await?;
    ensure!(
        matches!(t.status, Status::Failed | Status::Cancelled),
        "当前任务无法重试"
    );
    if t.time_range.is_some() {
        t.segment_ids.clear();
        t.duration = 0.;
    } else {
        sources(&conn, &t.device_id, &t.segment_ids).await?;
    }
    t.status = Status::Pending;
    t.started_at = None;
    t.finished_at = None;
    t.error_message = None;
    t.progress = 0;
    db::save(&conn, &t).await?;
    WAKE.notify_one();
    Ok(t)
}

pub async fn cancel(id: &str) -> Result<()> {
    let guard = GATE.lock().await;
    let conn = app_db_conn()?;
    let mut task = db::get(&conn, id).await?;
    ensure!(task.status.active(), "任务已结束");
    if let Some(active) = guard.as_ref()
        && active.id == id
    {
        active.cancel.cancel();
    } else {
        clear(&task).await?;
        task.status = Status::Cancelled;
        task.finished_at = Some(now());
        db::save(&conn, &task).await?;
    }
    Ok(())
}

pub async fn delete(id: &str) -> Result<()> {
    let _guard = GATE.lock().await;
    let conn = app_db_conn()?;
    let task = db::get(&conn, id).await?;
    ensure!(!task.status.active(), "请先取消合并任务");
    clear(&task).await?;
    db::delete(&conn, id).await
}

pub async fn download(id: &str) -> Result<(fs::File, String)> {
    let _guard = GATE.lock().await;
    let task = db::get(&app_db_conn()?, id).await?;
    ensure!(
        task.status == Status::Completed && task.expires_at.is_some_and(|at| at > now()),
        "文件未生成或已过期"
    );
    let file = fs::File::open(directory(&task)?.join("recording.mp4"))
        .await
        .context("合并文件不存在")?;
    Ok((file, task.file_name))
}

async fn expire() -> Result<()> {
    let _guard = GATE.lock().await;
    let conn = app_db_conn()?;
    for item in db::due(&conn, now()).await? {
        let mut task = match item {
            Ok(task) => task,
            Err(error) => {
                log::warn!("merge expiry: {error:#}");
                continue;
            }
        };
        let result = async {
            clear(&task).await?;
            task.status = Status::Expired;
            task.download_url = None;
            db::save(&conn, &task).await
        }
        .await;
        if let Err(error) = result {
            log::warn!("merge expiry {}: {error:#}", task.id);
        }
    }
    Ok(())
}

// The final TS file is indexed only after it closes. Allow two 60s
// segment intervals before exporting an incomplete range or reporting a gap.
const ARCHIVE_GRACE: i64 = 120;

async fn run_next(stop: &CancellationToken) -> Result<bool> {
    let cancel = CancellationToken::new();
    let progress = Arc::new(AtomicU8::new(0));
    let task = {
        let mut guard = GATE.lock().await;
        let conn = app_db_conn()?;
        // Running rows left over from a previous process restart from scratch.
        let current = now();
        let Some(mut task) = db::next(&conn, current, current - ARCHIVE_GRACE).await? else {
            return Ok(false);
        };
        // Once claimed, keep the same sources across shutdown and restart.
        if task.segment_ids.is_empty()
            && let Some(range) = task.time_range
        {
            let ids =
                record_segment::overlapping_ids(&task.device_id, range.start, range.end, &conn)
                    .await?;
            let candidates = record_segment::list_by_ids(&ids, &conn).await?;
            let mut records = Vec::with_capacity(candidates.len());
            for record in candidates {
                if fs::metadata(&record.file_path)
                    .await
                    .is_ok_and(|m| m.is_file() && m.len() > 0)
                {
                    records.push(record);
                } else {
                    log::warn!(
                        "merge {}: skipping missing or empty segment {} ({})",
                        task.id,
                        record.id,
                        record.file_path
                    );
                }
            }
            let tail_ready = records
                .iter()
                .any(|r| r.start_time as f64 + f64::from(r.duration) >= range.end as f64);
            if !tail_ready && current - range.end < ARCHIVE_GRACE {
                let transitioned = task.status != Status::Waiting;
                if transitioned {
                    task.status = Status::Waiting;
                    db::save(&conn, &task).await?;
                }
                return Ok(transitioned);
            }
            if records.is_empty() {
                task.status = Status::Failed;
                task.error_message = Some("所选时段没有录像，录像入库后可重试".into());
                task.finished_at = Some(current);
                db::save(&conn, &task).await?;
                return Ok(true);
            }
            records.sort_by(|a, b| source_key(a).cmp(&source_key(b)));
            task.duration = records.iter().map(|r| f64::from(r.duration)).sum();
            task.segment_ids = records.into_iter().map(|r| r.id).collect();
        }
        task.status = Status::Running;
        task.started_at = Some(now());
        db::save(&conn, &task).await?;
        *guard = Some(Active {
            id: task.id.clone(),
            cancel: cancel.clone(),
            progress: progress.clone(),
        });
        task
    };
    let result = async {
        clear(&task).await?;
        let records = sources(&app_db_conn()?, &task.device_id, &task.segment_ids).await?;
        remux::run(directory(&task)?, records, progress, stop, &cancel).await
    }
    .await;
    let mut guard = GATE.lock().await;
    *guard = None;
    // A user may have renamed the download while FFmpeg was running.
    let conn = app_db_conn()?;
    let mut task = db::get(&conn, &task.id).await?;
    task.finished_at = Some(now());
    if cancel.is_cancelled() {
        task.status = Status::Cancelled;
    } else if stop.is_cancelled() {
        task.status = Status::Pending;
        task.started_at = None;
        task.finished_at = None;
    } else {
        match result {
            Ok((bytes, duration)) => {
                let hours = std::env::var("NVR_MERGE_TTL_HOURS")
                    .ok()
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or(24);
                task.status = Status::Completed;
                task.file_size = bytes;
                task.duration = duration;
                task.progress = 100;
                task.expires_at = Some(now() + i64::from(hours) * 3600);
                task.download_url = Some(format!("/api/playback/merge/tasks/{}/download", task.id));
            }
            Err(e) => {
                log::warn!("merge {} failed: {e:#}", task.id);
                task.status = Status::Failed;
                task.error_message = Some(e.to_string());
            }
        }
    }
    if task.status != Status::Completed
        && let Err(e) = clear(&task).await
    {
        log::warn!("merge {} temporary file cleanup: {e:#}", task.id);
    }
    db::save(&conn, &task).await?;
    Ok(true)
}

pub fn spawn_worker(stop: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let cleanup = async {
            let mut expiry = tokio::time::interval(Duration::from_secs(30));
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = expiry.tick() => {
                        if let Err(e) = expire().await {
                            log::warn!("merge expiry: {e:#}");
                        }
                    }
                }
            }
        };
        let queue = async {
            while !stop.is_cancelled() {
                match run_next(&stop).await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(e) => log::warn!("merge worker: {e:#}"),
                }
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = WAKE.notified() => {},
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {},
                }
            }
        };
        tokio::join!(cleanup, queue);
    })
}
