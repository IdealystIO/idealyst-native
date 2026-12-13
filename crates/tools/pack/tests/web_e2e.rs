//! The web step end to end: an app built with plain `cargo build`,
//! packaged and served by `idealyst-pack web --serve` (the way the wasm32
//! target's cargo `runner` runs it), mounts in a real browser.
//!
//! `#[ignore]`d: it compiles `examples/baseline` for wasm32 and drives
//! headless Chrome (or `IDEALYST_BROWSER`). Run:
//!
//! ```text
//! cargo test -p pack --test web_e2e -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The DevTools-protocol client mirrors `build-web`'s
//! `tests/own_glue_e2e.rs` (integration tests cannot share code across
//! crates without a helper crate).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).expect("crates/tools/pack is 3 levels down").to_path_buf()
}

fn scratch(name: &str) -> PathBuf {
    let dir = repo_root().join("target/pack-e2e/scratch").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `cargo build` of `examples/baseline` for wasm32 with `link_arg`, as an
/// author's `.cargo/config.toml` would set it. Returns the module.
fn build_baseline(link_arg: &str) -> PathBuf {
    let target = repo_root().join("target/pack-e2e").join(link_arg.trim_start_matches('-'));
    let flags = ["-C", "target-feature=+simd128", "-C", &format!("link-arg={link_arg}")].join("\x1f");
    let status = Command::new("cargo")
        .args(["build", "-p", "baseline", "--bin", "baseline", "--target", "wasm32-unknown-unknown", "--target-dir"])
        .arg(&target)
        .current_dir(repo_root())
        .env("CARGO_ENCODED_RUSTFLAGS", flags)
        .status()
        .expect("run cargo");
    assert!(status.success(), "cargo build of examples/baseline failed");
    target.join("wasm32-unknown-unknown/debug/baseline.wasm")
}

/// Kills the server on drop.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `idealyst-pack web <wasm> --serve` from the repo root (no
/// `--manifest-path`: it finds the app as a runner does).
fn pack_and_serve(wasm: &Path, out: &Path) -> (Server, u16) {
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_idealyst-pack"))
        .arg("web")
        .arg(wasm)
        .arg("--out")
        .arg(out)
        .arg(format!("--serve=127.0.0.1:{port}"))
        .current_dir(repo_root())
        .spawn()
        .expect("spawn idealyst-pack");
    let server = Server(child);
    let deadline = Instant::now() + Duration::from_secs(300);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "idealyst-pack never served the bundle");
        std::thread::sleep(Duration::from_millis(200));
    }
    (server, port)
}

fn browser() -> Option<String> {
    if let Ok(p) = std::env::var("IDEALYST_BROWSER") {
        return Path::new(&p).exists().then_some(p);
    }
    [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ]
    .iter()
    .find(|p| Path::new(p).exists())
    .map(|p| p.to_string())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Chrome's DevTools HTTP endpoint keeps the connection open after the
/// response, so read exactly `Content-Length` bytes.
fn http_get(port: u16, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").ok()?;
    let mut reader = BufReader::new(stream);
    let mut length = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = vec![0u8; length?];
    reader.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

struct Browser {
    chrome: Child,
    ws: tungstenite::WebSocket<TcpStream>,
    next_id: u64,
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.chrome.kill();
        let _ = self.chrome.wait();
    }
}

impl Browser {
    fn open(url: &str, profile: PathBuf) -> Browser {
        let chrome = browser().expect("this test needs Chrome/Chromium, or IDEALYST_BROWSER");
        let debug_port = free_port();
        let chrome = Command::new(chrome)
            .args(["--headless=new", "--disable-gpu", "--no-sandbox", "--disable-dev-shm-usage", "--no-first-run"])
            .arg(format!("--remote-debugging-port={debug_port}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Chrome");
        let deadline = Instant::now() + Duration::from_secs(30);
        let ws_url = loop {
            let page = http_get(debug_port, "/json/list")
                .and_then(|body| serde_json::from_str::<Value>(&body).ok())
                .and_then(|list| {
                    list.as_array()?.iter().find_map(|t| {
                        let is_app = t["type"] == "page" && t["url"].as_str().is_some_and(|u| u.starts_with("http"));
                        is_app.then(|| t["webSocketDebuggerUrl"].as_str().map(str::to_string))?
                    })
                });
            if let Some(url) = page {
                break url;
            }
            assert!(Instant::now() < deadline, "Chrome never exposed the page target");
            std::thread::sleep(Duration::from_millis(200));
        };
        let stream = TcpStream::connect(("127.0.0.1", debug_port)).unwrap();
        let (ws, _) = tungstenite::client(ws_url.as_str(), stream).expect("CDP handshake");
        Browser { chrome, ws, next_id: 1 }
    }

    fn eval(&mut self, expr: &str) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({
            "id": id,
            "method": "Runtime.evaluate",
            "params": { "expression": expr, "returnByValue": true, "awaitPromise": true },
        });
        self.ws.send(tungstenite::Message::text(msg.to_string())).unwrap();
        loop {
            let tungstenite::Message::Text(text) = self.ws.read().expect("CDP read") else { continue };
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["id"].as_u64() == Some(id) {
                return v["result"]["result"]["value"].clone();
            }
        }
    }

    fn wait_for_text(&mut self, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let expr = format!("document.body ? document.body.innerText.includes({text:?}) : false");
        while self.eval(&expr) != Value::Bool(true) {
            if Instant::now() >= deadline {
                let body = self.eval("document.documentElement.outerHTML.slice(0, 3000)");
                panic!("the app never showed {text:?}; page: {body}");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn mounts(link_arg: &str, expect_split: bool) {
    let wasm = build_baseline(link_arg);
    let out = scratch(&format!("site{link_arg}"));
    let (_server, port) = pack_and_serve(&wasm, &out);
    let pkg: Vec<String> = std::fs::read_dir(out.join("pkg"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(pkg.iter().any(|f| f.starts_with("baseline.") && f.ends_with(".js")), "a fingerprinted entry: {pkg:?}");
    assert_eq!(
        pkg.iter().any(|f| f.starts_with("__wasm_split.")),
        expect_split,
        "the split loader is there exactly when the module was split: {pkg:?}"
    );
    let mut page = Browser::open(&format!("http://127.0.0.1:{port}/"), scratch(&format!("chrome{link_arg}")));
    page.wait_for_text("Hello, Idealyst");
}

/// Linked with `--emit-relocs`: split at its lazy boundaries.
#[test]
#[ignore = "builds for wasm32 and drives headless Chrome"]
fn a_plain_cargo_build_packaged_and_split_mounts_in_the_browser() {
    mounts("--emit-relocs", true);
}

/// Linked with `--export-table`: lazy code stays in the main module.
#[test]
#[ignore = "builds for wasm32 and drives headless Chrome"]
fn a_plain_cargo_build_packaged_unsplit_mounts_in_the_browser() {
    mounts("--export-table", false);
}
