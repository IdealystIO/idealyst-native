//! End-to-end: a body edit under `idealyst dev --web --local` lands as a
//! wasm hot patch in a RUNNING page, with app state intact and no reload;
//! a shape edit still rebuilds and reloads.
//!
//! Every piece of the tier has unit tests and `build-web`'s
//! `wasm_patch_roundtrip` compiles a real crate through it. Neither can
//! see what actually broke the tier three times on its way to working:
//! a symbol the base knew by a second name, a JS shim with no table
//! slot, and a relocation function the resolver threw away — the last
//! one only visible as "null function" inside the browser, after the
//! patch had applied. So this drives the real thing:
//!
//! 1. Materialize a small app (a counter, a free function whose body is
//!    edited, a `#[component]` whose shape is edited), path-pinned to the
//!    in-tree framework crates.
//! 2. Spawn the actual `idealyst dev --web --local` binary.
//! 3. Open the page in headless Chrome and talk to it over the DevTools
//!    protocol: bump the counter, set a marker on `window`.
//! 4. Edit a function body. Poll until the new text is on screen, then
//!    assert the counter kept its value and the marker is still there —
//!    a reload would have cleared both — that a `thread_local` signal
//!    cache still reads (the rebuild keeps the page's world), and that the
//!    patched body reads a `static` the base's click handler wrote (the
//!    patch uses the page's statics, not copies of its own).
//!    Then edit a `const HEADLINE: &str`'s value: a hot patch too.
//! 5. Add a prop to the component. Poll until the page shows it, and
//!    assert the marker is GONE: a shape change must rebuild and reload.
//!
//! A second test, `a_workspace_library_edit_patches_the_running_page`,
//! does the same for a TWO-crate workspace: the app plus a library crate
//! of its workspace holding a component and a function the app calls
//! directly. A body edit in the library lands as a patch (the app's
//! direct call and the component's click handler both run the new code),
//! a later edit of the app alone still carries the library's edit, a
//! private const read only by the library's component is a hot patch, a
//! `pub const` value edit in the library (read by the app) rebuilds and
//! reloads, and a shape edit in the library rebuilds and reloads.
//!
//! `a_patch_keeps_text_from_the_mount_walk_and_resets_a_screen_opened_since`
//! pins which `text_input`s keep their text across a patch.
//!
//! `regression_boot_effects_and_tasks_run_patched_code_across_reload_and_restart`
//! is the lumiboard shape: a root that is a plain function (no
//! `#[component]`) with an `effect!` and a `spawn_then` callback. Edits to
//! both, `log_info!` lines added included, must reach the page by a patch
//! (no reload), survive a reload and a burst of saves, and a restart with an
//! offline edit. It reads the console over DevTools to see the logs fire.
//!
//! Both apps link no wasm-bindgen, so they build in own mode — the
//! wasm-bindgen CLI never runs, and the test asserts it from the build's
//! timing line.
//!
//! `#[ignore]`d: it compiles the framework for wasm32 and needs Chrome
//! (or `IDEALYST_BROWSER`). Run it deliberately:
//!
//! ```text
//! cargo test -p idealyst-cli --test wasm_hot_patch_e2e -- --ignored --nocapture
//! ```

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("crates/tools/cli has a workspace root 3 levels up")
        .to_path_buf()
}

const APP_RS: &str = r#"
use std::cell::RefCell;
use std::sync::atomic::{AtomicI32, Ordering};

use runtime_core::{component, signal, ui, Element, Signal};

thread_local! {
    // A world-lifetime cache, the shape real apps have (CrewForge keeps
    // several). A rebuild that replaced the world left this pointing into
    // a dead one, and the first render after a patch panicked.
    static VISITS: RefCell<Option<Signal<i32>>> = const { RefCell::new(None) };
}

fn visits() -> Signal<i32> {
    VISITS.with(|c| *c.borrow_mut().get_or_insert_with(|| runtime_core::unscope(|| signal(41))))
}

#[component]
fn Badge(label: String) -> Element {
    ui! { view { text { "[ {label} ]" } } }
}

// A const VALUE this test edits. Every reader is a function body, so the
// edit is a hot patch: the patch re-emits the crate and `Root` reads the
// new value.
const HEADLINE: &str = "headline v1";

// Written by the "+1" handler and read by the edited body: the CrewForge
// sign-in shape. Clicks made before a patch go through the BASE's
// handler, so the patched `logic_line` shows them only if it reads the
// running page's copy of the static rather than one of its own.
static SIGN_INS: AtomicI32 = AtomicI32::new(0);

// The body this test edits. A plain function: it reaches the screen
// only because `Root` — redirected through the jump table — calls the
// patch's copy of it.
fn logic_line(n: i32) -> String {
    format!("logic v1 -> {} signed {}", n * 2, SIGN_INS.load(Ordering::SeqCst))
}

#[component]
fn Root() -> Element {
    let count = signal(0i32);
    let bump = move || {
        SIGN_INS.fetch_add(1, Ordering::SeqCst);
        count.set(count.get() + 1)
    };
    ui! {
        view {
            Badge(label = "draft".to_string())
            text { HEADLINE }
            text { move || format!("count = {}", count.get()) }
            button(label = "+1".to_string(), on_click = bump)
            text { move || logic_line(count.get()) }
            text { move || format!("visits = {}", visits().get()) }
        }
    }
}

pub fn app() -> Element {
    ui! { Root() }
}
"#;

const LIB_RS: &str = r#"
mod app;
pub use app::app;

pub fn register_scene_extensions<H: runtime_scene::Host>(
    _registry: &mut runtime_scene::Registry<H>,
) {
}

pub fn scene_app() -> runtime_core::Element {
    app()
}
"#;

const INDEX_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
  <head><meta charset="utf-8" /><base href="/" /><title>hot patch e2e</title></head>
  <body>
    <div id="app"></div>
    <script type="module">
      import init from "/pkg/hotpatch_e2e.js";
      init();
    </script>
  </body>
</html>
"#;

/// Start the materialized app from the framework's own `Cargo.lock`.
///
/// Without one, every run resolved its dependencies fresh and floated to
/// the newest `wasm-bindgen` on crates.io, and needed a `wasm-bindgen`
/// CLI of whatever version happened to be newest — a new release could
/// fail the initial build, nowhere near the hot patch this exists to
/// check (0.2.128's `WebAssembly.JSTag` tag import did, until wasm-carve
/// learned tags). Seeded from the repo's lock, the app
/// builds the versions the framework is tested with, and the CLI on
/// `PATH` has to match those (cargo prunes the entries it does not use).
fn seed_lockfile(dir: &Path, repo: &Path) {
    std::fs::copy(repo.join("Cargo.lock"), dir.join("Cargo.lock"))
        .expect("copy the framework's Cargo.lock into the materialized app");
}

fn materialize(dir: &Path, repo: &Path) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    seed_lockfile(dir, repo);
    let dep = |p: &str| repo.join(p).display().to_string();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "hotpatch-e2e"
version = "0.0.1"
edition = "2021"
publish = false

