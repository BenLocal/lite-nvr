use std::{collections::HashMap, sync::Arc};

use super::{Pipe, dest_name};
use crate::{
    stream::RawSinkSource,
    types::{EncodeConfig, InputConfig, OutputConfig, OutputDest, PipeConfig, VideoRawFrame},
};

#[test]
fn test_builder_input_url() {
    let config = PipeConfig::builder()
        .input_url("rtsp://localhost:8554/stream")
        .add_remux_output("rtmp://localhost/live/test", "flv")
        .build();

    match &config.input {
        InputConfig::Network { url } => {
            assert_eq!(url, "rtsp://localhost:8554/stream");
        }
        _ => panic!("Expected Network input"),
    }

    let config = PipeConfig::builder()
        .input_file("test_video.mp4")
        .add_remux_output("rtmp://localhost/live/test", "flv")
        .build();

    match &config.input {
        InputConfig::File { path } => {
            assert_eq!(path, "test_video.mp4");
        }
        _ => panic!("Expected File input"),
    }
}

#[test]
fn test_builder_add_remux_output() {
    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_remux_output("rtmp://localhost/live/test", "flv")
        .build();

    assert_eq!(config.outputs.len(), 1);
    match &config.outputs[0].dest {
        OutputDest::Network { url, format } => {
            assert_eq!(url, "rtmp://localhost/live/test");
            assert_eq!(format, "flv");
        }
        _ => panic!("Expected Network output"),
    }
    assert!(config.outputs[0].encode.is_none());
}

#[test]
fn test_builder_add_rtsp_output_with_encode() {
    let encode_config = EncodeConfig {
        codec: "h264".to_string(),
        width: Some(1280),
        height: Some(720),
        bitrate: Some(2_000_000),
        preset: Some("fast".to_string()),
        pixel_format: Some("yuv420p".to_string()),
        ..Default::default()
    };

    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_rtsp_output("rtsp://localhost:8554/out", Some(encode_config))
        .build();

    assert_eq!(config.outputs.len(), 1);
    match &config.outputs[0].dest {
        OutputDest::Network { url, format } => {
            assert_eq!(url, "rtsp://localhost:8554/out");
            assert_eq!(format, "rtsp");
        }
        _ => panic!("Expected Network output"),
    }

    let encode = config.outputs[0].encode.as_ref().unwrap();
    assert_eq!(encode.codec, "h264");
    assert_eq!(encode.width, Some(1280));
    assert_eq!(encode.height, Some(720));
    assert_eq!(encode.bitrate, Some(2_000_000));
    assert_eq!(encode.preset, Some("fast".to_string()));
}

#[test]
fn test_builder_add_raw_frame_output() {
    let sink = Arc::new(RawSinkSource::new());
    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_raw_frame_output(sink)
        .build();

    assert_eq!(config.outputs.len(), 1);
    match &config.outputs[0].dest {
        OutputDest::RawFrame { .. } => {}
        _ => panic!("Expected RawFrame output"),
    }
}

#[test]
fn test_builder_add_raw_packet_output() {
    let sink = Arc::new(RawSinkSource::new());
    let encode_config = EncodeConfig::default();

    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_raw_packet_output(sink, encode_config)
        .build();

    assert_eq!(config.outputs.len(), 1);
    match &config.outputs[0].dest {
        OutputDest::RawPacket { .. } => {}
        _ => panic!("Expected RawPacket output"),
    }
    assert!(config.outputs[0].encode.is_some());
}

#[test]
fn test_builder_multiple_outputs() {
    let raw_sink = Arc::new(RawSinkSource::new());
    let packet_sink = Arc::new(RawSinkSource::new());

    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_remux_output("rtmp://localhost/live/1", "flv")
        .add_remux_output("rtmp://localhost/live/2", "flv")
        .add_raw_frame_output(raw_sink)
        .add_raw_packet_output(packet_sink, EncodeConfig::default())
        .build();

    assert_eq!(config.outputs.len(), 4);
}

#[test]
#[should_panic(expected = "input is required")]
fn test_builder_missing_input_panics() {
    let _config = PipeConfig::builder()
        .add_remux_output("rtmp://localhost/live/test", "flv")
        .build();
}

// ------------------------------------------------------------------------
// EncodeConfig Tests
// ------------------------------------------------------------------------

#[test]
fn test_encode_config_default() {
    let config = EncodeConfig::default();

    assert_eq!(config.codec, "h264");
    assert!(config.width.is_none());
    assert!(config.height.is_none());
    assert!(config.bitrate.is_none());
    assert!(config.preset.is_none());
    assert!(config.pixel_format.is_none());
}

