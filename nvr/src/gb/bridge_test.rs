use std::time::Duration;

use gb28181::{CatalogItem, GbClient, GbClientConfig, GbEvent, GbServer, GbServerConfig};

use super::*;
use crate::gb::receiver::fake::FakeReceiver;

const PLATFORM: &str = "34020000002000000001";
const DOMAIN: &str = "3402000000";
const DEVICE: &str = "34020000001110000001";
const CHANNEL: &str = "34020000001320000001";

async fn wait_registered(rx: &mut tokio::sync::mpsc::UnboundedReceiver<GbEvent>) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(e) = rx.recv().await {
            if matches!(e, GbEvent::Registered { .. }) {
                return;
            }
        }
    })
    .await
    .expect("device never registered");
}

async fn spawn_answering_client_with_closed(
    server_addr: std::net::SocketAddr,
) -> (
    GbClient,
    tokio::sync::mpsc::UnboundedReceiver<String>,
    tokio::task::JoinHandle<()>,
) {
    let mut ccfg = GbClientConfig::new(DEVICE, DOMAIN, PLATFORM, server_addr);
    ccfg.listen = "127.0.0.1:0".parse().unwrap();
    ccfg.channels = vec![CatalogItem {
        device_id: CHANNEL.into(),
        name: "cam".into(),
        status: "ON".into(),
    }];
    let (client, mut events) = GbClient::bind(ccfg).await.unwrap();
    client.register().await.unwrap();
    let (closed_tx, closed_rx) = tokio::sync::mpsc::unbounded_channel();
    let answerer = tokio::spawn(async move {
        while let Some(e) = events.recv().await {
            match e {
                GbEvent::InviteReceived(neg) => {
                    neg.answer("127.0.0.1:40010".parse().unwrap()).ok();
                }
                GbEvent::SessionClosed { dialog_id } => {
                    let _ = closed_tx.send(dialog_id);
                }
                _ => {}
            }
        }
    });
    (client, closed_rx, answerer)
}

/// Spawn a GbClient that registers to `server_addr` and auto-answers INVITEs
/// pointing its media at a throwaway addr (we only assert signaling here).
async fn spawn_answering_client(
    server_addr: std::net::SocketAddr,
) -> (GbClient, tokio::task::JoinHandle<()>) {
    let (client, _closed_rx, answerer) = spawn_answering_client_with_closed(server_addr).await;
    (client, answerer)
}

#[tokio::test]
async fn pull_on_not_found_then_release_on_no_reader() {
    // platform (bridge's GbServer)
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();

    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(FakeReceiver::default()),
        crate::zlm::cmd::ZlmControl::spawn(),
    );

    // a lower device registers + answers
    let (client, answerer) = spawn_answering_client(server_addr).await;
    wait_registered(&mut server_events).await;

    // map the ZLM stream "cam1" -> this device/channel
    bridge.register_mapping("cam1", DEVICE, CHANNEL, gb28181::Transport::Udp);

    // unknown stream is ignored
    assert!(!bridge.handle_media_not_found("nope").await);
    assert!(!bridge.is_active("nope"));

    // known stream: pull starts, session becomes active
    assert!(bridge.handle_media_not_found("cam1").await);
    assert!(bridge.is_active("cam1"));

    // idempotent: a second not_found doesn't double-pull
    assert!(bridge.handle_media_not_found("cam1").await);
    assert!(bridge.is_active("cam1"));

    // no reader: session released
    bridge.handle_media_no_reader("cam1").await;
    assert!(!bridge.is_active("cam1"));

    // unregister also tears down (register + pull again, then unregister)
    bridge.register_mapping("cam1", DEVICE, CHANNEL, gb28181::Transport::Udp);
    assert!(bridge.handle_media_not_found("cam1").await);
    assert!(bridge.is_active("cam1"));
    bridge.unregister_mapping("cam1").await;
    assert!(!bridge.is_active("cam1"));
    assert!(!bridge.handle_media_not_found("cam1").await); // mapping gone

    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn pull_uses_udp_transport_and_skips_connect() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();
    let fake = FakeReceiver::default();
    let probe = fake.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(fake),
        crate::zlm::cmd::ZlmControl::spawn(),
    );

    let (client, answerer) = spawn_answering_client(server_addr).await;
    wait_registered(&mut server_events).await;

    bridge.register_mapping("cam1", DEVICE, CHANNEL, gb28181::Transport::Udp);
    assert!(bridge.handle_media_not_found("cam1").await);
    assert!(bridge.is_active("cam1"));
    assert_eq!(probe.opened.lock().unwrap()[0].1, gb28181::Transport::Udp);
    assert!(probe.connected.lock().unwrap().is_empty());

    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn stream_status_reports_mappings_with_live_flag() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, _ev) = GbServer::bind(scfg).await.unwrap();
    let control = crate::zlm::cmd::ZlmControl::spawn();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(FakeReceiver::default()),
        control,
    );
    bridge.register_mapping("cam1", DEVICE, CHANNEL, gb28181::Transport::TcpActive);
    let status = bridge.stream_status().await;
    assert_eq!(status.len(), 1);
    let s = &status[0];
    assert_eq!(s.stream_id, "cam1");
    assert_eq!(s.device_id, DEVICE);
    assert_eq!(s.channel_id, CHANNEL);
    assert_eq!(s.transport, gb28181::Transport::TcpActive);
    assert!(!s.live);
    assert!(s.rtp.is_none()); // not live -> no rtp query
}

