//! The headless browser `idealyst test --web` drives, and the DevTools
//! protocol session that sizes it.
//!
//! The page's viewport comes from `Emulation.setDeviceMetricsOverride`, not
//! from `--window-size`: headless Chrome will not make a window narrower than
//! 500 px, so a 390 px window still reports `innerWidth` 500. The override
//! sets the layout viewport exactly, and for a device preset also sets the
//! device pixel ratio, touch input and the user agent. Every emulation also
//! turns on focus emulation, so the page gets `focus` / `blur` events as the
//! focused window would.
//!
//! Every override ends when its DevTools session detaches, so the session is
//! held open for the whole run ([`HeadlessBrowser`] owns it) and closed with
//! the browser.
//!
//! ## One Chromium per run
//!
//! A run without `--workers` drives its browser's own first tab
//! ([`HeadlessBrowser::launch`]). A `--workers` run starts one Chromium
//! process ([`Chromium`], through a [`ChromiumShare`]) and gives each
//! worker's page a browser context of its own (`Target.createBrowserContext`)
//! with one tab in it ([`HeadlessBrowser::open`]). A context has its own
//! cookies and storage and its own renderer process (Chromium never shares
//! a renderer between contexts), so workers stay as isolated as separate
//! browsers were while sharing the browser, GPU, network and zygote
//! processes, about three quarters of a lone browser's memory. Device
//! emulation is per page session, so each worker keeps its own screen.
//!
//! What a context gives up: Chromium makes every such context
//! off the record, with an in-memory HTTP cache of its own whose size
//! `--disk-cache-size` does not reach (it holds no entry past a few MB).
//! A worker's page therefore fetches the app's wasm on every load, where
//! the default tab keeps it on disk ([`crate::headless_client::DISK_CACHE_SIZE_ARG`])
//! — up to that cache's largest entry, an eighth of the flag's ceiling
//! (256 MiB, 268,435,455 bytes; on Chrome 159 a 268.0 MB response is kept
//! and a 300 MB one is not). A larger bundle is fetched on every load in
//! any tab, so a context loses nothing there. Measured on Chrome 159 with
//! a debug `tower-http` `ServeDir` on loopback, a page load that streams,
//! instantiates and calls a 752 MB wasm took 0.64–0.76 s in a context
//! against 0.89–1.26 s in the default tab, which also pays for a cache
//! write it then drops. Under the cap a context does pay: a 263 MB wasm
//! loaded in 0.19–0.22 s from a context against 0.14–0.17 s from the
//! default tab's cache, and an 89 MB one in tens of ms either way (V8
//! compiles wasm lazily, so the compile is as quick).
//!
//! Several pages in one browser must all stay foreground pages: Chromium
//! clamps a background page's timers to once a second and stops its
//! animation frames, which an app under test reads as hung. Each context's
//! tab gets a window of its own, the launch turns off background and
//! occlusion throttling ([`NO_BACKGROUND_THROTTLING`]), and
//! [`HeadlessBrowser::show`] fails the size if the page still reports
//! itself hidden.
//!
//! The robot relay of each worker learns its page's browser and context
//! from the runner (`runner_control {devtools}`, see
//! [`HeadlessBrowser::devtools`]) and serves the DevTools browser verbs
//! (`load_url`, cookies, `open_page`, `screenshot`) inside that context
//! only.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Chromium-family browsers the runner will drive headlessly, in preference
/// order. `IDEALYST_CHROME` overrides the search entirely.
///
/// Covers macOS and Linux installs, so the web half of a parity run can
/// start off a mac. Every candidate below takes the same `--headless=new`
/// flags and speaks the DevTools protocol.
const CHROME_CANDIDATES: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/brave-browser",
    "/usr/bin/brave",
    "/usr/bin/microsoft-edge",
];

/// The headless browser to drive: `IDEALYST_CHROME` if set (honored even when
/// it names a bare command on `PATH`), else the first existing
/// [`CHROME_CANDIDATES`] entry.
pub(super) fn headless_browser() -> Option<String> {
    if let Ok(explicit) = std::env::var("IDEALYST_CHROME") {
        // A path must exist; a bare command name is left to the OS to resolve,
        // so `IDEALYST_CHROME=chromium` works too.
        if !explicit.contains('/') || Path::new(&explicit).exists() {
            return Some(explicit);
        }
        note!("IDEALYST_CHROME={explicit} does not exist — falling back to a search");
    }
    CHROME_CANDIDATES
        .iter()
        .find(|c| Path::new(c).exists())
        .map(|c| c.to_string())
}

/// What the page is told about the screen it runs on.
#[derive(Debug, Clone, PartialEq)]
pub struct Emulation {
    /// Layout viewport, CSS px.
    pub width: u32,
    pub height: u32,
    /// `devicePixelRatio`.
    pub device_scale_factor: f64,
    /// Chrome's mobile mode: a meta-viewport-aware layout viewport, overlay
    /// scrollbars, and `(hover: none)` with touch.
    pub mobile: bool,
    /// Touch input: `navigator.maxTouchPoints` > 0, `(pointer: coarse)`, and
    /// `ontouchstart` on `window`.
    pub touch: bool,
    /// User agent and `navigator.platform`; `None` keeps the browser's own.
    pub user_agent: Option<(&'static str, &'static str)>,
}

impl Emulation {
    /// A desktop page at exactly `width` x `height`: 1x pixels, a mouse.
    pub fn desktop(width: u32, height: u32) -> Emulation {
        Emulation { width, height, device_scale_factor: 1.0, mobile: false, touch: false, user_agent: None }
    }

    /// `--mobile`: a phone-like page at `width` x `height` — mobile mode,
    /// touch, [`MOBILE_DEVICE_SCALE_FACTOR`], and the generic phone user agent.
    pub fn mobile(width: u32, height: u32) -> Emulation {
        Emulation {
            width,
            height,
            device_scale_factor: MOBILE_DEVICE_SCALE_FACTOR,
            mobile: true,
            touch: true,
            user_agent: Some((IPHONE_UA, "iPhone")),
        }
    }

