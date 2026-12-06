//! The on-demand bridge: owns the GbServer, the stream map, and the live
//! sessions. ZLM hooks call `handle_media_not_found`/`handle_media_no_reader`.

use std::collections::HashMap;
use std::sync::Mutex;

use gb28181::{GbServer, MediaSession, MediaSpec, SsrcKind, StreamType, Transport};

use crate::gb::receiver::{MediaReceiver, ReceiverHandle};
use crate::gb::stream_map::StreamMap;
use crate::zlm::cmd::ZlmControl;
use crate::zlm::media_cache::MediaCache;

/// A live pull: the ZLM receiver (kept alive) plus the GB media dialog.
struct ActiveSession {
    session_id: u64,
    _receiver: Box<dyn ReceiverHandle>,
    session: MediaSession,
    forwarder: Option<(
        tokio_util::sync::CancellationToken,
        tokio::task::JoinHandle<()>,
    )>,
    source_id: String,
}

const DEFAULT_TCP_ACTIVE_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(test)]
type ReaderCountProbe = std::sync::Arc<dyn Fn(&str) -> i32 + Send + Sync>;

pub struct GbBridge {
    server: GbServer,
    media_ip: String,
    receiver: Box<dyn MediaReceiver>,
    streams: StreamMap,
    active: Mutex<HashMap<String, ActiveSession>>,
    operations: crate::lifecycle::KeyedLocks,
    shutting_down: std::sync::atomic::AtomicBool,
    next_session_id: std::sync::atomic::AtomicU64,
    media_cache: MediaCache,
    control: ZlmControl,
    tcp_active_connect_timeout: std::time::Duration,
    #[cfg(test)]
    reader_count_override: Option<ReaderCountProbe>,
}

/// One row of `GET /gb/streams`: a gb stream mapping plus its live status and
/// (when live) RTP receive detail.
pub struct GbStreamStatus {
    pub stream_id: String,
    pub device_id: String,
    pub channel_id: String,
    pub transport: gb28181::Transport,
    pub live: bool,
    pub rtp: Option<rszlm::server::RtpInfo>,
}