#[tokio::test]
async fn pull_active_does_two_phase_connect() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();
    let fake = FakeReceiver::default();
    let probe = fake.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(fake),
        crate::zlm::cmd::ZlmControl::spawn(),
    );

    let (client, answerer) = spawn_answering_client(server_addr).await;
    wait_registered(&mut server_events).await;

    bridge.register_mapping("cam2", DEVICE, CHANNEL, gb28181::Transport::TcpActive);
    assert!(bridge.handle_media_not_found("cam2").await);
    assert!(bridge.is_active("cam2"));
    assert_eq!(
        probe.opened.lock().unwrap()[0].1,
        gb28181::Transport::TcpActive
    );
    // the answering client answered with media at 127.0.0.1:40010 -> connect there
    assert_eq!(
        probe.connected.lock().unwrap().as_slice(),
        &["127.0.0.1:40010".parse().unwrap()]
    );

    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn concurrent_not_found_starts_only_one_pull() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut events) = GbServer::bind(scfg).await.unwrap();
    let addr = server.local_addr();
    let fake = FakeReceiver::default();
    let probe = fake.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(fake),
        crate::zlm::cmd::ZlmControl::spawn(),
    );
    let (client, answerer) = spawn_answering_client(addr).await;
    wait_registered(&mut events).await;
    bridge.register_mapping("review-cam", DEVICE, CHANNEL, Transport::Udp);
    let (a, b) = tokio::join!(
        bridge.handle_media_not_found("review-cam"),
        bridge.handle_media_not_found("review-cam")
    );
    assert!(a && b);
    assert_eq!(probe.opened.lock().unwrap().len(), 1);
    bridge.handle_media_no_reader("review-cam").await;
    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn unregister_waits_for_pending_pull() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut events) = GbServer::bind(scfg).await.unwrap();
    let addr = server.local_addr();
    let fake = FakeReceiver::default();
    let probe = fake.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(fake),
        crate::zlm::cmd::ZlmControl::spawn(),
    );
    let (client, answerer) = spawn_answering_client(addr).await;
    wait_registered(&mut events).await;
    bridge.register_mapping("review-cam", DEVICE, CHANNEL, Transport::Udp);
    let (handled, ()) = tokio::join!(
        bridge.handle_media_not_found("review-cam"),
        bridge.unregister_mapping("review-cam")
    );
    assert!(handled);
    assert!(!bridge.is_active("review-cam"));
    assert!(!bridge.handle_media_not_found("review-cam").await);
    assert_eq!(probe.opened.lock().unwrap().len(), 1);
    bridge.handle_media_no_reader("review-cam").await;
    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn owns_stream_only_for_registered_mappings() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, _ev) = GbServer::bind(scfg).await.unwrap();
    let control = crate::zlm::cmd::ZlmControl::spawn();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(FakeReceiver::default()),
        control,
    );
    assert!(!bridge.owns_stream("cam1"));
    bridge.register_mapping("cam1", DEVICE, CHANNEL, gb28181::Transport::Udp);
    assert!(bridge.owns_stream("cam1"));
    bridge.unregister_mapping("cam1").await;
    assert!(!bridge.owns_stream("cam1"));
}