    /// One-line description for the run's per-size label.
    pub fn describe(&self) -> String {
        let mut s = format!("{}x{}", self.width, self.height);
        if self.device_scale_factor != 1.0 {
            s.push_str(&format!(" @{}x", self.device_scale_factor));
        }
        if self.touch {
            s.push_str(", touch");
        }
        s
    }
}

/// `devicePixelRatio` `--mobile` emulates: current phones are 3x.
pub const MOBILE_DEVICE_SCALE_FACTOR: f64 = 3.0;
/// Touch points a touch-emulated page reports (`navigator.maxTouchPoints`),
/// the value iOS Safari reports.
pub const EMULATED_TOUCH_POINTS: u32 = 5;

const IPHONE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 \
     (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const IPAD_UA: &str = "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 \
     (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const ANDROID_UA: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 7) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36";

/// A named `--device`: the CSS-px viewport, pixel ratio and user agent of a
/// real device, in portrait.
#[derive(Debug)]
pub struct DevicePreset {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    pub device_scale_factor: f64,
    pub user_agent: &'static str,
    pub platform: &'static str,
}

pub const DEVICE_PRESETS: &[DevicePreset] = &[
    DevicePreset { name: "iphone-se", width: 375, height: 667, device_scale_factor: 2.0, user_agent: IPHONE_UA, platform: "iPhone" },
    DevicePreset { name: "iphone-14", width: 390, height: 844, device_scale_factor: 3.0, user_agent: IPHONE_UA, platform: "iPhone" },
    DevicePreset { name: "iphone-14-pro-max", width: 430, height: 932, device_scale_factor: 3.0, user_agent: IPHONE_UA, platform: "iPhone" },
    DevicePreset { name: "iphone-15", width: 393, height: 852, device_scale_factor: 3.0, user_agent: IPHONE_UA, platform: "iPhone" },
    DevicePreset { name: "pixel-7", width: 412, height: 915, device_scale_factor: 2.625, user_agent: ANDROID_UA, platform: "Linux armv8l" },
    DevicePreset { name: "galaxy-s23", width: 360, height: 780, device_scale_factor: 3.0, user_agent: ANDROID_UA, platform: "Linux armv8l" },
    DevicePreset { name: "ipad-mini", width: 768, height: 1024, device_scale_factor: 2.0, user_agent: IPAD_UA, platform: "iPad" },
    DevicePreset { name: "ipad-air", width: 820, height: 1180, device_scale_factor: 2.0, user_agent: IPAD_UA, platform: "iPad" },
    DevicePreset { name: "ipad-pro-12", width: 1024, height: 1366, device_scale_factor: 2.0, user_agent: IPAD_UA, platform: "iPad" },
];

/// The preset called `name` (case-insensitive), or an error listing them all.
pub fn device_preset(name: &str) -> Result<&'static DevicePreset> {
    let wanted = name.trim().to_ascii_lowercase();
    DEVICE_PRESETS.iter().find(|d| d.name == wanted).with_context(|| {
        let names: Vec<&str> = DEVICE_PRESETS.iter().map(|d| d.name).collect();
        format!("unknown --device {name:?} (known: {})", names.join(", "))
    })
}

impl DevicePreset {
    pub fn emulation(&self) -> Emulation {
        Emulation {
            width: self.width,
            height: self.height,
            device_scale_factor: self.device_scale_factor,
            mobile: true,
            touch: true,
            user_agent: Some((self.user_agent, self.platform)),
        }
    }
}

/// The DevTools commands that put a page into `e`. Every field is set
/// explicitly — touch off, the browser's own user agent back — so moving from
/// a phone preset to a desktop size undoes the phone.
pub fn emulation_commands(e: &Emulation, default_user_agent: &str) -> Vec<(&'static str, Value)> {
    let (ua, platform) = match e.user_agent {
        Some((ua, platform)) => (ua.to_string(), platform.to_string()),
        None => (default_user_agent.to_string(), String::new()),
    };
    let mut ua_params = json!({ "userAgent": ua });
    if !platform.is_empty() {
        ua_params["platform"] = json!(platform);
    }
    let touch = if e.touch {
        json!({ "enabled": true, "maxTouchPoints": EMULATED_TOUCH_POINTS })
    } else {
        json!({ "enabled": false })
    };
    vec![
        (
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": e.width,
                "height": e.height,
                "deviceScaleFactor": e.device_scale_factor,
                "mobile": e.mobile,
                "screenWidth": e.width,
                "screenHeight": e.height,
            }),
        ),
        ("Emulation.setTouchEmulationEnabled", touch),
        ("Emulation.setUserAgentOverride", ua_params),
        // The page behaves as the focused one. A headless window is never
        // the OS's focused window, so without this `element.focus()` moves
        // `document.activeElement` but fires no `focus` / `blur` event, and
        // an app's `on_focus` never runs under test though it does for a
        // user.
        ("Emulation.setFocusEmulationEnabled", json!({ "enabled": true })),
    ]
}

/// Launch flags that keep every page of the shared browser a foreground
/// page (see the module docs): no timer clamping in a page Chromium thinks
/// is in the background, no lowered renderer priority, and no
/// "occluded" state for a window another covers.
pub const NO_BACKGROUND_THROTTLING: &[&str] = &[
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
];

/// Keeps Chrome's built-in extensions that run a background page (they
/// come up in every browser context) out of the test browser: measured
/// with 12 workers, they were 17 of 44 renderer processes and 1.2 GB. The
/// PDF viewer has no background page and stays.
pub const NO_EXTENSION_PROCESSES: &str = "--disable-component-extensions-with-background-pages";

/// A run's one headless Chromium process. Dropping the last handle kills
/// it (with its helper processes: it leads its own process group) and
/// removes its profile.
pub struct Chromium {
    child: Child,
    /// Its DevTools HTTP port.
    port: u16,
    /// Chrome's own stderr — the evidence when the browser is what failed.
    pub log: PathBuf,
    /// The browser's profile, removed with it.
    profile: PathBuf,
}

