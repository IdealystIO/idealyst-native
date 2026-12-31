//! Presented routes: a stack that draws some of its screens in surfaces
//! over or beside the one beneath ([`crate::prims::Presentation`]).
//!
//! # One stack, two places
//!
//! The back-stack is the same list of entries at every width. [`plan`]
//! turns it into where each screen goes: the *base* (the nearest entry from
//! the top down that is drawn as a push) in the navigator's outlet, and a
//! *surface* for each run of entries above it that share a presenter,
//! showing the last of its run. Everything else here compares the last plan
//! with the next and moves what changed ([`StackShared::settle`]).
//!
//! A stack without presentations has no [`Presenting`] at all. One with
//! them runs the plain push/pop code of the parent module for every step
//! that starts and ends without a surface, so on a phone it performs
//! exactly the host operations a plain stack does.
//!
//! # Moving a live screen
//!
//! A breakpoint crossing moves the screen's node; its signals, fields and
//! nested navigators are untouched. The order is: detach the node, insert
//! it in its new outlet, then drop the old surface. `release_subtree` is
//! never called on a moved node. A screen builds in the MAIN outlet's
//! context frame even when a surface shows it first, so it depends on
//! nothing a surface provides. What does change with the place is reached
//! through its [`ScreenSeat`]: where its scroll goes, where the robot finds
//! it drawn, and its own `Presented`.
//!
//! # Surfaces are rows of a keyed list
//!
//! The slot (`StackNav::presented`) is a keyed region over
//! [`Presenting::rows`]. The driver updates the list and the row's presenter
//! builds in the next round of the same flush, so a surface's outlet always
//! mounts after its screen, and may mount again when the presenter rebuilds
//! its content (or a host that can't splice rebuilds the list). The screen
//! is inserted whenever an outlet mounts ([`StackShared::outlet_mounted`])
//! and detached before one goes.
//!
//! After a layout without the slot, the driver mounts each surface itself,
//! at the end of the navigator's root ([`StackShared::sync_own_rows`]). Not
//! as the same keyed region: a region realized on its own has no parent to
//! splice into, and rebuilds every row on each change.
//!
//! # The default detail
//!
//! A [`DefaultDetail`] that shows is the last [`StackEntry`] of the stack,
//! flagged `default`, so [`plan`] draws it, moves it and closes it like any
//! entry. It is not one: whatever counts, lists or publishes the stack skips
//! it, and it is taken off before a step's commands run, so those act on the
//! real entries ([`StackShared::sync_default`] puts it back). Off the stack
//! and with its list still there, the entry waits in [`Presenting::parked`],
//! screen and all.
//!
//! # What runs at dispatch
//!
//! `dismiss`, `back`, `show`, a link in a screen beneath and the layout's
//! `pop` are made of ordinary commands, worked out when they are called
//! against the stack as it will be once the queued ones have run
//! ([`StackShared::projected`]). So a double press on a close button pops
//! once.

use std::cell::{Cell, OnceCell, RefCell};
use std::ops::Range;
use std::rc::Weak;

use runtime_shared::primitives::navigator::StackHeaderState;
use runtime_shared::scheduling::{after_ms, ScheduledTask};
use runtime_shared::Breakpoint;
use runtime_world::ReadSignal;

use super::*;
use crate::escape_dismiss::{self, EscapeListener, Registration};
use crate::prims::{
    normalize_screen_path, BeneathScreen, Presentation, Presented, Presenter, ScreenBehavior,
    ScreenNav, DefaultDetail,
};

/// How long after a surface mounts its presenter may take to place the
/// outlet before the missing outlet is reported.
const OUTLET_GRACE_MS: i32 = 1000;

// ===========================================================================
// The default detail
// ===========================================================================

/// A stack's [`DefaultDetail`], resolved against its screens.
pub(in super::super) struct DefaultSpec {
    route: &'static str,
    /// Its full path.
    path: String,
    /// The state its route's pattern carries.
    query: QueryParams,
    /// The path of its list: the screen a link to it would put beneath it.
    list: String,
    push_when_narrowed: bool,
    back_leaves: bool,
    fold_own_link: bool,
    /// The address names the default while it shows (`nav_address`), so an
    /// entry for its path over the list becomes it, `fold_own_link` or not.
    written: bool,
}

impl DefaultSpec {
    pub(in super::super) fn new(
        default: &DefaultDetail,
        screens: &HashMap<&'static str, NavScreenEntry>,
        presentations: &HashMap<&'static str, Presentation>,
        base: &str,
        initial: &str,
        fragment_routes: &HashSet<&'static str>,
        inside: bool,
    ) -> Self {
        let (url, query) = split_query(&default.url);
        let path = join_path(base, url);
        let presented = presentations.keys().copied().collect();
        let (list_route, list) = parents_of(screens, &presented, base, &path)
            .pop()
            .map_or_else(|| (None, initial.to_string()), |(route, _, p)| (Some(route), p));
        let list_in_fragment = inside
            || (list_route.is_some_and(|r| fragment_routes.contains(r)) && url_key(&list) != url_key(initial));
        let capable = inside || fragment_routes.contains(default.route);
        Self {
            route: default.route,
            list: url_key(&list),
            path,
            query,
            push_when_narrowed: default.push_when_narrowed,
            back_leaves: default.back_leaves,
            fold_own_link: default.fold_own_link,
            written: capable && default.in_fragment.unwrap_or(list_in_fragment),
        }
    }

    fn is_path(&self, path: &str) -> bool {
        url_key(path) == url_key(&self.path)
    }

    fn is_list(&self, path: &str) -> bool {
        url_key(path) == self.list
    }
}

/// The default's entry while it isn't on the stack.
struct Parked<N> {
    entry: StackEntry<N>,
    /// The seat of the list it waits on; it goes when the list does.
    list: u64,
}

// ===========================================================================
// The plan
// ===========================================================================

/// Where each entry of a stack is drawn.
#[derive(Debug, PartialEq)]
pub(super) struct Plan<P = Presenter> {
    /// The entry in the navigator's outlet.
    pub(super) base: usize,
    /// The surfaces above it, lowest first: the presenter, and the entries
    /// it holds. The last of them is shown.
    pub(super) surfaces: Vec<(P, Range<usize>)>,
}

/// Plan a stack from each entry's presenter at the current width (`None`:
/// pushed), root first. The root is a base whatever its entry says.
pub(super) fn plan<P: Clone + PartialEq>(over: &[Option<P>]) -> Plan<P> {
    let base = (1..over.len()).rev().find(|&i| over[i].is_none()).unwrap_or(0);
    let mut surfaces: Vec<(P, Range<usize>)> = Vec::new();
    for (i, presenter) in over.iter().enumerate().skip(base + 1) {
        let Some(presenter) = presenter else { continue };
        match surfaces.last_mut() {
            Some((last, range)) if last == presenter => range.end = i + 1,
            _ => surfaces.push((presenter.clone(), i..i + 1)),
        }
    }
    Plan { base, surfaces }
}

impl<P> Plan<P> {
    /// The entries on show: the base, then each surface's last.
    fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.base).chain(self.surfaces.iter().map(|(_, r)| r.end - 1))
    }
}

// ===========================================================================
// Records
// ===========================================================================

/// What a `Presented` reads.
#[derive(Clone)]
struct SurfaceState {
    open: bool,
    can_dismiss: bool,
    depth: usize,
    keeps_open: bool,
    /// The options of the screen it describes, for `Presented::header`.
    chrome: ScreenChrome,
}

/// The signals behind one `Presented`. Owned by whoever built it (the
/// surface's row, or the screen), so a write checks they are still there.
#[derive(Clone, Copy)]
struct SurfaceSignals {
    open: Signal<bool>,
    can_dismiss: Signal<bool>,
    depth: Signal<usize>,
    keeps_open: Signal<bool>,
    chrome: Signal<ScreenChrome>,
}

impl SurfaceSignals {
    fn new(state: SurfaceState) -> Self {
        Self {
            open: signal(state.open),
            can_dismiss: signal(state.can_dismiss),
            depth: signal(state.depth),
            keeps_open: signal(state.keeps_open),
            chrome: signal(state.chrome),
        }
    }

    fn set(&self, state: SurfaceState) {
        if self.open.is_alive() {
            self.open.set(state.open);
            self.can_dismiss.set(state.can_dismiss);
            self.depth.set(state.depth);
            self.keeps_open.set(state.keeps_open);
            self.chrome.set(state.chrome);
        }
    }
}

/// Where a screen's node is.
#[derive(Clone)]
enum Place {
    /// In the navigator's outlet, or detached.
    Outlet,
    /// In a surface, with the scroller of its outlet if it has one.
    Surface(Option<ScrollTarget>),
}

/// What stays with an entry while its screen moves between outlets.
pub(super) struct ScreenSeat {
    /// Names the entry: two entries can share a route and a path.
    pub(super) id: u64,
    /// Counts the entry's mounts, so a rebuilt screen is told from the
    /// node an outlet still holds.
    mounts: Cell<u64>,
    place: RefCell<Place>,
    /// Shown by an open surface: Escape closes that surface.
    on_show_in_surface: Rc<Cell<bool>>,
    /// The default, or a detail that took the list's place in the history,
    /// on a wide window: Escape and Back go to what is outside the stack.
    passes_back: Rc<Cell<bool>>,
    /// The entry's place in the Escape order, taken just before its screen
    /// mounts so the screen's own menus sit above it.
    escape: RefCell<Option<Registration>>,
    /// The screen's own `Presented`.
    signals: RefCell<Option<SurfaceSignals>>,
    #[cfg(feature = "robot")]
    drawn_under: crate::robot::DrawnUnder,
}

impl ScreenSeat {
    fn new(id: u64) -> Rc<Self> {
        Rc::new(Self {
            id,
            mounts: Cell::new(0),
            place: RefCell::new(Place::Outlet),
            on_show_in_surface: Rc::new(Cell::new(false)),
            passes_back: Rc::new(Cell::new(false)),
            escape: RefCell::new(None),
            signals: RefCell::new(None),
            #[cfg(feature = "robot")]
            drawn_under: Rc::new(Cell::new(None)),
        })
    }

    /// Names one mount of the entry's screen.
    fn mounted(&self) -> Mounted {
        (self.id, self.mounts.get())
    }

    fn move_to(&self, place: Place) {
        *self.place.borrow_mut() = place;
    }

    /// The screen is gone (popped, or disposed under `Rebuild`).
    pub(super) fn vacate(&self) {
        drop(self.escape.borrow_mut().take());
        self.on_show_in_surface.set(false);
        self.passes_back.set(false);
        self.signals.borrow_mut().take();
        self.move_to(Place::Outlet);
    }

    /// The scroll surface code inside the screen sees: whichever one is
    /// around the screen now. `main` is the navigator's.
    fn scroll_target(self: &Rc<Self>, main: Option<ScrollTarget>) -> ScrollTarget {
        let seat = self.clone();
        let around: Rc<dyn Fn() -> Option<Rc<ScrollSurface>>> = Rc::new(move || match &*seat.place.borrow() {
            Place::Outlet => main.as_ref()?.resolve(),
            Place::Surface(scroll) => scroll.as_ref()?.resolve(),
        });
        let (write, frame, padding) = (around.clone(), around.clone(), around.clone());
        ScrollTarget::surface(
            ScrollSurface::new(
                move || around().map_or((0.0, 0.0), |s| s.offset()),
                move |x, y| {
                    if let Some(s) = write() {
                        s.jump(x, y);
                    }
                },
            )
            .with_geometry(nav_scroll::SurfaceGeometry {
                frame: Box::new(move || frame()?.geometry().and_then(|g| (g.frame)())),
                padding_top: Box::new(move || padding().and_then(|s| s.geometry().map(|g| (g.padding_top)())).unwrap_or(0.0)),
            }),
        )
    }
}

