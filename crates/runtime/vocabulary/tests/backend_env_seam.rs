//! The boot seam must wire a backend's environment capabilities into the
//! ambient thread-locals author code reads.
//!
//! ## The regression
//!
//! Five author-facing free functions — `platform()`, `color_scheme()`,
//! `open_url()`, `set_fullscreen()`, `announce()` — read thread-local
//! slots rather than taking a backend reference, so they work from any
//! component body, effect, or event handler — so something must fill
//! those slots from the backend at boot. With no code path forwarding
//! them, every backend still implemented `AppEnvOps::{platform,
//! color_scheme, url_opener, fullscreen_setter}` and
//! `A11yOps::announce_for_accessibility`, but nothing reached the slots
//! (and with the installers `#[doc(hidden)]`, a backend author had no
//! sanctioned way to call them).
//!
//! Net effect on EVERY backend: `platform()` returned `Custom("")`,
//! `color_scheme()` returned `Auto`, and `open_url()` /
//! `set_fullscreen()` / `announce()` were silent no-ops that logged at
//! debug level. It type-checked, mounted, and rendered — the failure was
//! only visible to an author who called one of the five and got nothing.
//!
//! `runtime_vocabulary::backend::install_env_services` is that seam, and
//! this file pins it. The companion source-scan in
//! `boot_seam_surface.rs` pins that every backend boot entry calls it —
//! a property no unit test can observe, since it is about code that does
//! not run rather than code that runs wrong.
//!
//! ## Second job: proving the public surface is sufficient
//!
//! `EnvBackend` below is written against `runtime_vocabulary::backend`
//! and nothing else — no `runtime-core`, no `#[doc(hidden)]` path, no
//! crate-internal helper. If a future refactor moves something a backend
//! author needs behind a private door, this file stops compiling.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_vocabulary::backend::{self, caps, Host};

// ---------------------------------------------------------------------------
// Fixture: the smallest backend that declares every environment capability.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct EnvBackend {
    opened: Rc<RefCell<Vec<String>>>,
    fullscreen: Rc<RefCell<Vec<bool>>>,
    announced: Rc<RefCell<Vec<String>>>,
    /// Flipped in `Drop` so the weak-capture test can prove the backend
    /// actually died rather than being pinned by the announcer slot.
    dropped: Option<Rc<RefCell<bool>>>,
}

impl Drop for EnvBackend {
    fn drop(&mut self) {
        if let Some(flag) = &self.dropped {
            *flag.borrow_mut() = true;
        }
    }
}

impl Host for EnvBackend {
    type Node = ();
    fn insert(&mut self, _parent: &mut (), _child: ()) {}
    fn insert_at(&mut self, _parent: &mut (), _child: (), _index: usize) {}
    fn remove_child(&mut self, _parent: &(), _child: &()) {}
    fn clear_children(&mut self, _node: &()) {}
    fn create_anchor(&mut self) {}
    fn supports_splice(&self) -> bool {
        false
    }
}

impl caps::AppEnvOps for EnvBackend {
    fn platform(&self) -> backend::Platform {
        backend::Platform::Custom("EnvTest")
    }

    fn color_scheme(&self) -> backend::ColorScheme {
        backend::ColorScheme::Dark
    }

    fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        let sink = self.opened.clone();
        Some(Rc::new(move |url: &str| sink.borrow_mut().push(url.to_string())))
    }

    fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
        let sink = self.fullscreen.clone();
        Some(Rc::new(move |on: bool| sink.borrow_mut().push(on)))
    }
}

impl caps::TextOps for EnvBackend {
    fn create_text(&mut self, _content: &str, _a11y: &runtime_shared::accessibility::AccessibilityProps) {}
    fn update_text(&mut self, _node: &(), _content: &str) {}

    /// A fixed face: every spec's advance is 0.6 em.
    fn font_metrics(&self, spec: &backend::FontSpec) -> Option<backend::FontMetrics> {
        Some(backend::FontMetrics::new(spec.size * 0.6, spec.size * 1.2, spec.size, spec.size / 4.0, true, "EnvMono"))
    }
}

