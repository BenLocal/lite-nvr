use super::*;
use gb28181::Transport;

#[test]
fn mode_for_maps_transports() {
    assert!(matches!(
        mode_for(Transport::Udp),
        rszlm::server::RtpServerTcpMode::Disabled
    ));
    assert!(matches!(
        mode_for(Transport::TcpPassive),
        rszlm::server::RtpServerTcpMode::Passive
    ));
    assert!(matches!(
        mode_for(Transport::TcpActive),
        rszlm::server::RtpServerTcpMode::Active
    ));
}

#[tokio::test]
async fn active_receiver_connects_to_loopback() -> anyhow::Result<()> {
    use crate::gb::receiver::{MediaReceiver, ZlmRtpReceiver};
    use std::time::Duration;
    crate::zlm::init_for_test();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let receiver = ZlmRtpReceiver
        .open("test-active", Transport::TcpActive)
        .await?;
    assert_ne!(receiver.port(), 0);
    tokio::time::timeout(Duration::from_secs(5), async {
        receiver.connect(listener.local_addr()?).await?;
        let (_socket, peer) = listener.accept().await?;
        assert!(peer.ip().is_loopback());
        anyhow::Ok(())
    })
    .await??;
    Ok(())
}