/// One mount of one entry's screen ([`ScreenSeat::mounted`]).
type Mounted = (u64, u64);

/// The screen a surface shows.
struct Shown<N> {
    mounted: Mounted,
    seat: Rc<ScreenSeat>,
    node: N,
    /// The offset to give the surface's scroller when the screen goes in.
    scroll: (f32, f32),
}

/// A mounted outlet of a surface.
struct SurfaceOutlet<N> {
    token: u64,
    node: N,
    scroll: Option<ScrollTarget>,
    /// The surface's [`Surface::openings`] when it mounted.
    opening: u32,
    #[cfg(feature = "robot")]
    element: Option<crate::robot::ElementId>,
}

/// A popped screen that stays in its surface for the exit animation.
struct Leaving<N> {
    entry: StackEntry<N>,
    _timer: ScheduledTask,
}

/// One mounted presenter.
pub(super) struct Surface<N> {
    id: u64,
    presenter: Presenter,
    /// Play the enter animation. Taken by the first build: a surface built
    /// again is already open.
    enter: Cell<bool>,
    /// Its entries' ids, lowest first.
    entries: RefCell<Vec<u64>>,
    shown: RefCell<Option<Shown<N>>>,
    outlet: RefCell<Option<SurfaceOutlet<N>>>,
    /// The screen in the outlet now.
    holds: Cell<Option<Mounted>>,
    state: RefCell<SurfaceState>,
    /// `Some` once the row has built.
    signals: Cell<Option<SurfaceSignals>>,
    leaving: RefCell<Option<Leaving<N>>>,
    /// The exit has run its time.
    due: Cell<bool>,
    /// How often the surface opened: once, and once more each time a push
    /// takes it back while it is leaving. A presenter may mount a fresh
    /// outlet then, beside the one still animating out.
    openings: Cell<u32>,
    /// What had focus before it opened, once it is leaving.
    return_focus: RefCell<Option<Box<dyn Any>>>,
    /// Reports a presenter that places no outlet.
    outlet_check: RefCell<Option<ScheduledTask>>,
}

impl<N: Clone> Surface<N> {
    fn is_open(&self) -> bool {
        self.leaving.borrow().is_none()
    }

    fn set_state(&self, state: SurfaceState) {
        *self.state.borrow_mut() = state.clone();
        if let Some(signals) = self.signals.get() {
            signals.set(state);
        }
    }
}

/// Who renders the surfaces.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Nobody yet.
    Unplaced,
    /// The author's layout (`StackNav::presented`).
    Layout,
    /// The navigator, after a layout that placed no slot.
    AfterLayout,
}

/// The presenting half of a stack navigator. Only a stack with
/// presentations has one.
pub(super) struct Presenting<H: NavCaps + 'static> {
    presentations: HashMap<&'static str, Presentation>,
    behavior_of: Option<Rc<dyn Fn(&dyn Any) -> ScreenBehavior>>,
    header_of: Option<Rc<dyn Fn(&dyn Any) -> StackHeaderState>>,
    breakpoint: ReadSignal<Breakpoint>,
    /// Whether the breakpoint may be used. `false` on web until the first
    /// animation frame: the server draws every screen as a push, and so
    /// must the render that adopts its markup. The server itself runs no
    /// frame.
    ready: Signal<bool>,
    /// The breakpoint the screens are laid out for (`None`: not ready).
    at: Cell<Option<Breakpoint>>,
    /// The screens on show under the front one (`ScreenNav`).
    pub(super) beneath: Signal<Vec<BeneathScreen>>,
    /// The FRONT screen's chrome. `StackNav::screen_chrome` has the base's.
    pub(super) front_chrome: Signal<ScreenChrome>,
    /// Lowest first, leaving ones included.
    surfaces: RefCell<Vec<Rc<Surface<H::Node>>>>,
    /// [`Self::surfaces`] as the slot's list.
    rows: Signal<Vec<u64>>,
    next_id: Cell<u64>,
    slot: Cell<Slot>,
    /// The surfaces the navigator mounted itself, by id.
    own_rows: RefCell<Vec<(u64, Realized<H::Node>)>>,
    root: H::Node,
    /// Held while a surface is open.
    escape: RefCell<Option<Rc<EscapeListener>>>,
    focus: FocusReturn,
    /// Focus inside a screen a crossing is moving, to give back once the
    /// screen is in its new outlet.
    focus_in_move: RefCell<Option<(Mounted, Box<dyn Any>)>>,
    default: Option<DefaultSpec>,
    parked: RefCell<Option<Parked<H::Node>>>,
    /// The adaptive screens of the address's fragment, until the width is
    /// known, with the stack's depth when they were read.
    opening: RefCell<Option<(usize, Opening)>>,
    /// The list's seat while the address names the default over it.
    named: Cell<Option<u64>>,
    wiring: OnceCell<Wiring<H>>,
    #[cfg(feature = "robot")]
    robot_at_root: crate::robot::CapturedParent,
}

/// What the mount fills in once the navigator's dispatch exists.
struct Wiring<H: NavCaps + 'static> {
    shared: Weak<StackShared<H>>,
    channel: Rc<CommandChannel>,
    dispatch: Rc<dyn Fn(Vec<NavCommand>)>,
    sync: SyncSlot,
}

/// Gives focus back two flush rounds after it is asked to: the row of a
/// closed surface goes in the next round, and its focus trap with it.
struct FocusReturn {
    rounds: Signal<u8>,
    saved: Rc<RefCell<Option<Box<dyn Any>>>>,
}

impl FocusReturn {
    fn new<H: NavCaps + 'static>(backend: &Rc<RefCell<H>>) -> Self {
        let rounds = signal(0u8);
        let saved: Rc<RefCell<Option<Box<dyn Any>>>> = Rc::default();
        let (backend, slot) = (backend.clone(), saved.clone());
        let _restore = effect(move || match rounds.get() {
            0 => {}
            1 => rounds.set(2),
            _ => {
                rounds.set(0);
                let saved = slot.borrow_mut().take();
                if let Some(saved) = saved {
                    runtime_world::untrack(|| {
                        let _ = backend.borrow().restore_focus(saved);
                    });
                }
            }
        });
        Self { rounds, saved }
    }

    fn queue(&self, saved: Option<Box<dyn Any>>) {
        if let Some(saved) = saved {
            *self.saved.borrow_mut() = Some(saved);
            self.rounds.set(1);
        }
    }
}

impl<H: NavCaps + 'static> Presenting<H> {
    /// `None` for a stack that presents nothing.
    pub(super) fn new(
        backend: &Rc<RefCell<H>>,
        root: &H::Node,
        presentations: HashMap<&'static str, Presentation>,
        behavior_of: Option<Rc<dyn Fn(&dyn Any) -> ScreenBehavior>>,
        header_of: Option<Rc<dyn Fn(&dyn Any) -> StackHeaderState>>,
        default: Option<DefaultSpec>,
        width_known: bool,
    ) -> Option<Self> {
        if presentations.is_empty() {
            return None;
        }
        let web = matches!(runtime_shared::platform(), runtime_shared::Platform::Web);
        let ready = signal(!web || width_known);
        if web && !width_known {
            let frame = runtime_shared::scheduling::after_animation_frame(move || {
                if ready.is_alive() {
                    ready.set(true);
                }
            });
            crate::style_attach::on_teardown(move || drop(frame));
        }
        Some(Self {
            presentations,
            behavior_of,
            header_of,
            breakpoint: crate::viewport::viewport_ctx().breakpoint(),
            ready,
            at: Cell::new(None),
            beneath: signal(Vec::new()),
            front_chrome: signal(ScreenChrome { rev: 0, options: None }),
            surfaces: RefCell::new(Vec::new()),
            rows: signal(Vec::new()),
            next_id: Cell::new(1),
            slot: Cell::new(Slot::Unplaced),
            own_rows: RefCell::new(Vec::new()),
            root: root.clone(),
            escape: RefCell::new(None),
            focus: FocusReturn::new(backend),
            focus_in_move: RefCell::new(None),
            default,
            parked: RefCell::new(None),
            opening: RefCell::new(None),
            named: Cell::new(None),
            wiring: OnceCell::new(),
            #[cfg(feature = "robot")]
            robot_at_root: crate::robot::capture_parent(),
        })
    }

    /// Whether the screens are laid out for a width, so presented ones can
    /// be told from pushed ones.
    pub(super) fn width_known(&self) -> bool {
        self.at.get().is_some()
    }

    /// Whether the address names the default detail while it shows.
    pub(super) fn default_written(&self) -> bool {
        self.default.as_ref().is_some_and(|d| d.written)
    }

    /// The breakpoint to lay out for. Tracked.
    pub(super) fn breakpoint(&self) -> Option<Breakpoint> {
        self.ready.get().then(|| self.breakpoint.get())
    }

    pub(super) fn new_seat(&self) -> Rc<ScreenSeat> {
        ScreenSeat::new(self.take_id())
    }

    fn take_id(&self) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    /// The presenter drawing `route` at the current width.
    fn presenter_of(&self, route: &str) -> Option<Presenter> {
        self.presentations.get(route).and_then(|p| p.presenter_at(self.at.get())).cloned()
    }

    fn header(&self, chrome: &ScreenChrome) -> StackHeaderState {
        match (&self.header_of, chrome.options.as_deref()) {
            (Some(header_of), Some(options)) => header_of(options),
            _ => StackHeaderState::default(),
        }
    }
}

// ===========================================================================
// The stack as it will be: dispatch-time expansions
// ===========================================================================

/// One entry of the stack once the queued commands have run.
#[derive(Clone)]
struct Projected {
    /// `None` for an entry a queued command will push.
    id: Option<u64>,
    route: &'static str,
    path: String,
    query: QueryParams,
    took_list: bool,
}

/// The state a transition starts from ([`StackShared::before`]).
pub(super) struct Before {
    /// The base entry, `None` before the first seat.
    base: Option<u64>,
    /// The entries a native stack holds: the pushed ones up to the base.
    pushed: Vec<u64>,
}

/// What a transition does besides changing the stack.
struct Change<N> {
    /// The width changed and the stack did not.
    crossing: bool,
    /// The app went forward: a surface this opens plays its enter.
    forward: bool,
    /// Every entry was replaced (`Reset`).
    reset: bool,
    /// The entries taken off the stack, topmost first.
    removed: Vec<StackEntry<N>>,
}