impl caps::A11yOps for EnvBackend {
    fn announce_for_accessibility(&mut self, msg: &str, _priority: backend::LiveRegionPriority) {
        self.announced.borrow_mut().push(msg.to_string());
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// The regression, end to end: all five ambient reads are dead before the
/// seam runs and live after it.
///
/// The "before" half is the part that actually failed — it is the state
/// every shipped backend was permanently stuck in. It is assertable here
/// because the harness gives each test its own thread, and these slots
/// are thread-locals that start empty.
#[test]
fn install_env_services_seeds_every_ambient_author_read() {
    let backend = Rc::new(RefCell::new(EnvBackend::default()));
    let opened = backend.borrow().opened.clone();
    let fullscreen = backend.borrow().fullscreen.clone();
    let announced = backend.borrow().announced.clone();

    // --- before: the shipped behavior this change fixes ---------------
    assert_eq!(
        runtime_shared::platform(),
        backend::Platform::Custom(""),
        "precondition: no platform installed on a fresh thread"
    );
    assert_eq!(runtime_shared::color_scheme(), backend::ColorScheme::Auto);
    runtime_shared::open_url("https://example.com/before");
    runtime_shared::set_fullscreen(true);
    runtime_shared::announce("before", backend::LiveRegionPriority::Polite);
    assert!(
        opened.borrow().is_empty() && fullscreen.borrow().is_empty() && announced.borrow().is_empty(),
        "precondition: the three routed services are no-ops until the seam runs"
    );

    // --- the seam -----------------------------------------------------
    runtime_vocabulary::backend::install_env_services(&backend);

    // --- after: every read reaches the backend ------------------------
    assert_eq!(
        runtime_shared::platform(),
        backend::Platform::Custom("EnvTest"),
        "platform() must report the booting backend's AppEnvOps::platform"
    );
    assert_eq!(
        runtime_shared::color_scheme(),
        backend::ColorScheme::Dark,
        "color_scheme() must report AppEnvOps::color_scheme"
    );

    runtime_shared::open_url("https://example.com/after");
    assert_eq!(
        opened.borrow().as_slice(),
        ["https://example.com/after"],
        "open_url() must route to AppEnvOps::url_opener"
    );

    runtime_shared::set_fullscreen(true);
    runtime_shared::set_fullscreen(false);
    assert_eq!(
        fullscreen.borrow().as_slice(),
        [true, false],
        "set_fullscreen() must route to AppEnvOps::fullscreen_setter"
    );

    runtime_shared::announce("saved", backend::LiveRegionPriority::Polite);
    assert_eq!(
        announced.borrow().as_slice(),
        ["saved"],
        "announce() must route to A11yOps::announce_for_accessibility"
    );
}

/// The announcer must hold the backend **weakly**.
///
/// It is the one env service that cannot be a self-contained closure —
/// `announce_for_accessibility` takes `&mut self`, so the closure has to
/// capture the backend handle. The `ANNOUNCER` thread-local is never
/// cleared on teardown, so a strong `Rc` there would pin the backend, its
/// `Node` graph, and every retained handle for the life of the thread.
/// On web that is the life of the page: a re-mount would leak an entire
/// prior view tree.
#[test]
fn announcer_captures_the_backend_weakly_and_degrades_after_teardown() {
    let dropped = Rc::new(RefCell::new(false));
    // Built field-by-field rather than with `..Default::default()`: the
    // functional-update form cannot move out of a `Drop` type.
    let mut b = EnvBackend::default();
    b.dropped = Some(dropped.clone());
    let backend = Rc::new(RefCell::new(b));

    runtime_vocabulary::backend::install_env_services(&backend);
    assert_eq!(
        Rc::strong_count(&backend),
        1,
        "the announcer must not add a strong reference to the backend"
    );

    // Teardown: the boot entry's handle goes away.
    drop(backend);
    assert!(
        *dropped.borrow(),
        "backend must actually drop — a strong capture in the ANNOUNCER \
         thread-local would pin it and its whole view tree"
    );

    // The stale slot degrades to the documented no-op rather than
    // panicking on a dangling upgrade.
    runtime_shared::announce("after teardown", backend::LiveRegionPriority::Assertive);
}

/// A backend that leaves a capability at its trait default gets the
/// documented no-op for that service and working behavior for the rest —
/// the seam must not require all-or-nothing.
#[test]
fn defaulted_capabilities_degrade_individually() {
    struct Bare;

    impl Host for Bare {
        type Node = ();
        fn insert(&mut self, _parent: &mut (), _child: ()) {}
        fn insert_at(&mut self, _parent: &mut (), _child: (), _index: usize) {}
        fn remove_child(&mut self, _parent: &(), _child: &()) {}
        fn clear_children(&mut self, _node: &()) {}
        fn create_anchor(&mut self) {}
        fn supports_splice(&self) -> bool {
            false
        }
    }

    // Everything defaulted except the platform identity.
    impl caps::AppEnvOps for Bare {
        fn platform(&self) -> backend::Platform {
            backend::Platform::Custom("Bare")
        }
    }
    impl caps::A11yOps for Bare {}
    impl caps::TextOps for Bare {
        fn create_text(&mut self, _content: &str, _a11y: &runtime_shared::accessibility::AccessibilityProps) {}
        fn update_text(&mut self, _node: &(), _content: &str) {}
    }

    let backend = Rc::new(RefCell::new(Bare));
    runtime_vocabulary::backend::install_env_services(&backend);

    assert_eq!(runtime_shared::platform(), backend::Platform::Custom("Bare"));
    // `url_opener`/`fullscreen_setter` defaulted to `None`; these must be
    // silent no-ops, not panics.
    runtime_shared::open_url("https://example.com");
    runtime_shared::set_fullscreen(true);
    runtime_shared::announce("x", backend::LiveRegionPriority::Polite);
}

/// `open_url_in_place()` rides the same seam: a backend that declares
/// `AppEnvOps::url_in_place_opener` (web) gets the in-place call there,
/// and one that leaves it at the default (every native backend) gets it
/// through its `url_opener`, exactly like `open_url()`.
#[test]
fn open_url_in_place_routes_to_the_in_place_opener_or_the_url_opener() {
    // Defaulted in-place opener: falls back to `url_opener`.
    let backend = Rc::new(RefCell::new(EnvBackend::default()));
    let opened = backend.borrow().opened.clone();
    runtime_vocabulary::backend::install_env_services(&backend);
    runtime_shared::open_url_in_place("https://checkout.example/native");
    assert_eq!(opened.borrow().as_slice(), ["https://checkout.example/native"]);

    // Declared in-place opener: `open_url_in_place` goes there,
    // `open_url` still goes to the new-tab opener.
    #[derive(Default)]
    struct InPlace {
        tab: Rc<RefCell<Vec<String>>>,
        replaced: Rc<RefCell<Vec<String>>>,
    }
    impl Host for InPlace {
        type Node = ();
        fn insert(&mut self, _parent: &mut (), _child: ()) {}
        fn insert_at(&mut self, _parent: &mut (), _child: (), _index: usize) {}
        fn remove_child(&mut self, _parent: &(), _child: &()) {}
        fn clear_children(&mut self, _node: &()) {}
        fn create_anchor(&mut self) {}
        fn supports_splice(&self) -> bool {
            false
        }
    }
    impl caps::AppEnvOps for InPlace {
        fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
            let sink = self.tab.clone();
            Some(Rc::new(move |url: &str| sink.borrow_mut().push(url.to_string())))
        }
        fn url_in_place_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
            let sink = self.replaced.clone();
            Some(Rc::new(move |url: &str| sink.borrow_mut().push(url.to_string())))
        }
    }
    impl caps::A11yOps for InPlace {}
    impl caps::TextOps for InPlace {
        fn create_text(&mut self, _content: &str, _a11y: &runtime_shared::accessibility::AccessibilityProps) {}
        fn update_text(&mut self, _node: &(), _content: &str) {}
    }

