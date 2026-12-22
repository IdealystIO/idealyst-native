//! App-environment and mount-lifecycle capabilities.

use std::rc::Rc;

use runtime_shared::primitives;
use runtime_shared::{Color, ColorScheme, PageMetadata, Platform, Tokenized};
use runtime_scene::Host;

/// What a host's output IS — the one fact a payload SDK needs, at
/// registration time, to pick which of its handlers a host can support.
///
/// Read through [`AppEnvOps::OUTPUT`]. It is an associated const, not a
/// method, because registration happens before any backend instance
/// exists: an SDK's `register<H>(registry)` only has the TYPE `H`. A
/// const branch also folds away, so the choice costs nothing at mount.
///
/// It lets one generic `register` serve every host — the app's single
/// `register_scene_extensions<H: AllCaps>` hook runs on web, native, GPU,
/// SSR/SSG and the dev recorder alike — without the SDK depending on any
/// backend crate to tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostOutput {
    /// Interactive UI on this device: the web DOM, UIKit, AppKit, GTK,
    /// Win32, Android views, the wgpu renderer, the terminal.
    Live,
    /// Markup rendered once and served (`backend-ssr`, which a web bundle
    /// hydrates later; `backend-email`). Nothing runs after the render: no
    /// GPU, no native view, no event. An SDK registers the handler that
    /// emits the element a hydrating client adopts (canvas: a bare
    /// `<canvas>`), and never probes for hardware.
    Document,
    /// Commands recorded here and replayed on a remote client (the
    /// runtime-server dev recorder). The device mounts the real native
    /// view, so a payload either lowers to built-in primitives or crosses
    /// the wire as an external.
    Recorded,
}

/// Mount-time app environment: platform identity, appearance, the
/// self-contained closures `mount(...)` stashes in thread-locals
/// (`open_url` / `open_url_in_place` / `set_fullscreen`), and app-level chrome (page metadata,
/// host-surface background, scrollbar theme, app keyboard sink).
///
/// `set_app_background` / `set_scrollbar_theme` / `set_page_metadata` are
/// app-level drains of the theme and page-metadata channels;
/// `set_keyboard_sink` is driven by
/// `runtime_shared::key_input` through the host wired in
/// `install_env_services`.
pub trait AppEnvOps: Host {
    /// What this host's output is. See [`HostOutput`]; every interactive
    /// backend keeps the `Live` default.
    const OUTPUT: HostOutput = HostOutput::Live;

    /// The platform's current color scheme (default theme selection), read
    /// at mount. A backend that can observe the OS follows it live too, by
    /// calling `runtime_shared::backend::report_color_scheme` from its
    /// platform callback and then flushing.
    fn color_scheme(&self) -> ColorScheme {
        ColorScheme::Auto
    }

    /// Host platform identity. `Custom("")` = no identity declared.
    fn platform(&self) -> Platform {
        Platform::Custom("")
    }