impl<H: NavCaps + 'static> StackShared<H> {
    fn presenting(&self) -> &Presenting<H> {
        self.presenting.as_ref().expect("a stack with presentations")
    }

    /// Connect the presenting half to the navigator's dispatch.
    pub(super) fn wire_presenting(
        self: &Rc<Self>,
        channel: &Rc<CommandChannel>,
        dispatch: Rc<dyn Fn(Vec<NavCommand>)>,
        sync: SyncSlot,
    ) {
        if let Some(p) = &self.presenting {
            let _ = p.wiring.set(Wiring { shared: Rc::downgrade(self), channel: channel.clone(), dispatch, sync });
        }
    }

    fn wiring(&self) -> &Wiring<H> {
        self.presenting().wiring.get().expect("wired at mount, before any screen builds")
    }

    fn dispatch_all(&self, commands: Vec<NavCommand>) {
        if !commands.is_empty() {
            (self.wiring().dispatch)(commands);
        }
    }

    fn current_plan(&self) -> Plan {
        let p = self.presenting();
        plan(&self.stack.borrow().iter().map(|e| p.presenter_of(e.route)).collect::<Vec<_>>())
    }

    /// The entry in the navigator's outlet: the top one, unless a surface
    /// is open over it.
    pub(super) fn base_index(&self) -> usize {
        match &self.presenting {
            Some(_) => self.current_plan().base,
            None => self.stack.borrow().len().saturating_sub(1),
        }
    }

    fn plan_of(&self, entries: &[Projected]) -> Plan {
        let p = self.presenting();
        plan(&entries.iter().map(|e| p.presenter_of(e.route)).collect::<Vec<_>>())
    }

    /// The stack as the driver has it, without the default detail.
    fn committed(&self) -> Vec<Projected> {
        self.stack
            .borrow()
            .iter()
            .filter(|e| !e.default)
            .map(|e| Projected {
                id: seat_id(e),
                route: e.route,
                path: e.path.clone(),
                query: e.query.clone(),
                took_list: e.took_list,
            })
            .collect()
    }

    /// The entries once every queued command, then `more`, has run. Paths in
    /// `more` are full paths, as in the queue.
    fn projected(&self, more: &[NavCommand]) -> Vec<Projected> {
        let mut entries = self.committed();
        for (cmd, _, _, arrival) in self.wiring().channel.queue.borrow().iter() {
            project(&mut entries, cmd, arrival.took_list);
        }
        more.iter().for_each(|cmd| project(&mut entries, cmd, false));
        entries
    }

    /// `entries` as they are drawn: with the default detail on top where it
    /// shows over them.
    fn with_default(&self, mut entries: Vec<Projected>) -> Vec<Projected> {
        if let Some(d) = self.default_over(&entries) {
            let p = self.presenting();
            let on_stack = self.stack.borrow().iter().find(|e| e.default).map(|e| (seat_id(e), e.query.clone()));
            let waiting = || p.parked.borrow().as_ref().map(|w| (seat_id(&w.entry), w.entry.query.clone()));
            let (id, query) = on_stack.or_else(waiting).unwrap_or_else(|| (None, d.query.clone()));
            entries.push(Projected { id, route: d.route, path: d.path.clone(), query, took_list: false });
        }
        entries
    }

    /// The default detail's presenter at the current width, when it isn't
    /// modal: whether the window is wide for it.
    fn default_presenter(&self) -> Option<Presenter> {
        let p = self.presenting.as_ref()?;
        p.presenter_of(p.default.as_ref()?.route).filter(|presenter| !presenter.is_modal())
    }

    /// The default detail, if it shows over `entries`.
    fn default_over(&self, entries: &[Projected]) -> Option<&DefaultSpec> {
        let d = self.presenting.as_ref()?.default.as_ref()?;
        let over_list = entries.last().is_some_and(|top| d.is_list(&top.path));
        (over_list && self.default_presenter().is_some()).then_some(d)
    }

    /// Whether running `step` starts or ends with a surface: whether this
    /// module runs it, or the plain stack does.
    pub(super) fn presents(&self, step: &[(NavCommand, Arrival)]) -> bool {
        let Some(p) = &self.presenting else { return false };
        if !p.surfaces.borrow().is_empty()
            || step.iter().any(|(_, arrival)| arrival.popped_natively)
            || self.default_in_play()
        {
            return true;
        }
        let mut entries = self.committed();
        step.iter().for_each(|(cmd, arrival)| project(&mut entries, cmd, arrival.took_list));
        !self.plan_of(&self.with_default(entries)).surfaces.is_empty()
    }

    /// A screen that has been the default detail is waiting, or on the
    /// stack: only [`Self::present`] keeps it alive.
    fn default_in_play(&self) -> bool {
        let waiting = self.presenting.as_ref().is_some_and(|p| p.parked.borrow().is_some());
        waiting || self.stack.borrow().iter().any(|e| e.from_default)
    }

    /// The front screen's lock, for a step that would take that screen
    /// away. A front the queued commands have already popped holds nothing
    /// back.
    fn front_locks(&self, entries: &[Projected]) -> bool {
        let front = self.stack.borrow().last().and_then(|e| e.seat.as_ref().map(|s| s.id));
        front.is_some()
            && self.with_default(entries.to_vec()).last().and_then(|e| e.id) == front
            && self.front_locked()
    }

    fn front_locked(&self) -> bool {
        let options = self.options_at(self.stack.borrow().len().wrapping_sub(1));
        match (&self.presenting().behavior_of, options) {
            (Some(behavior_of), Some(options)) => !behavior_of(&*options).back_enabled,
            _ => false,
        }
    }

    /// Close what entry `id` is part of: its whole surface, or, drawn as a
    /// push, the entry and what is above it. The default detail has nothing
    /// to close, and a detail that took the list's place stays, on a wide
    /// window, with what is above it going (`back_leaves`).
    fn dismiss_from(&self, id: u64) {
        let entries = self.projected(&[]);
        let Some(at) = entries.iter().position(|e| e.id == Some(id)) else { return };
        let plan = self.plan_of(&self.with_default(entries.clone()));
        let mut from = plan.surfaces.iter().find(|(_, r)| r.contains(&at)).map_or(at, |(_, r)| r.start);
        // One above `id` doesn't stop it: what `id` is part of goes with it.
        if self.default_presenter().is_some() {
            if let Some(kept) = entries[from..=at].iter().rposition(|e| e.took_list) {
                from += kept + 1;
            }
        }
        if from > 0 && from < entries.len() && !self.front_locks(&entries) {
            self.dispatch_all(pops(entries.len() - from));
        }
    }

    /// Pop one entry, for a control in the surface (or screen) of entry
    /// `id`.
    fn back_from(&self, id: u64) {
        let entries = self.projected(&[]);
        let Some(at) = entries.iter().position(|e| e.id == Some(id)) else { return };
        let passes = at + 1 == entries.len() && entries[at].took_list && self.default_presenter().is_some();
        if at > 0 && !passes && !self.front_locks(&entries) {
            self.dispatch_all(pops(1));
        }
    }

    /// Take entry `id` and what is above it off, for a Back that passed the
    /// front screen on to it.
    fn leave_from(&self, id: u64) {
        let entries = self.projected(&[]);
        let Some(at) = entries.iter().position(|e| e.id == Some(id)) else { return };
        if at > 0 && !self.front_locks(&entries) {
            self.dispatch_all(pops(entries.len() - at));
        }
    }

    /// Whether Escape and Back on entry `e` go to what is outside the stack,
    /// or to the list where that isn't the stack's root.
    fn passes_back(&self, e: &StackEntry<H::Node>) -> bool {
        e.default || (e.took_list && self.default_presenter().is_some())
    }

    /// How many entries one Back takes off. 0: it isn't this stack's. A
    /// detail that took its list's place in the history goes with the list,
    /// so Back lands under both, as the browser's does.
    pub(super) fn back_steps(&self) -> usize {
        let with_list = self.presenting.is_some()
            && self.stack.borrow().last().is_some_and(|top| !top.default && self.passes_back(top));
        let steps = if with_list { 2 } else { 1 };
        if self.entry_count() > steps { steps } else { 0 }
    }

    /// Take `steps` entries off, as one transition.
    pub(super) fn go_back(&self, steps: usize) {
        self.dispatch_all(pops(steps));
    }

    /// What system Back does while a surface is open over a native
    /// container's top screen. `None`: nothing is, and the container pops.
    ///
    /// A stack inside a screen beneath another stack's surface gives Back to
    /// that surface: the platform asks the innermost container first, and it
    /// would pop a screen the person isn't looking at. Tracked, as whether
    /// the enclosing screen is in front changes with no change here.
    pub(super) fn back_override(&self) -> Option<Rc<dyn Fn()>> {
        if self.enclosing.as_ref().is_some_and(|e| e.is_shown() && !e.is_front()) {
            return Some(Rc::new(|| {
                escape_dismiss::back_topmost();
            }));
        }
        if self.presenting.is_none() || self.current_plan().surfaces.is_empty() {
            return None;
        }
        let front = self.stack.borrow().last().and_then(seat_id)?;
        let passes = self.stack.borrow().last().is_some_and(|top| self.passes_back(top));
        let shared = self.wiring().shared.clone();
        if passes && !self.front_locked() {
            // As if it weren't there, which leaves its list to go: with the
            // container's own pop, or here if a surface shows the list.
            let mut under = self.committed();
            if !self.stack.borrow().last().is_some_and(|top| top.default) {
                under.pop();
            }
            if self.plan_of(&under).surfaces.is_empty() {
                return None;
            }
            let list = under.last().and_then(|e| e.id)?;
            return Some(Rc::new(move || {
                if let Some(shared) = shared.upgrade() {
                    shared.leave_from(list);
                }
            }));
        }
        Some(Rc::new(move || {
            if let Some(shared) = shared.upgrade() {
                shared.back_from(front);
            }
        }))
    }

    /// `StackNav::pop`: the base and everything above it. Not while a
    /// detail over the base locks Back, which would lose what it guards.
    pub(super) fn pop_base(&self) {
        let entries = self.projected(&[]);
        let plan = self.plan_of(&self.with_default(entries.clone()));
        let base = plan.base;
        let held = !plan.surfaces.is_empty() && self.front_locks(&entries);
        if base > 0 && !held {
            self.dispatch_all(pops(entries.len() - base));
        }
    }

    /// `NavHandle::show`, given as the `Push` it is with nothing presented.
    pub(super) fn show(&self, push: NavCommand) {
        let entries = self.projected(&[]);
        let base = self.plan_of(&entries).base;
        self.put_above(&entries, base, push);
    }

    /// A route link pressed in the screen of entry `id`: to a presented
    /// route from a screen beneath, it replaces what is above that screen.
    fn follow_link(&self, id: u64, push: NavCommand) {
        let entries = self.projected(&[]);
        let to_surface = matches!(&push, NavCommand::Push { name, .. } if self.presenting().presenter_of(name).is_some());
        let base = self.plan_of(&entries).base;
        match entries.iter().position(|e| e.id == Some(id)) {
            Some(at) if to_surface && at >= base => self.put_above(&entries, at, push),
            _ => self.dispatch_all(vec![push]),
        }
    }

    /// Leave `push`'s route directly above entry `under`, in place of what
    /// is there now. Not over a front screen that locks Back, and nothing
    /// for the default detail's own path and query while it shows.
    fn put_above(&self, entries: &[Projected], under: usize, push: NavCommand) {
        let shown = self.with_default(entries.to_vec());
        let default = (shown.len() > entries.len()).then(|| shown.last()).flatten();
        if let (Some(default), NavCommand::Push { url, query, .. }) = (default, &push) {
            // Not composed yet: `dispatch_all` adds the stack's base.
            let full = join_path(&self.base, split_query(url).0);
            if url_key(&full) == url_key(&default.path) && *query == default.query {
                return;
            }
        }
        let above = entries.len() - 1 - under;
        if (above > 0 || default.is_some()) && self.front_locks(entries) {
            return;
        }
        if above == 0 {
            self.dispatch_all(vec![push]);
        } else {
            let mut commands = pops(above - 1);
            commands.push(match push {
                NavCommand::Push { name, url, params, query } => NavCommand::Replace { name, url, params, query },
                other => other,
            });
            self.dispatch_all(commands);
        }
    }

    /// What URL sync hears for `cmd`, about to be queued, when that isn't
    /// `cmd` itself, and whether the entry it moves has, or takes, the list's
    /// place in the history (`back_leaves`).
    pub(super) fn history_step(&self, cmd: &NavCommand) -> (Option<NavCommand>, bool) {
        let d = self.presenting.as_ref().and_then(|p| p.default.as_ref()).filter(|d| d.back_leaves);
        let Some(d) = d else { return (None, false) };
        let entries = self.projected(&[]);
        let replace = |name, url: &str, query: &QueryParams| NavCommand::Replace {
            name,
            url: url.to_string(),
            params: Box::new(()),
            query: query.clone(),
        };
        match cmd {
            NavCommand::Push { name, url, query, .. }
                if self.default_over(&entries).is_some()
                    && self.presenting().presenter_of(name).is_some()
                    && !d.is_path(url) =>
            {
                (Some(replace(*name, url, query)), true)
            }
            // The history has no entry for the list to go back to.
            NavCommand::Pop => match entries.as_slice() {
                [.., below, top] if top.took_list => (Some(replace(below.route, &below.path, &below.query)), true),
                _ => (None, false),
            },
            _ => (None, false),
        }
    }

    /// The screens on show under the front one, for `entries`.
    fn beneath_in(&self, entries: &[Projected]) -> Vec<BeneathScreen> {
        let plan = self.plan_of(entries);
        let mut out: Vec<BeneathScreen> = Vec::new();
        for (level, at) in plan.visible().enumerate() {
            if at + 1 != entries.len() {
                let e = &entries[at];
                let hears_keys = plan.surfaces[level..].iter().all(|(p, _)| !p.is_modal());
                out.push(BeneathScreen::new(&e.path, e.query.clone(), hears_keys));
            }
        }
        out
    }

    /// Write the screens beneath for `commands` (composed, about to be
    /// queued). Together with the route mirror they carry: a list would
    /// otherwise count as hidden for the round before the driver runs, and
    /// its portals would hide and lose focus. Pops carry no route, so the
    /// driver writes both for them.
    pub(super) fn mirror_beneath(&self, commands: &[NavCommand]) {
        let Some(p) = &self.presenting else { return };
        if matches!(commands.last(), Some(NavCommand::Push { .. } | NavCommand::Replace { .. } | NavCommand::Reset { .. })) {
            let entries = self.with_default(self.projected(commands));
            p.beneath.set(self.beneath_in(&entries));
            if let (Some(_), Some(front)) = (&p.default, entries.last()) {
                self.front_path.set(front.path.clone());
                self.front_query.set(front.query.clone());
            }
        }
    }

    /// Set the route mirrors from the stack, after a transition: a group's
    /// pops and its last command have each written their own.
    pub(super) fn sync_mirrors(&self) {
        let Some(p) = &self.presenting else { return };
        let mirrored = |e: &StackEntry<H::Node>| (e.route, e.path.clone(), e.query.clone());
        let top = self.stack.borrow().iter().rev().find(|e| !e.default).map(mirrored);
        let Some((route, path, query)) = top else { return };
        self.active_route.set(route);
        self.active_path.set(path);
        self.active_query.set(query);
        let drawn: Vec<Projected> = self
            .stack
            .borrow()
            .iter()
            .map(|e| Projected {
                id: seat_id(e),
                route: e.route,
                path: e.path.clone(),
                query: e.query.clone(),
                took_list: e.took_list,
            })
            .collect();
        if let (Some(_), Some(front)) = (&p.default, drawn.last()) {
            self.front_path.set(front.path.clone());
            self.front_query.set(front.query.clone());
        }
        p.beneath.set(self.beneath_in(&drawn));
    }

    /// The paths on show, base first (the robot's snapshot).
    #[cfg(feature = "robot")]
    pub(super) fn visible_paths(&self) -> Vec<String> {
        let visible: Vec<usize> = match &self.presenting {
            Some(_) => self.current_plan().visible().collect(),
            None => vec![self.base_index()],
        };
        let stack = self.stack.borrow();
        visible.into_iter().filter_map(|at| stack.get(at).map(|e| e.path.clone())).collect()
    }
}

