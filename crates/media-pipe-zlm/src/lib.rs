//! ZLMediaKit sink for [`media-pipe-core`].
//!
//! Implements [`DemuxedSink`] by forwarding a pipe's demuxed packet stream into
//! a ZLMediaKit `Media` as `Track`/`Frame`s. Video + audio tracks of one
//! `Media` are gated by a shared [`ZlmTrackCoordinator`] so `init_complete()` is
//! called once both sides have registered, or the missing-track wait expires.

use std::sync::{Arc, Mutex as SyncMutex};

use ffmpeg_bus::bsf::aac_adts_header;
use ffmpeg_bus::bus::{OutputAvType, VideoRawFrameStream};
use ffmpeg_bus::stream::AvStream;
use futures::StreamExt;
use media_pipe_core::{DemuxedSink, OutputConfig, OutputDest};
use rszlm::{
    frame::Frame as ZlmFrame,
    media::Media,
    obj::{AudioCodecArgs, CodecArgs, CodecId, Track, VideoCodecArgs},
};
use tokio::{sync::watch, task::JoinHandle};

const TRACK_INIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// A [`DemuxedSink`] that forwards demuxed packets to a ZLMediaKit `Media`.
pub struct ZlmSink {
    media: Arc<Media>,
    coordinator: Option<Arc<ZlmTrackCoordinator>>,
    av_type: OutputAvType,
}

impl ZlmSink {
    pub fn new(
        media: Arc<Media>,
        coordinator: Option<Arc<ZlmTrackCoordinator>>,
        av_type: OutputAvType,
    ) -> Self {
        Self {
            media,
            coordinator,
            av_type,
        }
    }
}

impl DemuxedSink for ZlmSink {
    fn start(&self, av: AvStream, stream: VideoRawFrameStream) -> JoinHandle<()> {
        let media = Arc::clone(&self.media);
        let coordinator = self.coordinator.clone();
        let av_type = self.av_type;
        tokio::spawn(async move {
            forward_raw_packet_stream_to_zlm(stream, av, media, coordinator, av_type).await;
        })
    }

    fn on_rejected(&self) {
        // The Pipe could not create this output (e.g. no audio in the input);
        // drop it from the coordinator's expected set so the surviving track(s)
        // can still finalize.
        if let Some(coord) = &self.coordinator {
            coord.expect_one_less();
        }
    }
}

/// Convenience: build the ZLM outputs for one `Media` — a video track plus an
/// optional audio track, sharing a coordinator. Mirrors the device pipeline.
pub fn zlm_outputs(media: Arc<Media>, include_audio: bool) -> Vec<OutputConfig> {
    let expected = if include_audio { 2 } else { 1 };
    let coordinator = ZlmTrackCoordinator::new(Arc::clone(&media), expected);
    let mut outs = vec![OutputConfig::new(
        OutputDest::Demuxed {
            sink: Arc::new(ZlmSink::new(
                Arc::clone(&media),
                Some(Arc::clone(&coordinator)),
                OutputAvType::Video,
            )),
        },
        None,
    )];
    if include_audio {
        outs.push(
            OutputConfig::new(
                OutputDest::Demuxed {
                    sink: Arc::new(ZlmSink::new(media, Some(coordinator), OutputAvType::Audio)),
                },
                None,
            )
            .with_av_type(OutputAvType::Audio),
        );
    }
    outs
}

/// Convenience: a single video `Demuxed` destination for one `Media` (no audio),
/// for callers that build the `OutputConfig` themselves (e.g. with an encode).
pub fn zlm_video_dest(media: Arc<Media>) -> OutputDest {
    let coordinator = ZlmTrackCoordinator::new(Arc::clone(&media), 1);
    OutputDest::Demuxed {
        sink: Arc::new(ZlmSink::new(media, Some(coordinator), OutputAvType::Video)),
    }
}

struct CoordState {
    expected: usize,
    registered: usize,
    completed: bool,
}

