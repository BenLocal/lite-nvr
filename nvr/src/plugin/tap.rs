use anyhow::{Result, ensure};
use ffmpeg_bus::{
    decoder::FrameDemand,
    frame::{RawFrame, RawFrameCmd, RawFrameReceiver},
};
use nvr_plugin::{HEIGHT, Input, SAMPLES, WIDTH};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast::error::RecvError, watch};
use tokio_util::sync::CancellationToken;

use super::{Binding, Status, digest, inference::Session, worker::Worker};
use crate::{asr::resample::Pcm16kMono, detect::convert::scaled_rgb};

pub(super) async fn run(
    b: &Binding,
    manager: &super::Manager,
    tx: &watch::Sender<Status>,
    stop: CancellationToken,
) -> Result<()> {
    let path = manager.component_path(&b.digest).await?;
    let bytes = tokio::fs::read(path).await?;
    ensure!(digest(&bytes) == b.digest, "插件摘要不匹配");
    loop {
        tx.send_modify(|s| s.state = "等待设备".into());
        // Compile before subscribing so that queued frames cannot pile up
        // during Wasmtime initialization.
        if let Some(pipe) = crate::manager::get_pipe(&b.device).await {
            let mut worker = tokio::select! {
                _ = stop.cancelled() => return Ok(()),
                result = Worker::start(&bytes, b.input, &b.settings) => result?,
            };
            let subscribe = async {
                match b.input {
                    Input::Audio => pipe.subscribe_audio().await,
                    Input::Video => pipe.subscribe_video_with(FrameDemand::Image).await,
                }
            };
            let subscription = tokio::select! {
                _ = stop.cancelled() => return Ok(()),
                result = subscribe => result,
            };
            drop(pipe);
            if let Ok(rx) = subscription {
                tx.send_modify(|s| s.state = "运行中".into());
                let mut ai = Session::new(manager.models.clone(), b.permissions);
                let result = stream(rx, &mut worker, tx, &stop, &mut ai).await;
                ai.jobs.shutdown().await;
                result?;
                let tail = worker.finish().await?;
                tx.send_modify(|s| {
                    s.state = "等待设备".into();
                    if !tail.is_empty() {
                        s.events = tail;
                    }
                });
            }
        }
        tokio::select! {
            _ = stop.cancelled() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    }
}

async fn stream(
    mut rx: RawFrameReceiver,
    worker: &mut Worker,
    tx: &watch::Sender<Status>,
    stop: &CancellationToken,
    ai: &mut Session,
) -> Result<()> {
    let mut resampler = Pcm16kMono::new();
    let mut pcm = Vec::with_capacity(SAMPLES * 4);
    let mut gap = true;
    let mut next = Instant::now();
    loop {
        let cmd = tokio::select! {
            _ = stop.cancelled() => break,
            Some(job) = ai.jobs.join_next() => {
                complete(worker, tx, job?).await?;
                continue;
            }
            cmd = rx.recv() => cmd,
        };
        match cmd {
            Ok(RawFrameCmd::Data(RawFrame::Video(v))) => {
                if Instant::now() < next {
                    continue;
                }
                next = Instant::now() + Duration::from_millis(500);
                let (rgb, _, _) = scaled_rgb(&v, WIDTH, HEIGHT)?;
                submit(worker, tx, &rgb, &mut gap, ai, Some(&v)).await?;
            }
            Ok(RawFrameCmd::Data(RawFrame::Audio(a))) => {
                for value in resampler.push(a.as_audio())? {
                    pcm.extend_from_slice(&value.clamp(-1., 1.).to_le_bytes());
                    if pcm.len() == SAMPLES * 4 {
                        if stop.is_cancelled() {
                            return Ok(());
                        }
                        submit(worker, tx, &pcm, &mut gap, ai, None).await?;
                        pcm.clear();
                    }
                }
            }
            Err(RecvError::Lagged(n)) => {
                tx.send_modify(|s| s.dropped += n);
                gap = true;
                pcm.clear();
                resampler = Pcm16kMono::new();
            }
            Ok(RawFrameCmd::EOF) | Err(RecvError::Closed) => break,
        }
    }
    Ok(())
}

async fn submit(
    worker: &mut Worker,
    tx: &watch::Sender<Status>,
    data: &[u8],
    gap: &mut bool,
    ai: &mut Session,
    frame: Option<&ffmpeg_bus::frame::RawVideoFrame>,
) -> Result<()> {
    let (events, request) = worker.process(data, *gap).await?;
    *gap = false;
    tx.send_modify(|s| {
        s.count += 1;
        if !events.is_empty() {
            s.events = events;
        }
    });
    if let Some(request) = request
        && let Some(result) = ai.submit(request, frame)
    {
        complete(worker, tx, result).await?;
    }
    Ok(())
}

async fn complete(
    worker: &mut Worker,
    tx: &watch::Sender<Status>,
    result: nvr_plugin::Completion,
) -> Result<()> {
    let status = result.status.clone();
    let events = worker.complete(result).await?;
    tx.send_modify(|s| {
        s.inference = Some(status);
        if !events.is_empty() {
            s.events = events;
        }
    });
    Ok(())
}
