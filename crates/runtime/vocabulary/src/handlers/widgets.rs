//! Form-control handlers: `toggle`, `slider`, `activity_indicator`,
//! `text_input`, `text_area`.

use std::cell::Cell;
use std::rc::Rc;

use runtime_shared::accessibility::{default_role, PrimitiveKind};
use runtime_scene::{Element, MountCx};
use runtime_world::Value;

use crate::caps::{A11yOps, ActivityIndicatorOps, IntrospectionOps, SliderOps, TextInputOps, ToggleOps};
use crate::prims::{ActivityIndicatorPrim, SliderPrim, TextAreaPrim, TextInputPrim, TogglePrim};
use crate::style_attach::{attach_style, StyleServices};

use super::{bind_dyn, bind_value, initial_of};

/// A text entry's focus handler: feeds its focus into
/// [`runtime_shared::focus::text_entry_focused`], then passes each change
/// on to `then` (the author's handler, already scope-guarded).
///
/// The entry's claim is released when the node's ownership scope drops —
/// [`runtime_world::on_owned_drop`], the node's own lifetime, not
/// `on_scope_drop`, which also fires when an enclosing driver effect
/// re-runs over a node that survives (a keyed list edit) and would clear
/// a field that still holds focus. A toolkit need not blur a field it is
/// removing, so the release can't wait for one. The update itself is not
/// scope-guarded: it touches only the app-wide record, and a blur that
/// arrives during teardown must still land.
///
/// `blur` is the node's own blur, what
/// [`runtime_shared::focus::dismiss_keyboard`] calls while the entry holds
/// focus. Called untracked: `dismiss_keyboard` may run in an effect, and
/// the author's focus handlers a blur runs may read signals, which must not
/// become that effect's dependencies. The release drops it, or the node
/// would hold itself alive through the handler it stores.
pub(crate) fn text_entry_focus(blur: impl Fn() + 'static, then: Option<Rc<dyn Fn(bool)>>) -> Rc<dyn Fn(bool)> {
    let entry = Rc::new(runtime_shared::focus::TextEntryFocus::with_blur(Rc::new(move || {
        runtime_world::untrack(&blur)
    })));
    {
        let entry = entry.clone();
        runtime_world::on_owned_drop(move || entry.release());
    }
    Rc::new(move |focused: bool| {
        entry.set(focused);
        if let Some(then) = then.as_ref() {
            then(focused);
        }
    })
}

/// Mount a `toggle`.
///
/// Sequence: `create_toggle(initial, on_change)` → attach_style →
/// controlled-value write-back binding (one `update_toggle_value` at
/// mount, then per change — the widget no-ops on same-value sets, so
/// the round-trip is stable) → disabled binding (gate + `set_disabled`
/// + `DISABLED` bit, same contract as `mount_text_input`) → ref-fill.
pub fn mount_toggle<H>(cx: &mut MountCx<'_, H>, mut prim: TogglePrim, _children: Vec<Element>) -> H::Node
where
    H: ToggleOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let initial = initial_of(&prim.value);
    let (on_change, disabled_gate) = gate_change(&prim.disabled, prim.on_change);
    // What the switch shows, for the robot's `checked`: every change the
    // native widget reports, and every controlled write-back below.
    #[cfg(feature = "robot")]
    let robot_checked = Rc::new(Cell::new(initial));
    #[cfg(feature = "robot")]
    let on_change = observe(&robot_checked, on_change);
    // Scope-guard every author callback before the backend stores it —
    // see `callback_guard` for the abort this prevents.
    let alive = crate::callback_guard::ScopeAlive::current();
    let native_on_change = alive.wrap1(on_change);
    #[cfg(feature = "robot")]
    let robot_native_on_change = native_on_change.clone();
    let live_a11y = prim.a11y.resolve();
    let node = backend
        .borrow_mut()
        .create_toggle(initial, native_on_change, &prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Toggle), |_| {});
    // Robot `set_toggle`: a flip as a user makes it — the native switch
    // moves, then its own change callback (disabled gate, scope guard)
    // reports it. The robot refuses a disabled toggle before this runs.
    #[cfg(feature = "robot")]
    let _robot = {
        let set_toggle: Rc<dyn Fn(bool)> = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move |v| {
                b.borrow_mut().update_toggle_value(&n, v);
                robot_native_on_change(v);
            })
        };
        let state = {
            let checked = robot_checked.clone();
            let gate = disabled_gate.clone();
            Rc::new(move || crate::robot::ElementState {
                checked: Some(checked.get()),
                disabled: Some(gate_is_up(&gate)),
                ..Default::default()
            }) as Rc<dyn Fn() -> crate::robot::ElementState>
        };
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::Toggle,
            prim.test_id,
            None,
            None,
            crate::robot::MountActions {
                set_toggle: Some(set_toggle),
                state: Some(state),
                ..Default::default()
            },
        )
    };
    let state_setter = prim.style.map(|style| {
        let setter = attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
        setter
    });
    {
        let b = backend.clone();
        let n = node.clone();
        #[cfg(feature = "robot")]
        let checked = robot_checked.clone();
        bind_value(prim.value, move |&v| {
            #[cfg(feature = "robot")]
            checked.set(v);
            b.borrow_mut().update_toggle_value(&n, v);
        });
    }
    bind_disabled(&backend, &node, prim.disabled, disabled_gate, state_setter);
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_toggle_handle(&node);
        fill(handle);
    }
    node
}

