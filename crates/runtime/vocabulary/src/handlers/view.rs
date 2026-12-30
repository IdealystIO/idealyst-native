//! Container handlers: `view`, `pressable`, `scroll_view`.

use std::cell::Cell;
use std::rc::Rc;

use runtime_scene::{Element, MountCx};

use runtime_shared::accessibility::{default_role, PrimitiveKind};
use runtime_world::{effect, untrack, Value};

use crate::caps::{A11yOps, InputOps, IntrospectionOps, PressableOps, SafeAreaOps, ScrollOps, ViewOps};
use crate::prims::{PressablePrim, ScrollViewPrim, ViewPrim};
use crate::style_attach::{attach_style, StyleServices};

use super::bind_value;

/// Mount a `view`.
///
/// Sequence: `create_view` → (`mark_container`) → children →
/// attach_style → safe-area → touch/wheel/hover/focus/file-drop →
/// `mark_preserves_focus` → ref-fill.
///
/// - safe-area applies at mount and re-applies whenever the platform
///   insets change (`super::follow_safe_area`).
/// - `mark_container` is emitted, but there is no native inline-size
///   feedback signal on non-cascade backends yet (crate docs' known
///   gaps).
pub fn mount_view<H>(cx: &mut MountCx<'_, H>, mut prim: ViewPrim, children: Vec<Element>) -> H::Node
where
    H: ViewOps + InputOps + StyleServices + SafeAreaOps + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let live_a11y = prim.a11y.resolve();
    #[cfg(feature = "robot")]
    let robot_label_fn = live_a11y.as_ref().map(crate::a11y_prop::LiveA11y::label_reader);
    let mut node = backend.borrow_mut().create_view(&prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::View), |_| {});
    // Before the children: an anchor's scroller is the one around THIS
    // view (`nav_scroll::innermost_vertical`, read at registration), and a
    // child anchor registering later must not shadow a same-named parent's
    // mount order by accident.
    if let Some(crate::prims::ViewAnchor { name: Some(name), scroll_margin_top }) = prim.anchor.take().map(|a| *a) {
        mount_anchor(&backend, &node, name, scroll_margin_top);
    }
    // A focusable view's key, text and own-focus handlers, scope-guarded
    // (`callback_guard`) before the backend or the robot holds them.
    let keys = prim.focusable.is_some().then(|| {
        let alive = crate::callback_guard::ScopeAlive::current();
        FocusKeys {
            down: prim.on_key_down.take().map(|h| alive.wrap_key(h)),
            up: prim.on_key_up.take().map(|h| alive.wrap_key(h)),
            text: prim.on_text.take().map(|h| alive.wrap1_ref(h)),
            focus_change: prim.on_focus_change.take().map(|h| alive.wrap_focus(h)),
        }
    });
    #[cfg(feature = "robot")]
    let robot_focused = Rc::new(Cell::new(false));
    // Identity/robot registration: BEFORE children realize, so they
    // link to this view on the parent stack (guard pops on scope exit).
    #[cfg(feature = "robot")]
    let _robot = crate::robot::register_mount(
        &backend,
        &node,
        crate::robot::ElementKind::View,
        prim.test_id,
        // The name a screen reader announces is the name a test finds it
        // by: an author's a11y label, when there is one.
        prim.a11y.label.clone(),
        robot_label_fn,
        match &keys {
            Some(keys) => focusable_robot_actions(&backend, &node, keys, &robot_focused, prim.on_touch.is_none()),
            None => crate::robot::MountActions::default(),
        },
    );
    if prim.is_container {
        // Before children, so descendants build inside the containment
        // context.
        backend.borrow_mut().mark_container(&node);
    }
    // Offer this view as the debugging highlight's host — before the
    // children, so the outermost view wins. Mounts nothing until a tool
    // asks for a highlight (see `robot_highlight`).
    #[cfg(feature = "robot")]
    crate::robot_highlight::offer_host(cx, &node);
    cx.realize_children_into(&mut node, children);
    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    }
    if let Some(sides) = prim.safe_area.map(|s| *s) {
        if !matches!(sides, Value::Const(s) if s.is_empty()) {
            let (backend, node) = (backend.clone(), node.clone());
            super::follow_safe_area_prop(sides, move |sides| {
                backend.borrow_mut().apply_safe_area_padding(&node, sides)
            });
        }
    }
    // After children + style: the backend measures this view's frame to
    // know how much of it the keyboard covers.
    if let Some(avoid) = prim.keyboard_avoid {
        mount_keyboard_avoid(&backend, &node, *avoid);
    }
    // Input handlers are the longest-lived callbacks a backend holds: they
    // live on gesture recognizers / event controllers whose lifetime the
    // toolkit owns, so they are the most likely to be invoked after the
    // scope dies. Guarded before hand-off — see `callback_guard`.
    if prim.on_touch.is_some()
        || prim.on_wheel.is_some()
        || prim.on_hover.is_some()
        || prim.on_focus.is_some()
        || prim.on_file_drop.is_some()
    {
        let alive = crate::callback_guard::ScopeAlive::current();
        if let Some(h) = prim.on_touch {
            let h = alive.wrap_touch(h);
            // The robot drives `click` / `drag` through this exact handler,
            // so a tap recognizer (a clickable Table row, a signature pad)
            // gets the same events a finger would produce.
            #[cfg(feature = "robot")]
            crate::robot::attach_touch_action(&_robot, h.clone());
            backend.borrow_mut().install_touch_handler(&node, h);
        }
        if let Some(h) = prim.on_wheel.map(|h| *h) {
            backend
                .borrow_mut()
                .install_wheel_handler(&node, alive.wrap_wheel(h));
        }
        if let Some(h) = prim.on_hover {
            backend
                .borrow_mut()
                .install_hover_handler(&node, alive.wrap_hover(h));
        }
        if let Some(h) = prim.on_focus {
            backend
                .borrow_mut()
                .install_focus_handler(&node, focus_transitions(alive.wrap_focus(h)));
        }
        if let Some(h) = prim.on_file_drop.map(|h| *h) {
            let h = alive.wrap_file_drop(h);
            // The robot's `file_drop` delivers drag phases through this
            // exact handler.
            #[cfg(feature = "robot")]
            crate::robot::attach_file_drop_action(&_robot, h.clone());
            backend.borrow_mut().install_file_drop_handler(&node, h);
        }
    }
    if let (Some(focusable), Some(keys)) = (prim.focusable, keys) {
        install_focus_keys(
            &backend,
            &node,
            *focusable,
            keys,
            #[cfg(feature = "robot")]
            robot_focused,
        );
    }
    mount_preserves_focus(&backend, &node, prim.preserves_focus.map_or(Value::Const(false), |v| *v));
    if prim.keeps_keyboard {
        backend.borrow_mut().mark_keeps_keyboard(&node);
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_view_handle(&node);
        fill(handle);
    }
    // "Mounted" means realized on a live host, as React's `useEffect`
    // runs only in the browser: a `Document` host (SSR, email) serializes
    // the tree and drops it, so its hooks wait for the hydrating client.
    if let Some(on_mount) = prim.on_mount {
        if H::OUTPUT != crate::caps::HostOutput::Document {
            let handle = backend.borrow().make_view_handle(&node);
            on_mount(handle);
        }
    }
    node
}

