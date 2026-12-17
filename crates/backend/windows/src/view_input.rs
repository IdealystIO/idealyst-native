//! Per-view raw input: `on_touch`, `on_wheel` and `on_hover` for painted
//! nodes.
//!
//! Views have no HWNDs, so every mouse message lands on the host window.
//! The host forwards them here; each one is routed along the hit chain
//! (`scene::hit_chain`: the target, then its ancestors) per the
//! framework's dispatch model (`runtime_shared::touch`):
//!
//! - **Touch.** The mouse is one pointer (`TouchId` [`MOUSE_TOUCH`]); the
//!   button that pressed is reported through `pointer_button()`, so
//!   recognizers ignore a right or middle press as they do elsewhere.
//!   A press offers `Began` to each handler on the chain, deepest first,
//!   until one consumes; that handler keeps the gesture. The host takes
//!   mouse capture for it, which is what keeps `Moved` / `Ended` arriving
//!   once the drag leaves the view or the window (UIKit `touchesMoved:`,
//!   AppKit `mouseDragged:` and web `setPointerCapture` give the same). A
//!   lost capture (another window took it, Alt-Tab) ends the gesture as
//!   `Cancelled`. Unpressed motion is `Hovered`, bubbled the same way. A
//!   pressable on the chain below a handler owns the press: the chain
//!   stops there, as on macOS where the pressable's `mouseDown:` does not
//!   call `super`.
//! - **Press-down pressables.** A primary press whose nearest pressable
//!   is down-mode (`PressActivation::Down`) fires it right there, once no
//!   touch handler below it took the press. The press then belongs to it:
//!   [`mouse_up`] reports the release as handled, so the host's release
//!   routing fires no pressable for it wherever it lands (on a menu item
//!   the press just opened, on a release-mode ancestor), and the host
//!   holds capture until it arrives. A secondary or middle press fires
//!   nothing.
//! - **Wheel.** Offered deepest first until one consumes; a consumed tick
//!   does not also scroll a scroll view (web `preventDefault`). Ctrl+wheel,
//!   which is also what a precision touchpad pinch sends to a window
//!   without DirectManipulation, is [`WheelKind::Zoom`].
//! - **Hover.** Every node on the chain with a handler is hovered (nested
//!   views stay hovered as the pointer moves into a child, like
//!   `mouseenter`); enter / leave fire on the difference. The host calls
//!   [`mouse_left`] on `WM_MOUSELEAVE`.
//! - **Interaction states.** Nodes whose sheet has `state hovered` /
//!   `state pressed` variants get a setter through
//!   `StyleOps::attach_states`; this backend has no pseudo-class layer, so
//!   nothing lights those variants unless these entry points flip the bits.
//!   `HOVERED` follows the hover rule above. `PRESSED` is set on every
//!   stateful node on the chain when the primary button goes down and
//!   cleared on its release (or a lost capture) wherever the pointer is —
//!   CSS `:active` semantics, ancestors included. The host keeps mouse
//!   capture while a press is held ([`holds_capture`]) so a release outside
//!   the window still clears it; without that the node would stay pressed.
//!
//! - **File drop.** An OS file drag over the window (`crate::file_drop`,
//!   the window's `IDropTarget`) offers `Entered` along the chain, deepest
//!   first, on every move; the first view that accepts is the target, and a
//!   view that stops being it gets `Exited` (after the new one's `Entered`,
//!   as web's `dragenter` precedes `dragleave`). The release delivers
//!   `Dropped` to the target only.
//!
//! Handlers write signals whose effects re-borrow the backend, so every
//! entry point collects what to call under a short borrow and calls it
//! after releasing. A backend already borrowed (a handler re-entering the
//! message loop) drops the message rather than panicking.
//!
//! Positions are LOGICAL pixels (the host passes device pixels, as the
//! message carries them).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

use runtime_shared::{
    DroppedFile, FileDropEvent, FileDropHandler, FileDropPhase, set_pointer_button, set_pointer_modifiers, HoverHandler, PointerButton, PointerModifiers,
    StateBits, TouchEvent, TouchHandler, TouchId, TouchPhase, TouchPoint, TouchResponse, WheelEvent,
    WheelHandler, WheelKind,
};

use crate::{scene, NodeKind, WindowsBackend};

/// A node's interaction-state setter (`StyleOps::attach_states`).
pub(crate) type StateSetter = std::rc::Rc<dyn Fn(StateBits, bool)>;

/// The mouse's touch id: one pointer, so one id for every gesture.
pub const MOUSE_TOUCH: TouchId = TouchId(0);

/// Logical pixels one wheel unit scrolls (`WHEEL_DELTA` = 120 units per
/// notch → 40 px, the OS's three-line default). The same conversion the
/// host uses for scroll views, so a wheel handler sees the distance a
/// scroll view would have moved.
pub const WHEEL_PX_PER_UNIT: f32 = 40.0 / 120.0;

/// Handler tables + gesture state, owned by the backend.
#[derive(Default)]
pub(crate) struct ViewInput {
    pub(crate) touch: HashMap<u64, TouchHandler>,
    pub(crate) wheel: HashMap<u64, WheelHandler>,
    pub(crate) hover: HashMap<u64, HoverHandler>,
    /// `on_focus` (focus-within) handlers, by node. Fired from a text
    /// field's `EN_SETFOCUS` / `EN_KILLFOCUS` for the field and every
    /// ancestor (`WindowsBackend::focus_within_chain`). Painted views and
    /// pressables are not keyboard-focusable on this backend, so only the
    /// native fields inside a view report.
    pub(crate) focus: HashMap<u64, runtime_shared::FocusWithinHandler>,
    pub(crate) file_drop: HashMap<u64, FileDropHandler>,
    /// The view that accepted the OS file drag currently over the window.
    drag_target: Option<u64>,
    /// The handler that consumed the current press.
    active: Option<ActiveTouch>,
    /// Handlers that OBSERVE the current primary press (answered its
    /// `Began` with `TouchResponse::observe`), deepest first. They hear
    /// each later event before `active` and may take the press over
    /// ([`route_observers`]); the rule is `runtime_shared::touch::router`'s.
    observers: Vec<ActiveTouch>,
    /// The current primary press fired a down-mode pressable, so its
    /// release fires nothing. Set by every primary down (`false` when it
    /// fired none), cleared by the primary release; deliberately kept
    /// through a lost capture, so a release that still reaches the window
    /// cannot fire a pressable for a press that already fired one.
    down_press: bool,
    /// Nodes currently hovered (with a hover handler).
    hovered: Vec<u64>,
    /// Interaction-state setters, by node.
    pub(crate) states: HashMap<u64, StateSetter>,
    /// Stateful nodes whose `HOVERED` bit is set.
    state_hovered: Vec<u64>,
    /// Stateful nodes whose `PRESSED` bit is set.
    state_pressed: Vec<u64>,
}

struct ActiveTouch {
    node: u64,
    handler: TouchHandler,
    /// The button that started the gesture: every event of the gesture
    /// reports it, and only its release ends it.
    button: PointerButton,
}

impl ViewInput {
    /// A node left the tree: drop its handlers. An in-flight gesture on it
    /// is cancelled by the next event that finds the node gone.
    pub(crate) fn forget(&mut self, id: u64) {
        self.touch.remove(&id);
        self.wheel.remove(&id);
        self.hover.remove(&id);
        self.focus.remove(&id);
        self.file_drop.remove(&id);
        if self.drag_target == Some(id) {
            self.drag_target = None;
        }
        self.hovered.retain(|h| *h != id);
        self.states.remove(&id);
        self.state_hovered.retain(|h| *h != id);
        self.state_pressed.retain(|h| *h != id);
    }
}