/// Mount a `slider`, including the step-snap wrapper: the user's `on_change` receives values snapped to
/// `step` before dispatch, so every backend produces identical values
/// regardless of native step handling. `disabled` binds after the value
/// write-back, same contract as `mount_toggle`.
pub fn mount_slider<H>(cx: &mut MountCx<'_, H>, mut prim: SliderPrim, _children: Vec<Element>) -> H::Node
where
    H: SliderOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let initial = initial_of(&prim.value);
    // `(min, max, step)` as they are now: the snap, the robot and the
    // create call all read the same cell, which a live prop moves.
    let range = Rc::new(Cell::new((initial_of(&prim.min), initial_of(&prim.max), prim.step.as_ref().map(initial_of))));
    let on_change_snapped: Rc<dyn Fn(f32)> = if prim.step.is_some() {
        let user = prim.on_change.clone();
        let range = range.clone();
        Rc::new(move |v| {
            let (min, _, step) = range.get();
            user(snap(v, min, step))
        })
    } else {
        prim.on_change.clone()
    };
    let (on_change_snapped, disabled_gate) = gate_change(&prim.disabled, on_change_snapped);
    // The value the slider holds, for a live range (which re-sends it) and
    // the robot's `value`: each change the widget reports, snapped to `step`
    // as the author receives it, and every controlled write-back below. A
    // slider whose `value` never changes still holds what the user dragged
    // it to.
    let held = Rc::new(Cell::new(initial));
    let on_change_snapped = {
        let value = held.clone();
        let range = range.clone();
        let inner = on_change_snapped;
        Rc::new(move |v: f32| {
            let (min, _, step) = range.get();
            value.set(snap(v, min, step));
            inner(v);
        }) as Rc<dyn Fn(f32)>
    };
    let alive = crate::callback_guard::ScopeAlive::current();
    let native_on_change = alive.wrap1(on_change_snapped);
    #[cfg(feature = "robot")]
    let robot_native_on_change = native_on_change.clone();
    let (min, max, step) = range.get();
    let live_a11y = prim.a11y.resolve();
    let node = backend.borrow_mut().create_slider(
        initial,
        min,
        max,
        step,
        native_on_change,
        &prim.a11y,
    );
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Slider), |_| {});
    // Robot `set_slider` and `drag` move the thumb as a finger would: the
    // value is clamped to the track and snapped to `step`, the native
    // thumb moves (`update_slider_value`, even for an uncontrolled
    // slider), then the EXACT callback the native widget was given (step
    // snap, disabled gate, scope guard) reports it — so a robot-set
    // slider produces the values a real drag would. A disabled slider
    // refuses (`false`): the native control is inert, so neither the thumb
    // nor `on_change` moves.
    #[cfg(feature = "robot")]
    let _robot = {
        let apply: Rc<dyn Fn(f32) -> bool> = {
            let b = backend.clone();
            let n = node.clone();
            let gate = disabled_gate.clone();
            let range = range.clone();
            Rc::new(move |raw: f32| {
                if gate_is_up(&gate) {
                    return false;
                }
                let (min, max, step) = range.get();
                let value = snap(raw.clamp(min.min(max), max.max(min)), min, step);
                b.borrow_mut().update_slider_value(&n, value);
                robot_native_on_change(value);
                true
            })
        };
        let set_slider: Rc<dyn Fn(f32)> = {
            let apply = apply.clone();
            Rc::new(move |v| {
                apply(v);
            })
        };
        let drag: Rc<dyn Fn(f32) -> bool> = {
            let range = range.clone();
            Rc::new(move |fraction: f32| {
                let (min, max, _) = range.get();
                apply(min + fraction.clamp(0.0, 1.0) * (max - min))
            })
        };
        let state = {
            let value = held.clone();
            let gate = disabled_gate.clone();
            Rc::new(move || crate::robot::ElementState {
                value: Some(crate::robot::StateValue::Number(value.get() as f64)),
                disabled: Some(gate_is_up(&gate)),
                ..Default::default()
            }) as Rc<dyn Fn() -> crate::robot::ElementState>
        };
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::Slider,
            prim.test_id,
            None,
            None,
            crate::robot::MountActions {
                set_slider: Some(set_slider),
                slider_drag: Some(drag),
                state: Some(state),
                ..Default::default()
            },
        )
    };
    let state_setter = prim.style.map(|style| {
        let setter = attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
        setter
    });
    {
        let b = backend.clone();
        let n = node.clone();
        let resend = held.clone();
        bind_value(prim.value, move |&v| {
            held.set(v);
            b.borrow_mut().update_slider_value(&n, v);
        });
        bind_slider_range(&backend, &node, range, resend, prim.min, prim.max, prim.step);
    }
    bind_disabled(&backend, &node, prim.disabled, disabled_gate, state_setter);
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_slider_handle(&node);
        fill(handle);
    }
    node
}

