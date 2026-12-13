//! Host-registry surface — the per-thread slots the active backend
//! installs at mount (platform identity, color scheme, URL opener,
//! full-screen setter, AX announcer) plus the shared host data types
//! (`Screenshot`, `VirtualizerCallbacks`). The capability traits live in
//! `runtime_vocabulary::caps`. Each thread-local here is THE single
//! authority — crates above re-export, never duplicate.

use std::rc::Rc;

use crate::primitives;

// ---------------------------------------------------------------------------
// Screenshot
// ---------------------------------------------------------------------------

/// A captured frame of the backend's real rendered surface, returned by
/// `IntrospectionOps::capture_screenshot`. `png` is a complete PNG file; the
/// backend owns the encode so each platform uses its native encoder
/// (AppKit `NSBitmapImageRep`, UIKit `UIImagePNGRepresentation`, Android
/// `Bitmap.compress`). `width`/`height` are the PNG's pixel dimensions
/// (post device-scale), carried alongside so the bridge can report them
/// without re-decoding.
pub struct Screenshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

// ---------------------------------------------------------------------------
// VirtualizerCallbacks
// ---------------------------------------------------------------------------

/// Callbacks handed to `VirtualizerOps::create_virtualizer`. All Rc'd so
/// the backend can clone into per-event closures (scroll handler,
/// cell binder, etc.). Generic over the backend's `Node` type so
/// the mount callback returns the backend's actual native node
/// type, no type erasure.
pub struct VirtualizerCallbacks<N: Clone + 'static> {
    /// Current item count. Backend calls this on data-changed.
    pub item_count: Rc<dyn Fn() -> usize>,
    /// Stable identity for an index. Backend uses this to do
    /// keyed diffs across data updates.
    pub item_key: Rc<dyn Fn(usize) -> primitives::virtualizer::ItemKey>,
    /// Initial size for an index (Known: authoritative;
    /// Measured: estimate). For Measured mode, the backend should
    /// observe the rendered size after mount and update its
    /// internal layout when the value changes.
    pub item_size: Rc<dyn Fn(usize) -> f32>,
    /// True if `item_size` is an estimate that should be refined
    /// by measuring the mounted node. False if the size is
    /// authoritative.
    pub measure_sizes: bool,
    /// Mount an item: build its subtree inside a fresh per-item
    /// Scope. Returns the freshly-built native node plus the
    /// scope's id. The backend should hold the id alongside its
    /// pooled/mounted cell so it can call `release_item` later.
    pub mount_item: Rc<dyn Fn(usize) -> (N, u64)>,
    /// Release a previously-mounted item by scope id. Drops the
    /// scope, freeing every signal/effect/ref inside the item's
    /// subtree. Backend should NOT try to use the node after this;
    /// it should also detach the node from its parent.
    pub release_item: Rc<dyn Fn(u64)>,
    /// Backend may call this to inform the framework that an
    /// observed item's measured size has changed (Measured mode).
    /// The framework stores the new size and the backend uses it
    /// for future layout passes.
    pub set_measured_size: Rc<dyn Fn(u64, f32)>,
    /// Author's scroll observer, if any (`.on_scroll(..)` on the
    /// builder). The backend calls it per scroll event with the
    /// scroller's `(x, y)` offset in CSS px / native points — the same
    /// contract and coordinate space as
    /// `ScrollOps::create_scroll_view`'s `on_scroll`, so the two
    /// primitives report offsets identically.
    ///
    /// `None` when the author didn't ask for one; backends should skip
    /// installing any observation machinery in that case rather than
    /// calling a no-op closure per frame.
    ///
    /// Unlike `mount_item` / `release_item`, this does NOT need to run
    /// inside `World::enter` — it's an ordinary author callback that
    /// only stages writes through captured handles, exactly like
    /// `create_scroll_view`'s. Backends that route it through their
    /// dispatch-site glue get the flush for free.
    pub on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
    /// Whether the LIVE row that shows the key now at `idx` was rendered
    /// from an item that differs from the current one — i.e. its key
    /// survived a data change but its content did not (FRAMEWORK-NOTES
    /// #50). A backend doing a keyed diff calls this for each surviving
    /// key on data-changed and REMOUNTS the row when it returns `true`
    /// (release + mount). A survivor whose item is unchanged must keep
    /// its native node — that is what preserves focus / scroll / row
    /// state across unrelated edits.
    ///
    /// Returns `false` when no live row has that key (nothing to
    /// refresh). `None` when the author's data has no change detection
    /// (the raw `virtualizer()` builder without `.item_diff(..)`); a
    /// backend then keeps every survivor as-is. A pure read like
    /// `item_key`: no `World::enter` requirement, no flush.
    ///
    /// Backends that rebuild every visible row on each data change (GTK,
    /// wgpu) may ignore it: their rows are always fresh. macOS and iOS ask
    /// it while building their batch update: a changed survivor is deleted
    /// and inserted there
    /// (`primitives::virtualizer_diff::diff_keys`).
    pub item_changed: Option<Rc<dyn Fn(usize) -> bool>>,
}

// ---------------------------------------------------------------------------
// ColorScheme
// ---------------------------------------------------------------------------

/// The platform's current appearance mode. Backends return this from
/// `AppEnvOps::color_scheme` so the app can pick an appropriate
/// default theme before the first render; the boot seam forwards it to
/// [`color_scheme`] via [`install_current_color_scheme`].
///
/// `Auto` means the platform has no explicit preference (e.g. iOS
/// `UIUserInterfaceStyleUnspecified`, or the browser has no
/// `prefers-color-scheme` media query match). Apps should fall back
/// to whichever theme they consider the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ColorScheme {
    Light,
    Dark,
    /// The platform did not report an explicit preference.
    Auto,
}

// ---------------------------------------------------------------------------
// Platform
// ---------------------------------------------------------------------------