impl Drop for Chromium {
    fn drop(&mut self) {
        super::kill_tree(&mut self.child);
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

impl Chromium {
    /// Start the browser on a blank page.
    ///
    /// The profile is created under `profiles_dir`, which is the dev
    /// session's state directory (`<project>/.idealyst[/isolated/<key>]`),
    /// where the session's robot relay also looks for browsers when no
    /// runner has told it its page's context (`robot_relay::cdp`).
    pub fn launch(profiles_dir: &Path) -> Result<Arc<Chromium>> {
        let chrome = headless_browser().context(
            "no headless browser found — install Chrome/Chromium or set IDEALYST_CHROME",
        )?;
        // A profile directory private to THIS runner process, wiped on the way in.
        //
        // Chrome refuses to start a second instance against a profile whose
        // `SingletonLock` still exists, and a run that was killed (Ctrl-C, a
        // timeout, a stray `pkill`) leaves that lock pointing at a dead pid. The
        // next launch then hands its URL to a singleton that isn't there and exits
        // immediately — the app never dials, and the runner blames its own 240s
        // readiness wait. One killed run silently poisoned every run after it.
        let profile = profiles_dir.join(format!("test-chrome-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile)
            .with_context(|| format!("creating the browser profile {}", profile.display()))?;
        // Inside the profile: a sibling file would sit beside the session's
        // own state, and the profile is removed whole.
        let log = profile.join("chrome-stderr.log");
        let errlog = std::fs::File::create(&log).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
        let mut cmd = Command::new(&chrome);
        cmd.args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            // No scrollbar eating width; 1:1 device pixels until an emulation
            // says otherwise (introspection reports logical px).
            "--hide-scrollbars",
            "--force-device-scale-factor=1",
            // Port 0: Chrome picks one and writes it to `DevToolsActivePort`
            // in the profile, so parallel runs never collide.
            "--remote-debugging-port=0",
            // Keeps a debug bundle's wasm cached between the suite's page
            // loads (see the constant).
            crate::headless_client::DISK_CACHE_SIZE_ARG,
        ])
        .args(NO_BACKGROUND_THROTTLING)
        .arg(NO_EXTENSION_PROCESSES)
        // Linux's --no-sandbox / --disable-dev-shm-usage and the user's
        // IDEALYST_CHROME_ARGS, shared with `idealyst dev`'s web client.
        .args(crate::headless_client::browser_host_args()?)
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(errlog);
        let child = super::own_group(&mut cmd)
            .spawn()
            .with_context(|| format!("starting the headless browser {chrome}"))?;
        super::stop::global().hold(child.id());
        // Owned from here, so an early return below still kills it.
        let mut launching = Launching(Some(child));

        let port = wait_for_devtools_port(&profile, launching.child(), Duration::from_secs(20))
            .with_context(|| format!("the headless browser never opened DevTools — see {}", log.display()))?;
        Ok(Arc::new(Chromium { child: launching.0.take().expect("set above"), port, log, profile }))
    }

    /// One command on the browser's own DevTools target, over a connection
    /// of its own: contexts outlive the connection that made them.
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let ws = loop {
            let url = http_get(self.port, "/json/version")
                .and_then(|body| serde_json::from_str::<Value>(&body).ok())
                .and_then(|v| v["webSocketDebuggerUrl"].as_str().map(str::to_string));
            if let Some(url) = url {
                break url;
            }
            anyhow::ensure!(Instant::now() < deadline, "the headless browser's DevTools never answered");
            std::thread::sleep(Duration::from_millis(100));
        };
        Cdp::connect(self.port, &ws)?.call(method, params)
    }

    /// How many renderer processes the browser runs now.
    #[cfg(test)]
    fn renderers(&self) -> Result<usize> {
        let info = self.call("SystemInfo.getProcessInfo", json!({}))?;
        Ok(info["processInfo"].as_array().into_iter().flatten().filter(|p| p["type"] == "renderer").count())
    }
}

/// Where a run's pages get their browser: the one [`Chromium`] that is
/// running, launched by the first page that needs it. Holds it weakly, so
/// the browser stops when its last page closes (a size in another engine
/// closes every Chromium page) and the next Chromium page starts a new one.
#[derive(Clone)]
pub struct ChromiumShare {
    profiles_dir: PathBuf,
    running: Arc<Mutex<Weak<Chromium>>>,
}

impl ChromiumShare {
    /// A share whose browser is profiled under `profiles_dir` (see
    /// [`Chromium::launch`]).
    pub fn new(profiles_dir: &Path) -> ChromiumShare {
        ChromiumShare { profiles_dir: profiles_dir.to_path_buf(), running: Arc::new(Mutex::new(Weak::new())) }
    }

    /// The running browser, launched if none is.
    pub fn get(&self) -> Result<Arc<Chromium>> {
        let mut running = self.running.lock().unwrap();
        if let Some(chromium) = running.upgrade() {
            return Ok(chromium);
        }
        let chromium = Chromium::launch(&self.profiles_dir)?;
        *running = Arc::downgrade(&chromium);
        Ok(chromium)
    }
}

/// One page of a [`Chromium`], with a DevTools session on its tab held for
/// the page's lifetime: the browser's own first tab ([`Self::launch`]), or
/// a tab in a browser context of its own ([`Self::open`]). Dropping it
/// closes a context it made (its tabs with it); the browser stops with its
/// last page.
pub struct HeadlessBrowser {
    chromium: Arc<Chromium>,
    /// The page's browser context.
    context: String,
    /// Whether [`Self::open`] made `context`, and so closes it.
    owns_context: bool,
    cdp: Cdp,
    url: String,
    default_user_agent: String,
    /// What the page was last put into ([`Self::show`], [`Self::resize`]).
    current: Option<Emulation>,
    /// Chrome's own stderr — the evidence when the browser is what failed.
    pub log: PathBuf,
}

impl Drop for HeadlessBrowser {
    fn drop(&mut self) {
        if self.owns_context {
            let _ = self.chromium.call("Target.disposeBrowserContext", json!({ "browserContextId": self.context }));
        }
    }
}

impl HeadlessBrowser {
    /// A browser of its own ([`Chromium::launch`]), driven through its first
    /// tab: the browser's default context, whose HTTP cache is on disk.
    /// Nothing is loaded until [`Self::show`] — so the app's first boot
    /// already sees the emulated screen.
    pub fn launch(url: &str, profiles_dir: &Path) -> Result<HeadlessBrowser> {
        let chromium = Chromium::launch(profiles_dir)?;
        let see = format!("see {}", chromium.log.display());
        let mut cdp = Cdp::attach_first_page(chromium.port, Duration::from_secs(20))
            .with_context(|| format!("attaching to the headless browser's page — {see}"))?;
        let context = cdp.call("Target.getTargetInfo", json!({}))?["targetInfo"]["browserContextId"]
            .as_str()
            .context("Target.getTargetInfo named no browser context")?
            .to_string();
        let default_user_agent = cdp.evaluate("navigator.userAgent")?.as_str().unwrap_or_default().to_string();
        Ok(HeadlessBrowser {
            log: chromium.log.clone(),
            chromium,
            context,
            owns_context: false,
            cdp,
            url: url.to_string(),
            default_user_agent,
            current: None,
        })
    }