/// Follow a live `min`, `max` or `step`: move the range the handler reads,
/// tell the backend, then re-send the value, which the old range may have
/// clamped.
#[allow(clippy::too_many_arguments)]
fn bind_slider_range<H: SliderOps + 'static>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    range: Rc<Cell<(f32, f32, Option<f32>)>>,
    value: Rc<Cell<f32>>,
    min: Value<f32>,
    max: Value<f32>,
    step: Option<Value<f32>>,
) {
    let live = matches!(min, Value::Dyn(_)) || matches!(max, Value::Dyn(_)) || matches!(step, Some(Value::Dyn(_)));
    if !live {
        return;
    }
    let (b, n) = (backend.clone(), node.clone());
    super::bind_changes(
        move || (min.get(), max.get(), step.as_ref().map(Value::get)),
        move |&next| {
            range.set(next);
            let (min, max, step) = next;
            b.borrow_mut().update_slider_range(&n, min, max, step);
            b.borrow_mut().update_slider_value(&n, value.get());
        },
    );
}

/// Mount an `activity_indicator`. A `Dyn` size creates at the
/// closure's initial value and installs the resize binding (first fire
/// at mount).
pub fn mount_activity_indicator<H>(
    cx: &mut MountCx<'_, H>,
    mut prim: ActivityIndicatorPrim,
    _children: Vec<Element>,
) -> H::Node
where
    H: ActivityIndicatorOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let (initial_size, dyn_size) = match prim.size {
        Value::Const(s) => (s, None),
        Value::Dyn(f) => (f(), Some(f)),
    };
    let initial_color = prim.color.as_ref().map(initial_of);
    let live_a11y = prim.a11y.resolve();
    let node =
        backend
            .borrow_mut()
            .create_activity_indicator(initial_size, initial_color.as_ref(), &prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::ActivityIndicator), |_| {});
    // Passive/visual primitive: no actions, but findable by test_id +
    // kind so an E2E suite can assert "this rendered" (the conformance
    // app's `static primitives render` check).
    #[cfg(feature = "robot")]
    let _robot = crate::robot::register_mount(
        &backend,
        &node,
        crate::robot::ElementKind::ActivityIndicator,
        prim.test_id,
        None,
        None,
        crate::robot::MountActions::default(),
    );
    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    }
    if let Some(Value::Dyn(color)) = prim.color {
        let b = backend.clone();
        let n = node.clone();
        super::bind_changes(color, move |c| b.borrow_mut().update_activity_indicator_color(&n, Some(c)));
    }
    if let Some(f) = dyn_size {
        let b = backend.clone();
        let n = node.clone();
        let _binding = runtime_world::effect(move || {
            let size = f();
            b.borrow_mut().update_activity_indicator_size(&n, size);
        });
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_activity_indicator_handle(&node);
        fill(handle);
    }
    node
}

/// `v` snapped to the `step` grid anchored at `min` (unchanged without a
/// step) — the one snap the change callback, robot sets and drags share.
fn snap(v: f32, min: f32, step: Option<f32>) -> f32 {
    match step {
        Some(step) if step > 0.0 => min + ((v - min) / step).round() * step,
        _ => v,
    }
}

/// Whether a control's disabled gate is up (`None`: it has no `disabled`).
#[cfg(feature = "robot")]
fn gate_is_up(gate: &Option<Rc<Cell<bool>>>) -> bool {
    gate.as_ref().is_some_and(|g| g.get())
}

/// Whether the toolkit says `node` holds keyboard focus now
/// ([`IntrospectionOps::is_focused`]); `None` when the backend can't tell
/// or is mid-mutation (a state read from inside a backend call).
#[cfg(feature = "robot")]
pub(crate) fn queried_focus<H: IntrospectionOps>(backend: &Rc<std::cell::RefCell<H>>, node: &H::Node) -> Option<bool> {
    backend.try_borrow().ok().and_then(|b| b.is_focused(node))
}

/// `on_change`, first recording each reported value in `cell` — the
/// robot's view of what the control shows.
#[cfg(feature = "robot")]
fn observe<T: Copy + 'static>(cell: &Rc<Cell<T>>, on_change: Rc<dyn Fn(T)>) -> Rc<dyn Fn(T)> {
    let cell = cell.clone();
    Rc::new(move |v: T| {
        cell.set(v);
        on_change(v);
    })
}

/// [`observe`] for a text control's `String` value.
#[cfg(feature = "robot")]
fn observe_text(cell: &Rc<std::cell::RefCell<String>>, on_change: Rc<dyn Fn(String)>) -> Rc<dyn Fn(String)> {
    let cell = cell.clone();
    Rc::new(move |v: String| {
        *cell.borrow_mut() = v.clone();
        on_change(v);
    })
}

/// `on_paste` behind the `disabled` gate: a disabled field takes no paste,
/// even on a backend whose native field has no inert state of its own.
fn gate_paste(gate: &Option<Rc<Cell<bool>>>, f: runtime_shared::PasteHandler) -> runtime_shared::PasteHandler {
    match gate {
        None => f,
        Some(g) => {
            let g = g.clone();
            Rc::new(move |ev| {
                if !g.get() {
                    f(ev);
                }
            })
        }
    }
}

