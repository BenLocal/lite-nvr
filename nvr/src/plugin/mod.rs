pub mod api;
mod inference;
mod tap;
pub mod worker;

use crate::db::app_db_conn;
use anyhow::{Result, ensure};
use nvr_plugin::{Event, Input};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

const KEY: &str = "wasm_plugins";
const MAX_ACTIVE: usize = 4;

#[derive(Clone, Deserialize, Serialize)]
struct Binding {
    id: String,
    name: String,
    digest: String,
    device: String,
    input: Input,
    settings: serde_json::Value,
    #[serde(default)]
    permissions: inference::Permissions,
    enabled: bool,
}

#[derive(Clone, Serialize, Default)]
struct Status {
    state: String,
    count: u64,
    inference: Option<String>,
    dropped: u64,
    events: Vec<Event>,
    error: Option<String>,
}

struct Task {
    cancel: CancellationToken,
    status: watch::Receiver<Status>,
    join: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct Registry {
    bindings: Vec<Binding>,
    load_failed: bool,
    tasks: HashMap<String, Task>,
}

impl Registry {
    async fn stop(&mut self, id: &str, models: &inference::Models) {
        if let Some(task) = self.tasks.remove(id) {
            task.cancel.cancel();
            if let Err(e) = task.join.await {
                log::warn!("plugin {id}: {e}");
            }
        }
        if !self
            .bindings
            .iter()
            .any(|b| b.enabled && b.permissions.rknn)
        {
            models.shutdown().await;
        }
    }

    async fn save(&mut self, next: Vec<Binding>) -> Result<()> {
        ensure!(!self.load_failed, "插件配置读取失败，无法保存");
        ensure!(
            next.iter().filter(|b| b.enabled).count() <= MAX_ACTIVE,
            "最多同时运行 4 个插件"
        );
        nvr_db::config::set_json(KEY, &next, &app_db_conn()?).await?;
        self.bindings = next;
        Ok(())
    }
}

pub struct Manager {
    dir: PathBuf,
    registry: Mutex<Registry>,
    cancel: CancellationToken,
    upload: Mutex<()>,
    models: Arc<inference::Models>,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Manager {
    async fn component_path(&self, digest: &str) -> Result<PathBuf> {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|v| v.is_ascii_hexdigit()),
            "无效插件摘要"
        );
        tokio::fs::create_dir_all(&self.dir).await?;
        let dir = self.dir.canonicalize()?;
        ensure!(dir == self.dir, "插件目录不能是符号链接");
        if let Some(media) = crate::config::config().data_dir() {
            ensure!(
                !dir.starts_with(media.canonicalize()?),
                "插件目录与录像目录冲突"
            );
        }
        Ok(dir.join(format!("{digest}.wasm")))
    }

    pub async fn restore(db: &str, cancel: CancellationToken) -> Arc<Self> {
        let dir = Path::new(db).with_file_name("plugins");
        let mut registry = Registry::default();
        let load = async {
            Ok::<_, anyhow::Error>(
                nvr_db::config::get_json::<Vec<Binding>>(KEY, &app_db_conn()?)
                    .await?
                    .unwrap_or_default(),
            )
        }
        .await;
        match load {
            Ok(bindings) => registry.bindings = bindings,
            Err(e) => {
                registry.load_failed = true;
                log::error!("plugin restore failed: {e}");
            }
        }
        let manager = Arc::new(Self {
            dir,
            registry: Mutex::new(registry),
            cancel,
            upload: Mutex::new(()),
            models: Arc::default(),
        });
        let mut registry = manager.registry.lock().await;
        for b in registry
            .bindings
            .clone()
            .into_iter()
            .filter(|b| b.enabled)
            .take(MAX_ACTIVE)
        {
            manager.start(&mut registry, b);
        }
        drop(registry);
        manager
    }

    fn start(self: &Arc<Self>, registry: &mut Registry, binding: Binding) {
        let cancel = self.cancel.child_token();
        let stop = cancel.clone();
        let (tx, status) = watch::channel(Status {
            state: "等待设备".into(),
            ..Status::default()
        });
        let id = binding.id.clone();
        let manager = self.clone();
        // Keep the non-Send FFmpeg resampler off Tokio's shared executor.
        let join = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(async {
                if let Err(error) = tap::run(&binding, &manager, &tx, stop).await {
                    log::warn!("plugin {}: {error}", binding.id);
                    tx.send_modify(|s| {
                        s.state = "运行失败".into();
                        s.error = Some(error.to_string());
                    });
                }
            });
        });
        registry.tasks.insert(
            id,
            Task {
                cancel,
                status,
                join,
            },
        );
    }

    pub async fn shutdown(&self) {
        self.cancel.cancel();
        let mut registry = self.registry.lock().await;
        for (_, task) in registry.tasks.drain() {
            let _ = task.join.await;
        }
        self.models.shutdown().await;
    }
}