#[test]
fn test_encode_config_equality() {
    let config1 = EncodeConfig {
        codec: "h264".to_string(),
        width: Some(1920),
        height: Some(1080),
        bitrate: Some(4_000_000),
        preset: Some("medium".to_string()),
        pixel_format: Some("yuv420p".to_string()),
        ..Default::default()
    };

    let config2 = EncodeConfig {
        codec: "h264".to_string(),
        width: Some(1920),
        height: Some(1080),
        bitrate: Some(4_000_000),
        preset: Some("medium".to_string()),
        pixel_format: Some("yuv420p".to_string()),
        ..Default::default()
    };

    let config3 = EncodeConfig {
        codec: "hevc".to_string(),
        ..config1.clone()
    };

    assert_eq!(config1, config2);
    assert_ne!(config1, config3);
}

#[test]
fn test_encode_config_hash() {
    use std::collections::HashSet;

    let config1 = EncodeConfig {
        codec: "h264".to_string(),
        width: Some(1920),
        height: Some(1080),
        bitrate: None,
        preset: None,
        pixel_format: None,
        ..Default::default()
    };

    let config2 = EncodeConfig {
        codec: "h264".to_string(),
        width: Some(1920),
        height: Some(1080),
        bitrate: None,
        preset: None,
        pixel_format: None,
        ..Default::default()
    };

    let config3 = EncodeConfig {
        codec: "hevc".to_string(),
        width: Some(1920),
        height: Some(1080),
        bitrate: None,
        preset: None,
        pixel_format: None,
        ..Default::default()
    };

    let mut set = HashSet::new();
    set.insert(config1.clone());

    assert!(set.contains(&config2));
    assert!(!set.contains(&config3));
}

// ------------------------------------------------------------------------
// dest_name Tests
// ------------------------------------------------------------------------

#[test]
fn test_dest_name_network() {
    let dest = OutputDest::Network {
        url: "rtmp://localhost/live/test".to_string(),
        format: "flv".to_string(),
    };
    assert_eq!(dest_name(&dest), "rtmp://localhost/live/test");
}

#[test]
fn test_dest_name_raw_frame() {
    let sink = Arc::new(RawSinkSource::new());
    let dest = OutputDest::RawFrame { sink };
    assert_eq!(dest_name(&dest), "RawFrame");
}

#[test]
fn test_dest_name_raw_packet() {
    let sink = Arc::new(RawSinkSource::new());
    let dest = OutputDest::RawPacket { sink };
    assert_eq!(dest_name(&dest), "RawPacket");
}

// ------------------------------------------------------------------------
// Pipe Tests
// ------------------------------------------------------------------------

#[test]
fn test_pipe_new() {
    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_remux_output("rtmp://localhost/live/test", "flv")
        .build();

    let pipe = Pipe::new(config);
    assert!(!pipe.is_started());
}

#[test]
fn test_pipe_cancel() {
    let config = PipeConfig::builder()
        .input_url("rtsp://localhost/stream")
        .add_remux_output("rtmp://localhost/live/test", "flv")
        .build();

    let pipe = Pipe::new(config);
    assert!(!pipe.is_cancelled());

    pipe.cancel();
    assert!(pipe.is_cancelled());
}

// ------------------------------------------------------------------------
// RawSinkSource Tests
// ------------------------------------------------------------------------

#[test]
fn test_raw_sink_source_creation() {
    let sink = RawSinkSource::new();
    assert!(sink.writer.capacity() > 0);
}

#[test]
fn test_raw_sink_source_with_capacity() {
    let sink = RawSinkSource::with_capacity(64);
    assert_eq!(sink.writer.capacity(), 64);
}

#[tokio::test]
async fn test_raw_sink_source_send_receive() {
    let sink = Arc::new(RawSinkSource::new());
    let test_data = vec![1u8, 2, 3, 4, 5];

    // Create a VideoRawFrame
    let frame = VideoRawFrame::new(test_data.clone(), 640, 480, 0, 0, 0, true, 0);

    // Send data
    sink.writer.send(frame).await.unwrap();

    // Receive data
    use futures::StreamExt;
    let mut stream = RawSinkSource::as_stream(sink);
    let received = stream.next().await.unwrap();

    assert_eq!(&received.data, test_data.as_slice());
}

// ------------------------------------------------------------------------
// Integration Tests (require actual FFmpeg and media files)
// ------------------------------------------------------------------------