/// A touch handler on the hit chain, gathered under one borrow.
struct Target {
    node: u64,
    handler: TouchHandler,
    origin: (f32, f32),
}

fn timestamp_ns() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn touch_event(phase: TouchPhase, point: (f32, f32), origin: (f32, f32)) -> TouchEvent {
    TouchEvent {
        id: MOUSE_TOUCH,
        phase,
        position: TouchPoint::new(point.0 - origin.0, point.1 - origin.1),
        window_position: TouchPoint::new(point.0, point.1),
        timestamp_ns: timestamp_ns(),
        force: None,
    }
}

/// Calls `handler` with the button and modifiers the dispatch model's side
/// channels report (`pointer_button()`, `pointer_modifiers()`).
fn deliver(handler: &TouchHandler, ev: &TouchEvent, button: PointerButton, mods: PointerModifiers) -> TouchResponse {
    set_pointer_button(button);
    set_pointer_modifiers(mods);
    handler(ev)
}

/// Touch handlers on the chain under `point`, deepest first. With
/// `stop_at_pressable`, a pressable below every remaining handler ends
/// the list (it owns presses).
fn touch_targets(b: &WindowsBackend, point: (f32, f32), stop_at_pressable: bool) -> Vec<Target> {
    let mut out = Vec::new();
    for n in scene::hit_chain(b, point.0, point.1) {
        if let Some(h) = b.view_input.touch.get(&n.id) {
            out.push(Target { node: n.id, handler: h.clone(), origin: n.origin });
        } else if stop_at_pressable
            && matches!(b.nodes.get(&n.id).map(|m| &m.kind), Some(NodeKind::View(v)) if v.on_click.is_some())
        {
            break;
        }
    }
    out
}

/// A mouse button went down at device `(x, y)`. Returns whether the host
/// should capture the mouse: a handler took the press (its gesture keeps
/// reporting until the release), or the primary button set `PRESSED` on a
/// stateful node (the release must arrive to clear it). Whether a handler
/// took the press — the host then fires no pressable on the left release —
/// is [`mouse_up`]'s answer. A second button pressed during a gesture is
/// not a new gesture (one pointer, one gesture).
pub fn mouse_down(
    cell: &RefCell<WindowsBackend>,
    x: f32,
    y: f32,
    button: PointerButton,
    mods: PointerModifiers,
) -> bool {
    let Ok(b) = cell.try_borrow() else { return false };
    if b.view_input.active.is_some() {
        return false;
    }
    let point = b.dpi.point_to_logical(x, y);
    let targets = touch_targets(&b, point, true);
    let chain = chain_ids(&b, point);
    let primary = button == PointerButton::Primary;
    let on_down = if primary { scene::pressable_down_at(&b, point.0, point.1) } else { None };
    drop(b);
    if primary {
        // A press on or inside a focusable view focuses it.
        crate::focus_view::press(cell, &chain);
    }
    if primary {
        set_down_press(cell, false);
    }
    let pressed = primary && press_states(cell, &chain);
    if primary {
        // Observers a lost release left behind hear their press cancelled.
        cancel_observers(cell, point, mods);
    }
    let mut observers = Vec::new();
    for t in targets {
        let r = deliver(&t.handler, &touch_event(TouchPhase::Began, point, t.origin), button, mods);
        if r.consumed {
            if let Ok(mut b) = cell.try_borrow_mut() {
                b.view_input.active = Some(ActiveTouch { node: t.node, handler: t.handler, button });
                b.view_input.observers = observers;
            }
            return true;
        }
        if primary && r.observes() {
            observers.push(ActiveTouch { node: t.node, handler: t.handler, button });
        }
    }
    // Nobody owns the press: observers still hear it, so the release must
    // reach the window (capture).
    let observed = !observers.is_empty();
    if let Ok(mut b) = cell.try_borrow_mut() {
        b.view_input.observers = observers;
    }
    if let Some(on_press) = on_down {
        // Mark the press before firing: the handler may re-enter the
        // message loop, and its release must already be owned.
        set_down_press(cell, true);
        on_press();
        return true;
    }
    pressed || observed
}

/// Offer a later event of the primary press to its observers, deepest
/// first. The first that consumes takes the press over: the owner and the
/// other observers get `Cancelled`, a held `PRESSED` is released, and the
/// taker becomes the active gesture (unless the event ends the press).
/// Returns whether that happened, so the caller delivers the event nowhere
/// else.
fn route_observers(cell: &RefCell<WindowsBackend>, phase: TouchPhase, point: (f32, f32), mods: PointerModifiers) -> bool {
    let Ok(mut b) = cell.try_borrow_mut() else { return false };
    if b.view_input.observers.is_empty() {
        return false;
    }
    let ends = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
    // Out of the backend while handlers run: they may re-enter it.
    let observers = std::mem::take(&mut b.view_input.observers);
    let origins: Vec<Option<(f32, f32)>> = observers.iter().map(|o| scene::window_origin(&b, o.node)).collect();
    drop(b);
    let mut taker = None;
    for (k, o) in observers.iter().enumerate() {
        let origin = origins[k].unwrap_or((0.0, 0.0));
        let r = deliver(&o.handler, &touch_event(phase, point, origin), o.button, mods);
        if r.consumed && phase != TouchPhase::Cancelled {
            taker = Some(k);
            break;
        }
    }
    let Some(k) = taker else {
        if !ends {
            if let Ok(mut b) = cell.try_borrow_mut() {
                b.view_input.observers = observers;
            }
        }
        return false;
    };
    end_gesture(cell, TouchPhase::Cancelled, Some(point), mods);
    release_pressed(cell);
    let mut observers = observers;
    let taker = observers.remove(k);
    let mut rest_origins = origins;
    rest_origins.remove(k);
    for (o, origin) in observers.iter().zip(rest_origins) {
        let ev = touch_event(TouchPhase::Cancelled, point, origin.unwrap_or((0.0, 0.0)));
        deliver(&o.handler, &ev, o.button, mods);
    }
    if !ends {
        if let Ok(mut b) = cell.try_borrow_mut() {
            b.view_input.active = Some(taker);
        }
    }
    true
}

/// Sends `Cancelled` to every observer of the press and forgets them.
fn cancel_observers(cell: &RefCell<WindowsBackend>, point: (f32, f32), mods: PointerModifiers) {
    route_observers(cell, TouchPhase::Cancelled, point, mods);
}

fn set_down_press(cell: &RefCell<WindowsBackend>, on: bool) {
    if let Ok(mut b) = cell.try_borrow_mut() {
        b.view_input.down_press = on;
    }
}

/// Ids on the hit chain under the logical `point`, deepest first.
fn chain_ids(b: &WindowsBackend, point: (f32, f32)) -> Vec<u64> {
    scene::hit_chain(b, point.0, point.1).into_iter().map(|n| n.id).collect()
}

/// Sets `PRESSED` on every stateful node in `chain` (releasing any press
/// still held — a release the host never saw). Returns whether any node
/// is now pressed.
fn press_states(cell: &RefCell<WindowsBackend>, chain: &[u64]) -> bool {
    release_pressed(cell);
    let Ok(mut b) = cell.try_borrow_mut() else { return false };
    let vi = &mut b.view_input;
    let ids: Vec<u64> = chain.iter().copied().filter(|id| vi.states.contains_key(id)).collect();
    let setters: Vec<StateSetter> = ids.iter().filter_map(|id| vi.states.get(id).cloned()).collect();
    vi.state_pressed = ids;
    drop(b);
    for s in &setters {
        s(StateBits::PRESSED, true);
    }
    !setters.is_empty()
}

