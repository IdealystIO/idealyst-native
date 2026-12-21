//! A minimal Chrome DevTools Protocol client: launch headless Chromium,
//! open a page in its own browser context, run JavaScript, send trusted
//! mouse and keyboard input, take screenshots.
//!
//! Why CDP over a WebSocket rather than Playwright: the arena runner image
//! has Chromium and Python but no Node, and the spine already finds a
//! Chromium for `arena live` ([`crate::harness::robot_web`]). One sync
//! WebSocket (tungstenite, already in the lockfile through robot-relay)
//! and flattened target sessions are all the measure tier needs.
//!
//! Input goes through `Input.dispatch*Event`, not `element.click()`: those
//! are trusted events, so they reach pointer-event handlers (the idealyst
//! web backend presses on pointer events) and Tab really moves focus.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// Longest a single DevTools command may take before the run gives up.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Browser {
    child: Child,
    profile: PathBuf,
    socket: WebSocket<TcpStream>,
    next_id: u64,
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.socket.close(None);
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

impl Browser {
    /// Launch `chrome` headless and connect to its browser target.
    ///
    /// `--hide-scrollbars` keeps the layout width equal to the viewport
    /// width on every OS (Linux Chromium would otherwise take 15 px for a
    /// classic scrollbar), so a phone page measures 390 px on the host and
    /// in the runner alike.
    pub fn launch(chrome: &str) -> anyhow::Result<Self> {
        let profile = std::env::temp_dir().join(format!(
            "arena-measure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        ));
        let mut child = Command::new(chrome)
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-sandbox",
                "--disable-dev-shm-usage",
                "--no-first-run",
                "--no-default-browser-check",
                "--hide-scrollbars",
                "--force-device-scale-factor=1",
                "--remote-debugging-port=0",
                "--window-size=1280,800",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow::anyhow!("launching {chrome}: {e}"))?;
        let stderr = child.stderr.take().expect("piped");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(url) = line.split("DevTools listening on ").nth(1) {
                    let _ = tx.send(url.trim().to_string());
                }
            }
        });
        let url = match rx.recv_timeout(LAUNCH_TIMEOUT) {
            Ok(u) => u,
            Err(_) => {
                let _ = child.kill();
                anyhow::bail!("{chrome} printed no DevTools URL within {LAUNCH_TIMEOUT:?}");
            }
        };
        let hostport = url
            .strip_prefix("ws://")
            .and_then(|r| r.split('/').next())
            .ok_or_else(|| anyhow::anyhow!("unexpected DevTools URL {url}"))?
            .to_string();
        let stream = TcpStream::connect(&hostport)?;
        stream.set_read_timeout(Some(COMMAND_TIMEOUT))?;
        let (socket, _) = tungstenite::client(url.as_str(), stream)
            .map_err(|e| anyhow::anyhow!("DevTools handshake: {e}"))?;
        Ok(Self { child, profile, socket, next_id: 0 })
    }

    /// Send one command (on `session`, or the browser when `None`) and wait
    /// for its reply, dropping the events that arrive meanwhile.
    pub fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        self.socket.send(Message::Text(msg.to_string()))?;
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        loop {
            anyhow::ensure!(Instant::now() < deadline, "{method} timed out");
            let text = match self.socket.read()? {
                Message::Text(t) => t,
                Message::Binary(b) => String::from_utf8_lossy(&b).to_string(),
                _ => continue,
            };
            let v: Value = serde_json::from_str(&text)?;
            if v.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(e) = v.get("error") {
                anyhow::bail!("{method}: {e}");
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// A fresh page in its own browser context (no shared storage), at
    /// `width`×`height`, with `init_script` run before every document.
    pub fn page(&mut self, width: u32, height: u32, init_script: &str) -> anyhow::Result<Page<'_>> {
        let context = self.call(None, "Target.createBrowserContext", json!({}))?["browserContextId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let target = self.call(
            None,
            "Target.createTarget",
            json!({ "url": "about:blank", "browserContextId": context }),
        )?["targetId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let session = self.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true }))?
            ["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut page = Page { browser: self, session, target, context };
        page.call("Page.enable", json!({}))?;
        page.call(
            "Emulation.setDeviceMetricsOverride",
            json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
        )?;
        page.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": init_script }))?;
        Ok(page)
    }
}

pub struct Page<'b> {
    browser: &'b mut Browser,
    session: String,
    target: String,
    context: String,
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        let _ = self.browser.call(None, "Target.closeTarget", json!({ "targetId": self.target }));
        let _ = self
            .browser
            .call(None, "Target.disposeBrowserContext", json!({ "browserContextId": self.context }));
    }
}

impl Page<'_> {
    pub fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        let session = self.session.clone();
        self.browser.call(Some(&session), method, params)
    }

    pub fn navigate(&mut self, url: &str) -> anyhow::Result<()> {
        let r = self.call("Page.navigate", json!({ "url": url }))?;
        if let Some(e) = r.get("errorText").and_then(Value::as_str) {
            anyhow::bail!("navigating to {url}: {e}");
        }
        Ok(())
    }

    /// Evaluate `expr` (awaiting a promise) and return its JSON value.
    pub fn eval(&mut self, expr: &str) -> anyhow::Result<Value> {
        let r = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
        )?;
        if let Some(e) = r.get("exceptionDetails") {
            let text = e
                .pointer("/exception/description")
                .or_else(|| e.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("exception");
            anyhow::bail!("page script failed: {text}");
        }
        Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    /// A trusted left click at viewport point (`x`, `y`).
    pub fn click(&mut self, x: f64, y: f64) -> anyhow::Result<()> {
        self.call("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }))?;
        for (kind, buttons) in [("mousePressed", 1), ("mouseReleased", 0)] {
            self.call(
                "Input.dispatchMouseEvent",
                json!({ "type": kind, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1 }),
            )?;
        }
        Ok(())
    }

    /// A trusted key press: `Tab`, `Escape` or `Enter`.
    pub fn key(&mut self, key: &str) -> anyhow::Result<()> {
        let code = match key {
            "Tab" => 9,
            "Enter" => 13,
            "Escape" => 27,
            other => anyhow::bail!("unsupported key {other}"),
        };
        for kind in ["rawKeyDown", "keyUp"] {
            self.call(
                "Input.dispatchKeyEvent",
                json!({ "type": kind, "key": key, "code": key, "windowsVirtualKeyCode": code, "nativeVirtualKeyCode": code }),
            )?;
        }
        Ok(())
    }

    /// Type `text` into the focused element, as an IME commit would.
    pub fn insert_text(&mut self, text: &str) -> anyhow::Result<()> {
        self.call("Input.insertText", json!({ "text": text }))?;
        Ok(())
    }

    /// The viewport as a PNG.
    pub fn screenshot(&mut self) -> anyhow::Result<Vec<u8>> {
        use base64::Engine as _;
        let r = self.call("Page.captureScreenshot", json!({ "format": "png" }))?;
        let data = r["data"].as_str().unwrap_or_default();
        Ok(base64::engine::general_purpose::STANDARD.decode(data)?)
    }
}