#[tokio::test]
async fn pull_active_connect_failure_sends_bye() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();
    let fake = FakeReceiver::failing_connect("connection refused");
    let probe = fake.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(fake),
        crate::zlm::cmd::ZlmControl::spawn(),
    );

    let (client, mut closed_rx, answerer) = spawn_answering_client_with_closed(server_addr).await;
    wait_registered(&mut server_events).await;

    bridge.register_mapping("cam-fail", DEVICE, CHANNEL, Transport::TcpActive);
    assert!(bridge.handle_media_not_found("cam-fail").await);
    assert!(!bridge.is_active("cam-fail"));
    assert_eq!(
        probe.connected.lock().unwrap().as_slice(),
        &["127.0.0.1:40010".parse().unwrap()]
    );

    let closed_dialog = tokio::time::timeout(Duration::from_secs(2), closed_rx.recv())
        .await
        .expect("peer never received BYE after tcp-active connect failure")
        .expect("closed channel dropped");
    assert!(!closed_dialog.is_empty());

    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn pull_active_connect_timeout_sends_bye() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();
    let fake = FakeReceiver::hanging_connect();
    let probe = fake.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(fake),
        crate::zlm::cmd::ZlmControl::spawn(),
    )
    .with_tcp_active_connect_timeout(Duration::from_millis(50));

    let (client, mut closed_rx, answerer) = spawn_answering_client_with_closed(server_addr).await;
    wait_registered(&mut server_events).await;

    bridge.register_mapping("cam-timeout", DEVICE, CHANNEL, Transport::TcpActive);
    assert!(bridge.handle_media_not_found("cam-timeout").await);
    assert!(!bridge.is_active("cam-timeout"));
    assert_eq!(
        probe.connected.lock().unwrap().as_slice(),
        &["127.0.0.1:40010".parse().unwrap()]
    );

    let closed_dialog = tokio::time::timeout(Duration::from_secs(2), closed_rx.recv())
        .await
        .expect("peer never received BYE after tcp-active connect timeout")
        .expect("closed channel dropped");
    assert!(!closed_dialog.is_empty());

    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn no_reader_skips_teardown_when_readers_reconnected() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();
    let readers = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(1));
    let probe = readers.clone();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(FakeReceiver::default()),
        crate::zlm::cmd::ZlmControl::spawn(),
    )
    .with_reader_count_probe(std::sync::Arc::new(move |_| {
        probe.load(std::sync::atomic::Ordering::SeqCst)
    }));

    let (client, answerer) = spawn_answering_client(server_addr).await;
    wait_registered(&mut server_events).await;

    bridge.register_mapping("cam-readers", DEVICE, CHANNEL, Transport::Udp);
    assert!(bridge.handle_media_not_found("cam-readers").await);
    let session_id = bridge.active_session_id("cam-readers").unwrap();

    // A new viewer arrived before teardown acquired the lock -> must stay active.
    bridge
        .handle_media_no_reader_for_session("cam-readers", Some(session_id))
        .await;
    assert!(bridge.is_active("cam-readers"));

    // Once readers drop to 0, teardown proceeds normally.
    readers.store(0, std::sync::atomic::Ordering::SeqCst);
    bridge
        .handle_media_no_reader_for_session("cam-readers", Some(session_id))
        .await;
    assert!(!bridge.is_active("cam-readers"));

    client.shutdown();
    answerer.abort();
}

#[tokio::test]
async fn stale_no_reader_skips_teardown_for_replacement_session() {
    let scfg = GbServerConfig::new(PLATFORM, DOMAIN, "127.0.0.1:0".parse().unwrap());
    let (server, mut server_events) = GbServer::bind(scfg).await.unwrap();
    let server_addr = server.local_addr();
    let bridge = GbBridge::new(
        server,
        "127.0.0.1".into(),
        Box::new(FakeReceiver::default()),
        crate::zlm::cmd::ZlmControl::spawn(),
    );

    let (client, answerer) = spawn_answering_client(server_addr).await;
    wait_registered(&mut server_events).await;

    bridge.register_mapping("cam-gen", DEVICE, CHANNEL, Transport::Udp);
    assert!(bridge.handle_media_not_found("cam-gen").await);
    let session1 = bridge.active_session_id("cam-gen").unwrap();

    // Session 1 ends and session 2 starts.
    bridge.handle_media_no_reader("cam-gen").await;
    assert!(!bridge.is_active("cam-gen"));
    assert!(bridge.handle_media_not_found("cam-gen").await);
    let session2 = bridge.active_session_id("cam-gen").unwrap();
    assert_ne!(session1, session2);

    // Delayed no_reader from session 1 must not tear down session 2 even at 0 readers.
    bridge
        .handle_media_no_reader_for_session("cam-gen", Some(session1))
        .await;
    assert!(bridge.is_active("cam-gen"));

    bridge
        .handle_media_no_reader_for_session("cam-gen", Some(session2))
        .await;
    assert!(!bridge.is_active("cam-gen"));

    client.shutdown();
    answerer.abort();
}