/// Mark `node` as keyboard avoiding, and follow a live `behavior` /
/// `animated`.
fn mount_keyboard_avoid<H: SafeAreaOps + 'static>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    avoid: crate::prims::KeyboardAvoidProp,
) {
    let crate::prims::KeyboardAvoidProp { behavior, animated } = avoid;
    let live = matches!(behavior, Value::Dyn(_)) || matches!(animated, Value::Dyn(_));
    let read = move || runtime_shared::KeyboardAvoid { behavior: behavior.get(), animated: animated.get() };
    backend.borrow_mut().mark_keyboard_avoiding(node, untrack(&read));
    if live {
        let (b, n) = (backend.clone(), node.clone());
        super::bind_changes(read, move |avoid| b.borrow_mut().update_keyboard_avoiding(&n, *avoid));
    }
}

/// `preserves_focus`: a fixed `true` marks the node; a live one turns the
/// mark on and off.
fn mount_preserves_focus<H: InputOps + 'static>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    preserve: Value<bool>,
) {
    match preserve {
        Value::Const(false) => {}
        Value::Const(true) => backend.borrow_mut().mark_preserves_focus(node),
        live @ Value::Dyn(_) => {
            let (b, n) = (backend.clone(), node.clone());
            super::bind_dyn(live, move |&p| b.borrow_mut().set_preserves_focus(&n, p));
        }
    }
}

