//! Process-global ASR coordination: the Socket.IO handle, the shared models
//! (lazy), and the registry of running per-pipe tap tasks.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use nvr_asr::{AsrConfig, AsrModels};
use socketioxide::SocketIo;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

static HUB: OnceLock<AsrHub> = OnceLock::new();

/// Generation token for one registered tap, so an exiting tap only releases
/// its own slot and never evicts a newer replacement tap for the same pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapEpoch(u64);

/// RAII guard that releases a pipe's tap registration on drop unless another
/// tap has already replaced this generation.
pub struct TapGuard {
    hub: &'static AsrHub,
    pipe: String,
    epoch: TapEpoch,
}

impl Drop for TapGuard {
    fn drop(&mut self) {
        self.hub.unregister_tap(&self.pipe, self.epoch);
    }
}

pub struct AsrHub {
    io: SocketIo,
    config: AsrConfig,
    models: AsyncMutex<Option<Arc<AsrModels>>>,
    next_epoch: AtomicU64,
    running: Mutex<HashMap<String, (TapEpoch, CancellationToken)>>,
}

impl AsrHub {
    /// Install the global hub once at startup. Panics if called twice.
    pub fn init(io: SocketIo, config: AsrConfig) {
        HUB.set(AsrHub {
            io,
            config,
            models: AsyncMutex::new(None),
            next_epoch: AtomicU64::new(1),
            running: Mutex::new(HashMap::new()),
        })
        .ok()
        .expect("AsrHub::init called twice");
    }

    #[cfg(test)]
    pub(crate) fn new_for_test() -> Self {
        let (_, io) = SocketIo::new_layer();
        Self {
            io,
            config: AsrConfig::new(
                std::path::PathBuf::new(),
                std::path::PathBuf::new(),
                std::path::PathBuf::new(),
            ),
            models: AsyncMutex::new(None),
            next_epoch: AtomicU64::new(1),
            running: Mutex::new(HashMap::new()),
        }
    }

    pub fn get() -> Option<&'static AsrHub> {
        HUB.get()
    }

    pub fn io(&self) -> &SocketIo {
        &self.io
    }

    /// Load (or return cached) shared models. Heavy on first call.
    pub async fn models(&self) -> anyhow::Result<Arc<AsrModels>> {
        let mut guard = self.models.lock().await;
        if let Some(m) = guard.as_ref() {
            return Ok(m.clone());
        }
        let config = self.config.clone();
        let m = tokio::task::spawn_blocking(move || AsrModels::load(config))
            .await
            .map_err(|e| anyhow::anyhow!("asr model load task failed: {e}"))??;
        *guard = Some(m.clone());
        Ok(m)
    }

    /// Register a running tap; returns `None` if already running.
    pub fn register(&self, pipe: &str, cancel: CancellationToken) -> Option<TapEpoch> {
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if r.contains_key(pipe) {
            return None;
        }
        let epoch = TapEpoch(self.next_epoch.fetch_add(1, Ordering::Relaxed));
        r.insert(pipe.to_string(), (epoch, cancel));
        Some(epoch)
    }

    pub fn tap_guard(&'static self, pipe: String, epoch: TapEpoch) -> TapGuard {
        TapGuard {
            hub: self,
            pipe,
            epoch,
        }
    }

    /// Cancel + deregister a running tap. Returns true if one was running.
    pub fn unregister(&self, pipe: &str) -> bool {
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, tok)) = r.remove(pipe) {
            tok.cancel();
            true
        } else {
            false
        }
    }

    /// Release `pipe` on behalf of a tap that has ended by itself, only if
    /// `epoch` is still the registered generation.
    pub fn unregister_tap(&self, pipe: &str, epoch: TapEpoch) -> bool {
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        match r.get(pipe) {
            Some((current, _)) if *current == epoch => {
                r.remove(pipe);
                true
            }
            _ => false,
        }
    }

    pub fn is_running(&self, pipe: &str) -> bool {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(pipe)
    }
}

#[cfg(test)]
#[path = "hub_test.rs"]
mod hub_test;