#[tokio::test]
#[ignore = "Requires actual RTSP server"]
async fn test_pipe_start_with_rtsp_input() {
    let config = PipeConfig::builder()
        .input_url("rtsp://localhost:8554/test")
        .add_remux_output("rtmp://localhost:1935/live/out", "flv")
        .build();

    let pipe = Arc::new(Pipe::new(config));
    let pipe_clone = pipe.clone();

    // Start pipe in background. The caller supplies demux options — force TCP
    // transport for this RTSP input.
    let handle = tokio::spawn(async move {
        pipe_clone
            .start(Some(HashMap::from([(
                "rtsp_transport".to_string(),
                "tcp".to_string(),
            )])))
            .await;
    });

    // Wait a bit then cancel
    tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
    pipe.cancel();

    handle.await.unwrap();
}

/// Isolates the ASR audio tap: a no-output file pipe must still deliver decoded
/// audio via `subscribe_audio`. Reproduces the nvr smoke scenario without sherpa
/// or ZLM. NOTE: a file input floods frames as fast as possible, so a slow
/// consumer legitimately sees `Lagged` — the loop must continue on it (as the
/// real tap does), not break.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires ffmpeg libs + e2e/test.mp4"]
async fn test_subscribe_audio_delivers_frames() {
    use std::time::Duration;

    use ffmpeg_bus::frame::{RawFrame, RawFrameCmd};
    use tokio::sync::broadcast::error::RecvError;

    let media = concat!(env!("CARGO_MANIFEST_DIR"), "/../../e2e/test.mp4");

    // No-output pipe == exactly the ASR tap scenario.
    let pipe = Arc::new(Pipe::new(PipeConfig::builder().input_file(media).build()));
    {
        let p = pipe.clone();
        tokio::spawn(async move { p.start(None).await });
    }

    // subscribe_audio races startup (input demux not ready yet); retry briefly.
    let mut rx = {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            match pipe.subscribe_audio().await {
                Ok(rx) => break rx,
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e) => panic!("subscribe_audio never became ready: {e:#}"),
            }
        }
    };

    let mut audio = 0usize;
    let mut lagged = 0u64;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
            Ok(Ok(RawFrameCmd::Data(RawFrame::Audio(_)))) => audio += 1,
            Ok(Ok(RawFrameCmd::Data(RawFrame::Video(_)))) => {}
            Ok(Ok(RawFrameCmd::EOF)) => break,
            Ok(Err(RecvError::Lagged(n))) => lagged += n, // keep going, like the real tap
            Ok(Err(RecvError::Closed)) => break,
            Err(_) => break, // 3s gap => stream ended
        }
    }
    pipe.cancel();

    eprintln!("[tap] audio frames = {audio}, dropped-by-lag = {lagged}");
    assert!(
        audio > 0,
        "subscribe_audio delivered no audio frames (lagged={lagged})"
    );
}

#[tokio::test]
#[ignore = "Requires actual media file"]
async fn test_pipe_raw_frame_output() {
    let sink = Arc::new(RawSinkSource::new());
    let sink_clone = sink.clone();

    let config = PipeConfig::builder()
        .input_url("test_video.mp4")
        .add_raw_frame_output(sink)
        .build();

    let pipe = Arc::new(Pipe::new(config));
    let pipe_clone = pipe.clone();

    // Start pipe in background (file input needs no demux options)
    let handle = tokio::spawn(async move {
        pipe_clone.start(None).await;
    });

    // Try to receive some frames
    use futures::StreamExt;
    let mut stream = RawSinkSource::as_stream(sink_clone);
    let mut frame_count = 0;

    while let Some(_frame) = stream.next().await {
        frame_count += 1;
        if frame_count >= 10 {
            break;
        }
    }

    pipe.cancel();
    handle.await.unwrap();

    assert!(frame_count > 0, "Should have received at least one frame");
}

#[test]
fn test_audio_encode_params_reach_ffmpeg_bus() {
    let audio = EncodeConfig {
        codec: "aac".to_string(),
        sample_rate: Some(48000),
        channels: Some(2),
        audio_bitrate: Some(128_000),
        ..Default::default()
    };
    let config = OutputConfig::new(
        OutputDest::Network {
            url: "rtmp://localhost/live/s".to_string(),
            format: "flv".to_string(),
        },
        None,
    )
    .with_audio()
    .with_audio_encode(audio);

    let fb: Option<ffmpeg_bus::bus::OutputConfig> = config.into();
    let fb = fb.expect("network output maps to an ffmpeg-bus output");
    let e = fb.audio_encode.expect("audio_encode is forwarded");
    assert_eq!(e.codec, "aac");
    assert_eq!(e.sample_rate, Some(48000));
    assert_eq!(e.channels, Some(2));
    assert_eq!(e.audio_bitrate, Some(128_000));
    assert!(fb.include_audio);
}

