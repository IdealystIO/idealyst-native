//! A stack that presents some of its routes over the screen beneath
//! (`Presentation`, `docs/specs/4302-adaptive-presentation.md`).
//!
//! The app under test is a list whose rows open a detail. On a wide window
//! `ITEM` and `NOTE` are drawn by one presenter; `SETTINGS` is always
//! pushed. The layout is `view { "bar" outlet slot }` and a surface is
//! `view { "surface" outlet }`, so "where is this screen drawn" is the text
//! beside its outlet ([`Fx::place`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use host_mock::{pump, Harness, Node};
use runtime_scene::{keyed, realize, Element, Realized};
use runtime_shared::logging::{install_logger, LogLevel, Logger};
use runtime_shared::primitives::navigator::{
    screen_query, set_initial_path, NavCommand, QueryParams, Route, RouteParams, StackHeaderState,
};
use runtime_shared::{AppKeyEvent, Breakpoint, KeyOutcome, Platform, ViewportSize};
use runtime_vocabulary::builders::{
    link, navigator_outlet, overlay, scroll_view, stack_navigator, swap_navigator, text, text_input, view,
    StackNavigatorBuilder,
};
use runtime_vocabulary::handlers::nav_native_push::{
    clear_stack_presenter, install_stack_presenter, NativePushHandle, StackPresenter,
};
use runtime_vocabulary::handlers::nav_url_sync::{
    clear_url_sync_service, install_url_sync_service, CommittedKind, NavSyncRegistration, UrlSyncService,
};
use runtime_vocabulary::prims::{
    DefaultDetail, NavHandle, Presentation, Presented, Presenter, Screen, ScreenBehavior, ScreenNav, StackNav,
    StackRetention,
};
use runtime_vocabulary::viewport::viewport_ctx;
use runtime_world::{inject, on_scope_drop, signal, Signal};

const LIST: Route<()> = Route::new("list", "/");
const ITEM: Route<Id> = Route::new("item", "/items/:id");
const NOTE: Route<Id> = Route::new("note", "/notes/:id");
const SETTINGS: Route<()> = Route::new("settings", "/settings");

#[derive(Clone, PartialEq, Debug)]
struct Id(u32);

impl RouteParams for Id {
    fn to_path(&self, pattern: &str) -> String {
        pattern.replace(":id", &self.0.to_string())
    }
    fn from_segments(segs: &HashMap<String, String>) -> Option<Self> {
        segs.get("id").and_then(|s| s.parse().ok()).map(Id)
    }
}

/// What a screen tells the stack through its options.
#[derive(Clone, Default)]
struct Opts {
    title: &'static str,
    hidden: bool,
    locked: bool,
}

const WIDE: f32 = 1200.0;
const COMPACT: f32 = 400.0;

/// What the test's app did and holds.
#[derive(Clone, Default)]
struct App {
    /// `build x`, `drop x` for screens, `open`, `close` for surfaces.
    events: Rc<RefCell<Vec<String>>>,
    /// The `Presented` each surface got, in order of opening.
    surfaces: Rc<RefCell<Vec<Presented>>>,
    /// The `Presented` each item screen injected, by id.
    own: Rc<RefCell<HashMap<u32, Option<Presented>>>>,
    /// The counter each item screen holds, by id.
    counts: Rc<RefCell<HashMap<u32, Signal<u32>>>>,
    nav: Rc<RefCell<Option<StackNav>>>,
    locked: Rc<Cell<bool>>,
}

impl App {
    fn built(&self, name: impl std::fmt::Display) {
        self.events.borrow_mut().push(format!("build {name}"));
        let (events, name) = (self.events.clone(), name.to_string());
        on_scope_drop(move || events.borrow_mut().push(format!("drop {name}")));
    }

    fn take_events(&self) -> Vec<String> {
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn surface(&self) -> Presented {
        self.surfaces.borrow().last().cloned().expect("a surface opened")
    }

    /// Draws `view { name outlet }`.
    fn presenter(&self, name: &'static str) -> Presenter {
        let app = self.clone();
        Presenter::new(move |p: Presented| {
            app.surfaces.borrow_mut().push(p.clone());
            let (open, close) = (app.events.clone(), app.events.clone());
            open.borrow_mut().push(format!("open {name}"));
            on_scope_drop(move || close.borrow_mut().push(format!("close {name}")));
            view().child(text().content(name)).child(p.outlet()).build()
        })
    }

    fn stack(&self) -> StackNavigatorBuilder {
        let (list, item, note, settings) = (self.clone(), self.clone(), self.clone(), self.clone());
        stack_navigator(&LIST)
            .screen(LIST, move |_| {
                list.built("list");
                Screen::new(
                    view()
                        .child(text().content("list"))
                        .child(link().route(&ITEM, Id(1)).child(text().content("row 1")))
                        .child(link().route(&ITEM, Id(2)).child(text().content("row 2")))
                        .build(),
                )
                .with(Opts { title: "List", ..Opts::default() })
            })
            .screen(ITEM, move |Id(id)| {
                item.built(format!("item {id}"));
                item.own.borrow_mut().insert(id, inject::<Presented>());
                item.counts.borrow_mut().insert(id, signal(0));
                Screen::new(
                    view()
                        .child(text().content(format!("item {id}")))
                        .child(link().route(&NOTE, Id(id)).child(text().content("its note")))
                        .build(),
                )
                .with(Opts { title: "Item", hidden: id == 9, locked: item.locked.get() })
            })
            .screen(NOTE, move |Id(id)| {
                note.built(format!("note {id}"));
                view().child(text().content(format!("note {id}"))).build()
            })
            .screen(SETTINGS, move |_| {
                settings.built("settings");
                view().child(text().content("settings")).build()
            })
            .screen_behavior(|o| {
                let locked = o.downcast_ref::<Opts>().is_some_and(|o| o.locked);
                ScreenBehavior { back_enabled: !locked, ..ScreenBehavior::default() }
            })
            .screen_header(|o| {
                let o = o.downcast_ref::<Opts>().cloned().unwrap_or_default();
                StackHeaderState { title: o.title.into(), hidden: o.hidden, ..StackHeaderState::default() }
            })
    }

    /// `view { "bar" outlet slot }`, keeping the `StackNav`.
    fn layout(&self) -> impl Fn() -> Element + 'static {
        let slot = self.nav.clone();
        move || {
            let nav = inject::<StackNav>().expect("provided around the layout");
            let presented = (nav.presented)();
            *slot.borrow_mut() = Some(nav);
            view().child(text().content("bar")).child(navigator_outlet()).child(presented).build()
        }
    }
}

struct Fx {
    h: Harness,
    app: App,
    nav: NavHandle,
    realized: Realized<Node>,
}

fn mount(app: &App, width: f32, stack: StackNavigatorBuilder) -> Fx {
    pump::install_scheduler();
    runtime_shared::key_input::reset_for_tests();
    let h = Harness::new();
    // Every backend splices a keyed list's rows, which the slot is.
    h.shared.splice.set(true);
    let slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
    let fill = slot.clone();
    let realized = h.world.enter(|| {
        viewport_ctx().set(ViewportSize { width, height: 800.0 });
        h.world.flush();
        realize(&h.backend, &h.registry, stack.on_handle(move |n| *fill.borrow_mut() = Some(n)).build())
    });
    h.flush();
    let nav = slot.borrow_mut().take().expect("filled at mount");
    Fx { h, app: app.clone(), nav, realized }
}

/// The standard app: `ITEM` and `NOTE` presented together on a wide window.
fn wide_app(app: &App, retention: StackRetention) -> StackNavigatorBuilder {
    let presenter = app.presenter("surface");
    app.stack()
        .retention(retention)
        .present(ITEM, Presentation::adaptive(presenter.clone()))
        .present(NOTE, Presentation::adaptive(presenter))
        .layout(app.layout())
}

fn mounted(width: f32) -> Fx {
    let app = App::default();
    mount(&app, width, wide_app(&app, StackRetention::Retain))
}

impl Fx {
    fn resize(&self, width: f32) {
        self.h.world.enter(|| viewport_ctx().set(ViewportSize { width, height: 800.0 }));
        self.h.flush();
    }

    fn stack_nav(&self) -> StackNav {
        self.app.nav.borrow().clone().expect("the layout ran")
    }

    fn depth(&self) -> usize {
        self.stack_nav().depth.peek()
    }

    fn path(&self) -> String {
        self.stack_nav().active_path.peek()
    }

    /// The live text node showing `content`: the one built last.
    fn text(&self, content: &str) -> Node {
        let want = format!("text {content:?}");
        let kinds = self.h.shared.kinds.borrow();
        let found = kinds.iter().filter(|(_, k)| **k == want).map(|(n, _)| *n).max();
        found.unwrap_or_else(|| panic!("no text {content:?}"))
    }

    /// The box each of `node`'s ancestors is in, nearest first.
    fn ancestors(&self, node: Node) -> Vec<Node> {
        let mut out = Vec::new();
        let mut at = node;
        while let Some(parent) = self.h.shared.parent.borrow().get(&at).copied() {
            let holders = self.h.shared.children.borrow().values().filter(|c| c.contains(&at)).count();
            assert_eq!(holders, 1, "n{at} hangs in one place");
            out.push(parent);
            at = parent;
        }
        out
    }

    /// Where the screen showing `content` is drawn: the first text of the
    /// layout or the surface around its outlet. `None`: detached.
    fn place(&self, content: &str) -> Option<String> {
        self.ancestors(self.text(content)).iter().skip(1).find_map(|n| {
            let first = *self.h.children_of(*n).first()?;
            let kind = self.h.kind_of(first)?;
            Some(kind.strip_prefix("text \"")?.trim_end_matches('"').to_string())
        })
    }

    fn root(&self) -> Node {
        self.realized.collect_nodes()[0]
    }

    fn is_live(&self, content: &str) -> bool {
        self.ancestors(self.text(content)).last() == Some(&self.root())
    }

    fn click(&self, link_text: &str) {
        // Links register in mount order; find the one around the text.
        let node = self.text(link_text);
        let around = self.ancestors(node)[0];
        let kinds = self.h.shared.kinds.borrow();
        let nth = kinds.iter().filter(|(n, k)| k.starts_with("link") && **n < around).count();
        drop(kinds);
        (self.h.link_activation(nth))();
        self.h.flush();
    }

    fn back(&self) {
        self.nav.pop();
        self.h.flush();
    }
}

fn escape() -> KeyOutcome {
    runtime_shared::key_input::deliver(&AppKeyEvent::down("Escape", "Escape"))
}

