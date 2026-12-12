//! RTP operations for GB28181 receivers.
use gb28181::Transport;
use rszlm::server::{RtpInfo, RtpServer, RtpServerTcpMode};

/// Map a gb transport to ZLM's RTP server TCP mode.
pub fn mode_for(transport: Transport) -> RtpServerTcpMode {
    match transport {
        Transport::Udp => RtpServerTcpMode::Disabled,
        Transport::TcpPassive => RtpServerTcpMode::Passive,
        Transport::TcpActive => RtpServerTcpMode::Active,
    }
}

pub async fn open_rtp(stream_id: &str, transport: Transport) -> anyhow::Result<RtpServer> {
    let stream_id = stream_id.to_owned();
    let server =
        tokio::task::spawn_blocking(move || RtpServer::new(0, mode_for(transport), &stream_id))
            .await?;
    anyhow::ensure!(server.bind_port() != 0, "rtp server failed to bind a port");
    Ok(server)
}

pub async fn rtp_info(stream: String) -> Option<RtpInfo> {
    tokio::task::spawn_blocking(move || rszlm::server::rtp_get_info("rtp", &stream))
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
#[path = "cmd_test.rs"]
mod cmd_test;
