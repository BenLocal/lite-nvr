use super::{Report, child, visit};
use anyhow::{Context, Result, ensure};
use nvr_db::record_segment;
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::{
    collections::{HashMap, HashSet},
    fs::{File, Metadata},
    io::Read,
    os::fd::{AsRawFd, OwnedFd},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

// ZLM writes one-minute segments. Leave a full hour for slow clients and indexing.
const GRACE: i64 = 3600;

#[derive(Default)]
pub(super) struct Candidates {
    indexed: HashSet<PathBuf>,
    pub(super) unseen: HashMap<PathBuf, String>,
    pub(super) policy: crate::cleanup::CleanupConfig,
    archives: Vec<PathBuf>,
    cache: Vec<PathBuf>,
    root: PathBuf,
}

impl Candidates {
    pub fn new(root: &Path, unseen: HashMap<PathBuf, String>) -> Self {
        Self {
            root: root.to_owned(),
            unseen,
            ..Default::default()
        }
    }

    pub fn consider(&mut self, path: &Path, modified: i64) {
        if path.starts_with("records")
            && let Some((absolute, _)) = self.unseen.remove_entry(&self.root.join(path))
        {
            self.indexed.insert(absolute);
            return;
        }
        if path.extension().is_none_or(|ext| ext != "ts")
            || modified > chrono::Utc::now().timestamp() - GRACE
        {
            return;
        }
        if let Ok(relative) = path.strip_prefix("www/device") {
            if relative.components().count() == 4 {
                self.cache.push(relative.to_owned());
            }
        } else if path.starts_with("records") && path.components().count() == 5 {
            self.archives.push(path.to_owned());
        }
    }

    // Run on the storage worker's blocking thread. Only database writes need Tokio.
    pub fn reconcile(
        mut self,
        root: &OwnedFd,
        conn: &turso::Connection,
        report: &mut Report,
        stop: &CancellationToken,
    ) -> Result<()> {
        for path in self.archives {
            ensure!(!stop.is_cancelled(), "storage cleanup cancelled");
            let absolute = self.root.join(&path);
            let result = recover(root, &path, &absolute).and_then(|(record, stat)| {
                tokio::runtime::Handle::current().block_on(async {
                    let _guard = crate::record_merge::GATE.lock().await;
                    let current = absolute.symlink_metadata()?;
                    ensure!(unchanged(&current, &stat), "archive changed while probing");
                    record_segment::upsert(&record, conn).await
                })
            });
            match result {
                Ok(()) => {
                    self.indexed.insert(absolute);
                    report.recovered += 1;
                }
                Err(e) => {
                    report.errors += 1;
                    log::warn!("keeping unindexed recording {}: {e:#}", path.display());
                }
            }
        }
        for path in self.cache {
            ensure!(!stop.is_cancelled(), "storage cleanup cancelled");
            if !self
                .indexed
                .contains(&self.root.join("records").join(&path))
            {
                continue;
            }
            match prune(root, &path) {
                Ok(true) => report.removed += 1,
                Ok(false) => {}
                Err(e)
                    if e.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => {
                }
                Err(e) => {
                    report.errors += 1;
                    log::warn!("keeping HLS segment {}: {e:#}", path.display());
                }
            }
        }
        Ok(())
    }
}

fn directory(root: &OwnedFd, path: &Path) -> Result<OwnedFd> {
    let mut fd = rustix::io::dup(root)?;
    for part in path {
        fd = child(&fd, part)?;
    }
    Ok(fd)
}

fn regular(dir: &OwnedFd, name: &std::ffi::OsStr) -> Result<File> {
    let fd = fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && fs::fstat(&file)?.st_dev == fs::fstat(dir)?.st_dev,
        "expected local file"
    );
    Ok(file)
}

fn unchanged(current: &Metadata, original: &Metadata) -> bool {
    current.dev() == original.dev()
        && current.ino() == original.ino()
        && current.len() == original.len()
        && current.mtime() == original.mtime()
        && current.mtime_nsec() == original.mtime_nsec()
}