/// One whole key press, long enough for the timer that ends a claim.
fn release_escape() {
    let _ = runtime_shared::key_input::deliver(&AppKeyEvent::up("Escape", "Escape"));
    pump::pump_timers();
}

// ===========================================================================
// Form (BR-1 to BR-6)
// ===========================================================================

/// T-1.
#[test]
fn a_wide_push_opens_a_surface_and_leaves_the_list_alone() {
    for retention in [StackRetention::Retain, StackRetention::Rebuild] {
        let app = App::default();
        let fx = mount(&app, WIDE, wide_app(&app, retention));
        let outlet = fx.ancestors(fx.text("list"))[1];
        app.take_events();
        fx.h.take_log();

        fx.nav.push(&ITEM, Id(1));
        fx.h.flush();
        assert_eq!(app.take_events(), ["build item 1", "open surface"], "{retention:?}");
        assert_eq!(fx.place("list").as_deref(), Some("bar"));
        assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
        assert!(fx.is_live("list") && fx.is_live("item 1"));

        // The same presenter: one surface, showing the last entry.
        fx.nav.push(&NOTE, Id(1));
        fx.h.flush();
        assert_eq!(app.surfaces.borrow().len(), 1, "one surface holds both");
        assert_eq!(app.surface().depth.peek(), 2);
        assert_eq!(fx.place("note 1").as_deref(), Some("surface"));
        assert!(!fx.is_live("item 1"), "covered in its surface");
        let dropped = app.take_events().contains(&"drop item 1".to_string());
        assert_eq!(dropped, retention == StackRetention::Rebuild, "only screens out of sight are disposed");

        fx.back();
        fx.back();
        assert!(!app.surface().open.is_alive(), "the surface unmounted");
        assert_eq!(fx.depth(), 1);
        let events = app.take_events();
        assert!(!events.iter().any(|e| e.contains("list")), "the list never rebuilt: {events:?}");
        let log = fx.h.take_log();
        assert!(!log.contains(&format!("clear_children n{outlet}")), "nor left its outlet: {log:?}");
    }
}

/// T-2: with and without a native presenter.
#[test]
fn a_compact_window_performs_a_plain_stacks_operations() {
    let run = |presents: bool, width: f32, native: bool| {
        let probe = native.then(Native::install);
        let app = App::default();
        let mut stack = app.stack().retention(StackRetention::Rebuild);
        if presents {
            let p = app.presenter("surface");
            stack = stack
                .present(ITEM, Presentation::adaptive(p.clone()))
                .present(NOTE, Presentation::adaptive(p));
        }
        let fx = mount(&app, width, stack);
        fx.nav.push(&ITEM, Id(1));
        fx.h.flush();
        fx.nav.push(&NOTE, Id(1));
        fx.h.flush();
        fx.back();
        fx.nav.replace(&ITEM, Id(2));
        fx.h.flush();
        fx.click("its note");
        fx.back();
        fx.nav.show(&ITEM, Id(3));
        fx.h.flush();
        fx.nav.reset(&LIST, ());
        fx.h.flush();
        clear_stack_presenter();
        (fx.h.take_log(), probe.map(|p| p.take()))
    };
    for native in [false, true] {
        assert_eq!(run(true, COMPACT, native), run(false, COMPACT, native), "native: {native}");
        assert_ne!(run(true, WIDE, native).0, run(false, WIDE, native).0, "and a wide one doesn't");
    }
}

/// BR-1, BR-4: the threshold is the route's, and another presenter opens
/// its own surface above.
#[test]
fn a_different_presenter_opens_a_second_surface() {
    let app = App::default();
    let stack = app
        .stack()
        .present(ITEM, Presentation::adaptive(app.presenter("lower")).wide_from(Breakpoint::Md))
        .present(NOTE, Presentation::over(app.presenter("upper")))
        .layout(app.layout());
    let fx = mount(&app, 800.0, stack);
    fx.nav.push(&ITEM, Id(1));
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    assert_eq!(fx.place("item 1").as_deref(), Some("lower"));
    assert_eq!(fx.place("note 1").as_deref(), Some("upper"));
    assert!(fx.is_live("list") && fx.is_live("item 1") && fx.is_live("note 1"));

    app.take_events();
    fx.back();
    assert_eq!(app.take_events(), ["drop note 1", "close upper"]);
    assert_eq!(fx.place("item 1").as_deref(), Some("lower"));
}

/// The same without the slot, where the navigator mounts them: closing the
/// upper surface leaves the lower one alone.
#[test]
fn stacked_surfaces_without_a_slot_close_one_at_a_time() {
    let app = App::default();
    let stack = app
        .stack()
        .present(ITEM, Presentation::over(app.presenter("lower")))
        .present(NOTE, Presentation::over(app.presenter("upper")));
    let fx = mount(&app, WIDE, stack);
    let push = |fx: &Fx| {
        fx.nav.push(&ITEM, Id(1));
        fx.nav.push(&NOTE, Id(1));
        fx.h.flush();
    };
    push(&fx);
    app.take_events();
    fx.nav.pop();
    fx.h.flush();
    assert_eq!(app.take_events(), ["drop note 1", "close upper"]);
    assert!(fx.is_live("item 1"));
    fx.nav.pop();
    fx.h.flush();
    assert_eq!(app.take_events(), ["drop item 1", "close lower"]);
    assert_eq!(fx.h.children_of(fx.root()).len(), 1, "only the layout is left");
}

/// Web draws the page a server would first, and presents in the first
/// frame, so hydration finds the markup it expects.
#[test]
fn on_web_a_surface_waits_for_the_first_frame() {
    /// Puts the platform back, also when an assertion fails.
    struct AsWeb;
    impl Drop for AsWeb {
        fn drop(&mut self) {
            runtime_shared::install_current_platform(Platform::Custom(""));
        }
    }
    let _as_web = AsWeb;
    runtime_shared::install_current_platform(Platform::Web);
    set_initial_path(Some("/items/1".to_string()));
    let fx = mounted(WIDE);
    assert_eq!(fx.place("item 1").as_deref(), Some("bar"), "a page at first");
    assert!(fx.app.surfaces.borrow().is_empty());

    pump::pump_frames();
    fx.h.flush();
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
    assert_eq!(fx.place("list").as_deref(), Some("bar"));
    assert!(!fx.app.surface().enter, "a page that was already there doesn't slide in");
    let events = fx.app.take_events();
    assert_eq!(events.iter().filter(|e| *e == "build item 1").count(), 1, "the same screen: {events:?}");
}

/// A link that starts the app on a wide window lands on the list with the
/// detail over it.
#[test]
fn a_cold_link_opens_presented_and_at_rest() {
    set_initial_path(Some("/items/1".to_string()));
    let fx = mounted(WIDE);
    assert_eq!(fx.place("list").as_deref(), Some("bar"));
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
    assert!(!fx.app.surface().enter);
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));
    fx.back();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"));
}

/// The root is a base whatever its route says (BR-2).
#[test]
fn the_root_is_never_presented() {
    let app = App::default();
    let stack = app.stack().present(LIST, Presentation::over(app.presenter("surface"))).layout(app.layout());
    let fx = mount(&app, WIDE, stack);
    assert_eq!(fx.place("list").as_deref(), Some("bar"));
    assert!(app.surfaces.borrow().is_empty());
}

/// T-10.
#[test]
fn a_push_from_a_surface_hides_it_and_popping_brings_it_back() {
    let fx = mounted(WIDE);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    let node = fx.text("item 1");
    fx.app.take_events();

    fx.nav.push(&SETTINGS, ());
    fx.h.flush();
    assert_eq!(fx.app.take_events(), ["build settings", "close surface"], "at once, and the item is kept");
    assert_eq!(fx.place("settings").as_deref(), Some("bar"));
    assert!(!fx.is_live("list") && !fx.is_live("item 1"));

    fx.back();
    assert_eq!(fx.app.take_events(), ["drop settings", "open surface"]);
    assert_eq!(fx.place("list").as_deref(), Some("bar"));
    assert_eq!((fx.text("item 1"), fx.place("item 1").as_deref()), (node, Some("surface")), "the same screen");
    assert!(!fx.app.surface().enter, "brought back by a pop, it opens at rest");
}

// ===========================================================================
// Crossing the threshold (BR-8, BR-9)
// ===========================================================================

#[derive(Default)]
struct CountingSync(RefCell<Vec<String>>);

struct SyncService(Rc<CountingSync>);

impl UrlSyncService for SyncService {
    fn register(&self, _reg: NavSyncRegistration) -> Option<u64> {
        Some(1)
    }
    fn before_command(&self, _id: u64, cmd: &NavCommand) -> bool {
        let name = match cmd {
            NavCommand::Push { .. } => "push",
            NavCommand::Pop => "pop",
            NavCommand::Replace { .. } => "replace",
            _ => "other",
        };
        self.0 .0.borrow_mut().push(name.into());
        false
    }
    fn after_commit(&self, _id: u64, _kind: CommittedKind) {
        self.0 .0.borrow_mut().push("commit".into());
    }
    fn deregister(&self, _id: u64) {}
}