impl CoordState {
    fn should_finalize(&self) -> bool {
        !self.completed && self.registered > 0 && self.registered >= self.expected
    }

    fn mark_finalized(&mut self) -> bool {
        if self.should_finalize() {
            self.completed = true;
            true
        } else {
            false
        }
    }

    fn register_one(&mut self) -> (bool, bool) {
        if self.completed {
            return (false, false);
        }
        self.registered += 1;
        (true, self.mark_finalized())
    }

    fn reject_one(&mut self) -> bool {
        self.expected = self.expected.saturating_sub(1);
        self.mark_finalized()
    }

    fn timeout(&mut self) -> bool {
        if self.completed {
            return false;
        }
        self.expected = self.registered;
        self.mark_finalized()
    }
}

/// Batches `init_track` calls across multiple ZLM forwarders (e.g. video +
/// audio) and triggers `init_complete` once all expected tracks have registered.
/// Frame forwarders await this barrier before pushing any frame so ZLM has the
/// full SDP ready. After a bounded wait, only registered tracks are published;
/// late tracks are skipped until the pipe is rebuilt.
pub struct ZlmTrackCoordinator {
    media: Arc<Media>,
    state: SyncMutex<CoordState>,
    completed_tx: watch::Sender<bool>,
}

impl ZlmTrackCoordinator {
    pub fn new(media: Arc<Media>, expected: usize) -> Arc<Self> {
        let (tx, _rx) = watch::channel(false);
        Arc::new(Self {
            media,
            state: SyncMutex::new(CoordState {
                expected,
                registered: 0,
                completed: false,
            }),
            completed_tx: tx,
        })
    }

    /// Register `track` synchronously and return a watcher for the
    /// `init_complete` signal. `Track` is non-`Send`, so it's consumed entirely
    /// in this sync function, never crossing an await point.
    fn register_track(&self, track: Track) -> Option<watch::Receiver<bool>> {
        let rx = self.completed_tx.subscribe();
        let mut state = self.state.lock().expect("track count mutex poisoned");
        if state.completed {
            return None;
        }
        self.media.init_track(&track);
        let (_, finalize) = state.register_one();
        if finalize {
            self.media.init_complete();
            let _ = self.completed_tx.send(true);
        }
        Some(rx)
    }

    /// Drop one track from the expected set (its output was rejected by the
    /// Pipe), finalizing if the surviving tracks have all registered.
    fn expect_one_less(&self) {
        let mut state = self.state.lock().expect("track count mutex poisoned");
        if state.reject_one() {
            self.media.init_complete();
            let _ = self.completed_tx.send(true);
        }
    }

    async fn wait_complete(&self, rx: &mut watch::Receiver<bool>) {
        let wait = async {
            loop {
                if *rx.borrow_and_update() {
                    return;
                }
                if rx.changed().await.is_err() {
                    return;
                }
            }
        };
        if tokio::time::timeout(TRACK_INIT_TIMEOUT, wait)
            .await
            .is_err()
        {
            let mut state = self.state.lock().expect("track count mutex poisoned");
            if !state.completed {
                log::warn!(
                    "ZLM: track initialization timed out ({}/{} ready); publishing ready tracks",
                    state.registered,
                    state.expected
                );
                if state.timeout() {
                    self.media.init_complete();
                    let _ = self.completed_tx.send(true);
                }
            }
        }
    }
}

/// The ZLMediaKit codec for a demuxed stream, or `None` if ZLM cannot carry it.
fn zlm_codec_id(id: ffmpeg_next::codec::Id) -> Option<CodecId> {
    use ffmpeg_next::codec::Id;
    Some(match id {
        Id::H264 => CodecId::H264,
        Id::HEVC => CodecId::H265,
        Id::AAC => CodecId::AAC,
        Id::PCM_ALAW => CodecId::G711A,
        Id::PCM_MULAW => CodecId::G711U,
        Id::OPUS => CodecId::Opus,
        Id::VP8 => CodecId::VP8,
        Id::VP9 => CodecId::VP9,
        Id::AV1 => CodecId::AV1,
        Id::MJPEG => CodecId::JPEG,
        _ => return None,
    })
}