/// Apply one command to a projected stack, as the driver will.
fn project(entries: &mut Vec<Projected>, cmd: &NavCommand, takes_list: bool) {
    let pushed = |route: &'static str, path: &str, query: &QueryParams| Projected {
        id: None,
        route,
        path: path.to_string(),
        query: query.clone(),
        took_list: takes_list,
    };
    match cmd {
        NavCommand::Pop => {
            if entries.len() > 1 {
                entries.pop();
            }
        }
        NavCommand::Push { name, url, query, .. } => entries.push(pushed(name, url, query)),
        NavCommand::Replace { name, url, query, .. } => match entries.last_mut() {
            Some(top) if top.route == *name && top.path == *url => top.query = query.clone(),
            top => {
                let took_list = top.is_some_and(|t| t.took_list);
                entries.pop();
                entries.push(Projected { took_list, ..pushed(name, url, query) });
            }
        },
        NavCommand::Reset { name, url, query, .. } => {
            entries.clear();
            entries.push(pushed(name, url, query));
        }
        NavCommand::Select { .. } | NavCommand::Custom(_) => {}
    }
}

fn pops(n: usize) -> Vec<NavCommand> {
    (0..n).map(|_| NavCommand::Pop).collect()
}

// ===========================================================================
// Building screens
// ===========================================================================

impl<H: NavCaps + 'static> StackShared<H> {
    /// Before a mount: count it, and take the screen's place in the Escape
    /// order.
    pub(super) fn prepare_seat(&self, seat: &Rc<ScreenSeat>, route: &str) {
        seat.mounts.set(seat.mounts.get() + 1);
        if !self.presenting().presentations.contains_key(route) {
            return;
        }
        let (id, weak) = (seat.id, self.wiring().shared.clone());
        let back = weak.clone();
        let (open, passes, enclosing) =
            (seat.on_show_in_surface.clone(), seat.passes_back.clone(), self.enclosing.clone());
        *seat.escape.borrow_mut() = Some(escape_dismiss::register_surface(
            Rc::new(move || {
                if let Some(shared) = weak.upgrade() {
                    shared.dismiss_from(id);
                }
            }),
            Rc::new(move || {
                if let Some(shared) = back.upgrade() {
                    shared.back_from(id);
                }
            }),
            move || !open.get() || passes.get() || enclosing.as_ref().is_some_and(|e| !e.is_shown_untracked()),
        ));
    }

    /// Publish the scroll surface around `seat`'s screen while it builds.
    /// A route that is always pushed gets the navigator's own.
    pub(super) fn enclose_seat(&self, seat: &Rc<ScreenSeat>, route: &str) -> nav_scroll::EncloseGuard {
        let main = self.scroll.enclose_screen();
        if !self.presenting().presentations.contains_key(route) {
            return main;
        }
        let target = seat.scroll_target(nav_scroll::innermost());
        drop(main);
        nav_scroll::enclose(target, self.scroll.screens_are_scroll_content())
    }

    /// Run a screen's mount so the robot finds it drawn where its seat is.
    pub(super) fn at_seat<R>(&self, seat: &ScreenSeat, f: impl FnOnce() -> R) -> R {
        #[cfg(feature = "robot")]
        return crate::robot::drawn_under(seat.drawn_under.clone(), f);
        #[cfg(not(feature = "robot"))]
        {
            let _ = seat;
            f()
        }
    }

    /// Provide a presented route's screen with its own `Presented`. Runs
    /// in the scope the screen owns.
    pub(super) fn provide_seat(&self, seat: &Rc<ScreenSeat>, route: &str) {
        if !self.presenting().presentations.contains_key(route) {
            return;
        }
        let signals = SurfaceSignals::new(SurfaceState {
            open: false,
            can_dismiss: true,
            depth: 1,
            keeps_open: false,
            chrome: ScreenChrome { rev: 0, options: None },
        });
        *seat.signals.borrow_mut() = Some(signals);
        let id = seat.id;
        // At rest: the screen outlives any one opening of its surface.
        provide(self.presented(signals, false, Rc::new(move || Some(id)), Rc::new(|| runtime_scene::fragment(Vec::new()))));
    }

    /// A `Presented` over `signals`. `entry` names the entry `dismiss` and
    /// `back` act on.
    fn presented(
        &self,
        signals: SurfaceSignals,
        enter: bool,
        entry: Rc<dyn Fn() -> Option<u64>>,
        outlet: Rc<dyn Fn() -> Element>,
    ) -> Presented {
        let act = |f: fn(&Self, u64)| -> Rc<dyn Fn()> {
            let (weak, entry) = (self.wiring().shared.clone(), entry.clone());
            Rc::new(move || {
                if let (Some(shared), Some(id)) = (weak.upgrade(), entry()) {
                    f(&shared, id);
                }
            })
        };
        let weak = self.wiring().shared.clone();
        let chrome = signals.chrome;
        Presented::new(
            signals.open.read_only(),
            signals.can_dismiss.read_only(),
            signals.depth.read_only(),
            signals.keeps_open.read_only(),
            enter,
            act(Self::dismiss_from),
            act(Self::back_from),
            outlet,
            Rc::new(move || {
                let chrome = chrome.get();
                weak.upgrade().map(|shared| shared.presenting().header(&chrome)).unwrap_or_default()
            }),
            Rc::new(move || chrome.get()),
        )
    }

    /// The link seam of entry `id`'s screen.
    pub(super) fn seat_activator(&self, id: u64) -> LinkActivator {
        let shared = self.wiring().shared.clone();
        let own = shared.clone();
        let base = self.base.clone();
        let front = showing(base.clone(), self.front_path, self.front_query);
        LinkActivator::new(move |name, url, params| {
            if let Some(shared) = shared.upgrade() {
                let (path, query) = split_query(&url);
                shared.follow_link(id, NavCommand::Push { name, url: path.to_string(), params, query });
            }
        })
        // A link in the list to a place on the list itself only scrolls,
        // also while a detail in front has the active URL.
        .with_showing(move |url| {
            let (path, query) = split_query(url);
            let itself = own.upgrade().is_some_and(|shared| {
                shared.stack.borrow().iter().any(|e| {
                    e.seat.as_ref().is_some_and(|s| s.id == id)
                        && normalize_screen_path(&e.path) == normalize_screen_path(&join_path(&base, path))
                        && e.query == query
                })
            });
            itself || front(url)
        })
    }

    /// The screen's `ScreenNav`, following the list of screens beneath.
    pub(super) fn seat_nav(&self, nav: ScreenNav) -> ScreenNav {
        let p = self.presenting();
        let nav = nav.with_beneath(p.beneath.read_only());
        match p.default {
            Some(_) => nav.with_front(self.front_path.read_only(), self.front_query.read_only()),
            None => nav,
        }
    }
}

// ===========================================================================
// Transitions
// ===========================================================================

