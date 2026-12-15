//! #3349: `arena live`'s static server answers a routed app's deep links
//! with index.html, and still 404s a missing asset.

use arena_spine::harness::serve;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    drop(l);
    p
}

/// `GET path` → (status, body).
fn get(port: u16, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    let status = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

struct Kill(std::process::Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn regression_live_serves_index_at_a_deep_link_and_404s_a_missing_asset() {
    let dist = std::env::temp_dir().join(format!("arena-spa-serve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dist);
    std::fs::create_dir_all(dist.join("pkg")).unwrap();
    std::fs::write(dist.join("index.html"), "<!-- the app shell -->").unwrap();
    std::fs::write(dist.join("pkg/app.js"), "// the bundle").unwrap();

    let port = free_port();
    let _server = Kill(serve::spawn(&dist, "127.0.0.1", port).unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "the server never listened");
        std::thread::sleep(Duration::from_millis(50));
    }

    assert_eq!(get(port, "/"), (200, "<!-- the app shell -->".into()), "the root");
    assert_eq!(get(port, "/some/route"), (200, "<!-- the app shell -->".into()), "a deep link gets the shell");
    assert_eq!(get(port, "/projects/2?tab=tasks"), (200, "<!-- the app shell -->".into()), "with a query");
    assert_eq!(get(port, "/pkg/app.js"), (200, "// the bundle".into()), "a real asset");
    assert_eq!(get(port, "/pkg/missing.js").0, 404, "a missing asset stays 404");

    let _ = std::fs::remove_dir_all(&dist);
}