/// ZLM needs parameter sets in-band even when RTSP carries them only in SDP.
/// Reuses `scratch` to avoid per-frame allocations on AVCC or keyframe prepends.
fn video_payload_into<'a>(
    data: &'a [u8],
    is_key: bool,
    avcc: bool,
    parameter_sets: Option<&[u8]>,
    scratch: &'a mut Vec<u8>,
) -> &'a [u8] {
    let sets = parameter_sets.filter(|_| is_key);
    if !avcc && sets.is_none() {
        return data;
    }
    scratch.clear();
    if let Some(sets) = sets {
        scratch.extend_from_slice(sets);
    }
    if avcc {
        ffmpeg_bus::bsf::write_avcc_to_annexb(data, scratch);
    } else {
        scratch.extend_from_slice(data);
    }
    scratch.as_slice()
}

#[cfg(test)]
fn video_payload<'a>(
    data: &'a [u8],
    is_key: bool,
    avcc: bool,
    parameter_sets: Option<&[u8]>,
) -> std::borrow::Cow<'a, [u8]> {
    let mut scratch = Vec::new();
    match video_payload_into(data, is_key, avcc, parameter_sets, &mut scratch) {
        s if std::ptr::eq(s.as_ptr(), data.as_ptr()) && s.len() == data.len() => {
            std::borrow::Cow::Borrowed(data)
        }
        _ => std::borrow::Cow::Owned(scratch),
    }
}