impl<H: NavCaps + 'static> StackShared<H> {
    /// What the driver does before its commands: finish the surfaces whose
    /// exit is over, and lay the screens out again if the breakpoint moved
    /// (read tracked, so a move runs the driver).
    pub(super) fn before_commands(&self) {
        let Some(p) = &self.presenting else { return };
        self.finish_left();
        let breakpoint = p.breakpoint();
        if p.at.get() == breakpoint {
            return;
        }
        // The driver's first run, before the first screen is seated.
        if self.stack.borrow().is_empty() {
            p.at.set(breakpoint);
            return;
        }
        let opening = breakpoint.and_then(|_| p.opening.borrow_mut().take());
        // One the app has navigated away from in the meantime is dropped.
        if let Some((_, opening)) = opening.filter(|(depth, _)| *depth == self.stack.borrow().len()) {
            self.open_deferred(opening, breakpoint);
            return;
        }
        let (old, before) = (self.current_plan(), self.before());
        self.keep_offsets();
        p.at.set(breakpoint);
        let mut change = Change { crossing: true, ..Change::none() };
        if let Some(d) = &p.default {
            if d.push_when_narrowed && self.default_presenter().is_none() {
                self.keep_default_as_entry();
            }
            self.take_default_off();
            // Widening can fold the default's own entry (`fold_own_link`).
            if let Some(history_below) = self.sync_default(&mut change) {
                self.tell_folded(history_below);
            }
        }
        if self.current_plan() != old {
            if p.default.is_some() {
                // Before the screens build, so they open as shown.
                self.sync_mirrors();
            }
            self.settle(before, change);
        }
        if p.default.is_some() {
            self.sync_default_address(&self.wiring().sync);
        }
    }

    /// Hold `opening` for the first breakpoint.
    pub(super) fn defer_opening(&self, opening: Opening) {
        if let Some(p) = &self.presenting {
            *p.opening.borrow_mut() = Some((self.stack.borrow().len(), opening));
        }
    }

    /// Put the fragment's screens over the page, at rest, now that the width
    /// is known.
    fn open_deferred(&self, opening: Opening, breakpoint: Option<Breakpoint>) {
        let p = self.presenting();
        // For the navigators those screens mount.
        let _link = inbound::LinkPathGuard::set(Rc::from(format!("#{}", opening.fragment)));
        let before = self.before();
        self.keep_offsets();
        p.at.set(breakpoint);
        let mut change = Change::none();
        self.take_default_off();
        let under = self.stack.borrow().len();
        self.push_cold(&opening);
        if self.retention.get() != StackRetention::Rebuild {
            (under..under + opening.over.len()).for_each(|at| self.materialize(at));
        }
        let folded = self.sync_default(&mut change).is_some();
        self.sync_mirrors();
        self.settle(before, change);
        let mut paths = opening.paths();
        let sync = &self.wiring().sync;
        // A default the address names isn't a history entry of its own.
        if folded && p.default_written() {
            paths.pop();
        }
        sync.opened(&paths, &opening.fragment, opening.source);
        if folded && !p.default_written() {
            self.tell_folded(opening.source != FragmentSource::History);
        }
        self.sync_default_address(sync);
        self.publish_depth();
        self.sync_chrome();
    }

    /// Tell URL sync when the default starts or stops being what the address
    /// names. The address changes in place.
    pub(super) fn sync_default_address(&self, sync: &SyncSlot) {
        let Some(p) = &self.presenting else { return };
        let Some(d) = p.default.as_ref().filter(|d| d.written) else { return };
        let stack = self.stack.borrow();
        let showing = match stack.as_slice() {
            [.., list, top] if top.default => seat_id(list).map(|id| (id, with_query(&top.path, &top.query))),
            _ => None,
        };
        let told = match showing {
            Some((list, address)) => {
                p.named.set(Some(list));
                Some((address, true))
            }
            // Under another screen, the list's own address still names the
            // default: say so once the list is on top again.
            None => {
                let named = p.named.get();
                let list = stack.last().filter(|top| named.is_some() && seat_id(top) == named && d.is_list(&top.path));
                list.map(|top| {
                    p.named.set(None);
                    (with_query(&top.path, &top.query), false)
                })
            }
        };
        drop(stack);
        if let Some((address, names_default)) = told {
            let (path, query) = split_query(&address);
            sync.default_address(path, &query, names_default);
        }
    }

    /// What URL sync asks when it has to know which path is the default's and
    /// which the list's.
    pub(super) fn default_in_address(&self) -> Option<url_sync::DefaultAddress> {
        let d = self.presenting.as_ref()?.default.as_ref().filter(|d| d.written)?;
        Some(url_sync::DefaultAddress {
            path: d.path.clone(),
            list: d.list.clone(),
            wide: self.default_presenter().is_some(),
        })
    }

    /// Where things are, read before the stack or the breakpoint changes.
    fn before(&self) -> Before {
        let plan = self.current_plan();
        let stack = self.stack.borrow();
        Before { base: stack.get(plan.base).and_then(seat_id), pushed: self.pushed_up_to(&stack, plan.base) }
    }

    /// The entries drawn as pushes, up to the base: what a native stack
    /// holds.
    fn pushed_up_to(&self, stack: &[StackEntry<H::Node>], base: usize) -> Vec<u64> {
        let p = self.presenting();
        stack
            .iter()
            .enumerate()
            .take(base + 1)
            .filter(|(at, e)| *at == 0 || p.presenter_of(e.route).is_none())
            .filter_map(|(_, e)| seat_id(e))
            .collect()
    }

    /// Note the offset of every screen on show on its entry.
    fn keep_offsets(&self) {
        let Some(main) = self.scroll.offset() else { return };
        let base = self.current_plan().base;
        if self.presenter.borrow().is_none() {
            if let Some(e) = self.stack.borrow_mut().get_mut(base) {
                e.scroll = main;
            }
        }
        for s in self.presenting().surfaces.borrow().iter().filter(|s| s.is_open()) {
            let Some(mounted) = s.holds.get() else { continue };
            let at = s.outlet.borrow().as_ref().and_then(|o| o.scroll.as_ref()?.resolve()).map(|s| s.offset());
            if let (Some(at), Some(e)) =
                (at, self.stack.borrow_mut().iter_mut().find(|e| seat_id(e) == Some(mounted.0)))
            {
                e.scroll = at;
            }
        }
    }

    /// Run commands that go together (a `show` is its pops and a replace)
    /// as one transition.
    pub(super) fn present(&self, step: Vec<(NavCommand, Arrival)>) {
        let mut before = self.before();
        self.keep_offsets();
        if step.iter().any(|(_, arrival)| arrival.popped_natively) {
            before.pushed.pop();
        }
        let restores_scroll = self.presenter.borrow().is_none() && self.scroll.offset().is_some();
        let mut change = Change::none();
        // The commands count and replace real entries only.
        self.take_default_off();
        for (cmd, arrival) in step {
            match cmd {
                NavCommand::Pop => {
                    if self.stack.borrow().len() > 1 {
                        let entry = self.stack.borrow_mut().pop().expect("len checked");
                        if restores_scroll {
                            self.ahead.borrow_mut().push((entry.path.clone(), entry.scroll));
                        }
                        self.take_off(entry, &mut change);
                    }
                }
                NavCommand::Push { name, url, params, query } => {
                    let scroll = self.take_ahead(&url, arrival.walk).unwrap_or((0.0, 0.0));
                    let entry = self.entry_for(name, url, query, params);
                    self.stack.borrow_mut().push(StackEntry { scroll, took_list: arrival.took_list, ..entry });
                    change.forward = true;
                }
                NavCommand::Replace { name, url, params, query } => {
                    let same = self.stack.borrow().last().is_some_and(|top| top.shows(name, &url));
                    if same {
                        if let Some(top) = self.stack.borrow_mut().last_mut() {
                            top.query = query;
                        }
                        continue;
                    }
                    let old = self.stack.borrow_mut().pop();
                    let mut entry = self.entry_for(name, url, query, params);
                    if let Some(mut old) = old {
                        // Closing the new one goes back to where the old one
                        // was opened from, in the old one's place.
                        entry.return_focus = old.return_focus.take();
                        entry.took_list = old.took_list;
                        entry.history_below = old.history_below;
                        self.take_off(old, &mut change);
                    }
                    self.stack.borrow_mut().push(entry);
                    change.forward = true;
                }
                NavCommand::Reset { name, url, params, query } => {
                    let entry = StackEntry { history_below: false, ..self.cold_entry(name, url, query, Some(params)) };
                    let mut stack = self.stack.borrow_mut();
                    change.removed.extend(stack.drain(..).rev());
                    stack.push(entry);
                    change.forward = true;
                    change.reset = true;
                }
                NavCommand::Select { .. } | NavCommand::Custom(_) => {}
            }
        }
        if let Some(folded) = self.sync_default(&mut change) {
            self.tell_folded(folded);
        }
        if self.presenting().default.is_some() {
            self.sync_mirrors();
        }
        self.settle(before, change);
        if self.presenting().default.is_some() {
            self.sync_default_address(&self.wiring().sync);
        }
    }

    // --- The default detail ---

    /// The entry a push or replace puts on the stack: the default's waiting
    /// screen for its own path over its list, else a new one.
    fn entry_for(
        &self,
        name: &'static str,
        url: String,
        query: QueryParams,
        params: Box<dyn Any>,
    ) -> StackEntry<H::Node> {
        let p = self.presenting();
        let over = self.stack.borrow().last().and_then(seat_id);
        let takes = p.default.as_ref().is_some_and(|d| d.is_path(&url))
            && p.parked.borrow().as_ref().is_some_and(|w| Some(w.list) == over);
        match takes.then(|| p.parked.borrow_mut().take()).flatten() {
            Some(waiting) => StackEntry { query, default: false, history_below: true, ..waiting.entry },
            None => self.cold_entry(name, url, query, Some(params)),
        }
    }

    /// An entry a step took off the stack. One for the default's own path,
    /// over its list, waits to be the default again if it has been it, or
    /// the window shows one.
    fn take_off(&self, entry: StackEntry<H::Node>, change: &mut Change<H::Node>) {
        let p = self.presenting();
        let over = self.stack.borrow().last().and_then(|e| Some((seat_id(e)?, e.path.clone())));
        let becomes = match (&p.default, over) {
            (Some(d), Some((list, path)))
                if d.is_path(&entry.path)
                    && d.is_list(&path)
                    && (entry.from_default || self.default_presenter().is_some()) =>
            {
                Some(list)
            }
            _ => None,
        };
        match becomes {
            Some(list) => self.park(entry, list, change),
            None => change.removed.push(entry),
        }
    }

    /// Hold the default's entry off the stack, its screen with it.
    fn park(&self, mut entry: StackEntry<H::Node>, list: u64, change: &mut Change<H::Node>) {
        entry.default = false;
        entry.from_default = true;
        entry.took_list = false;
        let old = self.presenting().parked.replace(Some(Parked { entry, list }));
        change.removed.extend(old.map(|w| w.entry));
    }

    /// Take the showing default off the stack, to wait.
    fn take_default_off(&self) {
        if !self.stack.borrow().last().is_some_and(|e| e.default) {
            return;
        }
        let entry = self.stack.borrow_mut().pop().expect("just seen");
        let list = self.stack.borrow().last().and_then(seat_id).expect("the default is over its list");
        self.park(entry, list, &mut Change::none());
    }

    /// `push_when_narrowed`: the showing default becomes an entry.
    fn keep_default_as_entry(&self) {
        // The entry that named the default goes back to the list's address
        // first, or Back would land on one that names the default.
        if self.presenting().named.take().is_some() {
            let list = {
                let stack = self.stack.borrow();
                stack.iter().rev().nth(1).map(|e| (e.path.clone(), e.query.clone()))
            };
            if let Some((path, query)) = list {
                self.wiring().sync.default_address(&path, &query, false);
            }
        }
        let pushed = {
            let mut stack = self.stack.borrow_mut();
            let Some(top) = stack.last_mut().filter(|e| e.default) else { return };
            top.default = false;
            top.history_below = true;
            NavCommand::Push {
                name: top.route,
                url: top.path.clone(),
                params: Box::new(()),
                query: top.query.clone(),
            }
        };
        self.wiring().sync.before(&pushed);
    }

    /// Put the default detail on the stack where it belongs, with it off:
    /// over its list on a window wide for it. Its waiting screen goes with
    /// its list. With `fold_own_link`, an entry for its path over the list
    /// becomes it first; returns whether URL sync can pop that one.
    fn sync_default(&self, change: &mut Change<H::Node>) -> Option<bool> {
        let p = self.presenting();
        let d = p.default.as_ref()?;
        let wide = self.default_presenter().is_some();
        let mut folded = None;
        if (d.fold_own_link || d.written) && wide {
            let over_list = matches!(
                self.stack.borrow().as_slice(),
                [.., below, top] if d.is_list(&below.path) && d.is_path(&top.path)
            );
            if over_list {
                let entry = self.stack.borrow_mut().pop().expect("two entries");
                let list = self.stack.borrow().last().and_then(seat_id).expect("two entries");
                // One that has the list's place has no entry of the list's
                // below it.
                folded = Some(entry.history_below && !entry.took_list);
                self.park(entry, list, change);
            }
        }
        let gone = p.parked.borrow().as_ref().is_some_and(|w| {
            !self.stack.borrow().iter().any(|e| seat_id(e) == Some(w.list))
        });
        if gone {
            change.removed.extend(p.parked.take().map(|w| w.entry));
        }
        let top = self.stack.borrow().last().and_then(|e| Some((seat_id(e)?, e.path.clone())));
        let Some((list, path)) = top else { return folded };
        if !wide || !d.is_list(&path) {
            return folded;
        }
        let waiting = match p.parked.take() {
            Some(w) if w.list == list => Some(w.entry),
            other => {
                change.removed.extend(other.map(|w| w.entry));
                None
            }
        };
        let mut entry = waiting.unwrap_or_else(|| self.cold_entry(d.route, d.path.clone(), d.query.clone(), None));
        entry.default = true;
        entry.from_default = true;
        self.stack.borrow_mut().push(entry);
        folded
    }

    /// Show the default over the first entries. Returns the path, with
    /// query, of an entry it took over (`fold_own_link`).
    pub(super) fn seat_default(&self) -> Option<String> {
        self.presenting.as_ref().filter(|p| p.default.is_some())?;
        let top = self.stack.borrow().last().map(|e| with_query(&e.path, &e.query));
        let folded = self.sync_default(&mut Change::none());
        folded.and(top)
    }

    /// URL sync takes the address back to the list's after a fold: with a
    /// pop where it has an entry below, else in place.
    pub(super) fn tell_folded(&self, history_below: bool) {
        if history_below {
            self.wiring().sync.before(&NavCommand::Pop);
            return;
        }
        let list = self.stack.borrow().iter().rev().find(|e| !e.default).map(|e| (e.route, e.path.clone(), e.query.clone()));
        if let Some((name, url, query)) = list {
            self.wiring().sync.before(&NavCommand::Replace { name, url, params: Box::new(()), query });
        }
    }

    /// What a waiting default's screen reads: nothing of it is on show.
    fn quiet_parked(&self) {
        let p = self.presenting();
        let parked = p.parked.borrow();
        let Some(seat) = parked.as_ref().and_then(|w| w.entry.seat.as_ref()) else { return };
        seat.on_show_in_surface.set(false);
        seat.passes_back.set(false);
        let signals = *seat.signals.borrow();
        if let Some(signals) = signals {
            if signals.open.is_alive() {
                signals.open.set(false);
            }
        }
    }

    /// Under `Rebuild`, a default that a detail covers on a wide window
    /// loses its screen, as any covered entry does. One that narrowing hid
    /// keeps it.
    fn dispose_covered_default(&self) {
        if self.default_presenter().is_none() {
            return;
        }
        let live = self.presenting().parked.borrow_mut().as_mut().and_then(|w| {
            let live = w.entry.live.take();
            if let (Some(_), Some(seat)) = (&live, &w.entry.seat) {
                seat.vacate();
            }
            live
        });
        release_and_drop(&self.backend, live);
    }

    /// A completed native back: the base went, and what was above it goes
    /// with it. Queued, so the driver runs it inside the flush, where a
    /// surface it brings back can mount. `false`: nothing is presented,
    /// before or after, or queued, and the plain pop applies.
    pub(super) fn presented_native_pop(&self) -> bool {
        let Some(p) = &self.presenting else { return false };
        // With the queued commands applied: a native back over several
        // screens reports each one before the flush runs any.
        let mut after = self.projected(&[]);
        let base = self.plan_of(&after).base;
        let pops = pops(after.len() - base);
        let arrival = |i: usize| Arrival { more: i + 1 < pops.len(), popped_natively: i == 0, ..Arrival::default() };
        pops.iter().for_each(|cmd| project(&mut after, cmd, false));
        // The plain pop runs at once, so it can't pass a queued one.
        let queued = !self.wiring().channel.queue.borrow().is_empty();
        if !queued
            && !self.default_in_play()
            && p.surfaces.borrow().is_empty()
            && self.plan_of(&self.with_default(after)).surfaces.is_empty()
        {
            return false;
        }
        // The root can't be popped, whatever is open over it.
        if base > 0 {
            for i in 0..pops.len() {
                self.wiring().channel.dispatch(NavCommand::Pop, true, None, arrival(i));
            }
        }
        true
    }

    /// Seat the first entries, when the plan draws one of them in a
    /// surface. `false`: it doesn't, and the plain seat applies.
    pub(super) fn seat_presented(&self) -> bool {
        if self.presenting.is_none() || self.current_plan().surfaces.is_empty() {
            return false;
        }
        // Before the screens build, so the ones beneath open as shown.
        self.sync_mirrors();
        self.settle(Before { base: None, pushed: Vec::new() }, Change::none());
        true
    }

    /// Bring what is on screen in line with the stack. The one place
    /// surfaces open, close and change.
    fn settle(&self, before: Before, mut change: Change<H::Node>) {
        let p = self.presenting();
        let plan = self.current_plan();
        let base = self.stack.borrow().get(plan.base).and_then(seat_id);
        let same_base = before.base.is_some() && before.base == base;
        let ids: Vec<u64> = self.stack.borrow().iter().filter_map(seat_id).collect();

        // --- Which surfaces stay ---
        //
        // A surface goes on when its presenter still has a run at its
        // level, whatever its entries are now: a list's next row changes
        // the detail and the region stays put. With another base every
        // surface goes at once, unanimated.
        let mut old: VecDeque<Rc<Surface<H::Node>>> = p.surfaces.take().into();
        let mut closing: Vec<Rc<Surface<H::Node>>> = Vec::new();
        let mut next: Vec<Rc<Surface<H::Node>>> = Vec::new();
        // Mounted now, or taken back while leaving.
        let mut opened: Vec<Rc<Surface<H::Node>>> = Vec::new();
        if !same_base {
            closing.extend(old.drain(..));
        }
        for (presenter, range) in &plan.surfaces {
            let at = old.iter().position(|s| s.presenter == *presenter).unwrap_or(old.len());
            // Passed over: they close, under whatever comes next.
            for s in old.drain(..at) {
                next.push(s.clone());
                if s.is_open() {
                    closing.push(s);
                }
            }
            // A surface the default opens comes up at rest, and takes no
            // focus.
            let holds_default = self.stack.borrow()[range.clone()].iter().any(|e| e.default);
            let surface = old
                .pop_front()
                .unwrap_or_else(|| self.new_surface(presenter.clone(), change.forward && !holds_default));
            if surface.signals.get().is_none() || !surface.is_open() {
                opened.push(surface.clone());
            }
            *surface.entries.borrow_mut() = ids[range.clone()].to_vec();
            next.push(surface);
        }
        for s in old {
            next.push(s.clone());
            if s.is_open() {
                closing.push(s);
            }
        }

        // --- Focus, read before anything moves ---
        p.focus_in_move.borrow_mut().take();
        if change.crossing {
            let front = self.stack.borrow().last().and_then(|e| e.live.as_ref().and(e.seat.as_ref()).map(|s| s.mounted()));
            *p.focus_in_move.borrow_mut() = front.zip(self.backend.borrow().save_focus());
        } else if let (true, Some(s)) =
            (change.forward, opened.first().filter(|s| self.with_entry(s.entries.borrow()[0], |e| e.default) != Some(true)))
        {
            let first = s.entries.borrow()[0];
            if self.with_entry(first, |e| e.return_focus.is_none()) == Some(true) {
                let saved = self.backend.borrow().save_focus().or_else(|| s.return_focus.borrow_mut().take());
                self.with_entry(first, |e| e.return_focus = saved);
            }
        }

        // --- Closing: animated, or at once ---
        let mut gone: Vec<Rc<Surface<H::Node>>> = Vec::new();
        for (level, s) in closing.into_iter().enumerate() {
            let first = s.entries.borrow().first().copied();
            let return_focus = change.removed.iter_mut().find(|e| seat_id(e) == first).and_then(|e| e.return_focus.take());
            let shown = s.shown.borrow().as_ref().map(|shown| shown.mounted.0);
            let exit = s.presenter.exit_duration_ms();
            let animated = same_base && !change.crossing && exit > 0 && s.signals.get().is_some();
            let entry = if animated {
                change.removed.iter().position(|e| seat_id(e) == shown && e.live.is_some()).map(|at| change.removed.remove(at))
            } else {
                None
            };
            // The lowest closed surface was opened first: its focus is the
            // one the user came from.
            let focus = (level == 0 && same_base && !change.crossing && !change.forward).then_some(return_focus).flatten();
            match entry {
                Some(entry) => {
                    *s.return_focus.borrow_mut() = focus;
                    self.start_leaving(&s, entry, exit);
                }
                None => {
                    p.focus.queue(focus);
                    next.retain(|n| n.id != s.id);
                    if let Some(left) = s.leaving.borrow_mut().take() {
                        change.removed.push(left.entry);
                    }
                    gone.push(s);
                }
            }
        }
        // Taken back while leaving: the screen that was leaving goes now.
        for s in &opened {
            if let Some(left) = s.leaving.borrow_mut().take() {
                s.due.set(false);
                s.openings.set(s.openings.get() + 1);
                change.removed.push(left.entry);
            }
        }

        // --- Screens: build the new ones, drop the removed, then rebuild
        // what comes back into view. The order of the plain stack. ---
        let visible: Vec<usize> = plan.visible().collect();
        let rebuilds = self.retention.get() == StackRetention::Rebuild;
        if change.reset {
            change.removed.drain(..).for_each(|entry| self.retire(entry));
        }
        for at in 0..ids.len() {
            let fresh = self.stack.borrow()[at].params.is_some();
            if fresh && (!rebuilds || visible.contains(&at)) {
                self.materialize(at);
            }
        }
        change.removed.drain(..).for_each(|entry| self.retire(entry));
        if rebuilds {
            (0..ids.len()).filter(|at| !visible.contains(at)).for_each(|at| self.dispose(at));
            self.dispose_covered_default();
        }
        let native = self.presenter.borrow().is_some();
        let pushed = self.pushed_up_to(&self.stack.borrow(), plan.base);
        for (at, id) in ids.iter().enumerate() {
            if visible.contains(&at) || (native && pushed.contains(id)) {
                self.materialize(at);
            }
        }

        // --- Move: empty the outlets that change, then fill ---
        let shown = |range: &Range<usize>| {
            let stack = self.stack.borrow();
            let e = &stack[range.end - 1];
            let (seat, live) = (e.seat.clone()?, e.live.as_ref()?);
            Some(Shown { mounted: seat.mounted(), node: live.node.clone(), scroll: e.scroll, seat })
        };
        let open: Vec<Rc<Surface<H::Node>>> = next.iter().filter(|s| s.is_open()).cloned().collect();
        for s in &gone {
            self.empty_outlet(s);
        }
        for (s, (_, range)) in open.iter().zip(&plan.surfaces) {
            let shown = shown(range);
            if s.holds.get() != shown.as_ref().map(|s| s.mounted) {
                self.empty_outlet(s);
            }
            *s.shown.borrow_mut() = shown;
        }
        self.place_base(&before, &pushed, &change);
        for s in &open {
            self.fill_outlet(s);
        }

        // --- Tell everyone ---
        let front = self.stack.borrow().len().wrapping_sub(1);
        if let Some(live) = self.stack.borrow().get(front).and_then(|e| e.live.as_ref()) {
            live.meta.raise();
        }
        *p.surfaces.borrow_mut() = next;
        self.publish_depth();
        self.publish_surfaces();
        self.sync_chrome();
        self.quiet_parked();
    }

    /// Put the base in the navigator's outlet, or the pushed screens in the
    /// native container.
    fn place_base(&self, before: &Before, pushed: &[u64], change: &Change<H::Node>) {
        let Some(&base) = pushed.last() else { return };
        let node = |id: u64| self.with_entry(id, |e| e.live.as_ref().map(|l| l.node.clone())).flatten();
        let moved = before.base != Some(base);
        let seat = self.with_entry(base, |e| e.seat.clone()).flatten();
        if let (true, Some(seat)) = (moved, &seat) {
            seat.move_to(Place::Outlet);
            #[cfg(feature = "robot")]
            seat.drawn_under.set(None);
        }
        if self.presenter.borrow().is_some() {
            self.place_pushed(&before.pushed, pushed, change);
        } else if moved {
            if let Some(node) = node(base) {
                self.reveal_node(Reveal::Reset, node);
            }
            // At mount the page is where the platform put it.
            if before.base.is_some() {
                self.scroll_to(self.with_entry(base, |e| e.scroll).unwrap_or((0.0, 0.0)));
            }
        }
        if let Some(seat) = seat {
            self.focus_arrived(seat.mounted());
        }
    }

    /// Bring the native container from holding `old` to holding `new`. It
    /// moves the way the user went when that is one step, and is otherwise
    /// handed the whole list.
    fn place_pushed(&self, old: &[u64], new: &[u64], change: &Change<H::Node>) {
        let nodes: Vec<H::Node> =
            new.iter().filter_map(|id| self.with_entry(*id, |e| e.live.as_ref().map(|l| l.node.clone())).flatten()).collect();
        let Some(top) = nodes.last().cloned() else { return };
        if old == new {
            return;
        }
        if old.is_empty() {
            for (at, node) in nodes.into_iter().enumerate() {
                self.reveal_node(if at == 0 { Reveal::Seat } else { Reveal::Push }, node);
            }
            return;
        }
        let step = if change.crossing {
            None
        } else if change.reset {
            Some(Reveal::Reset)
        } else if new.len() == old.len() + 1 && new.starts_with(old) {
            Some(Reveal::Push)
        } else if old.len() == new.len() + 1 && old.starts_with(new) {
            Some(Reveal::Pop)
        } else if new.len() == old.len() && new[..new.len() - 1] == old[..old.len() - 1] {
            Some(Reveal::Replace)
        } else {
            None
        };
        match step {
            Some(dir) => self.reveal_node(dir, top),
            None => {
                let nodes = nodes.into_iter().map(|n| Rc::new(n) as Rc<dyn Any>).collect();
                if let Some(handle) = self.presenter.borrow().as_ref() {
                    (handle.restack)(nodes);
                }
            }
        }
    }

    /// A moved screen is in place: give it back the focus it had.
    fn focus_arrived(&self, mounted: Mounted) {
        let p = self.presenting();
        let arrived = p.focus_in_move.borrow().as_ref().is_some_and(|(m, _)| *m == mounted);
        if arrived {
            p.focus.queue(p.focus_in_move.borrow_mut().take().map(|(_, saved)| saved));
        }
    }

    fn new_surface(&self, presenter: Presenter, enter: bool) -> Rc<Surface<H::Node>> {
        Rc::new(Surface {
            id: self.presenting().take_id(),
            presenter,
            enter: Cell::new(enter),
            entries: RefCell::new(Vec::new()),
            shown: RefCell::new(None),
            outlet: RefCell::new(None),
            holds: Cell::new(None),
            state: RefCell::new(SurfaceState {
                open: true,
                can_dismiss: true,
                depth: 1,
                keeps_open: false,
                chrome: ScreenChrome { rev: 0, options: None },
            }),
            signals: Cell::new(None),
            leaving: RefCell::new(None),
            due: Cell::new(false),
            openings: Cell::new(1),
            return_focus: RefCell::new(None),
            outlet_check: RefCell::new(None),
        })
    }

    /// Hold a popped screen in its surface while the exit plays.
    fn start_leaving(&self, s: &Rc<Surface<H::Node>>, entry: StackEntry<H::Node>, exit_ms: u32) {
        if let Some(seat) = &entry.seat {
            seat.on_show_in_surface.set(false);
        }
        let state = SurfaceState { open: false, ..s.state.borrow().clone() };
        if let Some(signals) = entry.seat.as_ref().and_then(|seat| *seat.signals.borrow()) {
            signals.set(state.clone());
        }
        s.set_state(state);
        let (weak, tick) = (Rc::downgrade(s), self.wiring().channel.tick);
        let timer = after_ms(i32::try_from(exit_ms).unwrap_or(i32::MAX), move || {
            // The driver finishes it, inside the flush.
            if let Some(s) = weak.upgrade() {
                s.due.set(true);
                if tick.is_alive() {
                    tick.update(|n| n + 1);
                }
            }
        });
        *s.leaving.borrow_mut() = Some(Leaving { entry, _timer: timer });
    }

    /// Unmount the surfaces whose exit is over.
    fn finish_left(&self) {
        let p = self.presenting();
        let due: Vec<Rc<Surface<H::Node>>> = p.surfaces.borrow().iter().filter(|s| s.due.get()).cloned().collect();
        if due.is_empty() {
            return;
        }
        p.surfaces.borrow_mut().retain(|s| !s.due.get());
        for s in &due {
            let left = s.leaving.borrow_mut().take();
            if let Some(left) = left {
                self.retire(left.entry);
            }
            self.empty_outlet(s);
            p.focus.queue(s.return_focus.borrow_mut().take());
        }
        self.publish_rows();
    }

    /// Tell the surfaces what they hold, and listen for Escape while one is
    /// open.
    fn publish_surfaces(&self) {
        let p = self.presenting();
        let plan = self.current_plan();
        let can_dismiss = !self.front_locked();
        let rev = self.chrome_rev.get() + 1;
        let open: Vec<Rc<Surface<H::Node>>> = p.surfaces.borrow().iter().filter(|s| s.is_open()).cloned().collect();
        for (s, (_, range)) in open.iter().zip(&plan.surfaces) {
            let chrome = ScreenChrome { rev, options: self.options_at(range.end - 1) };
            let keeps_open = self.keeps_open(&s.presenter, range);
            s.set_state(SurfaceState { open: true, can_dismiss, depth: range.len(), keeps_open, chrome });
        }
        let listener = (!open.is_empty()).then(escape_dismiss::listen);
        drop(p.escape.replace(listener));
        self.publish_rows();
    }

    /// The front screen's options, and each screen's own `Presented`. With
    /// every publish of the base's (`sync_chrome`), also on a step without
    /// surfaces: a pushed screen reads its `Presented` too.
    pub(super) fn sync_presented_chrome(&self, rev: u64) {
        let Some(p) = &self.presenting else { return };
        let plan = self.current_plan();
        let can_dismiss = !self.front_locked();
        let mut front = None;
        let stack_view = self.stack.borrow();
        let top = stack_view.len().wrapping_sub(1);
        for (at, e) in stack_view.iter().enumerate() {
            let chrome = ScreenChrome { rev, options: e.live.as_ref().and_then(|l| l.options.clone()) };
            front = Some(chrome.clone());
            let Some(seat) = &e.seat else { continue };
            let held = plan.surfaces.iter().find(|(_, range)| range.contains(&at));
            let surface = held.map(|(_, range)| range);
            seat.on_show_in_surface.set(surface.is_some_and(|range| range.end == at + 1));
            // A locked screen keeps Escape, which then does nothing.
            seat.passes_back.set(self.passes_back(e) && !(at == top && !can_dismiss));
            if let Some(signals) = *seat.signals.borrow() {
                signals.set(SurfaceState {
                    open: surface.is_some(),
                    can_dismiss,
                    depth: surface.map_or(1, |range| range.len()),
                    keeps_open: held.is_some_and(|(presenter, range)| self.keeps_open_in(&stack_view, presenter, range)),
                    chrome,
                });
            }
        }
        if let Some(front) = front {
            p.front_chrome.set(front);
        }
    }

    /// Whether closing the surface drawn by `presenter` over `range` would
    /// only bring the default back, or it shows the default, or Back from it
    /// leaves the stack (`Presented::keeps_open`).
    fn keeps_open(&self, presenter: &Presenter, range: &Range<usize>) -> bool {
        self.keeps_open_in(&self.stack.borrow(), presenter, range)
    }

    fn keeps_open_in(&self, stack: &[StackEntry<H::Node>], presenter: &Presenter, range: &Range<usize>) -> bool {
        let Some(d) = self.presenting().default.as_ref() else { return false };
        let Some(shows) = self.default_presenter() else { return false };
        let first = &stack[range.start];
        first.default
            || first.took_list
            || (*presenter == shows && range.start > 0 && d.is_list(&stack[range.start - 1].path))
    }

    fn publish_rows(&self) {
        let p = self.presenting();
        let rows: Vec<u64> = p.surfaces.borrow().iter().map(|s| s.id).collect();
        if !rows.is_empty() && p.slot.get() == Slot::Unplaced {
            p.slot.set(Slot::AfterLayout);
        }
        if p.slot.get() == Slot::AfterLayout {
            self.sync_own_rows(&rows);
        }
        p.rows.set(rows);
    }

    /// Drop an entry that left the stack, with its screen.
    fn retire(&self, mut entry: StackEntry<H::Node>) {
        if let Some(seat) = &entry.seat {
            seat.vacate();
        }
        release_and_drop(&self.backend, entry.live.take());
    }

    /// Drop the screen of an entry that stays (`Rebuild`).
    fn dispose(&self, at: usize) {
        let live = {
            let mut stack = self.stack.borrow_mut();
            let e = &mut stack[at];
            if e.live.is_some() {
                if let Some(seat) = &e.seat {
                    seat.vacate();
                }
            }
            e.live.take()
        };
        release_and_drop(&self.backend, live);
    }

    fn with_entry<R>(&self, id: u64, f: impl FnOnce(&mut StackEntry<H::Node>) -> R) -> Option<R> {
        self.stack.borrow_mut().iter_mut().find(|e| seat_id(e) == Some(id)).map(f)
    }
}