    let web = Rc::new(RefCell::new(InPlace::default()));
    let (tab, replaced) = (web.borrow().tab.clone(), web.borrow().replaced.clone());
    runtime_vocabulary::backend::install_env_services(&web);
    runtime_shared::open_url_in_place("https://checkout.example/web");
    runtime_shared::open_url("https://example.com/help");
    assert_eq!(replaced.borrow().as_slice(), ["https://checkout.example/web"]);
    assert_eq!(tab.borrow().as_slice(), ["https://example.com/help"]);
}

/// `font_metrics(spec)` reaches the backend's `TextOps::font_metrics`
/// through the seam. A spec asked for while the backend is mutably
/// borrowed (an author build inside a backend dispatch) reports busy and
/// is answered on the next microtask, not by a double-borrow panic.
#[test]
fn font_metrics_reach_text_ops_and_a_busy_backend_retries() {
    use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
    thread_local! {
        static QUEUE: RefCell<Vec<Box<dyn FnOnce()>>> = RefCell::new(Vec::new());
    }
    struct Inert;
    impl ScheduleHandle for Inert {
        fn cancel(&mut self) {}
    }
    /// Microtasks wait in a queue the test drains.
    struct Queue;
    impl Scheduler for Queue {
        fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
            QUEUE.with(|q| q.borrow_mut().push(f));
        }
        fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(Inert)
        }
        fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(Inert)
        }
        fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(Inert)
        }
    }
    install_scheduler(Box::new(Queue));

    let backend = Rc::new(RefCell::new(EnvBackend::default()));
    runtime_vocabulary::backend::install_env_services(&backend);
    let world = runtime_world::World::new();
    let spec = backend::FontSpec { family: runtime_shared::FontFamily::Monospace, size: 10.0, ..Default::default() };
    world.enter(|| {
        let m = runtime_vocabulary::glue::font_metrics(spec.clone());
        let got = m.peek().expect("answered at once");
        assert_eq!((got.advance, got.line_height, got.monospace), (6.0, 12.0, true));
        assert_eq!(got.resolved_family, "EnvMono");

        let busy = {
            let _held = backend.borrow_mut();
            runtime_vocabulary::glue::font_metrics(spec.clone())
        };
        assert_eq!(busy.peek(), None, "busy backend: no answer yet");
        let tasks: Vec<_> = QUEUE.with(|q| q.borrow_mut().drain(..).collect());
        assert!(!tasks.is_empty(), "a retry was scheduled");
        for t in tasks {
            t();
        }
        world.flush();
        assert_eq!(busy.peek().map(|m| m.advance), Some(6.0), "answered on the retry");
    });
}