/// A view's in-page anchor: the backend names the node (web/SSR `id`),
/// the margin follows its live value, and `nav_anchor` keeps the lookup
/// every backend scrolls by.
fn mount_anchor<H>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    name: String,
    margin: Option<Value<f32>>,
) where
    H: ViewOps + IntrospectionOps,
{
    backend.borrow_mut().set_anchor(node, &name);
    // The margin as the scroll reads it: the last value the binding saw,
    // so a reveal never subscribes the after-layout hook to anything.
    let margin_now = Rc::new(Cell::new(0.0f32));
    if let Some(margin) = margin {
        let (b, n, now) = (backend.clone(), node.clone(), margin_now.clone());
        bind_value(margin, move |px: &f32| {
            now.set(*px);
            b.borrow_mut().set_scroll_margin_top(&n, *px);
        });
    }
    let (b, n) = (backend.clone(), node.clone());
    super::nav_anchor::register(
        name,
        Box::new(move || b.borrow().absolute_frame(&n)),
        Box::new(move || margin_now.get()),
    );
}

/// A focusable view's handlers, already scope-guarded.
struct FocusKeys {
    down: Option<runtime_shared::primitives::key::KeyDownHandler>,
    up: Option<runtime_shared::KeyUpHandler>,
    text: Option<runtime_shared::TextHandler>,
    focus_change: Option<runtime_shared::FocusWithinHandler>,
}

/// Hand a focusable view's handlers to the backend, then make it focusable
/// (and follow a reactive `focusable`).
///
/// The own-focus handler is installed when anything needs the view's focus:
/// the author's `on_focus_change`, `text_entry_focused` and
/// `dismiss_keyboard` (a view with `on_text` counts as typing while it has
/// focus; a keys-only one doesn't, so a game board's bare-key shortcuts
/// keep working), and in robot builds the element's `focused` state. Repeats are dropped
/// (`focus_transitions`), as for `on_focus`.
fn install_focus_keys<H>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    focusable: Value<bool>,
    keys: FocusKeys,
    #[cfg(feature = "robot")] robot_focused: Rc<Cell<bool>>,
) where
    H: ViewOps + InputOps,
{
    let FocusKeys { down, up, text, focus_change } = keys;
    let typing = text.is_some().then(|| {
        let (b, n) = (backend.clone(), node.clone());
        let blur = move || {
            // The handle outlives the borrow: a blur runs author handlers
            // synchronously, and those may re-enter the backend.
            let handle = b.borrow().make_view_handle(&n);
            handle.blur();
        };
        super::widgets::text_entry_focus(blur, None)
    });
    #[cfg(feature = "robot")]
    let robot = Some(robot_focused);
    #[cfg(not(feature = "robot"))]
    let robot: Option<Rc<Cell<bool>>> = None;
    if focus_change.is_some() || typing.is_some() || robot.is_some() {
        let report: runtime_shared::FocusWithinHandler = Rc::new(move |focused: bool| {
            if let Some(robot) = robot.as_ref() {
                robot.set(focused);
            }
            if let Some(typing) = typing.as_ref() {
                typing(focused);
            }
            if let Some(h) = focus_change.as_ref() {
                h(focused);
            }
        });
        backend.borrow_mut().install_own_focus_handler(node, focus_transitions(report));
    }
    if down.is_some() || up.is_some() {
        backend.borrow_mut().install_key_handlers(node, down, up);
    }
    if let Some(text) = text {
        backend.borrow_mut().install_text_handler(node, text);
    }
    let (b, n) = (backend.clone(), node.clone());
    bind_value(focusable, move |&f| b.borrow_mut().set_focusable(&n, f));
}

