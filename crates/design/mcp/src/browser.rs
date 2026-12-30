//! Drive the installed release with Chromium's DevTools protocol. Only the
//! static release is served. The design travels over the private CDP session.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value as Json};
use std::{
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tiny_http::{Header, Response, Server};
use tungstenite::{Message, WebSocket};

/// Show `url` in the person's default browser. The launcher is detached
/// from this process's stdio (stdout is the MCP channel) and, on Unix, from
/// its process group, so a signal to the server doesn't reach the browser.
/// Only a launcher that can't be started is an error.
pub fn open_page(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("cmd");
        // `start` takes a first quoted argument as the window title.
        command.args(["/c", "start", ""]);
        command
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut command = Command::new("xdg-open");
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    // Reap it, or each launcher stays a zombie while the server runs.
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn assets() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(test)]
    let exe = exe.parent().unwrap();
    Ok(exe
        .parent()
        .context("missing executable directory")?
        .join("preview")
        .join(design_model::stock::KIT))
}

/// Answer `request` with a file under `root` (`index.html` for `/`), or 404.
/// Paths that resolve outside `root` are 404 too.
pub(crate) fn serve(root: &Path, request: tiny_http::Request) {
    let name = request
        .url()
        .split('?')
        .next()
        .unwrap_or("")
        .trim_start_matches('/');
    let path = root.join(if name.is_empty() { "index.html" } else { name });
    serve_file(root, &path, request)
}

/// Answer `request` with `path`, a file under `root`, or 404.
pub(crate) fn serve_file(root: &Path, path: &Path, request: tiny_http::Request) {
    let Ok(file) = path
        .canonicalize()
        .ok()
        .filter(|p| p.starts_with(root) && p.is_file())
        .ok_or(())
        .and_then(|p| std::fs::File::open(p).map_err(|_| ()))
    else {
        let _ = request.respond(Response::empty(404));
        return;
    };
    let mime = match path.extension().and_then(|s| s.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    };
    let _ = request.respond(
        Response::from_file(file).with_header(Header::from_bytes("Content-Type", mime).unwrap()),
    );
}

/// Answer a `GET /assets/<path>` `request` with the image under `project`'s
/// `assets/` ([`design_mcp::assets::resolve`]: no `..`, no symlink out of
/// the folder), or 404. The type comes from the file's content, with
/// `nosniff`, and the response carries a sandboxing policy: an SVG opened
/// on its own runs no script in the server's origin (where the studio page
/// and its upload token live).
pub(crate) fn serve_asset(project: &Path, request: tiny_http::Request) {
    let url = request.url().split('?').next().unwrap_or("").to_owned();
    let rest = url.strip_prefix(design_mcp::assets::URL_PREFIX).map(crate::live::percent_decode).unwrap_or_default();
    let Some(file) = design_mcp::assets::resolve(project, &rest) else {
        let _ = request.respond(Response::empty(404));
        return;
    };
    let format = design_mcp::assets::sniff_file(&file)
        .or_else(|| file.extension().and_then(|e| e.to_str()).and_then(design_mcp::assets::Format::from_ext));
    let Ok(body) = std::fs::File::open(&file) else {
        let _ = request.respond(Response::empty(404));
        return;
    };
    let headers = [
        ("Content-Type", format.map_or("application/octet-stream", |f| f.mime())),
        ("X-Content-Type-Options", "nosniff"),
        ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        // A person may replace a file by hand: always ask again.
        ("Cache-Control", "no-cache"),
    ];
    let mut response = Response::from_file(body);
    for (name, value) in headers {
        response = response.with_header(Header::from_bytes(name, value).unwrap());
    }
    let _ = request.respond(response);
}

/// Tests: the first id of the stub's own CDP messages, far above any id
/// `call` reaches and inside CDP's 32-bit signed range.
#[cfg(test)]
const STUB_IDS: u64 = 1_000_000_000;

/// The longest a still waits for its render's images to load.
const IMAGE_WAIT: Duration = Duration::from_secs(5);

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub struct Browser {
    socket: WebSocket<TcpStream>,
    session: Option<String>,
    id: u64,
    _chrome: Process,
    _profile: tempfile::TempDir,
    _server: Option<std::sync::mpsc::Sender<()>>,
    /// Tests: answer requests under this `https://` prefix with these PNG
    /// bytes (CDP `Fetch`), so a remote image needs no network or TLS.
    #[cfg(test)]
    stub: Option<(String, Vec<u8>)>,
}
impl Browser {
    /// Headless Chromium on the installed release, served privately, with
    /// `project`'s images at `/assets/` as the live preview serves them.
    pub fn launch(project: Option<PathBuf>) -> Result<Self> {
        Self::launch_with(None, project)
    }

    /// Headless Chromium on `page`; waits for nothing.
    #[cfg(test)]
    pub fn launch_at(page: Option<&str>) -> Result<Self> {
        Self::launch_with(page, None)
    }