/// The `disabled` wiring a form control (`text_input`, `text_area`,
/// `toggle`, `slider`) shares with `pressable`'s
/// press-block (see `mount_pressable`): wrap `on_change` so it is dropped
/// while the gate is up. Returns the (possibly wrapped) callback and the
/// gate, `None` when the author attached no `disabled` (zero cost then).
///
/// The gate is what makes "a disabled control never reports a change" hold
/// on EVERY backend: native `set_disabled` already stops typing where the
/// toolkit has an inert state, but a backend with none (or an edit that
/// was in flight when the field went inert) would otherwise still reach
/// the author.
fn gate_change<T: 'static>(
    disabled: &Option<Value<bool>>,
    on_change: Rc<dyn Fn(T)>,
) -> (Rc<dyn Fn(T)>, Option<Rc<Cell<bool>>>) {
    if disabled.is_none() {
        return (on_change, None);
    }
    let gate = Rc::new(Cell::new(false));
    let g = gate.clone();
    let wrapped: Rc<dyn Fn(T)> = Rc::new(move |v: T| {
        if !g.get() {
            on_change(v);
        }
    });
    (wrapped, Some(gate))
}

/// Bind a form control's `disabled` once the node exists — the same
/// order `mount_pressable` uses: the change gate, the backend's native
/// inert state (`set_disabled`: not editable / flippable / draggable AND
/// not keyboard-focusable, which also drops focus if the control held it), then the `DISABLED`
/// state bit so a `state disabled { … }` overlay resolves. Fires once at
/// mount and then per change of a live source.
fn bind_disabled<H: StyleServices + 'static>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    disabled: Option<Value<bool>>,
    gate: Option<Rc<Cell<bool>>>,
    state_setter: Option<Rc<dyn Fn(runtime_shared::StateBits, bool)>>,
) where
    H::Node: Clone + 'static,
{
    let (Some(disabled), Some(gate)) = (disabled, gate) else {
        return;
    };
    let b = backend.clone();
    let n = node.clone();
    bind_value(disabled, move |&d| {
        gate.set(d);
        b.borrow_mut().set_disabled(&n, d);
        if let Some(setter) = state_setter.as_ref() {
            setter(runtime_shared::StateBits::DISABLED, d);
        }
    });
}

/// A live placeholder, shared between the binding that pushes it to the
/// widget and the robot's name for the field. `None` for a fixed one.
#[cfg(feature = "robot")]
fn share_placeholder(placeholder: &mut Value<Option<String>>) -> Option<Rc<dyn Fn() -> Option<String>>> {
    match std::mem::replace(placeholder, Value::Const(None)) {
        fixed @ Value::Const(_) => {
            *placeholder = fixed;
            None
        }
        Value::Dyn(f) => {
            let f: Rc<dyn Fn() -> Option<String>> = Rc::from(f);
            let for_binding = f.clone();
            *placeholder = Value::Dyn(Box::new(move || for_binding()));
            Some(Rc::new(move || runtime_world::untrack(|| f())))
        }
    }
}

/// The robot reports a text field by its accessible name — the author's
/// a11y label, else the placeholder, the same fallback the browser's
/// accessible-name computation uses. Without it every input came back
/// `label: null`, and a form's fields could only be told apart from a
/// screenshot. Returns the mount-time name and, when either source is
/// live, the reader that follows it.
#[cfg(feature = "robot")]
fn field_name(
    a11y: &runtime_shared::accessibility::AccessibilityProps,
    live_a11y: Option<&crate::a11y_prop::LiveA11y>,
    initial_placeholder: Option<String>,
    live_placeholder: Option<Rc<dyn Fn() -> Option<String>>>,
) -> (Option<String>, Option<Rc<dyn Fn() -> Option<String>>>) {
    let fixed_label = a11y.label.clone();
    let name = fixed_label.clone().or_else(|| initial_placeholder.clone());
    let live_label = live_a11y.map(crate::a11y_prop::LiveA11y::label_reader);
    if live_label.is_none() && (fixed_label.is_some() || live_placeholder.is_none()) {
        return (name, None);
    }
    let read: Rc<dyn Fn() -> Option<String>> = Rc::new(move || {
        let label = match &live_label {
            Some(read) => read(),
            None => fixed_label.clone(),
        };
        label.or_else(|| match &live_placeholder {
            Some(read) => read(),
            None => initial_placeholder.clone(),
        })
    });
    (name, Some(read))
}

