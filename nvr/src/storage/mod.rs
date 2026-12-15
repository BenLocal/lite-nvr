//! Browse and clean a dedicated NVR root. All child operations are relative
//! to an open directory so a replaced symlink cannot redirect the walk.
mod maintenance;
mod media;
mod usage;
pub(crate) use usage::disk_space;

use anyhow::{Result, ensure};
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use serde::Serialize;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Serialize)]
pub struct Listing {
    root: Option<PathBuf>,
    host_root: Option<PathBuf>,
    cleanup: bool,
    usage: Option<usage::Usage>,
    last_run: Option<Report>,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Copy, Serialize, Default)]
struct Report {
    finished_at: i64,
    removed: usize,
    recovered: usize,
    directories: usize,
    stale_indexes: usize,
    errors: usize,
}
static LAST: Mutex<Option<Report>> = Mutex::new(None);

#[derive(Serialize)]
struct Entry {
    name: String,
    label: Option<String>,
    segment_id: Option<String>,
    merge_id: Option<String>,
    directory: bool,
    bytes: u64,
    modified: i64,
    managed: bool,
}

// Register new persistent file layouts here before writing them under the root.
fn managed(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    if path.parent() == Some(Path::new("")) {
        return matches!(
            name,
            "nvr.db" | "nvr.db-wal" | "nvr.db-shm" | "nvr.db-journal" | "nvr.log" | "nvr.log.prev"
        );
    }
    if path.starts_with("records") {
        // The archive copy precedes indexing. Historical TS files can also
        // survive an index restore.
        return path.components().count() >= 3 && name.ends_with(".ts");
    }
    if path.starts_with("www") {
        return name.ends_with(".ts") || name.ends_with(".m3u8") || name.ends_with(".m3u8.tmp");
    }
    if let Ok(relative) = path.strip_prefix("record-merges") {
        return relative.components().count() == 2
            && relative
                .parent()
                .and_then(Path::to_str)
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            && matches!(
                name,
                "recording.mp4" | "partial.mp4" | "ffmpeg.log" | "sources.ffconcat"
            );
    }
    false
}

fn flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn open_root(path: &Path) -> Result<OwnedFd> {
    let real = path.canonicalize()?;
    ensure!(
        real.parent().is_some() && !std::env::current_dir()?.starts_with(&real),
        "需要独立的存储目录"
    );
    let fd = fs::open(path, flags(), Mode::empty())?;
    // Require the media layout created at startup before browsing or sweeping.
    for name in ["records", "record-merges", "www"] {
        child(&fd, name.as_ref())?;
    }
    Ok(fd)
}

fn child(parent: &OwnedFd, name: &std::ffi::OsStr) -> Result<OwnedFd> {
    let fd = fs::openat(parent, name, flags(), Mode::empty())?;
    ensure!(
        fs::fstat(&fd)?.st_dev == fs::fstat(parent)?.st_dev,
        "不跨文件系统访问"
    );
    Ok(fd)
}

fn enabled() -> bool {
    crate::config::config().data_dir().is_some()
        && std::env::var("NVR_STORAGE_CLEANUP").as_deref() == Ok("1")
}

