use anyhow::Context;
use rszlm::obj::RecordInfoSnapshot;
use rszlm_tokio_async::action::{
    EnvInitConfig, HookSubscriptions, RuntimeConfig, ServerConfig, ZlmEvent, ZlmRuntime,
};
use std::path::{Path, PathBuf};

pub(crate) struct Server {
    runtime: ZlmRuntime,
    events: tokio::task::JoinHandle<()>,
}

pub(crate) async fn stop_all(server: Server) -> anyhow::Result<()> {
    server.runtime.shutdown().await?;
    server.events.await?;
    Ok(())
}

pub(crate) fn rtsp_port() -> anyhow::Result<u16> {
    let rtsp_port = match std::env::var("NVR_ZLM_RTSP_PORT") {
        Ok(value) => value
            .parse::<u16>()
            .context("NVR_ZLM_RTSP_PORT must be a TCP port number")?,
        Err(std::env::VarError::NotPresent) => 8554,
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(rtsp_port != 0, "NVR_ZLM_RTSP_PORT must not be zero");
    Ok(rtsp_port)
}

pub(crate) fn rtmp_port() -> anyhow::Result<u16> {
    let port = match std::env::var("NVR_ZLM_RTMP_PORT") {
        Ok(value) => value
            .parse::<u16>()
            .context("NVR_ZLM_RTMP_PORT must be a TCP port number")?,
        Err(std::env::VarError::NotPresent) => 8555,
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(port != 0, "NVR_ZLM_RTMP_PORT must not be zero");
    Ok(port)
}

pub(crate) async fn start_zlm_server() -> anyhow::Result<Server> {
    let config = RuntimeConfig {
        env_init: Some(EnvInitConfig {
            log_level: Some(0),
            log_mask: Some(0),
            thread_num: Some(20),
            ..Default::default()
        }),
        ini_options: vec![
            ("hls.broadcastRecordTs".into(), "1".into()),
            ("hls.segDur".into(), "60".into()),
        ],
        servers: ServerConfig {
            http: Some((8553, false)),
            rtsp: Some((rtsp_port()?, false)),
            rtmp: Some((rtmp_port()?, false)),
            ..Default::default()
        },
        hooks: HookSubscriptions {
            media_publish: true,
            media_changed: false,
            media_no_reader: false,
            media_not_found: false,
            record_mp4: false,
            record_ts: false,
            flow_report: false,
            media_send_rtp_stop: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut runtime = tokio::task::spawn_blocking(move || ZlmRuntime::start(config)).await??;
    let mut rx = runtime
        .take_events()
        .context("missing ZLM event receiver")?;
    let events = tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            if let ZlmEvent::MediaPublish {
                info, responder, ..
            } = event
            {
                // Reply off the ZLM poller so a duplicate ANNOUNCE cannot unwind
                // a C++ exception through the Rust callback.
                responder.allow(false, false);
                log::info!(
                    "ZLM: media publish, app: {}, stream: {}",
                    info.app,
                    info.stream
                );
            }
        }
    });
    install_hooks();
    Ok(Server { runtime, events })
}

fn install_hooks() {
    let runtime = tokio::runtime::Handle::current();
    let mut events = rszlm::event::EVENTS.write().unwrap();
    // The runtime's fixed not-found response cannot distinguish GB streams.
    // Capture the session id synchronously too, before a replacement pull starts.
    let runtime_nf = runtime.clone();
    events.on_media_not_found(move |media| {
        let app = media.url_info.app();
        let stream = media.url_info.stream();
        log::info!("ZLM: media not found, app: {app}, stream: {stream}");
        // ZLM's contract: return true (1) closes the player at once,
        // false (0) keeps it waiting for the stream to register.
        let Some(bridge) = crate::gb::bridge() else {
            return true; // GB disabled: nothing will provide the stream
        };
        if !bridge.owns_stream(&stream) {
            return true;
        }

        // The hook is synchronous; do the async pull on the runtime
        // and keep the player waiting so the first viewer gets the stream.
        runtime_nf.spawn(async move {
            bridge.handle_media_not_found(&stream).await;
        });
        false
    });
    let runtime_nr = runtime.clone();
    events.on_media_no_reader(move |media| {
        let stream = media.sender.stream();
        let Some(bridge) = crate::gb::bridge() else {
            return;
        };
        let Some(session_id) = bridge.active_session_id(&stream) else {
            return;
        };

        runtime_nr.spawn(async move {
            bridge
                .handle_media_no_reader_for_session(&stream, Some(session_id))
                .await;
        });
    });

    // Archive every segment even when the bounded runtime queue is full.
    events.on_record_ts(move |record| {
        let snapshot = record.ts.to_snapshot();
        runtime.spawn(async move {
            if let Err(err) = persist_record_ts(snapshot).await {
                log::error!("ZLM: persist record ts failed: {err:#}");
            }
        });
    });
}

fn record_archive_root() -> anyhow::Result<PathBuf> {
    Ok(crate::config::config().record_dir())
}

async fn archive_record_file(
    stream: &str,
    file_name: &str,
    source_path: &str,
) -> anyhow::Result<PathBuf> {
    let relative_path = Path::new(file_name);
    let target_path = record_archive_root()?.join(stream).join(relative_path);
    let parent = target_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid archive target path"))?;
    tokio::fs::create_dir_all(parent).await?;
    tokio::fs::copy(source_path, &target_path).await?;
    Ok(target_path)
}

async fn persist_record_ts(record: RecordInfoSnapshot) -> anyhow::Result<()> {
    let RecordInfoSnapshot {
        start_time,
        duration,
        file_size,
        file_name,
        file_path,
        app,
        stream,
        vhost,
        ..
    } = record;
    let conn = crate::db::app_db_conn()?;
    let now = chrono::Utc::now();
    let archived_path = archive_record_file(&stream, &file_name, &file_path).await?;
    let archived_path_string = archived_path.to_string_lossy().to_string();
    let archived_folder = archived_path
        .parent()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let archived_size = tokio::fs::metadata(&archived_path).await?.len() as usize;
    let meta = tokio::task::spawn_blocking(move || {
        ffmpeg_bus::metadata::probe(&archived_path.to_string_lossy())
    })
    .await??;
    let video_stream = meta
        .streams
        .iter()
        .find(|stream| stream.codec_type == "video");
    let audio_stream = meta
        .streams
        .iter()
        .find(|stream| stream.codec_type == "audio");
    let record = nvr_db::record_segment::RecordSegment {
        id: uuid::Uuid::new_v4().simple().to_string(),
        record_type: 0,
        start_time,
        duration,
        file_size: archived_size.max(file_size),
        file_name,
        file_path: archived_path_string,
        folder: archived_folder,
        app,
        stream,
        vhost,
        video_codec: video_stream
            .map(|stream| stream.codec_name.clone())
            .unwrap_or_default(),
        video_width: video_stream
            .and_then(|stream| stream.width)
            .unwrap_or_default() as i32,
        video_height: video_stream
            .and_then(|stream| stream.height)
            .unwrap_or_default() as i32,
        video_fps: video_stream
            .and_then(|stream| parse_rate(&stream.rate))
            .unwrap_or_default(),
        video_bit_rate: meta.format.bit_rate,
        audio_codec: audio_stream
            .map(|stream| stream.codec_name.clone())
            .unwrap_or_default(),
        audio_sample_rate: audio_stream
            .and_then(|stream| stream.sample_rate)
            .unwrap_or_default() as i32,
        audio_channels: audio_stream
            .and_then(|stream| stream.channels)
            .unwrap_or_default() as i32,
        audio_bit_rate: 0,
        reserve_text1: String::new(),
        reserve_text2: String::new(),
        reserve_text3: String::new(),
        reserve_int1: 0,
        reserve_int2: 0,
        create_time: now,
        update_time: now,
    };
    nvr_db::record_segment::upsert(&record, &conn).await
}

fn parse_rate(value: &str) -> Option<f32> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.parse::<f32>().ok()?;
    let denominator = denominator.parse::<f32>().ok()?;
    if denominator == 0.0 {
        return None;
    }
    Some(numerator / denominator)
}
