use tokio_util::sync::CancellationToken;

use crate::db::init_app_db;

mod api;
mod asr;
mod audiomixer;
mod auth;
#[cfg(feature = "rockchip")]
mod chat;
mod cleanup;
mod compositor;
mod config;
mod db;
mod detect;
mod device_output;
mod frames;
mod gb;
mod handler;
mod init;
mod lifecycle;
mod livestream;
#[cfg(feature = "rockchip")]
mod llm;
mod manager;
mod metrics;
mod onvif;
mod plugin;
mod program;
mod proxy;
mod record_merge;
mod storage;
mod transport;
mod x11;
mod xiaomi;
mod zlm;

struct AppLog {
    file: std::fs::File,
    mirror: bool,
}

impl std::io::Write for AppLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.mirror {
            let _ = std::io::stderr().write_all(bytes);
        }
        self.file.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn init_logging(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("nvr.log"))?;
    let meta = file.metadata()?;
    // start.sh redirects stderr to this file to capture native library output too.
    let mirror = !std::fs::metadata("/dev/stderr")
        .is_ok_and(|err| err.dev() == meta.dev() && err.ino() == meta.ino());

    env_logger::Builder::from_default_env()
        .target(env_logger::Target::Pipe(Box::new(AppLog { file, mirror })))
        .filter_level(log::LevelFilter::Info)
        //.filter_module("ffmpeg_next", log::LevelFilter::Trace)
        //.filter_module("ffmpeg_bus", log::LevelFilter::Trace)
        // Drop the noisy span-enter INFO records that libsql/turso emit through
        // tracing's log bridge (target `tracing::span`: _prepare, consume_stmt,
        // _connect, connect_with_encryption, …); keep any real warnings/errors.
        .filter_module("tracing", log::LevelFilter::Warn)
        .init();
    Ok(())
}

fn main() {
    plugin::worker::run_if_requested();
    nvr_rknn::run_worker_if_requested();
    #[cfg(feature = "rockchip")]
    nvr_rkllm::run_worker_if_requested();
    run()
}

#[tokio::main]
async fn run() {
    // migrate database
    let config = config::config();
    let mut directories = vec![config.record_dir()];
    if let Some(root) = config.data_dir() {
        directories.extend([root.join("www"), config.merge_dir()]);
    }
    for directory in directories {
        if let Err(error) = tokio::fs::create_dir_all(&directory).await {
            eprintln!("Cannot create {}: {error}", directory.display());
            std::process::exit(1);
        }
    }
    let log_dir = config.log_dir().expect("resolve NVR_LOG_DIR");
    init_logging(&log_dir).expect("open nvr.log");
    if let Some(root) = config.data_dir() {
        log::info!("NVR data directory: {}", root.display());
    }
    let db_url = config.prepare_database().unwrap_or_else(|error| {
        log::error!("Cannot prepare database: {error}");
        std::process::exit(1);
    });
    log::info!("SQLite database: {db_url}");
    ffmpeg_bus::init().expect("ffmpeg_bus init");
    nvr_db::migrations::migrate(&db_url)
        .await
        .unwrap_or_else(|e| {
            log::error!("Error migrating database: {}", e);
            std::process::exit(1);
        });

    // init app db
    init_app_db(&db_url).await.unwrap();
    nvr_db::migrations::ensure_default_admin_user(&db_url)
        .await
        .unwrap_or_else(|e| {
            log::error!("Error ensuring default admin user: {}", e);
            std::process::exit(1);
        });

    let cancel = CancellationToken::new();

    // Detection must be available before the device-init task can reconcile
    // persisted per-device settings. Initializing it inside the independently
    // spawned API task races ZLM readiness and can skip auto-start for the
    // lifetime of this process.
    let (detect_configs, detect_models_dir) = detect::model_config();
    let detect_hub = detect::hub::DetectHub::init(detect_configs, detect_models_dir, 500);

    let zlm_server = zlm::server::start_zlm_server().await.expect("start ZLM");

    // start the GB28181 platform (on-demand bridge) if configured
    if let Some(gb_cfg) = config.gb().cloned()
        && let Err(e) = crate::gb::init(gb_cfg).await
    {
        log::error!("Failed to init gb28181 bridge: {:#}", e);
    }

    // init device pipes
    crate::init::device::init_device_pipes(detect_hub, cancel.clone());

    // start the record-segment transport worker (copies segments to remote
    // storage targets configured via the API)
    transport::spawn_worker(cancel.clone());

    // start the record-segment retention cleanup worker (deletes old segments
    // per the policy configured on the dashboard Settings page)
    let merge_worker = record_merge::spawn_worker(cancel.clone());
    cleanup::spawn_worker(cancel.clone());
    let storage_worker = tokio::spawn(storage::worker(cancel.clone()));

    // start the system-metrics sampler (CPU / memory / network into a cache the
    // dashboard homepage polls)
    metrics::spawn_worker(cancel.clone());

    // Starts loading the on-board model (if configured) in the background.
    #[cfg(feature = "rockchip")]
    llm::init();

    // start api server
    let cancel_clone = cancel.clone();
    let plugins = plugin::Manager::restore(&db_url, cancel.child_token()).await;
    api::start_api_server(detect_hub, cancel_clone, 18080, plugins.clone());

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                break;
            },
            _ = tokio::signal::ctrl_c() => {
                cancel.cancel();
            },
        }
    }

    // Process exit runs ZLM/ffmpeg C static destructors.
    // If a media thread is still writing into ZLM at
    // that moment it touches freed memory and segfaults. So first stop every
    // producer that feeds ffmpeg/ZLM (director programs, compositor programs,
    // mixer buses, GB pulls, device pipes) and let their threads unwind, THEN
    // exit. None of these clear their persisted config, so everything restores
    // on the next start. A timeout guards against a stuck teardown hanging the
    // exit. Stop the ZLM-writing producers (program/compositor/mixer) before the
    // device pipes; GB is best-effort.
    log::info!("shutting down: stopping media producers…");
    let teardown = async {
        plugins.shutdown().await;
        // Not a ZLM producer, but its runtime must be idle before exit.
        #[cfg(feature = "rockchip")]
        {
            crate::chat::shutdown().await;
            crate::llm::shutdown().await;
        }
        crate::program::shutdown().await;
        crate::compositor::shutdown().await;
        crate::audiomixer::shutdown().await;
        crate::gb::shutdown().await;
        if let Err(error) = storage_worker.await {
            log::error!("storage worker: {error}");
        }
        if let Err(error) = merge_worker.await {
            log::error!("merge worker: {error}");
        }
        crate::manager::shutdown().await;
        // With every producer stopped, tear ZLM's servers/sessions down while
        // the process is still fully alive. Leaving live sessions (external
        // RTSP pushers, players) to exit-time C++ static destruction is what
        // kept segfaulting after the producer-side fixes.
        if let Err(err) = crate::zlm::server::stop_all(zlm_server).await {
            log::error!("ZLM shutdown failed: {err:#}");
        }
    };
    if tokio::time::timeout(std::time::Duration::from_secs(5), teardown)
        .await
        .is_err()
    {
        log::warn!("shutdown: media teardown timed out; forcing exit");
        std::process::exit(1);
    }
    log::info!("shutdown complete");
}