    /// Self-contained external-URL opener, or `None` when the backend
    /// has no external-open capability.
    fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        None
    }

    /// Self-contained opener for `open_url_in_place`: replace the app with
    /// the URL in its own window (web: `location.assign`). `None` — every
    /// backend with no tab to replace — makes `open_url_in_place` use
    /// [`url_opener`](Self::url_opener).
    fn url_in_place_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        None
    }

    /// Self-contained full-screen/immersive toggle, or `None` when the
    /// backend has no full-screen concept.
    fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
        None
    }

    /// Show page-level metadata (title / description / OG / canonical):
    /// the merge of what the screens on show declared. Called whenever
    /// that merge changes, including on navigation after the first build
    /// (`runtime_shared::page_meta`). An unset field means "the document's
    /// own value".
    #[allow(unused_variables)]
    fn set_page_metadata(&mut self, meta: &PageMetadata) {
        // default: no-op
    }

    /// Theme the host surface behind the rendered tree.
    #[allow(unused_variables)]
    fn set_app_background(&mut self, color: &Tokenized<Color>) {
        // default: no-op
    }

    /// Theme the platform scrollbar where the backend can.
    #[allow(unused_variables)]
    fn set_scrollbar_theme(&mut self, thumb: &Tokenized<Color>, track: &Tokenized<Color>) {
        // default: no-op
    }

    /// Install (or remove, with `None`) the app-level keyboard sink.
    ///
    /// While a sink is installed the backend delivers EVERY key down and
    /// key up the app receives — regardless of focus, including keys typed
    /// into a focused text input where the platform routes them app-wide
    /// (web + desktop; on iOS/Android a focused field owns its keys, and the
    /// backend reports `focus_lost` when it takes them) — as
    /// [`AppKeyEvent`]s through
    /// [`KeyboardSink::key`], honoring a returned `PreventDefault` where the
    /// platform allows; and calls [`KeyboardSink::focus_lost`] when the
    /// app/window stops receiving keys (the platform won't deliver releases
    /// for keys held at that moment). Fill `code` with the physical key in
    /// Web `KeyboardEvent.code` vocabulary and `repeat` where the platform
    /// reports it — the dispatcher normalizes repeats either way.
    ///
    /// Installed by `runtime_shared::key_input` only while at least one
    /// listener is live, so a backend may take focus or install monitors
    /// here without affecting apps that never listen.
    ///
    /// [`AppKeyEvent`]: primitives::key::AppKeyEvent
    /// [`KeyboardSink::key`]: primitives::key::KeyboardSink::key
    /// [`KeyboardSink::focus_lost`]: primitives::key::KeyboardSink::focus_lost
    #[allow(unused_variables)]
    fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
        // default: no-op
    }

    /// Install (or remove, with `None`) the app-level pointer sink
    /// (`runtime_shared::pointer_input`).
    ///
    /// While installed, deliver every mouse / trackpad / pen button down
    /// and up, movement and wheel anywhere in the app (NOT finger touches)
    /// through [`PointerSink::event`], in logical pixels relative to the
    /// app root. While the pointer is locked, `dx`/`dy` carry the motion
    /// (raw / unaccelerated where the platform offers it) and the position
    /// stays put. Honor `PreventDefault`: suppress focus change / text
    /// selection on a down, the context menu on a secondary down
    /// (including the platform's separate context-menu event that follows
    /// it), page scroll on a wheel. Call
    /// [`PointerSink::lock_changed`] whenever the lock is granted or lost
    /// — including losses the app didn't request — and
    /// [`PointerSink::focus_lost`] when the window stops receiving input.
    ///
    /// Never hold a backend borrow while calling the sink.
    ///
    /// [`PointerSink::event`]: runtime_shared::pointer_input::PointerSink::event
    /// [`PointerSink::lock_changed`]: runtime_shared::pointer_input::PointerSink::lock_changed
    /// [`PointerSink::focus_lost`]: runtime_shared::pointer_input::PointerSink::focus_lost
    #[allow(unused_variables)]
    fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        // default: no-op
    }

    /// Lock (`true`) or release the pointer: hide the cursor, keep it from
    /// moving or leaving the window, and report only movement amounts.
    /// Report the result (possibly asynchronous, possibly refused) through
    /// the installed sink's `lock_changed`. Default: unsupported — never
    /// reports a lock.
    #[allow(unused_variables)]
    fn set_pointer_lock(&mut self, locked: bool) {
        // default: no-op
    }

    /// Hide (`true`) or show the cursor while it is over the app.
    #[allow(unused_variables)]
    fn set_cursor_hidden(&mut self, hidden: bool) {
        // default: no-op
    }

    /// Start (`true`) or stop (`false`) routing the platform's system Back
    /// to `runtime_shared::system_back::dispatch`. Driven by
    /// `runtime_shared::system_back` through the host wired in
    /// `install_env_services`: `true` exactly while an app back handler
    /// (`on_back`) is registered.
    ///
    /// While on, a Back that no native navigator consumed calls
    /// `system_back::dispatch()` (then schedules the backend's flush); when
    /// it returns `false` the backend performs the platform's default (on
    /// Android: re-dispatch with its own callback off, so the Activity
    /// finishes or its task moves back). While off, the backend must not
    /// intercept Back at all. Default: no system Back on this platform —
    /// a no-op, and handlers simply never run.
    #[allow(unused_variables)]
    fn set_system_back_wanted(&mut self, wanted: bool) {
        // default: no-op
    }
}