/// What the robot drives a focusable view through: `focus` / `blur` by its
/// `ViewHandle`, `focused` from the toolkit (or the last report), and the
/// key dispatch fallback's [`KeyTarget`](crate::robot::KeyTarget) — the
/// view's `on_key_down` / `on_key_up`, and `on_text` for a typed
/// character and `type_text`. `click` focuses it, as a press does, unless
/// the view has its own `on_touch` for the click to go through.
#[cfg(feature = "robot")]
fn focusable_robot_actions<H>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    keys: &FocusKeys,
    focused: &Rc<Cell<bool>>,
    click_focuses: bool,
) -> crate::robot::MountActions
where
    H: ViewOps + IntrospectionOps,
{
    let handle_call = |blur: bool| {
        let (b, n) = (backend.clone(), node.clone());
        Rc::new(move || {
            // The handle outlives the borrow: a focus change runs author
            // handlers synchronously, and those may re-enter the backend.
            let handle = b.borrow().make_view_handle(&n);
            if blur {
                handle.blur()
            } else {
                handle.focus()
            }
        }) as Rc<dyn Fn()>
    };
    let focus = handle_call(false);
    let state = {
        let (b, n, focused) = (backend.clone(), node.clone(), focused.clone());
        Rc::new(move || crate::robot::ElementState {
            focused: Some(super::widgets::queried_focus(&b, &n).unwrap_or_else(|| focused.get())),
            ..Default::default()
        }) as Rc<dyn Fn() -> crate::robot::ElementState>
    };
    crate::robot::MountActions {
        click: click_focuses.then(|| focus.clone()),
        focus: Some(focus),
        blur: Some(handle_call(true)),
        state: Some(state),
        keys: Some(crate::robot::KeyTarget {
            on_key_down: keys.down.clone(),
            on_key_up: keys.up.clone(),
            on_text: keys.text.clone(),
            multiline: false,
        }),
        ..Default::default()
    }
}

/// Forward only CHANGES of keyboard-focus-within to `h`, starting from
/// "not focused".
///
/// Backends report raw transitions and several produce repeats: focus
/// moving between two descendants reports `false` then `true` on macOS
/// (the old responder resigns before the new one becomes), a GTK / DOM
/// focus-in on a mouse-focused descendant reports `false` while nothing
/// was reported focused. Deduplicating here keeps every backend's report
/// simple and gives authors the contract in `runtime_shared::focus`:
/// each call is a real transition.
pub(crate) fn focus_transitions(
    h: runtime_shared::FocusWithinHandler,
) -> runtime_shared::FocusWithinHandler {
    let last = Cell::new(false);
    Rc::new(move |focused: bool| {
        if last.replace(focused) != focused {
            h(focused);
        }
    })
}