/// Identifies the host platform a backend is rendering to. Backends
/// return it from `AppEnvOps::platform`; author code reads it via the
/// free [`platform`] function to branch on host —
/// e.g. show iOS-style chrome only on `Ios`, rely on
/// `position: fixed` only on `Web`, swap keyboard shortcuts for
/// menu-bar items on `MacOs`.
///
/// Whether the backend is a simulator/emulator rather than a real
/// device is deliberately *not* a public predicate — "sim vs device"
/// has no consistent cross-backend meaning. A backend that wants to
/// surface it folds it into its `Platform` identity instead (e.g.
/// `Custom("Sim")`), so author code reads one thing.
///
/// `Custom("")` is the trait default — "backend hasn't declared an
/// identity at all" (test mocks, early stubs). Author code should
/// treat `Custom(_)` as "make no UI-affordance assumptions"
/// regardless of the inner string; the string is for diagnostics,
/// telemetry, or the rare custom embedder that wants its own opt-in
/// code path (e.g. `Custom("runtime-server")`, `Custom("linux-desktop")`,
/// `Custom("my-tv-box")`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    /// Browser / wasm-in-web-page host.
    Web,
    /// iPhone / iPad (UIKit, `target_os = "ios"`).
    Ios,
    /// Phones and tablets running Android.
    Android,
    /// macOS desktop (AppKit shell).
    MacOs,
    /// Apple TV (tvOS).
    TvOs,
    /// Android TV — distinct from `Android` because input
    /// (D-pad, no touch) and form factor differ.
    AndroidTv,
    /// Roku set-top boxes.
    Roku,
    /// Backend that doesn't fit any of the named variants. The
    /// `&'static str` is a self-reported identifier — empty string
    /// means "no identity declared" (the trait default), otherwise
    /// the backend has chosen its own name (`"runtime-server"`,
    /// `"linux-desktop"`, `"my-tv-box"`, …). Author code that
    /// branches on `Custom(_)` should treat the string as opaque
    /// metadata, not a stable UI-shape signal.
    Custom(&'static str),
}

impl Platform {
    /// `Ios | MacOs | TvOs` — UIKit/AppKit/tvOS family.
    pub fn is_apple(self) -> bool {
        matches!(self, Self::Ios | Self::MacOs | Self::TvOs)
    }

    /// `Ios | Android` — touch-first phone/tablet form factor.
    pub fn is_mobile(self) -> bool {
        matches!(self, Self::Ios | Self::Android)
    }

    /// `TvOs | AndroidTv | Roku` — TV form factor, remote-driven input.
    pub fn is_tv(self) -> bool {
        matches!(self, Self::TvOs | Self::AndroidTv | Self::Roku)
    }

    /// Web / browser hosts.
    pub fn is_web(self) -> bool {
        matches!(self, Self::Web)
    }

    /// Desktop form factor (currently just `MacOs`).
    pub fn is_desktop(self) -> bool {
        matches!(self, Self::MacOs)
    }

    /// Canonical human-facing name for this platform — the form
    /// authors would write in prose ("iOS", "macOS", "Android TV",
    /// not "ios" / "macos" / "androidtv"). Stable spelling, safe to
    /// slot into UI strings, diagnostic dumps, or log lines.
    ///
    /// `Custom(name)` passes the self-reported string through
    /// verbatim — the backend is the source of truth. Empty
    /// `Custom("")` (the trait default) produces `""`.
    pub fn canonical(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Ios => "iOS",
            Self::Android => "Android",
            Self::MacOs => "macOS",
            Self::TvOs => "tvOS",
            Self::AndroidTv => "Android TV",
            Self::Roku => "Roku",
            Self::Custom(name) => name,
        }
    }
}

// ---------------------------------------------------------------------------
// Global platform accessor
// ---------------------------------------------------------------------------
//
// `mount(...)` reads the backend's `platform()` once at startup and
// stashes the value in this thread-local so author code (component
// bodies, effects, free functions) can branch on host platform
// without needing a `Backend` reference. Sim/emulator status isn't
// a separate signal — the backend folds it into the `Platform`
// value it returns (e.g. `Custom("Sim")`), so there's just one
// thing for authors to read.

runtime_tls::thread_local! {
    static CURRENT_PLATFORM: std::cell::Cell<Platform> =
        const { std::cell::Cell::new(Platform::Custom("")) };
}

/// The host platform currently being rendered to. Set by the
/// framework during `mount(...)` from `backend.platform()`. Returns
/// `Platform::Custom("")` before any mount has happened on this
/// thread.
pub fn platform() -> Platform {
    CURRENT_PLATFORM.with(|c| c.get())
}

/// Seed the thread-local [`platform`] accessor with the booting
/// backend's identity.
///
/// Part of the **backend-author surface** — see
/// [`crate::backend`] for the full boot-time install set and the
/// ordering contract. Backends do not normally call this directly:
/// `runtime_vocabulary::backend::install_env_services` reads
/// `AppEnvOps::platform` off the backend and installs it here, and
/// every in-house boot entry calls that one function. Reach for this
/// only when a host has an identity to declare before a backend
/// instance exists.
pub fn install_current_platform(platform: Platform) {
    CURRENT_PLATFORM.with(|c| c.set(platform));
}

// ---------------------------------------------------------------------------
// Color scheme
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    static CURRENT_COLOR_SCHEME: std::cell::Cell<ColorScheme> =
        const { std::cell::Cell::new(ColorScheme::Auto) };
    static COLOR_SCHEME_OBSERVERS: std::cell::RefCell<Vec<Rc<dyn Fn(ColorScheme)>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// What the platform last reported, kept while [`force_color_scheme`]
    /// holds the value, so releasing it returns to the platform's.
    static PLATFORM_COLOR_SCHEME: std::cell::Cell<ColorScheme> =
        const { std::cell::Cell::new(ColorScheme::Auto) };
    static FORCED_COLOR_SCHEME: std::cell::Cell<Option<ColorScheme>> =
        const { std::cell::Cell::new(None) };
}

/// The host platform's appearance preference (light / dark / auto): what
/// the backend read at mount, then each change it reported since (the OS
/// switching at sunset, the user flipping Control Centre or the browser
/// following the OS). Read it at startup to pick a matching default theme
/// so the app doesn't flash the wrong one — e.g.
/// `let dark = matches!(color_scheme(), ColorScheme::Dark);`.
///
/// A plain read, not a subscription. To follow changes, read
/// `runtime_core::system_color_scheme()` (a signal) or install a theme
/// that follows the system (`Tokens::follow_system`, idea-theme's
/// `ColorScheme::Auto`). Returns [`ColorScheme::Auto`] before any mount
/// has happened on this thread, and on a backend that cannot tell.
pub fn color_scheme() -> ColorScheme {
    CURRENT_COLOR_SCHEME.with(|c| c.get())
}

/// Seed the thread-local [`color_scheme`] accessor with the booting
/// backend's reported appearance preference. The same as
/// [`report_color_scheme`]: observers hear it when it differs.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
/// Normally reached through
/// `runtime_vocabulary::backend::install_env_services`, which reads
/// `AppEnvOps::color_scheme` off the backend.
pub fn install_current_color_scheme(scheme: ColorScheme) {
    report_color_scheme(scheme);
}