impl<N> Change<N> {
    fn none() -> Self {
        Self { crossing: false, forward: false, reset: false, removed: Vec::new() }
    }
}

fn seat_id<N>(entry: &StackEntry<N>) -> Option<u64> {
    entry.seat.as_ref().map(|s| s.id)
}

// ===========================================================================
// Surface outlets
// ===========================================================================

impl<H: NavCaps + 'static> StackShared<H> {
    /// Detach the screen in a surface's outlet.
    fn empty_outlet(&self, s: &Surface<H::Node>) {
        if s.holds.take().is_some() {
            if let Some(outlet) = s.outlet.borrow().as_ref() {
                self.backend.borrow_mut().clear_children(&outlet.node);
            }
        }
    }

    /// Insert the screen a surface shows into its outlet, once there is
    /// one.
    fn fill_outlet(&self, s: &Surface<H::Node>) {
        let shown = s.shown.borrow();
        let outlet = s.outlet.borrow();
        let (Some(shown), Some(outlet)) = (shown.as_ref(), outlet.as_ref()) else {
            // Not there yet, so its scroll goes nowhere rather than to the
            // page beneath.
            if let Some(shown) = shown.as_ref() {
                shown.seat.move_to(Place::Surface(None));
            }
            return;
        };
        if s.holds.get() == Some(shown.mounted) {
            return;
        }
        self.backend.borrow_mut().insert(&mut outlet.node.clone(), shown.node.clone());
        s.holds.set(Some(shown.mounted));
        shown.seat.move_to(Place::Surface(outlet.scroll.clone()));
        #[cfg(feature = "robot")]
        shown.seat.drawn_under.set(outlet.element);
        if let Some(scroller) = outlet.scroll.as_ref().filter(|_| self.scroll.offset().is_some()).and_then(|t| t.resolve()) {
            let (x, y) = shown.scroll;
            scroller.jump(x, y);
            if (x, y) != (0.0, 0.0) {
                // Again once the scroller has the screen's content size.
                let seat = Rc::downgrade(&shown.seat);
                let mounted = shown.mounted;
                H::after_next_layout_pass(Box::new(move || {
                    let still = seat.upgrade().is_some_and(|s| {
                        s.mounted() == mounted && matches!(&*s.place.borrow(), Place::Surface(Some(_)))
                    });
                    if still && scroller.offset() != (x, y) {
                        scroller.jump(x, y);
                    }
                }));
            }
        }
        self.focus_arrived(shown.mounted);
        H::schedule_layout_pass();
    }

    /// A presenter's outlet mounted. Returns its token.
    fn outlet_mounted(&self, s: &Surface<H::Node>, mut outlet: SurfaceOutlet<H::Node>) -> u64 {
        outlet.opening = s.openings.get();
        outlet.token = self.presenting().take_id();
        let token = outlet.token;
        let twice = s.outlet.borrow().as_ref().is_some_and(|old| old.opening == outlet.opening);
        if twice && cfg!(debug_assertions) {
            panic!(
                "a presenter placed `Presented::outlet()` twice at once (route `{}`): a screen has one node, \
                 so exactly one outlet can hold it",
                self.route_of(s)
            );
        }
        s.outlet_check.borrow_mut().take();
        // Beside an outlet that is still animating out: the screen goes in
        // the new one.
        self.empty_outlet(s);
        *s.outlet.borrow_mut() = Some(outlet);
        self.fill_outlet(s);
        token
    }

    fn route_of(&self, s: &Surface<H::Node>) -> &'static str {
        let id = s.shown.borrow().as_ref().map(|shown| shown.mounted.0);
        id.and_then(|id| self.with_entry(id, |e| e.route)).unwrap_or("?")
    }

    /// The element a presenter places for its screen.
    fn surface_outlet(&self, s: &Rc<Surface<H::Node>>) -> Element {
        // Screens of a navigator in a page scroller grow with their
        // content, so in a surface something has to scroll them.
        let grows = self.scroll.screens_are_scroll_content();
        let seat = OutletSeat { shared: self.wiring().shared.clone(), surface: Rc::downgrade(s), scrolls: grows };
        let hole = crate::builders::navigator_outlet().surface(Rc::new(seat)).build();
        if grows {
            crate::builders::scroll_view().style(outlet_default_style(false)).child(hole).build()
        } else {
            hole
        }
    }
}