/// Mount a `pressable`.
///
/// Sequence: (press-block wrap) → `create_pressable` (or
/// `create_pressable_on_down` for `PressActivation::Down`) → children →
/// attach_style → ref-fill → disabled binding → a11y-state binding →
/// `mark_preserves_focus`.
///
/// The press-block wrap is the uniform-disable mechanism: a
/// bare pressable is not a native form control, so `set_disabled` alone
/// can't make it inert — the shared flag blocks the callback across
/// mouse/keyboard/programmatic activation on every backend.
///
/// The a11y state's first value goes in the `create_pressable` bag, so a
/// backend that only reads the bag at creation (SSR) still prints it, and
/// later values go through `A11yOps::update_accessibility`.
pub fn mount_pressable<H>(
    cx: &mut MountCx<'_, H>,
    prim: PressablePrim,
    children: Vec<Element>,
) -> H::Node
where
    H: PressableOps + InputOps + StyleServices + IntrospectionOps + A11yOps,
{
    // A live `a11y_state` is one more live edit of the props, ORed onto
    // whatever `a11y_traits` says by then.
    let mut a11y = prim.a11y;
    if let Some(state) = prim.a11y_state {
        a11y.set(state, |props, state| props.traits |= state);
    }
    let live_a11y = a11y.resolve();
    #[cfg(feature = "robot")]
    let robot_label_fn = live_a11y.as_ref().map(crate::a11y_prop::LiveA11y::label_reader);
    let shown_traits = Rc::new(Cell::new(a11y.traits));

    let (on_press, press_block): (Rc<dyn Fn()>, Option<Rc<Cell<bool>>>) = if prim.disabled.is_some()
    {
        let flag = Rc::new(Cell::new(false));
        let flag_for_press = flag.clone();
        let inner = prim.on_press;
        let wrapped: Rc<dyn Fn()> = Rc::new(move || {
            if !flag_for_press.get() {
                (inner)();
            }
        });
        (wrapped, Some(flag))
    } else {
        (prim.on_press, None)
    };

    let backend = cx.backend().clone();
    // Scope-guard before the backend ever sees it: a native toolkit can
    // invoke a stored callback after this node's scope dies (GTK fires
    // `focus-leave` mid-unparent; a deferred run-loop source outlives a
    // route change), and the resulting stale-signal panic is raised inside
    // a non-unwinding C trampoline, which ABORTS. See `callback_guard`.
    let alive = crate::callback_guard::ScopeAlive::current();
    let on_press = alive.wrap0(on_press);
    // Robot `click` runs the press the native view runs (press-block,
    // scope guard); the robot refuses a disabled pressable before that,
    // as the view refuses a user.
    #[cfg(feature = "robot")]
    let robot_click = on_press.clone();
    let initial_activation = super::initial_of(&prim.activation);
    // Kept for a live `activation`: rewiring needs the press again.
    let robot_or_native_press = on_press.clone();
    let mut node = match initial_activation {
        runtime_shared::PressActivation::Release => backend.borrow_mut().create_pressable(on_press, &a11y),
        runtime_shared::PressActivation::Down => {
            backend.borrow_mut().create_pressable_on_down(on_press, &a11y)
        }
    };
    if let Value::Dyn(activation) = prim.activation {
        let (b, n) = (backend.clone(), node.clone());
        let press = robot_or_native_press;
        super::bind_changes(activation, move |&a| {
            b.borrow_mut().set_pressable_activation(&n, press.clone(), a)
        });
    }
    #[cfg(feature = "robot")]
    let _robot = {
        let blocked = press_block.clone();
        let (shown, robot_role) = (shown_traits.clone(), a11y.role);
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::Pressable,
            prim.test_id,
            // An icon-only button has no text of its own: its a11y label
            // is the name VoiceOver/TalkBack read, and so the one a robot
            // query (`label = …`) finds it by.
            a11y.label.clone(),
            robot_label_fn,
            crate::robot::MountActions {
                click: Some(robot_click),
                state: Some(Rc::new(move || crate::robot::ElementState {
                    disabled: Some(blocked.as_ref().is_some_and(|b| b.get())),
                    // What a screen reader is told, read back: mixed is not
                    // checked, as in Playwright's `toBeChecked`.
                    checked: runtime_shared::accessibility::AccessibilityProps {
                        role: robot_role,
                        traits: shown.get(),
                        ..Default::default()
                    }
                    .checked_state()
                    .map(|state| state == runtime_shared::accessibility::CheckedState::Checked),
                    ..Default::default()
                })),
                ..Default::default()
            },
        )
    };
    cx.realize_children_into(&mut node, children);
    if let Some(h) = prim.on_hover {
        // Guarded like a view's input handlers: the toolkit owns the
        // hover tracker's lifetime and can fire it after the scope dies.
        backend.borrow_mut().install_hover_handler(&node, alive.wrap_hover(h));
    }
    if let Some(h) = prim.on_focus {
        backend
            .borrow_mut()
            .install_focus_handler(&node, focus_transitions(alive.wrap_focus(h)));
    }
    let state_setter = prim
        .style
        .map(|style| {
            let setter = attach_style(&backend, &node, style);
            #[cfg(feature = "robot")]
            crate::robot::link_interaction(&_robot);
            setter
        });
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_pressable_handle(&node);
        fill(handle);
    }
    if let Some(disabled) = prim.disabled {
        let b = backend.clone();
        let n = node.clone();
        // Ordering: press-block flag, native set_disabled, then the
        // DISABLED state-bit flip so a
        // `state disabled { … }` overlay applies via the state machinery.
        bind_value(disabled, move |&d| {
            if let Some(flag) = press_block.as_ref() {
                flag.set(d);
            }
            b.borrow_mut().set_disabled(&n, d);
            if let Some(setter) = state_setter.as_ref() {
                setter(runtime_shared::StateBits::DISABLED, d);
            }
        });
    }
    let shown = shown_traits.clone();
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Pressable), move |props| {
        shown.set(props.traits)
    });
    mount_preserves_focus(&backend, &node, prim.preserves_focus);
    node
}