/// The platform's appearance preference changed: store it and tell every
/// [`observe_color_scheme`] observer, when it differs from the last one.
/// A backend calls it from its platform callback, then schedules its
/// usual post-event flush so world signals commit. While
/// [`force_color_scheme`] holds a value, the report is kept for its
/// release and [`color_scheme`] does not move.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
pub fn report_color_scheme(scheme: ColorScheme) {
    PLATFORM_COLOR_SCHEME.with(|c| c.set(scheme));
    if FORCED_COLOR_SCHEME.with(|f| f.get()).is_none() {
        publish_color_scheme(scheme);
    }
}

/// Hold [`color_scheme`] at `scheme` whatever the platform reports, or
/// with `None` return to the platform's value. The Robot's
/// `set_appearance` verb: a test of what the app does in dark mode, the
/// same on every backend. It changes what the app sees (this accessor,
/// `system_color_scheme()`, a theme that follows the system), not the
/// platform's own chrome (a keyboard, a system dialog, a browser's form
/// controls), which keeps the OS appearance.
pub fn force_color_scheme(scheme: Option<ColorScheme>) {
    FORCED_COLOR_SCHEME.with(|f| f.set(scheme));
    publish_color_scheme(scheme.unwrap_or_else(|| PLATFORM_COLOR_SCHEME.with(|c| c.get())));
}

/// The value [`force_color_scheme`] holds, if any.
pub fn forced_color_scheme() -> Option<ColorScheme> {
    FORCED_COLOR_SCHEME.with(|f| f.get())
}

fn publish_color_scheme(scheme: ColorScheme) {
    if CURRENT_COLOR_SCHEME.with(|c| c.replace(scheme)) == scheme {
        return;
    }
    // Snapshot outside the borrow: an observer may register another.
    let observers: Vec<Rc<dyn Fn(ColorScheme)>> = COLOR_SCHEME_OBSERVERS.with(|o| o.borrow().clone());
    for observer in observers {
        observer(scheme);
    }
}

/// Run `f` with each change [`report_color_scheme`] makes. Observers live
/// for the thread (a world's signal, a theme that follows the system).
pub fn observe_color_scheme(f: impl Fn(ColorScheme) + 'static) {
    COLOR_SCHEME_OBSERVERS.with(|o| o.borrow_mut().push(Rc::new(f)));
}

/// Reset to `Auto` and drop the observers. Test isolation only.
#[doc(hidden)]
pub fn reset_color_scheme_for_tests() {
    CURRENT_COLOR_SCHEME.with(|c| c.set(ColorScheme::Auto));
    PLATFORM_COLOR_SCHEME.with(|c| c.set(ColorScheme::Auto));
    FORCED_COLOR_SCHEME.with(|f| f.set(None));
    COLOR_SCHEME_OBSERVERS.with(|o| o.borrow_mut().clear());
}

// ---------------------------------------------------------------------------
// External URL opener
// ---------------------------------------------------------------------------
//
// `mount(...)` reads the backend's `url_opener()` once at startup and
// stashes the returned closure here so author code can fire an
// external navigation (`open_url("https://…")`) from anywhere —
// component bodies, event handlers, effects — without threading a
// `Backend` reference. The opener is a self-contained closure because
// opening a URL is a stateless platform call on every backend
// (`window.open`, `UIApplication.open`, an `ACTION_VIEW` intent,
// `NSWorkspace.open`); it captures only the platform handles the
// backend needs, never the view tree.

runtime_tls::thread_local! {
    static URL_OPENER: std::cell::RefCell<Option<Rc<dyn Fn(&str)>>> =
        const { std::cell::RefCell::new(None) };
    /// [`open_url_in_place`]'s opener, for a backend whose app can be
    /// replaced by the page in its own window (web). `None` falls back to
    /// [`URL_OPENER`].
    static URL_IN_PLACE_OPENER: std::cell::RefCell<Option<Rc<dyn Fn(&str)>>> =
        const { std::cell::RefCell::new(None) };
    /// While a test captures external opens ([`capture_url_opens`]): each
    /// URL [`open_url`] / [`open_url_in_place`] was asked for, oldest
    /// first, with `true` for an in-place open. `None` when off.
    static CAPTURED_URLS: std::cell::RefCell<Option<Vec<(String, bool)>>> =
        const { std::cell::RefCell::new(None) };
}

/// Record `url` when a test captures external opens; `true` when it did.
fn capture(url: &str, in_place: bool) -> bool {
    CAPTURED_URLS.with(|c| match c.borrow_mut().as_mut() {
        Some(urls) => {
            urls.push((url.to_string(), in_place));
            true
        }
        None => false,
    })
}

/// Open `url` in the host platform's external handler — a new browser
/// tab on web (opened `noopener`: the page gets no `window.opener`
/// handle back into the app), Safari/Chrome via `UIApplication.open` on iOS, an
/// `ACTION_VIEW` intent on Android, the default browser via
/// `NSWorkspace` on macOS.
///
/// This is for *leaving* the app: external web pages, `mailto:`,
/// `tel:`, etc. It is deliberately distinct from the [`Link`]
/// primitive, which navigates *within* the app's navigator and (on
/// web) must stay single-page. A `Link` requires a `Route` and an
/// ambient navigator; an external URL has neither, so it gets its own
/// imperative entry point rather than overloading `Link`.
///
/// Routes to the opener the active backend installed at boot (see
/// [`install_url_opener`]). Before boot — or on a backend that reports
/// no external-open capability (`AppEnvOps::url_opener` returned
/// `None`: terminal, CPU, runtime-server) — this is a no-op
/// that logs once at debug level. Fire-and-forget: there is no
/// success signal, matching the lowest common denominator across
/// `window.open` / `openURL` / `startActivity`.
///
/// While a test captures external opens ([`capture_url_opens`]) the
/// URL is recorded instead and the app stays in front.
///
/// To leave the app *in its own tab* instead — a hosted checkout or
/// sign-in page that sends the person back to the app's URL when it is
/// done — use [`open_url_in_place`].
///
/// [`Link`]: crate::primitives::link
pub fn open_url(url: &str) {
    if capture(url, false) {
        return;
    }
    // Clone the Rc out before invoking so the opener can re-enter
    // framework code (e.g. trigger a re-mount) without tripping a
    // RefCell double-borrow on this thread-local.
    let opener = URL_OPENER.with(|cell| cell.borrow().clone());
    match opener {
        Some(open) => open(url),
        None => crate::logging::log(
            crate::logging::LogLevel::Debug,
            "open_url: no URL opener installed for the active backend; \
             ignoring external navigation",
        ),
    }
}