/// Clears `PRESSED` on every node holding it.
fn release_pressed(cell: &RefCell<WindowsBackend>) {
    let Ok(mut b) = cell.try_borrow_mut() else { return };
    let vi = &mut b.view_input;
    let ids = std::mem::take(&mut vi.state_pressed);
    let setters: Vec<StateSetter> = ids.iter().filter_map(|id| vi.states.get(id).cloned()).collect();
    drop(b);
    for s in setters {
        s(StateBits::PRESSED, false);
    }
}

/// Whether the host must keep mouse capture: a handler's gesture is in
/// progress, or a press is held on a stateful node. The host releases
/// capture after a button up only when this is `false`.
pub fn holds_capture(cell: &RefCell<WindowsBackend>) -> bool {
    cell.try_borrow()
        .map(|b| {
            b.view_input.active.is_some()
                || !b.view_input.observers.is_empty()
                || b.view_input.down_press
                || !b.view_input.state_pressed.is_empty()
        })
        .unwrap_or(false)
}

/// The mouse moved to device `(x, y)`. During a gesture this is its
/// `Moved`; otherwise `Hovered` plus hover enter / leave.
pub fn mouse_moved(cell: &RefCell<WindowsBackend>, x: f32, y: f32, mods: PointerModifiers) {
    let Ok(b) = cell.try_borrow() else { return };
    let point = b.dpi.point_to_logical(x, y);
    let observed = !b.view_input.observers.is_empty();
    drop(b);
    if observed && route_observers(cell, TouchPhase::Moved, point, mods) {
        return;
    }
    let Ok(b) = cell.try_borrow() else { return };
    if let Some(a) = &b.view_input.active {
        let (handler, button) = (a.handler.clone(), a.button);
        let origin = scene::window_origin(&b, a.node);
        drop(b);
        match origin {
            Some(origin) => {
                deliver(&handler, &touch_event(TouchPhase::Moved, point, origin), button, mods);
            }
            None => end_gesture(cell, TouchPhase::Cancelled, Some(point), mods),
        }
        return;
    }
    if observed {
        // A press is in flight (only observed): its motion is not hover.
        return;
    }
    let targets = touch_targets(&b, point, false);
    let chain = chain_ids(&b, point);
    drop(b);
    update_hover(cell, &chain);
    for t in targets {
        let ev = touch_event(TouchPhase::Hovered, point, t.origin);
        if deliver(&t.handler, &ev, PointerButton::Primary, mods).consumed {
            break;
        }
    }
}

/// A mouse button came up at device `(x, y)`. The primary button's release
/// clears `PRESSED`. Returns whether the press was already handled — it
/// ended a gesture a handler had taken, or it is the release of a press
/// that fired a down-mode pressable — so the host fires no pressable. The
/// release of a button that did not start the gesture changes no gesture.
pub fn mouse_up(
    cell: &RefCell<WindowsBackend>,
    x: f32,
    y: f32,
    button: PointerButton,
    mods: PointerModifiers,
) -> bool {
    let Ok(b) = cell.try_borrow() else { return false };
    let point = b.dpi.point_to_logical(x, y);
    drop(b);
    // Observers of the primary press hear its release first; one that
    // consumes it takes the press, so no pressable fires either.
    if button == PointerButton::Primary && route_observers(cell, TouchPhase::Ended, point, mods) {
        if let Ok(mut b) = cell.try_borrow_mut() {
            b.view_input.down_press = false;
        }
        return true;
    }
    let Ok(b) = cell.try_borrow() else { return false };
    let ends = b.view_input.active.as_ref().is_some_and(|a| a.button == button);
    drop(b);
    let mut fired_on_down = false;
    if button == PointerButton::Primary {
        if let Ok(mut b) = cell.try_borrow_mut() {
            fired_on_down = std::mem::take(&mut b.view_input.down_press);
        }
        release_pressed(cell);
    }
    if ends {
        end_gesture(cell, TouchPhase::Ended, Some(point), mods);
    }
    ends || fired_on_down
}

/// The host lost mouse capture mid-gesture (`WM_CAPTURECHANGED`): the
/// gesture ends as `Cancelled` and a held press is released (the release
/// itself will go to whoever took capture). A no-op after [`mouse_up`]
/// already ended both (releasing capture there sends the same message).
pub fn capture_lost(cell: &RefCell<WindowsBackend>) {
    // The message carries no position; a cancel is not coordinate-sensitive.
    cancel_observers(cell, (0.0, 0.0), PointerModifiers::default());
    end_gesture(cell, TouchPhase::Cancelled, None, PointerModifiers::default());
    release_pressed(cell);
}

/// Clears the active gesture, then reports `phase` to its handler,
/// measured from the node's current origin. `point` = `None` (no pointer
/// position with the message) reports the node's origin; a node that is
/// gone turns the phase into `Cancelled`.
fn end_gesture(cell: &RefCell<WindowsBackend>, phase: TouchPhase, point: Option<(f32, f32)>, mods: PointerModifiers) {
    let Ok(mut b) = cell.try_borrow_mut() else { return };
    let Some(a) = b.view_input.active.take() else { return };
    let origin = scene::window_origin(&b, a.node);
    drop(b);
    let (phase, origin) = match origin {
        Some(o) => (phase, o),
        None => (TouchPhase::Cancelled, (0.0, 0.0)),
    };
    let point = point.unwrap_or(origin);
    deliver(&a.handler, &touch_event(phase, point, origin), a.button, mods);
}

/// The pointer left the window (`WM_MOUSELEAVE`): every hovered node
/// leaves. That includes moving onto a child control (an edit, a native
/// button): Windows sends the host `WM_MOUSELEAVE` then, and the painted
/// scene has nothing under the pointer any more.
pub fn mouse_left(cell: &RefCell<WindowsBackend>) {
    update_hover(cell, &[]);
}

/// Hover the nodes of `chain` (the hit chain under the pointer, deepest
/// first): `on_hover` handlers and `HOVERED` bits enter / leave on the
/// difference from the previous chain.
fn update_hover(cell: &RefCell<WindowsBackend>, chain: &[u64]) {
    let Ok(mut b) = cell.try_borrow_mut() else { return };
    let vi = &mut b.view_input;
    let (left, entered) = rehover(&mut vi.hovered, chain, &vi.hover);
    let (s_left, s_entered) = rehover(&mut vi.state_hovered, chain, &vi.states);
    drop(b);
    for h in left {
        h(false);
    }
    for s in s_left {
        s(StateBits::HOVERED, false);
    }
    for h in entered {
        h(true);
    }
    for s in s_entered {
        s(StateBits::HOVERED, true);
    }
}

/// Replaces `hovered` with the nodes of `chain` that have an entry in
/// `table`; returns the entries of the nodes that left and that entered.
fn rehover<H: Clone>(hovered: &mut Vec<u64>, chain: &[u64], table: &HashMap<u64, H>) -> (Vec<H>, Vec<H>) {
    let now: Vec<u64> = chain.iter().copied().filter(|id| table.contains_key(id)).collect();
    let before = std::mem::replace(hovered, now.clone());
    let pick = |from: &[u64], not_in: &[u64]| -> Vec<H> {
        from.iter().filter(|id| !not_in.contains(id)).filter_map(|id| table.get(id).cloned()).collect()
    };
    (pick(&before, &now), pick(&now, &before))
}

fn drop_event(phase: FileDropPhase, point: (f32, f32), origin: (f32, f32)) -> FileDropEvent {
    FileDropEvent { phase, position: TouchPoint::new(point.0 - origin.0, point.1 - origin.1) }
}

