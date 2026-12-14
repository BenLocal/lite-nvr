use std::path::PathBuf;
use std::sync::LazyLock;

use crate::gb::config::GbConfig;

pub struct NvrConfig {
    data_dir: Option<PathBuf>,
    /// GB28181 platform config, or `None` when disabled (`NVR_GB_ENABLE != 1`).
    gb: Option<GbConfig>,
}

impl NvrConfig {
    fn from_env() -> Self {
        let mut args = std::env::args_os().skip(1);
        let data_dir = if args.next().as_deref() == Some(std::ffi::OsStr::new("--data-dir")) {
            Some(
                args.next()
                    .filter(|s| !s.is_empty())
                    .expect("--data-dir requires a directory"),
            )
        } else {
            std::env::var_os("NVR_DATA_DIR").filter(|s| !s.is_empty())
        }
        .map(|dir| std::path::absolute(dir).expect("resolve NVR_DATA_DIR"));
        Self {
            data_dir,
            gb: GbConfig::from_env(),
        }
    }

    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.data_dir.as_deref()
    }

    fn app_directory(&self, key: &str, default: &str) -> anyhow::Result<PathBuf> {
        let exe = std::env::current_exe()?;
        let dir = std::env::var_os(key)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| exe.with_file_name(default));
        std::fs::create_dir_all(&dir)?;
        let dir = dir.canonicalize()?;
        if let Some(root) = self.data_dir() {
            anyhow::ensure!(
                !dir.starts_with(root.canonicalize()?),
                "{key} must be outside NVR_DATA_DIR"
            );
        }
        Ok(dir)
    }

    pub fn log_dir(&self) -> anyhow::Result<PathBuf> {
        self.app_directory("NVR_LOG_DIR", "logs")
    }

    pub fn prepare_database(&self) -> anyhow::Result<String> {
        let dir = self.app_directory("NVR_DB_DIR", "")?;
        if let Some(root) = self.data_dir() {
            for name in ["nvr.db", "nvr.db-wal", "nvr.db-shm", "nvr.db-journal"] {
                anyhow::ensure!(
                    !root.join(name).try_exists()?,
                    "Legacy SQLite files in {}. Move nvr.db and its sidecars to {} before starting",
                    root.display(),
                    dir.display()
                );
            }
        }
        let path = dir.join("nvr.db");
        anyhow::ensure!(!path.is_symlink(), "Database must not be a symlink");
        path.into_os_string()
            .into_string()
            .map_err(|_| anyhow::anyhow!("NVR_DB_DIR must be UTF-8"))
    }

    /// GB28181 platform config, or `None` when disabled (`NVR_GB_ENABLE != 1`).
    pub fn gb(&self) -> Option<&GbConfig> {
        self.gb.as_ref()
    }

    fn storage_root(&self) -> PathBuf {
        self.data_dir
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join("data"))
    }

    pub fn record_dir(&self) -> PathBuf {
        self.storage_root().join("records")
    }

    pub fn merge_dir(&self) -> PathBuf {
        if self.data_dir.is_none()
            && let Some(dir) = std::env::var_os("NVR_MERGE_DIR").filter(|dir| !dir.is_empty())
        {
            return dir.into();
        }
        self.storage_root().join("record-merges")
    }
}

pub fn config() -> &'static NvrConfig {
    static CONFIG: LazyLock<NvrConfig> = LazyLock::new(NvrConfig::from_env);
    &CONFIG
}