/// Install the closure [`open_url`] routes to, or `None` for a backend
/// with no external-open capability.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
/// Normally reached through
/// `runtime_vocabulary::backend::install_env_services`, which reads
/// `AppEnvOps::url_opener` off the backend.
pub fn install_url_opener(opener: Option<Rc<dyn Fn(&str)>>) {
    URL_OPENER.with(|cell| *cell.borrow_mut() = opener);
}

/// Open `url` in place of the app: on web the app's own tab navigates to
/// it (`location.assign`), so the page it opens — a hosted checkout, a
/// billing portal, an OAuth sign-in — can send the person back to the
/// app's URL in the same tab, instead of leaving them with two copies of
/// the app. The app unloads; whatever it needs afterwards comes back from
/// the return URL and its own storage.
///
/// On every native backend this is exactly [`open_url`]: the system
/// browser or handler opens the URL and the app stays alive behind it.
/// There is no tab to replace there, and a hosted page's return URL
/// reaches a native app through its own deep link.
///
/// Routes to the in-place opener the backend installed at boot (see
/// [`install_url_in_place_opener`]); a backend that installed none uses
/// its [`open_url`] opener. Before boot, or on a backend with neither
/// (terminal, CPU, runtime-server), it is the same logged no-op as
/// [`open_url`].
///
/// While a test captures external opens ([`capture_url_opens`]) the URL
/// is recorded instead, in [`captured_url_opens`] alongside the
/// `open_url` ones and in [`captured_url_opens_in_place`] on its own.
pub fn open_url_in_place(url: &str) {
    if capture(url, true) {
        return;
    }
    // Clone out before invoking, as in `open_url`.
    let opener = URL_IN_PLACE_OPENER
        .with(|cell| cell.borrow().clone())
        .or_else(|| URL_OPENER.with(|cell| cell.borrow().clone()));
    match opener {
        Some(open) => open(url),
        None => crate::logging::log(
            crate::logging::LogLevel::Debug,
            "open_url_in_place: no URL opener installed for the active backend; \
             ignoring external navigation",
        ),
    }
}

/// Install the closure [`open_url_in_place`] routes to, or `None` for a
/// backend where leaving in place is the same as [`open_url`] (every
/// native backend) — `open_url_in_place` then uses the
/// [`install_url_opener`] one.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
/// Normally reached through
/// `runtime_vocabulary::backend::install_env_services`, which reads
/// `AppEnvOps::url_in_place_opener` off the backend.
pub fn install_url_in_place_opener(opener: Option<Rc<dyn Fn(&str)>>) {
    URL_IN_PLACE_OPENER.with(|cell| *cell.borrow_mut() = opener);
}

/// Record [`open_url`]'s and [`open_url_in_place`]'s URLs instead of
/// opening them (`true`), or open them again (`false`). The robot's `urls.capture`, which the test
/// harness turns on: a phone app that opens a URL goes to the background
/// and the OS suspends it, which would end the run; a browser tab would
/// keep running. Capturing makes every backend stay in front. Turning it
/// on keeps what was already captured; turning it off drops it.
pub fn capture_url_opens(on: bool) {
    CAPTURED_URLS.with(|c| {
        let mut c = c.borrow_mut();
        match (on, c.is_some()) {
            (true, false) => *c = Some(Vec::new()),
            (false, _) => *c = None,
            (true, true) => {}
        }
    });
}

/// The URLs [`open_url`] and [`open_url_in_place`] recorded while
/// capturing, oldest first; empty when not capturing.
pub fn captured_url_opens() -> Vec<String> {
    CAPTURED_URLS.with(|c| c.borrow().iter().flatten().map(|(url, _)| url.clone()).collect())
}

/// The URLs [`open_url_in_place`] recorded while capturing, oldest first
/// — the subset of [`captured_url_opens`] a test checks to tell a
/// same-tab hand-off (a hosted checkout) from a new tab.
pub fn captured_url_opens_in_place() -> Vec<String> {
    CAPTURED_URLS.with(|c| {
        c.borrow().iter().flatten().filter(|(_, in_place)| *in_place).map(|(url, _)| url.clone()).collect()
    })
}

/// Forget the recorded URLs; capturing stays as it was.
pub fn clear_captured_url_opens() {
    CAPTURED_URLS.with(|c| {
        if let Some(urls) = c.borrow_mut().as_mut() {
            urls.clear();
        }
    });
}

/// Whether the active backend installed a URL opener — i.e. whether
/// [`open_url`] does anything here. For conformance checks (a backend that
/// forgot `AppEnvOps::url_opener` silently drops every external link);
/// app code just calls `open_url`.
pub fn can_open_urls() -> bool {
    URL_OPENER.with(|cell| cell.borrow().is_some())
}

runtime_tls::thread_local! {
    static FULLSCREEN_SETTER: std::cell::RefCell<Option<Rc<dyn Fn(bool)>>> =
        const { std::cell::RefCell::new(None) };
}

/// Enter (`true`) or leave (`false`) full-screen / immersive mode —
/// the host's "maximize the canvas, hide system chrome" state.
///
/// The observable intent is uniform — give the app the whole display
/// and get the platform's own chrome out of the way — but the
/// mechanism is per-backend (rule 7: converge in behavior, diverge in
/// mechanism):
///
/// - **Android** — immersive-sticky (hides the status + navigation
///   bars) PLUS full-bounds `setSystemGestureExclusionRects` on the
///   decor view. Immersive is the only state in which the system lifts
///   its 200dp-per-edge cap on gesture exclusion; with the cap lifted,
///   the exclusion hands left/right edge swipes to the app as ordinary
///   touches instead of the system back gesture. Net on a full-screen
///   canvas: an edge swipe becomes a stroke — no back-arrow indicator,
///   no navigation, and no transient-bar flash (the swipe never reaches
///   the reveal-bars path). The bottom home gesture stays mandatory.
///   Pair with a navigator's `back_enabled(false)` as the commit-time
///   safety net. Independently of this call, a screen-pinned (lock-task)
///   app hides the bars too — pinning empties them but keeps their
///   insets — and gets them back when unpinned unless full-screen is on.
/// - **iOS** — hides the status bar and the home indicator on the
///   root view controller.
/// - **macOS** — toggles native window full-screen.
/// - **Web** — best-effort Fullscreen API (`requestFullscreen` /
///   `exitFullscreen`); browsers require a user gesture, so a call
///   outside one may be ignored.
/// - **Terminal / other** — no system chrome to hide; no-op.
///
/// Routes to the setter the active backend installed at boot (see
/// [`install_fullscreen_setter`]). Before boot — or on a backend with no
/// full-screen concept — this is a no-op that logs once at debug
/// level. It's an explicit, navigation-independent app control: any
/// screen can enter or leave full-screen, drawing surface or not.
pub fn set_fullscreen(enabled: bool) {
    // Clone the Rc out before invoking so the setter can re-enter
    // framework code without tripping a RefCell double-borrow.
    let setter = FULLSCREEN_SETTER.with(|cell| cell.borrow().clone());
    match setter {
        Some(set) => set(enabled),
        None => crate::logging::log(
            crate::logging::LogLevel::Debug,
            "set_fullscreen: no full-screen setter installed for the active \
             backend; ignoring",
        ),
    }
}