impl GbBridge {
    pub fn new(
        server: GbServer,
        media_ip: String,
        receiver: Box<dyn MediaReceiver>,
        control: ZlmControl,
    ) -> Self {
        Self {
            server,
            media_ip,
            receiver,
            streams: StreamMap::new(),
            active: Mutex::new(HashMap::new()),
            operations: Default::default(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            next_session_id: std::sync::atomic::AtomicU64::new(1),
            media_cache: MediaCache,
            control,
            tcp_active_connect_timeout: DEFAULT_TCP_ACTIVE_CONNECT_TIMEOUT,
            #[cfg(test)]
            reader_count_override: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_tcp_active_connect_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.tcp_active_connect_timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_reader_count_probe(mut self, probe: ReaderCountProbe) -> Self {
        self.reader_count_override = Some(probe);
        self
    }

    pub fn active_session_id(&self, stream_id: &str) -> Option<u64> {
        self.active
            .lock()
            .unwrap()
            .get(stream_id)
            .map(|s| s.session_id)
    }

    fn current_reader_count(&self, stream_id: &str) -> i32 {
        #[cfg(test)]
        if let Some(probe) = &self.reader_count_override {
            return probe(stream_id);
        }
        self.media_cache.total_reader_count("rtp", stream_id)
    }

    pub fn server(&self) -> &GbServer {
        &self.server
    }

    /// Snapshot of every gb stream mapping with its live flag and, for live
    /// streams, RTP receive detail.
    pub async fn stream_status(&self) -> Vec<GbStreamStatus> {
        let mappings = self.streams.list();
        let mut out = Vec::with_capacity(mappings.len());
        for (stream_id, m) in mappings {
            let live = self.media_cache.is_live("rtp", &stream_id);
            let source = self
                .active
                .lock()
                .unwrap()
                .get(&stream_id)
                .map(|s| s.source_id.clone())
                .unwrap_or_else(|| stream_id.clone());
            let rtp = if live {
                self.control.rtp_info("rtp", &source).await
            } else {
                None
            };
            out.push(GbStreamStatus {
                stream_id,
                device_id: m.device_id,
                channel_id: m.channel_id,
                transport: m.transport,
                live,
                rtp,
            });
        }
        out
    }

    pub fn register_mapping(
        &self,
        stream_id: &str,
        device_id: &str,
        channel_id: &str,
        transport: gb28181::Transport,
    ) {
        self.streams
            .register(stream_id, device_id, channel_id, transport);
    }

    /// Update the transport of an existing stream mapping. False if absent.
    pub fn set_transport(&self, stream_id: &str, transport: gb28181::Transport) -> bool {
        self.streams.set_transport(stream_id, transport)
    }

    /// Whether `stream_id` is a gb stream, i.e. a not-found play request should
    /// wait for the pull instead of failing.
    pub fn owns_stream(&self, stream_id: &str) -> bool {
        self.streams.get(stream_id).is_some()
    }

    /// Remove the mapping and tear down any live session for it.
    pub async fn unregister_mapping(&self, stream_id: &str) {
        let _operation = self.operations.lock(stream_id).await;
        self.streams.unregister(stream_id);
        self.teardown(stream_id).await;
    }

    /// Serialize pull and teardown for this stream, including the pending
    /// INVITE. Duplicate hooks wait for the first pull and reuse its session.
    pub async fn handle_media_not_found(&self, stream_id: &str) -> bool {
        let _operation = self.operations.lock(stream_id).await;
        if self
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return false;
        }
        let Some(mapping) = self.streams.get(stream_id) else {
            return false;
        };
        if self.active.lock().unwrap().contains_key(stream_id) {
            return true; // already pulling
        }
        if let Err(e) = self.start_pull(stream_id, &mapping).await {
            log::error!("gb28181: pull for stream {stream_id} failed: {e:#}");
        }
        // Return true even on a failed pull: we own this stream, so ZLM should
        // keep waiting; nothing was inserted into `active`, so a ZLM re-fire
        // naturally retries the pull.
        true
    }

    async fn start_pull(
        &self,
        stream_id: &str,
        mapping: &crate::gb::stream_map::Mapping,
    ) -> anyhow::Result<()> {
        let transport = mapping.transport;
        let device = match crate::db::app_db_conn() {
            Ok(conn) => nvr_db::device::get(stream_id, &conn).await?,
            Err(_) => None, // protocol seam tests have no application database
        };
        let isolate = device.as_ref().is_some_and(|d| {
            crate::audiomixer::native::required(stream_id, d.config.output.as_ref())
        });
        let source_id = if isolate {
            format!("mix-source-{}", uuid::Uuid::new_v4())
        } else {
            stream_id.to_string()
        };
        let handle = self.receiver.open(&source_id, transport).await?;
        let port = handle.port();
        let (ssrc, ssrc_str) = self.server.next_ssrc(SsrcKind::Live);
        let media_addr = format!("{}:{}", self.media_ip, port).parse()?;
        let spec = MediaSpec {
            ssrc,
            ssrc_str,
            transport,
            media_addr,
            stream_type: StreamType::Play,
            negotiated_remote: None,
        };
        let session = self
            .server
            .invite_play(&mapping.device_id, &mapping.channel_id, spec)
            .await?;
        // TCP-active: now that the device answered with its media address, connect
        // out to it. UDP / TCP-passive: the device pushes to `media_addr`, nothing
        // more to do.
        if transport == Transport::TcpActive {
            let connect_err = match session.spec.negotiated_remote {
                None => Some(anyhow::anyhow!(
                    "gb28181: tcp-active pull for {stream_id} got no negotiated remote"
                )),
                Some(remote) => {
                    // Bound the active connect: if ZLM's connect callback never fires,
                    // don't pin the RtpServer + this task forever. On failure or timeout,
                    // stop the SIP session (BYE) before returning; `handle` drops to release the port.
                    match tokio::time::timeout(
                        self.tcp_active_connect_timeout,
                        handle.connect(remote),
                    )
                    .await
                    {
                        Ok(Ok(())) => None,
                        Ok(Err(err)) => Some(err),
                        Err(_) => Some(anyhow::anyhow!(
                            "gb28181: tcp-active connect timed out for {stream_id}"
                        )),
                    }
                }
            };
            if let Some(err) = connect_err {
                if let Err(bye_err) = session.stop().await {
                    log::warn!(
                        "gb28181: BYE after tcp-active failure for stream {stream_id} failed: {bye_err:#}"
                    );
                }
                return Err(err);
            }
        }
        let forwarder = if isolate {
            let device = device
                .as_ref()
                .expect("isolated receiver requires device metadata");
            let cancel = tokio_util::sync::CancellationToken::new();
            let task = crate::audiomixer::native::spawn(
                crate::audiomixer::native::NativeOutput {
                    device_id: stream_id.to_string(),
                    source_app: "rtp".to_string(),
                    source_id: source_id.clone(),
                    output_app: "rtp".to_string(),
                    record: device.record,
                    include_original: device.include_audio,
                    settings: device.config.output.clone(),
                },
                cancel.clone(),
            );
            Some((cancel, task))
        } else {
            None
        };
        let session_id = self
            .next_session_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.active.lock().unwrap().insert(
            stream_id.to_string(),
            ActiveSession {
                session_id,
                _receiver: handle,
                session,
                forwarder,
                source_id,
            },
        );
        log::info!(
            "gb28181: pulling {} channel {} -> stream {} ({:?} port {})",
            mapping.device_id,
            mapping.channel_id,
            stream_id,
            transport,
            port
        );
        Ok(())
    }

    /// ZLM `on_media_no_reader`: last viewer left — BYE and release, unless a
    /// new viewer reconnected or the session was already replaced before we
    /// acquired the stream lock.
    #[cfg(test)]
    pub(crate) async fn handle_media_no_reader(&self, stream_id: &str) {
        self.handle_media_no_reader_for_session(stream_id, None)
            .await;
    }

    pub async fn handle_media_no_reader_for_session(
        &self,
        stream_id: &str,
        expected_session_id: Option<u64>,
    ) {
        if crate::audiomixer::MIXER.has_source(stream_id) {
            return;
        }
        let _operation = self.operations.lock(stream_id).await;
        if crate::audiomixer::MIXER.has_source(stream_id) {
            return;
        }
        if let Some(expected) = expected_session_id
            && self.active_session_id(stream_id) != Some(expected)
        {
            log::debug!(
                "gb28181: skip stale no_reader for stream {stream_id} (expected session {expected})"
            );
            return;
        }
        let readers = self.current_reader_count(stream_id);
        if readers > 0 {
            log::debug!(
                "gb28181: skip teardown for stream {stream_id}, {readers} active reader(s) remain"
            );
            return;
        }
        self.teardown(stream_id).await;
    }

    pub async fn ensure_mixer_source(&self, stream_id: &str) -> anyhow::Result<()> {
        let _operation = self.operations.lock(stream_id).await;
        let mapping = self
            .streams
            .get(stream_id)
            .ok_or_else(|| anyhow::anyhow!("国标设备未登记"))?;
        let already_isolated = self
            .active
            .lock()
            .unwrap()
            .get(stream_id)
            .is_some_and(|s| s.source_id != stream_id);
        if already_isolated {
            return Ok(());
        }
        self.teardown(stream_id).await;
        self.start_pull(stream_id, &mapping).await
    }

    pub async fn refresh_program(&self, stream_id: &str) -> anyhow::Result<()> {
        let _operation = self.operations.lock(stream_id).await;
        let live = self.active.lock().unwrap().contains_key(stream_id);
        self.teardown(stream_id).await;
        if (live || crate::audiomixer::MIXER.has_source(stream_id))
            && let Some(mapping) = self.streams.get(stream_id)
        {
            self.start_pull(stream_id, &mapping).await?;
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::Release);
        // A pending pull also holds its key gate, so teardown waits for it.
        for (stream_id, _) in self.streams.list() {
            let _operation = self.operations.lock(&stream_id).await;
            self.teardown(&stream_id).await;
        }
        self.server.shutdown();
    }

    async fn teardown(&self, stream_id: &str) {
        let active = self.active.lock().unwrap().remove(stream_id);
        if let Some(mut active) = active {
            if let Some((cancel, task)) = active.forwarder.take() {
                cancel.cancel();
                let _ = task.await;
            }
            if let Err(e) = active.session.stop().await {
                log::warn!("gb28181: BYE for stream {stream_id} failed: {e:#}");
            }
            log::info!("gb28181: released stream {stream_id}");
        }
        // `_receiver` drops here, releasing the ZLM RtpServer port.
    }

    #[cfg(test)]
    pub(crate) fn is_active(&self, stream_id: &str) -> bool {
        self.active.lock().unwrap().contains_key(stream_id)
    }
}

#[cfg(test)]
#[path = "bridge_test.rs"]
mod bridge_test;