    /// A new page in `chromium`: a fresh browser context with a blank tab,
    /// attached to. Nothing is loaded until [`Self::show`] — so the app's
    /// first boot already sees the emulated screen.
    pub fn open(chromium: Arc<Chromium>, url: &str) -> Result<HeadlessBrowser> {
        let log = chromium.log.clone();
        let see = || format!("see {}", log.display());
        let context = chromium
            .call("Target.createBrowserContext", json!({}))
            .with_context(|| format!("making a browser context — {}", see()))?["browserContextId"]
            .as_str()
            .context("Target.createBrowserContext returned no id")?
            .to_string();
        // From here the context is the page's, so an early return closes it.
        let mut page = HeadlessBrowser {
            chromium: chromium.clone(),
            context,
            owns_context: true,
            cdp: Cdp::detached(),
            url: url.to_string(),
            default_user_agent: String::new(),
            current: None,
            log: log.clone(),
        };
        // `newWindow`: a tab beside another in the same window would be a
        // background tab, hidden and throttled.
        let target = chromium
            .call(
                "Target.createTarget",
                json!({ "url": "about:blank", "browserContextId": page.context, "newWindow": true }),
            )
            .with_context(|| format!("opening the page's tab — {}", see()))?["targetId"]
            .as_str()
            .context("Target.createTarget returned no targetId")?
            .to_string();
        page.cdp = Cdp::connect(chromium.port, &format!("ws://127.0.0.1:{}/devtools/page/{target}", chromium.port))
            .with_context(|| format!("attaching to the headless browser's page — {}", see()))?;
        page.default_user_agent = page.cdp.evaluate("navigator.userAgent")?.as_str().unwrap_or_default().to_string();
        Ok(page)
    }

    /// The browser's DevTools port and this page's browser context: what
    /// the worker's robot relay is told (`runner_control {devtools}`).
    pub fn devtools(&self) -> (u16, String) {
        (self.chromium.port, self.context.clone())
    }

    /// Put the page into `e` and (re)load the app under it, returning once
    /// the page's `load` fired — the previous page, and its connection to the
    /// relay, is gone by then.
    ///
    /// Reloading rather than resizing in place gives the app the screen from
    /// its first frame (touch support and the user agent are read at boot)
    /// and gives each size a fresh app, as a device would.
    pub fn show(&mut self, e: &Emulation) -> Result<()> {
        for (method, params) in emulation_commands(e, &self.default_user_agent) {
            self.cdp.call(method, params)?;
        }
        self.cdp.call("Page.enable", json!({}))?;
        self.cdp.events.clear();
        self.cdp.call("Page.navigate", json!({ "url": self.url }))?;
        let loaded = self.cdp.wait_event("Page.loadEventFired", Duration::from_secs(120));
        self.cdp.call("Page.disable", json!({}))?;
        loaded.with_context(|| format!("loading {} in the headless browser", self.url))?;
        self.current = Some(e.clone());
        // A hidden page's timers clamp to 1 s and its animation frames stop:
        // the app would look hung to every test of the size.
        let visibility = self.cdp.evaluate("document.visibilityState")?;
        anyhow::ensure!(
            visibility == "visible",
            "the headless page reports itself {visibility}, not visible: Chromium would throttle its \
             timers and stop its animation frames"
        );
        Ok(())
    }

    /// Resize the running page to `width` x `height` CSS px in place, keeping
    /// its pixel ratio, touch and user agent: the robot's `set_viewport` on
    /// web. Nothing reloads, so the app sees a window resize, as a user
    /// dragging it would.
    ///
    /// Through THIS session: Chrome ties a metrics override to the DevTools
    /// session that set it. A second session's override wins while it is
    /// attached and is dropped when it detaches, back to the window's own
    /// size rather than this session's override, so the resize cannot come
    /// from a short-lived connection.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let mut e = self.current.clone().unwrap_or_else(|| Emulation::desktop(width, height));
        e.width = width;
        e.height = height;
        for (method, params) in emulation_commands(&e, &self.default_user_agent) {
            self.cdp.call(method, params)?;
        }
        self.current = Some(e);
        Ok(())
    }

    /// Evaluate `expr` in the page and return its JSON value.
    #[cfg(test)]
    pub fn evaluate(&mut self, expr: &str) -> Result<Value> {
        self.cdp.evaluate(expr)
    }
}

/// Kills a browser that has not finished launching.
struct Launching(Option<Child>);
impl Launching {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("present until taken")
    }
}
impl Drop for Launching {
    fn drop(&mut self) {
        if let Some(c) = &mut self.0 {
            super::kill_tree(c);
        }
    }
}

/// The DevTools port Chrome bound for `--remote-debugging-port=0`: the first
/// line of `<profile>/DevToolsActivePort`. Fails fast when the browser exits.
fn wait_for_devtools_port(profile: &Path, child: &mut Child, timeout: Duration) -> Result<u16> {
    let file = profile.join("DevToolsActivePort");
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(port) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|s| s.lines().next()?.trim().parse::<u16>().ok())
        {
            return Ok(port);
        }
        if let Ok(Some(status)) = child.try_wait() {
            anyhow::bail!("the headless browser exited ({status})");
        }
        anyhow::ensure!(Instant::now() < deadline, "no {} within {timeout:?}", file.display());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A minimal GET. Chrome's DevTools HTTP endpoint keeps the connection open
/// after the response whatever the request says, so reading to EOF hangs;
/// read exactly `Content-Length` bytes instead, under a timeout.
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