/// Whether the running backend installed a full-screen setter: whether
/// [`set_fullscreen`] does anything in this run (`window::is_supported`
/// answers from it).
pub fn has_fullscreen_setter() -> bool {
    FULLSCREEN_SETTER.with(|cell| cell.borrow().is_some())
}

/// Install the closure [`set_fullscreen`] routes to, or `None` for a
/// backend with no full-screen concept.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
/// Normally reached through
/// `runtime_vocabulary::backend::install_env_services`, which reads
/// `AppEnvOps::fullscreen_setter` off the backend.
pub fn install_fullscreen_setter(setter: Option<Rc<dyn Fn(bool)>>) {
    FULLSCREEN_SETTER.with(|cell| *cell.borrow_mut() = setter);
}

// ---------------------------------------------------------------------------
// The main window
// ---------------------------------------------------------------------------

/// The toolkit object behind the app's main window, for SDKs that change
/// window chrome (the icon, the taskbar badge, the title, the menu bar).
///
/// Raw pointers rather than typed objects: this crate takes no objc2,
/// `windows` or gtk dependency, and an SDK need not match a host's crate
/// versions to use the window. The SDK's platform leg wraps the pointer
/// itself (`Retained::retain`, `HWND(p)`, `from_glib_none`). The pointer is
/// borrowed: the host keeps the window alive for as long as it is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeWindow {
    /// An `NSWindow *` (the AppKit host, and host-winit on macOS).
    AppKit(std::ptr::NonNull<std::ffi::c_void>),
    /// An `HWND` (the Win32 host).
    Win32(isize),
    /// A `GtkWindow *` (the GTK host).
    Gtk(std::ptr::NonNull<std::ffi::c_void>),
}

runtime_tls::thread_local! {
    static MAIN_WINDOW: std::cell::Cell<Option<NativeWindow>> = const { std::cell::Cell::new(None) };
}

/// The app's main window, on the UI thread of a host that has one: `None`
/// before the host has made it, after it is gone, on a host without
/// windows (web, phones, terminal), and on any other thread.
pub fn main_window() -> Option<NativeWindow> {
    MAIN_WINDOW.with(std::cell::Cell::get)
}

/// Record the app's main window, or clear it with `None` before the window
/// is released. Call on the UI thread, before the app mounts, so the root
/// component already finds it.
///
/// Part of the **backend-author surface** — see [`crate::backend`]. Hosts
/// call it (they make the window); backends don't.
pub fn install_main_window(window: Option<NativeWindow>) {
    MAIN_WINDOW.with(|cell| cell.set(window));
}

// ---------------------------------------------------------------------------
// A see-through window
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    static WINDOW_TRANSPARENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TRANSPARENCY_CHANGED: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// Ask the host to draw the main window's surface see-through where the app
/// draws nothing, or opaque again: what a backdrop (a material behind the
/// content) needs on a host that draws the whole window itself (the GPU
/// host). The window chrome SDK calls it; a host that draws its surface
/// reads [`window_transparent`] when it configures the surface and clears
/// each frame, and hears changes through
/// [`install_window_transparency_changed`].
pub fn set_window_transparent(transparent: bool) {
    let changed = WINDOW_TRANSPARENT.with(|t| t.replace(transparent) != transparent);
    if changed {
        if let Some(hook) = TRANSPARENCY_CHANGED.with(std::cell::Cell::get) {
            hook();
        }
    }
}

/// Whether the main window's surface should be see-through where the app
/// draws nothing. `false` until [`set_window_transparent`] says otherwise.
pub fn window_transparent() -> bool {
    WINDOW_TRANSPARENT.with(std::cell::Cell::get)
}

/// Install what runs when [`set_window_transparent`] changes the answer
/// (the GPU host asks for a frame, which reconfigures its surface), or
/// `None` to remove it.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
pub fn install_window_transparency_changed(hook: Option<fn()>) {
    TRANSPARENCY_CHANGED.with(|h| h.set(hook));
}

// ---------------------------------------------------------------------------
// Flushing from outside the framework's dispatch
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    static FLUSH_REQUEST: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// Ask the running backend to commit the writes an author callback staged.
///
/// For SDKs whose native callbacks the backend never sees: a menu item, a
/// toolbar button, a window-procedure message. Call it after the author
/// code returns. The backend queues one deduped flush, the same one its own
/// event handlers queue, so calling it more than once per event is cheap.
/// A no-op before the backend has started and on a thread without one.
pub fn request_flush() {
    if let Some(flush) = FLUSH_REQUEST.with(std::cell::Cell::get) {
        flush();
    }
}

/// Install the flush [`request_flush`] runs: the backend's `schedule_flush`,
/// or `None` to remove it.
///
/// Part of the **backend-author surface** — see [`crate::backend`]. Each
/// backend's `start` installs it next to its dispatch hook.
pub fn install_flush_request(flush: Option<fn()>) {
    FLUSH_REQUEST.with(|cell| cell.set(flush));
}

// ---------------------------------------------------------------------------
// Accessibility announcements
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    static ANNOUNCER: std::cell::RefCell<
        Option<Rc<dyn Fn(&str, crate::accessibility::LiveRegionPriority)>>,
    > = const { std::cell::RefCell::new(None) };
}