fn visit(
    fd: &OwnedFd,
    mut f: impl FnMut(&std::ffi::OsStr, FileType, u64, i64) -> Result<()>,
) -> Result<()> {
    for item in Dir::read_from(fd)? {
        let item = item?;
        let name = std::ffi::OsStr::from_bytes(item.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let stat = match fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(s) => s,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        f(
            name,
            FileType::from_raw_mode(stat.st_mode),
            stat.st_size.max(0) as u64,
            stat.st_mtime,
        )?;
    }
    Ok(())
}

pub async fn listing(path: String) -> Result<Listing> {
    let (path, mut listing) = tokio::task::spawn_blocking(move || {
        let path = PathBuf::from(path);
        list(&path).map(|listing| (path, listing))
    })
    .await??;
    let Some(root) = &listing.root else {
        return Ok(listing);
    };
    let conn = crate::db::app_db_conn()?;
    if path == Path::new("records") || path == Path::new("www/device") {
        let mut names: std::collections::HashMap<_, _> = nvr_db::device::list(&conn)
            .await?
            .into_iter()
            .map(|d| (d.id, d.name))
            .collect();
        for file in &mut listing.entries {
            file.label = names.remove(&file.name);
        }
    } else if path == Path::new("record-merges") {
        let mut tasks: std::collections::HashMap<_, _> = nvr_db::record_merge_task::list(&conn)
            .await?
            .into_iter()
            .map(|t| (t.id.clone(), t))
            .collect();
        for file in &mut listing.entries {
            if let Some(task) = tasks.remove(&file.name) {
                file.label = Some(task.file_name);
                if task.status == nvr_db::record_merge_task::Status::Completed {
                    file.merge_id = Some(task.id);
                }
            }
        }
    } else if path.starts_with("records") && listing.entries.iter().any(|e| !e.directory) {
        let folder = root.join(&path);
        let mut ids =
            nvr_db::record_segment::ids_in_folder(&folder.to_string_lossy(), &conn).await?;
        for file in &mut listing.entries {
            file.segment_id = ids.remove(folder.join(&file.name).to_string_lossy().as_ref());
        }
    }
    Ok(listing)
}

fn list(path: &Path) -> Result<Listing> {
    let root = crate::config::config().data_dir().map(Path::to_owned);
    let mut entries = Vec::new();
    let mut usage = None;
    if let Some(dir) = &root {
        let mut fd = open_root(dir)?;
        if path.as_os_str().is_empty() {
            usage = Some(usage::Usage::measure(dir, &fd)?);
        }
        for part in path.components() {
            let Component::Normal(name) = part else {
                anyhow::bail!("目录无效")
            };
            fd = child(&fd, name)?;
        }
        visit(&fd, |name, kind, bytes, modified| {
            let directory = kind == FileType::Directory;
            if directory || kind == FileType::RegularFile {
                entries.push(Entry {
                    name: name.to_string_lossy().into_owned(),
                    label: None,
                    segment_id: None,
                    merge_id: None,
                    directory,
                    bytes,
                    modified,
                    managed: directory || managed(&path.join(name)),
                });
            }
            Ok(())
        })?;
        entries.sort_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| b.modified.cmp(&a.modified))
                .then_with(|| a.name.cmp(&b.name))
        });
    }
    Ok(Listing {
        root,
        host_root: std::env::var_os("NVR_HOST_DATA_DIR").map(PathBuf::from),
        cleanup: enabled(),
        usage,
        last_run: *LAST.lock().unwrap(),
        entries,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Startup,
    HlsRecheck,
    Hourly,
}

impl Pass {
    fn next(self) -> Self {
        match self {
            Self::Startup => Self::HlsRecheck,
            Self::HlsRecheck | Self::Hourly => Self::Hourly,
        }
    }
}

fn sweep(
    fd: &OwnedFd,
    path: &Path,
    report: &mut Report,
    media: &mut media::Candidates,
    pass: Pass,
    stop: &CancellationToken,
) -> Result<()> {
    ensure!(
        path.components().count() < 64,
        "storage directory nesting too deep"
    );
    visit(fd, |name, kind, _, modified| {
        ensure!(!stop.is_cancelled(), "storage cleanup cancelled");
        let relative = path.join(name);
        let result = match kind {
            // Revisit pre-restart segments once their one-hour grace period has elapsed.
            FileType::Directory if pass == Pass::Hourly && relative == Path::new("www") => Ok(()),
            FileType::Directory
                if path == Path::new("record-merges")
                    && name
                        .to_str()
                        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok()) =>
            {
                Ok(())
            }
            FileType::Directory => child(fd, name).and_then(|dir| {
                sweep(&dir, &relative, report, media, pass, stop)?;
                let reserved = matches!(
                    relative.to_str(),
                    Some("records" | "www" | "www/device" | "record-merges")
                ) || path == Path::new("records")
                    || path == Path::new("www/device");
                if media.policy.remove_empty_dirs
                    && !reserved
                    && modified <= chrono::Utc::now().timestamp() - 3600
                {
                    maintenance::remove_empty(fd, name, report)?;
                }
                Ok(())
            }),
            FileType::RegularFile
                if managed(&relative)
                    || (pass == Pass::HlsRecheck && relative.starts_with("www")) =>
            {
                media.consider(&relative, modified);
                Ok(())
            }
            FileType::RegularFile => match fs::unlinkat(fd, name, AtFlags::empty()) {
                Ok(()) => {
                    report.removed += 1;
                    Ok(())
                }
                Err(rustix::io::Errno::NOENT) => Ok(()),
                Err(e) => Err(e.into()),
            },
            _ => Ok(()),
        };
        if let Err(e) = result {
            report.errors += 1;
            log::warn!("storage cleanup {}: {e:#}", relative.display());
        }
        Ok(())
    })
}