/// How long a DevTools command waits for its reply, and the websocket
/// handshake for its answer.
const CDP_REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// A session's read timeout once it is open: how often a wait for a reply
/// or an event checks its deadline.
const CDP_POLL: Duration = Duration::from_millis(500);

/// One DevTools-protocol session (a websocket to a page target, or to the
/// browser's own).
struct Cdp {
    ws: Option<tungstenite::WebSocket<TcpStream>>,
    next_id: u64,
    /// Events read while waiting for a command's reply, kept for
    /// [`Self::wait_event`].
    events: VecDeque<Value>,
}

impl Cdp {
    /// A DevTools session on the target at `ws_url` (a page's, or the
    /// browser's own), on the browser at `port`.
    fn connect(port: u16, ws_url: &str) -> Result<Cdp> {
        let stream = TcpStream::connect(("127.0.0.1", port)).context("connecting to DevTools")?;
        // The handshake reads under a command's budget, not the poll
        // interval below: `tungstenite::client` takes a timed-out read as
        // an interrupted handshake, and a loaded browser (a page for each of
        // 15 workers in one Chromium) took longer than 500 ms to answer it
        // (#3455, "Interrupted handshake (WouldBlock)").
        stream.set_read_timeout(Some(CDP_REPLY_TIMEOUT))?;
        let (ws, _) =
            tungstenite::client(ws_url, stream).map_err(|e| anyhow::anyhow!("DevTools websocket handshake: {e}"))?;
        // Then bounded reads, so a wait can time out instead of blocking
        // forever: [`Self::read`] takes a timed-out read as "nothing yet".
        ws.get_ref().set_read_timeout(Some(CDP_POLL))?;
        Ok(Cdp { ws: Some(ws), next_id: 1, events: VecDeque::new() })
    }

    /// A session on the browser's first `page` target, once it has one.
    fn attach_first_page(port: u16, timeout: Duration) -> Result<Cdp> {
        let deadline = Instant::now() + timeout;
        let ws_url = loop {
            // The PAGE target: Chrome lists its own UI surfaces too
            // (`"type": "browser_ui"`), and those never host the app.
            let page = http_get(port, "/json/list")
                .and_then(|body| serde_json::from_str::<Value>(&body).ok())
                .and_then(|list| {
                    list.as_array()?.iter().find_map(|t| {
                        (t["type"] == "page").then(|| t["webSocketDebuggerUrl"].as_str().map(str::to_string))?
                    })
                });
            if let Some(url) = page {
                break url;
            }
            anyhow::ensure!(Instant::now() < deadline, "no page target within {timeout:?}");
            std::thread::sleep(Duration::from_millis(100));
        };
        Cdp::connect(port, &ws_url)
    }

    /// No session yet: every call fails. Holds a page's place while it is
    /// being opened.
    fn detached() -> Cdp {
        Cdp { ws: None, next_id: 1, events: VecDeque::new() }
    }

    fn ws(&mut self) -> Result<&mut tungstenite::WebSocket<TcpStream>> {
        self.ws.as_mut().context("no DevTools session on the page")
    }