/// An OS file drag entered or moved to device `(x, y)`. Returns whether a
/// view accepts it there (the drop target then shows the copy cursor).
pub fn drag_moved(cell: &RefCell<WindowsBackend>, x: f32, y: f32) -> bool {
    let Ok(b) = cell.try_borrow() else { return false };
    let point = b.dpi.point_to_logical(x, y);
    let targets: Vec<(u64, FileDropHandler, (f32, f32))> = scene::hit_chain(&b, point.0, point.1)
        .into_iter()
        .filter_map(|n| b.view_input.file_drop.get(&n.id).map(|h| (n.id, h.clone(), n.origin)))
        .collect();
    drop(b);
    let mut accepted = None;
    for (id, h, origin) in targets {
        if h(&drop_event(FileDropPhase::Entered, point, origin)).consumed {
            accepted = Some(id);
            break;
        }
    }
    let previous = match cell.try_borrow_mut() {
        Ok(mut b) => std::mem::replace(&mut b.view_input.drag_target, accepted),
        Err(_) => return accepted.is_some(),
    };
    if previous.is_some() && previous != accepted {
        exit_drag_target(cell, previous);
    }
    accepted.is_some()
}

/// The OS file drag left the window, or was dropped somewhere nothing
/// accepted it: the target gets `Exited`.
pub fn drag_left(cell: &RefCell<WindowsBackend>) {
    let previous = match cell.try_borrow_mut() {
        Ok(mut b) => b.view_input.drag_target.take(),
        Err(_) => return,
    };
    exit_drag_target(cell, previous);
}

fn exit_drag_target(cell: &RefCell<WindowsBackend>, id: Option<u64>) {
    let Some(id) = id else { return };
    let Ok(b) = cell.try_borrow() else { return };
    let handler = b.view_input.file_drop.get(&id).cloned();
    let origin = scene::window_origin(&b, id).unwrap_or((0.0, 0.0));
    drop(b);
    if let Some(h) = handler {
        h(&drop_event(FileDropPhase::Exited, origin, origin));
    }
}

/// Files were released at device `(x, y)`. The view that accepted the drag
/// gets `Dropped`; returns whether there was one. An empty `files` (a drag
/// of nothing with a local path) ends the drag as `Exited` instead.
pub fn dropped(cell: &RefCell<WindowsBackend>, x: f32, y: f32, files: Vec<DroppedFile>) -> bool {
    if files.is_empty() {
        drag_left(cell);
        return false;
    }
    let Ok(mut b) = cell.try_borrow_mut() else { return false };
    let point = b.dpi.point_to_logical(x, y);
    let Some(id) = b.view_input.drag_target.take() else { return false };
    let handler = b.view_input.file_drop.get(&id).cloned();
    let origin = scene::window_origin(&b, id);
    drop(b);
    match (handler, origin) {
        (Some(h), Some(origin)) => {
            h(&drop_event(FileDropPhase::Dropped(files), point, origin));
            true
        }
        _ => false,
    }
}

/// One wheel message at device `(x, y)` (client coordinates). `units` is
/// the signed `WHEEL_DELTA` count as the message carries it: positive =
/// away from the user for `WM_MOUSEWHEEL`, right for `WM_MOUSEHWHEEL`.
/// Returns whether a handler consumed it (the host then skips scroll-view
/// scrolling).
pub fn wheel(
    cell: &RefCell<WindowsBackend>,
    x: f32,
    y: f32,
    units: f32,
    horizontal: bool,
    mods: PointerModifiers,
) -> bool {
    let Ok(b) = cell.try_borrow() else { return false };
    let point = b.dpi.point_to_logical(x, y);
    let targets: Vec<(WheelHandler, (f32, f32))> = scene::hit_chain(&b, point.0, point.1)
        .into_iter()
        .filter_map(|n| b.view_input.wheel.get(&n.id).map(|h| (h.clone(), n.origin)))
        .collect();
    drop(b);
    if targets.is_empty() {
        return false;
    }
    let (kind, delta_x, delta_y, scale) = wheel_values(units, horizontal, mods.ctrl);
    for (h, origin) in targets {
        let ev = WheelEvent {
            kind,
            delta_x,
            delta_y,
            scale,
            rotation: 0.0,
            position: TouchPoint::new(point.0 - origin.0, point.1 - origin.1),
            window_position: TouchPoint::new(point.0, point.1),
            timestamp_ns: timestamp_ns(),
        };
        let r: TouchResponse = h(&ev);
        if r.consumed || r.claim {
            return true;
        }
    }
    false
}

/// `(kind, delta_x, delta_y, scale)` for a wheel message. Deltas follow
/// web's sign (positive = scroll down / right), so a notch toward the user
/// is `delta_y > 0`; with Ctrl held it is a zoom out.
pub(crate) fn wheel_values(units: f32, horizontal: bool, ctrl: bool) -> (WheelKind, f32, f32, f32) {
    if horizontal {
        return (WheelKind::Scroll, units * WHEEL_PX_PER_UNIT, 0.0, 1.0);
    }
    let dy = -units * WHEEL_PX_PER_UNIT;
    if ctrl {
        (WheelKind::Zoom, 0.0, 0.0, runtime_shared::wheel::zoom_scale_from_wheel(dy))
    } else {
        (WheelKind::Scroll, 0.0, dy, 1.0)
    }
}

/// Keyboard modifiers right now, for a mouse message being handled
/// (`GetKeyState` reports the state as of the message being processed).
pub fn current_modifiers() -> PointerModifiers {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
    let down = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe { GetKeyState(vk.0 as i32) } < 0;
    PointerModifiers {
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        meta: down(VK_LWIN) || down(VK_RWIN),
    }
}

#[cfg(test)]
mod tests {
    //! Routing against a hand-built node tree (no HWNDs: the host's
    //! message handling is the thin part, the chain walk is the logic).

    use super::*;
    use crate::{NodeMeta, ViewVisual};
    use runtime_shared::{PointerEvents, PressActivation};
    use std::rc::Rc;
    use windows::Win32::Foundation::HWND;

    type Log = Rc<RefCell<Vec<String>>>;

    fn put(b: &mut WindowsBackend, id: u64, parent: Option<u64>, frame: (f32, f32, f32, f32)) {
        let mut m = NodeMeta::new(NodeKind::View(ViewVisual::default()));
        m.frame = frame;
        b.nodes.insert(id, m);
        match parent {
            Some(p) => b.children.entry(p).or_default().push(id),
            None => b.root_id = Some(id),
        }
    }

    /// A handler that logs `tag:phase@x,y` (local position) and answers
    /// `response`.
    fn logger(log: &Log, tag: &'static str, response: TouchResponse) -> TouchHandler {
        let log = log.clone();
        Rc::new(move |ev: &TouchEvent| {
            log.borrow_mut().push(format!("{tag}:{:?}@{},{}", ev.phase, ev.position.x, ev.position.y));
            response
        })
    }

    /// Installs through the backend's `InputOps`, the path the `view`
    /// handler takes (an empty `InputOps` impl drops every handler here).
    fn install_touch(cell: &RefCell<WindowsBackend>, id: u64, h: TouchHandler) {
        let node = crate::WindowsNode { id, hwnd: HWND(std::ptr::null_mut()) };
        runtime_vocabulary::caps::InputOps::install_touch_handler(&mut *cell.borrow_mut(), &node, h);
    }

    fn install_wheel(cell: &RefCell<WindowsBackend>, id: u64, h: WheelHandler) {
        let node = crate::WindowsNode { id, hwnd: HWND(std::ptr::null_mut()) };
        runtime_vocabulary::caps::InputOps::install_wheel_handler(&mut *cell.borrow_mut(), &node, h);
    }

