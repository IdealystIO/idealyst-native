//! A test's hold/fail rules (`test-net`, driven by the robot's `net.*`
//! functions) apply to real requests: a held request reaches the server
//! only when released, a failed one never does. Own binary: the rules are
//! process-wide.

#![cfg(not(target_arch = "wasm32"))]

use std::future::Future;
use std::sync::mpsc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use net::{Client, Error};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn block_on<F: Future>(fut: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// A loopback server answering `200 hello`, reporting each request it reads.
fn serve() -> (String, mpsc::Receiver<()>, tokio::runtime::Runtime) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let (tx, rx) = mpsc::channel();
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    rt.spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = tx.send(());
                let reply = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello";
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), rx, rt)
}

/// want_998196cd (CrewForge): search-survives-rebuild needs the search
/// request in flight while the filter bar rebuilds. A held request is
/// parked before the network and reaches the server only when released;
/// a failed one is answered without it.
#[test]
fn regression_a_held_request_waits_for_release_and_a_failed_one_never_leaves() {
    let (base, received, _rt) = serve();

    let rule = test_net::add_rule(test_net::Rule {
        url: "/_srv/*search".into(),
        method: None,
        action: test_net::Action::Hold,
        times: None,
    });
    let url = format!("{base}/_srv/project_search");
    let pending = std::thread::spawn(move || {
        block_on(async move {
            let r = Client::new().post(url).send().await?;
            Ok::<_, Error>((r.status(), r.text().await?))
        })
    });
    // Parked: listed, and the server has seen nothing.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let held = loop {
        let h = test_net::held();
        if !h.is_empty() {
            break h;
        }
        assert!(std::time::Instant::now() < deadline, "the request was never held");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(held[0].method, "POST");
    assert!(held[0].url.ends_with("/_srv/project_search"));
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err(), "held: not sent");

    assert_eq!(test_net::release(test_net::Which::Rule(rule), None), 1);
    let (status, body) = pending.join().unwrap().expect("released: sent");
    assert_eq!((status, body.as_str()), (200, "hello"));
    received.recv_timeout(Duration::from_secs(5)).expect("the server got it once released");

    test_net::clear();
    test_net::add_rule(test_net::Rule {
        url: "/_srv/save".into(),
        method: Some("POST".into()),
        action: test_net::Action::Fail(test_net::Failure::Status { code: 503, body: "down".into() }),
        times: Some(1),
    });
    let save = format!("{base}/_srv/save");
    let r = block_on(Client::new().post(save.clone()).send()).expect("a faked response");
    assert_eq!(r.status(), 503);
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err(), "failed: never sent");

    test_net::add_rule(test_net::Rule {
        url: "/_srv/save".into(),
        method: None,
        action: test_net::Action::Fail(test_net::Failure::Offline),
        times: Some(1),
    });
    assert!(matches!(block_on(Client::new().post(save.clone()).send()), Err(Error::Offline)));
    let ok = block_on(Client::new().post(save).send()).expect("rules used up: the network again");
    assert_eq!(ok.status(), 200);
    test_net::clear();
}

/// A loopback server that reports each request's path as it reads it, and
/// answers only once `open` is set.
fn serve_gated(open: Arc<std::sync::atomic::AtomicBool>) -> (String, mpsc::Receiver<String>, tokio::runtime::Runtime) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let (tx, rx) = mpsc::channel();
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    rt.spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (tx, open) = (tx.clone(), open.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_string();
                let _ = tx.send(line.split(' ').nth(1).unwrap_or_default().to_string());
                while !open.load(std::sync::atomic::Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let reply = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (format!("http://{addr}"), rx, rt)
}

/// #3291 (CrewForge): the robot waits for the app's requests before it
/// taps, so a screen still loading its data isn't tapped mid-shift. A
/// request counts as in flight from the moment it goes to the network
/// until its answer is in; a `.background()` request never counts, and
/// one a test holds counts only once released.
#[test]
fn regression_requests_count_in_flight_until_answered_and_background_ones_never() {
    test_net::track_in_flight();
    let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (base, received, _rt) = serve_gated(open.clone());
    let mine = |base: &str| {
        let base = base.to_string();
        move || test_net::in_flight().into_iter().filter(|r| r.contains(&base)).collect::<Vec<_>>()
    };
    let mine = mine(&base);

    let rule = test_net::add_rule(test_net::Rule {
        url: "/inflight-parked".into(),
        method: None,
        action: test_net::Action::Hold,
        times: None,
    });
    let urls = [format!("{base}/inflight-load"), format!("{base}/inflight-poll"), format!("{base}/inflight-parked")];
    let workers: Vec<_> = urls
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, url)| {
            std::thread::spawn(move || {
                block_on(async move {
                    let req = Client::new().get(url);
                    let req = if i == 1 { req.background() } else { req };
                    req.send().await.map(|r| r.status())
                })
            })
        })
        .collect();

    // Load and poll reach the server; the parked one is held before it.
    let mut seen = vec![
        received.recv_timeout(Duration::from_secs(5)).expect("a request reached the server"),
        received.recv_timeout(Duration::from_secs(5)).expect("both reached the server"),
    ];
    seen.sort();
    assert_eq!(seen, ["/inflight-load", "/inflight-poll"]);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !test_net::held().iter().any(|h| h.url.ends_with("/inflight-parked")) {
        assert!(std::time::Instant::now() < deadline, "the parked request was never held");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(mine(), [format!("GET {base}/inflight-load")], "only the foreground request on the network counts");

    test_net::release(test_net::Which::Rule(rule), None);
    assert_eq!(received.recv_timeout(Duration::from_secs(5)).unwrap(), "/inflight-parked");
    let mut now = mine();
    now.sort();
    assert_eq!(now, [format!("GET {base}/inflight-load"), format!("GET {base}/inflight-parked")], "released: on the network");

    open.store(true, std::sync::atomic::Ordering::Release);
    for w in workers {
        assert_eq!(w.join().unwrap().expect("answered"), 200);
    }
    assert!(mine().is_empty(), "answered: nothing in flight");
    test_net::remove_rule(rule);
}
