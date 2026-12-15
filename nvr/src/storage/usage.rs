use super::{FileType, OwnedFd, Path, Result, Serialize, child, fs, visit};

#[derive(Serialize)]
pub(crate) struct DiskSpace {
    pub capacity: u64,
    pub available: u64,
}

pub(crate) fn disk_space(path: &Path) -> Result<DiskSpace> {
    let stat = fs::statvfs(path)?;
    let unit = stat.f_frsize as u64;
    Ok(DiskSpace {
        capacity: (stat.f_blocks as u64).saturating_mul(unit),
        available: (stat.f_bavail as u64).saturating_mul(unit),
    })
}

#[derive(Serialize)]
pub(super) struct Usage {
    disk: DiskSpace,
    records: u64,
    merges: u64,
    live: u64,
    other: u64,
    total: u64,
    skipped: usize,
}

impl Usage {
    pub(super) fn measure(root: &Path, fd: &OwnedFd) -> Result<Self> {
        let mut usage = Self {
            disk: disk_space(root)?,
            records: 0,
            merges: 0,
            live: 0,
            other: 0,
            total: 0,
            skipped: 0,
        };
        usage.walk(fd, Path::new(""))?;
        Ok(usage)
    }

    fn walk(&mut self, fd: &OwnedFd, path: &Path) -> Result<()> {
        anyhow::ensure!(
            path.components().count() < 64,
            "storage directory nesting too deep"
        );
        visit(fd, |name, kind, bytes, _| {
            let relative = path.join(name);
            if kind == FileType::Directory {
                if child(fd, name)
                    .and_then(|dir| self.walk(&dir, &relative))
                    .is_err()
                {
                    self.skipped += 1;
                }
            } else if kind == FileType::RegularFile {
                let bucket = if path.starts_with("records")
                    && relative.extension().is_some_and(|e| e == "ts")
                {
                    &mut self.records
                } else if path.starts_with("record-merges") && super::managed(&relative) {
                    &mut self.merges
                } else if path.starts_with("www") && super::managed(&relative) {
                    &mut self.live
                } else {
                    &mut self.other
                };
                *bucket = bucket.saturating_add(bytes);
                self.total = self.total.saturating_add(bytes);
            }
            Ok(())
        })
    }
}
