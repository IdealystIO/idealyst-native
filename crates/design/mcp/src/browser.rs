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
        let xy = b.evaluate(&format!(
            r#"(()=>{{
            const f=document.querySelectorAll('iframe')[{index}], d=f.contentDocument
            const e=[...d.querySelectorAll('[aria-label]')].find(e=>e.getAttribute('aria-label')==={label:?}) ||
                [...d.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==={label:?})
            if(!e)throw Error(d.body.innerText)
            const outer=f.getBoundingClientRect(), k=outer.width/f.offsetWidth, r=e.getBoundingClientRect()
            return [outer.left+(r.x+r.width/2)*k, outer.top+(r.y+r.height/2)*k]
        }})()"#
        ))?;
        for kind in ["mousePressed", "mouseReleased"] {
            b.call("Input.dispatchMouseEvent", json!({"type":kind,"button":"left","clickCount":1,"x":xy[0],"y":xy[1]}))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn studio_redraws_in_place_and_keeps_the_last_good_drawing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("design"))?;
        let screen = |title: &str| {
            let mut model: Json = serde_json::from_str(include_str!("../../host/tests/fixtures/settings_kit.screen.json")).unwrap();
            model["format"] = json!(2);
            model["kit"] = json!(design_model::stock::KIT);
            model.to_string().replacen("\"Settings\"", &format!("{title:?}"), 1)
        };
        let file = dir.path().join("design/settings.screen.json");
        std::fs::write(&file, screen("Settings"))?;
        let live = crate::live::Live::start(
            crate::service::DesignService::new(dir.path().to_owned(), false),
            crate::live::Live::assets()?,
            Some(0),
            false,
        )?;
        let mut b = Browser::launch_at(Some(&live.url(Some("design/settings.screen.json"))))?;
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":1600,"height":1000,"deviceScaleFactor":1,"mobile":false}))?;
        let renders_say = |text: &str| {
            format!("(()=>{{const f=[...document.querySelectorAll('iframe')];return f.length===2&&f.every(f=>f.contentDocument.body.innerText.includes({text:?}))}})()")
        };
        wait_for(&mut b, &renders_say("Settings"), "phone and desktop renders")?;
        // The phone render really lays out at 390 (its own viewport).
        assert_eq!(b.evaluate("document.querySelectorAll('iframe')[0].contentWindow.innerWidth")?, 390);
        assert_eq!(b.evaluate("document.querySelectorAll('iframe')[1].contentWindow.innerWidth")?, 1280);

        // Regression (resize raised a fake design error): the browser's
        // ResizeObserver warning, from a real resize and as dispatched into
        // each render, is not a design failure, so no banner.
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":1000,"height":900,"deviceScaleFactor":1,"mobile":false}))?;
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
        b.evaluate("new Promise(r=>setTimeout(r,800))")?;
        let page = b.evaluate("document.body.innerText")?;
        assert!(!page.as_str().unwrap().contains("Showing the last good revision") && !page.as_str().unwrap().contains("ResizeObserver"), "{page}");
        assert_eq!(b.evaluate(&renders_say("Settings"))?, true);
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":1600,"height":1000,"deviceScaleFactor":1,"mobile":false}))?;

        // State set by clicking survives a revision, drawn in place (no reload).
        b.evaluate("document.querySelectorAll('iframe').forEach(f=>f.contentWindow.__kept=1)")?;
        let checked = "document.querySelectorAll('iframe')[0].contentDocument.querySelector('[role=switch]').getAttribute('aria-checked')";
        let before = b.evaluate(checked)?;
        press_in_render(&mut b, 0, "Product updates")?;
        wait_for(&mut b, &format!("{checked} !== {before}"), "the switch to flip")?;
        let flipped = b.evaluate(checked)?;
        std::fs::write(&file, screen("Preferences"))?;
        wait_for(&mut b, &renders_say("Preferences"), "the revision")?;
        assert_eq!(b.evaluate("[...document.querySelectorAll('iframe')].every(f=>f.contentWindow.__kept===1)")?, true, "drawn in place");
        assert_eq!(b.evaluate(checked)?, flipped, "state the model still declares is kept");

        // A broken save leaves the last good drawing up under the reason.
        std::fs::write(&file, "{\"format\":2,")?;
        wait_for(&mut b, "document.body.innerText.includes('Showing the last good revision')", "the problem banner")?;
        assert_eq!(b.evaluate(&renders_say("Preferences"))?, true);
        let page = b.evaluate("document.body.innerText")?;
        assert!(page.as_str().unwrap().contains("design/settings.screen.json: EOF"), "the banner says why: {page}");

        // Regression (the marker showed only after a reload): the row's mark
        // follows the push in the open page.
        wait_for(&mut b, "document.body.innerText.includes('settings.screen.json · can')", "the sidebar's can't-read marker")?;

        // The next good save clears both.
        std::fs::write(&file, screen("Fixed"))?;
        wait_for(&mut b, &renders_say("Fixed"), "the fixed revision")?;
        wait_for(&mut b, "!document.body.innerText.includes('Showing the last good revision')", "the banner to clear")?;
        wait_for(&mut b, "document.body.innerText.includes('settings.screen.json') && !document.body.innerText.includes('settings.screen.json · can')", "the marker to clear")?;

        // Narrowness: a real error in a render still raises the banner.
        fire(&mut b, "boom")?;
        wait_for(&mut b, "document.body.innerText.includes('boom')", "a real error's banner")?;

        // Deleting the open file clears nothing stale: the row goes.
        std::fs::write(&file, "{\"format\":2,")?;
        wait_for(&mut b, "document.body.innerText.includes('settings.screen.json · can')", "the marker again")?;
        std::fs::remove_file(&file)?;
        wait_for(&mut b, "!document.body.innerText.includes('settings.screen.json')", "the deleted file's row to go")?;
        Ok(())
    }

    /// A screen with a project image on idea-ui's `Image` and a web
    /// address on the `image` primitive.
    fn gallery(local: &str) -> String {
        json!({"format":2,"kit":design_model::stock::KIT,"name":"GalleryScreen","kind":"screen","palette":["kit","primitives"],
            "tree":{"id":"root","c":"idea_ui::Stack","children":[
                {"id":"local","c":"idea_ui::Image","props":{"src":{"text":local},"alt":{"text":"Local pixel"}}},
                {"id":"remote","c":"image","props":{"src":{"text":"https://images.test/pixel.png"},"alt":{"text":"Remote pixel"}}}
            ]}})
        .to_string()
    }

    /// The images in render frame `frame` (a querySelectorAll index): all
    /// decoded with a size, none showing its alt instead.
    fn images_drawn(frame: usize) -> String {
        format!("(()=>{{const d=document.querySelectorAll('iframe')[{frame}].contentDocument,i=[...d.images];\
            return i.length===2&&i.every(i=>i.complete&&i.naturalWidth>0)&&!d.body.innerText.includes('Image unavailable')}})()")
    }

    /// T-9 and T-23's last step (website builder UC-4, UC-11, API-5,
    /// API-11): an image uploaded through the studio's route, and an
    /// `https://` image, draw in the live preview at both widths and in
    /// design_preview's renderer.
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn uploaded_and_remote_images_draw_in_the_live_preview_and_design_preview() -> Result<()> {
        use std::io::{Read as _, Write as _};
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("design"))?;
        let live = crate::live::Live::start(
            crate::service::DesignService::new(dir.path().to_owned(), false),
            crate::live::Live::assets()?,
            Some(0),
            false,
        )?;
        let port = live.port();
        let http = |request: String, body: &[u8]| -> Result<String> {
            let mut stream = TcpStream::connect(("127.0.0.1", port))?;
            stream.write_all(request.as_bytes())?;
            stream.write_all(body)?;
            let mut answer = String::new();
            stream.read_to_string(&mut answer)?;
            Ok(answer)
        };
        // Upload as the studio does: the token from the page, then POST.
        let page = http(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"), b"")?;
        let needle = format!("name=\"{}\" content=\"", crate::live::TOKEN_META);
        let token = &page[page.find(&needle).context("the token")? + needle.len()..];
        let token = &token[..token.find('"').unwrap()];
        let pixel = crate::live::tests::pixel();
        let answer = http(
            format!("POST /assets?name=pixel.png HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{}: {token}\r\nContent-Length: {}\r\n\r\n", crate::live::TOKEN_HEADER, pixel.len()),
            &pixel,
        )?;
        assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("/assets/pixel.png"), "{answer}");
        std::fs::write(dir.path().join("design/gallery.screen.json"), gallery("/assets/pixel.png"))?;

        let mut b = Browser::launch_at(Some("about:blank"))?;
        b.stub_https("https://images.test/", pixel.clone())?;
        b.call("Page.navigate", json!({"url": live.url(Some("design/gallery.screen.json"))}))?;
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":1600,"height":1000,"deviceScaleFactor":1,"mobile":false}))?;
        wait_for(&mut b, "document.querySelectorAll('iframe').length===2", "phone and desktop renders")?;
        for frame in [0, 1] {
            if let Err(e) = wait_for(&mut b, &images_drawn(frame), &format!("both images in render {frame}")) {
                let images = b.evaluate(&format!("(()=>{{const d=document.querySelectorAll('iframe')[{frame}].contentDocument;return JSON.stringify({{images:[...d.images].map(i=>[i.src,i.complete,i.naturalWidth]),text:d.body.innerText}})}})()"))?;
                bail!("{e}\nrender {frame}: {images}");
            }
        }

        // design_preview's renderer, served privately with the project's assets.
        let mut still = Browser::launch(Some(dir.path().canonicalize()?))?;
        still.stub_https("https://images.test/", pixel)?;
        let request = json!({"source": gallery("/assets/pixel.png"), "state": {}});
        for width in [390, 1280] {
            let (_, png) = still.render(&request, width, true)?;
            assert!(png.is_some());
            assert_eq!(still.evaluate(&images_drawn(0))?, true, "design_preview at {width}");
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
            let requests = b.evaluate("document.querySelector('iframe').contentWindow.performance.getEntriesByType('resource').map(e=>new URL(e.name).pathname).filter(path=>!path.startsWith('/pkg/'))")?;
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