[lib]
crate-type = ["rlib"]

[dependencies]
idealyst = {{ path = "{idealyst}" }}
runtime-core = {{ path = "{core}" }}
runtime-vocabulary = {{ path = "{vocab}" }}
runtime-scene = {{ path = "{scene}" }}
web-glue = {{ path = "{glue}" }}

[package.metadata.idealyst.app]
name = "Hot Patch E2E"
bundle_id = "com.example.hotpatch_e2e"
version = "0.0.1"
targets = ["web"]

[workspace]
"#,
            idealyst = dep("crates/idealyst"),
            core = dep("crates/runtime/core"),
            vocab = dep("crates/runtime/vocabulary"),
            scene = dep("crates/runtime/scene"),
            glue = dep("crates/runtime/web-glue"),
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), LIB_RS).unwrap();
    std::fs::write(dir.join("src/app.rs"), APP_RS).unwrap();
    std::fs::write(dir.join("src/main.rs"), "idealyst::entry!(hotpatch_e2e);\n").unwrap();
    std::fs::write(dir.join("index.html"), INDEX_HTML).unwrap();
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Kills its children on drop, so a failed assertion does not leave a
/// dev server or a browser running.
struct Session {
    children: Vec<Child>,
    log: Arc<Mutex<String>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Session {
    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    fn wait_for_log(&self, needle: &str, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        while Instant::now() < deadline {
            if self.log().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }
}

fn pump(reader: impl Read + Send + 'static, log: Arc<Mutex<String>>) {
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            eprintln!("{line}");
            let mut log = log.lock().unwrap();
            log.push_str(&line);
            log.push('\n');
        }
    });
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

/// A minimal GET. Chrome's DevTools HTTP endpoint keeps the connection
/// open after the response whatever the request says, so reading to EOF
/// hangs forever; read exactly `Content-Length` bytes instead, under a
/// timeout.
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

/// A DevTools-protocol connection to one page.
struct Page {
    ws: tungstenite::WebSocket<TcpStream>,
    next_id: u64,
    /// The text of every `console.*` call the page made since
    /// [`Page::capture_console`], in order (read as replies arrive).
    console: Vec<String>,
}

impl Page {
    fn attach(debug_port: u16) -> Page {
        let deadline = Instant::now() + Duration::from_secs(30);
        let ws_url = loop {
            // Pick the PAGE target. Chrome lists its own UI surfaces too
            // (the omnibox popup is `"type": "browser_ui"` with a
            // `/devtools/page/` URL), and evaluating in one of those
            // never sees the app.
            let page = http_get(debug_port, "/json/list")
                .and_then(|body| serde_json::from_str::<Value>(&body).ok())
                .and_then(|list| {
                    list.as_array()?.iter().find_map(|t| {
                        let is_app = t["type"] == "page"
                            && t["url"].as_str().is_some_and(|u| u.starts_with("http"));
                        is_app.then(|| t["webSocketDebuggerUrl"].as_str().map(str::to_string))?
                    })
                });
            if let Some(url) = page {
                break url;
            }
            assert!(Instant::now() < deadline, "Chrome never exposed the app's page target");
            std::thread::sleep(Duration::from_millis(200));
        };
        let stream = TcpStream::connect(("127.0.0.1", debug_port)).unwrap();
        let (ws, _) = tungstenite::client(ws_url.as_str(), stream).expect("CDP handshake");
        Page { ws, next_id: 1, console: Vec::new() }
    }