/// Post a one-shot live-region accessibility announcement to the host's
/// AX subsystem — transient feedback with no focus target ("Saved",
/// "Form submitted", "Loading complete"). Author-facing entry point for
/// `A11yOps::announce_for_accessibility`; callable from any event
/// handler or effect without holding a backend reference.
///
/// Per-backend mechanism (rule 7: converge in behavior, diverge in
/// mechanism): web writes a hidden `aria-live` region, iOS posts
/// `UIAccessibility.announcement`, macOS posts
/// `NSAccessibilityAnnouncementRequested`, Android calls
/// `announceForAccessibility`, the GPU backend queues into its pending
/// announcements. Use [`LiveRegionPriority::Assertive`] sparingly — it
/// interrupts whatever the screen reader is currently speaking.
///
/// Routes to the announcer the active backend installed at boot (see
/// [`install_announcer`]). Before boot — or on a backend with no
/// AX subsystem (terminal, CPU, Roku) — this is a no-op that logs once
/// at debug level.
///
/// [`LiveRegionPriority::Assertive`]: crate::accessibility::LiveRegionPriority::Assertive
pub fn announce(msg: &str, priority: crate::accessibility::LiveRegionPriority) {
    // Clone the Rc out before invoking so the announcer can re-enter
    // framework code without tripping a RefCell double-borrow.
    let announcer = ANNOUNCER.with(|cell| cell.borrow().clone());
    match announcer {
        Some(post) => post(msg, priority),
        None => crate::logging::log(
            crate::logging::LogLevel::Debug,
            "announce: no accessibility announcer installed for the active \
             backend; ignoring",
        ),
    }
}

/// Install the closure [`announce`] routes to, or `None` for a backend
/// with no AX subsystem.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
/// Normally reached through
/// `runtime_vocabulary::backend::install_env_services`.
///
/// Unlike the URL opener and full-screen setter (self-contained
/// platform-singleton closures), the announcer must capture the live
/// backend handle, because `A11yOps::announce_for_accessibility` takes
/// `&mut self`. Capture it **weakly**: this thread-local outlives the
/// app, so an `Rc` here would leak the whole backend and its view tree.
/// `install_env_services` does that for you.
pub fn install_announcer(
    announcer: Option<Rc<dyn Fn(&str, crate::accessibility::LiveRegionPriority)>>,
) {
    ANNOUNCER.with(|cell| *cell.borrow_mut() = announcer);
}

// ---------------------------------------------------------------------------
// Backend trait

#[cfg(test)]
mod tests {
    //! Host-registry unit tests.
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// `Platform` helper predicates must agree on every variant —
    /// they're the public API author code branches on, and a missed
    /// arm would silently put a platform in the wrong category.
    #[test]
    fn platform_helpers_classify_every_variant() {
        use Platform::*;
        let all = [Web, Ios, Android, MacOs, TvOs, AndroidTv, Roku, Custom("")];

        // is_apple: Ios, MacOs, TvOs
        for p in all {
            assert_eq!(p.is_apple(), matches!(p, Ios | MacOs | TvOs), "is_apple({:?})", p);
        }
        // is_mobile: Ios, Android
        for p in all {
            assert_eq!(p.is_mobile(), matches!(p, Ios | Android), "is_mobile({:?})", p);
        }
        // is_tv: TvOs, AndroidTv, Roku
        for p in all {
            assert_eq!(p.is_tv(), matches!(p, TvOs | AndroidTv | Roku), "is_tv({:?})", p);
        }
        // is_web: only Web
        for p in all {
            assert_eq!(p.is_web(), matches!(p, Web), "is_web({:?})", p);
        }
        // is_desktop: only MacOs (for now)
        for p in all {
            assert_eq!(p.is_desktop(), matches!(p, MacOs), "is_desktop({:?})", p);
        }
        // `Custom(_)` is in no category regardless of inner string —
        // the string is opaque metadata, not a UI-shape signal.
        for sample in [Custom(""), Custom("runtime-server"), Custom("linux-desktop")] {
            assert!(!sample.is_apple(), "is_apple({:?})", sample);
            assert!(!sample.is_mobile(), "is_mobile({:?})", sample);
            assert!(!sample.is_tv(), "is_tv({:?})", sample);
            assert!(!sample.is_web(), "is_web({:?})", sample);
            assert!(!sample.is_desktop(), "is_desktop({:?})", sample);
        }
    }

    /// `Platform::canonical` is the documented display form authors
    /// slot into prose. Downstream code (UI strings, log lines, this
    /// repo's own `welcome` example) depends on the exact spelling.
    /// Lock it in, including the `Custom`-variant passthrough.
    #[test]
    fn platform_canonical_returns_display_form() {
        assert_eq!(Platform::Web.canonical(), "web");
        assert_eq!(Platform::Ios.canonical(), "iOS");
        assert_eq!(Platform::Android.canonical(), "Android");
        assert_eq!(Platform::MacOs.canonical(), "macOS");
        assert_eq!(Platform::TvOs.canonical(), "tvOS");
        assert_eq!(Platform::AndroidTv.canonical(), "Android TV");
        assert_eq!(Platform::Roku.canonical(), "Roku");
        // `Custom` passes through verbatim — empty stays empty, so
        // an undeclared backend doesn't leak a placeholder.
        assert_eq!(Platform::Custom("").canonical(), "");
        assert_eq!(Platform::Custom("Sim").canonical(), "Sim");
        assert_eq!(Platform::Custom("runtime-server").canonical(), "runtime-server");
    }

    /// CrewForge's iOS run froze mid-suite: a test opened a PDF link,
    /// `open_url` handed it to Safari, and iOS suspended the app, so every
    /// robot call after it timed out. While capturing, the opener is never
    /// reached and the URL is recorded instead.
    #[test]
    fn regression_a_captured_open_url_never_reaches_the_opener() {
        let opened: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = opened.clone();
        install_url_opener(Some(Rc::new(move |u: &str| sink.borrow_mut().push(u.to_string()))));

        capture_url_opens(true);
        open_url("http://h/doc.pdf");
        assert!(opened.borrow().is_empty(), "a captured URL must not leave the app");
        assert_eq!(captured_url_opens(), vec!["http://h/doc.pdf".to_string()]);

        capture_url_opens(true);
        assert_eq!(captured_url_opens().len(), 1, "turning it on again keeps the record");
        clear_captured_url_opens();
        assert!(captured_url_opens().is_empty());

        capture_url_opens(false);
        open_url("https://example.com");
        assert_eq!(*opened.borrow(), vec!["https://example.com".to_string()], "off: opened again");
        assert!(captured_url_opens().is_empty());
        install_url_opener(None);
    }