/// T-3.
#[test]
fn crossing_moves_the_live_screen_both_ways() {
    let sync: Rc<CountingSync> = Rc::default();
    install_url_sync_service(Rc::new(SyncService(sync.clone())));
    for retention in [StackRetention::Retain, StackRetention::Rebuild] {
        let app = App::default();
        // The item screen also has a stack of its own.
        const INNER: Route<()> = Route::new("inner", "");
        const DEEP: Route<()> = Route::new("deep", "/deep");
        const HOST: Route<()> = Route::new("host", "/host");
        let inner: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let fill = inner.clone();
        let stack = wide_app(&app, retention)
            .screen(HOST, move |_| {
                let fill = fill.clone();
                view()
                    .child(text().content("host"))
                    .child(
                        stack_navigator(&INNER)
                            .screen(INNER, |_| text().content("inner").build())
                            .screen(DEEP, |_| text().content("deep").build())
                            .on_handle(move |n| *fill.borrow_mut() = Some(n))
                            .build(),
                    )
                    .build()
            })
            .present(HOST, Presentation::adaptive(app.presenter("host surface")));
        let fx = mount(&app, COMPACT, stack);
        fx.nav.push(&ITEM, Id(1));
        fx.nav.push(&HOST, ());
        fx.h.flush();
        inner.borrow().as_ref().expect("mounted").push(&DEEP, ());
        fx.h.flush();
        let count = |app: &App| app.counts.borrow()[&1].peek();
        // Under `Rebuild` the covered item is rebuilt when it shows again,
        // as on any stack.
        let kept = retention == StackRetention::Retain;
        let (host, deep) = (fx.text("host"), fx.text("deep"));
        assert_eq!(fx.place("host").as_deref(), Some("bar"), "pushed");
        app.take_events();
        sync.0.borrow_mut().clear();

        fx.resize(WIDE);
        assert_eq!(fx.place("list").as_deref(), Some("bar"));
        assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
        assert_eq!(fx.place("host").as_deref(), Some("host surface"));
        assert_eq!((fx.text("host"), fx.text("deep")), (host, deep), "moved, not rebuilt");
        assert!(fx.is_live("deep"), "with its own stack where it was");
        assert!(app.surfaces.borrow().iter().all(|s| !s.enter), "a crossing isn't animated");
        assert_eq!(!kept, app.events.borrow().contains(&"build item 1".to_string()));
        app.counts.borrow()[&1].set(8);
        fx.h.flush();

        fx.resize(COMPACT);
        assert_eq!(fx.place("host").as_deref(), Some("bar"));
        assert_eq!((fx.text("host"), fx.text("deep")), (host, deep));
        assert!(!fx.is_live("list"));
        fx.resize(WIDE);
        if kept {
            assert_eq!(count(&app), 8, "the item kept its state throughout");
        }
        assert_eq!(fx.depth(), 3);
        assert_eq!(fx.path(), "/host");
        assert_eq!(*sync.0.borrow(), Vec::<String>::new(), "the URL isn't touched");
        let released = fx.h.take_log().iter().filter(|op| op.starts_with("release_subtree")).count();
        assert!(kept || released > 0);
        assert!(!fx.h.shared.released.borrow().contains(&fx.ancestors(host)[0]), "a moved node is never released");
    }
    clear_url_sync_service();
}

/// The `Presented` a screen injects is the screen's own: it says whether a
/// surface holds the screen now, and goes on working after a crossing. A
/// screen that hides its header draws its own close button from it.
#[test]
fn a_screens_own_presented_follows_it_across_a_crossing() {
    let fx = mounted(WIDE);
    fx.nav.push(&ITEM, Id(9));
    fx.h.flush();
    let own = fx.app.own.borrow()[&9].clone().expect("a presented route's screen has one");
    assert!(own.open.peek() && own.header().hidden);
    assert_eq!((own.header().title.as_str(), own.depth.peek()), ("Item", 1));

    fx.resize(COMPACT);
    assert!(!own.open.peek(), "a pushed screen is in no surface");
    assert!(own.header().hidden, "its header is still its own");

    fx.resize(WIDE);
    assert!(own.open.peek());
    fx.nav.push(&NOTE, Id(9));
    fx.h.flush();
    assert_eq!(own.depth.peek(), 2, "of the surface it is in now");
    fx.back();
    (own.dismiss)();
    fx.h.flush();
    assert_eq!(fx.depth(), 1, "it closes the surface the screen moved to");

    // Pushed, it pops the screen.
    fx.resize(COMPACT);
    fx.nav.push(&ITEM, Id(9));
    fx.h.flush();
    let own = fx.app.own.borrow()[&9].clone().expect("built again");
    assert!(own.can_dismiss.peek());
    (own.dismiss)();
    fx.h.flush();
    assert_eq!(fx.depth(), 1);
}

/// A push reads as "play the enter", everything else as "at rest".
#[test]
fn only_a_forward_step_asks_for_an_enter_animation() {
    let fx = mounted(WIDE);
    let entered = |fx: &Fx| fx.app.surface().enter;
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert!(entered(&fx), "a push");
    fx.back();
    fx.nav.show(&ITEM, Id(1));
    fx.h.flush();
    assert!(entered(&fx), "a show");
    fx.back();
    fx.click("row 1");
    assert!(entered(&fx), "a link");
    fx.resize(COMPACT);
    fx.resize(WIDE);
    assert!(!entered(&fx), "a crossing");
}

// ===========================================================================
// Dismissal (BR-10 to BR-13)
// ===========================================================================

/// T-4.
#[test]
fn dismiss_pops_the_surface_and_back_pops_one() {
    let fx = mounted(WIDE);
    let open_two = || {
        fx.nav.push(&ITEM, Id(1));
        fx.nav.push(&NOTE, Id(1));
        fx.h.flush();
        assert_eq!(fx.depth(), 3);
    };
    open_two();
    (fx.app.surface().back)();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    // Twice before the flush, as a double press: it closes once.
    (fx.app.surface().dismiss)();
    (fx.app.surface().dismiss)();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"));

    // The last entry's back closes too.
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    (fx.app.surface().back)();
    fx.h.flush();
    assert_eq!(fx.depth(), 1);
}

/// T-4: a front screen that locks Back.
#[test]
fn a_locked_screen_keeps_its_surface() {
    let fx = mounted(WIDE);
    fx.app.locked.set(true);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    let surface = fx.app.surface();
    assert!(!surface.can_dismiss.peek());

    (surface.dismiss)();
    (surface.back)();
    fx.nav.show(&ITEM, Id(2));
    fx.h.flush();
    fx.click("row 2");
    assert_eq!(escape(), KeyOutcome::PreventDefault, "used, so nothing beneath closes instead");
    release_escape();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"), "nothing closed or replaced it");

    // Deeper in the surface an unlocked screen may close it.
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    assert!(surface.can_dismiss.peek());
    (surface.back)();
    fx.h.flush();
    assert!(!surface.can_dismiss.peek());

    fx.back();
    assert_eq!(fx.depth(), 1, "the app's own pop still works");
}

/// The arrow in a bar beside an open detail leaves the list and takes the
/// detail with it. It dropped one that locks Back, and the edits in it
/// (BR-12, D-19).
#[test]
fn regression_the_bars_back_arrow_keeps_a_locked_detail() {
    let fx = mounted(WIDE);
    fx.nav.push(&SETTINGS, ());
    fx.nav.push(&ITEM, Id(1));
    fx.app.locked.set(true);
    fx.h.flush();
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
    let arrow = fx.stack_nav().pop;
    arrow();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (3, "/items/1"), "the arrow does nothing");

    fx.back();
    fx.app.locked.set(false);
    fx.nav.push(&ITEM, Id(2));
    fx.h.flush();
    arrow();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"), "unlocked, both go");
}

/// `exit_ms` keeps the screen in its surface, closed, until the exit is
/// over. T-5.
#[test]
fn an_exit_holds_the_screen_and_a_push_takes_the_surface_back() {
    let app = App::default();
    let presenter = app.presenter("surface").exit_ms(200);
    let stack = app.stack().present(ITEM, Presentation::over(presenter)).layout(app.layout());
    let fx = mount(&app, WIDE, stack);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    // The outlet check's timer.
    pump::pump_timers();
    let surface = app.surface();
    app.take_events();

    (surface.dismiss)();
    fx.h.flush();
    assert!(!surface.open.peek(), "closed at once");
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"), "and popped at once");
    assert_eq!(app.take_events(), Vec::<String>::new(), "the screen stays for the exit");
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
    assert_eq!(app.own.borrow()[&1].as_ref().map(|p| p.open.peek()), Some(false));
    // Closing twice pops nothing beneath.
    (surface.dismiss)();
    fx.h.flush();
    assert_eq!(fx.depth(), 1);

    fx.nav.push(&ITEM, Id(2));
    fx.h.flush();
    assert_eq!(app.take_events(), ["build item 2", "drop item 1"], "the same surface goes on");
    assert!(surface.open.peek());
    assert_eq!(fx.place("item 2").as_deref(), Some("surface"));
    pump::pump_timers();
    fx.h.flush();
    assert!(surface.open.peek(), "the first exit's timer is off");

    (surface.dismiss)();
    fx.h.flush();
    pump::pump_timers();
    fx.h.flush();
    assert_eq!(app.take_events(), ["drop item 2", "close surface"], "the screen, then its surface");
    assert!(!surface.open.is_alive());
}

/// T-9, the half without a browser.
#[test]
fn one_escape_closes_one_thing() {
    let app = App::default();
    let menu: Rc<RefCell<Option<Signal<bool>>>> = Rc::default();
    let slot = menu.clone();
    let stack = wide_app(&app, StackRetention::Retain).screen(ITEM, move |_| {
        let open = signal(true);
        *slot.borrow_mut() = Some(open);
        view()
            .child(text().content("detail"))
            .child(text_input().on_key_down(|_| KeyOutcome::PreventDefault))
            .child(keyed(
                move || if open.get() { vec![0u64] } else { Vec::new() },
                |k| *k,
                move |_| overlay().on_dismiss(move || open.set(false)).child(text().content("menu")).build(),
            ))
            .build()
    });
    let fx = mount(&app, WIDE, stack);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    let menu = menu.borrow().expect("built");
    let toolkit_escape = || {
        let dismissals = fx.h.shared.portal_dismissals.borrow();
        dismissals.last().cloned().flatten().expect("the menu's")()
    };

    // The toolkit's own listener hears the press first and closes the menu.
    toolkit_escape();
    fx.h.flush();
    assert!(!menu.peek());
    let _ = escape();
    fx.h.flush();
    assert_eq!(fx.depth(), 2, "the region stays");
    release_escape();

    // The app key listener hears it first.
    menu.set(true);
    fx.h.flush();
    assert_eq!(escape(), KeyOutcome::Default, "the menu's, not the region's");
    toolkit_escape();
    fx.h.flush();
    assert!(!menu.peek());
    assert_eq!(fx.depth(), 2);
    release_escape();

    // A field uses the press.
    let field = fx.h.key_down_handler(0).expect("wired");
    let outcome = field(&runtime_shared::primitives::key::KeyEvent {
        key: "Escape".into(),
        ..Default::default()
    });
    assert_eq!(outcome, KeyOutcome::PreventDefault);
    let _ = escape();
    fx.h.flush();
    assert_eq!(fx.depth(), 2, "a used Escape closes nothing");
    release_escape();

    assert_eq!(escape(), KeyOutcome::PreventDefault);
    fx.h.flush();
    assert_eq!(fx.depth(), 1, "nothing above it: the region closes");
    release_escape();
    assert_eq!(escape(), KeyOutcome::Default, "and no one listens any more");
}

