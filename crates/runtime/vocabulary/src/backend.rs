//! # The backend-author surface
//!
//! One import root for writing a backend — in-tree or out-of-tree. It
//! gathers the three layers a backend spans:
//!
//! - **structure** — [`Host`] and the [`Registry`] / [`MountCx`] mount
//!   path (from `runtime-scene`),
//! - **capabilities** — the [`caps`] traits and the [`BuiltinSet`] lever
//!   (this crate),
//! - **substrate** — the boot-time installs (re-exported from
//!   [`runtime_shared::backend`], which documents the required order).
//!
//! A backend crate needs no other framework import. In particular it must
//! **not** depend on `runtime-core`: that root is the *author* surface and
//! its `glue` re-export deliberately shadows several substrate names with
//! authoring wrappers.
//!
//! ## Minimum viable backend
//!
//! 1. [`Host`] — `type Node` plus the seven structural ops. Answer
//!    `supports_splice` honestly; `false` is always correct.
//! 2. [`caps::ViewOps`], [`caps::TextOps`], [`caps::StyleOps`], and
//!    [`caps::LifecycleOps::finish`] — enough for a real tree. Every other
//!    cap trait is `impl Trait for MyBackend {}`, since all their methods
//!    have defaults.
//! 3. A boot entry generic over [`BuiltinSet`] — see [`install_env_services`]
//!    and `runtime_shared::backend`'s boot-order docs.
//! 4. The flush driver. Skipping it is the one failure that compiles,
//!    mounts, and then silently never commits an author write.
//!
//! `crates/backend/terminal/src/newcore.rs` is the smallest complete
//! in-tree worked example; `docs/backend.md` is the long-form contract.

use std::cell::RefCell;
use std::rc::Rc;

// --- structure -------------------------------------------------------------
pub use runtime_scene::{realize, Element, Host, MountCx, Realized, Registry};

/// The reactive kernel a boot entry owns. Realize inside `world.enter(…)`
/// so free `signal()` / `effect()` calls in the root build resolve, and
/// keep the `World` alive for as long as the `Realized` — its field order
/// is its drop order, and the tree must unmount before the slots it reads.
pub use runtime_world::World;

// --- capabilities ----------------------------------------------------------
pub use crate::caps;
pub use crate::caps::AllCaps;
pub use crate::handlers::{register_builtins_with, AllBuiltins, BuiltinSet};
/// One builtin primitive's handler each, bounded by only the capabilities
/// that primitive uses — so a backend still being written registers what
/// it can draw (`register_view` + `register_text` need `ViewOps`,
/// `TextOps`, `InputOps`, `SafeAreaOps`, `IntrospectionOps` and the style
/// services) before it implements every trait `register_builtins_with`
/// asks for.
pub use crate::handlers::{
    register_activity_indicator, register_button, register_icon, register_image, register_link,
    register_pressable, register_scroll_view, register_slider, register_text, register_text_area,
    register_text_area_with_focus, register_text_input, register_toggle, register_view,
};

// --- substrate -------------------------------------------------------------
pub use runtime_shared::backend::*;

/// The substrate crate itself, so a backend needs exactly ONE framework
/// dependency (`runtime-vocabulary`) to reach every value type in the
/// capability signatures — `StyleRules`, `AccessibilityProps`, `Action`,
/// `IconData`, `primitives::*`, `animation::AnimProp`, and the rest. A
/// backend that would rather name `runtime-shared` directly can; it is a
/// public crate and the paths are identical.
pub use runtime_shared;

