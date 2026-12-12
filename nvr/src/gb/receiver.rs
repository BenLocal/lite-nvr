//! The media-receive seam. The bridge depends only on the `MediaReceiver` trait,
//! so pull/teardown logic is testable without ZLM.

use std::net::SocketAddr;

use async_trait::async_trait;
use gb28181::Transport;

use rszlm::server::RtpServer;
use rszlm_tokio_async::async_api::rtp_server_connect;

/// A live receiver ZLM opened for one stream. Dropping it releases the port.
// async_trait adds #[must_use] to futures, which are already must-use.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait ReceiverHandle: Send {
    /// Port the device must send its PS/RTP to (UDP) or connect to (TCP passive).
    fn port(&self) -> u16;
    /// TCP-active only: connect out to the device's media addr (from the SDP
    /// answer). No-op / unused for UDP and TCP-passive.
    async fn connect(&self, remote: SocketAddr) -> anyhow::Result<()>;
}

/// Opens a media receiver for a stream id.
// async_trait adds #[must_use] to futures, which are already must-use.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait MediaReceiver: Send + Sync {
    async fn open(
        &self,
        stream_id: &str,
        transport: Transport,
    ) -> anyhow::Result<Box<dyn ReceiverHandle>>;
}

/// Each session owns its server so dropping it releases only its own port.
pub struct ZlmRtpReceiver;

#[async_trait]
impl ReceiverHandle for RtpServer {
    fn port(&self) -> u16 {
        self.bind_port()
    }

    async fn connect(&self, remote: SocketAddr) -> anyhow::Result<()> {
        rtp_server_connect(self, &remote.ip().to_string(), remote.port()).await?;
        Ok(())
    }
}

#[async_trait]
impl MediaReceiver for ZlmRtpReceiver {
    async fn open(
        &self,
        stream_id: &str,
        transport: Transport,
    ) -> anyhow::Result<Box<dyn ReceiverHandle>> {
        let server = crate::zlm::cmd::open_rtp(stream_id, transport).await?;
        Ok(Box::new(server))
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Arc;
    use std::sync::Mutex;

    #[derive(Default, Clone)]
    enum FakeConnect {
        #[default]
        Ok,
        Fail(String),
        Hang,
    }

    /// Test receiver: hands out deterministic ports and records (stream_id,
    /// transport) per open and the remote of each active connect. All state is
    /// behind `Arc` so a test can `clone()` the receiver, move one copy into the
    /// bridge, and read the recordings through the other.
    #[derive(Default, Clone)]
    pub struct FakeReceiver {
        pub opened: Arc<Mutex<Vec<(String, Transport)>>>,
        pub connected: Arc<Mutex<Vec<SocketAddr>>>,
        next_port: Arc<Mutex<u16>>,
        connect_mode: Arc<Mutex<FakeConnect>>,
    }

    impl FakeReceiver {
        pub fn failing_connect(msg: impl Into<String>) -> Self {
            Self {
                connect_mode: Arc::new(Mutex::new(FakeConnect::Fail(msg.into()))),
                ..Self::default()
            }
        }

        pub fn hanging_connect() -> Self {
            Self {
                connect_mode: Arc::new(Mutex::new(FakeConnect::Hang)),
                ..Self::default()
            }
        }
    }

    pub struct FakeHandle {
        port: u16,
        connected: Arc<Mutex<Vec<SocketAddr>>>,
        connect_mode: Arc<Mutex<FakeConnect>>,
    }

    #[async_trait]
    impl ReceiverHandle for FakeHandle {
        fn port(&self) -> u16 {
            self.port
        }
        async fn connect(&self, remote: SocketAddr) -> anyhow::Result<()> {
            self.connected.lock().unwrap().push(remote);
            let mode = self.connect_mode.lock().unwrap().clone();
            match mode {
                FakeConnect::Ok => Ok(()),
                FakeConnect::Fail(msg) => Err(anyhow::anyhow!("{msg}")),
                FakeConnect::Hang => std::future::pending().await,
            }
        }
    }

    #[async_trait]
    impl MediaReceiver for FakeReceiver {
        async fn open(
            &self,
            stream_id: &str,
            transport: Transport,
        ) -> anyhow::Result<Box<dyn ReceiverHandle>> {
            self.opened
                .lock()
                .unwrap()
                .push((stream_id.to_string(), transport));
            let mut p = self.next_port.lock().unwrap();
            *p = if *p == 0 { 40000 } else { *p + 2 };
            Ok(Box::new(FakeHandle {
                port: *p,
                connected: self.connected.clone(),
                connect_mode: self.connect_mode.clone(),
            }))
        }
    }

    #[tokio::test]
    async fn fake_records_open_and_connect() {
        let r = FakeReceiver::default();
        let h = r.open("cam1", Transport::TcpActive).await.unwrap();
        assert_eq!(h.port(), 40000);
        h.connect("1.2.3.4:5000".parse().unwrap()).await.unwrap();
        assert_eq!(
            r.opened.lock().unwrap().as_slice(),
            &[("cam1".to_string(), Transport::TcpActive)]
        );
        assert_eq!(
            r.connected.lock().unwrap().as_slice(),
            &["1.2.3.4:5000".parse().unwrap()]
        );
    }
}
