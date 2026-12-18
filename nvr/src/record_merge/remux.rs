use super::*;
use ffmpeg_bus::metadata;
use std::{path::Path, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

#[derive(Debug, Clone, PartialEq)]
struct Track {
    kind: String,
    codec: String,
    width: Option<u32>,
    height: Option<u32>,
    rate: Option<u32>,
    channels: Option<u32>,
}

fn to_track(stream: &metadata::StreamInfo) -> Track {
    Track {
        kind: stream.codec_type.clone(),
        codec: stream.codec_name.clone(),
        width: stream.width,
        height: stream.height,
        rate: stream.sample_rate,
        channels: stream.channels,
    }
}

// Match FFmpeg's `-map 0:v:0 -map 0:a:0?` selection in canonical [video, audio?]
// order so PMT stream reordering or extra audio tracks do not trigger false mismatches.
fn select_tracks(streams: &[metadata::StreamInfo]) -> Result<Vec<Track>> {
    let video = streams
        .iter()
        .find(|s| s.codec_type == "video")
        .map(to_track)
        .context("缺少视频轨道")?;
    let mut tracks = vec![video];
    if let Some(audio) = streams
        .iter()
        .find(|s| s.codec_type == "audio")
        .map(to_track)
    {
        tracks.push(audio);
    }
    Ok(tracks)
}

async fn probe(path: &Path) -> Result<(Vec<Track>, f64)> {
    let path = path.to_str().context("录像路径编码无效")?.to_owned();
    let info = tokio::task::spawn_blocking(move || metadata::probe(&path))
        .await?
        .context("无法读取录像信息")?;
    let duration = info.format.duration_sec.context("无法识别录像时长")?;
    ensure!(duration.is_finite() && duration > 0., "录像时长异常");
    let tracks = select_tracks(&info.streams)?;
    Ok((tracks, duration))
}

fn file_entry(path: &Path) -> Result<String> {
    let path = path.to_str().context("录像路径编码无效")?;
    ensure!(!path.contains(['\r', '\n']), "录像路径无效");
    Ok(format!("file '{}'\n", path.replace('\'', "'\\''")))
}

pub(super) async fn run(
    dir: PathBuf,
    records: Vec<RecordSegment>,
    progress: Arc<AtomicU8>,
    stop: &CancellationToken,
    cancel: &CancellationToken,
) -> Result<(u64, f64)> {
    let mut list = String::from("ffconcat version 1.0\n");
    let mut expected = None;
    let mut duration = 0.;
    let mut bytes = 0u64;
    for r in records {
        ensure!(!stop.is_cancelled() && !cancel.is_cancelled(), "合并已取消");
        let path = fs::canonicalize(r.file_path)
            .await
            .context("源录像文件不存在")?;
        list.push_str(&file_entry(&path)?);
        let (tracks, seconds) = probe(&path).await?;
        ensure!(
            expected.get_or_insert_with(|| tracks.clone()) == &tracks,
            "片段的编码、分辨率或音频参数不一致"
        );
        duration += seconds;
        bytes += fs::metadata(&path).await?.len();
    }
    fs::create_dir_all(&dir).await.context("无法创建合并目录")?;
    let stat = rustix::fs::statvfs(&dir)?;
    ensure!(
        stat.f_bavail as u64 * stat.f_frsize as u64 >= bytes + bytes / 10,
        "合并磁盘空间不足"
    );
    let manifest = dir.join("sources.ffconcat");
    let output = dir.join("partial.mp4");
    fs::write(&manifest, list).await?;
    let errors = dir.join("ffmpeg.log");
    let mut child = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-protocol_whitelist",
            "file",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ])
        .arg(&manifest)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
            "-progress",
            "pipe:1",
            "-nostats",
        ])
        .arg(&output)
        .stdout(Stdio::piped())
        .stderr(fs::File::create(&errors).await?.into_std().await)
        .kill_on_drop(true)
        .spawn()
        .context("无法启动 FFmpeg，请检查安装路径")?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let monitor = async {
        while let Some(line) = lines.next_line().await? {
            if let Some(us) = line
                .strip_prefix("out_time_us=")
                .and_then(|v| v.parse::<u64>().ok())
            {
                progress.store(
                    ((us as f64 / 10000. / duration) as u8).min(99),
                    Ordering::Relaxed,
                );
            }
        }
        child.wait().await
    };
    let status = tokio::select! {
        result = monitor => result?,
        _ = stop.cancelled() => {
            child.kill().await?;
            anyhow::bail!("服务关停")
        },
        _ = cancel.cancelled() => {
            child.kill().await?;
            anyhow::bail!("合并已取消")
        },
    };
    // ZLM can repeat the first DTS. Allow the muxer to advance it by one
    // tick, but still reject all diagnostics at error level.
    if !status.success() || fs::metadata(&errors).await?.len() > 0 {
        log::warn!(
            "merge ffmpeg: {}",
            fs::read_to_string(errors).await.unwrap_or_default()
        );
        anyhow::bail!("FFmpeg 合并失败，请检查录像完整性和编码格式");
    }
    let (output_tracks, actual) = probe(&output).await?;
    for track in &output_tracks {
        ensure!(
            expected
                .as_ref()
                .is_some_and(|tracks| tracks.contains(track)),
            "合并后音视频参数异常"
        );
    }
    ensure!(
        expected
            .as_ref()
            .is_some_and(|tracks| tracks.len() == output_tracks.len()),
        "合并后音视频轨道缺失"
    );
    ensure!(
        (duration - actual).abs() <= 0.5f64.max(duration * 0.02),
        "合并后录像时长异常"
    );
    let size = fs::metadata(&output).await?.len();
    fs::remove_file(manifest).await?;
    fs::remove_file(errors).await?;
    fs::rename(output, dir.join("recording.mp4")).await?;
    Ok((size, actual))
}

#[cfg(test)]
#[path = "remux_test.rs"]
mod remux_test;