fn recover(
    root: &OwnedFd,
    path: &Path,
    absolute: &Path,
) -> Result<(record_segment::RecordSegment, Metadata)> {
    let mut parts = path.strip_prefix("records")?.iter();
    let stream = parts
        .next()
        .and_then(|s| s.to_str())
        .context("invalid device")?;
    let name = parts.as_path().to_str().context("invalid filename")?;
    let (stamp, sequence) = name
        .strip_suffix(".ts")
        .and_then(|v| v.rsplit_once('_'))
        .context("unexpected segment name")?;
    sequence.parse::<u64>()?;
    let start = chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d/%H/%M-%S")?
        .and_local_timezone(chrono::Local)
        .single()
        .context("ambiguous recording time")?;
    let dir = directory(root, path.parent().context("missing parent")?)?;
    let file = regular(&dir, path.file_name().context("missing filename")?)?;
    let stat = file.metadata()?;
    ensure!(
        stat.len() > 0
            && stat.len() % 188 == 0
            && stat.mtime() <= chrono::Utc::now().timestamp() - GRACE,
        "incomplete or recent TS"
    );
    let prefix = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    let meta = ffmpeg_bus::metadata::probe(&format!("{prefix}/{}", file.as_raw_fd()))?;
    let duration = meta
        .format
        .duration_sec
        .context("unknown segment duration")? as f32;
    ensure!(
        meta.format.format_name == "mpegts"
            && duration.is_finite()
            && duration > 0.0
            && meta
                .streams
                .iter()
                .any(|s| matches!(s.codec_type.as_str(), "video" | "audio")),
        "invalid transport stream"
    );
    let size = usize::try_from(stat.len())?;
    let info = rszlm::obj::RecordInfoSnapshot {
        start_time: start.timestamp().try_into()?,
        duration,
        file_size: size,
        file_name: name.into(),
        file_path: String::new(),
        folder: String::new(),
        app: "device".into(),
        stream: stream.into(),
        vhost: "__defaultVhost__".into(),
        url: String::new(),
    };
    let mut record = crate::zlm::server::archive_segment(info, absolute, size, &meta);
    record.create_time =
        chrono::DateTime::from_timestamp(stat.mtime(), 0).context("invalid archive time")?;
    Ok((record, stat))
}

fn prune(root: &OwnedFd, relative: &Path) -> Result<bool> {
    let parent = relative.parent().context("missing parent")?;
    let name = relative
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid filename")?;
    let cache = directory(root, &Path::new("www/device").join(parent))?;
    let archives = directory(root, &Path::new("records").join(parent))?;
    let mut live = regular(&cache, name.as_ref())?;
    let mut copy = regular(&archives, name.as_ref())?;
    let stat = live.metadata()?;
    let archived = copy.metadata()?;
    if stat.len() == 0
        || stat.len() != archived.len()
        || stat.mtime() > chrono::Utc::now().timestamp() - GRACE
    {
        return Ok(false);
    }
    let mut a = vec![0; 65536];
    let mut b = vec![0; 65536];
    loop {
        let n = live.read(&mut a)?;
        if n == 0 {
            break;
        }
        copy.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Ok(false);
        }
    }

    let device = relative.iter().next().context("missing device")?;
    let dir = directory(root, &Path::new("www/device").join(device))?;
    let mut referenced = false;
    visit(&dir, |entry, kind, size, _| {
        let text = entry.to_string_lossy();
        if text.ends_with(".m3u8") || text.ends_with(".m3u8.tmp") {
            ensure!(
                kind == FileType::RegularFile && size <= 1 << 20,
                "invalid playlist"
            );
            let mut playlist = String::new();
            regular(&dir, entry)?
                .take((1 << 20) + 1)
                .read_to_string(&mut playlist)?;
            ensure!(
                playlist.starts_with("#EXTM3U") && playlist.len() <= 1 << 20,
                "incomplete playlist"
            );
            referenced |= playlist.contains(name);
        }
        Ok(())
    })?;
    if referenced
        || !unchanged(&regular(&archives, name.as_ref())?.metadata()?, &archived)
        || !unchanged(&regular(&cache, name.as_ref())?.metadata()?, &stat)
    {
        return Ok(false);
    }
    fs::unlinkat(&cache, name, AtFlags::empty())?;
    Ok(true)
}