    /// Headless Chromium on `page`, or on the installed release served
    /// privately when `None` (with `project`'s images at `/assets/`); waits
    /// for the release's `preview` hook.
    fn launch_with(page: Option<&str>, project: Option<PathBuf>) -> Result<Self> {
        let browser = std::env::var_os("IDEALYST_BROWSER")
            .map(PathBuf::from)
            .into_iter()
            .chain(
                [
                    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                    "/usr/bin/chromium",
                    "/usr/bin/chromium-browser",
                    "/usr/bin/google-chrome",
                ]
                .map(PathBuf::from),
            )
            .find(|p| p.is_file())
            .context("stock previews need headless Chromium, set IDEALYST_BROWSER")?;
        let (url, tx) = match page {
            Some(page) => (page.to_owned(), None),
            None => {
                let root = assets()?
                    .canonicalize()
                    .context("install preview assets beside design-mcp")?;
                let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
                let url = format!("http://{}/", server.server_addr());
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    while matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                        if let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(200)) {
                            match &project {
                                Some(project) if request.url().starts_with(design_mcp::assets::URL_PREFIX) => serve_asset(project, request),
                                _ => serve(&root, request),
                            }
                        }
                    }
                });
                (url, Some(tx))
            }
        };
        let profile = tempfile::tempdir()?;
        let mut chrome = Process(
            Command::new(browser)
                .args([
                    "--headless=new",
                    "--disable-background-networking",
                    "--no-first-run",
                    "--disable-default-apps",
                    "--hide-scrollbars",
                    "--remote-debugging-port=0",
                ])
                .arg(format!("--user-data-dir={}", profile.path().display()))
                .arg("about:blank")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("starting headless Chromium")?,
        );
        let start = Instant::now();
        let (port, endpoint) = loop {
            if let Ok(s) = std::fs::read_to_string(profile.path().join("DevToolsActivePort")) {
                if let Some((p, e)) = s.trim().split_once('\n') {
                    break (p.parse::<u16>()?, e.to_owned());
                }
            }
            if chrome.0.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(15) {
                bail!("Chromium did not open a debugging session")
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(40)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let (socket, _) = tungstenite::client(format!("ws://127.0.0.1:{port}{endpoint}"), stream)?;
        let mut client = Self {
            socket,
            id: 0,
            session: None,
            _chrome: chrome,
            _profile: profile,
            _server: tx,
            #[cfg(test)]
            stub: None,
        };
        let t = client.call("Target.createTarget", json!({"url":"about:blank"}))?;
        let s = client.call(
            "Target.attachToTarget",
            json!({"targetId":t["targetId"],"flatten":true}),
        )?;
        client.session = Some(s["sessionId"].as_str().context("no page session")?.into());
        client.call("Page.enable", json!({}))?;
        client.call("Page.navigate", json!({"url":url}))?;
        if page.is_some() {
            return Ok(client);
        }
        let start = Instant::now();
        while client.evaluate("typeof window.preview === 'function'")? != true {
            if start.elapsed() > Duration::from_secs(10) {
                bail!("stock preview page did not load")
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(client)
    }

    pub(crate) fn call(&mut self, method: &str, params: Json) -> Result<Json> {
        self.id += 1;
        let mut msg = json!({"id":self.id,"method":method,"params":params});
        if let Some(id) = &self.session {
            msg["sessionId"] = json!(id);
        }
        self.socket.send(Message::Text(msg.to_string()))?;
        loop {
            let Message::Text(data) = self.socket.read()? else {
                continue;
            };
            let reply: Json = serde_json::from_str(&data)?;
            #[cfg(test)]
            if reply["method"] == "Fetch.requestPaused" {
                self.fulfill(&reply)?;
                continue;
            }
            if reply["id"] != self.id {
                continue;
            }
            if !reply["error"].is_null() {
                bail!("{method}: {}", reply["error"])
            }
            return Ok(reply["result"].clone());
        }
    }

    /// Tests: serve `png` for every request under `prefix` (an `https://`
    /// address), as the web would.
    #[cfg(test)]
    fn stub_https(&mut self, prefix: &str, png: Vec<u8>) -> Result<()> {
        self.call("Fetch.enable", json!({"patterns":[{"urlPattern":format!("{prefix}*"),"requestStage":"Request"}]}))?;
        self.stub = Some((prefix.to_owned(), png));
        Ok(())
    }

    /// Answer a paused request with the stub, without waiting for the reply.
    #[cfg(test)]
    fn fulfill(&mut self, paused: &Json) -> Result<()> {
        use base64::Engine as _;
        let Some((prefix, png)) = &self.stub else { return Ok(()) };
        let url = paused["params"]["request"]["url"].as_str().unwrap_or_default();
        let id = paused["params"]["requestId"].clone();
        // Ids from a range `call` never reaches; CDP ids are 32-bit signed.
        let (method, params) = if url.starts_with(prefix.as_str()) {
            let body = base64::engine::general_purpose::STANDARD.encode(png);
            ("Fetch.fulfillRequest", json!({"requestId":id,"responseCode":200,"responseHeaders":[{"name":"Content-Type","value":"image/png"}],"body":body}))
        } else {
            ("Fetch.continueRequest", json!({"requestId":id}))
        };
        let mut msg = json!({"id":STUB_IDS + self.id,"method":method,"params":params});
        if let Some(session) = &paused["sessionId"].as_str() {
            msg["sessionId"] = json!(session);
        }
        self.socket.send(Message::Text(msg.to_string()))?;
        Ok(())
    }

    pub fn evaluate(&mut self, expression: &str) -> Result<Json> {
        let reply = self.call(
            "Runtime.evaluate",
            json!({"expression":expression,"awaitPromise":true,"returnByValue":true}),
        )?;
        if !reply["exceptionDetails"].is_null() {
            bail!(
                "preview: {}",
                reply["exceptionDetails"]["exception"]["description"]
            )
        }
        Ok(reply["result"]["value"].clone())
    }

    pub fn render(
        &mut self,
        request: &Json,
        width: u32,
        image: bool,
    ) -> Result<(String, Option<String>)> {
        anyhow::ensure!(
            (200..=4096).contains(&width),
            "preview width must be 200–4096"
        );
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":900,"deviceScaleFactor":1,"mobile":false}),
        )?;
        // Pass a serialized string. No part of an uploaded design is executable.
        let result = self.evaluate(&format!(
            "window.preview(JSON.parse({}))",
            serde_json::to_string(&request.to_string())?
        ))?;
        if let Some(error) = result["error"].as_str() {
            bail!("{error}")
        }
        let outline = result["outline"]
            .as_str()
            .context("no outline from preview")?
            .to_owned();
        let png = if image {
            // Let the render's images arrive (or fail) first, so the still
            // shows them; a slow host costs at most IMAGE_WAIT.
            self.evaluate(&format!(
                "(async()=>{{const d=document.querySelector('iframe')?.contentDocument;if(!d)return;\
                 const waiting=[...d.images].filter(i=>!i.complete).map(i=>new Promise(r=>{{i.addEventListener('load',r,{{once:true}});i.addEventListener('error',r,{{once:true}})}}));\
                 await Promise.race([Promise.all(waiting),new Promise(r=>setTimeout(r,{}))])}})()",
                IMAGE_WAIT.as_millis()
            ))?;
            let shot = self.call("Page.captureScreenshot", json!({"format":"png"}))?;
            Some(shot["data"].as_str().context("no screenshot")?.to_owned())
        } else {
            None
        };
        Ok((outline, png))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(name: &str) -> Json {
        serde_json::from_str(
            &std::fs::read_to_string(format!("../fixture/design/{name}.json")).unwrap(),
        )
        .unwrap()
    }
    fn click(b: &mut Browser, label: &str) -> Result<String> {
        let xy = b.evaluate(&format!(
            r#"(()=>{{
            const d=document.querySelector('iframe').contentDocument
            const e=[...d.querySelectorAll('[aria-label]')].find(e=>e.getAttribute('aria-label')==={label:?}) ||
                [...d.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==={label:?})
            if(!e)throw Error(d.body.innerText)
            e.scrollIntoView({{block:'center'}})
            const r=e.getBoundingClientRect()
            return [r.x+r.width/2,r.y+r.height/2]
        }})()"#
        ))?;
        for kind in ["mousePressed", "mouseReleased"] {
            b.call(
                "Input.dispatchMouseEvent",
                json!({"type":kind,"button":"left","clickCount":1,"x":xy[0],"y":xy[1]}),
            )?;
        }
        Ok(b.evaluate("new Promise(r=>setTimeout(()=>r(document.querySelector('iframe').contentDocument.body.innerText),300))")?.as_str().unwrap().to_owned())
    }

    /// Poll `test` (a JS expression) in the page until it is true.
    fn wait_for(b: &mut Browser, test: &str, what: &str) -> Result<()> {
        let start = Instant::now();
        while b.evaluate(&format!("(()=>{{try{{return !!({test})}}catch(e){{return false}}}})()"))? != true {
            if start.elapsed() > Duration::from_secs(30) {
                bail!("timed out waiting for {what}: {}", b.evaluate("document.body.innerText")?)
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Press the element labelled `label` inside the studio's `index`th
    /// render, with real mouse events at its on-screen centre (the frame
    /// may be scaled down).
    fn press_in_render(b: &mut Browser, index: usize, label: &str) -> Result<()> {
        press(b, &format!("document.querySelectorAll('iframe')[{index}]"), label)
    }

    /// The same in the studio page itself.
    fn press_page(b: &mut Browser, label: &str) -> Result<()> {
        press(b, "null", label)
    }

    fn press(b: &mut Browser, frame: &str, label: &str) -> Result<()> {
        let xy = b.evaluate(&format!(
            r#"(()=>{{
            const f={frame}, d=f?f.contentDocument:document
            const e=[...d.querySelectorAll('[aria-label]')].find(e=>e.getAttribute('aria-label')==={label:?}) ||
                [...d.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==={label:?})
            if(!e)throw Error(d.body.innerText)
            const r=e.getBoundingClientRect()
            if(!f)return [r.x+r.width/2,r.y+r.height/2]
            const outer=f.getBoundingClientRect(), k=outer.width/f.offsetWidth
            return [outer.left+(r.x+r.width/2)*k, outer.top+(r.y+r.height/2)*k]
        }})()"#
        ))?;
        for kind in ["mousePressed", "mouseReleased"] {
            b.call("Input.dispatchMouseEvent", json!({"type":kind,"button":"left","clickCount":1,"x":xy[0],"y":xy[1]}))?;
        }
        Ok(())
    }

    /// A box on screen, in the CSS pixels of the document it was read from.
    #[derive(Debug, Clone, Copy, serde::Deserialize)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    /// Sub-pixel layout rounding.
    const SLACK: f64 = 0.5;

    impl Rect {
        fn inside(&self, outer: &Rect) -> bool {
            self.x >= outer.x - SLACK
                && self.y >= outer.y - SLACK
                && self.x + self.w <= outer.x + outer.w + SLACK
                && self.y + self.h <= outer.y + outer.h + SLACK
        }
        fn overlaps(&self, other: &Rect) -> bool {
            self.x + self.w > other.x + SLACK
                && other.x + other.w > self.x + SLACK
                && self.y + self.h > other.y + SLACK
                && other.y + other.h > self.y + SLACK
        }
    }

    /// JS: the box of element `e`.
    const BOX: &str = "const box=e=>{const r=e.getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:r.height}};";

    /// `js` evaluated after [`BOX`], read back as `T`.
    fn read<T: serde::de::DeserializeOwned>(b: &mut Browser, js: &str) -> Result<T> {
        let value = b.evaluate(&format!("(()=>{{{BOX}{js}}})()"))?;
        serde_json::from_value(value.clone()).with_context(|| format!("{value} from {js}"))
    }

    /// The deepest element of render `frame` whose text is `text`, in that
    /// frame's own pixels.
    fn text_in_render(b: &mut Browser, frame: usize, text: &str) -> Result<Rect> {
        read(b, &format!(
            "const d=document.querySelectorAll('iframe')[{frame}].contentDocument;\
             const e=[...d.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==={text:?});\
             if(!e)throw Error(d.body.innerText);return box(e)"
        ))
    }

    /// True once there are `n` renders and each says `text`.
    fn renders(n: usize, text: &str) -> String {
        format!("(()=>{{const f=[...document.querySelectorAll('iframe')];return f.length==={n}&&f.every(f=>f.contentDocument.body.innerText.includes({text:?}))}})()")
    }

    fn settle(b: &mut Browser) -> Result<()> {
        b.evaluate("new Promise(r=>setTimeout(r,600))")?;
        Ok(())
    }

    fn resize(b: &mut Browser, width: u32, height: u32) -> Result<()> {
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":width,"height":height,"deviceScaleFactor":1,"mobile":false}))?;
        Ok(())
    }

    /// The studio served as `design-mcp serve` does, over a project of
    /// `files`, with a Chromium to open it in.
    struct Studio {
        b: Browser,
        live: crate::live::Live,
        dir: tempfile::TempDir,
    }

    fn studio(files: &[(&str, String)]) -> Result<Studio> {
        let dir = tempfile::tempdir()?;
        for (path, body) in files {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().context("a folder")?)?;
            std::fs::write(file, body)?;
        }
        let live = crate::live::Live::start(
            crate::service::DesignService::new(dir.path().to_owned(), false),
            crate::live::Live::assets()?,
            Some(0),
            false,
        )?;
        let mut b = Browser::launch_at(Some("about:blank"))?;
        resize(&mut b, 1600, 1000)?;
        Ok(Studio { b, live, dir })
    }

    impl Studio {
        /// Load the studio on the project file `path`.
        fn open(&mut self, path: &str) -> Result<()> {
            self.b.call("Page.navigate", json!({"url": self.live.url(Some(path))}))?;
            Ok(())
        }
    }

    /// design-live's showcase: an app of two screens that link to each
    /// other, three components, a token set and the theme `brand`.
    fn showcase() -> Vec<(&'static str, String)> {
        macro_rules! file {
            ($to:literal, $from:literal) => {
                ($to, include_str!(concat!("../../live/tests/fixtures/", $from)).to_owned())
            };
        }
        vec![
            file!("design/tokens.json", "tokens.json"),
            file!("design/themes/brand.theme.json", "brand.theme.json"),
            file!("design/badge.component.json", "badge.component.json"),
            file!("design/card.component.json", "showcase/card.component.json"),
            file!("design/tabs.component.json", "showcase/tabs.component.json"),
            file!("design/home.screen.json", "showcase/home.screen.json"),
            file!("design/about.screen.json", "showcase/about.screen.json"),
            file!("design/showcase.app.json", "showcase/showcase.app.json"),
        ]
    }

    /// The token set and theme of [`showcase`].
    fn themed() -> Vec<(&'static str, String)> {
        showcase().into_iter().take(2).collect()
    }

    /// A component with a controlled `checked`, a title and more than a
    /// frame of height.
    fn tall_component(title: &str) -> String {
        json!({
            "format": 3, "kind": "component", "name": "Tallcheck",
            "props": [
                {"name": "checked", "type": "bool", "default": {"bool": false}},
                {"name": "on_change", "type": {"event": ["bool"]}, "optional": true, "updates": "checked"}
            ],
            "sheets": {
                "row": {"base": {"background": {"token": "color-surface"}, "padding": {"token": "spacing-sm"}}},
                "tall": {"base": {"height": {"px": 2400}}}
            },
            "body": [
                {"id": "page", "c": "view", "children": [
                    {"id": "title", "c": "text", "props": {"content": {"text": title}}},
                    {"id": "row", "c": "pressable",
                     "props": {"style": {"sheet": "row"}, "on_click": {"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}},
                     "children": [
                        {"id": "state", "if": {"prop": "checked"},
                         "then": [{"id": "on", "c": "text", "props": {"content": {"text": "Checked"}}}],
                         "else": [{"id": "off", "c": "text", "props": {"content": {"text": "Unchecked"}}}]}
                     ]},
                    {"id": "space", "c": "view", "props": {"style": {"sheet": "tall"}}}
                ]}
            ]
        })
        .to_string()
    }

    /// UI-4 and 5.15: a save redraws in the open frames, keeping their scroll
    /// and the props set; a save that can't be read leaves the last good one
    /// drawn under the reason.
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn studio_redraws_in_place_and_keeps_the_last_good_drawing() -> Result<()> {
        const PATH: &str = "design/tallcheck.component.json";
        let mut files = themed();
        files.push((PATH, tall_component("Revision one")));
        let mut on = studio(&files)?;
        on.open(PATH)?;
        let Studio { mut b, live: _live, dir } = on;
        let file = dir.path().join(PATH);
        wait_for(&mut b, &renders(2, "Revision one"), "phone and desktop renders")?;
        // Each render really lays out at its width (its own viewport).
        assert_eq!(b.evaluate("document.querySelectorAll('iframe')[0].contentWindow.innerWidth")?, 390);
        assert_eq!(b.evaluate("document.querySelectorAll('iframe')[1].contentWindow.innerWidth")?, 1280);

        // Regression (resize raised a fake design error): the browser's
        // ResizeObserver warning is not a design failure, so no banner.
        resize(&mut b, 1400, 900)?;
        let fire = |b: &mut Browser, message: &str| {
            b.evaluate(&format!(
                "document.querySelectorAll('iframe').forEach(f=>f.contentWindow.dispatchEvent(new ErrorEvent('error',{{message:{message:?}}})))"
            ))
        };
        for message in [
            "ResizeObserver loop completed with undelivered notifications.",
            "ResizeObserver loop limit exceeded",
        ] {
            fire(&mut b, message)?;
        }
        settle(&mut b)?;
        let page: String = read(&mut b, "return document.body.innerText")?;
        assert!(!page.contains("Showing the last good save") && !page.contains("ResizeObserver"), "{page}");

        // Set a prop from the drawing, then scroll it.
        press_in_render(&mut b, 0, "Unchecked")?;
        wait_for(&mut b, &renders(2, "Checked"), "both renders checked")?;
        b.evaluate("document.querySelectorAll('iframe').forEach(f=>{f.contentWindow.__kept=1})")?;
        let scrolled: Vec<f64> = read(&mut b,
            "return [...document.querySelectorAll('iframe')].map(f=>{const d=f.contentDocument;\
             const s=[d.scrollingElement,...d.querySelectorAll('*')].find(e=>e.scrollHeight>e.clientHeight+400&&(e===d.scrollingElement||/auto|scroll/.test(f.contentWindow.getComputedStyle(e).overflowY)));\
             if(!s)throw Error('nothing scrolls');s.scrollTop=300;f.contentWindow.__scroller=s;return s.scrollTop})")?;
        assert_eq!(scrolled, [300.0, 300.0]);
        let scroll = "return [...document.querySelectorAll('iframe')].map(f=>f.contentWindow.__scroller.isConnected?f.contentWindow.__scroller.scrollTop:-1)";
        let title = text_in_render(&mut b, 0, "Revision one")?;
        let row = text_in_render(&mut b, 0, "Checked")?;
        assert!(title.y < 0.0, "scrolled past the title: {title:?}");

        // The save draws in the same frames, at the same place.
        let same_place = |b: &mut Browser, title_text: &str| -> Result<()> {
            assert_eq!(b.evaluate("[...document.querySelectorAll('iframe')].every(f=>f.contentWindow.__kept===1)")?, true, "drawn in place");
            assert_eq!(read::<Vec<f64>>(b, scroll)?, [300.0, 300.0], "scroll kept");
            let (now_title, now_row) = (text_in_render(b, 0, title_text)?, text_in_render(b, 0, "Checked")?);
            assert!((now_title.y - title.y).abs() <= SLACK && (now_row.y - row.y).abs() <= SLACK, "{now_title:?} {now_row:?}, was {title:?} {row:?}");
            Ok(())
        };
        std::fs::write(&file, tall_component("Revision two"))?;
        wait_for(&mut b, &renders(2, "Revision two"), "the revision")?;
        wait_for(&mut b, &renders(2, "Checked"), "the set prop")?;
        settle(&mut b)?;
        same_place(&mut b, "Revision two")?;

        // A broken save leaves the last good drawing up under the reason.
        std::fs::write(&file, "{\"format\":3,")?;
        wait_for(&mut b, "document.body.innerText.includes('Showing the last good save')", "the problem banner")?;
        settle(&mut b)?;
        assert_eq!(b.evaluate(&renders(2, "Revision two"))?, true);
        same_place(&mut b, "Revision two")?;
        let page: String = read(&mut b, "return document.body.innerText")?;
        assert!(page.contains("EOF"), "the banner says why: {page}");
        // UI-4: the alert lies over the stage's foot, above the footer, and
        // the frames stay under it, faded.
        let banner: Rect = read(&mut b, "return box([...document.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==='Showing the last good save'))")?;
        let footer: Rect = read(&mut b, "return box([...document.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==='Both'))")?;
        let frames: Vec<Rect> = read(&mut b, "return [...document.querySelectorAll('iframe')].map(f=>box(f.parentElement.parentElement))")?;
        let window = Rect { x: 0.0, y: 0.0, w: 1400.0, h: 900.0 };
        assert!(banner.w > 0.0 && banner.inside(&window) && banner.y + banner.h <= footer.y, "{banner:?} over {footer:?}");
        for frame in &frames {
            assert!(frame.w > 100.0 && frame.h > 100.0 && frame.inside(&window) && banner.y > frame.y + frame.h / 2.0, "{frame:?} under {banner:?}");
        }
        let faded = "return [...document.querySelectorAll('iframe')].map(f=>{let e=f,o=1;while(e){o*=+getComputedStyle(e).opacity;e=e.parentElement}return Math.round(o*100)/100})";
        assert_eq!(read::<Vec<f64>>(&mut b, faded)?, [0.45, 0.45]);
        // The row's mark follows the push in the open page.
        wait_for(&mut b, "document.body.innerText.includes(\"Can't read\")", "the sidebar's mark")?;

        // The next good save clears both.
        std::fs::write(&file, tall_component("Revision three"))?;
        wait_for(&mut b, &renders(2, "Revision three"), "the fixed revision")?;
        wait_for(&mut b, "!document.body.innerText.includes('Showing the last good save')", "the banner to clear")?;
        wait_for(&mut b, "!document.body.innerText.includes(\"Can't read\")", "the mark to clear")?;

        // Narrowness: a real error in a render still reaches the page.
        fire(&mut b, "boom")?;
        wait_for(&mut b, "document.body.innerText.includes('boom')", "a real error's banner")?;

        // A deleted file's row goes, and the stage says so.
        std::fs::remove_file(&file)?;
        wait_for(&mut b, "document.body.innerText.includes('was deleted or moved')", "the removed state")?;
        Ok(())
    }

    /// UI-3 (#4193): a link in one frame moves every frame and the route
    /// picker, and each frame's page colour is the theme's
    /// `color-background` in light and dark, on a screen that paints its own
    /// page and on one that doesn't.
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn studio_moves_every_frame_on_a_link_and_paints_the_themes_background() -> Result<()> {
        let files = showcase();
        let theme: Json = serde_json::from_str(&files[1].1)?;
        let paper = |mode: &str| -> Result<String> {
            let hex = theme["modes"][mode]["tokens"]["color-background"]["color"].as_str().context("a colour")?;
            let n = u32::from_str_radix(hex.trim_start_matches('#'), 16)?;
            Ok(format!("rgb({}, {}, {})", n >> 16, (n >> 8) & 255, n & 255))
        };
        let mut on = studio(&files)?;
        on.open("design/showcase.app.json")?;
        let Studio { mut b, live: _live, dir: _dir } = on;
        let (home, about) = ("About this library", "About the demo library");
        wait_for(&mut b, &renders(2, home), "both renders on home")?;
        wait_for(&mut b, "document.body.innerText.includes('Components · /')", "the route picker")?;
        let colours = "return [...document.querySelectorAll('iframe')].map(f=>f.contentWindow.getComputedStyle(f.contentDocument.body).backgroundColor)";
        let painted = |b: &mut Browser, modes: &[&str]| -> Result<()> {
            let want: Vec<String> = modes.iter().map(|m| paper(m)).collect::<Result<_>>()?;
            settle(b)?;
            assert_eq!(read::<Vec<String>>(b, colours)?, want, "{modes:?}");
            Ok(())
        };
        let choose = |b: &mut Browser, from: &str, to: &str| -> Result<()> {
            press_page(b, from)?;
            wait_for(b, "document.body.innerText.includes('Light + dark')", "the mode options")?;
            // The popup takes a press once it is placed.
            settle(b)?;
            press_page(b, to)
        };
        // Each screen, by a link in one frame and the link back in the other.
        let route = |b: &mut Browser, from: usize, link: &str, to: &str, picker: &str| -> Result<()> {
            press_in_render(b, from, link)?;
            wait_for(b, &renders(2, to), "every frame on the new screen")?;
            wait_for(b, &format!("[...document.querySelectorAll('*')].some(e=>e.textContent.trim()==={picker:?})"), "the route picker to follow")?;
            settle(b)?;
            for frame in 0..2 {
                let drawn = text_in_render(b, frame, to)?;
                let width = [390.0, 1280.0][frame];
                assert!(drawn.w > 0.0 && drawn.h > 0.0 && drawn.inside(&Rect { x: 0.0, y: 0.0, w: width, h: 4000.0 }), "frame {frame}: {drawn:?}");
            }
            assert_eq!(b.evaluate("[...document.querySelectorAll('iframe')].every(f=>f.contentWindow.__kept===1)")?, true, "moved in place");
            Ok(())
        };
        choose(&mut b, "System", "Light")?;
        b.evaluate("document.querySelectorAll('iframe').forEach(f=>{f.contentWindow.__kept=1})")?;
        painted(&mut b, &["light", "light"])?;
        route(&mut b, 0, home, about, "About · /about")?;
        painted(&mut b, &["light", "light"])?;
        route(&mut b, 1, "Back to the components", home, "Components · /")?;

        choose(&mut b, "Light", "Dark")?;
        painted(&mut b, &["dark", "dark"])?;
        route(&mut b, 1, home, about, "About · /about")?;
        painted(&mut b, &["dark", "dark"])?;
        route(&mut b, 0, "Back to the components", home, "Components · /")?;
        painted(&mut b, &["dark", "dark"])?;

        // Light + dark: a row of each.
        choose(&mut b, "Dark", "Light + dark")?;
        wait_for(&mut b, &renders(4, home), "four renders")?;
        painted(&mut b, &["light", "light", "dark", "dark"])?;
        Ok(())
    }

    /// One control of the footer.
    #[derive(Debug, serde::Deserialize)]
    struct Control {
        /// Read by a failure's report.
        #[allow(dead_code)]
        name: String,
        at: Rect,
        /// Nothing else is drawn over its centre.
        clear: bool,
    }

    /// UI-5 (review finding 4): no footer control covers another at desktop,
    /// tablet and phone widths, with every picker showing.
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn studio_footer_controls_never_overlap() -> Result<()> {
        let mut files = showcase();
        let night = json!({"format": 3, "kind": "theme", "name": "night", "extends": "brand",
            "modes": {"light": {"tokens": {"color-surface": {"color": "#EEEEEE"}}}}});
        files.push(("design/themes/night.theme.json", night.to_string()));
        let mut app: Json = serde_json::from_str(&files[7].1)?;
        app["themes"] = json!(["design/themes/brand.theme.json", "design/themes/night.theme.json"]);
        files[7].1 = app.to_string();
        let mut on = studio(&files)?;
        on.open("design/showcase.app.json")?;
        let Studio { mut b, live: _live, dir: _dir } = on;
        wait_for(&mut b, &renders(2, "About this library"), "both renders")?;
        // The route, mode and theme pickers all show.
        wait_for(&mut b, "['Components · /','System','brand'].every(t=>[...document.querySelectorAll('*')].some(e=>e.textContent.trim()===t))", "the pickers")?;
        let controls = "const named=n=>[...document.querySelectorAll('[aria-label]')].find(e=>n.includes(e.getAttribute('aria-label'))&&e.getBoundingClientRect().width>0);\
            const a=named(['Show files','Hide files']),z=named(['Show settings','Hide settings']);\
            let foot=a;while(foot&&!foot.contains(z))foot=foot.parentElement;\
            const all=[...foot.querySelectorAll('button,input,select,[role=button],[role=radio],[role=tab],[role=combobox],[tabindex]:not([tabindex=\"-1\"])')].filter(e=>e.getBoundingClientRect().width>0);\
            return all.filter(e=>!all.some(o=>o!==e&&e.contains(o))).map(e=>{const at=box(e),hit=document.elementFromPoint(at.x+at.w/2,at.y+at.h/2);\
            return {name:e.getAttribute('aria-label')||e.textContent.trim()||e.tagName,at,clear:e===hit||e.contains(hit)}})";
        let mut failures = Vec::new();
        for mode in ["Both", "Custom"] {
            resize(&mut b, 1440, 900)?;
            settle(&mut b)?;
            press_page(&mut b, mode)?;
            for (width, height) in [(1440u32, 900u32), (820, 900), (700, 900), (390, 844)] {
                resize(&mut b, width, height)?;
                settle(&mut b)?;
                let found: Vec<Control> = read(&mut b, controls)?;
                // Files, five widths, the route, mode, theme and settings,
                // and Custom's width.
                let least = if mode == "Custom" { 11 } else { 10 };
                if found.len() < least {
                    failures.push(format!("{mode} at {width}: only {} controls: {found:?}", found.len()));
                }
                let window = Rect { x: 0.0, y: 0.0, w: width.into(), h: height.into() };
                for (i, one) in found.iter().enumerate() {
                    if !one.at.inside(&window) || !one.clear {
                        failures.push(format!("{mode} at {width}: {one:?} is off the window or covered"));
                    }
                    for other in &found[i + 1..] {
                        if one.at.overlaps(&other.at) {
                            failures.push(format!("{mode} at {width}: {one:?} overlaps {other:?}"));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }

    /// A screen with a project image and a web address on the `image`
    /// primitive, each `IMAGE_SIDE` square.
    fn gallery() -> String {
        let image = |id: &str, src: &str, alt: &str| {
            json!({"id": id, "c": "image", "props": {"src": {"image": src}, "alt": {"text": alt}, "style": {"sheet": "pic"}}})
        };
        json!({"format": 3, "kind": "screen", "name": "Gallery",
            "sheets": {"pic": {"base": {"width": {"px": IMAGE_SIDE}, "height": {"px": IMAGE_SIDE}}}},
            "body": [{"id": "root", "c": "view", "children": [
                image("local", "/assets/pixel.png", "Local pixel"),
                image("remote", "https://images.test/pixel.png", "Remote pixel"),
            ]}]})
        .to_string()
    }

    const IMAGE_SIDE: f64 = 40.0;

    /// The images in render frame `frame` (a querySelectorAll index): both
    /// decoded.
    fn images_drawn(frame: usize) -> String {
        format!("(()=>{{const d=document.querySelectorAll('iframe')[{frame}].contentDocument,i=[...d.images];\
            return i.length===2&&i.every(i=>i.complete&&i.naturalWidth>0)}})()")
    }

    /// Both images of [`gallery`] take their size, inside their frame.
    fn assert_images_placed(b: &mut Browser, frame: usize, width: f64) -> Result<()> {
        let images: Vec<Rect> = read(b, &format!("return [...document.querySelectorAll('iframe')[{frame}].contentDocument.images].map(box)"))?;
        let window = Rect { x: 0.0, y: 0.0, w: width, h: 900.0 };
        assert!(
            images.len() == 2 && images.iter().all(|i| (i.w - IMAGE_SIDE).abs() <= SLACK && (i.h - IMAGE_SIDE).abs() <= SLACK && i.inside(&window)),
            "frame {frame}: {images:?}"
        );
        assert!(!images[0].overlaps(&images[1]), "frame {frame}: {images:?}");
        Ok(())
    }

    /// The parts of a colour or image over its checkerboard, and what holds
    /// them.
    #[derive(Debug, serde::Deserialize)]
    struct Checked {
        checker: Rect,
        over: Rect,
        row: Rect,
        /// The painted part is what a click at its centre hits.
        clear: bool,
    }

    /// The page's checkerboard, what is drawn over it, and their row: the
    /// first element around them whose text says `named`.
    fn over_checker(b: &mut Browser, named: &str) -> Result<Checked> {
        read(b, &format!(
            "const checker=document.querySelector('img[src^=\"data:image/svg\"]');\
             if(!checker)throw Error(document.body.innerText);\
             let row=checker;while(!row.textContent.includes({named:?}))row=row.parentElement;\
             const painted=checker.nextElementSibling.firstElementChild;\
             row.scrollIntoView({{block:'nearest'}});\
             const at=box(painted),hit=document.elementFromPoint(at.x+at.w/2,at.y+at.h/2);\
             return {{checker:box(checker),over:at,row:box(row),clear:painted===hit||painted.contains(hit)}}"
        ))
    }

    /// T-9 and T-23's last step (website builder UC-4, UC-11, API-5,
    /// API-11): an image uploaded through the studio's route, and an
    /// `https://` image, draw in the live preview at both widths and in
    /// design_preview's renderer. Its thumbnail lies inside its row in the
    /// Images tab (review finding 2), and a colour with alpha inside its card
    /// on the theme page (finding 3).
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn uploaded_and_remote_images_draw_in_the_live_preview_and_design_preview() -> Result<()> {
        use std::io::{Read as _, Write as _};
        const PATH: &str = "design/gallery.screen.json";
        let mut files = themed();
        // A colour that lets the checkerboard show.
        let mut theme: Json = serde_json::from_str(&files[1].1)?;
        theme["modes"]["light"]["tokens"]["color-border"] = json!({"color": "#FF000080"});
        files[1].1 = theme.to_string();
        files.push((PATH, gallery()));
        let mut on = studio(&files)?;
        let port = on.live.port();
        let http = |request: String, body: &[u8]| -> Result<String> {
            let mut stream = TcpStream::connect(("127.0.0.1", port))?;
            stream.write_all(request.as_bytes())?;
            stream.write_all(body)?;
            let mut answer = String::new();
            stream.read_to_string(&mut answer)?;
            Ok(answer)
        };
        let pixel = crate::live::tests::pixel();
        on.b.stub_https("https://images.test/", pixel.clone())?;
        // Upload as the studio does: the token from the page, then POST.
        let page = http(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"), b"")?;
        let needle = format!("name=\"{}\" content=\"", crate::live::TOKEN_META);
        let token = &page[page.find(&needle).context("the token")? + needle.len()..];
        let token = &token[..token.find('"').context("the token's end")?];
        let answer = http(
            format!("POST /assets?name=pixel.png HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{}: {token}\r\nContent-Length: {}\r\n\r\n", crate::live::TOKEN_HEADER, pixel.len()),
            &pixel,
        )?;
        assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("/assets/pixel.png"), "{answer}");
        on.open(PATH)?;
        let Studio { mut b, live, dir } = on;

        wait_for(&mut b, "document.querySelectorAll('iframe').length===2", "phone and desktop renders")?;
        for (frame, width) in [(0, 390.0), (1, 1280.0)] {
            if let Err(e) = wait_for(&mut b, &images_drawn(frame), &format!("both images in render {frame}")) {
                let images = b.evaluate(&format!("(()=>{{const d=document.querySelectorAll('iframe')[{frame}].contentDocument;return JSON.stringify({{images:[...d.images].map(i=>[i.src,i.complete,i.naturalWidth]),text:d.body.innerText}})}})()"))?;
                bail!("{e}\nrender {frame}: {images}");
            }
            assert_images_placed(&mut b, frame, width)?;
        }

        // The thumbnail, in the Images tab.
        press_page(&mut b, "Images")?;
        wait_for(&mut b, "(()=>{const i=document.querySelector('img[alt=\"pixel.png\"]');return i&&i.complete&&i.naturalWidth>0})()", "the thumbnail")?;
        settle(&mut b)?;
        let thumb = over_checker(&mut b, "pixel.png")?;
        let picture: Rect = read(&mut b, "return box(document.querySelector('img[alt=\"pixel.png\"]'))")?;
        let side: Rect = read(&mut b, "return box([...document.querySelectorAll('[aria-label=\"Files\"]')].find(e=>e.querySelector('img[alt=\"pixel.png\"]')))")?;
        assert!(thumb.row.inside(&side), "{thumb:?} in {side:?}");
        for part in [thumb.checker, thumb.over, picture] {
            assert!(part.w > 1.0 && part.h > 1.0 && part.inside(&thumb.row), "{part:?} outside its row: {thumb:?}");
        }
        assert!(thumb.clear, "{thumb:?}");

        // The alpha swatch, on the theme page.
        // Only the hash differs, which would not load the page again.
        b.call("Page.navigate", json!({"url": "about:blank"}))?;
        b.call("Page.navigate", json!({"url": live.url(Some("design/themes/brand.theme.json"))}))?;
        wait_for(&mut b, "!document.querySelector('img[alt=\"pixel.png\"]')&&document.body.innerText.includes('color-border')&&document.querySelector('img[src^=\"data:image/svg\"]')", "the theme page")?;
        settle(&mut b)?;
        let swatch = over_checker(&mut b, "color-border")?;
        for part in [swatch.checker, swatch.over] {
            assert!(part.w > 1.0 && part.h > 1.0 && part.inside(&swatch.row), "{part:?} outside its card: {swatch:?}");
        }
        assert!((swatch.over.x - swatch.checker.x).abs() <= SLACK && (swatch.over.y - swatch.checker.y).abs() <= SLACK, "{swatch:?}");
        // One card, not the whole page: its text names no other token.
        assert!(swatch.row.h < 200.0 && swatch.clear, "{swatch:?}");

        // design_preview's renderer, served privately with the project's assets.
        let source = crate::live::source3(dir.path(), PATH, &Default::default()).map_err(anyhow::Error::msg)?;
        let mut still = Browser::launch(Some(dir.path().canonicalize()?))?;
        still.stub_https("https://images.test/", pixel)?;
        for width in [390, 1280] {
            let (_, png) = still.render(&json!({"source": source, "mode": "light"}), width, true)?;
            assert!(png.is_some());
            assert_eq!(still.evaluate(&images_drawn(0))?, true, "design_preview at {width}");
            assert_images_placed(&mut still, 0, width.into())?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn web_upload_and_actions() -> Result<()> {
        let mut b = Browser::launch(None)?;
        let app = json!({"app":fixture("portfolio.app"),"screens":{"design/index.screen.json":fixture("index.screen"),"design/project.screen.json":fixture("project.screen")}});
        let request = |source: &Json| json!({"source":source.to_string(),"try_legacy":true});
        let mut settings = fixture("settings.screen");
        settings["theme"] = json!({"base":"light","tokens":{"color.surface":{"color":"#fedcba"}}});
        // Use the public drop handler, including the legacy confirmation.
        let uploaded = b.evaluate(&format!(
            r#"(async () => {{
            const files = new DataTransfer()
            files.items.add(new File([{}], 'settings.json', {{type:'application/json'}}))
            window.dispatchEvent(new DragEvent('drop', {{dataTransfer:files}}))
            const wait = async test => {{
                for(let i=0; i<200; i++) {{
                    if (test()) return
                    await new Promise(resolve => setTimeout(resolve,50))
                }}
                throw Error(document.querySelector('output').textContent)
            }}
            await wait(()=>!document.querySelector('#legacy').hidden)
            document.querySelector('#legacy').click()
            await wait(()=>!document.querySelector('details').hidden)
            return document.querySelector('iframe').contentDocument.body.innerText
        }})()"#,
            serde_json::to_string(&settings.to_string())?
        ))?;
        assert!(uploaded.as_str().unwrap().contains("UsageChart"));
        let surface = "getComputedStyle(document.querySelector('iframe').contentDocument.body).getPropertyValue('--color-surface').trim()";
        assert_eq!(b.evaluate(surface)?, "#fedcba");
        for w in [390, 1280] {
            let (text, _) = b.render(&request(&settings), w, false)?;
            assert!(
                text.contains("UsageChart") && text.contains("name_note"),
                "{text}"
            );
            let checked = "document.querySelector('iframe').contentDocument.querySelector('[role=switch]').getAttribute('aria-checked')";
            let before = b.evaluate(checked)?;
            click(&mut b, "Product updates")?;
            assert_ne!(before, b.evaluate(checked)?);
            let text = click(&mut b, "Delete workspace")?;
            assert!(text.contains("Delete this workspace?"), "{text}");
        }
        let (text, _) = b.render(&request(&app), 1280, false)?;
        assert!(text.contains("Open project"), "{text}");
        assert_ne!(b.evaluate(surface)?, "#fedcba");
        let text = click(&mut b, "Open project")?;
        assert!(text.contains("Roadmap"), "{text}");
        assert!(click(&mut b, "Return to projects")?.contains("Portfolio"));
        let mut invite = fixture("invite.screen");
        for (sample, want) in [
            (json!({"error":"Offline"}), "Offline"),
            (json!({"ok":true,"rows":["Sam"]}), "Sam"),
        ] {
            invite["handlers"][0]["do"][0]["preview"] = sample;
            b.render(&request(&invite), 390, false)?;
            let text = click(&mut b, "Invite")?;
            assert!(text.contains(want), "{text}");
            let requests = b.evaluate("document.querySelector('iframe').contentWindow.performance.getEntriesByType('resource').map(e=>new URL(e.name).pathname).filter(path=>!path.startsWith('/pkg/')&&path!=='/frame.js')")?;
            assert_eq!(requests, json!([]));
        }
        let mut members = fixture("members.screen");
        for (sample, q, want) in [
            (json!("loading"), "", "Loading members"),
            (json!({"failed":"Offline"}), "", "Cannot load members"),
            (json!({"rows":[]}), "", "No members yet"),
            (json!({"rows":[]}), "x", "No matching members"),
            (json!({"rows":["Ada"]}), "", "Ada"),
        ] {
            members["resources"][0]["preview"] = sample;
            let mut req = request(&members);
            req["state"] = json!({"query":{"text":q}});
            let (text, _) = b.render(&req, 390, false)?;
            assert!(text.contains(want), "{text}");
        }
        Ok(())
    }
}