    /// CrewForge: an app in `ColorScheme::Auto` kept its launch theme when
    /// the OS switched, because the preference was read once at mount and
    /// nothing could hear a change.
    #[test]
    fn a_forced_color_scheme_holds_over_platform_reports_until_released() {
        reset_color_scheme_for_tests();
        let heard: Rc<std::cell::RefCell<Vec<ColorScheme>>> = Rc::default();
        let sink = heard.clone();
        observe_color_scheme(move |s| sink.borrow_mut().push(s));
        install_current_color_scheme(ColorScheme::Light);

        force_color_scheme(Some(ColorScheme::Dark));
        assert_eq!(color_scheme(), ColorScheme::Dark);
        assert_eq!(forced_color_scheme(), Some(ColorScheme::Dark));
        // The OS flips while the value is held: kept for the release.
        report_color_scheme(ColorScheme::Auto);
        assert_eq!(color_scheme(), ColorScheme::Dark, "a platform report must not undo a held scheme");

        force_color_scheme(None);
        assert_eq!(color_scheme(), ColorScheme::Auto, "a release returns to the platform's latest report");
        assert_eq!(forced_color_scheme(), None);
        assert_eq!(*heard.borrow(), vec![ColorScheme::Light, ColorScheme::Dark, ColorScheme::Auto]);
        reset_color_scheme_for_tests();
    }

    #[test]
    fn regression_a_reported_color_scheme_change_reaches_observers() {
        reset_color_scheme_for_tests();
        let heard: Rc<RefCell<Vec<ColorScheme>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = heard.clone();
        observe_color_scheme(move |s| sink.borrow_mut().push(s));

        install_current_color_scheme(ColorScheme::Light);
        report_color_scheme(ColorScheme::Dark);
        report_color_scheme(ColorScheme::Dark);
        assert_eq!(color_scheme(), ColorScheme::Dark);
        assert_eq!(*heard.borrow(), vec![ColorScheme::Light, ColorScheme::Dark], "only changes");
        reset_color_scheme_for_tests();
    }

    /// `install_current_platform` must round-trip through the global
    /// accessor. Verified inside the test (not from `mount`) so the
    /// storage layer is exercised even on host targets that don't
    /// have a real Backend.
    #[test]
    fn install_current_platform_round_trips() {
        // Reset to known state in case a prior test in this thread
        // installed a value.
        install_current_platform(Platform::Custom(""));
        assert_eq!(platform(), Platform::Custom(""));

        install_current_platform(Platform::Ios);
        assert_eq!(platform(), Platform::Ios);

        install_current_platform(Platform::Custom("Sim"));
        assert_eq!(platform(), Platform::Custom("Sim"));

        install_current_platform(Platform::Web);
        assert_eq!(platform(), Platform::Web);

        // Restore default so other tests on the same thread aren't
        // surprised by leftover state.
        install_current_platform(Platform::Custom(""));
    }

    /// `install_current_color_scheme` must round-trip through the global
    /// `color_scheme()` accessor — the storage layer author code relies
    /// on to pick a platform-default theme at startup.
    #[test]
    fn install_current_color_scheme_round_trips() {
        // Default before any install on this thread is `Auto`.
        install_current_color_scheme(ColorScheme::Auto);
        assert_eq!(color_scheme(), ColorScheme::Auto);

        install_current_color_scheme(ColorScheme::Dark);
        assert_eq!(color_scheme(), ColorScheme::Dark);

        install_current_color_scheme(ColorScheme::Light);
        assert_eq!(color_scheme(), ColorScheme::Light);

        // Restore default so other tests on the same thread aren't
        // surprised by leftover state.
        install_current_color_scheme(ColorScheme::Auto);
    }

    /// `open_url` must route through whatever opener was installed for
    /// the active backend, passing the URL through verbatim.
    #[test]
    fn can_open_urls_reports_whether_an_opener_is_installed() {
        install_url_opener(None);
        assert!(!can_open_urls());
        install_url_opener(Some(Rc::new(|_: &str| {})));
        assert!(can_open_urls());
        install_url_opener(None);
    }

    #[test]
    fn open_url_dispatches_to_installed_opener() {
        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen_for_opener = seen.clone();
        install_url_opener(Some(Rc::new(move |url: &str| {
            seen_for_opener.borrow_mut().push(url.to_string());
        })));

        open_url("https://example.com/docs");
        open_url("mailto:hi@example.com");

        assert_eq!(
            *seen.borrow(),
            vec![
                "https://example.com/docs".to_string(),
                "mailto:hi@example.com".to_string(),
            ],
            "open_url must forward each URL to the installed opener in order",
        );

        // Restore default so other tests on this thread aren't
        // surprised by a leftover opener.
        install_url_opener(None);
    }

    /// LumiTask's hosted checkout must leave the app in its own tab: the
    /// in-place opener gets the URL, the new-tab opener does not.
    #[test]
    fn open_url_in_place_dispatches_to_the_in_place_opener() {
        let tab: Rc<RefCell<Vec<String>>> = Rc::default();
        let in_place: Rc<RefCell<Vec<String>>> = Rc::default();
        let (t, p) = (tab.clone(), in_place.clone());
        install_url_opener(Some(Rc::new(move |u: &str| t.borrow_mut().push(u.to_string()))));
        install_url_in_place_opener(Some(Rc::new(move |u: &str| p.borrow_mut().push(u.to_string()))));

        open_url_in_place("https://checkout.example/c/1");
        open_url("https://example.com/help");

        assert_eq!(*in_place.borrow(), vec!["https://checkout.example/c/1".to_string()]);
        assert_eq!(*tab.borrow(), vec!["https://example.com/help".to_string()]);
        install_url_in_place_opener(None);
        install_url_opener(None);
    }

    /// A native backend installs no in-place opener: `open_url_in_place`
    /// is then exactly `open_url`.
    #[test]
    fn open_url_in_place_without_an_in_place_opener_uses_the_url_opener() {
        install_url_in_place_opener(None);
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let sink = seen.clone();
        install_url_opener(Some(Rc::new(move |u: &str| sink.borrow_mut().push(u.to_string()))));
        open_url_in_place("https://checkout.example/c/2");
        assert_eq!(*seen.borrow(), vec!["https://checkout.example/c/2".to_string()]);
        install_url_opener(None);
    }

