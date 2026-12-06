use std::collections::HashMap;
use std::ffi::CString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ffmpeg_next::{Dictionary, Rational, Rescale};
use tokio_util::sync::CancellationToken;

use crate::{
    packet::{RawPacket, RawPacketCmd, RawPacketReceiver, RawPacketSender},
    stream::AvStream,
};

pub struct AvInputTask {
    cancel: CancellationToken,
    chan_cap: usize,
    raw_chan: RawPacketSender,
    /// Set once a lossless (File/Net) output exists: the reader then waits for
    /// its slowest subscriber instead of overwriting unread packets.
    lossless: Arc<AtomicBool>,
    paced: Arc<AtomicBool>,
    handle: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    traffic: std::sync::Mutex<HashMap<usize, Arc<crate::metrics::Traffic>>>,
}

impl Default for AvInputTask {
    fn default() -> Self {
        Self::new()
    }
}

impl AvInputTask {
    /// Input packet channel for compressed streams.
    pub(crate) const PACKET_CHAN_CAP: usize = 4096;
    /// Input packet channel for live raw-video streams (bounded memory, lossy).
    pub(crate) const RAW_VIDEO_LIVE_CHAN_CAP: usize = 16;
    /// Input packet channel for file/non-live raw-video streams (pairs with
    /// lossless backpressure).
    pub(crate) const RAW_VIDEO_FILE_CHAN_CAP: usize = 32;

    pub fn new() -> Self {
        Self::with_capacity(Self::PACKET_CHAN_CAP)
    }