/// A portal's system Back is its own when it has an `on_back`, and its
/// dismissal otherwise. Escape is the dismissal either way.
#[test]
fn a_portals_on_back_is_apart_from_its_on_dismiss() {
    // One portal at a time: a backend's press on a covered one goes to the
    // portal over it.
    for has_back in [false, true] {
        let h = Harness::new();
        let calls: Rc<RefCell<Vec<&str>>> = Rc::default();
        let (dismiss, back) = (calls.clone(), calls.clone());
        let mut portal = overlay().on_dismiss(move || dismiss.borrow_mut().push("dismiss"));
        if has_back {
            portal = portal.on_back(move || back.borrow_mut().push("back"));
        }
        let _realized = h.mount(view().child(portal.child(text().content("a"))).build());
        h.flush();
        let backs: Vec<_> = h.shared.portal_backs.borrow().values().cloned().collect();
        assert_eq!(backs.len(), usize::from(has_back), "a portal without one leaves Back on its on_dismiss");
        backs.iter().for_each(|b| b());
        let dismissals: Vec<_> = h.shared.portal_dismissals.borrow().iter().flatten().cloned().collect();
        dismissals.iter().for_each(|d| d());
        let expected: &[&str] = if has_back { &["back", "dismiss"] } else { &["dismiss"] };
        assert_eq!(*calls.borrow(), expected);
    }
}

/// Regression (#4342, BR-13): Back or Escape with a menu open inside a
/// presented modal closed the menu and the modal. Android hands both keys to
/// the portal holding focus, the modal's, so this calls what the modal's
/// portal gave the backend, with the menu open over it.
#[test]
fn regression_4342_a_menu_inside_a_modal_closes_before_the_modal() {
    let app = App::default();
    let menu: Rc<RefCell<Option<Signal<bool>>>> = Rc::default();
    let slot = menu.clone();
    let modal = Presenter::new(|p: Presented| {
        let (dismiss, back) = (p.dismiss.clone(), p.back.clone());
        overlay().on_dismiss(move || dismiss()).on_back(move || back()).child(p.outlet()).build()
    });
    let stack = app
        .stack()
        .retention(StackRetention::Retain)
        .present(ITEM, Presentation::adaptive(modal))
        .layout(app.layout())
        .screen(ITEM, move |_| {
            let open = signal(false);
            *slot.borrow_mut() = Some(open);
            view()
                .child(text().content("detail"))
                .child(keyed(
                    move || if open.get() { vec![0u64] } else { Vec::new() },
                    |k| *k,
                    move |_| overlay().on_dismiss(move || open.set(false)).child(text().content("menu")).build(),
                ))
                .build()
        });
    let fx = mount(&app, WIDE, stack);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    let menu = menu.borrow().expect("built");

    // The modal's portal mounted first; nothing is over it yet.
    let escape = fx.h.shared.portal_dismissals.borrow().iter().flatten().next().cloned().expect("the modal's");
    let back = fx.h.shared.portal_backs.borrow().values().next().cloned().expect("the modal's");

    for (key, press) in [("Back", &back), ("Escape", &escape)] {
        menu.set(true);
        fx.h.flush();
        press();
        fx.h.flush();
        // Depth first: a closed modal takes the menu's signal with it.
        assert_eq!(fx.depth(), 2, "{key} leaves the modal");
        assert!(!menu.peek(), "{key} closes the menu");
    }

    back();
    fx.h.flush();
    assert_eq!(fx.depth(), 1, "the next Back closes the modal");
}

// ===========================================================================
// Links and `show` (BR-17)
// ===========================================================================

/// T-7.
#[test]
fn a_list_link_replaces_and_a_detail_link_pushes() {
    let fx = mounted(WIDE);
    fx.click("row 1");
    fx.click("row 2");
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/2"), "row 2 takes row 1's place");
    assert_eq!(fx.app.surfaces.borrow().len(), 1, "in the same surface");
    fx.click("its note");
    assert_eq!(fx.depth(), 3, "a link in the detail pushes");
    fx.back();
    assert_eq!(fx.path(), "/items/2", "back to the first detail");

    // From two deep, by link and by `show`.
    fx.click("its note");
    fx.click("row 1");
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));
    fx.click("its note");
    fx.nav.show(&ITEM, Id(3));
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/3"));
    fx.back();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"), "Back closes it");
    let events = fx.app.take_events();
    assert_eq!(events.iter().filter(|e| *e == "build list").count(), 1);
}

/// `show` onto the entry that is already the first in the surface goes back
/// to it, as it is.
#[test]
fn showing_the_open_detail_again_keeps_it() {
    let fx = mounted(WIDE);
    fx.click("row 1");
    fx.click("its note");
    fx.app.take_events();
    fx.click("row 1");
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));
    assert_eq!(fx.app.take_events(), ["drop note 1"], "item 1 is not built again");
}

/// With nothing presented, `show` and a list link push.
#[test]
fn on_a_compact_window_show_is_a_push() {
    let fx = mounted(COMPACT);
    fx.nav.show(&ITEM, Id(1));
    fx.h.flush();
    fx.nav.show(&ITEM, Id(2));
    fx.h.flush();
    assert_eq!(fx.depth(), 3);
}

// ===========================================================================
// The bar (BR-18), scroll (BR-7) and focus (BR-19)
// ===========================================================================

#[test]
fn the_layouts_bar_describes_the_base() {
    let fx = mounted(WIDE);
    let nav = fx.stack_nav();
    let title = |nav: &StackNav| {
        let chrome = nav.screen_chrome.peek();
        chrome.options.as_deref().and_then(|o| o.downcast_ref::<Opts>()).map(|o| o.title)
    };
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!((title(&nav), nav.can_go_back.peek(), nav.depth.peek()), (Some("List"), false, 2));
    assert_eq!(fx.app.surface().header().title, "Item");
    (nav.pop)();
    fx.h.flush();
    assert_eq!(fx.depth(), 2, "the base is the root, so its back arrow has nowhere to go");

    // Over a pushed base it goes with everything above.
    fx.back();
    fx.nav.push(&SETTINGS, ());
    fx.nav.push(&ITEM, Id(1));
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    assert!(nav.can_go_back.peek());
    (nav.pop)();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"));
}

/// Screens that scroll with the page scroll in their surface by themselves,
/// and the page beneath stays where it was.
#[test]
fn a_surface_scrolls_apart_from_the_page() {
    let app = App::default();
    let nav = app.nav.clone();
    let stack = wide_app(&app, StackRetention::Retain).layout(move || {
        let ctx = inject::<StackNav>().expect("provided");
        let presented = (ctx.presented)();
        *nav.borrow_mut() = Some(ctx);
        view()
            .child(text().content("frame"))
            .child(scroll_view().child(view().child(text().content("bar")).child(navigator_outlet())))
            .child(presented)
            .build()
    });
    let fx = mount(&app, WIDE, stack);
    let scrollers = |fx: &Fx| -> Vec<Node> {
        let kinds = fx.h.shared.kinds.borrow();
        kinds.iter().filter(|(_, k)| k.as_str() == "scroll_view").map(|(n, _)| *n).collect()
    };
    let offset = |n: Node| fx.h.shared.scroll_offsets.borrow().get(&n).copied().unwrap_or_default();
    let scroll = |n: Node, y: f32| fx.h.shared.scroll_offsets.borrow_mut().insert(n, (0.0, y));
    let page = scrollers(&fx)[0];
    scroll(page, 300.0);

    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    let surface = scrollers(&fx)[1];
    assert!(fx.ancestors(fx.text("item 1")).contains(&surface));
    scroll(surface, 120.0);
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    assert_eq!(offset(surface), (0.0, 0.0), "a new screen starts at its top");
    fx.back();
    assert_eq!(offset(surface), (0.0, 120.0), "back where it was left");
    assert_eq!(offset(page), (0.0, 300.0), "the list never moved");

    // Each screen takes its offset along.
    fx.resize(COMPACT);
    assert_eq!(offset(page), (0.0, 120.0), "the page shows the item now");
    fx.resize(WIDE);
    assert_eq!(offset(page), (0.0, 300.0));
    assert_eq!(offset(*scrollers(&fx).last().expect("a new surface")), (0.0, 120.0));
}

#[test]
fn closing_gives_focus_back_and_a_crossing_keeps_it() {
    let app = App::default();
    let presenter = app.presenter("surface").exit_ms(200);
    let stack = app.stack().present(ITEM, Presentation::adaptive(presenter)).layout(app.layout());
    let fx = mount(&app, WIDE, stack);
    let focus = |n: Option<Node>| {
        let mut focused = fx.h.shared.toolkit_focus.borrow_mut();
        focused.clear();
        if let Some(n) = n {
            focused.insert(n, true);
        }
    };
    let focused = || fx.h.shared.toolkit_focus.borrow().iter().find(|(_, on)| **on).map(|(n, _)| *n);
    let (row, other) = (fx.text("row 1"), fx.text("row 2"));

    focus(Some(row));
    fx.nav.show(&ITEM, Id(1));
    fx.h.flush();
    // Another row, with focus in the detail: closing goes to the first.
    focus(Some(fx.text("item 1")));
    fx.nav.show(&ITEM, Id(2));
    fx.h.flush();
    focus(None);
    (app.surface().dismiss)();
    fx.h.flush();
    assert_eq!(focused(), None, "not while the exit plays");
    pump::pump_timers();
    fx.h.flush();
    assert_eq!(focused(), Some(row));

    // The user moved on: leave them there.
    fx.nav.show(&ITEM, Id(1));
    fx.h.flush();
    (app.surface().dismiss)();
    focus(Some(other));
    pump::pump_timers();
    fx.h.flush();
    pump::pump_timers();
    fx.h.flush();
    assert_eq!(focused(), Some(other));

    // A moved screen's field: the detach dropped its focus.
    fx.nav.show(&ITEM, Id(3));
    fx.h.flush();
    let field = fx.text("item 3");
    for width in [COMPACT, WIDE] {
        focus(Some(field));
        fx.h.take_log();
        fx.resize(width);
        assert!(fx.h.take_log().contains(&format!("restore_focus n{field} true")), "at {width}");
    }
}

// ===========================================================================
// Presenters and outlets
// ===========================================================================

/// A layout without the slot gets its surfaces after it.
#[test]
fn a_layout_without_the_slot_still_shows_surfaces() {
    let app = App::default();
    let stack = wide_app(&app, StackRetention::Rebuild)
        .layout(|| view().child(text().content("bar")).child(navigator_outlet()).build());
    let fx = mount(&app, WIDE, stack);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
    assert!(fx.is_live("item 1"));
    fx.back();
    fx.nav.push(&ITEM, Id(2));
    fx.h.flush();
    assert_eq!(fx.place("item 2").as_deref(), Some("surface"));
}