/// Mount a `text_input`.
///
/// Sequence: `create_text_input(initial value/placeholder/secure,
/// callbacks)` → keyboard hint (`update_text_input_keyboard`: one call
/// for a static non-`Default` kind, an effect for a live one) →
/// attach_style → focus notifier → controlled-value
/// write-back binding (first fire at mount) → `Dyn`-only secure binding
/// → `Dyn`-only placeholder binding → disabled binding (gate +
/// `set_disabled` + `DISABLED` bit) → `autofocus` (skipped when mounted
/// disabled) → ref-fill.
pub fn mount_text_input<H>(
    cx: &mut MountCx<'_, H>,
    #[cfg_attr(not(feature = "robot"), allow(unused_mut))] mut prim: TextInputPrim,
    _children: Vec<Element>,
) -> H::Node
where
    H: TextInputOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let initial_value = initial_of(&prim.value);
    let initial_secure = initial_of(&prim.secure);
    let initial_placeholder = initial_of(&prim.placeholder);
    #[cfg(feature = "robot")]
    let robot_placeholder = share_placeholder(&mut prim.placeholder);
    let (on_change, disabled_gate) = gate_change(&prim.disabled, prim.on_change);
    // The text the field shows, for the robot's `value`: every edit the
    // field reports, and every controlled write-back below.
    #[cfg(feature = "robot")]
    let robot_text = Rc::new(std::cell::RefCell::new(initial_value.clone()));
    #[cfg(feature = "robot")]
    let on_change = observe_text(&robot_text, on_change);
    let alive = crate::callback_guard::ScopeAlive::current();
    let native_on_change = alive.wrap1(on_change);
    #[cfg(feature = "robot")]
    let robot_native_on_change = native_on_change.clone();
    let key_down = prim.on_key_down.map(|f| alive.wrap_key(f));
    #[cfg(feature = "robot")]
    let robot_key_down = key_down.clone();
    let live_a11y = prim.a11y.resolve();
    // A literal placeholder is one an overlay patch can rewrite.
    #[cfg(all(feature = "robot", feature = "ui-overlay"))]
    let robot_placeholder = robot_placeholder
        .or_else(|| Some(crate::robot::patchable_label(cx, initial_placeholder.clone())));
    #[cfg(feature = "robot")]
    let (robot_label, robot_label_fn) =
        field_name(&prim.a11y, live_a11y.as_ref(), initial_placeholder.clone(), robot_placeholder);
    let node = backend.borrow_mut().create_text_input(
        &initial_value,
        initial_placeholder.as_deref(),
        native_on_change,
        key_down,
        prim.on_blur.map(|f| alive.wrap_blur(f)),
        initial_secure,
        &prim.a11y,
    );
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::TextInput), |_| {});
    // Soft-keyboard hint, before anything can focus the field (a keyboard
    // kind set after the keyboard is already up needs a reload on iOS).
    // A static kind is one call, skipped entirely for `Default` (what every
    // backend creates with); a live kind binds an effect that applies the
    // initial value now and re-applies per change.
    // The robot's `state.keyboard`: the kind last handed the backend.
    #[cfg(feature = "robot")]
    let robot_keyboard = Rc::new(Cell::new(runtime_shared::primitives::text_input::KeyboardKind::Default));
    match prim.keyboard {
        Value::Const(runtime_shared::primitives::text_input::KeyboardKind::Default) => {}
        Value::Const(kind) => {
            backend.borrow_mut().update_text_input_keyboard(&node, kind);
            #[cfg(feature = "robot")]
            robot_keyboard.set(kind);
        }
        live @ Value::Dyn(_) => {
            let b = backend.clone();
            let n = node.clone();
            #[cfg(feature = "robot")]
            let robot_keyboard = robot_keyboard.clone();
            bind_dyn(live, move |&k| {
                b.borrow_mut().update_text_input_keyboard(&n, k);
                #[cfg(feature = "robot")]
                robot_keyboard.set(k);
            });
        }
    }
    // Content sensitivity, the same two ways and also before the node is in
    // a window.
    match prim.content_sensitivity {
        Value::Const(runtime_shared::primitives::text_input::ContentSensitivity::Auto) => {}
        Value::Const(s) => backend.borrow_mut().update_text_input_content_sensitivity(&node, s),
        live @ Value::Dyn(_) => {
            let b = backend.clone();
            let n = node.clone();
            bind_dyn(live, move |&s| b.borrow_mut().update_text_input_content_sensitivity(&n, s));
        }
    }
    // The return key's label, the same two ways and before anything can
    // focus the field (iOS reads it as the keyboard comes up).
    match prim.return_key {
        Value::Const(runtime_shared::primitives::text_input::ReturnKey::Default) => {}
        Value::Const(k) => backend.borrow_mut().update_text_input_return_key(&node, k),
        live @ Value::Dyn(_) => {
            let b = backend.clone();
            let n = node.clone();
            bind_dyn(live, move |&k| b.borrow_mut().update_text_input_return_key(&n, k));
        }
    }
    // Editable inputs also get `focus`/`blur` so the robot can drive
    // real keyboard focus. Handles are made ON DEMAND from the backend
    // node at call time.
    // Robot `type_text` replaces the text as a paste would: the field
    // shows it, then its own change callback (disabled gate, scope guard)
    // reports it.
    #[cfg(feature = "robot")]
    let robot_focused = Rc::new(Cell::new(false));
    #[cfg(feature = "robot")]
    let _robot = {
        let focus = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move || {
                // The handle outlives the borrow: focus events run author
                // handlers synchronously, and those may re-enter the backend.
                let handle = b.borrow().make_text_input_handle(&n);
                handle.focus();
            }) as Rc<dyn Fn()>
        };
        let blur = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move || {
                // The handle outlives the borrow: focus events run author
                // handlers synchronously, and those may re-enter the backend.
                let handle = b.borrow().make_text_input_handle(&n);
                handle.blur();
            }) as Rc<dyn Fn()>
        };
        let set_text: Rc<dyn Fn(String)> = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move |text: String| {
                b.borrow_mut().update_text_input_value(&n, &text);
                robot_native_on_change(text);
            })
        };
        // `focused` is the toolkit's answer at query time when the backend
        // can give one (`IntrospectionOps::is_focused`), else the last focus
        // notification.
        let state = {
            let text = robot_text.clone();
            let focused = robot_focused.clone();
            let gate = disabled_gate.clone();
            let b = backend.clone();
            let n = node.clone();
            let keyboard = robot_keyboard.clone();
            Rc::new(move || crate::robot::ElementState {
                value: Some(crate::robot::StateValue::Text(text.borrow().clone())),
                disabled: Some(gate_is_up(&gate)),
                focused: Some(queried_focus(&b, &n).unwrap_or_else(|| focused.get())),
                keyboard: Some(keyboard.get()),
                ..Default::default()
            }) as Rc<dyn Fn() -> crate::robot::ElementState>
        };
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::TextInput,
            prim.test_id,
            robot_label,
            robot_label_fn,
            crate::robot::MountActions {
                set_text: Some(set_text),
                // A tap on a field focuses it, so `click` does what a finger
                // does: without it the press bubbled to whatever ancestor
                // took one (a dialog's surface) or was refused (a drawer's
                // column), and never reached the field.
                click: Some(focus.clone()),
                focus: Some(focus),
                blur: Some(blur),
                state: Some(state),
                keys: Some(crate::robot::KeyTarget { on_key_down: robot_key_down, multiline: false, ..Default::default() }),
                ..Default::default()
            },
        )
    };
    // A field draws text: its style follows the OS text size even when it
    // sets no size, and a field with no style follows it from the backend's
    // unstyled field size (`crate::text_scaling`).
    let state_setter = match prim.style {
        Some(style) => {
            let setter = crate::text_scaling::attaching(crate::text_scaling::TextKind::Entry, || {
                attach_style(&backend, &node, style)
            });
            #[cfg(feature = "robot")]
            crate::robot::link_interaction(&_robot);
            Some(setter)
        }
        None => {
            crate::text_scaling::follow_unstyled(&backend, &node, crate::text_scaling::TextKind::Entry);
            None
        }
    };
    // Robot builds always watch focus (for `focused`), passing each change
    // on to the author's `on_focus` when there is one.
    #[cfg(feature = "robot")]
    let on_focus = {
        let focused = robot_focused.clone();
        let author = prim.on_focus;
        Some(Rc::new(move |f: bool| {
            focused.set(f);
            if let Some(author) = author.as_ref() {
                author(f);
            }
        }) as Rc<dyn Fn(bool)>)
    };
    #[cfg(not(feature = "robot"))]
    let on_focus = prim.on_focus;
    // Always installed: every field's focus feeds `text_entry_focused`, so
    // app-wide shortcuts know when keys are typing. The author's handler is
    // guarded like the other callbacks: removing a focused input fires its
    // blur DURING the teardown that frees the scope (the web does this
    // synchronously on DOM removal), and that handler writes the scope's
    // signals.
    let blur = {
        let (b, n) = (backend.clone(), node.clone());
        move || {
            // The handle outlives the borrow: see the robot's `blur` above.
            let handle = b.borrow().make_text_input_handle(&n);
            handle.blur();
        }
    };
    let on_focus = text_entry_focus(blur, on_focus.map(|f| alive.wrap1(f)));
    backend.borrow_mut().set_text_input_focus_handler(&node, on_focus);
    if let Some(on_paste) = prim.on_paste {
        let handler = gate_paste(&disabled_gate, alive.wrap_paste(on_paste));
        backend.borrow_mut().set_text_input_paste_handler(&node, handler);
    }
    {
        let b = backend.clone();
        let n = node.clone();
        #[cfg(feature = "robot")]
        let text = robot_text.clone();
        bind_value(prim.value, move |v| {
            #[cfg(feature = "robot")]
            {
                *text.borrow_mut() = v.clone();
            }
            b.borrow_mut().update_text_input_value(&n, v);
        });
    }
    {
        let b = backend.clone();
        let n = node.clone();
        bind_dyn(prim.secure, move |&s| {
            b.borrow_mut().update_text_input_secure(&n, s);
        });
    }
    {
        let b = backend.clone();
        let n = node.clone();
        bind_dyn(prim.placeholder, move |p| {
            b.borrow_mut().update_text_input_placeholder(&n, p.as_deref());
        });
    }
    {
        let b = backend.clone();
        let n = node.clone();
        bind_placeholder_color(prim.placeholder_color, move |c| {
            b.borrow_mut().update_text_input_placeholder_color(&n, c);
        });
    }
    let mounts_disabled = {
        let gate = disabled_gate.clone();
        bind_disabled(&backend, &node, prim.disabled, disabled_gate, state_setter);
        gate.is_some_and(|g| g.get())
    };
    // `autofocus`: one focus through the handle's own ops, after the
    // value/style/focus-notifier wiring so `on_focus(true)` reaches the
    // author and the field shows its value. No timer — `focus()` is
    // attach-safe by contract (`TextInputOps::focus`), so a node realize
    // hasn't attached yet (a portal, presence) focuses when it lands.
    // Before the ref fill so an author's `on_handle` that blurs wins. The
    // borrow ends before `focus()` runs: a backend that fires its focus
    // notifier synchronously may re-enter the backend. A field that mounts
    // disabled is not focusable, so it does not take the autofocus either
    // (web's `<input disabled autofocus>` doesn't; native toolkits would).
    if prim.autofocus && !mounts_disabled {
        let handle = backend.borrow().make_text_input_handle(&node);
        handle.focus();
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_text_input_handle(&node);
        fill(handle);
    }
    node
}