/// Build/flush lifecycle: the end-of-build commit, layout scheduling,
/// and the hydration / lazy-chunk policy flags the structural handlers
/// consult (`schedule_layout_pass` after navigation, `is_hydrating`,
/// `renders_lazy_chunks` in the lazy handler).
pub trait LifecycleOps: Host {
    /// Commit the build: the framework hands over the root node once
    /// the tree is fully constructed.
    fn finish(&mut self, root: Self::Node);

    /// Drive a fresh layout pass synchronously (runtime-server shells).
    fn run_layout(&mut self) {}

    /// Schedule a coalesced layout pass for the next main-loop turn.
    /// No `self` — the navigator handlers call `H::schedule_layout_pass()`
    /// from their driver effect, which holds no backend reference.
    fn schedule_layout_pass() {}

    /// Run `f` once, after the next layout pass has applied its frames.
    /// The navigators call it right after [`Self::schedule_layout_pass`] to
    /// write a restored scroll offset a second time: a scroller clamps an
    /// offset to the content it has when written, and until the pass lays
    /// the incoming screen out that is still the outgoing screen's.
    ///
    /// Default: a microtask, right for a backend whose layout is current
    /// by then (web lays out synchronously when asked). A backend whose
    /// pass runs later must override it, `runtime_shared::after_layout`
    /// holding the work until the pass calls `after_layout::run_queued`.
    fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
        runtime_shared::schedule_microtask(f);
    }

    /// Whether the backend is mid SSR-hydration adoption.
    fn is_hydrating(&self) -> bool {
        false
    }

    /// Whether a `lazy` boundary should resolve its chunk (`true`) or
    /// stop at the placeholder (SSR returns `false`).
    fn renders_lazy_chunks(&self) -> bool {
        true
    }

    /// Stamp a navigator outlet with the structural hydration marker
    /// (`runtime_shared::primitives::navigator::NAV_OUTLET_HYDRATION_ATTR`
    /// = the navigator's base path). SSR implements this so the emitted
    /// document lets a hydrating client locate the outlet — and thereby
    /// the server-rendered position of the initial screen. Default no-op:
    /// live backends have nothing to annotate.
    ///
    /// Called by the navigator handlers right after the author-layout
    /// build captures the outlet node.
    fn annotate_nav_outlet(&mut self, _outlet: &Self::Node, _base: &str) {}

    /// HYDRATION, step 1 of 3: called before the author layout builds.
    /// The navigator handlers build the layout FIRST and the initial
    /// screen after it, inside the outlet's context (so a screen sees
    /// what the layout's components `provide`). The server document
    /// nests the screen inside the outlet, and adoption walks in
    /// `create_*` order, so the layout build would otherwise descend
    /// into the outlet's server children and try to adopt the screen's
    /// nodes as whatever the layout creates next. A hydrating backend
    /// implements this to find the outlet under `root`
    /// (`[NAV_OUTLET_HYDRATION_ATTR = base]`) and mark it, so the layout
    /// adopts the outlet node itself and skips past its subtree. Default
    /// no-op (non-hydrating backends, and any backend outside its
    /// adoption pass).
    fn hydrate_nav_outlet_reserve(&mut self, _root: &Self::Node, _base: &str) {}

    /// HYDRATION, step 2 of 3: called after the layout, around the initial
    /// screen's build. A hydrating backend saves the adoption cursor and
    /// moves it to the server-rendered screen position, the first element
    /// child of the outlet [`Self::hydrate_nav_outlet_reserve`] marked.
    /// Default no-op.
    ///
    /// Must be paired with [`Self::hydrate_nav_screen_end`]; calls nest
    /// (a navigator mounted inside a screen brackets its own pair).
    fn hydrate_nav_screen_begin(&mut self, _root: &Self::Node, _base: &str) {}

    /// HYDRATION, step 3 of 3: restore the adoption cursor saved by the
    /// matching [`Self::hydrate_nav_screen_begin`], so whatever mounts
    /// after the navigator adopts from where it actually sits. Default
    /// no-op.
    fn hydrate_nav_screen_end(&mut self) {}
}