    /// Before boot / on a backend with no opener at all it is a no-op.
    #[test]
    fn open_url_in_place_without_any_opener_is_noop() {
        install_url_in_place_opener(None);
        install_url_opener(None);
        open_url_in_place("https://example.com");
    }

    /// A captured in-place open reaches no opener, shows up in the full
    /// record in order, and on its own in the in-place record.
    #[test]
    fn a_captured_open_url_in_place_is_recorded_as_in_place() {
        let opened: Rc<RefCell<Vec<String>>> = Rc::default();
        let (a, b) = (opened.clone(), opened.clone());
        install_url_opener(Some(Rc::new(move |u: &str| a.borrow_mut().push(u.to_string()))));
        install_url_in_place_opener(Some(Rc::new(move |u: &str| b.borrow_mut().push(u.to_string()))));
        capture_url_opens(true);
        clear_captured_url_opens();

        open_url("https://example.com/help");
        open_url_in_place("https://checkout.example/c/3");

        assert!(opened.borrow().is_empty(), "a captured URL must not leave the app");
        assert_eq!(
            captured_url_opens(),
            vec!["https://example.com/help".to_string(), "https://checkout.example/c/3".to_string()]
        );
        assert_eq!(captured_url_opens_in_place(), vec!["https://checkout.example/c/3".to_string()]);

        capture_url_opens(false);
        assert!(captured_url_opens_in_place().is_empty());
        install_url_in_place_opener(None);
        install_url_opener(None);
    }

    /// With no opener installed, `open_url` must be a silent no-op
    /// (logged at debug) rather than panicking — author code can call
    /// it before mount or on a backend that doesn't support it.
    #[test]
    fn open_url_without_opener_is_noop() {
        // Ensure a clean slate on this thread.
        install_url_opener(None);
        // Must not panic.
        open_url("https://example.com");
    }

    /// `announce` must route each call through the installed announcer,
    /// preserving the message and priority — the spine the per-backend
    /// `announce_for_accessibility` rides on (web aria-live, iOS/macOS
    /// AX post, Android announceForAccessibility).
    #[test]
    fn announce_dispatches_to_installed_announcer() {
        use crate::accessibility::LiveRegionPriority;
        let seen = Rc::new(RefCell::new(Vec::<(String, LiveRegionPriority)>::new()));
        let seen_for_announcer = seen.clone();
        install_announcer(Some(Rc::new(
            move |msg: &str, priority: LiveRegionPriority| {
                seen_for_announcer.borrow_mut().push((msg.to_string(), priority));
            },
        )));

        announce("Saved", LiveRegionPriority::Polite);
        announce("Error", LiveRegionPriority::Assertive);

        assert_eq!(
            *seen.borrow(),
            vec![
                ("Saved".to_string(), LiveRegionPriority::Polite),
                ("Error".to_string(), LiveRegionPriority::Assertive),
            ],
            "announce must forward each (msg, priority) to the installed announcer in order",
        );

        // Restore default so sibling tests on this thread aren't
        // surprised by a leftover announcer.
        install_announcer(None);
    }

    /// With no announcer installed, `announce` must be a silent no-op
    /// (logged at debug) — author code can call it before mount or on a
    /// backend without an AX subsystem (terminal, CPU, Roku).
    #[test]
    fn announce_without_announcer_is_noop() {
        install_announcer(None);
        announce("nobody is listening", crate::accessibility::LiveRegionPriority::Polite);
    }

    runtime_tls::thread_local! {
        static FLUSHES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn count_flush() {
        FLUSHES.with(|c| c.set(c.get() + 1));
    }

    runtime_tls::thread_local! {
        static TRANSPARENCY_CHANGES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    fn count_transparency_change() {
        TRANSPARENCY_CHANGES.with(|c| c.set(c.get() + 1));
    }

    /// The window SDK's backdrop asks the GPU host for a see-through
    /// surface: the answer is stored, and the host hears each change once.
    #[test]
    fn set_window_transparent_stores_the_answer_and_tells_the_host_once_per_change() {
        install_window_transparency_changed(None);
        set_window_transparent(false);
        assert!(!window_transparent());
        set_window_transparent(true);
        assert!(window_transparent(), "stored with no host listening");
        set_window_transparent(false);
        install_window_transparency_changed(Some(count_transparency_change));
        set_window_transparent(true);
        set_window_transparent(true);
        set_window_transparent(false);
        assert_eq!(TRANSPARENCY_CHANGES.with(std::cell::Cell::get), 2, "once per change");
        install_window_transparency_changed(None);
    }

    /// What `window::is_supported(Fullscreen)` reads: whether a backend
    /// installed a setter.
    #[test]
    fn has_fullscreen_setter_follows_what_the_backend_installed() {
        install_fullscreen_setter(None);
        assert!(!has_fullscreen_setter());
        install_fullscreen_setter(Some(Rc::new(|_| {})));
        assert!(has_fullscreen_setter());
        install_fullscreen_setter(None);
    }

    /// An SDK's native callback reaches the backend's flush through the
    /// seam, and does nothing before a backend has installed one.
    #[test]
    fn request_flush_runs_the_installed_flush_and_nothing_without_one() {
        install_flush_request(None);
        request_flush();
        assert_eq!(FLUSHES.with(std::cell::Cell::get), 0, "no backend, no flush");
        install_flush_request(Some(count_flush));
        request_flush();
        request_flush();
        assert_eq!(FLUSHES.with(std::cell::Cell::get), 2, "each request reaches the backend");
        assert!(
            std::thread::spawn(|| {
                request_flush();
                FLUSHES.with(std::cell::Cell::get) == 0
            })
            .join()
            .unwrap(),
            "another thread has no backend to flush"
        );
        install_flush_request(None);
        request_flush();
        assert_eq!(FLUSHES.with(std::cell::Cell::get), 2, "removed");
    }

    /// The main window is per UI thread: installed, read back, cleared, and
    /// never seen from another thread (a worker must not touch a window).
    #[test]
    fn the_main_window_is_installed_read_and_cleared_on_its_own_thread() {
        install_main_window(None);
        assert_eq!(main_window(), None, "no host has made a window");
        let win = NativeWindow::Win32(0x1234);
        install_main_window(Some(win));
        assert_eq!(main_window(), Some(win));
        assert!(
            std::thread::spawn(|| main_window().is_none()).join().unwrap(),
            "another thread sees no window"
        );
        install_main_window(None);
        assert_eq!(main_window(), None, "cleared before the window is released");
    }
}
