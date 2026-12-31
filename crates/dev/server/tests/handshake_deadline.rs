//! A connection that never finishes its handshake must not hold up the
//! dev server. The transport is one poll loop for every session, so a
//! socket that stalls the loop freezes every client: no ticks, no
//! broadcasts, no sidecar draining.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dev_server::test_support::MockClient;
use dev_server::{
    serve_with_sidecar_and_tracker, SessionMode, SessionTracker, Sidecar, WireRecordingBackend,
};
use wire::{ClientIdentity, WirePlatform};

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// Serve a PerClient loop against a fake sidecar; returns `host:port`.
fn spin_up_server() -> String {
    let addr = format!("127.0.0.1:{}", pick_free_port());
    let (sidecar, fake_in_rx, fake_out_tx) = Sidecar::for_test_with_channels();
    let slot: dev_server::SidecarSlot = Arc::new(Mutex::new(Some(sidecar)));
    let addr_for_thread = addr.clone();
    thread::spawn(move || {
        // The fake sidecar's ends live as long as the loop does.
        let _keep = (fake_in_rx, fake_out_tx);
        let _ = serve_with_sidecar_and_tracker(
            addr_for_thread,
            WireRecordingBackend::new(),
            Arc::new(Mutex::new(None)),
            slot,
            SessionTracker::new(),
            SessionMode::PerClient,
        );
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while TcpStream::connect(&addr).is_err() {
        assert!(Instant::now() < deadline, "server at {addr} never came up");
        thread::sleep(Duration::from_millis(20));
    }
    addr
}

/// Connect a real client on its own thread; `Some(session)` when its
/// server Hello arrives within `within`.
fn connect_within(addr: &str, within: Duration) -> Option<String> {
    let url = format!("ws://{addr}");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let identity = ClientIdentity {
            platform: WirePlatform::Web,
            device_label: Some("after-a-silent-socket".into()),
        };
        let client = MockClient::connect(&url, identity);
        let _ = tx.send(client.assigned_session.clone());
        // Stay connected until the test is done reading.
        thread::sleep(Duration::from_secs(1));
    });
    rx.recv_timeout(within).ok()
}

/// A raw TCP connection that sends nothing (`nc host port`, or Wi-Fi that
/// drops mid-handshake) held the loop in the WebSocket upgrade with no
/// deadline, so no later client ever got its Hello.
#[test]
fn regression_a_silent_connection_does_not_freeze_the_server() {
    let addr = spin_up_server();
    let _silent = TcpStream::connect(&addr).expect("raw connect");
    // Let the loop accept the silent socket before the real client.
    thread::sleep(Duration::from_millis(100));
    let session = connect_within(&addr, Duration::from_secs(3));
    assert!(session.is_some(), "a client behind a silent socket never got its Hello");
}

/// A client that upgraded and then never says Hello held the loop for the
/// Hello read; one that sends a WebSocket ping inside each read timeout
/// held it indefinitely.
#[test]
fn regression_a_client_that_never_says_hello_does_not_freeze_the_server() {
    let addr = spin_up_server();
    let (mut quiet, _) = tungstenite::connect(format!("ws://{addr}")).expect("upgrade");
    thread::spawn(move || {
        // A ping inside every read timeout, for longer than the client
        // below waits.
        for _ in 0..10 {
            if quiet.send(tungstenite::Message::Ping(Vec::new().into())).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(500));
        }
    });
    thread::sleep(Duration::from_millis(100));
    let session = connect_within(&addr, Duration::from_secs(3));
    assert!(session.is_some(), "a client behind a Hello-less socket never got its Hello");
}

/// The handshake budget is total: bytes that trickle in, each inside a
/// read timeout, do not extend it. The server closes the socket, so the
/// thread that ran its handshake ends.
#[test]
fn a_trickled_handshake_is_closed_at_its_deadline() {
    let addr = spin_up_server();
    let mut slow = TcpStream::connect(&addr).expect("raw connect");
    slow.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    // A header whose value never ends: the request stays well-formed and
    // incomplete for as long as bytes keep coming.
    let request = b"GET / HTTP/1.1\r\nHost: localhost\r\nX-Pad: ";
    let trickle = request.iter().copied().chain(std::iter::repeat(b'a'));
    let started = Instant::now();
    let mut buf = [0u8; 64];
    for byte in trickle {
        if slow.write_all(&[byte]).is_err() {
            break;
        }
        match slow.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a trickled handshake was still open after 10 s"
        );
    }
}