/// Route a placeholder ink to the backend: nothing for `Const(None)` (the
/// toolkit's own ink, what every backend creates with), one call for a
/// static color, an effect that applies now and per change for a live one.
fn bind_placeholder_color(value: Value<Option<runtime_shared::Color>>, apply: impl Fn(Option<&runtime_shared::Color>) + 'static) {
    match value {
        Value::Const(None) => {}
        Value::Const(Some(c)) => apply(Some(&c)),
        live @ Value::Dyn(_) => bind_dyn(live, move |c: &Option<runtime_shared::Color>| apply(c.as_ref())),
    }
}

/// Wire a text area's native selection listener to the author's
/// byte-range callback. The native side reports UTF-16 offsets; they are
/// converted against the widget's own value through a handle made once
/// here, so the listener never borrows the backend — native toolkits
/// report a selection move synchronously from inside a value write, which
/// runs under `borrow_mut`. Repeats of the same range are dropped: a
/// backend may report one move twice (a value write and the caret
/// placement after it).
fn install_selection_listener<H>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    on_selection: Rc<dyn Fn(std::ops::Range<usize>)>,
) where
    H: TextInputOps,
{
    let handle = backend.borrow().make_text_area_handle(node);
    let last: std::cell::Cell<Option<(usize, usize)>> = std::cell::Cell::new(None);
    let listener = Rc::new(move |start: usize, end: usize| {
        let value = handle.value();
        let range = runtime_shared::primitives::text_area::utf16_to_byte(&value, start)
            ..runtime_shared::primitives::text_area::utf16_to_byte(&value, end.max(start));
        let key = (range.start, range.end);
        if last.get() == Some(key) {
            return;
        }
        last.set(Some(key));
        on_selection(range);
    });
    backend.borrow_mut().set_text_area_selection_listener(node, listener);
}