/// A presenter may rebuild its content (idea-ui's `Modal` does, per open):
/// the screen goes into whichever outlet is mounted.
#[test]
fn the_screen_follows_an_outlet_that_is_rebuilt() {
    let app = App::default();
    let show: Rc<RefCell<Option<Signal<u64>>>> = Rc::default();
    let slot = show.clone();
    let presenter = Presenter::new(move |p| {
        let generation = signal(1u64);
        *slot.borrow_mut() = Some(generation);
        view()
            .child(text().content("surface"))
            .child(keyed(
                move || Some(generation.get()).filter(|g| *g > 0).into_iter().collect(),
                |g| *g,
                move |_| p.outlet(),
            ))
            .build()
    });
    let stack = app.stack().present(ITEM, Presentation::over(presenter)).layout(app.layout());
    let fx = mount(&app, WIDE, stack);
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    let item = fx.text("item 1");
    let generation = show.borrow().expect("built");
    assert!(fx.is_live("item 1"));
    generation.set(0);
    fx.h.flush();
    assert!(!fx.is_live("item 1"));
    generation.set(2);
    fx.h.flush();
    assert!(fx.is_live("item 1"));
    assert_eq!(fx.text("item 1"), item, "the same screen");
    assert!(!app.take_events().contains(&"drop item 1".to_string()));
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "placed `Presented::outlet()` twice at once (route `item`)")]
fn two_outlets_at_once_panic() {
    let app = App::default();
    let presenter = Presenter::new(|p| view().child(p.outlet()).child(p.outlet()).build());
    let fx = mount(&app, WIDE, app.stack().present(ITEM, Presentation::over(presenter)).layout(app.layout()));
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
}

/// A presenter that forgets its outlet leaves a screen nobody can see,
/// which is said once the presenter has had time to place it.
#[test]
fn a_presenter_without_an_outlet_is_reported() {
    /// Keeps this thread's warnings: the logger is one per process, and the
    /// other tests here run beside this one.
    struct Capture;
    thread_local!(static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });
    impl Logger for Capture {
        fn log(&self, level: LogLevel, msg: &str) {
            if matches!(level, LogLevel::Warn) {
                WARNINGS.with(|w| w.borrow_mut().push(msg.to_string()));
            }
        }
    }
    install_logger(Box::new(Capture));
    let warned = |presenter: Presenter| {
        let app = App::default();
        let fx = mount(&app, WIDE, app.stack().present(ITEM, Presentation::over(presenter)).layout(app.layout()));
        fx.nav.push(&ITEM, Id(1));
        fx.h.flush();
        pump::pump_timers();
        WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()))
    };
    let warnings = warned(Presenter::new(|_| view().build()));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("route `item` placed no `Presented::outlet()`"), "{warnings:?}");
    assert_eq!(warned(Presenter::new(|p| p.outlet())), Vec::<String>::new());
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "names the route `item`, which has no `.screen(..)`")]
fn presenting_an_unregistered_route_panics() {
    let app = App::default();
    let _ = stack_navigator(&LIST).present(ITEM, Presentation::over(app.presenter("surface"))).build();
}

// ===========================================================================
// System Back and nested stacks (UC-7, BR-11, BR-14)
// ===========================================================================

const HOST: Route<()> = Route::new("host", "/host");
const INNER: Route<()> = Route::new("inner", "");
const DEEP: Route<()> = Route::new("deep", "/deep");

/// [`mounted`] with a host screen that holds a stack of its own, two deep,
/// and whether that stack's second screen is still there. (A native
/// container's screens never hang under the test's root, so `is_live`
/// can't tell.)
fn with_nested(app: &App, form: Presentation) -> (Fx, Rc<Cell<bool>>) {
    let inner: Rc<RefCell<Option<NavHandle>>> = Rc::default();
    let fill = inner.clone();
    let deep: Rc<Cell<bool>> = Rc::default();
    let there = deep.clone();
    let stack = wide_app(app, StackRetention::Retain)
        .screen(HOST, move |_| {
            let (fill, there) = (fill.clone(), there.clone());
            let nested = stack_navigator(&INNER)
                .screen(INNER, |_| text().content("inner").build())
                .screen(DEEP, move |_| {
                    there.set(true);
                    let gone = there.clone();
                    on_scope_drop(move || gone.set(false));
                    text().content("deep").build()
                })
                .screen_behavior(|_| ScreenBehavior::default())
                .on_handle(move |n| *fill.borrow_mut() = Some(n))
                .build();
            view().child(text().content("host")).child(nested).build()
        })
        .present(HOST, form);
    let fx = mount(app, WIDE, stack);
    fx.nav.push(&HOST, ());
    fx.h.flush();
    inner.borrow().as_ref().expect("mounted").push(&DEEP, ());
    fx.h.flush();
    assert!(deep.get());
    (fx, deep)
}

fn system_back(fx: &Fx) -> bool {
    let used = runtime_shared::system_back::dispatch();
    fx.h.flush();
    used
}

/// A detail with steps of its own goes back through them, then closes.
#[test]
fn system_back_pops_a_details_own_steps_before_the_detail() {
    let app = App::default();
    let (fx, deep) = with_nested(&app, Presentation::over(app.presenter("host surface")));
    assert!(system_back(&fx));
    assert!(!deep.get());
    assert_eq!((fx.place("host").as_deref(), fx.depth()), (Some("host surface"), 2));
    assert!(system_back(&fx));
    assert_eq!(fx.depth(), 1);
    assert!(!system_back(&fx), "at the root it is the platform's");
}

/// The screen beneath an open detail held a stack of its own. That stack
/// registered for Back last, so Back popped its screen and the detail
/// stayed open.
#[test]
fn regression_system_back_closes_a_detail_over_a_nested_stack() {
    let app = App::default();
    let (fx, deep) = with_nested(&app, Presentation::push());
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));
    assert!(system_back(&fx));
    assert!(!fx.is_live("item 1"), "the detail closes");
    assert!(deep.get(), "and the stack beneath stays where it was");
    assert!(system_back(&fx));
    assert!(!deep.get(), "in front again, it takes Back");
    assert_eq!(fx.depth(), 2);
}

/// Two tabs, each with a stack. The one in the hidden tab, which is kept
/// mounted, took Back and popped its screen out of sight.
#[test]
fn regression_a_stack_in_a_hidden_tab_leaves_system_back_alone() {
    const TAB_A: Route<()> = Route::new("tab-a", "/a");
    const TAB_B: Route<()> = Route::new("tab-b", "/b");
    let h = Harness::new();
    let world = h.world.clone();
    world.enter(|| {
        let (tabs, inner): (Rc<RefCell<Option<NavHandle>>>, Rc<RefCell<Option<NavHandle>>>) = Default::default();
        let (fill_tabs, fill_inner) = (tabs.clone(), inner.clone());
        let element = swap_navigator(&TAB_A)
            .screen(TAB_A, move |_| {
                let fill = fill_inner.clone();
                stack_navigator(&INNER)
                    .screen(INNER, |_| text().content("inner").build())
                    .screen(DEEP, |_| text().content("deep").build())
                    .screen_behavior(|_| ScreenBehavior::default())
                    .on_handle(move |n| *fill.borrow_mut() = Some(n))
                    .build()
            })
            .screen(TAB_B, |_| text().content("tab b").build())
            .on_handle(move |n| *fill_tabs.borrow_mut() = Some(n))
            .build();
        let _realized = realize(&h.backend, &h.registry, element);
        inner.borrow().as_ref().expect("mounted").push(&DEEP, ());
        h.flush();
        let tabs = tabs.borrow().clone().expect("mounted");
        tabs.select(&TAB_B, ());
        h.flush();
        assert!(!runtime_shared::system_back::dispatch(), "nothing in front to go back from");
        tabs.select(&TAB_A, ());
        h.flush();
        assert!(runtime_shared::system_back::dispatch(), "in front, it takes Back");
    });
}

/// The same with native containers: each hears Back on its own, the
/// innermost first, so the one beneath hands it to the surface.
#[test]
fn regression_a_native_stack_beneath_a_detail_gives_it_back() {
    let native = Native::install();
    let app = App::default();
    let (fx, deep) = with_nested(&app, Presentation::push());
    let nested_back = || native.backs.borrow().last().cloned().flatten();
    assert_eq!(native.backs.borrow().len(), 2);
    assert!(nested_back().is_none(), "in front, Back is its own");

    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!(fx.depth(), 3);
    nested_back().expect("a surface is over it")();
    fx.h.flush();
    assert_eq!((fx.depth(), deep.get()), (2, true), "the detail closes, not a screen beneath");
    assert!(nested_back().is_none(), "Back is its own again");
    clear_stack_presenter();
}

// ===========================================================================
// Native stacks (BR-3, BR-14)
// ===========================================================================

/// A native container that records what it is told and holds nothing.
#[derive(Default)]
struct Native {
    moves: RefCell<Vec<String>>,
    pop: RefCell<Option<Rc<dyn Fn()>>>,
    back: RefCell<Option<Rc<dyn Fn()>>>,
    /// The same, for each container in the order they attached.
    backs: RefCell<Vec<Option<Rc<dyn Fn()>>>>,
}

struct NativePresenter(Rc<Native>);

impl Native {
    fn install() -> Rc<Self> {
        let native: Rc<Self> = Rc::default();
        install_stack_presenter(Rc::new(NativePresenter(native.clone())));
        native
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.moves.borrow_mut())
    }
}

impl StackPresenter for NativePresenter {
    fn attach(&self, outlet: Rc<dyn std::any::Any>) -> Option<NativePushHandle> {
        outlet.downcast_ref::<Node>()?;
        let to = |name: &'static str| {
            let n = self.0.clone();
            Rc::new(move |node: Rc<dyn std::any::Any>| {
                let node = node.downcast_ref::<Node>().expect("a node");
                n.moves.borrow_mut().push(format!("{name} {node}"));
            }) as Rc<dyn Fn(Rc<dyn std::any::Any>)>
        };
        let (pop, restack, back, enabled) = (self.0.clone(), self.0.clone(), self.0.clone(), self.0.clone());
        let at = {
            let mut backs = self.0.backs.borrow_mut();
            backs.push(None);
            backs.len() - 1
        };
        Some(NativePushHandle {
            host: Rc::new(()),
            seat: to("seat"),
            push: to("push"),
            pop: to("pop"),
            replace: to("replace"),
            reset: to("reset"),
            set_user_pop: Rc::new(move |f| *pop.pop.borrow_mut() = Some(f)),
            set_back_enabled: Rc::new(move |on| enabled.moves.borrow_mut().push(format!("back {on}"))),
            restack: Rc::new(move |nodes| {
                let nodes: Vec<Node> = nodes.iter().map(|n| *n.downcast_ref::<Node>().expect("a node")).collect();
                restack.moves.borrow_mut().push(format!("restack {nodes:?}"));
            }),
            set_back_override: Rc::new(move |f| {
                back.backs.borrow_mut()[at] = f.clone();
                *back.back.borrow_mut() = f;
            }),
        })
    }
}