    /// Read one message, or `None` when the read timed out.
    fn read(&mut self) -> Result<Option<Value>> {
        match self.ws()?.read() {
            Ok(tungstenite::Message::Text(text)) => Ok(Some(serde_json::from_str(&text)?)),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
            {
                Ok(None)
            }
            Err(e) => Err(anyhow::anyhow!("DevTools connection: {e}")),
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "id": id, "method": method, "params": params });
        self.ws()?
            .send(tungstenite::Message::text(msg.to_string()))
            .map_err(|e| anyhow::anyhow!("DevTools send {method}: {e}"))?;
        let deadline = Instant::now() + CDP_REPLY_TIMEOUT;
        loop {
            match self.read()? {
                Some(v) if v["id"].as_u64() == Some(id) => {
                    if let Some(err) = v.get("error") {
                        anyhow::bail!("DevTools {method} failed: {err}");
                    }
                    return Ok(v["result"].clone());
                }
                Some(v) if v.get("method").is_some() => self.events.push_back(v),
                _ => {}
            }
            anyhow::ensure!(Instant::now() < deadline, "DevTools {method}: no reply");
        }
    }

    fn wait_event(&mut self, method: &str, timeout: Duration) -> Result<Value> {
        if let Some(i) = self.events.iter().position(|e| e["method"] == method) {
            return Ok(self.events.remove(i).expect("index found"));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(v) = self.read()? {
                if v["method"] == method {
                    return Ok(v);
                }
            }
            anyhow::ensure!(Instant::now() < deadline, "no {method} within {timeout:?}");
        }
    }

    fn evaluate(&mut self, expr: &str) -> Result<Value> {
        let r = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
        )?;
        Ok(r["result"]["value"].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_method<'a>(cmds: &'a [(&'static str, Value)], m: &str) -> &'a Value {
        &cmds.iter().find(|(k, _)| *k == m).unwrap_or_else(|| panic!("no {m}")).1
    }

    /// A plain `--viewport 390x844` must give the page `innerWidth` 390:
    /// headless Chrome's window bottoms out at 500 px, so the size has to be
    /// a metrics override, at 1x with no touch.
    #[test]
    fn regression_a_narrow_viewport_is_a_metrics_override_not_a_window_size() {
        let cmds = emulation_commands(&Emulation::desktop(390, 844), "HeadlessChrome UA");
        let m = by_method(&cmds, "Emulation.setDeviceMetricsOverride");
        assert_eq!((m["width"].as_u64(), m["height"].as_u64()), (Some(390), Some(844)));
        assert_eq!(m["deviceScaleFactor"], 1.0);
        assert_eq!(m["mobile"], false);
        assert_eq!(by_method(&cmds, "Emulation.setTouchEmulationEnabled")["enabled"], false);
        // The browser's own UA is put back, undoing an earlier preset.
        assert_eq!(by_method(&cmds, "Emulation.setUserAgentOverride")["userAgent"], "HeadlessChrome UA");
    }

    /// REGRESSION (robot E2E `focusing_a_field_reports_it_focused` on web):
    /// the headless window is never the OS's focused window, so a field's
    /// `focus()` fired no `focus` event and the app's `on_focus` never ran.
    /// Every emulation makes the page behave as the focused one.
    #[test]
    fn regression_headless_page_emulates_window_focus() {
        for e in [Emulation::desktop(1280, 800), device_preset("pixel-7").unwrap().emulation()] {
            let cmds = emulation_commands(&e, "ua");
            assert_eq!(by_method(&cmds, "Emulation.setFocusEmulationEnabled")["enabled"], true);
        }
    }

    #[test]
    fn a_device_preset_emulates_the_phone() {
        let e = device_preset("iPhone-14").unwrap().emulation();
        let cmds = emulation_commands(&e, "default");
        let m = by_method(&cmds, "Emulation.setDeviceMetricsOverride");
        assert_eq!((m["width"].as_u64(), m["height"].as_u64()), (Some(390), Some(844)));
        assert_eq!(m["deviceScaleFactor"], 3.0);
        assert_eq!(m["mobile"], true);
        let t = by_method(&cmds, "Emulation.setTouchEmulationEnabled");
        assert_eq!(t["enabled"], true);
        assert!(t["maxTouchPoints"].as_u64().unwrap() >= 1);
        let ua = by_method(&cmds, "Emulation.setUserAgentOverride");
        assert!(ua["userAgent"].as_str().unwrap().contains("iPhone"));
        assert_eq!(ua["platform"], "iPhone");
        assert_eq!(e.describe(), "390x844 @3x, touch");
    }

    #[test]
    fn an_unknown_device_lists_the_known_ones() {
        let err = device_preset("nokia-3310").unwrap_err().to_string();
        assert!(err.contains("iphone-14") && err.contains("pixel-7"), "{err}");
    }

    /// REGRESSION #3455: with 15 workers' pages in one Chromium, the
    /// browser took longer than the session's 500 ms read timeout to answer
    /// the DevTools websocket handshake, and the attach failed with
    /// "Interrupted handshake (WouldBlock)". A stand-in DevTools endpoint
    /// that answers the handshake after 1.5 s, and a command after 1.2 s,
    /// must still give a working session that polls at [`CDP_POLL`].
    #[test]
    fn regression_3455_a_slow_devtools_handshake_still_attaches() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let devtools = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(1500));
            let mut ws = tungstenite::accept(stream).unwrap();
            let msg = ws.read().unwrap();
            let id = serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap()["id"].clone();
            std::thread::sleep(Duration::from_millis(1200));
            ws.send(tungstenite::Message::text(json!({ "id": id, "result": { "ok": true } }).to_string()))
                .unwrap();
            // Held open until the session is done with it.
            let _ = ws.read();
        });
        let mut cdp = Cdp::connect(port, &format!("ws://127.0.0.1:{port}/devtools/page/1"))
            .expect("a handshake slower than the poll interval attaches");
        assert_eq!(cdp.ws.as_ref().unwrap().get_ref().read_timeout().unwrap(), Some(CDP_POLL));
        assert_eq!(cdp.call("Page.enable", json!({})).unwrap(), json!({ "ok": true }));
        drop(cdp);
        devtools.join().unwrap();
    }

    /// Real headless Chrome: the emulated page reports exactly what the run
    /// asked for. Skips when no browser is installed (CI without Chrome).
    #[test]
    fn headless_chrome_reports_the_emulated_screen() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        let page = "data:text/html,<meta name=viewport content='width=device-width'><body>hi</body>";
        let profiles = tempfile::tempdir().unwrap();
        let mut b = HeadlessBrowser::launch(page, profiles.path()).expect("launch");
        let probe = "JSON.stringify([innerWidth, innerHeight, devicePixelRatio, navigator.maxTouchPoints, \
                     matchMedia('(pointer: coarse)').matches, navigator.userAgent])";
        let read = |b: &mut HeadlessBrowser| -> Value {
            serde_json::from_str(b.evaluate(probe).unwrap().as_str().unwrap()).unwrap()
        };

        b.show(&device_preset("iphone-14").unwrap().emulation()).unwrap();
        let v = read(&mut b);
        assert_eq!(v[0], 390, "{v}");
        assert_eq!(v[1], 844, "{v}");
        assert_eq!(v[2], 3.0, "{v}");
        assert!(v[3].as_u64().unwrap() >= 1, "{v}");
        assert_eq!(v[4], true, "{v}");
        assert!(v[5].as_str().unwrap().contains("iPhone"), "{v}");

        // Back to a plain narrow viewport: still exactly 390 wide (below
        // headless Chrome's 500 px window floor), and the phone is undone.
        b.show(&Emulation::desktop(390, 844)).unwrap();
        let v = read(&mut b);
        assert_eq!(v[0], 390, "{v}");
        assert_eq!(v[2], 1.0, "{v}");
        assert_eq!(v[3], 0, "{v}");
        assert!(!v[5].as_str().unwrap().contains("iPhone"), "{v}");
    }

    /// The robot's `set_viewport` on web: the running page resizes in place
    /// (no reload: a page-set marker survives, and a `resize` event fires)
    /// and keeps the phone it was showing. And it lasts: a resize through a
    /// DevTools session that then closes is undone by Chrome, which is why
    /// it goes through the runner's own session.
    #[test]
    fn resize_changes_the_running_pages_size_and_keeps_its_emulation() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        let page = "data:text/html,<meta name=viewport content='width=device-width'><body>hi</body>";
        let profiles = tempfile::tempdir().unwrap();
        let mut b = HeadlessBrowser::launch(page, profiles.path()).expect("launch");
        b.show(&device_preset("iphone-14").unwrap().emulation()).unwrap();
        b.evaluate("window.__marker = 1; window.__resized = 0; addEventListener('resize', () => window.__resized++)")
            .unwrap();
        b.resize(1100, 900).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let probe = "JSON.stringify([innerWidth, innerHeight, devicePixelRatio, navigator.maxTouchPoints, \
                     window.__marker, window.__resized, matchMedia('(min-width: 768px)').matches])";
        let v: Value = serde_json::from_str(b.evaluate(probe).unwrap().as_str().unwrap()).unwrap();
        assert_eq!((v[0].as_u64(), v[1].as_u64()), (Some(1100), Some(900)), "{v}");
        assert_eq!(v[2], 3.0, "the phone's pixel ratio stays: {v}");
        assert!(v[3].as_u64().unwrap() >= 1, "touch stays: {v}");
        assert_eq!(v[4], 1, "no reload: {v}");
        assert!(v[5].as_u64().unwrap() >= 1, "the page saw a resize: {v}");
        assert_eq!(v[6], true, "media queries follow: {v}");
    }

    /// CrewForge: a page loaded afresh took 20–35 s to join the robot
    /// relay. Its debug wasm (225 MB) was never kept in the runner's
    /// browser cache — Chromium's default cache, sized from free disk,
    /// refuses an entry that large — so every load downloaded and
    /// compiled it again before the app could mount and dial. A 240 MB
    /// response must come from the cache on the second load (under the
    /// ceiling the flag allows; see `DISK_CACHE_SIZE_ARG`).
    #[test]
    fn regression_a_large_debug_wasm_is_cached_between_page_loads() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        const BIG: usize = 240 * 1024 * 1024;
        let profiles = tempfile::tempdir().unwrap();
        let (first, second) = cache_probe(BIG, |url| HeadlessBrowser::launch(url, profiles.path()).expect("launch"));
        assert!(first >= BIG as u64, "the first load fetches it");
        assert_eq!(second, 0, "the second load is served from the cache");
    }

    /// #3285: the trade-off of a worker's browser context, pinned so a
    /// Chrome that changes it is noticed. A context's cache keeps no large
    /// entry, so a worker's page fetches a 240 MB wasm on every load where
    /// a browser's own tab keeps it. And past the disk cache's largest
    /// entry (256 MiB, an eighth of `DISK_CACHE_SIZE_ARG`'s ceiling) the
    /// browser's own tab fetches it every load too — CrewForge's 752 MB
    /// debug wasm was never cached, so a context costs it nothing.
    #[test]
    fn a_worker_context_refetches_a_large_wasm_as_a_tab_does_past_the_cache_limit() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        let profiles = tempfile::tempdir().unwrap();
        let chromium = Chromium::launch(profiles.path()).unwrap();
        let (_, second) = cache_probe(240 * 1024 * 1024, |url| HeadlessBrowser::open(chromium.clone(), url).unwrap());
        assert!(second > 0, "a context refetches what the default tab would cache");
        drop(chromium);

        const PAST_LIMIT: usize = 300 * 1000 * 1000;
        let profiles = tempfile::tempdir().unwrap();
        let (_, second) = cache_probe(PAST_LIMIT, |url| HeadlessBrowser::launch(url, profiles.path()).unwrap());
        assert!(second > 0, "the default tab refetches a response past the cache's largest entry");
    }

    /// Serve [`serve_cache_probe`] with a `len`-byte `/big`, load it twice
    /// in the page `open` makes (at another address the second time, as a
    /// suite booting the app at a path does), and return each load's
    /// `transferSize` of `/big` (0 from the cache).
    fn cache_probe(len: usize, open: impl FnOnce(&str) -> HeadlessBrowser) -> (u64, u64) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                std::thread::spawn(move || serve_cache_probe(stream, len));
            }
        });
        let mut b = open(&format!("http://127.0.0.1:{port}/"));
        let transfer = |b: &mut HeadlessBrowser, search: &str| -> u64 {
            let deadline = Instant::now() + Duration::from_secs(120);
            loop {
                let v = b.evaluate("JSON.stringify([location.search, window.transfer ?? null])").unwrap();
                let v: Value = serde_json::from_str(v.as_str().unwrap_or("null")).unwrap_or(Value::Null);
                if let (Some(s), Some(n)) = (v[0].as_str(), v[1].as_u64()) {
                    if s == search {
                        return n;
                    }
                }
                assert!(Instant::now() < deadline, "the page at {search:?} never finished fetching /big");
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        b.show(&Emulation::desktop(800, 600)).unwrap();
        let first = transfer(&mut b, "");
        b.evaluate("location.href = '/?again'").unwrap();
        (first, transfer(&mut b, "?again"))
    }

    /// `/`: a page that fetches `/big` and leaves its `transferSize` (0
    /// from the cache) in `window.transfer`. `/big`: `len` bytes, cacheable
    /// for a year.
    fn serve_cache_probe(mut stream: TcpStream, len: usize) {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).unwrap_or(0) == 0 {
                return;
            }
            head.push(byte[0]);
        }
        let path = String::from_utf8_lossy(&head).split_whitespace().nth(1).unwrap_or("/").to_string();
        if path == "/big" {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {len}\r\n\
                 Cache-Control: public, max-age=31536000, immutable\r\nConnection: close\r\n\r\n"
            );
            let chunk = vec![0u8; 1 << 20];
            let mut left = len;
            while left > 0 {
                let n = left.min(chunk.len());
                if stream.write_all(&chunk[..n]).is_err() {
                    return;
                }
                left -= n;
            }
        } else {
            let body = "<!doctype html><script>fetch('/big').then(r => r.arrayBuffer()).then(() => { \
                        window.transfer = performance.getEntriesByType('resource') \
                        .find(e => e.name.endsWith('/big')).transferSize; });</script>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    }

    /// `/`: an empty page, so pages of several contexts share one origin.
    fn serve_blank() -> String {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in server.incoming().flatten() {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        break;
                    }
                    head.push(byte[0]);
                }
                let body = "<!doctype html><meta name=viewport content='width=device-width'><body>page</body>";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        origin
    }

    /// #3285 (CrewForge): `--workers N` started a whole Chromium per
    /// worker, ~1 GB each, three quarters of it the browser's fixed
    /// processes. The run now shares one: every page is a context of the
    /// same browser, yet keeps its own screen, its own cookies and storage
    /// on the same origin, and its own renderer process.
    #[test]
    fn regression_workers_share_one_browser_each_in_its_own_context() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        let origin = serve_blank();
        let profiles = tempfile::tempdir().unwrap();
        let share = ChromiumShare::new(profiles.path());
        let screens = [
            device_preset("iphone-14").unwrap().emulation(),
            Emulation::desktop(1280, 800),
            device_preset("pixel-7").unwrap().emulation(),
        ];
        let mut pages: Vec<HeadlessBrowser> =
            screens.iter().map(|_| HeadlessBrowser::open(share.get().unwrap(), &format!("{origin}/")).unwrap()).collect();
        assert!(
            pages.windows(2).all(|w| Arc::ptr_eq(&w[0].chromium, &w[1].chromium)),
            "one browser for every page"
        );
        let contexts: std::collections::HashSet<String> = pages.iter().map(|p| p.devtools().1).collect();
        assert_eq!(contexts.len(), pages.len(), "a context per page");

        for (page, screen) in pages.iter_mut().zip(&screens) {
            page.show(screen).unwrap();
        }
        let probe = "JSON.stringify([innerWidth, devicePixelRatio, navigator.maxTouchPoints, navigator.userAgent])";
        for (i, (page, screen)) in pages.iter_mut().zip(&screens).enumerate() {
            let v: Value = serde_json::from_str(page.evaluate(probe).unwrap().as_str().unwrap()).unwrap();
            assert_eq!(v[0], screen.width, "page {i} keeps its own screen: {v}");
            assert_eq!(v[1], screen.device_scale_factor, "page {i}: {v}");
            assert_eq!(v[2].as_u64().unwrap() > 0, screen.touch, "page {i}: {v}");
            page.evaluate(&format!("document.cookie = 'who=w{i}'; localStorage.setItem('who', 'w{i}')")).unwrap();
        }
        for (i, page) in pages.iter_mut().enumerate() {
            let v = page.evaluate("JSON.stringify([document.cookie, localStorage.getItem('who')])").unwrap();
            assert_eq!(v, json!(format!("[\"who=w{i}\",\"w{i}\"]")), "page {i} sees only its own cookie and storage");
        }
        let renderers = pages[0].chromium.renderers().unwrap();
        assert!(renderers >= pages.len(), "a renderer per page: {renderers} for {} pages", pages.len());
        // And no built-in extension's background page, which would add
        // renderers to every context ([`NO_EXTENSION_PROCESSES`]).
        let targets = pages[0].chromium.call("Target.getTargets", json!({})).unwrap();
        let extensions: Vec<&Value> = targets["targetInfos"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["url"].as_str().is_some_and(|u| u.starts_with("chrome-extension://")))
            .collect();
        assert!(extensions.is_empty(), "no extension processes: {extensions:?}");

        // Closing one page closes its context; the others go on.
        let gone = pages.remove(1);
        let chromium = gone.chromium.clone();
        drop(gone);
        let left = chromium.call("Target.getBrowserContexts", json!({})).unwrap();
        assert_eq!(left["browserContextIds"].as_array().unwrap().len(), pages.len(), "{left}");
        drop(chromium);
        assert_eq!(pages[0].evaluate("innerWidth").unwrap(), 390);

        // The browser stops with its last page; the next page starts one.
        let weak = Arc::downgrade(&pages[0].chromium);
        pages.clear();
        assert!(weak.upgrade().is_none(), "the browser stopped with its last page");
        let again = HeadlessBrowser::open(share.get().unwrap(), "about:blank").unwrap();
        assert_eq!(std::fs::read_dir(profiles.path()).unwrap().count(), 1, "one live profile: {:?}", again.chromium.profile);
    }

    /// #3285: pages that share a browser must all run as foreground pages.
    /// A background page's timers clamp to 1 s and its animation frames
    /// stop, so a worker's app would hang while another worker's page has
    /// the window. Every page, measured at the same time, keeps 60 Hz
    /// frames and unclamped timers. (On Chrome 159 a context's tab is a
    /// window of its own and stays visible even without
    /// [`NO_BACKGROUND_THROTTLING`]; this pins the property whichever of
    /// the two a later Chrome relies on.)
    #[test]
    fn regression_pages_sharing_a_browser_are_never_throttled_as_background() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        let origin = serve_blank();
        let profiles = tempfile::tempdir().unwrap();
        let share = ChromiumShare::new(profiles.path());
        let mut pages: Vec<HeadlessBrowser> =
            (0..4).map(|_| HeadlessBrowser::open(share.get().unwrap(), &format!("{origin}/")).unwrap()).collect();
        for page in &mut pages {
            page.show(&Emulation::desktop(800, 600)).unwrap();
        }
        // Start every page's count, then read them all: the pages run at
        // once, as workers do.
        for page in &mut pages {
            page.evaluate(
                "window.frames_ = 0; window.ticks_ = 0; \
                 (function f() { frames_++; requestAnimationFrame(f); })(); \
                 (function t() { ticks_++; setTimeout(t, 50); })();",
            )
            .unwrap();
        }
        std::thread::sleep(Duration::from_millis(1500));
        for (i, page) in pages.iter_mut().enumerate() {
            let v: Value = serde_json::from_str(
                page.evaluate("JSON.stringify([document.visibilityState, frames_, ticks_])").unwrap().as_str().unwrap(),
            )
            .unwrap();
            assert_eq!(v[0], "visible", "page {i}: {v}");
            // 1.5 s: ~90 frames and ~30 ticks unthrottled; a background
            // page gets no frames and one or two ticks.
            assert!(v[1].as_u64().unwrap() >= 20, "page {i}'s animation frames run: {v}");
            assert!(v[2].as_u64().unwrap() >= 10, "page {i}'s timers are not clamped: {v}");
        }
    }

    /// The runner's browser must be visible to the dev session's robot
    /// relay, which looks for browser profiles in the session's state
    /// directory: a profile elsewhere (the system temp dir) left `load_url`
    /// and the cookie verbs answering "no browser tab found" under
    /// `idealyst test`. The profile goes with the browser.
    #[test]
    fn regression_the_test_browser_profile_is_where_the_relay_looks() {
        if headless_browser().is_none() {
            eprintln!("skipping: no headless browser (set IDEALYST_CHROME)");
            return;
        }
        let state = tempfile::tempdir().unwrap();
        let b = HeadlessBrowser::launch("about:blank", state.path()).expect("launch");
        let ports = robot_relay::cdp::browser_ports(state.path());
        assert_eq!(ports.len(), 1, "the relay sees exactly the runner's browser: {ports:?}");
        drop(b);
        assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0, "the profile is removed with the browser");
    }
}