/// Leads an outlet back to its surface.
struct OutletSeat<H: NavCaps + 'static> {
    shared: Weak<StackShared<H>>,
    surface: Weak<Surface<H::Node>>,
    /// The outlet sits in a scroll view made for it.
    scrolls: bool,
}

/// Connect a surface's mounted outlet (`node`) to it, for as long as the
/// outlet is mounted.
pub(super) fn seat_surface_outlet<H: NavCaps + 'static>(backend: &Rc<RefCell<H>>, node: &H::Node, seat: Rc<dyn Any>) {
    let backend = backend.clone();
    let Ok(seat) = seat.downcast::<OutletSeat<H>>() else { return };
    let (Some(shared), Some(surface)) = (seat.shared.upgrade(), seat.surface.upgrade()) else { return };
    let token = shared.outlet_mounted(
        &surface,
        SurfaceOutlet {
            token: 0,
            node: node.clone(),
            scroll: seat.scrolls.then(nav_scroll::innermost).flatten(),
            opening: 0,
            #[cfg(feature = "robot")]
            element: crate::robot::current_parent(),
        },
    );
    // Before the host frees the outlet's subtree: the screen in it may be
    // alive and on its way to another outlet.
    let surface = Rc::downgrade(&surface);
    crate::style_attach::on_teardown(move || {
        let Some(surface) = surface.upgrade() else { return };
        if surface.outlet.borrow().as_ref().map(|o| o.token) != Some(token) {
            return;
        }
        let outlet = surface.outlet.borrow_mut().take();
        if let Some(shown) = surface.shown.borrow().as_ref() {
            shown.seat.move_to(Place::Surface(None));
        }
        if let (Some(outlet), Some(_)) = (outlet, surface.holds.take()) {
            match backend.try_borrow_mut() {
                Ok(mut b) => b.clear_children(&outlet.node),
                Err(_) => {
                    let backend = backend.clone();
                    runtime_shared::schedule_microtask(move || {
                        if let Ok(mut b) = backend.try_borrow_mut() {
                            b.clear_children(&outlet.node);
                        }
                    });
                }
            }
        }
    });
}