pub async fn worker(stop: CancellationToken) {
    let Some(root) = crate::config::config().data_dir().filter(|_| enabled()) else {
        return;
    };
    let mut pass = Pass::Startup;
    loop {
        if stop.is_cancelled() {
            return;
        }
        let cancel = stop.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<Report> {
            let mut report = Report::default();
            let fd = open_root(root)?;
            let conn = crate::db::app_db_conn()?;
            let indexed = tokio::runtime::Handle::current()
                .block_on(nvr_db::record_segment::indexed_paths(&conn))?;
            let mut media = media::Candidates::new(root, indexed);
            let runtime = tokio::runtime::Handle::current();
            media.policy = runtime.block_on(crate::cleanup::load_config())?;
            sweep(&fd, Path::new(""), &mut report, &mut media, pass, &cancel)?;
            if report.errors == 0 {
                match runtime.block_on(maintenance::missing_indexes(
                    root,
                    &fd,
                    &conn,
                    &media.unseen,
                    media.policy.missing_index_hours,
                    chrono::Utc::now().timestamp(),
                )) {
                    Ok(count) => report.stale_indexes = count,
                    Err(error) => {
                        report.errors += 1;
                        log::warn!("missing recording indexes: {error:#}");
                    }
                }
            }
            if let Err(error) =
                maintenance::clean_merges(&fd, &conn, &media.policy, &mut report, &cancel)
            {
                report.errors += 1;
                log::warn!("merge directory cleanup: {error:#}");
            }
            media.reconcile(&fd, &conn, &mut report, &cancel)?;
            report.finished_at = chrono::Utc::now().timestamp();
            Ok(report)
        })
        .await;
        pass = pass.next();
        match result {
            Ok(Ok(report)) => {
                log::info!(
                    "storage cleanup: removed {}, recovered {}, directories {}, stale indexes {}, errors {}",
                    report.removed,
                    report.recovered,
                    report.directories,
                    report.stale_indexes,
                    report.errors
                );
                *LAST.lock().unwrap() = Some(report);
            }
            other => {
                if stop.is_cancelled() {
                    return;
                }
                log::warn!("storage cleanup: {other:?}");
                *LAST.lock().unwrap() = Some(Report {
                    finished_at: chrono::Utc::now().timestamp(),
                    errors: 1,
                    ..Report::default()
                });
            }
        }
        tokio::select! {
            _=stop.cancelled()=>return,
            _=tokio::time::sleep(Duration::from_secs(3600))=>{}
        }
    }
}

// Automatic retention must not follow relocated database paths or directory symlinks.
pub(crate) fn archive_bytes(root: &Path, path: &Path, remove: bool) -> Result<Option<u64>> {
    let relative = path.strip_prefix(root)?;
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "invalid archive path"
    );
    let mut dir = fs::open(root, flags(), Mode::empty())?;
    let Some(name) = relative.file_name() else {
        anyhow::bail!("missing archive name")
    };
    for part in relative.parent().unwrap_or(Path::new("")) {
        match child(&dir, part) {
            Ok(fd) => dir = fd,
            Err(e) if e.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
    }
    let stat = match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
            && stat.st_dev == fs::fstat(&dir)?.st_dev,
        "not a local archive"
    );
    if remove {
        fs::unlinkat(&dir, name, AtFlags::empty())?;
    }
    Ok(Some(stat.st_size.max(0) as u64))
}

#[cfg(test)]
#[path = "storage_test.rs"]
mod storage_test;