/// Mount a `scroll_view`.
///
/// Sequence: `create_scroll_view` → children → attach_style →
/// safe-area (contentInset path, re-applied on inset changes like
/// `view`) → bounce settings → ref-fill.
pub fn mount_scroll_view<H>(
    cx: &mut MountCx<'_, H>,
    mut prim: ScrollViewPrim,
    children: Vec<Element>,
) -> H::Node
where
    H: ScrollOps + SafeAreaOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    // `on_scroll` is the worst offender for post-teardown delivery: some
    // backends must defer it to a run-loop source (calling it inline
    // re-enters the reactive runtime mid-allocation), so the call can land
    // well after a route change dropped the screen. See `callback_guard`.
    let alive = crate::callback_guard::ScopeAlive::current();
    let on_scroll = alive.wrap2_opt(prim.on_scroll);
    let live_a11y = prim.a11y.resolve();
    let mut node = backend
        .borrow_mut()
        .create_scroll_view(prim.axis, on_scroll, &prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::ScrollView), |_| {});
    // Same teardown guard as `on_scroll`, and for the same reason: this
    // one is delivered from a backend observer that outlives nothing in
    // particular, so a route change can land it on a dead scope.
    if let Some(on_end) = alive.wrap0_opt(prim.on_end_reached) {
        let threshold = super::initial_of(&prim.end_reached_threshold);
        backend
            .borrow_mut()
            .observe_scroll_end(&node, prim.axis.end_axis_is_horizontal(), threshold, on_end);
        if let Value::Dyn(threshold) = prim.end_reached_threshold {
            let (b, n) = (backend.clone(), node.clone());
            super::bind_changes(threshold, move |&px| b.borrow_mut().update_scroll_end_threshold(&n, px));
        }
    }
    // Robot `set_scroll` routes through the scroll HANDLE (whose ops
    // take no backend borrow), NOT `set_node_scroll` under a live
    // `borrow_mut`: native scroll writes fire scroll notifications
    // synchronously (AppKit `reflectScrolledClipView:`), whose reactive
    // effects re-borrow the backend to re-style — a held borrow aborts
    // with "RefCell already borrowed".
    #[cfg(feature = "robot")]
    let _robot = {
        let handle = backend.borrow().make_scroll_view_handle(&node);
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::ScrollView,
            prim.test_id,
            None,
            None,
            crate::robot::MountActions {
                set_scroll: Some(Rc::new(move |x, y| handle.scroll_to(x, y))),
                scroll_axis: Some(prim.axis),
                // The offset the native scroller is at, read at query time.
                state: Some({
                    let b = backend.clone();
                    let n = node.clone();
                    Rc::new(move || {
                        let (x, y) = b.borrow().node_scroll(&n);
                        crate::robot::ElementState { scroll: Some((x as f64, y as f64)), ..Default::default() }
                    })
                }),
                ..Default::default()
            },
        )
    };
    // A navigator whose outlet is in here scrolls this view when it
    // changes screen (`nav_scroll`). Writes go through the handle, not
    // `set_node_scroll` under a borrow, for the reason given at the robot
    // registration above.
    // The band a scroll to an anchor in here keeps clear (CSS
    // `scroll-padding-top`), as the scroll reads it: the binding's last
    // value. Bound before the children so a reveal during their mount
    // already sees it.
    let padding_now = Rc::new(Cell::new(0.0f32));
    if let Some(padding) = prim.scroll_padding_top {
        let (b, n, now) = (backend.clone(), node.clone(), padding_now.clone());
        bind_value(padding, move |px: &f32| {
            now.set(*px);
            b.borrow_mut().set_scroll_padding_top(&n, *px);
        });
    }
    let surface = {
        let (b, n) = (backend.clone(), node.clone());
        let (fb, fnode) = (backend.clone(), node.clone());
        let handle = backend.borrow().make_scroll_view_handle(&node);
        super::nav_scroll::ScrollSurface::new(
            move || b.borrow().node_scroll(&n),
            move |x, y| handle.scroll_to(x, y),
        )
        .with_geometry(super::nav_scroll::SurfaceGeometry {
            frame: Box::new(move || fb.borrow().absolute_frame(&fnode)),
            padding_top: Box::new(move || padding_now.get()),
        })
    };
    {
        // A vertical (or two-axis) scroller's children lay out along its
        // unbounded axis: scroll content, which an outlet in here reads
        // to grow with its screen (`outlet_fill_rules`). A sideways-only
        // one is still the navigators' innermost surface, but an anchor
        // inside it looks past it for a scroller that moves vertically.
        let target = super::nav_scroll::ScrollTarget::surface(surface);
        let _enclosing = if prim.axis == runtime_shared::primitives::scroll_view::ScrollAxis::Horizontal {
            super::nav_scroll::enclose_horizontal(target)
        } else {
            super::nav_scroll::enclose(target, true)
        };
        cx.realize_children_into(&mut node, children);
    }
    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    }
    // `Some(NONE)` is an explicit opt-out and MUST reach the backend —
    // that is the whole reason this is an Option. Only silence (`None`)
    // leaves the platform default alone.
    if let Some(sides) = prim.safe_area {
        let (backend, node) = (backend.clone(), node.clone());
        super::follow_safe_area_prop(sides, move |sides| {
            backend.borrow_mut().apply_scroll_view_safe_area_inset(&node, sides)
        });
    }
    // Same three-state contract as `safe_area` above: only a stated
    // preference reaches the backend, so a backend's own default is
    // never overwritten by silence. `bounces` goes first on purpose: a
    // backend that clears `alwaysBounce*` as part of turning the spring
    // off would otherwise undo a stated `always_bounce(true)`, so a live
    // change of either re-applies both in that order.
    if prim.bounces.is_some() || prim.always_bounce.is_some() {
        let (b, n) = (backend.clone(), node.clone());
        let (bounces, always) = (prim.bounces, prim.always_bounce);
        let live = matches!(bounces, Some(Value::Dyn(_))) || matches!(always, Some(Value::Dyn(_)));
        let apply = move || {
            let bounces = bounces.as_ref().map(Value::get);
            let always = always.as_ref().map(Value::get);
            if let Some(bounces) = bounces {
                b.borrow_mut().apply_scroll_view_bounces(&n, bounces);
            }
            if let Some(always) = always {
                b.borrow_mut().apply_scroll_view_always_bounce(&n, always);
            }
        };
        if live {
            let _ = effect(apply);
        } else {
            apply();
        }
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_scroll_view_handle(&node);
        fill(handle);
    }
    node
}