// ===========================================================================
// The slot
// ===========================================================================

impl<H: NavCaps + 'static> StackShared<H> {
    /// `StackNav::presented`.
    pub(super) fn slot_builder(self: &Rc<Self>) -> Rc<dyn Fn() -> Element> {
        if self.presenting.is_none() {
            return Rc::new(|| runtime_scene::fragment(Vec::new()));
        }
        let weak = Rc::downgrade(self);
        Rc::new(move || slot_element(weak.clone()))
    }

    /// Mount and unmount surfaces after a layout that placed no slot. A new
    /// surface is the topmost, so it goes last.
    fn sync_own_rows(&self, rows: &[u64]) {
        let p = self.presenting();
        let gone: Vec<(u64, Realized<H::Node>)> = p.own_rows.borrow_mut().extract_if(.., |(id, _)| !rows.contains(id)).collect();
        for (_, row) in gone {
            let nodes = row.collect_nodes();
            nodes.iter().for_each(|node| self.backend.borrow_mut().remove_child(&p.root, node));
            drop(row);
            nodes.iter().for_each(|node| self.backend.borrow_mut().release_subtree(node));
        }
        let Some(shared) = self.wiring().shared.upgrade() else { return };
        for id in rows {
            if p.own_rows.borrow().iter().any(|(mounted, _)| mounted == id) {
                continue;
            }
            let mount = || {
                // The context the slot would have had: beside the outlet.
                let frame = self.outlet_frame.borrow().clone();
                let _context = frame.unwrap_or_else(runtime_world::context_frame).install();
                runtime_scene::isolated(|| realize(&self.backend, &self.registry, shared.surface_row(*id)))
            };
            #[cfg(feature = "robot")]
            let row = crate::robot::with_captured_parent(&p.robot_at_root, mount);
            #[cfg(not(feature = "robot"))]
            let row = mount();
            for node in row.collect_nodes() {
                self.backend.borrow_mut().insert(&mut p.root.clone(), node);
            }
            p.own_rows.borrow_mut().push((*id, row));
        }
    }

    /// Build one surface: the row owns its signals and provides its
    /// `Presented`.
    fn surface_row(self: &Rc<Self>, id: u64) -> Element {
        let found = self.presenting().surfaces.borrow().iter().find(|s| s.id == id).cloned();
        let Some(s) = found else { return runtime_scene::fragment(Vec::new()) };
        component_scope(|| {
            let signals = SurfaceSignals::new(s.state.borrow().clone());
            s.signals.set(Some(signals));
            let entry: Rc<dyn Fn() -> Option<u64>> = {
                let s = Rc::downgrade(&s);
                Rc::new(move || s.upgrade()?.entries.borrow().first().copied())
            };
            let outlet: Rc<dyn Fn() -> Element> = {
                let (shared, s) = (Rc::downgrade(self), Rc::downgrade(&s));
                Rc::new(move || match (shared.upgrade(), s.upgrade()) {
                    (Some(shared), Some(s)) => shared.surface_outlet(&s),
                    _ => runtime_scene::fragment(Vec::new()),
                })
            };
            let presented = self.presented(signals, s.enter.take(), entry, outlet);
            provide(presented.clone());
            self.expect_outlet(&s);
            s.presenter.build(presented)
        })
    }

    /// Report a presenter that never places its outlet: the screen is
    /// mounted and nowhere to be seen.
    fn expect_outlet(self: &Rc<Self>, s: &Rc<Surface<H::Node>>) {
        if !runtime_shared::scheduling::is_scheduler_installed() {
            return;
        }
        let (shared, surface) = (Rc::downgrade(self), Rc::downgrade(s));
        *s.outlet_check.borrow_mut() = Some(after_ms(OUTLET_GRACE_MS, move || {
            let (Some(shared), Some(s)) = (shared.upgrade(), surface.upgrade()) else { return };
            if s.is_open() && s.outlet.borrow().is_none() {
                runtime_shared::logging::log(
                    runtime_shared::logging::LogLevel::Warn,
                    &format!(
                        "the presenter of route `{}` placed no `Presented::outlet()`, so its screen isn't visible",
                        shared.route_of(&s)
                    ),
                );
            }
        }));
    }
}

/// The surfaces, as a region with no box of its own.
fn slot_element<H: NavCaps + 'static>(shared: Weak<StackShared<H>>) -> Element {
    let rows = shared.clone();
    runtime_scene::keyed(
        move || {
            let Some(shared) = rows.upgrade() else { return Vec::new() };
            let p = shared.presenting();
            match p.slot.get() {
                Slot::Unplaced => p.slot.set(Slot::Layout),
                Slot::Layout => {}
                Slot::AfterLayout => {
                    runtime_shared::logging::log(
                        runtime_shared::logging::LogLevel::Warn,
                        "a stack's `presented` slot mounted after its first surface opened, and stays empty: \
                         place it where it is there from the start",
                    );
                    return Vec::new();
                }
            }
            p.rows.get()
        },
        |id| *id,
        move |id| match shared.upgrade() {
            Some(shared) => shared.surface_row(id),
            None => runtime_scene::fragment(Vec::new()),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUSH: Option<char> = None;

    fn at(over: &[Option<char>]) -> (usize, Vec<(char, Range<usize>)>) {
        let plan = plan(over);
        (plan.base, plan.surfaces)
    }

    #[test]
    fn a_stack_of_pushes_has_its_top_as_base() {
        assert_eq!(at(&[PUSH]), (0, vec![]));
        assert_eq!(at(&[PUSH, PUSH, PUSH]), (2, vec![]));
        assert_eq!(plan::<char>(&[]), Plan { base: 0, surfaces: vec![] });
    }

    #[test]
    fn the_root_is_a_base_whatever_its_route_says() {
        assert_eq!(at(&[Some('m')]), (0, vec![]));
        assert_eq!(at(&[Some('m'), Some('m')]), (0, vec![('m', 1..2)]));
    }

    #[test]
    fn consecutive_entries_of_one_presenter_share_a_surface() {
        assert_eq!(at(&[PUSH, Some('m'), Some('m')]), (0, vec![('m', 1..3)]));
        assert_eq!(at(&[PUSH, Some('m'), Some('d'), Some('m')]), (0, vec![('m', 1..2), ('d', 2..3), ('m', 3..4)]));
    }

    #[test]
    fn a_push_above_a_surface_is_the_new_base() {
        assert_eq!(at(&[PUSH, Some('m'), PUSH]), (2, vec![]));
        assert_eq!(at(&[PUSH, Some('m'), PUSH, Some('m')]), (2, vec![('m', 3..4)]));
        let deep = plan(&[PUSH, Some('m'), PUSH, Some('m'), Some('d')]);
        assert_eq!(deep.visible().collect::<Vec<_>>(), [2, 3, 4]);
    }
}
