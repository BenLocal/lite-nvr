use super::*;
use crate::detect::hub::DetectHub;
use ffmpeg_bus::frame::RawFrameCmd;
use nvr_detect::{BBox, Detection, Detector};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// A hub with a `'static` lifetime, as `tap::run` requires. Leaked on purpose:
/// each test needs its own isolated hub, and the global `OnceLock` one can only
/// be installed once per process.
fn leaked_hub() -> &'static DetectHub {
    Box::leak(Box::new(DetectHub::new_for_test(
        vec![],
        std::path::PathBuf::from("."),
        500,
    )))
}

struct Fake(String);
impl Detector for Fake {
    fn name(&self) -> &str {
        &self.0
    }
    fn detect(&self, _rgb: &[u8], _w: u32, _h: u32) -> anyhow::Result<Vec<Detection>> {
        Ok(vec![Detection {
            class_id: 0,
            label: "person".into(),
            bbox: BBox {
                x1: 0.0,
                y1: 0.0,
                x2: 1.0,
                y2: 1.0,
            },
            confidence: 0.9,
        }])
    }
}

fn det(conf: f32) -> Detection {
    Detection {
        class_id: 0,
        label: "obj".to_string(),
        bbox: BBox {
            x1: 0.0,
            y1: 0.0,
            x2: 1.0,
            y2: 1.0,
        },
        confidence: conf,
    }
}

#[test]
fn min_confidence_drops_low_scores() {
    let models = vec![ModelResult {
        name: "m".to_string(),
        infer_ms: 1.0,
        detections: vec![det(0.9), det(0.3), det(0.5)],
        error: None,
    }];
    let models = super::filter_min_confidence(models, 0.5);
    let confs: Vec<f32> = models[0].detections.iter().map(|d| d.confidence).collect();
    assert_eq!(confs, vec![0.9, 0.5]);
}

#[test]
fn min_confidence_zero_is_noop() {
    let models = vec![ModelResult {
        name: "m".to_string(),
        infer_ms: 1.0,
        detections: vec![det(0.1)],
        error: None,
    }];
    let models = super::filter_min_confidence(models, 0.0);
    assert_eq!(models[0].detections.len(), 1);
}

#[tokio::test]
async fn fanout_runs_every_detector_concurrently() {
    let dets: Vec<Arc<dyn Detector>> = vec![Arc::new(Fake("a".into())), Arc::new(Fake("b".into()))];
    let rgb = Arc::new(vec![0u8; 3]);
    let results = fanout(&dets, rgb, 1, 1).await;

    assert_eq!(results.len(), 2);
    let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
    assert!(names.contains(&"a") && names.contains(&"b"));
    assert!(results.iter().all(|r| r.detections.len() == 1));
    assert!(results.iter().all(|r| r.error.is_none()));
}

#[tokio::test]
async fn tap_frees_its_registration_when_the_device_drops_the_stream() {
    // Device disconnect tears down the pipe, so the frame sender is dropped and
    // `recv` yields `Closed`. The tap ends without anyone calling `unregister`.
    let hub = leaked_hub();
    let (tx, rx) = tokio::sync::broadcast::channel(4);
    let cancel = CancellationToken::new();
    let epoch = hub.register("cam1", cancel.clone()).expect("register");

    drop(tx);
    run(
        "cam1".to_string(),
        vec![],
        rx,
        1000,
        hub,
        epoch,
        cancel,
        0.0,
    )
    .await;

    assert!(
        !hub.is_running("cam1"),
        "dead tap left a zombie registration"
    );
    // Which is what makes a restart on reconnect possible.
    assert!(hub.register("cam1", CancellationToken::new()).is_some());
}

#[tokio::test]
async fn tap_frees_its_registration_on_stream_eof() {
    let hub = leaked_hub();
    let (tx, rx) = tokio::sync::broadcast::channel(4);
    let cancel = CancellationToken::new();
    let epoch = hub.register("cam1", cancel.clone()).expect("register");

    assert!(tx.send(RawFrameCmd::EOF).is_ok());
    run(
        "cam1".to_string(),
        vec![],
        rx,
        1000,
        hub,
        epoch,
        cancel,
        0.0,
    )
    .await;

    assert!(
        !hub.is_running("cam1"),
        "dead tap left a zombie registration"
    );
}

#[tokio::test]
async fn cancelled_tap_does_not_evict_its_replacement() {
    // `unregister` already cleared the slot and a new tap took it over. The
    // cancelled tap's own cleanup must not tear that replacement down.
    let hub = leaked_hub();
    let (_tx, rx) = tokio::sync::broadcast::channel(4);
    let cancel = CancellationToken::new();
    let epoch = hub.register("cam1", cancel.clone()).expect("register");

    assert!(hub.unregister("cam1")); // fires `cancel`
    let replacement = CancellationToken::new();
    hub.register("cam1", replacement.clone())
        .expect("replacement registers");

    run(
        "cam1".to_string(),
        vec![],
        rx,
        1000,
        hub,
        epoch,
        cancel,
        0.0,
    )
    .await;

    assert!(hub.is_running("cam1"), "replacement tap was evicted");
    assert!(!replacement.is_cancelled());
}

#[tokio::test]
async fn cancelled_tap_during_inference_does_not_store_stale_result() {
    struct BlockingDetector {
        started: Arc<tokio::sync::Notify>,
        gate: Arc<std::sync::Condvar>,
        done: Arc<std::sync::Mutex<bool>>,
    }
    impl Detector for BlockingDetector {
        fn name(&self) -> &str {
            "blocking"
        }
        fn detect(&self, _rgb: &[u8], _w: u32, _h: u32) -> anyhow::Result<Vec<Detection>> {
            self.started.notify_one();
            let mut done = self.done.lock().unwrap();
            while !*done {
                done = self.gate.wait(done).unwrap();
            }
            Ok(vec![det(0.95)])
        }
    }

    let hub = leaked_hub();
    let (tx, rx) = tokio::sync::broadcast::channel(4);
    let cancel = CancellationToken::new();
    let epoch = hub.register("cam1", cancel.clone()).expect("register");

    let started = Arc::new(tokio::sync::Notify::new());
    let gate = Arc::new(std::sync::Condvar::new());
    let done = Arc::new(std::sync::Mutex::new(false));
    let detector: Arc<dyn Detector> = Arc::new(BlockingDetector {
        started: started.clone(),
        gate: gate.clone(),
        done: done.clone(),
    });

    let task = tokio::spawn(run(
        "cam1".to_string(),
        vec![detector],
        rx,
        0,
        hub,
        epoch,
        cancel.clone(),
        0.0,
    ));

    let mut frame = ffmpeg_next::frame::Video::new(ffmpeg_next::format::Pixel::RGB24, 2, 2);
    frame.data_mut(0).fill(0);
    let raw = ffmpeg_bus::frame::RawFrame::Video(ffmpeg_bus::frame::RawVideoFrame::from(frame));
    assert!(tx.send(RawFrameCmd::Data(raw)).is_ok());

    tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
        .await
        .expect("detector never started");

    // Cancel while inference is in flight, then release the blocking detector.
    cancel.cancel();
    *done.lock().unwrap() = true;
    gate.notify_all();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("tap did not exit after cancel")
        .unwrap();

    assert!(
        hub.latest("cam1").is_none(),
        "stale inference result must not be stored after cancellation"
    );
}