/// Wire the booting backend's environment capabilities into the ambient
/// thread-locals that author code reads.
///
/// The author-facing free functions `platform()`, `color_scheme()`,
/// `open_url()`, `open_url_in_place()`, `set_fullscreen()` and
/// `announce()` — plus the app-level
/// keyboard listeners (`on_key`, `key_state`), pointer listeners and
/// system-Back handlers (`on_back`) are usable from any
/// component body, effect, or event handler without a backend reference.
/// They read thread-local slots, and this is what fills those slots from
/// the backend's own [`caps::AppEnvOps`] / [`caps::A11yOps`] impls.
///
/// **Call it from every boot entry, before the root build.** A component
/// body may read `platform()` while constructing, so seeding it after the
/// build is too late. Nothing else calls it: there is no central `mount()`
/// to hang it on — the backend's boot entry *is* the mount path.
///
/// A backend that leaves a capability at its trait default (`url_opener`
/// → `None`, etc.) gets the documented no-op behavior for that one
/// service; the others still work.
///
/// ## Why it is unconditional
///
/// This anchors the backend's `url_opener` / `url_in_place_opener` /
/// `fullscreen_setter` closures
/// and the AX announce path in every bundle, including one that never
/// calls them — the linker cannot prove an author never reaches
/// `open_url()`, because the install is what makes it reachable.
///
/// It is deliberately NOT routed through a `BuiltinSet` gate the way
/// `nav_services` is. A `BuiltinSet` selects *primitive families*, and
/// these reads are not tied to a primitive: `open_url()` is callable
/// from an app whose whole vocabulary is `view` + `text`. Gating them
/// would re-introduce exactly the silent no-op this seam exists to fix,
/// for the apps least likely to notice.
///
/// Measured cost on a release wasm build of `benchmark/idealyst-native`
/// (raw `cargo build --release --target wasm32-unknown-unknown`, before
/// the CLI's wasm-opt/wasm-split passes, which shrink it further):
/// 1,736,430 → 1,740,405 bytes, **+3,975 (+0.23%)**. That is the price of
/// four author APIs that were no-ops on every backend.
///
/// ## Why the announcer is different
///
/// `url_opener` / `url_in_place_opener` / `fullscreen_setter` hand back
/// self-contained closures —
/// opening a URL is a stateless platform call on every backend, so the
/// closure captures platform handles, never the view tree.
/// `A11yOps::announce_for_accessibility` takes `&mut self`, so the
/// announcer has to hold the backend. It is captured **weakly**: the
/// thread-local outlives the app (it is never cleared on teardown), so a
/// strong `Rc` would pin the backend and its entire view tree for the
/// life of the thread. After teardown the upgrade fails and `announce()`
/// degrades to the same no-op as an AX-less backend.
pub fn install_env_services<H>(backend: &Rc<RefCell<H>>)
where
    H: caps::AppEnvOps + caps::A11yOps + caps::TextOps + 'static,
{
    {
        let b = backend.borrow();
        runtime_shared::host::install_current_platform(caps::AppEnvOps::platform(&*b));
        runtime_shared::host::install_current_color_scheme(caps::AppEnvOps::color_scheme(&*b));
        runtime_shared::host::install_url_opener(caps::AppEnvOps::url_opener(&*b));
        runtime_shared::host::install_url_in_place_opener(caps::AppEnvOps::url_in_place_opener(&*b));
        runtime_shared::host::install_fullscreen_setter(caps::AppEnvOps::fullscreen_setter(&*b));
    }

    // Page metadata (title, description, Open Graph): every change to what
    // the screens on show declare reaches the backend, so moving between
    // screens after load updates the document too. Same weak /
    // `try_borrow_mut` shape as the keyboard host below: a busy backend
    // retries on the next microtask.
    let weak_meta = Rc::downgrade(backend);
    runtime_shared::page_meta::install_page_metadata_host(Some(Rc::new(
        move |meta: &runtime_shared::PageMetadata| {
            let Some(backend) = weak_meta.upgrade() else {
                return true;
            };
            let Ok(mut b) = backend.try_borrow_mut() else {
                return false;
            };
            caps::AppEnvOps::set_page_metadata(&mut *b, meta);
            true
        },
    )));

    // App-level keyboard: `runtime_shared::key_input` installs/removes the
    // backend's key source through this as listeners come and go. Weak for
    // the same reason as the announcer below. `try_borrow_mut`, not
    // `borrow_mut`: a listener can be added or dropped from inside a key
    // event the backend is dispatching while it holds its own borrow (the
    // terminal backend dispatches from `&mut self`); reporting "busy" makes
    // the dispatcher retry on the next microtask instead of panicking.
    // A dead backend reports success — there is nothing left to install on.
    let weak_kb = Rc::downgrade(backend);
    runtime_shared::key_input::install_keyboard_host(Some(Rc::new(
        move |sink: Option<runtime_shared::primitives::key::KeyboardSink>| {
            let Some(backend) = weak_kb.upgrade() else {
                return true;
            };
            let Ok(mut b) = backend.try_borrow_mut() else {
                return false;
            };
            caps::AppEnvOps::set_keyboard_sink(&mut *b, sink);
            true
        },
    )));

    // App-level pointer: same shape as the keyboard host above (weak,
    // `try_borrow_mut` → "busy" → microtask retry). A lock request arrives
    // here synchronously from the author's event handler, which on web is
    // what makes `requestPointerLock` count as user-initiated.
    let weak_ptr = Rc::downgrade(backend);
    runtime_shared::pointer_input::install_pointer_host(Some(Rc::new(
        move |cmd: runtime_shared::pointer_input::PointerHostCommand| {
            use runtime_shared::pointer_input::PointerHostCommand as C;
            let Some(backend) = weak_ptr.upgrade() else {
                return true;
            };
            let Ok(mut b) = backend.try_borrow_mut() else {
                return false;
            };
            match cmd {
                C::Sink(sink) => caps::AppEnvOps::set_pointer_sink(&mut *b, sink),
                C::Lock(locked) => caps::AppEnvOps::set_pointer_lock(&mut *b, locked),
                C::HideCursor(hidden) => caps::AppEnvOps::set_cursor_hidden(&mut *b, hidden),
            }
            true
        },
    )));

    // System Back (`on_back`): same weak / `try_borrow_mut` shape. The
    // backend is told only whether a handler is registered; the Back itself
    // arrives from the backend's platform callback, never through here.
    let weak_back = Rc::downgrade(backend);
    runtime_shared::system_back::install_back_host(Some(Rc::new(move |wanted: bool| {
        let Some(backend) = weak_back.upgrade() else {
            return true;
        };
        let Ok(mut b) = backend.try_borrow_mut() else {
            return false;
        };
        caps::AppEnvOps::set_system_back_wanted(&mut *b, wanted);
        true
    })));

    // Font metrics (`font_metrics(spec)`): the backend measures through
    // `TextOps::font_metrics`. Weak, `try_borrow`: a spec asked for while
    // the backend is mutably borrowed (an author build running inside a
    // backend dispatch) reports "busy" and is asked again on the next
    // microtask. A dead backend has no answer.
    let weak_fm = Rc::downgrade(backend);
    runtime_shared::font_metrics::install_font_metrics_host(Some(Rc::new(
        move |spec: &runtime_shared::FontSpec| {
            let Some(backend) = weak_fm.upgrade() else {
                return Some(None);
            };
            let Ok(b) = backend.try_borrow() else {
                return None;
            };
            // Text draws at its designed size scaled by the OS text size
            // and the app's scaling (the vocabulary scales each style
            // before the backend sees it), so the backend measures at that
            // size too.
            let mut scaled = spec.clone();
            scaled.size = crate::text_scaling::scaled_size_now(spec.size);
            Some(caps::TextOps::font_metrics(&*b, &scaled))
        },
    )));
    runtime_shared::text_scale::observe_text_scale(|_| runtime_shared::font_metrics::fonts_changed());

    // Weak, and re-entrancy-safe: the borrow is confined to the forward
    // call. An announcer that re-entered framework code while we held a
    // borrow would trip a RefCell double-borrow on the backend — the same
    // reason `announce()` itself clones the Rc out before invoking.
    let weak = Rc::downgrade(backend);
    runtime_shared::host::install_announcer(Some(Rc::new(
        move |msg: &str, priority: runtime_shared::accessibility::LiveRegionPriority| {
            if let Some(backend) = weak.upgrade() {
                caps::A11yOps::announce_for_accessibility(&mut *backend.borrow_mut(), msg, priority);
            }
        },
    )));
}
