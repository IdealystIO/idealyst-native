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
}
impl Browser {
    /// Headless Chromium on the installed release, served privately.
    pub fn launch() -> Result<Self> {
        Self::launch_at(None)
    }

    /// Headless Chromium on `page`, or on the installed release served
    /// privately when `None`; waits for the release's `preview` hook.
    pub fn launch_at(page: Option<&str>) -> Result<Self> {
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
                            serve(&root, request)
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

    fn call(&mut self, method: &str, params: Json) -> Result<Json> {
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
            if reply["id"] != self.id {
                continue;
            }
            if !reply["error"].is_null() {
                bail!("{method}: {}", reply["error"])
            }
            return Ok(reply["result"].clone());
        }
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

    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn web_upload_and_actions() -> Result<()> {
        let mut b = Browser::launch()?;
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