    fn take(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.borrow_mut())
    }

    /// Root 800×600 with a child view at (100,100) 400×300 — the canvas3d
    /// demo's shape: the orbit handler on the view that holds the canvas.
    fn fixture() -> RefCell<WindowsBackend> {
        let mut b = WindowsBackend::new(HWND(std::ptr::null_mut()));
        put(&mut b, 1, None, (0.0, 0.0, 800.0, 600.0));
        put(&mut b, 2, Some(1), (100.0, 100.0, 400.0, 300.0));
        RefCell::new(b)
    }

    const NONE: PointerModifiers = PointerModifiers { shift: false, ctrl: false, alt: false, meta: false };
    const LEFT: PointerButton = PointerButton::Primary;

    /// `on_touch` was never wired on Windows (`InputOps` was the empty
    /// default), so the canvas3d orbit handler heard nothing: no drag to
    /// orbit, no pan. A press on the view starts a gesture that keeps
    /// reporting, from the same view's origin, until the release — also
    /// outside the view and the window, which the host's capture delivers.
    #[test]
    fn regression_view_on_touch_receives_a_whole_drag() {
        let cell = fixture();
        let log: Log = Default::default();
        install_touch(&cell, 2, logger(&log, "view", TouchResponse::CONSUMED));
        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE), "a consumed press asks for capture");
        mouse_moved(&cell, 160.0, 130.0, NONE);
        mouse_moved(&cell, 900.0, -20.0, NONE);
        assert!(mouse_up(&cell, 910.0, -30.0, LEFT, NONE));
        assert_eq!(
            take(&log),
            ["view:Began@50,20", "view:Moved@60,30", "view:Moved@800,-120", "view:Ended@810,-130"]
        );
        // The gesture is over: the next move is a hover, not a drag.
        mouse_moved(&cell, 150.0, 120.0, NONE);
        assert_eq!(take(&log), ["view:Hovered@50,20"]);
    }

    /// Deepest first; an ignored `Began` bubbles to the nearest ancestor
    /// handler, which then owns the gesture.
    #[test]
    fn began_bubbles_until_a_handler_consumes() {
        let cell = fixture();
        let log: Log = Default::default();
        {
            let mut b = cell.borrow_mut();
            b.view_input.touch.insert(2, logger(&log, "child", TouchResponse::IGNORED));
            b.view_input.touch.insert(1, logger(&log, "root", TouchResponse::CONSUMED));
        }
        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE));
        mouse_moved(&cell, 151.0, 120.0, NONE);
        assert_eq!(take(&log), ["child:Began@50,20", "root:Began@150,120", "root:Moved@151,120"]);
        mouse_up(&cell, 151.0, 120.0, LEFT, NONE);

        // Nobody consumes: no gesture, no capture.
        cell.borrow_mut().view_input.touch.insert(1, logger(&log, "root", TouchResponse::IGNORED));
        assert!(!mouse_down(&cell, 150.0, 120.0, LEFT, NONE));
        take(&log);
        mouse_moved(&cell, 160.0, 120.0, NONE);
        assert_eq!(take(&log), ["child:Hovered@60,20", "root:Hovered@160,120"], "a hover, not a drag");
    }

    /// A handler that answers `Began` with `OBSERVED` and, once `hold` is
    /// set, consumes what it hears next, as the stock long-press does.
    fn observer(log: &Log, hold: &Rc<std::cell::Cell<bool>>) -> TouchHandler {
        let (log, hold) = (log.clone(), hold.clone());
        Rc::new(move |ev: &TouchEvent| {
            log.borrow_mut().push(format!("child:{:?}", ev.phase));
            match ev.phase {
                TouchPhase::Began => TouchResponse::OBSERVED,
                _ if hold.get() => TouchResponse::CONSUMED,
                _ => TouchResponse::OBSERVED,
            }
        })
    }

    /// REGRESSION TEST (#683): a long-press-style observer under a row that
    /// owns the press lets a short press reach the row, hearing it first.
    #[test]
    fn regression_683_short_press_on_an_observer_reaches_the_row() {
        let cell = fixture();
        let log: Log = Default::default();
        let hold = Rc::new(std::cell::Cell::new(false));
        {
            let mut b = cell.borrow_mut();
            b.view_input.touch.insert(2, observer(&log, &hold));
            b.view_input.touch.insert(1, logger(&log, "row", TouchResponse::CONSUMED));
        }
        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE));
        assert!(mouse_up(&cell, 150.0, 120.0, LEFT, NONE));
        let heard: Vec<String> = take(&log).into_iter().map(|l| l.split('@').next().unwrap().to_string()).collect();
        assert_eq!(heard, ["child:Began", "row:Began", "child:Ended", "row:Ended"]);
    }

    /// REGRESSION TEST (#683): the observer consuming takes the press; the
    /// row is cancelled and hears nothing more.
    #[test]
    fn regression_683_observer_that_recognizes_takes_the_press_from_the_row() {
        let cell = fixture();
        let log: Log = Default::default();
        let hold = Rc::new(std::cell::Cell::new(false));
        {
            let mut b = cell.borrow_mut();
            b.view_input.touch.insert(2, observer(&log, &hold));
            b.view_input.touch.insert(1, logger(&log, "row", TouchResponse::CONSUMED));
        }
        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE));
        hold.set(true);
        mouse_moved(&cell, 151.0, 120.0, NONE);
        assert!(mouse_up(&cell, 151.0, 120.0, LEFT, NONE));
        let heard: Vec<String> = take(&log).into_iter().map(|l| l.split('@').next().unwrap().to_string()).collect();
        assert_eq!(heard, ["child:Began", "row:Began", "child:Moved", "row:Cancelled", "child:Ended"]);
        assert!(!holds_capture(&cell), "the press is over");
    }

    /// The conformance suite's "a tap outside a text input blurs it" failed on
    /// Windows: a click on the host window's client area leaves Win32 focus in
    /// the child `EDIT`, so the field stayed focused after a press on painted
    /// content (web, macOS and Android blur). A press outside every focusable
    /// view now hands focus to the host window; inside a subtree marked
    /// `mark_preserves_focus` (a combobox's option menu) it blurs nothing.
    #[test]
    fn regression_a_press_on_painted_content_left_the_field_focused() {
        use runtime_shared::accessibility::AccessibilityProps;
        use runtime_vocabulary::caps::{InputOps, TextInputOps};
        use windows::core::PCWSTR;
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP, WS_VISIBLE,
        };

        let host = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(windows::core::w!("STATIC").as_ptr()),
                PCWSTR::null(),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                800,
                600,
                None,
                None,
                None,
                None,
            )
        }
        .expect("host window");
        let mut b = WindowsBackend::new(host);
        put(&mut b, 1, None, (0.0, 0.0, 800.0, 600.0));
        put(&mut b, 2, Some(1), (100.0, 100.0, 400.0, 300.0));
        let field = TextInputOps::create_text_input(
            &mut b,
            "",
            None,
            Rc::new(|_: String| {}),
            None,
            None,
            false,
            &AccessibilityProps::default(),
        );
        let edit = b.nodes[&field.id].hwnd().expect("an EDIT control");
        let cell = RefCell::new(b);

        unsafe { SetFocus(Some(edit)).unwrap() };
        assert_eq!(unsafe { GetFocus() }, edit);
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        mouse_up(&cell, 150.0, 120.0, LEFT, NONE);
        assert_eq!(unsafe { GetFocus() }, host, "a press on a plain view blurs the field");

        unsafe { SetFocus(Some(edit)).unwrap() };
        let menu = crate::WindowsNode { id: 2, hwnd: HWND(std::ptr::null_mut()) };
        InputOps::mark_preserves_focus(&mut *cell.borrow_mut(), &menu);
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        mouse_up(&cell, 150.0, 120.0, LEFT, NONE);
        assert_eq!(unsafe { GetFocus() }, edit, "a press inside a focus-preserving subtree keeps it");

        drop(cell);
        unsafe { DestroyWindow(host).unwrap() };
    }

    /// A pressable between the pointer and a handler owns the press (a
    /// button over a canvas must not also orbit it).
    #[test]
    fn a_pressable_below_the_handler_owns_the_press() {
        let cell = fixture();
        let log: Log = Default::default();
        {
            let mut b = cell.borrow_mut();
            if let NodeKind::View(v) = &mut b.nodes.get_mut(&2).unwrap().kind {
                v.on_click = Some(Rc::new(|| {}));
            }
            b.view_input.touch.insert(1, logger(&log, "root", TouchResponse::CONSUMED));
        }
        assert!(!mouse_down(&cell, 150.0, 120.0, LEFT, NONE));
        assert!(take(&log).is_empty());
        assert!(cell.borrow().pressable_action(150.0, 120.0).is_some(), "the release fires the pressable");
    }

    /// The canvas3d HUD covers the canvas with `pointer_events: none` and
    /// opts its controls back in with `auto`. Windows ignored the style, so
    /// an always-mounted `none` layer took the hit itself.
    #[test]
    fn regression_pointer_events_none_is_transparent_and_auto_reenables() {
        let cell = fixture();
        {
            let mut b = cell.borrow_mut();
            // Overlay over everything (on top: inserted last), with a
            // pressable child at (0,0) 100×50 that opts back in.
            put(&mut b, 3, Some(1), (0.0, 0.0, 800.0, 600.0));
            b.nodes.get_mut(&3).unwrap().pointer_events = Some(PointerEvents::None);
            put(&mut b, 4, Some(3), (0.0, 0.0, 100.0, 50.0));
            b.nodes.get_mut(&4).unwrap().pointer_events = Some(PointerEvents::Auto);
            if let NodeKind::View(v) = &mut b.nodes.get_mut(&4).unwrap().kind {
                v.on_click = Some(Rc::new(|| {}));
            }
            // A pressable under the overlay — the AppShell-scrim shape.
            if let NodeKind::View(v) = &mut b.nodes.get_mut(&2).unwrap().kind {
                v.on_click = Some(Rc::new(|| {}));
            }
        }
        let b = cell.borrow();
        let chain = |x, y| scene::hit_chain(&b, x, y).iter().map(|n| n.id).collect::<Vec<_>>();
        assert_eq!(chain(150.0, 120.0), [2, 1], "the none overlay is not a target");
        assert_eq!(chain(10.0, 10.0), [4, 3, 1], "its auto child is, and bubbles through it");
        assert!(b.pressable_action(150.0, 120.0).is_some(), "the pressable under the overlay clicks");
        assert_eq!(chain(700.0, 500.0), [1]);
    }

    /// A press that a handler took ends `Cancelled` when capture is lost.
    #[test]
    fn lost_capture_cancels_the_gesture() {
        let cell = fixture();
        let log: Log = Default::default();
        cell.borrow_mut().view_input.touch.insert(2, logger(&log, "view", TouchResponse::CONSUMED));
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        capture_lost(&cell);
        capture_lost(&cell);
        assert_eq!(take(&log), ["view:Began@50,20", "view:Cancelled@0,0"], "once");
        assert!(!mouse_up(&cell, 150.0, 120.0, LEFT, NONE), "nothing left to end");
    }

    /// Only the button that started the gesture ends it, and every event
    /// reports that button (recognizers decline non-primary presses).
    #[test]
    fn the_pressing_button_is_reported_and_ends_the_gesture() {
        let cell = fixture();
        let seen: Rc<RefCell<Vec<PointerButton>>> = Default::default();
        let s = seen.clone();
        cell.borrow_mut().view_input.touch.insert(
            2,
            Rc::new(move |_| {
                s.borrow_mut().push(runtime_shared::pointer_button());
                TouchResponse::CONSUMED
            }),
        );
        assert!(mouse_down(&cell, 150.0, 120.0, PointerButton::Secondary, NONE));
        assert!(!mouse_down(&cell, 150.0, 120.0, LEFT, NONE), "a second button is not a new gesture");
        assert!(!mouse_up(&cell, 150.0, 120.0, LEFT, NONE));
        mouse_moved(&cell, 151.0, 120.0, NONE);
        assert!(mouse_up(&cell, 151.0, 120.0, PointerButton::Secondary, NONE));
        assert_eq!(*seen.borrow(), [PointerButton::Secondary; 3]);
    }

    /// A node removed mid-drag cancels the gesture instead of reporting
    /// positions measured from nowhere.
    #[test]
    fn a_removed_node_cancels_its_gesture() {
        let cell = fixture();
        let log: Log = Default::default();
        cell.borrow_mut().view_input.touch.insert(2, logger(&log, "view", TouchResponse::CONSUMED));
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        {
            let mut b = cell.borrow_mut();
            b.nodes.remove(&2);
            b.children.get_mut(&1).unwrap().clear();
        }
        mouse_moved(&cell, 160.0, 120.0, NONE);
        assert_eq!(take(&log), ["view:Began@50,20", "view:Cancelled@160,120"]);
    }

    /// `on_wheel` was never wired either (canvas3d's wheel zoom). A
    /// consumed tick reports the deltas web would (positive = down) and
    /// Ctrl+wheel — also a precision touchpad pinch — is a zoom.
    #[test]
    fn regression_view_on_wheel_receives_scroll_and_zoom() {
        let cell = fixture();
        let seen: Rc<RefCell<Vec<WheelEvent>>> = Default::default();
        let s = seen.clone();
        install_wheel(
            &cell,
            2,
            Rc::new(move |ev| {
                s.borrow_mut().push(*ev);
                TouchResponse::CONSUMED
            }),
        );
        assert!(!wheel(&cell, 10.0, 10.0, -120.0, false, NONE), "outside the view: unhandled");
        // One notch toward the user = scroll down.
        assert!(wheel(&cell, 150.0, 120.0, -120.0, false, NONE));
        let ctrl = PointerModifiers { ctrl: true, ..NONE };
        assert!(wheel(&cell, 150.0, 120.0, 120.0, false, ctrl));
        assert!(wheel(&cell, 150.0, 120.0, 120.0, true, NONE));
        let seen = seen.borrow();
        assert_eq!((seen[0].kind, seen[0].delta_y), (WheelKind::Scroll, 40.0));
        assert_eq!((seen[0].position.x, seen[0].position.y), (50.0, 20.0));
        assert_eq!(seen[1].kind, WheelKind::Zoom);
        assert!((seen[1].scale - 0.12f32.exp()).abs() < 1e-6, "a notch away zooms in one clamped step");
        assert_eq!((seen[2].kind, seen[2].delta_x, seen[2].delta_y), (WheelKind::Scroll, 40.0, 0.0));
    }

    /// Hover follows `mouseenter` semantics: moving into a child keeps the
    /// parent hovered; leaving the window leaves both.
    #[test]
    fn hover_enters_and_leaves_along_the_chain() {
        let cell = fixture();
        let log: Log = Default::default();
        for (id, tag) in [(1u64, "root"), (2, "child")] {
            let log = log.clone();
            cell.borrow_mut()
                .view_input
                .hover
                .insert(id, Rc::new(move |on: bool| log.borrow_mut().push(format!("{tag}:{on}"))));
        }
        mouse_moved(&cell, 10.0, 10.0, NONE);
        assert_eq!(take(&log), ["root:true"]);
        mouse_moved(&cell, 150.0, 120.0, NONE);
        assert_eq!(take(&log), ["child:true"]);
        mouse_moved(&cell, 160.0, 120.0, NONE);
        assert!(take(&log).is_empty());
        mouse_left(&cell);
        let mut left = take(&log);
        left.sort();
        assert_eq!(left, ["child:false", "root:false"]);
    }

    // --- interaction states ---

    /// Installs a state setter through the backend's `StyleOps`, the path
    /// the style system takes; it logs `tag:BIT=on`.
    fn install_states(cell: &RefCell<WindowsBackend>, log: &Log, id: u64, tag: &'static str) {
        let log = log.clone();
        let node = crate::WindowsNode { id, hwnd: HWND(std::ptr::null_mut()) };
        runtime_vocabulary::caps::StyleOps::attach_states(
            &mut *cell.borrow_mut(),
            &node,
            Rc::new(move |bit: StateBits, on: bool| {
                let name = if bit == StateBits::HOVERED { "HOVERED" } else if bit == StateBits::PRESSED { "PRESSED" } else { "?" };
                log.borrow_mut().push(format!("{tag}:{name}={on}"));
            }),
        );
    }

    /// `attach_states` was the trait's no-op on Windows, so no
    /// `state hovered` / `state pressed` variant ever lit: idea-ui buttons
    /// had no hover highlight and no press feedback. Hover follows the
    /// chain like `on_hover`; a primary press sets PRESSED on every
    /// stateful node on the chain and holds capture until the release,
    /// which clears it even outside the window.
    #[test]
    fn regression_hover_and_press_states_flip_along_the_chain() {
        let cell = fixture();
        let log: Log = Default::default();
        install_states(&cell, &log, 1, "root");
        install_states(&cell, &log, 2, "child");

        mouse_moved(&cell, 10.0, 10.0, NONE);
        assert_eq!(take(&log), ["root:HOVERED=true"]);
        mouse_moved(&cell, 150.0, 120.0, NONE);
        assert_eq!(take(&log), ["child:HOVERED=true"]);

        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE), "a held press asks for capture");
        assert_eq!(take(&log), ["child:PRESSED=true", "root:PRESSED=true"]);
        assert!(holds_capture(&cell));
        mouse_moved(&cell, 900.0, -20.0, NONE);
        let mut left = take(&log);
        left.sort();
        assert_eq!(left, ["child:HOVERED=false", "root:HOVERED=false"], "outside: no hover, still pressed");
        assert!(!mouse_up(&cell, 900.0, -20.0, LEFT, NONE), "no handler gesture ended");
        assert_eq!(take(&log), ["child:PRESSED=false", "root:PRESSED=false"]);
        assert!(!holds_capture(&cell), "the host may release capture");

        mouse_moved(&cell, 150.0, 120.0, NONE);
        take(&log);
        mouse_left(&cell);
        let mut left = take(&log);
        left.sort();
        assert_eq!(left, ["child:HOVERED=false", "root:HOVERED=false"]);
    }

    /// Only the primary button presses (a right-click opens a menu; CSS
    /// `:active` is primary-only too), and a lost capture releases a held
    /// press — the release goes to whoever took capture, so waiting for it
    /// would leave the node pressed.
    #[test]
    fn press_is_primary_only_and_lost_capture_releases_it() {
        let cell = fixture();
        let log: Log = Default::default();
        install_states(&cell, &log, 2, "child");
        assert!(!mouse_down(&cell, 150.0, 120.0, PointerButton::Secondary, NONE));
        assert!(take(&log).is_empty());
        mouse_up(&cell, 150.0, 120.0, PointerButton::Secondary, NONE);

        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE));
        capture_lost(&cell);
        assert_eq!(take(&log), ["child:PRESSED=true", "child:PRESSED=false"]);
        assert!(!holds_capture(&cell));
    }

    /// A node whose style scope dropped (`on_node_unstyled`) or that left
    /// the tree gets no more flips.
    #[test]
    fn unstyled_and_removed_nodes_get_no_state_flips() {
        let cell = fixture();
        let log: Log = Default::default();
        install_states(&cell, &log, 1, "root");
        install_states(&cell, &log, 2, "child");
        let node = crate::WindowsNode { id: 2, hwnd: HWND(std::ptr::null_mut()) };
        runtime_vocabulary::caps::StyleOps::on_node_unstyled(&mut *cell.borrow_mut(), &node);
        mouse_moved(&cell, 150.0, 120.0, NONE);
        assert_eq!(take(&log), ["root:HOVERED=true"]);
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        take(&log);
        cell.borrow_mut().view_input.forget(1);
        mouse_up(&cell, 150.0, 120.0, LEFT, NONE);
        mouse_left(&cell);
        assert!(take(&log).is_empty());
    }

    // --- press-down pressables ---

    /// Makes `id` a pressable firing in `activation` mode that logs `tag`.
    fn make_pressable(cell: &RefCell<WindowsBackend>, log: &Log, id: u64, tag: &'static str, activation: PressActivation) {
        let log = log.clone();
        if let NodeKind::View(v) = &mut cell.borrow_mut().nodes.get_mut(&id).unwrap().kind {
            v.on_click = Some(Rc::new(move || log.borrow_mut().push(tag.to_string())));
            v.activation = activation;
        }
    }

    /// What the host's `WM_LBUTTONUP` does (`host_win32`'s `wnd_proc`, and
    /// `private_layer::popup_proc`): fire the pressable under the release
    /// unless `mouse_up` reports the press already handled.
    fn host_left_up(cell: &RefCell<WindowsBackend>, x: f32, y: f32) {
        if mouse_up(cell, x, y, LEFT, NONE) {
            return;
        }
        let action = cell.borrow().pressable_action(x, y);
        if let Some(action) = action {
            action();
        }
    }

    /// A menu button opens its menu as the pointer goes down: a down-mode
    /// pressable fires once at the primary press, and the rest of that
    /// press (moves, the release, over it or over a release-mode ancestor
    /// elsewhere) fires nothing more. The host holds capture until the
    /// release so it always arrives to end the press.
    #[test]
    fn regression_press_down_pressable_fires_once_at_the_down() {
        let cell = fixture();
        let log: Log = Default::default();
        make_pressable(&cell, &log, 1, "ancestor", PressActivation::Release);
        make_pressable(&cell, &log, 2, "menu", PressActivation::Down);

        assert!(mouse_down(&cell, 150.0, 120.0, LEFT, NONE), "the press asks for capture");
        assert_eq!(take(&log), ["menu"], "fired at the down");
        assert!(holds_capture(&cell));
        mouse_moved(&cell, 160.0, 130.0, NONE);
        host_left_up(&cell, 160.0, 130.0);
        assert!(take(&log).is_empty(), "the release over it fires nothing more");
        assert!(!holds_capture(&cell), "the host may release capture");

        // Released over the release-mode ancestor (outside the menu
        // button): still the same press, still nothing.
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        assert_eq!(take(&log), ["menu"]);
        mouse_moved(&cell, 10.0, 10.0, NONE);
        host_left_up(&cell, 10.0, 10.0);
        assert!(take(&log).is_empty(), "the release does not reach the ancestor");

        // The next press is a new one: clicking the ancestor still works.
        mouse_down(&cell, 10.0, 10.0, LEFT, NONE);
        host_left_up(&cell, 10.0, 10.0);
        assert_eq!(take(&log), ["ancestor"]);
    }

    /// Only the primary button activates; a right or middle press on a
    /// down-mode pressable fires nothing, and leaves the next primary
    /// release-mode click alone.
    #[test]
    fn press_down_pressable_ignores_secondary_and_middle_presses() {
        let cell = fixture();
        let log: Log = Default::default();
        make_pressable(&cell, &log, 2, "menu", PressActivation::Down);
        for button in [PointerButton::Secondary, PointerButton::Middle] {
            assert!(!mouse_down(&cell, 150.0, 120.0, button, NONE), "{button:?}: no capture");
            assert!(!mouse_up(&cell, 150.0, 120.0, button, NONE));
        }
        assert!(take(&log).is_empty());
        // A release over it from a press that began elsewhere (or outside
        // the window) is not a press of it, and the ancestor does not take
        // it either: the down-mode pressable owns presses on it.
        make_pressable(&cell, &log, 1, "ancestor", PressActivation::Release);
        host_left_up(&cell, 150.0, 120.0);
        assert!(take(&log).is_empty());
        assert!(cell.borrow().pressable_action(150.0, 120.0).is_none());
    }

    /// Capture lost mid-press (Alt-Tab, another window took it): the press
    /// already fired, so a release that still reaches the window fires
    /// nothing.
    #[test]
    fn press_down_release_after_lost_capture_fires_nothing() {
        let cell = fixture();
        let log: Log = Default::default();
        make_pressable(&cell, &log, 1, "ancestor", PressActivation::Release);
        make_pressable(&cell, &log, 2, "menu", PressActivation::Down);
        mouse_down(&cell, 150.0, 120.0, LEFT, NONE);
        capture_lost(&cell);
        host_left_up(&cell, 10.0, 10.0);
        assert_eq!(take(&log), ["menu"]);
    }

    /// A touch handler inside the down-mode pressable that takes the press
    /// owns it, as it does for a release-mode pressable.
    #[test]
    fn press_down_pressable_yields_to_a_handler_inside_it() {
        let cell = fixture();
        let log: Log = Default::default();
        {
            let mut b = cell.borrow_mut();
            put(&mut b, 3, Some(2), (10.0, 10.0, 50.0, 50.0));
            b.view_input.touch.insert(3, logger(&log, "inner", TouchResponse::CONSUMED));
        }
        make_pressable(&cell, &log, 2, "menu", PressActivation::Down);
        assert!(mouse_down(&cell, 120.0, 120.0, LEFT, NONE));
        host_left_up(&cell, 120.0, 120.0);
        assert_eq!(take(&log), ["inner:Began@10,10", "inner:Ended@10,10"]);
    }

    /// Release mode is unchanged: the press fires nothing, the release does.
    #[test]
    fn release_mode_pressable_still_fires_on_the_release() {
        let cell = fixture();
        let log: Log = Default::default();
        make_pressable(&cell, &log, 2, "button", PressActivation::Release);
        assert!(!mouse_down(&cell, 150.0, 120.0, LEFT, NONE), "no capture without a stateful node");
        assert!(take(&log).is_empty(), "nothing at the down");
        host_left_up(&cell, 150.0, 120.0);
        assert_eq!(take(&log), ["button"]);
    }

    /// `caps::PressableOps::create_pressable_on_down` builds the same
    /// painted pressable as `create_pressable`, marked down-mode, and it
    /// still introspects as a pressable (`on_click` set).
    #[test]
    fn create_pressable_on_down_builds_a_down_mode_pressable() {
        let mut b = WindowsBackend::new(HWND(std::ptr::null_mut()));
        let a11y = runtime_shared::AccessibilityProps::default();
        let down = runtime_vocabulary::caps::PressableOps::create_pressable_on_down(&mut b, Rc::new(|| {}), &a11y);
        let up = runtime_vocabulary::caps::PressableOps::create_pressable(&mut b, Rc::new(|| {}), &a11y);
        let mode = |id: u64| match &b.nodes[&id].kind {
            NodeKind::View(v) => (v.on_click.is_some(), v.activation),
            _ => panic!("a pressable is a painted view"),
        };
        assert_eq!(mode(down.id), (true, PressActivation::Down));
        assert_eq!(mode(up.id), (true, PressActivation::Release));
    }

    // --- file drop ---

    fn drop_logger(log: &Log, tag: &'static str, accept: bool) -> FileDropHandler {
        let log = log.clone();
        Rc::new(move |ev: &FileDropEvent| {
            let phase = match &ev.phase {
                FileDropPhase::Entered => "Entered".to_string(),
                FileDropPhase::Exited => "Exited".to_string(),
                FileDropPhase::Dropped(files) => {
                    format!("Dropped[{}]", files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(","))
                }
                _ => "?".to_string(),
            };
            log.borrow_mut().push(format!("{tag}:{phase}@{},{}", ev.position.x, ev.position.y));
            if accept { TouchResponse::CONSUMED } else { TouchResponse::IGNORED }
        })
    }

    fn file(name: &str) -> DroppedFile {
        DroppedFile { name: name.into(), mime: "text/plain".into(), size: None, path: None, source: None }
    }

    /// `on_file_drop` was never wired on Windows (the trait default), so
    /// the file-picker SDK's `FileDropZone` was inert. A drag offers
    /// `Entered` on every move; the accepting view gets the drop.
    #[test]
    fn regression_view_on_file_drop_receives_the_drag_and_the_drop() {
        let cell = fixture();
        let log: Log = Default::default();
        let node = crate::WindowsNode { id: 2, hwnd: HWND(std::ptr::null_mut()) };
        runtime_vocabulary::caps::InputOps::install_file_drop_handler(
            &mut *cell.borrow_mut(),
            &node,
            drop_logger(&log, "zone", true),
        );
        assert!(!drag_moved(&cell, 10.0, 10.0), "outside the zone: not accepted");
        assert!(drag_moved(&cell, 150.0, 120.0));
        assert!(drag_moved(&cell, 160.0, 130.0));
        assert!(dropped(&cell, 160.0, 130.0, vec![file("a.txt"), file("b.txt")]));
        assert_eq!(take(&log), ["zone:Entered@50,20", "zone:Entered@60,30", "zone:Dropped[a.txt,b.txt]@60,30"]);
    }

    /// Moving from one zone into a nested one: the inner accepts, then the
    /// outer is told the drag left it (web's `dragenter` before
    /// `dragleave`); leaving the window exits the inner.
    #[test]
    fn the_drag_target_moves_between_zones_and_leaves() {
        let cell = fixture();
        let log: Log = Default::default();
        {
            let mut b = cell.borrow_mut();
            b.view_input.file_drop.insert(1, drop_logger(&log, "outer", true));
            b.view_input.file_drop.insert(2, drop_logger(&log, "inner", true));
        }
        drag_moved(&cell, 10.0, 10.0);
        drag_moved(&cell, 150.0, 120.0);
        drag_left(&cell);
        assert_eq!(
            take(&log),
            ["outer:Entered@10,10", "inner:Entered@50,20", "outer:Exited@0,0", "inner:Exited@0,0"]
        );
        assert!(!dropped(&cell, 150.0, 120.0, vec![file("a.txt")]), "no drag in progress");
    }

    /// A declining zone bubbles to an accepting ancestor; a drop that
    /// carries nothing usable ends the drag as `Exited`.
    #[test]
    fn a_declining_zone_bubbles_and_an_empty_drop_exits() {
        let cell = fixture();
        let log: Log = Default::default();
        {
            let mut b = cell.borrow_mut();
            b.view_input.file_drop.insert(1, drop_logger(&log, "outer", true));
            b.view_input.file_drop.insert(2, drop_logger(&log, "inner", false));
        }
        assert!(drag_moved(&cell, 150.0, 120.0));
        assert!(!dropped(&cell, 150.0, 120.0, Vec::new()));
        assert_eq!(take(&log), ["inner:Entered@50,20", "outer:Entered@150,120", "outer:Exited@0,0"]);
    }
}