#[test]
fn a_native_container_holds_the_pushed_screens_only() {
    let native = Native::install();
    let fx = mounted(WIDE);
    let screen = |t: &str| fx.ancestors(fx.text(t))[0];
    let (list, moves) = (screen("list"), || {
        let all = native.take();
        all.into_iter().filter(|m| !m.starts_with("back")).collect::<Vec<_>>()
    });
    assert_eq!(moves(), [format!("seat {list}")]);
    assert!(native.back.borrow().is_none());

    fx.nav.push(&ITEM, Id(1));
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    assert_eq!(moves(), Vec::<String>::new(), "a surface opens outside the container");
    // System Back is the surface's while it is open.
    let back = native.back.borrow().clone().expect("overridden");
    back();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));

    // Rotated: the container gets the item, and gives it back.
    let item = screen("item 1");
    fx.resize(COMPACT);
    assert_eq!(moves(), [format!("restack [{list}, {item}]")]);
    assert!(native.back.borrow().is_none(), "Back is the container's again");
    fx.resize(WIDE);
    assert_eq!(moves(), [format!("restack [{list}]")]);
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"));

    // A push over the surface, and the user swiping it away.
    fx.nav.push(&SETTINGS, ());
    fx.h.flush();
    let settings = screen("settings");
    assert_eq!(moves(), [format!("push {settings}")]);
    let swipe = native.pop.borrow().clone().expect("wired");
    swipe();
    fx.h.flush();
    assert_eq!(moves(), Vec::<String>::new(), "the container has already popped");
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));
    assert_eq!(fx.place("item 1").as_deref(), Some("surface"), "the surface is back");

    // Swiping a base with a surface over it takes both.
    (fx.app.surface().dismiss)();
    fx.nav.push(&SETTINGS, ());
    fx.nav.push(&ITEM, Id(2));
    fx.h.flush();
    moves();
    swipe();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"));
    assert_eq!(moves(), Vec::<String>::new());
    clear_stack_presenter();
}

/// A native back over several screens (iOS's back-button menu) reports each
/// one before the flush runs any. The second report counted from the stack
/// as it was before the first, so the surface's entries were popped twice
/// and one screen too many went.
#[test]
fn regression_a_native_back_over_two_screens_pops_two() {
    let native = Native::install();
    let fx = mounted(WIDE);
    for _ in 0..3 {
        fx.nav.push(&SETTINGS, ());
    }
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!(fx.depth(), 5);
    native.take();

    let popped = native.pop.borrow().clone().expect("wired");
    popped();
    popped();
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (2, "/settings"));
    assert!(!fx.is_live("item 1"));
    let moves: Vec<_> = native.take().into_iter().filter(|m| !m.starts_with("back")).collect();
    assert_eq!(moves, Vec::<String>::new(), "the container has already popped both");
    clear_stack_presenter();
}

/// The same back, passing the screen a surface lies over: the report that
/// would bring the surface back is queued, and the last one, which leaves
/// nothing presented, popped at once, ahead of it.
#[test]
fn regression_a_native_back_past_a_covered_surface_pops_to_the_root() {
    let native = Native::install();
    let fx = mounted(WIDE);
    fx.nav.push(&SETTINGS, ());
    fx.nav.push(&ITEM, Id(1));
    fx.nav.push(&SETTINGS, ());
    fx.nav.push(&SETTINGS, ());
    fx.h.flush();
    assert_eq!(fx.depth(), 5);
    let popped = native.pop.borrow().clone().expect("wired");
    // The container held the list and three settings screens.
    for _ in 0..3 {
        popped();
    }
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"));
    assert!(fx.app.surfaces.borrow().is_empty());
    clear_stack_presenter();
}

/// The container's gesture acts on the base, so a lock on either screen
/// turns it off, and a locked front keeps system Back.
#[test]
fn a_lock_covers_the_native_back() {
    let native = Native::install();
    let fx = mounted(WIDE);
    fx.app.locked.set(true);
    native.take();
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!(native.take().last().map(String::as_str), Some("back false"));
    let back = native.back.borrow().clone().expect("overridden");
    back();
    fx.h.flush();
    assert_eq!(fx.depth(), 2);
    clear_stack_presenter();
}

// ===========================================================================
// The robot's view
// ===========================================================================

#[cfg(feature = "robot")]
#[test]
fn the_robot_sees_every_screen_on_show_and_pops_the_front() {
    use runtime_vocabulary::robot::{all_navigators, navigate, NavAction, NavId};
    let fx = mounted(WIDE);
    fx.nav.push(&ITEM, Id(1));
    fx.nav.push(&NOTE, Id(1));
    fx.h.flush();
    let snapshot = all_navigators().into_iter().next().expect("registered");
    assert_eq!(snapshot.visible, ["/", "/notes/1"]);
    assert!(!snapshot.can_go_back, "the base is the root");
    let id = NavId(snapshot.nav_id);
    navigate(id, NavAction::Pop).expect("the front pops");
    fx.h.flush();
    assert_eq!(fx.depth(), 2);
    navigate(id, NavAction::Pop).expect("and the detail");
    fx.h.flush();
    assert!(navigate(id, NavAction::Pop).is_err(), "at the root");
    fx.nav.push(&SETTINGS, ());
    fx.h.flush();
    assert_eq!(all_navigators()[0].visible, ["/settings"]);
}

// ===========================================================================
// The default detail (#4340, BR-25 to BR-34)
// ===========================================================================

/// URL sync that records what it is told, with the URL.
#[derive(Default)]
struct Urls(RefCell<Vec<String>>);

struct UrlProbe(Rc<Urls>);

impl UrlSyncService for UrlProbe {
    fn register(&self, _reg: NavSyncRegistration) -> Option<u64> {
        Some(1)
    }
    fn before_command(&self, _id: u64, cmd: &NavCommand) -> bool {
        self.0 .0.borrow_mut().push(match cmd {
            NavCommand::Push { url, .. } => format!("push {url}"),
            NavCommand::Replace { url, .. } => format!("replace {url}"),
            NavCommand::Pop => "pop".into(),
            _ => "other".into(),
        });
        false
    }
    fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
    fn deregister(&self, _id: u64) {}
}