/// Mount a `text_area`. `create_text_area` takes the current placeholder,
/// wrap and rows, and live ones re-apply; the controlled `value` write-back binding fires
/// once at mount then per change, then the `disabled` binding (same
/// contract as `mount_text_input`).
pub fn mount_text_area<H>(
    cx: &mut MountCx<'_, H>,
    mut prim: TextAreaPrim,
    _children: Vec<Element>,
) -> H::Node
where
    H: TextInputOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let initial_value = initial_of(&prim.value);
    let (on_change, disabled_gate) = gate_change(&prim.disabled, prim.on_change);
    #[cfg(feature = "robot")]
    let robot_text = Rc::new(std::cell::RefCell::new(initial_value.clone()));
    #[cfg(feature = "robot")]
    let on_change = observe_text(&robot_text, on_change);
    let alive = crate::callback_guard::ScopeAlive::current();
    let native_on_change = alive.wrap1(on_change);
    #[cfg(feature = "robot")]
    let robot_native_on_change = native_on_change.clone();
    let key_down = prim.on_key_down.map(|f| alive.wrap_key(f));
    #[cfg(feature = "robot")]
    let robot_key_down = key_down.clone();
    let initial_placeholder = initial_of(&prim.placeholder);
    #[cfg(feature = "robot")]
    let robot_placeholder = share_placeholder(&mut prim.placeholder);
    let initial_layout = (
        initial_of(&prim.wrap),
        prim.min_rows.as_ref().map(initial_of),
        prim.max_rows.as_ref().map(initial_of),
    );
    let live_a11y = prim.a11y.resolve();
    #[cfg(feature = "robot")]
    let (robot_label, robot_label_fn) =
        field_name(&prim.a11y, live_a11y.as_ref(), initial_placeholder.clone(), robot_placeholder);
    let node = backend.borrow_mut().create_text_area(
        &initial_value,
        initial_placeholder.as_deref(),
        initial_layout.0,
        initial_layout.1,
        initial_layout.2,
        native_on_change,
        key_down,
        &prim.a11y,
    );
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::TextArea), |_| {});
    if let Some(on_selection) = prim.on_selection_change {
        install_selection_listener(&backend, &node, alive.wrap1(on_selection));
    }
    if let Some(on_paste) = prim.on_paste {
        let handler = gate_paste(&disabled_gate, alive.wrap_paste(on_paste));
        backend.borrow_mut().set_text_input_paste_handler(&node, handler);
    }
    // The return key, as for `text_input`: before anything can focus it.
    match prim.return_key {
        Value::Const(runtime_shared::primitives::text_input::ReturnKey::Default) => {}
        Value::Const(k) => backend.borrow_mut().update_text_input_return_key(&node, k),
        live @ Value::Dyn(_) => {
            let b = backend.clone();
            let n = node.clone();
            bind_dyn(live, move |&k| b.borrow_mut().update_text_input_return_key(&n, k));
        }
    }
    {
        let b = backend.clone();
        let n = node.clone();
        bind_placeholder_color(prim.placeholder_color, move |c| {
            b.borrow_mut().update_text_area_placeholder_color(&n, c);
        });
    }
    // `ElementKind::TextInput`: the robot surface doesn't distinguish
    // single- vs multi-line. `type_text` replaces the text as for
    // `text_input`; `focus` / `blur` go through the area's handle. A text
    // area has no focus notifier, so its state carries `focused` only where
    // the backend answers `IntrospectionOps::is_focused`.
    #[cfg(feature = "robot")]
    let _robot = {
        let focus = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move || {
                // The handle outlives the borrow: focus events run author
                // handlers synchronously, and those may re-enter the backend.
                let handle = b.borrow().make_text_area_handle(&n);
                handle.focus();
            }) as Rc<dyn Fn()>
        };
        let blur = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move || {
                // The handle outlives the borrow: focus events run author
                // handlers synchronously, and those may re-enter the backend.
                let handle = b.borrow().make_text_area_handle(&n);
                handle.blur();
            }) as Rc<dyn Fn()>
        };
        let set_text: Rc<dyn Fn(String)> = {
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move |text: String| {
                b.borrow_mut().update_text_area_value(&n, &text);
                robot_native_on_change(text);
            })
        };
        let state = {
            let text = robot_text.clone();
            let gate = disabled_gate.clone();
            let b = backend.clone();
            let n = node.clone();
            Rc::new(move || crate::robot::ElementState {
                value: Some(crate::robot::StateValue::Text(text.borrow().clone())),
                disabled: Some(gate_is_up(&gate)),
                focused: queried_focus(&b, &n),
                ..Default::default()
            }) as Rc<dyn Fn() -> crate::robot::ElementState>
        };
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::TextInput,
            prim.test_id,
            // Accessible name, as for `text_input`.
            robot_label,
            robot_label_fn,
            crate::robot::MountActions {
                set_text: Some(set_text),
                // A tap focuses the area, as for `text_input`.
                click: Some(focus.clone()),
                focus: Some(focus),
                blur: Some(blur),
                state: Some(state),
                keys: Some(crate::robot::KeyTarget { on_key_down: robot_key_down, multiline: true, ..Default::default() }),
                ..Default::default()
            },
        )
    };
    // A field draws text: its style follows the OS text size even when it
    // sets no size, and a field with no style follows it from the backend's
    // unstyled field size (`crate::text_scaling`).
    let state_setter = match prim.style {
        Some(style) => {
            let setter = crate::text_scaling::attaching(crate::text_scaling::TextKind::Entry, || {
                attach_style(&backend, &node, style)
            });
            #[cfg(feature = "robot")]
            crate::robot::link_interaction(&_robot);
            Some(setter)
        }
        None => {
            crate::text_scaling::follow_unstyled(&backend, &node, crate::text_scaling::TextKind::Entry);
            None
        }
    };
    {
        let b = backend.clone();
        let n = node.clone();
        #[cfg(feature = "robot")]
        let text = robot_text.clone();
        bind_value(prim.value, move |v| {
            #[cfg(feature = "robot")]
            {
                *text.borrow_mut() = v.clone();
            }
            b.borrow_mut().update_text_area_value(&n, v);
        });
    }
    if let Value::Dyn(placeholder) = prim.placeholder {
        let b = backend.clone();
        let n = node.clone();
        super::bind_changes(placeholder, move |p| b.borrow_mut().update_text_area_placeholder(&n, p.as_deref()));
    }
    let (wrap, min_rows, max_rows) = (prim.wrap, prim.min_rows, prim.max_rows);
    if matches!(wrap, Value::Dyn(_)) || matches!(min_rows, Some(Value::Dyn(_))) || matches!(max_rows, Some(Value::Dyn(_))) {
        let b = backend.clone();
        let n = node.clone();
        super::bind_changes(
            move || (wrap.get(), min_rows.as_ref().map(Value::get), max_rows.as_ref().map(Value::get)),
            move |&(wrap, min, max)| b.borrow_mut().update_text_area_layout(&n, wrap, min, max),
        );
    }
    let mounts_disabled = {
        let gate = disabled_gate.clone();
        bind_disabled(&backend, &node, prim.disabled, disabled_gate, state_setter);
        gate.is_some_and(|g| g.get())
    };
    // `autofocus`: one focus through the handle's own ops, after the
    // value/style/focus-notifier wiring so `on_focus(true)` reaches the
    // author and the field shows its value. No timer — `focus()` is
    // attach-safe by contract (`TextInputOps::focus`), so a node realize
    // hasn't attached yet (a portal, presence) focuses when it lands.
    // Before the ref fill so an author's `on_handle` that blurs wins. The
    // borrow ends before `focus()` runs: a backend that fires its focus
    // notifier synchronously may re-enter the backend. Skipped when the
    // area mounts disabled — see `mount_text_input`.
    if prim.autofocus && !mounts_disabled {
        let handle = backend.borrow().make_text_area_handle(&node);
        handle.focus();
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_text_area_handle(&node);
        fill(handle);
    }
    node
}