/// Forward a raw (demuxed) packet stream from ffmpeg-bus to a ZLMediaKit Media.
/// Each emitted item is one raw codec frame — e.g. one AAC frame (no ADTS
/// header), or a video NALU group in Annex B (or AVCC, converted below). The
/// track uses the stream's real codec. PTS/DTS are converted to ms. Track init
/// is gated by [`ZlmTrackCoordinator`].
async fn forward_raw_packet_stream_to_zlm(
    mut stream: VideoRawFrameStream,
    av: AvStream,
    media: Arc<Media>,
    coordinator: Option<Arc<ZlmTrackCoordinator>>,
    av_type: OutputAvType,
) {
    use ffmpeg_bus::bsf::{is_annexb_packet, parameter_sets_annexb};

    let source_codec = av.parameters().id();
    if zlm_codec_id(source_codec).is_none() {
        // Give up on this track only: let the other track(s) finalize, and
        // keep consuming so the Pipe does not see this output end and tear
        // the whole session (video included) down.
        log::error!(
            "ZLM: {:?} codec {:?} is not supported by ZLMediaKit; track skipped",
            av_type,
            source_codec
        );
        if let Some(coord) = &coordinator {
            coord.expect_one_less();
        }
        while stream.next().await.is_some() {}
        return;
    }
    // `CodecId` is neither Copy nor Clone: map afresh per use.
    let make_codec_id = || zlm_codec_id(source_codec).unwrap_or(CodecId::H264);
    let is_nal_video = matches!(
        source_codec,
        ffmpeg_next::codec::Id::H264 | ffmpeg_next::codec::Id::HEVC
    );
    let parameter_sets = parameter_sets_annexb(av.parameters());

    let default_width = av.width();
    let default_height = av.height();
    let default_fps = av.fps();
    let audio_sample_rate = av.sample_rate();
    let audio_channels = av.channels();
    let time_base = av.time_base();
    let aac_extradata = (source_codec == ffmpeg_next::codec::Id::AAC)
        .then(|| ffmpeg_bus::bsf::get_extradata(av.parameters()).map(|b| b.to_vec()))
        .flatten();
    let mut invalid_aac_reported = false;
    let mut track_initialized = false;
    let mut needs_conversion = false;
    let mut conversion_checked = false;
    let mut scratch = Vec::new();

    while let Some(opt) = stream.next().await {
        let Some(frame) = opt else { continue };

        if !track_initialized {
            // Build + register Track in a sync block so the non-`Send` Track is
            // dropped before any `.await` (track holds a raw FFI pointer).
            let mut completion_rx = {
                let track = match av_type {
                    OutputAvType::Video => {
                        let w = if frame.width > 0 {
                            frame.width as i32
                        } else {
                            default_width as i32
                        };
                        let h = if frame.height > 0 {
                            frame.height as i32
                        } else {
                            default_height as i32
                        };
                        log::info!(
                            "ZLM: video track init ({:?} {}x{}, fps={})",
                            source_codec,
                            w,
                            h,
                            default_fps
                        );
                        Track::new(
                            make_codec_id(),
                            Some(CodecArgs::Video(VideoCodecArgs {
                                width: w,
                                height: h,
                                fps: default_fps,
                            })),
                        )
                    }
                    OutputAvType::Audio => {
                        let sr = audio_sample_rate.max(1) as i32;
                        let ch = audio_channels.max(1) as i32;
                        log::info!(
                            "ZLM: audio track init ({:?} sr={}, ch={})",
                            source_codec,
                            sr,
                            ch
                        );
                        Track::new(
                            make_codec_id(),
                            Some(CodecArgs::Audio(AudioCodecArgs {
                                sample_rate: sr,
                                channels: ch,
                            })),
                        )
                    }
                };
                if let Some(ref coord) = coordinator {
                    coord.register_track(track)
                } else {
                    media.init_track(&track);
                    media.init_complete();
                    None
                }
                // `track` dropped here.
            };
            if let Some(ref coord) = coordinator {
                let Some(ref mut rx) = completion_rx else {
                    log::warn!("ZLM: late {:?} track skipped until pipe rebuild", av_type);
                    // Keep consuming so a late track does not tear down the pipe.
                    while stream.next().await.is_some() {}
                    return;
                };
                coord.wait_complete(rx).await;
            }
            track_initialized = true;

            if matches!(av_type, OutputAvType::Video) && is_nal_video && !conversion_checked {
                needs_conversion = !is_annexb_packet(frame.data.as_ref());
                conversion_checked = true;
                log::info!(
                    "ZLM: video format {}",
                    if needs_conversion {
                        "MP4 (AVCC) — BSF conversion enabled"
                    } else {
                        "Annex B — no conversion"
                    }
                );
            }
        }

        let pts_ms = frame.pts_ms(time_base);
        let dts_ms = frame.dts_ms(time_base);

        let data = video_payload_into(
            frame.data.as_ref(),
            frame.is_key,
            matches!(av_type, OutputAvType::Video) && needs_conversion,
            parameter_sets.as_deref(),
            &mut scratch,
        );

        if source_codec == ffmpeg_next::codec::Id::AAC
            && !(data.len() >= 7 && data[0] == 0xff && data[1] & 0xf6 == 0xf0)
        {
            let header = aac_extradata
                .as_deref()
                .and_then(|config| aac_adts_header(config, data.len()));
            if let Some(header) = header {
                if !media.input_aac(data, dts_ms.max(0.0) as u64, Some(&header)) {
                    log::warn!("ZLM: AAC input failed (dts_ms={dts_ms})");
                }
            } else if !invalid_aac_reported {
                log::warn!("ZLM: raw AAC requires a supported AudioSpecificConfig; frame skipped");
                invalid_aac_reported = true;
            }
            continue;
        }
        let zlm_frame = ZlmFrame::new(make_codec_id(), dts_ms as u64, pts_ms as u64, data);
        if !media.input_frame(&zlm_frame) {
            log::warn!(
                "ZLM: input_frame failed (av={:?}, pts_ms={}, dts_ms={}, len={})",
                av_type,
                pts_ms,
                dts_ms,
                data.len()
            );
        }
    }

    log::info!("ZLM: {:?} stream ended", av_type);
}

#[cfg(test)]
#[path = "lib_test.rs"]
mod lib_test;