impl Urls {
    fn install() -> Rc<Self> {
        let urls: Rc<Self> = Rc::default();
        install_url_sync_service(Rc::new(UrlProbe(urls.clone())));
        urls
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// `ITEM` and `NOTE` in one non-modal region, `ITEM` 1 by default.
fn default_app(app: &App, retention: StackRetention, default: DefaultDetail) -> StackNavigatorBuilder {
    let region = app.presenter("region").modal(false);
    app.stack()
        .retention(retention)
        .present(ITEM, Presentation::adaptive(region.clone()))
        .present(NOTE, Presentation::adaptive(region))
        .default_detail(default)
        .layout(app.layout())
}

fn item_one() -> DefaultDetail {
    DefaultDetail::new(ITEM, Id(1))
}

fn with_default(width: f32, retention: StackRetention, default: DefaultDetail) -> Fx {
    let app = App::default();
    mount(&app, width, default_app(&app, retention, default))
}

impl Fx {
    fn front(&self) -> String {
        self.stack_nav().front_path.peek()
    }

    fn builds(&self, events: &[String], name: &str) -> usize {
        events.iter().filter(|e| **e == format!("build {name}")).count()
    }

    fn show(&self, id: u32) {
        self.nav.show(&ITEM, Id(id));
        self.h.flush();
    }
}

/// T-21.
#[test]
fn a_wide_stack_opens_with_its_list_and_the_default() {
    for retention in [StackRetention::Retain, StackRetention::Rebuild] {
        for native in [false, true] {
            let urls = Urls::install();
            let probe = native.then(Native::install);
            let fx = with_default(WIDE, retention, item_one());
            if !native {
                assert_eq!(fx.place("list").as_deref(), Some("bar"));
            }
            assert_eq!(fx.place("item 1").as_deref(), Some("region"), "{retention:?} native {native}");
            assert_eq!((fx.depth(), fx.path().as_str(), fx.front().as_str()), (1, "/", "/items/1"));
            assert!(!fx.app.surface().enter, "it mounts at rest");
            assert!(fx.app.surface().keeps_open.peek());
            assert!(!fx.h.take_log().iter().any(|l| l.starts_with("restore_focus")), "focus stays");
            assert_eq!(urls.take(), Vec::<String>::new());
            if let Some(probe) = probe {
                let moves: Vec<_> = probe.take().into_iter().filter(|m| !m.starts_with("back")).collect();
                assert_eq!(moves.len(), 1, "the container holds the list alone: {moves:?}");
                clear_stack_presenter();
            }
            clear_url_sync_service();
        }
    }
}

/// API-14: the robot is told the default is on show, and that it isn't an
/// entry.
#[cfg(feature = "robot")]
#[test]
fn the_robot_sees_the_default_but_not_as_an_entry() {
    use runtime_vocabulary::robot::{all_navigators, navigate, NavAction, NavId};
    let fx = with_default(WIDE, StackRetention::Retain, item_one());
    let snapshot = || all_navigators().into_iter().next().expect("registered");
    let paths = || snapshot().stack.into_iter().map(|(_, path)| path).collect::<Vec<_>>();
    assert_eq!(snapshot().visible, ["/", "/items/1"]);
    assert_eq!((snapshot().depth, paths()), (1, vec!["/".to_string()]));
    let id = NavId(snapshot().nav_id);
    assert!(navigate(id, NavAction::Pop).is_err(), "nothing to pop");
    fx.resize(COMPACT);
    assert_eq!(snapshot().visible, ["/"]);
}

/// T-22.
#[test]
fn a_compact_stack_with_a_default_performs_the_operations_of_one_without() {
    let run = |default: bool, native: bool| {
        let probe = native.then(Native::install);
        let app = App::default();
        let region = app.presenter("region").modal(false);
        let mut stack = app
            .stack()
            .retention(StackRetention::Rebuild)
            .present(ITEM, Presentation::adaptive(region.clone()))
            .present(NOTE, Presentation::adaptive(region));
        if default {
            stack = stack.default_detail(item_one().push_when_narrowed(true).back_leaves(true).fold_own_link(true));
        }
        let fx = mount(&app, COMPACT, stack.layout(app.layout()));
        fx.nav.push(&ITEM, Id(1));
        fx.h.flush();
        fx.back();
        fx.show(2);
        fx.nav.replace(&ITEM, Id(1));
        fx.h.flush();
        fx.back();
        fx.click("row 1");
        fx.back();
        clear_stack_presenter();
        (fx.h.take_log(), probe.map(|p| p.take()))
    };
    for native in [false, true] {
        assert_eq!(run(true, native), run(false, native), "native: {native}");
    }
}

/// T-23.
#[test]
fn a_default_keeps_its_screen_through_crossings_and_its_own_path() {
    for retention in [StackRetention::Retain, StackRetention::Rebuild] {
        let urls = Urls::install();
        let fx = with_default(WIDE, retention, item_one());
        let node = fx.text("item 1");
        fx.app.counts.borrow()[&1].set(7);
        fx.h.flush();

        fx.resize(COMPACT);
        assert!(!fx.is_live("item 1"), "the bare list");
        assert_eq!((fx.depth(), fx.front().as_str()), (1, "/"));
        fx.resize(WIDE);
        assert_eq!((fx.text("item 1"), fx.place("item 1").as_deref()), (node, Some("region")));
        assert_eq!(urls.take(), Vec::<String>::new(), "a crossing is no navigation");

        fx.resize(COMPACT);
        fx.click("row 1");
        assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"));
        assert_eq!((fx.text("item 1"), fx.place("item 1").as_deref()), (node, Some("bar")), "the same screen, pushed");
        fx.back();
        assert!(!fx.is_live("item 1"));
        fx.resize(WIDE);
        assert_eq!((fx.text("item 1"), fx.place("item 1").as_deref()), (node, Some("region")));

        fx.nav.push(&ITEM, Id(1));
        fx.h.flush();
        assert_eq!(fx.depth(), 2, "a push of its path is an entry");
        fx.back();
        assert_eq!((fx.depth(), fx.front().as_str()), (1, "/items/1"), "popped, it is the default again");
        assert_eq!(fx.text("item 1"), node);

        assert_eq!(fx.app.counts.borrow()[&1].peek(), 7);
        let events = fx.app.take_events();
        assert_eq!(fx.builds(&events, "item 1"), 1, "{retention:?}: {events:?}");
        assert!(!events.contains(&"drop item 1".to_string()), "{events:?}");
        clear_url_sync_service();
    }
}

/// T-23's last half, BR-29: a hidden default goes with its list, once.
#[test]
fn a_hidden_default_is_disposed_with_its_list() {
    const PANEL: Route<()> = Route::new("panel", "/settings/panel");
    for retention in [StackRetention::Retain, StackRetention::Rebuild] {
        let app = App::default();
        let region = app.presenter("region").modal(false);
        let panel = app.clone();
        let stack = app
            .stack()
            .screen(PANEL, move |_| {
                panel.built("panel");
                view().child(text().content("panel")).build()
            })
            .retention(retention)
            .present(PANEL, Presentation::adaptive(region))
            .default_detail(DefaultDetail::new(PANEL, ()))
            .layout(app.layout());
        let fx = mount(&app, WIDE, stack);
        assert!(!app.take_events().contains(&"build panel".to_string()), "its list isn't on the stack");
        fx.nav.push(&SETTINGS, ());
        fx.h.flush();
        assert_eq!(fx.place("panel").as_deref(), Some("region"));
        fx.resize(COMPACT);
        assert!(!app.take_events().contains(&"drop panel".to_string()), "hidden, not disposed");
        fx.back();
        let events = app.take_events();
        assert_eq!(events.iter().filter(|e| *e == "drop panel").count(), 1, "{retention:?}: {events:?}");
    }
}

/// BR-29: covered by another detail on a wide window, the default follows
/// the retention like any covered entry.
#[test]
fn a_covered_default_follows_the_retention() {
    for retention in [StackRetention::Retain, StackRetention::Rebuild] {
        let fx = with_default(WIDE, retention, item_one());
        fx.app.take_events();
        fx.show(2);
        let dropped = fx.app.take_events().contains(&"drop item 1".to_string());
        assert_eq!(dropped, retention == StackRetention::Rebuild, "{retention:?}");
        fx.back();
        assert_eq!(fx.place("item 1").as_deref(), Some("region"));
    }
}

/// T-24.
#[test]
fn another_row_opens_over_the_default_and_back_returns_to_it() {
    let fx = with_default(WIDE, StackRetention::Retain, item_one());
    let node = fx.text("item 1");
    for open in [|fx: &Fx| fx.show(2), |fx: &Fx| fx.click("row 2")] {
        open(&fx);
        assert_eq!((fx.depth(), fx.front().as_str()), (2, "/items/2"));
        assert_eq!(fx.place("item 2").as_deref(), Some("region"));
        fx.show(3);
        assert_eq!((fx.depth(), fx.front().as_str()), (2, "/items/3"), "replaced");
        fx.back();
        assert_eq!((fx.depth(), fx.path().as_str(), fx.front().as_str()), (1, "/", "/items/1"));
        assert_eq!((fx.text("item 1"), fx.place("item 1").as_deref()), (node, Some("region")));
    }
    assert_eq!(fx.app.surfaces.borrow().len(), 1, "one surface throughout");

    fx.show(1);
    fx.click("row 1");
    assert_eq!(fx.depth(), 1, "the default's own row does nothing");
    assert_eq!(escape(), KeyOutcome::Default, "there is nothing to close");
    release_escape();
}

/// T-24's locked half (BR-27, D-26): a default that locks Back can't be
/// replaced, and neither Escape nor system Back gets past it.
#[test]
fn a_locked_default_keeps_its_place_and_ignores_escape_and_back() {
    let app = App::default();
    app.locked.set(true);
    let fx = mount(&app, WIDE, default_app(&app, StackRetention::Retain, item_one()));
    fx.show(2);
    fx.click("row 2");
    assert_eq!((fx.depth(), fx.front().as_str()), (1, "/items/1"));
    let _ = escape();
    fx.h.flush();
    release_escape();
    assert!(system_back(&fx), "consumed");
    assert_eq!((fx.depth(), fx.front().as_str()), (1, "/items/1"));
    assert!(fx.is_live("item 1"));
}

const CATS: Route<()> = Route::new("cats", "");
const GENERAL: Route<()> = Route::new("general", "/general");
const SECURITY: Route<()> = Route::new("security", "/security");
const EXTRA: Route<()> = Route::new("extra", "/security/extra");

/// A stack of settings categories, `GENERAL` by default, inside a modal
/// surface of the outer stack (UC-10). General holds a stack of its own.
struct Settings {
    fx: Fx,
    nav: NavHandle,
    stack: Rc<RefCell<Option<StackNav>>>,
    steps: Rc<RefCell<Option<NavHandle>>>,
}

fn settings(default: DefaultDetail, locked: bool) -> Settings {
    let app = App::default();
    let nav: Rc<RefCell<Option<NavHandle>>> = Rc::default();
    let steps: Rc<RefCell<Option<NavHandle>>> = Rc::default();
    let stack_nav: Rc<RefCell<Option<StackNav>>> = Rc::default();
    let region = app.presenter("region").modal(false);
    let (fill, step_fill, slot) = (nav.clone(), steps.clone(), stack_nav.clone());
    let outer = wide_app(&app, StackRetention::Retain)
        .screen(HOST, move |_| {
            let (fill, step_fill, slot, region, default) =
                (fill.clone(), step_fill.clone(), slot.clone(), region.clone(), default.clone());
            stack_navigator(&CATS)
                .screen(CATS, |_| view().child(text().content("cats")).build())
                .screen(GENERAL, move |_| {
                    let step_fill = step_fill.clone();
                    let steps = stack_navigator(&INNER)
                        .screen(INNER, |_| text().content("step one").build())
                        .screen(DEEP, |_| text().content("step two").build())
                        .screen_behavior(|_| ScreenBehavior::default())
                        .on_handle(move |n| *step_fill.borrow_mut() = Some(n))
                        .build();
                    Screen::new(view().child(text().content("general")).child(steps).build())
                        .with(Opts { locked, ..Opts::default() })
                })
                .screen(SECURITY, |_| view().child(text().content("security")).build())
                .screen(EXTRA, |_| view().child(text().content("extra")).build())
                .screen_behavior(|o| {
                    let locked = o.downcast_ref::<Opts>().is_some_and(|o| o.locked);
                    ScreenBehavior { back_enabled: !locked, ..ScreenBehavior::default() }
                })
                .present(GENERAL, Presentation::adaptive(region.clone()))
                .present(SECURITY, Presentation::adaptive(region.clone()))
                .present(EXTRA, Presentation::adaptive(region))
                .default_detail(default)
                .layout(move || {
                    let nav = inject::<StackNav>().expect("provided around the layout");
                    let presented = (nav.presented)();
                    *slot.borrow_mut() = Some(nav);
                    view().child(text().content("head")).child(navigator_outlet()).child(presented).build()
                })
                .on_handle(move |n| *fill.borrow_mut() = Some(n))
                .build()
        })
        .present(HOST, Presentation::over(app.presenter("modal")));
    let fx = mount(&app, WIDE, outer);
    fx.nav.push(&HOST, ());
    fx.h.flush();
    fx.h.flush();
    let nav = nav.borrow().clone().expect("mounted");
    Settings { fx, nav, stack: stack_nav, steps }
}

impl Settings {
    fn inner(&self) -> StackNav {
        self.stack.borrow().clone().expect("the layout ran")
    }

    fn open(&self, route: &Route<()>) {
        self.nav.show(route, ());
        self.fx.h.flush();
    }

    /// The outer stack's depth: 2 while the modal is open.
    fn outer(&self) -> usize {
        self.fx.depth()
    }

    fn press_escape(&self) {
        let _ = escape();
        self.fx.h.flush();
        release_escape();
    }
}

/// T-25.
#[test]
fn escape_and_back_on_a_default_go_to_the_modal_around_it() {
    let s = settings(DefaultDetail::new(GENERAL, ()), false);
    assert_eq!(s.fx.place("general").as_deref(), Some("region"));
    s.press_escape();
    assert_eq!(s.outer(), 1, "Escape closes the modal");

    let s = settings(DefaultDetail::new(GENERAL, ()), false);
    s.steps.borrow().as_ref().expect("mounted").push(&DEEP, ());
    s.fx.h.flush();
    assert!(system_back(&s.fx));
    assert_eq!(s.outer(), 2, "the default's own step pops first");
    assert!(system_back(&s.fx));
    assert_eq!(s.outer(), 1);
}

/// T-25's locked half, and D-26.
#[test]
fn a_locked_default_holds_the_modal_around_it() {
    let s = settings(DefaultDetail::new(GENERAL, ()), true);
    assert!(system_back(&s.fx), "consumed");
    assert_eq!(s.outer(), 2);
    s.press_escape();
    assert_eq!(s.outer(), 2);
}

/// T-30.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "names the route `item`, which has no `.screen(..)`")]
fn a_default_needs_its_screen() {
    let _ = stack_navigator(&LIST).default_detail(item_one()).build();
}

/// T-30.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "names the route `item`, which has no `.present(..)`")]
fn a_default_needs_a_presentation() {
    let app = App::default();
    let _ = app.stack().default_detail(item_one()).build();
}

/// T-30.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "names the route `item`, which has no presenter that isn't modal at any width")]
fn a_default_needs_a_presenter_that_is_not_modal() {
    let app = App::default();
    let presenter = app.presenter("surface");
    let _ = app.stack().present(ITEM, Presentation::adaptive(presenter)).default_detail(item_one()).build();
}

/// T-33.
#[test]
fn push_when_narrowed_turns_the_showing_default_into_an_entry() {
    for native in [false, true] {
        let urls = Urls::install();
        let probe = native.then(Native::install);
        let fx = with_default(WIDE, StackRetention::Retain, item_one().push_when_narrowed(true));
        let node = fx.text("item 1");
        if let Some(probe) = &probe {
            probe.take();
        }
        fx.resize(COMPACT);
        assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"), "native {native}");
        assert_eq!(fx.text("item 1"), node);
        assert_eq!(urls.take(), ["push /items/1"]);
        if let Some(probe) = &probe {
            let moves: Vec<_> = probe.take().into_iter().filter(|m| !m.starts_with("back")).collect();
            assert!(moves.len() == 1 && moves[0].starts_with("restack"), "unanimated: {moves:?}");
        } else {
            assert_eq!(fx.place("item 1").as_deref(), Some("bar"));
        }
        fx.resize(WIDE);
        assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/1"), "widening leaves the entry");
        assert_eq!(fx.place("item 1").as_deref(), Some("region"));
        fx.resize(COMPACT);
        fx.back();
        assert_eq!((fx.depth(), fx.path().as_str()), (1, "/"), "Back goes to the list");

        fx.resize(WIDE);
        fx.show(2);
        urls.take();
        fx.resize(COMPACT);
        assert_eq!((fx.depth(), fx.path().as_str()), (2, "/items/2"), "a covered default stays out");
        assert_eq!(urls.take(), Vec::<String>::new());
        clear_stack_presenter();
        clear_url_sync_service();
    }
}

/// T-34.
#[test]
fn back_leaves_gives_a_picked_detail_the_lists_place() {
    let default = || DefaultDetail::new(GENERAL, ()).back_leaves(true);

    let urls = Urls::install();
    let s = settings(default(), false);
    urls.take();
    s.open(&SECURITY);
    assert_eq!(urls.take(), ["replace /host/security"]);
    assert_eq!(s.inner().depth.peek(), 2);
    s.press_escape();
    assert_eq!(s.outer(), 1, "Escape closes the modal around the stack");

    let s = settings(default(), false);
    s.open(&SECURITY);
    assert!(system_back(&s.fx));
    assert_eq!(s.outer(), 1, "so does system Back");

    let s = settings(default(), false);
    s.open(&SECURITY);
    s.nav.push(&EXTRA, ());
    s.fx.h.flush();
    assert!(system_back(&s.fx));
    assert_eq!((s.outer(), s.inner().depth.peek()), (2, 2), "an entry above pops first");
    s.nav.push(&EXTRA, ());
    s.fx.h.flush();
    s.press_escape();
    assert_eq!((s.outer(), s.inner().depth.peek()), (2, 2), "Escape keeps the picked detail");

    s.fx.resize(COMPACT);
    urls.take();
    (s.inner().pop)();
    s.fx.h.flush();
    assert_eq!(s.inner().depth.peek(), 1, "after narrowing, the bar's arrow gives the list");
    assert_eq!(urls.take(), ["replace /host"], "and writes its address over the detail's");
    clear_url_sync_service();
}

/// On a phone the native container pops by itself, outside the driver. The
/// front path stayed on the popped screen, so the list counted as hidden (its
/// portals and keys off) and marked the closed row as open.
#[test]
fn regression_a_native_back_on_a_phone_puts_the_list_in_front() {
    let native = Native::install();
    let fx = with_default(COMPACT, StackRetention::Retain, item_one());
    fx.click("row 2");
    assert_eq!((fx.depth(), fx.front().as_str()), (2, "/items/2"));
    let pop = native.pop.borrow().clone().expect("wired");
    fx.h.world.enter(|| pop());
    fx.h.flush();
    assert_eq!((fx.depth(), fx.path().as_str(), fx.front().as_str()), (1, "/", "/"));
    clear_stack_presenter();
}

/// `back_leaves` and `fold_own_link` together: the picked detail has the
/// list's place in the history, so there is nothing below for a pop to go to,
/// and the address kept the default's path.
#[test]
fn regression_a_fold_over_a_detail_that_took_the_lists_place_writes_the_lists_url() {
    let urls = Urls::install();
    let default = item_one().back_leaves(true).fold_own_link(true);
    let fx = with_default(WIDE, StackRetention::Retain, default);
    fx.show(2);
    assert_eq!(urls.take(), ["replace /items/2"]);
    fx.show(1);
    assert_eq!((fx.depth(), fx.path().as_str(), fx.front().as_str()), (1, "/", "/items/1"));
    assert_eq!(urls.take(), ["replace /items/1", "replace /"]);
    // From the default itself the push has an entry below it.
    fx.nav.push(&ITEM, Id(1));
    fx.h.flush();
    assert_eq!(fx.depth(), 1);
    assert_eq!(urls.take(), ["push /items/1", "pop"]);
    clear_url_sync_service();
}

const PANEL: Route<()> = Route::new("panel", "/settings/panel");
const OTHER: Route<()> = Route::new("other", "/settings/other");

/// One stack whose list, `/settings`, is pushed over `/` or presented there
/// by `list`. `PANEL` is its default.
fn settings_over_home(app: &App, list: Option<Presenter>, default: DefaultDetail) -> StackNavigatorBuilder {
    let region = app.presenter("region").modal(false);
    let mut stack = app
        .stack()
        .screen(PANEL, |_| view().child(text().content("panel")).build())
        .screen(OTHER, |_| view().child(text().content("other")).build())
        .present(PANEL, Presentation::adaptive(region.clone()))
        .present(OTHER, Presentation::adaptive(region))
        .default_detail(default)
        .layout(app.layout());
    if let Some(list) = list {
        stack = stack.present(SETTINGS, Presentation::adaptive(list));
    }
    stack
}

/// The list isn't the stack's root. A detail that took its place in the
/// history passed Back out of the whole stack; from the default, Back goes to
/// the screen under the list, and here it must too.
#[test]
fn regression_back_from_a_detail_in_the_lists_place_goes_under_the_list() {
    for presented in [false, true] {
        for native in [false, true] {
            let probe = native.then(Native::install);
            let urls = Urls::install();
            let app = App::default();
            let list = presented.then(|| app.presenter("modal"));
            let fx = mount(&app, WIDE, settings_over_home(&app, list, DefaultDetail::new(PANEL, ()).back_leaves(true)));
            fx.nav.push(&SETTINGS, ());
            fx.h.flush();
            assert_eq!((fx.depth(), fx.front().as_str()), (2, "/settings/panel"));
            fx.nav.push(&OTHER, ());
            fx.h.flush();
            assert_eq!(fx.path(), "/settings/other");
            urls.take();
            let at = format!("list presented {presented}, native {native}");
            match &probe {
                None => assert!(system_back(&fx), "{at}: Back is this stack's"),
                Some(probe) => {
                    let back = probe.back.borrow().clone();
                    assert_eq!(back.is_some(), presented, "{at}: a pushed list is the container's to pop");
                    let back = back.unwrap_or_else(|| probe.pop.borrow().clone().expect("wired"));
                    fx.h.world.enter(|| back());
                    fx.h.flush();
                }
            }
            assert_eq!((fx.depth(), fx.path().as_str(), fx.front().as_str()), (1, "/", "/"), "{at}");
            if !native || presented {
                assert_eq!(urls.take(), ["replace /settings", "pop"], "{at}");
            }
            clear_stack_presenter();
            clear_url_sync_service();
        }
    }
}

/// The same detail, with the list in a modal of the same stack: Escape found
/// nothing it could close.
#[test]
fn regression_escape_from_a_detail_in_the_lists_place_closes_the_modal_of_the_list() {
    for back_leaves in [false, true] {
        let app = App::default();
        let default = DefaultDetail::new(PANEL, ()).back_leaves(back_leaves);
        let fx = mount(&app, WIDE, settings_over_home(&app, Some(app.presenter("modal")), default));
        fx.nav.push(&SETTINGS, ());
        fx.h.flush();
        let _ = escape();
        fx.h.flush();
        release_escape();
        assert_eq!(fx.depth(), 1, "from the default");

        fx.nav.push(&SETTINGS, ());
        fx.h.flush();
        fx.nav.push(&OTHER, ());
        fx.h.flush();
        let _ = escape();
        fx.h.flush();
        release_escape();
        assert_eq!(fx.depth(), if back_leaves { 1 } else { 2 }, "back_leaves {back_leaves}");
    }
}

/// A route's pattern can carry state of its own. The default dropped it, so
/// its screen read none and its own row opened a second entry.
#[test]
fn regression_a_default_keeps_the_query_of_its_routes_pattern() {
    const TABBED: Route<()> = Route::new("tabbed", "/tabbed?tab=notes");
    let app = App::default();
    type Tab = Option<String>;
    let tab = |q: &QueryParams| q.iter().find(|(k, _)| *k == "tab").map(|(_, v)| v.to_string());
    let read: Rc<RefCell<Vec<(Tab, ScreenNav)>>> = Rc::default();
    let reads = read.clone();
    let stack = app
        .stack()
        .screen(TABBED, move |_| {
            reads.borrow_mut().push((tab(&screen_query()), inject::<ScreenNav>().expect("a screen")));
            view().child(text().content("tabbed")).build()
        })
        .present(TABBED, Presentation::adaptive(app.presenter("region").modal(false)))
        .default_detail(DefaultDetail::new(TABBED, ()))
        .layout(app.layout());
    let fx = mount(&app, WIDE, stack);
    let notes = Some("notes".to_string());
    assert_eq!(read.borrow().len(), 1);
    assert_eq!(read.borrow()[0].0, notes, "at its build");
    let live = fx.h.world.enter(|| read.borrow()[0].1.active_query());
    assert_eq!(live.as_ref().and_then(tab), notes, "and live");
    fx.nav.show(&TABBED, ());
    fx.h.flush();
    assert_eq!(fx.depth(), 1, "its own row does nothing");
}
