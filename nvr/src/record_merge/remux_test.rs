use super::*;
use ffmpeg_bus::metadata::StreamInfo;

fn video_stream(index: usize, width: u32, height: u32) -> StreamInfo {
    StreamInfo {
        index,
        codec_type: "video".into(),
        codec_name: "h264".into(),
        time_base: "1/90000".into(),
        duration_ts: None,
        rate: "25/1".into(),
        width: Some(width),
        height: Some(height),
        sample_rate: None,
        channels: None,
    }
}

fn audio_stream(index: usize, codec: &str, rate: u32, channels: u32) -> StreamInfo {
    StreamInfo {
        index,
        codec_type: "audio".into(),
        codec_name: codec.into(),
        time_base: "1/48000".into(),
        duration_ts: None,
        rate: format!("{rate}/1"),
        width: None,
        height: None,
        sample_rate: Some(rate),
        channels: Some(channels),
    }
}

#[test]
fn select_tracks_normalizes_pmt_order_and_ignores_extra_audio() {
    let normal = select_tracks(&[
        video_stream(0, 1920, 1080),
        audio_stream(1, "aac", 48000, 2),
    ])
    .unwrap();
    let flipped = select_tracks(&[
        audio_stream(0, "aac", 48000, 2),
        video_stream(1, 1920, 1080),
    ])
    .unwrap();
    let multi_audio = select_tracks(&[
        video_stream(0, 1920, 1080),
        audio_stream(1, "aac", 48000, 2),
        audio_stream(2, "opus", 48000, 1),
    ])
    .unwrap();
    assert_eq!(normal, flipped);
    assert_eq!(normal, multi_audio);
    assert_eq!(normal.len(), 2);
    assert_eq!(normal[0].kind, "video");
    assert_eq!(normal[1].kind, "audio");
}

#[test]
fn select_tracks_supports_video_only_and_rejects_audio_only() {
    let video_only = select_tracks(&[video_stream(0, 1280, 720)]).unwrap();
    assert_eq!(video_only.len(), 1);
    assert_eq!(video_only[0].kind, "video");

    let err = select_tracks(&[audio_stream(0, "aac", 48000, 2)]).unwrap_err();
    assert!(err.to_string().contains("缺少视频轨道"));
}