    /// Evaluate `expr` in the page and return its JSON value.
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
            let reply = self.ws.read().expect("CDP read");
            let tungstenite::Message::Text(text) = reply else { continue };
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["id"].as_u64() == Some(id) {
                return v["result"]["result"]["value"].clone();
            }
            if v["method"] == "Runtime.consoleAPICalled" {
                let line: Vec<String> = v["params"]["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| a["value"].as_str().map(str::to_string).unwrap_or_else(|| a.to_string()))
                    .collect();
                self.console.push(line.join(" "));
            }
        }
    }

    /// Start recording console calls (`Runtime.enable`). The domain stays
    /// on across navigations, so a reload's boot logs are recorded too.
    fn capture_console(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "id": id, "method": "Runtime.enable" });
        self.ws.send(tungstenite::Message::text(msg.to_string())).unwrap();
        loop {
            let reply = self.ws.read().expect("CDP read");
            let tungstenite::Message::Text(text) = reply else { continue };
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["id"].as_u64() == Some(id) {
                return;
            }
        }
    }

    /// Whether a console line containing `needle` arrives within `budget`.
    fn wait_for_console(&mut self, needle: &str, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        while Instant::now() < deadline {
            // Any round trip drains the events that queued before it.
            let _ = self.eval("0");
            if self.console.iter().any(|l| l.contains(needle)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn text(&mut self) -> String {
        self.eval("document.body ? document.body.innerText : ''")
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn wait_for_text(&mut self, needle: &str, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        while Instant::now() < deadline {
            if self.text().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }
}

/// Spawn `idealyst dev --web --local` in `project` and a headless Chrome
/// on it, and attach to the page.
fn start(project: &Path, scratch: &Path) -> (Session, Page) {
    start_with(project, scratch, &[])
}

fn start_with(project: &Path, scratch: &Path, flags: &[&str]) -> (Session, Page) {
    let chrome = browser()
        .expect("this test needs Chrome/Chromium, or IDEALYST_BROWSER pointing at one");
    let log = Arc::new(Mutex::new(String::new()));
    let mut session = Session { children: Vec::new(), log: log.clone() };

    let port = free_port();
    let mut dev = Command::new(env!("CARGO_BIN_EXE_idealyst"))
        .current_dir(project)
        .args(["dev", "--web", "--local", "--port", &port.to_string()])
        .args(flags)
        // This test drives its own Chrome; without this the session also opens
        // the default browser, a second client of every patch.
        .env("IDEALYST_TEST_DRIVER", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn idealyst dev");
    pump(dev.stdout.take().unwrap(), log.clone());
    pump(dev.stderr.take().unwrap(), log.clone());
    session.children.push(dev);

    // A cold framework build for wasm32 is minutes, not seconds.
    assert!(
        session.wait_for_log("livereload HTTP at", Duration::from_secs(900)),
        "the dev session never started serving"
    );

    let debug_port = free_port();
    let profile = scratch.join("chrome-profile");
    session.children.push(
        Command::new(&chrome)
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-sandbox",
                "--disable-dev-shm-usage",
                "--no-first-run",
                "--no-default-browser-check",
            ])
            .arg(format!("--remote-debugging-port={debug_port}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("http://127.0.0.1:{port}/"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Chrome"),
    );
    let page = Page::attach(debug_port);
    (session, page)
}

/// The additive edits CrewForge measured as rebuilds (`idealyst-hotpatch-breakdown.md`
/// tests 3 and 3b), through the real macros, the real dev loop and a real page.
/// `build-web`'s `wasm_patch_additive` proves the pairing with hand-written
/// expansions and `ui-lowering-parity`'s `symbol_stability` proves the macros'
/// symbols; only this proves the two together. Each save must keep the marker
/// a reload would clear.
#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn regression_adding_a_component_or_a_new_file_patches_the_running_page() {
    let repo = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_additive_e2e");
    materialize(&project, &repo);
    let _ = std::fs::remove_dir_all(project.join("src/app"));

    let (session, mut page) = start_with(&project, tmp.path(), &["--experimental-web-additive"]);
    assert!(
        page.wait_for_text("logic v1 -> 0", Duration::from_secs(60)),
        "the app never rendered: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    page.eval(
        "(async () => { \
            const b = [...document.querySelectorAll('button,[role=button]')] \
                .find(e => e.textContent.trim() === '+1'); \
            b.click(); \
            window.__e2e_marker = 'still-here'; \
        })()",
    );
    assert!(
        page.wait_for_text("count = 1", Duration::from_secs(30)),
        "the first click never landed. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );

    let app_rs = project.join("src/app.rs");
    let save = |what: &str, edit: &dyn Fn(String) -> String, shows: &str, session: &Session, page: &mut Page| {
        let source = std::fs::read_to_string(&app_rs).unwrap();
        let edited = edit(source.clone());
        assert_ne!(source, edited, "{what}: the edit changed nothing");
        std::fs::write(&app_rs, edited).unwrap();
        assert!(
            page.wait_for_text(shows, Duration::from_secs(240)),
            "{what} never reached the page. Page: {:?}\nLog tail:\n{}",
            page.text(),
            tail(&session.log()),
        );
        assert_eq!(
            page.eval("window.__e2e_marker"),
            json!("still-here"),
            "{what} reloaded the page instead of patching it. Log tail:\n{}",
            tail(&session.log()),
        );
        assert!(
            page.text().contains("count = 1"),
            "{what} lost app state: {:?}\nLog tail:\n{}",
            page.text(),
            tail(&session.log()),
        );
    };

    // A component ahead of an existing one: its impls would take the numbers
    // of `Badge`'s, were they not scoped to the component.
    save(
        "a component ahead of its neighbour",
        &|s| {
            s.replace(
                "#[component]\nfn Badge(",
                "#[component]\nfn Ahead(label: String) -> Element {\n    ui! { text { \"ahead {label}\" } }\n}\n\n#[component]\nfn Badge(",
            )
            .replace(
                "Badge(label = \"draft\".to_string())",
                "Ahead(label = \"one\".to_string())\n            Badge(label = \"draft\".to_string())",
            )
        },
        "ahead one",
        &session,
        &mut page,
    );

    // CrewForge's test 3: a component, an explicit `#[props]` struct and a
    // hand-written `Default`, at the end of the file. A hand-written impl is
    // numbered ahead of every macro-generated one.
    save(
        "a component, props and a hand-written Default at the end of the file",
        &|s| {
            let added = "\n#[runtime_core::props]\npub struct TrailerProps {\n    pub label: String,\n}\n\n\
                         impl Default for TrailerProps {\n    fn default() -> Self {\n        \
                         Self { label: \"trailer\".to_string().into() }\n    }\n}\n\n\
                         #[component]\nfn Trailer(props: &TrailerProps) -> Element {\n    \
                         let label = props.label.clone();\n    ui! { text { move || label.get() } }\n}\n";
            let rendered =
                s.replace("Ahead(label = \"one\".to_string())", "Ahead(label = \"one\".to_string())\n            Trailer()");
            format!("{rendered}{added}")
        },
        "trailer",
        &session,
        &mut page,
    );

    // CrewForge's test 3b: a component in a new file, with only `mod` and
    // `use` lines and a body edit in the existing file.
    std::fs::create_dir_all(project.join("src/app")).unwrap();
    std::fs::write(
        project.join("src/app/added.rs"),
        "use runtime_core::{component, ui, Element};\n\n\
         #[component]\npub fn Added() -> Element {\n    ui! { text { \"from a new file\" } }\n}\n",
    )
    .unwrap();
    save(
        "a component in a new file",
        &|s| {
            let s = s.replacen("use std::cell::RefCell;", "mod added;\nuse added::Added;\nuse std::cell::RefCell;", 1);
            s.replace("Trailer()", "Trailer()\n            Added()")
        },
        "from a new file",
        &session,
        &mut page,
    );
    assert_own_mode(&session.log());
}

const SEARCH_APP_RS: &str = r#"
use runtime_core::{component, signal, ui, Element, Ref, Route, Screen};
use swap_navigator::{SwapBuilder, SwapHandle, SwapNavigator};

const HOME: Route<()> = Route::<()>::new("home", "/");
const LIST: Route<()> = Route::<()>::new("list", "/list");

#[component]
fn ListScreen() -> Element {
    let query = signal(String::new());
    ui! {
        view {
            text_input(value = query, on_change = move |v: String| query.set(v))
            text { move || format!("screen = [{}]", query.get()) }
        }
    }
}

#[component]
fn Nav() -> Element {
    let nav: Ref<SwapHandle> = Ref::new();
    let builder = SwapNavigator::new(&HOME)
        .screen(HOME, |_| {
            let body: Element = ui! { view { text { "Home" } } };
            Screen::new(body)
        })
        .screen(LIST, |_| {
            let body: Element = ui! { ListScreen() };
            Screen::new(body)
        })
        .layout(|nav| {
            let go = nav.on_select.clone();
            ui! {
                view {
                    nav.outlet
                    button(label = "list", on_click = move || go("list"))
                }
            }
        });
    ui! { builder.bind(nav) }
}

fn logic_line() -> String {
    "logic v1".to_string()
}

#[component]
fn Search() -> Element {
    let query = signal(String::new());
    ui! {
        view {
            text_input(value = query, on_change = move |v: String| query.set(v))
            text { move || format!("walk = [{}]", query.get()) }
        }
    }
}

#[component]
fn Shown() -> Element {
    let query = signal(String::new());
    ui! {
        view {
            text_input(value = query, on_change = move |v: String| query.set(v))
            text { move || format!("shown = [{}]", query.get()) }
        }
    }
}

#[component]
fn Later() -> Element {
    let query = signal(String::new());
    ui! {
        view {
            text_input(value = query, on_change = move |v: String| query.set(v))
            text { move || format!("later = [{}]", query.get()) }
        }
    }
}

#[component]
fn Root() -> Element {
    let shown = signal(true);
    let later = signal(false);
    ui! {
        view {
            Search()
            text { move || logic_line() }
            button(label = "open".to_string(), on_click = move || later.set(true))
            if shown.get() {
                Shown()
            }
            if later.get() {
                Later()
            }
            Nav()
        }
    }
}

pub fn app() -> Element {
    ui! { Root() }
}
"#;

/// A trial report: "a screen's search text is cleared by a patch". What a patch
/// keeps of a `text_input`'s text depends on when its signal was created. A
/// signal created during the mount walk is carried, and the rebuilt DOM input
/// shows it. One created since (a screen navigated to, an `if` turned on) is not
/// recorded, so the first patch resets it; the rebuild then builds that screen in
/// its walk, and later patches carry it. The limit `docs/hot-reload.md` states,
/// pinned here so a change to it is seen.
#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn a_patch_keeps_text_from_the_mount_walk_and_resets_a_screen_opened_since() {
    let repo = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_e2e");
    materialize(&project, &repo);
    let app_rs = project.join("src/app.rs");
    std::fs::write(&app_rs, SEARCH_APP_RS).unwrap();
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    let swap = repo.join("crates/sdk/client/navigators/swap");
    std::fs::write(
        project.join("Cargo.toml"),
        manifest.replace("[package.metadata.idealyst.app]", &format!("swap-navigator = {{ path = \"{}\" }}\n\n[package.metadata.idealyst.app]", swap.display())),
    )
    .unwrap();

    let (session, mut page) = start(&project, tmp.path());
    assert!(page.wait_for_text("logic v1", Duration::from_secs(60)), "the app never rendered: {:?}", page.text());
    let press = |page: &mut Page, label: &str| {
        page.eval(&format!(
            "[...document.querySelectorAll('button,[role=button]')].find(e => e.textContent.trim() === '{label}').click()"
        ));
    };
    // Typed as a browser delivers it: the native setter, then an input event.
    // The order on the page is walk, shown, later, screen.
    let type_all = |page: &mut Page| {
        page.eval(
            "(() => { \
                const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; \
                const inputs = [...document.querySelectorAll('input')]; \
                ['alpha', 'beta', 'gamma', 'delta'].forEach((v, i) => { \
                    set.call(inputs[i], v); \
                    inputs[i].dispatchEvent(new Event('input', { bubbles: true })); \
                }); \
            })()",
        );
    };
    press(&mut page, "open");
    assert!(page.wait_for_text("later = []", Duration::from_secs(5)), "{:?}", page.text());
    press(&mut page, "list");
    assert!(page.wait_for_text("screen = []", Duration::from_secs(5)), "{:?}", page.text());
    type_all(&mut page);
    page.eval("window.__e2e_marker = 'still-here'; 1");
    assert!(page.wait_for_text("screen = [delta]", Duration::from_secs(5)), "{:?}", page.text());

    let patch = |page: &mut Page, from: &str, to: &str| {
        let source = std::fs::read_to_string(&app_rs).unwrap();
        std::fs::write(&app_rs, source.replace(from, to)).unwrap();
        assert!(
            page.wait_for_text(to, Duration::from_secs(120)),
            "the body edit never reached the page. Page: {:?}\nLog tail:\n{}",
            page.text(),
            tail(&session.log()),
        );
        assert_eq!(page.eval("window.__e2e_marker"), json!("still-here"), "the page reloaded");
        let inputs = page.eval("[...document.querySelectorAll('input')].map(i => i.value)");
        let text = page.text();
        eprintln!("[e2e] after {to}: {text:?}, inputs {inputs}");
        (text, inputs)
    };

    let (text, inputs) = patch(&mut page, "logic v1", "logic v2");
    assert!(text.contains("walk = [alpha]"), "a mounted component's signal was not carried: {text:?}");
    assert!(text.contains("shown = [beta]"), "a region shown at mount is built in the walk: {text:?}");
    assert_eq!(inputs, json!(["alpha", "beta", "", ""]), "a carried signal's input must show it; {text:?}");
    assert!(text.contains("later = []"), "{text:?}");
    assert!(text.contains("screen = []"), "the navigator stays on the screen it was on, reset: {text:?}");

    // The rebuild built the region and the screen in its walk: now they carry.
    type_all(&mut page);
    assert!(page.wait_for_text("screen = [delta]", Duration::from_secs(5)), "{:?}", page.text());
    let (text, inputs) = patch(&mut page, "logic v2", "logic v3");
    assert_eq!(inputs, json!(["alpha", "beta", "gamma", "delta"]), "{text:?}");
    assert!(text.contains("later = [gamma]") && text.contains("screen = [delta]"), "{text:?}");
}

#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn a_body_edit_patches_the_running_page_and_a_shape_edit_reloads_it() {
    let repo = repo_root();
    // A stable directory, not a fresh temp one: an armed hot-patch session
    // keys its web target dir by the project path, so a new path every run
    // is a cold framework build every run. The sources are rewritten below,
    // so a previous run's edits never leak in.
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_e2e");
    materialize(&project, &repo);

    let (session, mut page) = start(&project, tmp.path());

    assert!(
        page.wait_for_text("logic v1 -> 0", Duration::from_secs(60)),
        "the app never rendered: {:?}",
        page.text()
    );
    assert_eq!(
        page.eval("typeof window.__idealyst_hot_patch"),
        json!("function"),
        "the page did not publish its hot-patch entry point — was the bundle built with \
         `hot-reload`?"
    );

    // State to lose, and a marker only a reload clears.
    page.eval(
        "(async () => { \
            const b = [...document.querySelectorAll('button,[role=button]')] \
                .find(e => e.textContent.trim() === '+1'); \
            for (let i = 0; i < 3; i++) { b.click(); await new Promise(r => setTimeout(r, 50)); } \
            window.__e2e_marker = 'still-here'; \
        })()",
    );
    assert!(page.wait_for_text("count = 3", Duration::from_secs(5)), "{:?}", page.text());

    // ── the body edit ──────────────────────────────────────────────────
    let app_rs = project.join("src/app.rs");
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(&app_rs, source.replace("logic v1 ->", "logic v2 ->")).unwrap();

    assert!(
        page.wait_for_text("logic v2 -> 6", Duration::from_secs(120)),
        "the body edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    let log_now = session.log();
    assert!(
        log_now.contains("[hotpatch] src/app.rs ·"),
        "the new text arrived, but not through a hot patch:\n{}",
        tail(&log_now)
    );
    assert_own_mode(&log_now);
    assert_eq!(
        page.eval("window.__e2e_marker"),
        json!("still-here"),
        "the page reloaded — a hot patch must not"
    );
    assert!(
        page.text().contains("count = 3"),
        "the counter lost its value across the patch: {:?}",
        page.text()
    );
    assert!(
        page.text().contains("visits = 41"),
        "a thread_local signal cache did not survive the rebuild: {:?}",
        page.text()
    );
    // The patched `logic_line` reads the static the base's handler wrote,
    // not a copy of its own that starts at 0.
    assert!(
        page.text().contains("logic v2 -> 6 signed 3"),
        "the patched code does not read the running page's static: {:?}",
        page.text()
    );

    // What the page fetched is the STRIPPED patch: pairing is done
    // before the `name` and DWARF sections are dropped, and nothing at
    // run time needs them. More than half of a real patch is its name
    // section.
    let served = std::fs::read(project.join("pkg/hotpatch/patch-1.wasm"))
        .expect("the served patch is in the project's pkg/hotpatch");
    let customs: Vec<String> = wasmparser::Parser::new(0)
        .parse_all(&served)
        .filter_map(|p| match p.expect("the served patch parses") {
            wasmparser::Payload::CustomSection(c) => Some(c.name().to_string()),
            _ => None,
        })
        .collect();
    assert!(
        !customs.iter().any(|c| c == "name" || c.starts_with(".debug")),
        "the served patch still carries debug sections: {customs:?}"
    );

    // The patched page still works: the next click runs the patch's code.
    page.eval(
        "[...document.querySelectorAll('button,[role=button]')] \
            .find(e => e.textContent.trim() === '+1').click()",
    );
    assert!(
        page.wait_for_text("logic v2 -> 8 signed 4", Duration::from_secs(5)),
        "{:?}",
        page.text()
    );

    // ── a const VALUE edit ─────────────────────────────────────────────
    // `const HEADLINE: &str` read only by a component body: a hot patch,
    // not a rebuild.
    let patches_before = session.log().matches("[hotpatch] src/app.rs ·").count();
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(&app_rs, source.replace("\"headline v1\"", "\"headline v2\"")).unwrap();
    assert!(
        page.wait_for_text("headline v2", Duration::from_secs(120)),
        "the const edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(
        session.log().matches("[hotpatch] src/app.rs ·").count() > patches_before,
        "the const edit arrived, but not through a hot patch:\n{}",
        tail(&session.log())
    );
    assert_eq!(
        page.eval("window.__e2e_marker"),
        json!("still-here"),
        "the page reloaded — a const value edit must arrive as a hot patch"
    );
    assert!(page.text().contains("count = 4"), "{:?}", page.text());

    // ── a body edit that adds a web-glue binding the base never had ────
    // The patch imports it from `./__idealyst_glue.js` with its JS in the
    // import name; the page compiles it (`__idealystGlue.compileImport`)
    // rather than finding it in the base's glue file — nothing was
    // declared ahead of time.
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(
        &app_rs,
        source.replace(
            "format!(\"logic v2 -> {} signed {}\", n * 2, SIGN_INS.load(Ordering::SeqCst))",
            "web_glue::import! { fn js_triple(n: i32) -> i32 = \"(n) => n * 3\"; }\n    \
             format!(\"glue v3 -> {}\", unsafe { js_triple(n) })",
        ),
    )
    .unwrap();
    assert!(
        page.wait_for_text("glue v3 -> 12", Duration::from_secs(120)),
        "the glue-binding edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert_eq!(
        page.eval("window.__e2e_marker"),
        json!("still-here"),
        "the page reloaded — a new glue binding must arrive as a hot patch"
    );
    let latest_patch = std::fs::read_dir(project.join("pkg/hotpatch"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "wasm"))
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .expect("a served patch");
    let glue_imports = wasmparser::Parser::new(0)
        .parse_all(&std::fs::read(&latest_patch).unwrap())
        .filter_map(|p| match p.expect("the served patch parses") {
            wasmparser::Payload::ImportSection(r) => Some(
                r.into_iter()
                    .filter_map(|i| i.ok())
                    .filter(|i| i.module == "./__idealyst_glue.js" && i.name.contains("js_triple"))
                    .count(),
            ),
            _ => None,
        })
        .sum::<usize>();
    assert_eq!(glue_imports, 1, "{} should import the new binding from the glue namespace", latest_patch.display());

    // ── the shape edit ─────────────────────────────────────────────────
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(
        &app_rs,
        source
            .replace(
                "fn Badge(label: String) -> Element {",
                "fn Badge(label: String, #[prop(default = 7)] n: i32) -> Element {",
            )
            .replace("text { \"[ {label} ]\" }", "text { \"[ {label} ] {n}\" }"),
    )
    .unwrap();

    assert!(
        page.wait_for_text("[ draft ] 7", Duration::from_secs(300)),
        "the shape edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(
        session.log().contains("changed outside its function bodies"),
        "a shape edit has to be routed to a rebuild:\n{}",
        tail(&session.log())
    );
    assert_eq!(
        page.eval("window.__e2e_marker ?? null"),
        Value::Null,
        "a shape edit has to reload the page; the marker survived, so it was patched instead"
    );
}

// ── a restart resumes the patched base ─────────────────────────────

/// A restart after hot patches must not compile the patched sources into a
/// new base before the page comes up (11–18 s on CrewForge, against 3–7 s
/// with nothing changed). The last session's base, its patches and its
/// archives are reused instead when nothing outside the workspace's `.rs`
/// sources moved (`dev_reload::resume`): no cargo, and the page is
/// replayed the patch. An edit made while no session ran is decided as a
/// save of the resumed session.
#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn regression_a_restart_after_a_hot_patch_resumes_the_patched_base() {
    let repo = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_resume_e2e");
    materialize(&project, &repo);
    // Settle the seeded lockfile now. The first build would prune it, and
    // a base whose `Cargo.lock` was written during its build is — rightly
    // — never recorded for a resume: the lock may or may not be in it.
    let settled = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(project.join("Cargo.toml"))
        .stdout(Stdio::null())
        .status()
        .expect("run cargo metadata");
    assert!(settled.success(), "cargo metadata failed on the materialized app");
    let app_rs = project.join("src/app.rs");

    // Session 1: the base, then a hot patch on it.
    {
        let (session, mut page) = start(&project, tmp.path().join("one").as_path());
        assert!(page.wait_for_text("logic v1 -> 0", Duration::from_secs(60)), "{:?}", page.text());
        let source = std::fs::read_to_string(&app_rs).unwrap();
        std::fs::write(&app_rs, source.replace("logic v1 ->", "logic v2 ->")).unwrap();
        assert!(
            page.wait_for_text("logic v2 -> 0", Duration::from_secs(120)),
            "the body edit never reached the page:\n{}",
            tail(&session.log())
        );
        assert!(session.log().contains("[hotpatch] src/app.rs ·"), "{}", tail(&session.log()));
        // The record is written off the loop's thread right after the
        // push; give it a moment before the session is killed.
        std::thread::sleep(Duration::from_secs(3));
    }

    // Session 2: nothing moved — resumed, no cargo, the page patched.
    {
        let (session, mut page) = start(&project, tmp.path().join("two").as_path());
        assert!(
            page.wait_for_text("logic v2 -> 0", Duration::from_secs(60)),
            "the resumed page does not run the patched code: {:?}\n{}",
            page.text(),
            tail(&session.log())
        );
        let log = session.log();
        assert!(log.contains("resumed the last session's base"), "not resumed:\n{}", tail(&log));
        assert!(
            !log.contains("cargo build --target wasm32-unknown-unknown"),
            "a resumed session must not run cargo:\n{}",
            tail(&log)
        );
        // The resumed session patches on: its builder continues the
        // numbering, so no URL a page fetched names new code.
        let source = std::fs::read_to_string(&app_rs).unwrap();
        std::fs::write(&app_rs, source.replace("logic v2 ->", "logic v3 ->")).unwrap();
        assert!(
            page.wait_for_text("logic v3 -> 0", Duration::from_secs(120)),
            "a save in the resumed session never reached the page:\n{}",
            tail(&session.log())
        );
        assert!(project.join("pkg/hotpatch/patch-2.wasm").is_file(), "{}", tail(&session.log()));
        std::thread::sleep(Duration::from_secs(3));
    }

    // Session 3: an edit made while no session ran is decided as a save.
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(&app_rs, source.replace("logic v3 ->", "logic v4 ->")).unwrap();
    {
        let (session, mut page) = start(&project, tmp.path().join("three").as_path());
        assert!(
            page.wait_for_text("logic v4 -> 0", Duration::from_secs(120)),
            "the offline edit never reached the page: {:?}\n{}",
            page.text(),
            tail(&session.log())
        );
        let log = session.log();
        assert!(log.contains("resumed the last session's base"), "{}", tail(&log));
        assert!(log.contains("changed since the last session"), "{}", tail(&log));
        assert!(!log.contains("cargo build --target wasm32-unknown-unknown"), "{}", tail(&log));
    }
}

/// Regression (CrewForge): a tab opened after two hot patches, the second
/// made while no page was connected, showed the BASE build — neither
/// patch — while the status pill said "hot patch". A verifier that opens
/// its own tab checked stale code. A page that connects late must run
/// what the source on disk says.
#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn regression_a_page_opened_after_patches_made_with_no_page_runs_them() {
    let repo = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_late_page_e2e");
    materialize(&project, &repo);
    let app_rs = project.join("src/app.rs");

    let (session, mut page) = start(&project, tmp.path());
    assert!(page.wait_for_text("logic v1 -> 0", Duration::from_secs(60)), "{:?}", page.text());

    // Patch 1, with the page connected.
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(&app_rs, source.replace("logic v1 ->", "logic v2 ->")).unwrap();
    assert!(
        page.wait_for_text("logic v2 -> 0", Duration::from_secs(120)),
        "the first patch never reached the page:\n{}",
        tail(&session.log())
    );

    // No page connected: navigate away, so the event stream closes.
    let origin = page.eval("location.origin").as_str().unwrap().to_string();
    page.eval("location.href = 'about:blank'");
    std::thread::sleep(Duration::from_secs(1));

    // Patch 2, with nobody listening.
    let patched = |log: &str| log.matches("[hotpatch] src/app.rs ·").count();
    let before = patched(&session.log());
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(&app_rs, source.replace("logic v2 ->", "logic v3 ->")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while patched(&session.log()) == before {
        assert!(Instant::now() < deadline, "the second save never patched:\n{}", tail(&session.log()));
        std::thread::sleep(Duration::from_millis(250));
    }

    // A fresh page load.
    page.eval(&format!("location.href = '{origin}/'"));
    assert!(
        page.wait_for_text("logic v3 -> 0", Duration::from_secs(60)),
        "a page opened after the patches does not run them: {:?}\n{}",
        page.text(),
        tail(&session.log())
    );
}

// ── boot code: effects and tasks in a root function ─────────────────

/// The lumiboard shape: the app root is a plain function (not a
/// `#[component]`) that creates an effect and starts a `spawn_then` task
/// while it builds. The edits that went stale there ADDED `log_info!`
/// statements to those closures.
const BOOT_APP_RS: &str = r#"
use runtime_core::{effect, signal, ui, Element, Signal};

pub fn app() -> Element {
    boot_app()
}

pub fn boot_app() -> Element {
    let note: Signal<String> = signal(String::new());
    let task: Signal<String> = signal(String::new());
    effect!({
        note.set("effect v1".to_string());
    });
    runtime_core::spawn_then(async { 7 }, move |n: i32| {
        task.set(format!("task v1 {n}"));
    });
    ui! {
        view {
            text { move || note.get() }
            text { move || task.get() }
        }
    }
}
"#;

/// Regression (lumiboard, CLI 3.0): after hot patches, edits to an
/// `effect!` and a `spawn_then` callback in the root function, including
/// added `log_info!` lines, were not running: not after the patch, not
/// after a page reload, and not after a restart that resumed the base.
/// Each step here checks the screen AND the console.
#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn regression_boot_effects_and_tasks_run_patched_code_across_reload_and_restart() {
    let repo = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_boot_e2e");
    let _ = std::fs::remove_dir_all(&project);
    materialize(&project, &repo);
    std::fs::write(project.join("src/app.rs"), BOOT_APP_RS).unwrap();
    // Settle the lockfile before the first build (see the resume test).
    let settled = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(project.join("Cargo.toml"))
        .stdout(Stdio::null())
        .status()
        .expect("run cargo metadata");
    assert!(settled.success());
    let app_rs = project.join("src/app.rs");
    let edit = |from: &str, to: &str| {
        let source = std::fs::read_to_string(&app_rs).unwrap();
        assert!(source.contains(from), "{from} not in the source");
        std::fs::write(&app_rs, source.replace(from, to)).unwrap();
    };
    // The whole session log, kept where a failed run can be read: the
    // assertion messages carry only its tail.
    let log_file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_boot_e2e.log");
    let keep = |session: &Session| {
        let _ = std::fs::write(&log_file, session.log());
    };

    {
        let (session, mut page) = start(&project, tmp.path().join("one").as_path());
        page.capture_console();
        assert!(page.wait_for_text("effect v1", Duration::from_secs(60)), "{:?}", page.text());
        assert!(page.wait_for_text("task v1 7", Duration::from_secs(30)), "{:?}", page.text());
        page.eval("window.__kept = 1");

        // 1. A literal edit in both closures: a hot patch, no reload.
        edit("effect v1", "effect v2");
        edit("task v1", "task v2");
        keep(&session);
        assert!(
            page.wait_for_text("effect v2", Duration::from_secs(120))
                && page.wait_for_text("task v2 7", Duration::from_secs(30)),
            "step 1: the patch never reached the boot closures: {:?}\n{}",
            page.text(),
            tail(&session.log())
        );
        keep(&session);
        assert_eq!(page.eval("window.__kept"), json!(1), "step 1 reloaded:\n{}", tail(&session.log()));

        // 2. ADD log_info! statements to both closures, as lumiboard did.
        edit(
            "note.set(\"effect v2\".to_string());",
            "runtime_core::log_info!(\"boot effect ran v3\");\n        note.set(\"effect v3\".to_string());",
        );
        edit(
            "task.set(format!(\"task v2 {n}\"));",
            "runtime_core::log_info!(\"boot task ran v3\");\n        task.set(format!(\"task v3 {n}\"));",
        );
        let shown = page.wait_for_text("effect v3", Duration::from_secs(180))
            && page.wait_for_text("task v3 7", Duration::from_secs(30));
        let logged = page.wait_for_console("boot effect ran v3", Duration::from_secs(10))
            && page.wait_for_console("boot task ran v3", Duration::from_secs(10));
        keep(&session);
        assert!(
            shown && logged,
            "step 2: added log lines (shown {shown}, logged {logged}): {:?}\nconsole: {:?}\n{}",
            page.text(),
            page.console,
            tail(&session.log())
        );

        // 3. Reload: the page loads the base and is replayed the patches.
        page.console.clear();
        page.eval("location.reload()");
        std::thread::sleep(Duration::from_secs(1));
        let shown = page.wait_for_text("effect v3", Duration::from_secs(60))
            && page.wait_for_text("task v3 7", Duration::from_secs(30));
        let logged = page.wait_for_console("boot effect ran v3", Duration::from_secs(10));
        keep(&session);
        assert!(
            shown && logged,
            "step 3: after a reload (shown {shown}, logged {logged}): {:?}\nconsole: {:?}\n{}",
            page.text(),
            page.console,
            tail(&session.log())
        );

        // 4. Several saves in a row, the last one wins.
        for v in ["v4", "v5", "v6"] {
            let source = std::fs::read_to_string(&app_rs).unwrap();
            let prev = source.split("boot effect ran ").nth(1).unwrap()[..2].to_string();
            edit(&format!("boot effect ran {prev}"), &format!("boot effect ran {v}"));
            edit(&format!("effect {prev}"), &format!("effect {v}"));
            std::thread::sleep(Duration::from_millis(400));
        }
        keep(&session);
        assert!(
            page.wait_for_text("effect v6", Duration::from_secs(180)),
            "step 4: after a burst of saves: {:?}\n{}",
            page.text(),
            tail(&session.log())
        );
        std::thread::sleep(Duration::from_secs(3));
    }

    // 5. Restart with an edit made while no session ran.
    edit("effect v6", "effect v7");
    edit("boot effect ran v6", "boot effect ran v7");
    {
        let (session, mut page) = start(&project, tmp.path().join("two").as_path());
        page.capture_console();
        let shown = page.wait_for_text("effect v7", Duration::from_secs(180));
        let logged = page.wait_for_console("boot effect ran v7", Duration::from_secs(20));
        keep(&session);
        assert!(
            shown && logged,
            "step 5: after a restart (shown {shown}, logged {logged}): {:?}\nconsole: {:?}\n{}",
            page.text(),
            page.console,
            tail(&session.log())
        );
    }
    let _ = std::fs::remove_dir_all(&project);
}

// ── the two-crate workspace ──────────────────────────────────────────

const WS_SHARED_RS: &str = r#"
use runtime_core::{component, signal, ui, Element};

// How far one click moves the shared counter. Called from the
// component's click handler, so a new body shows on the NEXT click.
fn shared_step() -> i32 {
    1
}

// Private, and read only by `SharedCounter`'s body — codegened once, in
// THIS crate — so editing it is a hot patch of this crate (the CrewForge
// landing screen's `HEADLINE` shape).
const CARD_HEADLINE: &str = "card headline v1";

#[component]
pub fn SharedCounter(title: String) -> Element {
    let clicks = signal(0i32);
    let press = move || clicks.set(clicks.get() + shared_step());
    ui! {
        view {
            text { "{title}" }
            text { CARD_HEADLINE }
            text { move || format!("shared clicks = {}", clicks.get()) }
            button(label = "shared +".to_string(), on_click = press)
        }
    }
}

// Read by the APP: its value is copied into the app's code, from this
// crate's metadata — which a patch does not regenerate. So editing it
// rebuilds rather than patching the app with the old value.
pub const SHARED_TAG: &str = "tag v1";

// Called DIRECTLY by the app's `Root`: only a patch that re-emits the
// app too can make that call reach this body's new version.
pub fn shared_line(n: i32) -> String {
    format!("shared line v1 -> {}", n)
}
"#;

const WS_APP_RS: &str = r#"
use e2e_shared::{shared_line, SharedCounter, SHARED_TAG};
use runtime_core::{component, signal, ui, Element};

fn logic_line(n: i32) -> String {
    format!("logic v1 -> {}", n * 2)
}

#[component]
fn Root() -> Element {
    let count = signal(0i32);
    let bump = move || count.set(count.get() + 1);
    ui! {
        view {
            text { move || format!("count = {}", count.get()) }
            button(label = "+1".to_string(), on_click = bump)
            text { move || logic_line(count.get()) }
            text { move || shared_line(count.get()) }
            text { SHARED_TAG }
            SharedCounter(title = "the shared card".to_string())
        }
    }
}

pub fn app() -> Element {
    ui! { Root() }
}
"#;

fn materialize_workspace(dir: &Path, repo: &Path) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("shared/src")).unwrap();
    seed_lockfile(dir, repo);
    let dep = |p: &str| repo.join(p).display().to_string();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "hotpatch-e2e-ws"
version = "0.0.1"
edition = "2021"
publish = false

[lib]
crate-type = ["rlib"]

[dependencies]
idealyst = {{ path = "{idealyst}" }}
runtime-core = {{ path = "{core}" }}
runtime-vocabulary = {{ path = "{vocab}" }}
runtime-scene = {{ path = "{scene}" }}
e2e-shared = {{ path = "shared" }}

[package.metadata.idealyst.app]
name = "Hot Patch E2E WS"
bundle_id = "com.example.hotpatch_e2e_ws"
version = "0.0.1"
targets = ["web"]

# A path dependency under the root is a member of this workspace.
[workspace]
"#,
            idealyst = dep("crates/idealyst"),
            core = dep("crates/runtime/core"),
            vocab = dep("crates/runtime/vocabulary"),
            scene = dep("crates/runtime/scene"),
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("shared/Cargo.toml"),
        format!(
            r#"[package]
name = "e2e-shared"
version = "0.0.1"
edition = "2021"
publish = false

[dependencies]
runtime-core = {{ path = "{core}" }}
runtime-vocabulary = {{ path = "{vocab}" }}
"#,
            core = dep("crates/runtime/core"),
            vocab = dep("crates/runtime/vocabulary"),
        ),
    )
    .unwrap();
    std::fs::write(dir.join("shared/src/lib.rs"), WS_SHARED_RS).unwrap();
    std::fs::write(dir.join("src/lib.rs"), LIB_RS).unwrap();
    std::fs::write(dir.join("src/app.rs"), WS_APP_RS).unwrap();
    std::fs::write(dir.join("src/main.rs"), "idealyst::entry!(hotpatch_e2e_ws);\n").unwrap();
    std::fs::write(
        dir.join("index.html"),
        INDEX_HTML.replace("/pkg/hotpatch_e2e.js", "/pkg/hotpatch_e2e_ws.js"),
    )
    .unwrap();
}

