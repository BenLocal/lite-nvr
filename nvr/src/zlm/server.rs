use anyhow::Context;
use rszlm::{
    event::{EVENTS, Event},
    init::{EnvInitBuilder, set_global_option},
    obj::RecordInfoSnapshot,
    server::{http_server_start, rtmp_server_start, rtsp_server_start, stop_all_server},
};
use rszlm_tokio_async::EventAsyncExt;
use std::path::{Path, PathBuf};
use tokio_util::task::TaskTracker;

pub(crate) struct Server {
    previous_hooks: Event,
    archives: TaskTracker,
    listening: bool,
}

// Also roll back partially bound listeners if startup fails or is cancelled.
impl Drop for Server {
    fn drop(&mut self) {
        if self.listening {
            stop_all_server();
        }
        EVENTS
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .restore(std::mem::take(&mut self.previous_hooks));
    }
}

pub(crate) async fn stop_all(server: Server) -> anyhow::Result<()> {
    let archives = server.archives.clone();
    tokio::task::spawn_blocking(move || drop(server)).await?;
    archives.close();
    archives.wait().await;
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
    let rtsp = rtsp_port()?;
    let rtmp = rtmp_port()?;
    tokio::task::spawn_blocking(move || {
        EnvInitBuilder::new()
            .log_level(0)
            .log_mask(0)
            .thread_num(20)
            .build();
        if let Some(root) = crate::config::config().data_dir() {
            // Only expose the live media tree to the ZLM HTTP server.
            let www = root.join("www");
            let www = www.to_str().context("invalid media directory")?;
            set_global_option("http.rootPath", www);
            set_global_option("protocol.hls_save_path", www);
        }
        set_global_option("hls.broadcastRecordTs", "1");
        set_global_option("hls.segDur", "60");
        set_global_option("hls.segNum", "3");
        set_global_option("hls.segRetain", "2");
        set_global_option("hls.segKeep", "0");
        set_global_option("hls.segDelay", "0");
        // The asynchronous on_record_ts handler still needs the final TS after disconnect.
        set_global_option("hls.deleteDelaySec", "10");

        let mut server = install_hooks()?;
        anyhow::ensure!(
            http_server_start(8553, false) != 0,
            "cannot bind ZLM HTTP port 8553"
        );
        server.listening = true;
        anyhow::ensure!(
            rtsp_server_start(rtsp, false) != 0,
            "cannot bind ZLM RTSP port {rtsp}"
        );
        anyhow::ensure!(
            rtmp_server_start(rtmp, false) != 0,
            "cannot bind ZLM RTMP port {rtmp}"
        );
        Ok(server)
    })
    .await?
}

fn install_hooks() -> anyhow::Result<Server> {
    let mut events = EVENTS.write().unwrap();
    let previous_hooks = std::mem::take(&mut *events);
    let archives = TaskTracker::new();
    if let Err(err) = register_hooks(&mut events, &archives) {
        events.restore(previous_hooks);
        return Err(err);
    }
    Ok(Server {
        previous_hooks,
        archives,
        listening: false,
    })
}

fn register_hooks(events: &mut Event, archives: &TaskTracker) -> anyhow::Result<()> {
    // Reply off the native poller so a duplicate ANNOUNCE cannot unwind a
    // C++ exception through the Rust callback.
    events.on_media_publish_async(|event| async move {
        event.responder.allow(false, false);
        log::info!(
            "ZLM: media publish, app: {}, stream: {}",
            event.info.app,
            event.info.stream
        );
    })?;

    // Removing an async hook cancels its futures. Track the archive independently
    // and keep a token until even the last native callback releases its clone.
    let callback = archives.token();
    let runtime = tokio::runtime::Handle::current();
    events.on_record_ts(move |event| {
        let record = event.ts.to_snapshot();
        callback.task_tracker().spawn_on(
            async move {
                if let Err(err) = persist_record_ts(record).await {
                    log::error!("ZLM: persist record ts failed: {err:#}");
                }
            },
            &runtime,
        );
    });

    // The async hook only supports one fixed response for all streams.
    let runtime_nf = tokio::runtime::Handle::current();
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
    // Capture the session before a replacement pull can take its place.
    let runtime_nr = tokio::runtime::Handle::current();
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

    Ok(())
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
    let conn = crate::db::app_db_conn()?;
    let archived_path =
        archive_record_file(&record.stream, &record.file_name, &record.file_path).await?;
    let archived_size = tokio::fs::metadata(&archived_path).await?.len() as usize;
    let (archived_path, meta) = tokio::task::spawn_blocking(move || {
        ffmpeg_bus::metadata::probe(&archived_path.to_string_lossy())
            .map(|meta| (archived_path, meta))
    })
    .await??;
    let segment = archive_segment(record, &archived_path, archived_size, &meta);
    nvr_db::record_segment::upsert(&segment, &conn).await
}

pub(crate) fn archive_segment(
    record: RecordInfoSnapshot,
    archived_path: &Path,
    archived_size: usize,
    meta: &ffmpeg_bus::metadata::MediaInfo,
) -> nvr_db::record_segment::RecordSegment {
    let RecordInfoSnapshot {
        start_time,
        duration,
        file_size,
        file_name,
        app,
        stream,
        vhost,
        ..
    } = record;
    let now = chrono::Utc::now();
    let archived_path_string = archived_path.to_string_lossy().to_string();
    let archived_folder = archived_path
        .parent()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let video_stream = meta
        .streams
        .iter()
        .find(|stream| stream.codec_type == "video");
    let audio_stream = meta
        .streams
        .iter()
        .find(|stream| stream.codec_type == "audio");
    nvr_db::record_segment::RecordSegment {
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
    }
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