    pub fn with_capacity(chan_cap: usize) -> Self {
        let cancel = CancellationToken::new();
        let chan_cap = chan_cap.max(1);
        let (sender, _) = tokio::sync::broadcast::channel(chan_cap);

        Self {
            cancel,
            chan_cap,
            raw_chan: sender,
            lossless: Arc::new(AtomicBool::new(false)),
            paced: Arc::new(AtomicBool::new(false)),
            handle: std::sync::Mutex::new(None),
            traffic: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Switch the reader to lossless mode (one-way). A fast source (e.g. a file
    /// read in a burst) then cannot outrun subscribers and make them lag.
    pub fn set_lossless(&self) {
        self.lossless.store(true, Ordering::Relaxed);
    }

    /// A finite input sharing a real-time program must advance at playback
    /// speed instead of outrunning the program audio.
    pub fn set_paced(&self) {
        self.paced.store(true, Ordering::Relaxed);
    }

    pub async fn start(&self, mut input: AvInput) {
        let traffic: HashMap<_, _> = input
            .streams()
            .keys()
            .map(|index| (*index, Arc::new(crate::metrics::Traffic::default())))
            .collect();
        *self.traffic.lock().unwrap_or_else(|e| e.into_inner()) = traffic.clone();
        let interrupter = input.interrupter();
        let cancel_clone = self.cancel.clone();
        let chan_cap = self.chan_cap;
        let sender_clone = self.raw_chan.clone();
        let lossless = self.lossless.clone();
        let paced = self.paced.clone();
        let task = tokio::spawn(async move {
            let cancel_inner = cancel_clone.clone();
            let mut handle = tokio::task::spawn_blocking(move || {
                let mut clock: Option<(i64, Instant)> = None;
                loop {
                    if cancel_inner.is_cancelled() {
                        break;
                    }
                    match input.read() {
                        ReadOutcome::Packet(packet) => {
                            if paced.load(Ordering::Relaxed)
                                && let Some(pts) = packet.dts().or(packet.pts())
                            {
                                let us = pts.rescale(packet.time_base(), Rational(1, 1_000_000));
                                let (start, instant) = *clock.get_or_insert((us, Instant::now()));
                                let delay = Duration::from_micros(
                                    u64::try_from(us.saturating_sub(start)).unwrap_or(0),
                                );
                                while !cancel_inner.is_cancelled() && instant.elapsed() < delay {
                                    std::thread::sleep(
                                        delay
                                            .saturating_sub(instant.elapsed())
                                            .min(Duration::from_millis(2)),
                                    );
                                }
                            }
                            if let Some(counter) = traffic.get(&packet.index()) {
                                counter.record(packet.packet().size());
                            }
                            Self::send_packet(
                                &sender_clone,
                                chan_cap,
                                &lossless,
                                &cancel_inner,
                                RawPacketCmd::Data(packet),
                            );
                        }
                        // Nothing ready yet (some devices): retry, staying
                        // responsive to cancellation.
                        ReadOutcome::Again => std::thread::sleep(Duration::from_millis(2)),
                        outcome @ (ReadOutcome::End | ReadOutcome::Failed(_)) => {
                            // A read error (camera gone, network timeout or
                            // reset) ends the stream like EOF does, so
                            // downstream finalizes and the session can be
                            // restarted instead of hanging on a dead input.
                            if let ReadOutcome::Failed(e) = outcome {
                                log::warn!("input read failed ({e}); ending the stream");
                            }
                            log::info!("end of read input stream:");
                            for (index, stream) in input.streams.iter() {
                                log::info!(
                                    "stream index: {}, stream id: {:#?}, time_base: {:#?}",
                                    index,
                                    stream.parameters().id(),
                                    stream.time_base()
                                );
                            }
                            Self::send_packet(
                                &sender_clone,
                                chan_cap,
                                &lossless,
                                &cancel_inner,
                                RawPacketCmd::EOF,
                            );
                            break;
                        }
                    }
                }

                drop(sender_clone);
            });

            tokio::select! {
                _ = &mut handle => {
                    log::info!("read input packet task finished");
                    cancel_clone.cancel();
                }
                _ = cancel_clone.cancelled() => {
                    // Abort a read blocked on a silent source, or the reader
                    // (and process shutdown) would wait on it indefinitely.
                    interrupter.interrupt();
                    let _ = handle.await;
                    log::info!("read input packet task cancelled");
                }
            }
        });
        *self.handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
    }

    /// EOF occupies a slot too: apply the same lossless backpressure as data
    /// so it cannot evict an unread packet from a full queue.
    fn send_packet(
        sender: &RawPacketSender,
        chan_cap: usize,
        lossless: &AtomicBool,
        cancel: &CancellationToken,
        packet: RawPacketCmd,
    ) {
        if lossless.load(Ordering::Relaxed) {
            while sender.len() >= chan_cap && sender.receiver_count() > 0 && !cancel.is_cancelled()
            {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if !cancel.is_cancelled() {
            let _ = sender.send(packet);
        }
    }

    pub(crate) fn traffic(&self, index: usize) -> crate::metrics::TrafficMetrics {
        self.traffic
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&index)
            .map(|t| t.snapshot())
            .unwrap_or_default()
    }

    pub fn subscribe(&self) -> RawPacketReceiver {
        self.raw_chan.subscribe()
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }

    pub async fn stop_and_join(&self) {
        self.stop();
        let task = self.handle.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }

    /// Whether the reader waits for its slowest subscriber (see `set_lossless`).
    pub(crate) fn is_lossless(&self) -> bool {
        self.lossless.load(Ordering::Relaxed)
    }

    pub(crate) fn capacity(&self) -> usize {
        self.chan_cap
    }

    #[cfg(test)]
    pub(crate) fn sender(&self) -> &RawPacketSender {
        &self.raw_chan
    }

    /// Still reading (or not yet started). The reader cancels itself at EOF.
    pub(crate) fn is_running(&self) -> bool {
        !self.cancel.is_cancelled()
    }
}

impl Drop for AvInputTask {
    /// Request cancellation; owners must join before reopening its device.
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Result of one [`AvInput::read`].
pub enum ReadOutcome {
    Packet(RawPacket),
    /// Nothing available yet (EAGAIN): try again.
    Again,
    /// End of stream.
    End,
    /// The read failed (I/O error, timeout, connection reset, ...).
    Failed(ffmpeg_next::Error),
}

/// Flags FFmpeg's interrupt callback polls during blocking I/O (open, read).
/// Set, they make the blocked call return `AVERROR_EXIT` right away.
#[derive(Default)]
struct InterruptState {
    /// This input was stopped (see [`Interrupter`]).
    local: AtomicBool,
    /// Owner-wide stop (e.g. the whole bus shutting down mid-open).
    external: Option<Arc<AtomicBool>>,
}

impl InterruptState {
    fn interrupted(&self) -> bool {
        self.local.load(Ordering::Relaxed)
            || self
                .external
                .as_ref()
                .is_some_and(|f| f.load(Ordering::Relaxed))
    }
}

extern "C" fn interrupt_callback(opaque: *mut std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: `opaque` is the `InterruptState` owned by the `AvInput` whose
    // format context calls us; `AvInput` drops that context before the state
    // (field order), so the pointer is valid for every call.
    let state = unsafe { &*(opaque as *const InterruptState) };
    std::ffi::c_int::from(state.interrupted())
}

/// Handle that aborts an [`AvInput`]'s blocking I/O from another thread.
#[derive(Clone)]
pub struct Interrupter(Arc<InterruptState>);

impl Interrupter {
    pub fn interrupt(&self) {
        self.0.local.store(true, Ordering::Relaxed);
    }
}

#[cfg(feature = "rockchip")]
fn parse_capture_frame_rate(value: &str) -> Option<ffmpeg_next::Rational> {
    if let Some((num, den)) = value.split_once('/') {
        let num = num.parse::<i32>().ok()?;
        let den = den.parse::<i32>().ok()?;
        return (num > 0 && den > 0).then_some(ffmpeg_next::Rational(num, den));
    }
    let value = value.parse::<f64>().ok()?;
    if !value.is_finite() || value <= 0.0 || value > f64::from(i32::MAX) {
        return None;
    }
    let rate = ffmpeg_next::Rational::from(value);
    (rate.numerator() > 0 && rate.denominator() > 0).then_some(rate)
}

#[cfg(feature = "rockchip")]
fn capture_frame_rate(
    detected: ffmpeg_next::Rational,
    time_base: ffmpeg_next::Rational,
    requested: ffmpeg_next::Rational,
) -> ffmpeg_next::Rational {
    // Some Rockchip demuxers invert the requested rate when G_PARM fails;
    // with no rate they may infer the timestamp clock (1 MHz) as the FPS.
    if detected.numerator() <= 0
        || detected.denominator() <= 0
        || detected == requested.invert()
        || (time_base == ffmpeg_next::Rational(1, 1_000_000) && detected == time_base.invert())
    {
        requested
    } else {
        detected
    }
}

/// Whether the opened input needs `avformat_find_stream_info`. ALSA's header
/// already gives the whole stream description, and on a silent capture card
/// (no clock, e.g. an HDMI-in with no audio) the nonblocking probe gets
/// nothing but EAGAIN and retries without pausing: one core spinning forever
/// and the open never finishing.
fn needs_stream_probe(format: Option<&str>) -> bool {
    format != Some("alsa")
}

/// Ends a capture that stops delivering. rk_hdmirx keeps streaming but never
/// delivers again after the HDMI signal drops and relocks, and an HDMI-in
/// ALSA PCM started before any audio arrives stays empty once audio starts;
/// both only resume when reopened, so the stream is ended for the owner to
/// reopen the device.
struct Stall {
    limit: Duration,
    last: Option<Instant>,
}

impl Stall {
    /// A live capture delivers well within this; a fresh rk_hdmirx stream
    /// starts in about 0.6s.
    const CAPTURE_LIMIT: Duration = Duration::from_secs(5);
    /// An HDMI-in with no audio stays silent indefinitely, and each reopen
    /// costs a few log lines; audio that starts later is picked up within
    /// this (plus the owner's reopen delay).
    const AUDIO_LIMIT: Duration = Duration::from_secs(30);

    fn new(limit: Duration) -> Self {
        Self { limit, last: None }
    }

    /// Pass `outcome` through, turning a run of `Again` longer than the limit
    /// (counted from the first read or the last packet) into `End`.
    fn check(&mut self, outcome: ReadOutcome, now: Instant) -> ReadOutcome {
        let last = *self.last.get_or_insert(now);
        match outcome {
            ReadOutcome::Packet(_) => self.last = Some(now),
            ReadOutcome::Again if now.duration_since(last) > self.limit => {
                log::warn!(
                    "capture delivered no frame for {:?}; ending the stream",
                    self.limit
                );
                return ReadOutcome::End;
            }
            _ => {}
        }
        outcome
    }
}

fn is_v4l2(format: Option<&str>) -> bool {
    matches!(format, Some("v4l2" | "video4linux2"))
}

/// How long an input may go without delivering before [`Stall`] ends it;
/// `None` for inputs that are not watched.
fn stall_limit(format: Option<&str>) -> Option<Duration> {
    if is_v4l2(format) {
        Some(Stall::CAPTURE_LIMIT)
    } else if format == Some("alsa") {
        Some(Stall::AUDIO_LIMIT)
    } else {
        None
    }
}

/// Where packets come from: an FFmpeg demuxer, or (Rockchip) a V4L2 capture
/// whose buffers are exported as DMABUFs for the hardware encoder.
enum Source {
    Ffmpeg(ffmpeg_next::format::context::Input),
    #[cfg(feature = "rockchip")]
    Dmabuf(crate::v4l2_dmabuf::DmabufCapture),
}

pub struct AvInput {
    // Field order matters: `inner` (the format context, which may call the
    // interrupt callback) must drop before `interrupt`.
    inner: Source,
    streams: HashMap<usize, AvStream>,
    interrupt: Arc<InterruptState>,
    stall: Option<Stall>,
}

impl AvInput {
    /// Resolve input format by name (e.g. "x11grab", "v4l2") via FFmpeg's av_find_input_format.
    fn find_input_format(name: &str) -> anyhow::Result<ffmpeg_next::format::format::Input> {
        let cname = CString::new(name)
            .map_err(|e| anyhow::anyhow!("invalid format name {:?}: {}", name, e))?;
        let ptr = unsafe { ffmpeg_next::ffi::av_find_input_format(cname.as_ptr()) };
        if ptr.is_null() {
            return Err(anyhow::anyhow!("input format not found: {}", name));
        }
        Ok(unsafe { ffmpeg_next::format::format::Input::wrap(ptr as *mut _) })
    }

    pub fn new(
        url: &str,
        format: Option<&str>,
        options: Option<Dictionary>,
    ) -> anyhow::Result<Self> {
        Self::open(url, format, options, None)
    }

    /// Open `url` with an interrupt callback, so the (possibly long) open and
    /// every later read can be aborted: by [`AvInput::interrupter`], or when
    /// `external` is set (an owner-wide stop flag).
    pub fn open(
        url: &str,
        format: Option<&str>,
        options: Option<Dictionary>,
        external: Option<Arc<AtomicBool>>,
    ) -> anyhow::Result<Self> {
        let interrupt = Arc::new(InterruptState {
            local: AtomicBool::new(false),
            external,
        });
        #[cfg(feature = "rockchip")]
        let capture_rate = options
            .as_ref()
            .and_then(|o| o.get("framerate"))
            .and_then(parse_capture_frame_rate);
        let fmt = format.map(Self::find_input_format).transpose()?;
        let url_c =
            CString::new(url).map_err(|e| anyhow::anyhow!("invalid url {:?}: {}", url, e))?;
        // SAFETY: standard avformat_open_input sequence. The context is
        // allocated here so the interrupt callback is in place before any
        // I/O; on open failure FFmpeg frees it, on probe failure we close it.
        // The callback's opaque points into `interrupt`, which outlives the
        // context (see the field order of `AvInput`).
        let input = unsafe {
            let mut ps = ffmpeg_next::ffi::avformat_alloc_context();
            if ps.is_null() {
                anyhow::bail!("avformat_alloc_context failed");
            }
            // V4L2/ALSA blocking device reads do not poll the interrupt callback.
            // Nonblocking reads return EAGAIN so probing/reading can observe stop.
            if matches!(format, Some("v4l2" | "video4linux2" | "alsa")) {
                (*ps).flags |= ffmpeg_next::ffi::AVFMT_FLAG_NONBLOCK;
            }
            (*ps).interrupt_callback = ffmpeg_next::ffi::AVIOInterruptCB {
                callback: Some(interrupt_callback),
                opaque: Arc::as_ptr(&interrupt) as *mut std::ffi::c_void,
            };
            let mut opts = options.map_or(std::ptr::null_mut(), |o| o.disown());
            let res = ffmpeg_next::ffi::avformat_open_input(
                &mut ps,
                url_c.as_ptr(),
                fmt.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
                &mut opts,
            );
            // Leftover (unused) options are ours to free.
            drop(Dictionary::own(opts));
            if res < 0 {
                return Err(ffmpeg_next::Error::from(res).into());
            }
            if needs_stream_probe(format) {
                let res = ffmpeg_next::ffi::avformat_find_stream_info(ps, std::ptr::null_mut());
                if res < 0 {
                    ffmpeg_next::ffi::avformat_close_input(&mut ps);
                    return Err(ffmpeg_next::Error::from(res).into());
                }
            }
            ffmpeg_next::format::context::Input::wrap(ps)
        };

        let mut streams = HashMap::new();
        for stream in input.streams() {
            let description = AvStream::from(stream);
            #[cfg(feature = "rockchip")]
            let description = if is_v4l2(format)
                && description.is_video()
                && let Some(requested) = capture_rate
            {
                let rate =
                    capture_frame_rate(description.rate(), description.time_base(), requested);
                AvStream::new(
                    description.index(),
                    description.parameters().clone(),
                    description.time_base(),
                    rate,
                )
            } else {
                description
            };
            streams.insert(description.index(), description);
        }

        Ok(Self {
            inner: Source::Ffmpeg(input),
            streams,
            interrupt,
            stall: stall_limit(format).map(Stall::new),
        })
    }

    /// Open a V4L2 capture device with DMABUF-exported buffers (Rockchip).
    /// Errors explain why the device cannot use it; callers then fall back to
    /// [`Self::open`]. `options` may carry the requested `framerate`.
    #[cfg(feature = "rockchip")]
    pub(crate) fn open_v4l2_dmabuf(
        device: &str,
        options: Option<&HashMap<String, String>>,
    ) -> anyhow::Result<Self> {
        let rate = options
            .and_then(|o| o.get("framerate"))
            .and_then(|value| parse_capture_frame_rate(value));
        let capture = crate::v4l2_dmabuf::DmabufCapture::open(device, rate)?;
        let stream = capture.stream().clone();
        Ok(Self {
            inner: Source::Dmabuf(capture),
            streams: HashMap::from([(stream.index(), stream)]),
            interrupt: Arc::new(InterruptState {
                local: AtomicBool::new(false),
                external: None,
            }),
            stall: Some(Stall::new(Stall::CAPTURE_LIMIT)),
        })
    }

    /// Counter of frames a DMABUF capture dropped because its buffers were
    /// held downstream; `None` for FFmpeg inputs.
    pub(crate) fn capture_drops(&self) -> Option<Arc<std::sync::atomic::AtomicU64>> {
        match &self.inner {
            Source::Ffmpeg(_) => None,
            #[cfg(feature = "rockchip")]
            Source::Dmabuf(capture) => Some(capture.drops()),
        }
    }

    /// A handle to abort this input's blocking I/O (e.g. a read stuck on a
    /// silent network source) from another thread.
    pub fn interrupter(&self) -> Interrupter {
        Interrupter(self.interrupt.clone())
    }

    pub fn streams(&self) -> &HashMap<usize, AvStream> {
        &self.streams
    }

    /// Read one packet. Unlike ffmpeg-next's `packets()` iterator, which
    /// retries every non-EOF error forever inside `next()` (so a dead RTSP
    /// camera hangs the reader, unable to even see cancellation), errors are
    /// reported to the caller.
    pub fn read(&mut self) -> ReadOutcome {
        let outcome = self.read_source();
        match &mut self.stall {
            Some(stall) => stall.check(outcome, Instant::now()),
            None => outcome,
        }
    }

    fn read_source(&mut self) -> ReadOutcome {
        #[cfg(not(feature = "rockchip"))]
        let Source::Ffmpeg(input) = &mut self.inner;
        #[cfg(feature = "rockchip")]
        let input = match &mut self.inner {
            Source::Ffmpeg(input) => input,
            Source::Dmabuf(capture) => return capture.read(),
        };
        let mut packet = ffmpeg_next::Packet::empty();
        match packet.read(input) {
            Ok(()) => {
                let time_base = input
                    .stream(packet.stream())
                    .map(|s| s.time_base())
                    // A packet's stream always exists; 0/1 is a never-hit fallback.
                    .unwrap_or(ffmpeg_next::Rational(0, 1));
                ReadOutcome::Packet((packet, time_base).into())
            }
            Err(ffmpeg_next::Error::Eof) => ReadOutcome::End,
            Err(ffmpeg_next::Error::Other { errno })
                if errno == ffmpeg_next::util::error::EAGAIN =>
            {
                ReadOutcome::Again
            }
            Err(e) => ReadOutcome::Failed(e),
        }
    }

    /// One packet, or `None` at end of stream or on a read error (retrying
    /// only "try again"). Convenience for synchronous callers.
    pub fn read_packet(&mut self) -> Option<RawPacket> {
        loop {
            match self.read() {
                ReadOutcome::Packet(packet) => return Some(packet),
                ReadOutcome::Again => std::thread::sleep(Duration::from_millis(1)),
                ReadOutcome::End | ReadOutcome::Failed(_) => return None,
            }
        }
    }
}

#[cfg(test)]
#[path = "input_test.rs"]
mod input_test;