/// A full raw sink drops frames instead of ending the forwarder (which would
/// make the Pipe tear the whole session down).
#[tokio::test]
async fn test_full_raw_sink_does_not_end_forwarder() {
    use ffmpeg_bus::frame::VideoFrame;
    use futures::StreamExt;

    let sink = Arc::new(RawSinkSource::with_capacity(1));
    let frames: Vec<Option<VideoFrame>> = (0..5)
        .map(|_| Some(VideoFrame::new(vec![1, 2, 3], 2, 2, 0, 0, 0, true, 27)))
        .collect();
    // Five frames, then a stream that stays open (a live source).
    let stream: ffmpeg_bus::bus::VideoRawFrameStream =
        Box::pin(futures::stream::iter(frames).chain(futures::stream::pending()));
    let forwarder = tokio::spawn(super::forward_frame_stream_to_sink(
        stream,
        Arc::clone(&sink),
    ));

    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        !forwarder.is_finished(),
        "forwarder must keep running while the stream is open"
    );
    // The sink got what fit; the rest was dropped, not fatal.
    let first = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        RawSinkSource::as_stream(Arc::clone(&sink)).next(),
    )
    .await;
    assert!(matches!(first, Ok(Some(_))));
    forwarder.abort();
}

#[tokio::test]
async fn test_failed_input_open_ends_pipe_without_cancel() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let pipe = Pipe::new(PipeConfig {
        input: InputConfig::Network {
            url: format!("tcp://{addr}"),
        },
        outputs: vec![OutputConfig::new(
            OutputDest::RawFrame {
                sink: Arc::new(RawSinkSource::new()),
            },
            None,
        )],
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), pipe.start(None))
            .await
            .is_ok(),
        "failed input was left waiting for cancellation"
    );
    assert!(!pipe.is_started());
    assert!(pipe.subscribe_video().await.is_err());
}

#[tokio::test]
async fn prop_demuxed_sink_rejection_count_matches_failed_outputs() {
    use ffmpeg_bus::bus::{OutputAvType, VideoRawFrameStream};
    use ffmpeg_bus::stream::AvStream;
    use std::sync::atomic::{AtomicUsize, Ordering};

    ffmpeg_bus::init().unwrap();

    struct CountingSink {
        rejected: AtomicUsize,
    }

    impl crate::DemuxedSink for CountingSink {
        fn start(
            &self,
            _av: AvStream,
            _stream: VideoRawFrameStream,
        ) -> tokio::task::JoinHandle<()> {
            tokio::spawn(async {})
        }

        fn on_rejected(&self) {
            self.rejected.fetch_add(1, Ordering::SeqCst);
        }
    }

    for count in 1..=4usize {
        let sinks: Vec<Arc<CountingSink>> = (0..count)
            .map(|_| {
                Arc::new(CountingSink {
                    rejected: AtomicUsize::new(0),
                })
            })
            .collect();
        let outputs: Vec<OutputConfig> = sinks
            .iter()
            .map(|s| {
                OutputConfig::new(
                    OutputDest::Demuxed {
                        sink: Arc::clone(s) as Arc<dyn crate::DemuxedSink>,
                    },
                    None,
                )
                .with_av_type(OutputAvType::Audio)
            })
            .collect();
        let pipe = Pipe::new(PipeConfig {
            input: InputConfig::Device {
                display: "testsrc=size=64x64:rate=10:duration=0.2".to_string(),
                format: "lavfi".to_string(),
            },
            outputs,
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), pipe.start(None))
            .await
            .expect("pipe with all rejected outputs must unwind without hanging");
        for (idx, sink) in sinks.iter().enumerate() {
            assert_eq!(
                sink.rejected.load(Ordering::SeqCst),
                1,
                "count={count}, sink={idx} should be notified once on rejection"
            );
        }
        assert!(!pipe.is_started());
    }
}

#[tokio::test]
async fn test_cancel_interrupts_input_probe() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let pipe = Arc::new(Pipe::new(PipeConfig {
        input: InputConfig::Network {
            url: format!("tcp://{addr}"),
        },
        outputs: vec![OutputConfig::new(
            OutputDest::RawFrame {
                sink: Arc::new(RawSinkSource::new()),
            },
            None,
        )],
    }));
    let running = Arc::clone(&pipe);
    let mut task = tokio::spawn(async move { running.start(None).await });
    let (connection, _) =
        tokio::time::timeout(std::time::Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
    // Keep the peer open without supplying a stream header: probing must stop
    // through cancellation, rather than because the peer closes the connection.
    pipe.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await;
    drop(connection);
    if result.is_err() {
        let _ = task.await;
    }
    assert!(
        result.is_ok(),
        "cancellation did not interrupt input probing"
    );
    assert!(!pipe.is_started());
    assert!(pipe.subscribe_video().await.is_err());
}
