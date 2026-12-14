use std::path::PathBuf;
use std::sync::LazyLock;

use crate::gb::config::GbConfig;

pub struct NvrConfig {
    db_url: String,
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
        let db_url = match &data_dir {
            Some(dir) => dir
                .join("nvr.db")
                .into_os_string()
                .into_string()
                .expect("NVR_DATA_DIR must be UTF-8"),
            None => "nvr.db".to_string(),
        };
        Self {
            db_url,
            data_dir,
            gb: GbConfig::from_env(),
        }
    }

    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.data_dir.as_deref()
    }

    pub fn db_url(&self) -> &str {
        &self.db_url
    }

    /// GB28181 platform config, or `None` when disabled (`NVR_GB_ENABLE != 1`).
    pub fn gb(&self) -> Option<&GbConfig> {
        self.gb.as_ref()
    }

    fn storage(&self, name: &str, legacy_override: &str) -> PathBuf {
        if let Some(root) = &self.data_dir {
            return root.join(name);
        }
        std::env::var_os(legacy_override)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .unwrap_or_default()
                    .join("data")
                    .join(name)
            })
    }

    pub fn record_dir(&self) -> PathBuf {
        self.storage("records", "NVR_RECORD_DIR")
    }

    pub fn merge_dir(&self) -> PathBuf {
        self.storage("record-merges", "NVR_MERGE_DIR")
    }
}

pub fn config() -> &'static NvrConfig {
    static CONFIG: LazyLock<NvrConfig> = LazyLock::new(NvrConfig::from_env);
    &CONFIG
}