fn click(page: &mut Page, label: &str, times: usize) {
    page.eval(&format!(
        "(async () => {{ \
            const b = [...document.querySelectorAll('button,[role=button]')] \
                .find(e => e.textContent.trim() === '{label}'); \
            for (let i = 0; i < {times}; i++) {{ b.click(); await new Promise(r => setTimeout(r, 50)); }} \
        }})()"
    ));
}

#[test]
#[ignore = "compiles the framework for wasm32 and drives headless Chrome; run with --ignored"]
fn a_workspace_library_edit_patches_the_running_page() {
    let repo = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let project = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm_hot_patch_e2e_ws");
    materialize_workspace(&project, &repo);

    let (session, mut page) = start(&project, tmp.path());
    assert!(
        page.wait_for_text("shared line v1 -> 0", Duration::from_secs(60)),
        "the app never rendered: {:?}",
        page.text()
    );
    assert!(
        session.log().contains("workspace crates patchable with hotpatch-e2e-ws: e2e-shared"),
        "the session did not pick up the library crate:\n{}",
        tail(&session.log())
    );
    assert_own_mode(&session.log());

    // State in BOTH crates, and a marker only a reload clears.
    click(&mut page, "+1", 2);
    click(&mut page, "shared +", 3);
    page.eval("window.__e2e_marker = 'still-here'");
    assert!(page.wait_for_text("shared clicks = 3", Duration::from_secs(5)), "{:?}", page.text());
    assert!(page.text().contains("count = 2"), "{:?}", page.text());

    // ── a body edit in the LIBRARY ────────────────────────────────────
    let shared_rs = project.join("shared/src/lib.rs");
    let source = std::fs::read_to_string(&shared_rs).unwrap();
    std::fs::write(
        &shared_rs,
        source
            .replace("fn shared_step() -> i32 {\n    1\n}", "fn shared_step() -> i32 {\n    10\n}")
            .replace("shared line v1 ->", "shared line v2 ->"),
    )
    .unwrap();

    // The app's DIRECT call reaches the new body: the patch re-emitted
    // the app as well as the library.
    assert!(
        page.wait_for_text("shared line v2 -> 2", Duration::from_secs(180)),
        "the library edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(
        session.log().contains("[hotpatch] e2e-shared/src/lib.rs ·"),
        "the new text arrived, but not through a hot patch:\n{}",
        tail(&session.log())
    );
    assert_eq!(page.eval("window.__e2e_marker"), json!("still-here"), "the page reloaded");
    let text = page.text();
    assert!(text.contains("count = 2"), "the app's state was lost: {text:?}");
    assert!(text.contains("shared clicks = 3"), "the library component's state was lost: {text:?}");

    // The shared component's click handler runs the patched code.
    click(&mut page, "shared +", 1);
    assert!(
        page.wait_for_text("shared clicks = 13", Duration::from_secs(5)),
        "the shared component's next click did not run the new shared_step: {:?}",
        page.text()
    );

    // ── then an edit of the APP alone ─────────────────────────────────
    // A patch replaces the page's jump table; this one must still carry
    // the library's edit, or its functions would go back to the base.
    let app_rs = project.join("src/app.rs");
    let source = std::fs::read_to_string(&app_rs).unwrap();
    std::fs::write(&app_rs, source.replace("logic v1 ->", "logic v2 ->")).unwrap();
    assert!(
        page.wait_for_text("logic v2 -> 4", Duration::from_secs(120)),
        "the app edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(session.log().contains("[hotpatch] src/app.rs ·"), "{}", tail(&session.log()));
    click(&mut page, "shared +", 1);
    assert!(
        page.wait_for_text("shared clicks = 23", Duration::from_secs(5)),
        "the app-only patch dropped the library's earlier edit: {:?}",
        page.text()
    );
    assert!(page.text().contains("shared line v2 -> 2"), "{:?}", page.text());
    assert_eq!(page.eval("window.__e2e_marker"), json!("still-here"), "the page reloaded");

    // ── a PRIVATE const read only by the library's component ──────────
    let patches_before = session.log().matches("[hotpatch] e2e-shared/src/lib.rs ·").count();
    let source = std::fs::read_to_string(&shared_rs).unwrap();
    std::fs::write(&shared_rs, source.replace("\"card headline v1\"", "\"card headline v2\"")).unwrap();
    assert!(
        page.wait_for_text("card headline v2", Duration::from_secs(180)),
        "the library's private const edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(
        session.log().matches("[hotpatch] e2e-shared/src/lib.rs ·").count() > patches_before,
        "the library const edit arrived, but not through a hot patch:\n{}",
        tail(&session.log())
    );
    assert_eq!(page.eval("window.__e2e_marker"), json!("still-here"), "the page reloaded");
    let text = page.text();
    assert!(text.contains("shared clicks = 23"), "the library component's state was lost: {text:?}");
    assert!(text.contains("logic v2 -> 4"), "the app's earlier patch was dropped: {text:?}");

    // ── a const VALUE edit in the library, read by the APP ────────────
    // The app reads it, and a patch would re-emit the app against the
    // BASE metadata, old value included: this has to rebuild.
    let source = std::fs::read_to_string(&shared_rs).unwrap();
    std::fs::write(&shared_rs, source.replace("\"tag v1\"", "\"tag v2\"")).unwrap();
    assert!(
        page.wait_for_text("tag v2", Duration::from_secs(300)),
        "the library const edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(
        session.log().contains("changed the value of `const SHARED_TAG`"),
        "a library const edit has to be routed to a rebuild:\n{}",
        tail(&session.log())
    );
    assert_eq!(
        page.eval("window.__e2e_marker ?? null"),
        Value::Null,
        "a library const edit has to reload the page; the marker survived"
    );
    page.eval("window.__e2e_marker = 'still-here'");

    // ── a SHAPE edit in the library ───────────────────────────────────
    let source = std::fs::read_to_string(&shared_rs).unwrap();
    std::fs::write(
        &shared_rs,
        source
            .replace(
                "pub fn SharedCounter(title: String) -> Element {",
                "pub fn SharedCounter(title: String, #[prop(default = 5)] n: i32) -> Element {",
            )
            .replace("text { \"{title}\" }", "text { \"{title} {n}\" }"),
    )
    .unwrap();
    assert!(
        page.wait_for_text("the shared card 5", Duration::from_secs(300)),
        "the library shape edit never reached the page. Page: {:?}\nLog tail:\n{}",
        page.text(),
        tail(&session.log()),
    );
    assert!(
        session.log().contains("e2e-shared/src/lib.rs changed outside its function bodies"),
        "a library shape edit has to be routed to a rebuild:\n{}",
        tail(&session.log())
    );
    assert_eq!(
        page.eval("window.__e2e_marker ?? null"),
        Value::Null,
        "a library shape edit has to reload the page; the marker survived"
    );
}

/// The apps here link no wasm-bindgen, so the base build is an own-mode
/// build: the glue pass wrote `pkg/` and the wasm-bindgen CLI never ran —
/// no wasm-bindgen GC, no stranded placeholder imports, no command-export
/// neutralize; the hot-patch base is the prepared module as written.
fn assert_own_mode(log: &str) {
    assert!(log.contains("own mode: "), "the base build was not own-mode:\n{}", tail(log));
    assert!(!log.contains("hybrid mode: "), "{}", tail(log));
    for stage in ["wasm-bindgen ", "hotpatch-strand-imports ", "command-export-neutralize "] {
        let timing = log.lines().filter(|l| l.contains("timing: total")).collect::<Vec<_>>().join("\n");
        assert!(!timing.contains(stage), "{stage}ran: {timing}");
    }
    assert!(log.contains("glue-package "), "{}", tail(log));
}

fn tail(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}
