//! Text-family handlers: `text`, `button`.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::accessibility::{default_role, PrimitiveKind};
use runtime_scene::{Element, MountCx};
use runtime_shared::styled_text::TextRun;
use runtime_world::{effect, Value};

use crate::caps::{A11yOps, ButtonOps, IntrospectionOps, TextOps};
use crate::prims::{ButtonPrim, TextPrim, TextSourceProp};
use crate::style_attach::{attach_style, on_teardown, StyleServices};

use super::{bind_value, initial_of};

/// Mount a `text`.
///
/// Sequences by source:
/// - `Const`: `create_text(content)`; no effects.
/// - `Dyn`: `create_text_with_id("")`; on `Some((node, id))` the batched
///   fast path — teardown releases the id (`release_text_id`), and the
///   binding effect moves each computed `String` into
///   `update_text_by_id` (first fire at mount). On `None`, the legacy
///   `create_text("")` + per-fire `update_text` path.
/// - `JsBinding`: the f-string fast path — on a `supports_js_text_bindings` backend the structured
///   binding is handed over (`register_reactive_text_binding`) with ONE
///   world-root notifier effect per signal (`notify_signal_text_js`, the
///   signal-class delivery pattern) and NO per-leaf effect; elsewhere it
///   lowers to the `Dyn` shape via `compute_fallback`.
/// - `Runs`: `create_styled_text` at the (initial) run list; a `Dyn` list
///   binds an effect that re-realizes via `update_styled_text` per
///   change (the mount fire skips — it would repeat the create). Either
///   way the node joins the theme cohort, which re-realizes its current
///   runs on a swap (non-cascade backends).
///
/// Then attach_style → ref-fill.
pub fn mount_text<H>(cx: &mut MountCx<'_, H>, mut prim: TextPrim, _children: Vec<Element>) -> H::Node
where
    H: TextOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    // Styled runs scale their own sizes under the text's cap
    // (`crate::text_scaling`), read before the style moves into its attach.
    let run_cap = crate::text_scaling::style_cap(prim.style.as_ref());
    let text_host = crate::text_scaling::attaching_text(|| crate::text_scaling::TextHost::of(&backend));
    // Robot label capture, per source arm: a mount-time snapshot for every source, plus a live
    // recompute for reactive content — the cached string would go
    // stale after the binding updates the backend (the registry entry
    // is never re-registered on signal change).
    #[cfg(feature = "robot")]
    let robot_label: Option<String>;
    #[cfg(feature = "robot")]
    let mut robot_label_fn: Option<std::rc::Rc<dyn Fn() -> Option<String>>> = None;
    let selectable = initial_of(&prim.selectable);
    // The id-backed fast paths create plain text only, and a live
    // `selectable` needs the ordinary node it can be switched on.
    let live_selectable = matches!(prim.selectable, Value::Dyn(_));
    let plain_only = selectable || live_selectable;
    let live_a11y = prim.a11y.resolve();
    let node = match prim.content {
        TextSourceProp::Value(Value::Const(content)) => {
            #[cfg(feature = "robot")]
            {
                robot_label = Some(content.clone());
            }
            #[cfg(all(feature = "robot", feature = "ui-overlay"))]
            {
                robot_label_fn = Some(crate::robot::patchable_label(cx, Some(content.clone())));
            }
            create_plain(&mut *backend.borrow_mut(), &content, &prim.a11y, selectable, live_selectable)
        }
        TextSourceProp::Value(Value::Dyn(compute)) => {
            // Box → Rc so the robot's label recompute can share the
            // content closure with the binding effect (calls through
            // the Rc identically; one-time move, no behavior change).
            #[cfg(feature = "robot")]
            let compute: std::rc::Rc<dyn Fn() -> String> = std::rc::Rc::from(compute);
            #[cfg(feature = "robot")]
            {
                robot_label = Some(runtime_world::untrack(|| compute()));
                let c = compute.clone();
                // Untracked: querying the robot must never subscribe
                // the caller's scope to the content's signals.
                robot_label_fn =
                    Some(std::rc::Rc::new(move || Some(runtime_world::untrack(|| c()))));
            }
            // Selectable text takes no batched-id fast path: the id
            // creates are plain text only.
            let batched = if plain_only {
                None
            } else {
                backend.borrow_mut().create_text_with_id("", &prim.a11y)
            };
            match batched {
                Some((node, id)) => {
                    // Release the backend's id slot when the subtree
                    // tears down (switch-arm flip, unmount) — without
                    // this every mount/unmount cycle leaks a registry
                    // entry. Registered BEFORE the binding effect
                    // (teardown-before-effect ordering).
                    let b = backend.clone();
                    on_teardown(move || {
                        b.borrow_mut().release_text_id(id);
                    });
                    let b = backend.clone();
                    let _binding = effect(move || {
                        let value = compute();
                        // By-value: the computed String moves straight
                        // into the backend's pending buffer.
                        b.borrow_mut().update_text_by_id(id, value);
                    });
                    node
                }
                None => {
                    let node = create_plain(&mut *backend.borrow_mut(), "", &prim.a11y, selectable, live_selectable);
                    let b = backend.clone();
                    let n = node.clone();
                    let _binding = effect(move || {
                        let value = compute();
                        b.borrow_mut().update_text(&n, &value);
                    });
                    node
                }
            }
        }
        TextSourceProp::JsBinding(binding) => {
            // The f-string fast path. Robot label = the whole-text
            // recompute (live, untracked), every path.
            #[cfg(feature = "robot")]
            {
                let compute = binding.compute_fallback.clone();
                robot_label = Some(runtime_world::untrack(|| compute()));
                let c = binding.compute_fallback.clone();
                robot_label_fn =
                    Some(std::rc::Rc::new(move || Some(runtime_world::untrack(|| c()))));
            }
            // Selectable text lowers to the effect fallback below: the
            // id-backed fast paths create plain text only.
            let batched = if plain_only {
                None
            } else {
                backend.borrow_mut().create_text_with_id("", &prim.a11y)
            };
            let supports_js = backend.borrow().supports_js_text_bindings();
            match (batched, supports_js) {
                (Some((node, text_id)), true) => {
                    // Fast path: hand the structured binding to the
                    // backend's own fan-out — NO Rust effect per leaf.
                    // World signals have no `Signal::set` JS write hook,
                    // so lease ONE notifier effect per signal that ships
                    // commits via `notify_signal_text_js` — the
                    // signal-class notifier pattern, string edition.
                    // First-registrant-wins across class+text bindings
                    // (one notifier per signal);
                    // leased BEFORE registration so the first fire seeds the
                    // JS-side value cache, and held until this binding's
                    // teardown (see `style_attach::SignalNotifiers`).
                    let mut leases = Vec::with_capacity(binding.signal_ids.len());
                    for (sid, read) in binding
                        .signal_ids
                        .iter()
                        .zip(binding.tracked_reads.iter())
                    {
                        let sid = *sid;
                        let read = read.clone();
                        let b = backend.clone();
                        leases.push(crate::style_attach::acquire_signal_notifier(sid, || {
                            let _notifier = effect(move || {
                                let value = read();
                                b.borrow_mut().notify_signal_text_js(sid, &value);
                            });
                        }));
                    }
                    {
                        let parts: Vec<&str> =
                            binding.template_parts.iter().map(|s| s.as_str()).collect();
                        let initials: Vec<&str> =
                            binding.initial_values.iter().map(|s| s.as_str()).collect();
                        backend.borrow_mut().register_reactive_text_binding(
                            text_id,
                            &binding.signal_ids,
                            &parts,
                            &initials,
                            &binding.stringifiers,
                        );
                    }
                    // Release the JS-side binding AND the id slot on
                    // teardown, then this binding's notifier leases.
                    let b = backend.clone();
                    on_teardown(move || {
                        {
                            let mut bm = b.borrow_mut();
                            bm.release_reactive_text_binding(text_id);
                            bm.release_text_id(text_id);
                        }
                        drop(leases);
                    });
                    node
                }
                (batched_opt, _) => {
                    // Fallback: the Bound shape, with `compute_fallback`
                    // as the effect body (batched-id path still used
                    // when available — saves per-fire FFI even without
                    // JS bindings).
                    let compute = binding.compute_fallback.clone();
                    match batched_opt {
                        Some((node, id)) => {
                            let b = backend.clone();
                            on_teardown(move || {
                                b.borrow_mut().release_text_id(id);
                            });
                            let b = backend.clone();
                            let _binding = effect(move || {
                                let value = compute();
                                b.borrow_mut().update_text_by_id(id, value);
                            });
                            node
                        }
                        None => {
                            let node =
                                create_plain(&mut *backend.borrow_mut(), "", &prim.a11y, selectable, live_selectable);
                            let b = backend.clone();
                            let n = node.clone();
                            let _binding = effect(move || {
                                let value = compute();
                                b.borrow_mut().update_text(&n, &value);
                            });
                            node
                        }
                    }
                }
            }
        }
        TextSourceProp::Runs(runs) => {
            let (node, current) = match runs {
                Value::Const(runs) => {
                    #[cfg(feature = "robot")]
                    {
                        robot_label = Some(runtime_shared::styled_text::plain_text_of(&runs));
                    }
                    let runs = Rc::new(runs);
                    let scaled = crate::text_scaling::scale_runs(&runs, text_host, run_cap);
                    let node = create_styled(&mut *backend.borrow_mut(), &scaled, &prim.a11y, selectable, live_selectable);
                    // A static list without links never gets one.
                    if runtime_shared::styled_text::has_links(&runs) {
                        install_link_handler(&mut *backend.borrow_mut(), &node, prim.on_link.clone());
                    }
                    (node, Rc::new(RefCell::new(runs)))
                }
                Value::Dyn(compute) => {
                    let compute: Rc<dyn Fn() -> Vec<TextRun>> = Rc::from(compute);
                    #[cfg(feature = "robot")]
                    {
                        let c = compute.clone();
                        robot_label_fn = Some(Rc::new(move || {
                            Some(runtime_shared::styled_text::plain_text_of(&runtime_world::untrack(|| c())))
                        }));
                    }
                    // Create at the initial value (untracked — the binding
                    // effect below owns the subscription), so a backend
                    // that only renders the first realization (SSR) gets
                    // the styled runs, not an empty node patched later.
                    let initial = runtime_world::untrack(|| compute());
                    #[cfg(feature = "robot")]
                    {
                        robot_label = Some(runtime_shared::styled_text::plain_text_of(&initial));
                    }
                    let initial = Rc::new(initial);
                    let scaled = crate::text_scaling::scale_runs(&initial, text_host, run_cap);
                    let node = create_styled(&mut *backend.borrow_mut(), &scaled, &prim.a11y, selectable, live_selectable);
                    // A live list can gain a link on any change, so it
                    // always gets the handler; the backend wires native
                    // link handling only while the runs carry one.
                    install_link_handler(&mut *backend.borrow_mut(), &node, prim.on_link.clone());
                    let current = Rc::new(RefCell::new(initial));
                    let b = backend.clone();
                    let n = node.clone();
                    let cur = current.clone();
                    let mut first = true;
                    let _binding = effect(move || {
                        // Every fire reads `compute` TRACKED (that is the
                        // subscription); the first fire's runs are what
                        // was just created, so it skips the backend call.
                        let runs = compute();
                        if std::mem::take(&mut first) {
                            return;
                        }
                        let runs = Rc::new(runs);
                        let scaled = crate::text_scaling::scale_runs(&runs, text_host, run_cap);
                        b.borrow_mut().update_styled_text(&n, &scaled);
                        *cur.borrow_mut() = runs;
                    });
                    (node, current)
                }
            };
            // Theme swap: per-run colors/sizes are `Tokenized`. Web emits
            // them as `var()` (the cascade re-tints and the driver stops
            // before fan-out); every other backend resolves tokens when it
            // realizes the runs, so the node re-realizes its CURRENT runs
            // from the theme cohort. Without this a native styled run keeps
            // the previous theme's colors after a light/dark switch.
            crate::theme::ensure_theme_driver(&backend);
            let ctx = crate::theme::theme_ctx();
            let b = backend.clone();
            let n = node.clone();
            // The cohort's driver also follows the OS text size, so the runs
            // re-scale here; `current` holds them at their designed sizes.
            let cohort_id = crate::theme::cohort_register(Rc::new(move || {
                let runs = current.borrow().clone();
                let scaled = crate::text_scaling::scale_runs(&runs, text_host, run_cap);
                b.borrow_mut().update_styled_text(&n, &scaled);
            }));
            on_teardown(move || ctx.cohort_unregister(cohort_id));
            node
        }
    };
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Text), |_| {});
    if let Value::Dyn(f) = prim.selectable {
        let b = backend.clone();
        let n = node.clone();
        super::bind_changes(f, move |&on| b.borrow_mut().set_text_selectable(&n, on));
    }
    #[cfg(feature = "robot")]
    let _robot = crate::robot::register_mount(
        &backend,
        &node,
        crate::robot::ElementKind::Text,
        prim.test_id,
        robot_label,
        robot_label_fn,
        crate::robot::MountActions::default(),
    );
    if let Some(style) = prim.style {
        // A text node: its style follows the OS text size even when it sets
        // no size (`crate::text_scaling`).
        crate::text_scaling::attaching_text(|| attach_style(&backend, &node, style));
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    } else {
        crate::text_scaling::follow_unstyled(&backend, &node, crate::text_scaling::TextKind::Label);
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_text_handle(&node);
        fill(handle);
    }
    node
}

/// Give a styled node the callback its link runs activate: the app's
/// `on_link` first, then the platform default unless it handled the link
/// ([`activate_link`](runtime_shared::styled_text::activate_link)).
pub(crate) fn install_link_handler<H: TextOps>(
    backend: &mut H,
    node: &H::Node,
    on_link: Option<runtime_shared::styled_text::LinkHandler>,
) {
    // Inside a sandboxed tree a run's link opens only when the app's
    // policy says so ([`crate::sandbox`]); the default opener is never
    // reached with a URL the policy refused.
    let on_link = match crate::sandbox::current() {
        None => on_link,
        Some(policy) => Some(Rc::new(move |target: String| {
            use runtime_shared::styled_text::LinkAction;
            let action = on_link.as_ref().map_or(LinkAction::Open, |h| h(target.clone()));
            if action == LinkAction::Open && !policy.may_open(&target) {
                crate::sandbox::denied(&format!("opening `{target}` from a text link"));
                return LinkAction::Handled;
            }
            action
        }) as runtime_shared::styled_text::LinkHandler),
    };
    backend.set_text_link_handler(
        node,
        Rc::new(move |target: &str| runtime_shared::styled_text::activate_link(target, on_link.as_ref())),
    );
}

/// A plain text node, selectable or not (`TextPrim::selectable`).
fn create_plain<H: TextOps>(
    backend: &mut H,
    content: &str,
    a11y: &runtime_shared::accessibility::AccessibilityProps,
    selectable: bool,
    live: bool,
) -> H::Node {
    if live {
        backend.create_switchable_text(content, selectable, a11y)
    } else if selectable {
        backend.create_selectable_text(content, a11y)
    } else {
        backend.create_text(content, a11y)
    }
}

/// A styled-runs text node, selectable or not.
fn create_styled<H: TextOps>(
    backend: &mut H,
    runs: &[TextRun],
    a11y: &runtime_shared::accessibility::AccessibilityProps,
    selectable: bool,
    live: bool,
) -> H::Node {
    if live {
        backend.create_switchable_styled_text(runs, selectable, a11y)
    } else if selectable {
        backend.create_selectable_styled_text(runs, a11y)
    } else {
        backend.create_styled_text(runs, a11y)
    }
}

/// Mount a `button`.
///
/// Sequence: `create_button(initial label, action, icons)` →
/// attach_style → ref-fill → disabled binding (`set_disabled` + the
/// style state-setter's `DISABLED` bit) → label binding effect for `Dyn`
/// labels (`update_button_label`, first fire at mount).
pub fn mount_button<H>(cx: &mut MountCx<'_, H>, mut prim: ButtonPrim, _children: Vec<Element>) -> H::Node
where
    H: ButtonOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let (initial_label, dyn_label) = match prim.label {
        Value::Const(s) => (s, None),
        Value::Dyn(f) => (f(), Some(f)),
    };
    // Box → Rc so the robot's live-label recompute can share the label
    // closure with the update binding (see `mount_text`).
    #[cfg(feature = "robot")]
    let dyn_label: Option<std::rc::Rc<dyn Fn() -> String>> = dyn_label.map(std::rc::Rc::from);
    // The Action's `fire` is an author callback like any other.
    let alive = crate::callback_guard::ScopeAlive::current();
    let guarded_press = runtime_shared::Action {
        fire: alive.wrap0(prim.on_press.fire.clone()),
        ..prim.on_press.clone()
    };
    let leading = prim.leading_icon.as_ref().map(initial_of);
    let trailing = prim.trailing_icon.as_ref().map(initial_of);
    let live_a11y = prim.a11y.resolve();
    let node = backend.borrow_mut().create_button(
        &initial_label,
        &guarded_press,
        leading.as_ref(),
        trailing.as_ref(),
        &prim.a11y,
    );
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Button), |_| {});
    let (leading, trailing) = (prim.leading_icon, prim.trailing_icon);
    if matches!(leading, Some(Value::Dyn(_))) || matches!(trailing, Some(Value::Dyn(_))) {
        let b = backend.clone();
        let n = node.clone();
        super::bind_changes(
            move || (leading.as_ref().map(Value::get), trailing.as_ref().map(Value::get)),
            move |(leading, trailing)| {
                b.borrow_mut().update_button_icons(&n, leading.as_ref(), trailing.as_ref())
            },
        );
    }
    // Robot: `click` is the action's fire (the same `Rc<dyn Fn()>`
    // runtime backends invoke on tap). A
    // button is inert natively when disabled, so the robot refuses it from
    // the state below rather than through a press-block.
    #[cfg(feature = "robot")]
    let robot_disabled = std::rc::Rc::new(std::cell::Cell::new(false));
    #[cfg(feature = "robot")]
    let _robot = {
        let robot_label_fn = dyn_label.clone().map(|f| {
            std::rc::Rc::new(move || Some(runtime_world::untrack(|| f())))
                as std::rc::Rc<dyn Fn() -> Option<String>>
        });
        #[cfg(feature = "ui-overlay")]
        let robot_label_fn = robot_label_fn
            .or_else(|| Some(crate::robot::patchable_label(cx, Some(initial_label.clone()))));
        crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::Button,
            prim.test_id,
            Some(initial_label.clone()),
            robot_label_fn,
            crate::robot::MountActions {
                click: Some(prim.on_press.fire.clone()),
                state: Some({
                    let disabled = robot_disabled.clone();
                    std::rc::Rc::new(move || crate::robot::ElementState {
                        disabled: Some(disabled.get()),
                        ..Default::default()
                    })
                }),
                ..Default::default()
            },
        )
    };
    // A button's label is text: its style follows the OS text size even
    // when it sets no size, and an unstyled button follows it from the
    // backend's button size (`crate::text_scaling`).
    let state_setter = match prim.style {
        Some(style) => {
            let setter = crate::text_scaling::attaching(crate::text_scaling::TextKind::Button, || {
                attach_style(&backend, &node, style)
            });
            #[cfg(feature = "robot")]
            crate::robot::link_interaction(&_robot);
            Some(setter)
        }
        None => {
            crate::text_scaling::follow_unstyled(&backend, &node, crate::text_scaling::TextKind::Button);
            None
        }
    };
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_button_handle(&node);
        fill(handle);
    }
    if let Some(disabled) = prim.disabled {
        // A real widget goes inert natively via set_disabled — no
        // press-block flag (that's the bare-pressable path). The
        // DISABLED state-bit flip rides the styled setter so a
        // `state disabled { … }` overlay applies.
        let b = backend.clone();
        let n = node.clone();
        #[cfg(feature = "robot")]
        let robot_disabled = robot_disabled.clone();
        bind_value(disabled, move |&d| {
            #[cfg(feature = "robot")]
            robot_disabled.set(d);
            b.borrow_mut().set_disabled(&n, d);
            if let Some(setter) = state_setter.as_ref() {
                setter(runtime_shared::StateBits::DISABLED, d);
            }
        });
    }
    if let Some(f) = dyn_label {
        let b = backend.clone();
        let n = node.clone();
        let _binding = effect(move || {
            let label = f();
            b.borrow_mut().update_button_label(&n, &label);
        });
    }
    node
}

// ===========================================================================
// Tests — the JS text-binding fast path (fallback + Value paths are
// covered by scene-parity goldens and the vocab integration suite).
// ===========================================================================

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_scene::{realize, Host, Registry};
    use runtime_world::{signal, World};

    use crate::builders::{self, TextContent as _};
    use crate::glue::{__idealyst_text_from_parts, ReactiveTextSlot as _, TextSlotPart};
    use crate::prims::{PrimCell, TextPrim};

    /// Minimal TextOps host recording the JS text-binding surface.
    #[derive(Default)]
    struct JsTextHost {
        supports_js: bool,
        next_text_id: u32,
        registered: Vec<(u32, Vec<u64>, Vec<String>, Vec<String>)>,
        released_bindings: Vec<u32>,
        released_ids: Vec<u32>,
        notified: Rc<RefCell<Vec<(u64, String)>>>,
        updates_by_id: Vec<(u32, String)>,
        /// The `selectable` each switchable create started with.
        switchable: Vec<bool>,
    }

    impl Host for JsTextHost {
        type Node = u32;
        fn insert(&mut self, _p: &mut u32, _c: u32) {}
        fn insert_at(&mut self, _p: &mut u32, _c: u32, _i: usize) {}
        fn remove_child(&mut self, _p: &u32, _c: &u32) {}
        fn clear_children(&mut self, _n: &u32) {}
        fn create_anchor(&mut self) -> u32 {
            0
        }
        fn supports_splice(&self) -> bool {
            true
        }
    }
    impl crate::caps::A11yOps for JsTextHost {}
    impl crate::caps::ViewOps for JsTextHost {
        fn create_view(&mut self, _a11y: &AccessibilityProps) -> u32 {
            0
        }
    }
    impl crate::caps::DocumentOps for JsTextHost {}
    impl crate::caps::AssetOps for JsTextHost {}
    impl crate::caps::AppEnvOps for JsTextHost {}
    impl crate::caps::IntrospectionOps for JsTextHost {}
    impl crate::caps::StyleOps for JsTextHost {
        fn apply_style(&mut self, _node: &u32, _style: &Rc<runtime_shared::StyleRules>) {}
    }
    impl crate::caps::TextOps for JsTextHost {
        fn create_text(&mut self, _content: &str, _a11y: &AccessibilityProps) -> u32 {
            100
        }
        fn update_text(&mut self, _node: &u32, _content: &str) {}
        fn create_switchable_text(&mut self, _content: &str, selectable: bool, _a11y: &AccessibilityProps) -> u32 {
            self.switchable.push(selectable);
            300
        }
        fn set_text_selectable(&mut self, _node: &u32, _selectable: bool) {}
        fn create_text_with_id(
            &mut self,
            _content: &str,
            _a11y: &AccessibilityProps,
        ) -> Option<(u32, u32)> {
            let id = self.next_text_id;
            self.next_text_id += 1;
            Some((200 + id, id))
        }
        fn update_text_by_id(&mut self, id: u32, content: String) {
            self.updates_by_id.push((id, content));
        }
        fn release_text_id(&mut self, id: u32) {
            self.released_ids.push(id);
        }
        fn supports_js_text_bindings(&self) -> bool {
            self.supports_js
        }
        fn register_reactive_text_binding(
            &mut self,
            text_id: u32,
            signal_ids: &[u64],
            template_parts: &[&str],
            initial_values: &[&str],
            _stringifiers: &[Rc<dyn Fn() -> String>],
        ) {
            self.registered.push((
                text_id,
                signal_ids.to_vec(),
                template_parts.iter().map(|s| s.to_string()).collect(),
                initial_values.iter().map(|s| s.to_string()).collect(),
            ));
        }
        fn release_reactive_text_binding(&mut self, text_id: u32) {
            self.released_bindings.push(text_id);
        }
        fn notify_signal_text_js(&mut self, signal_id: u64, value: &str) {
            self.notified.borrow_mut().push((signal_id, value.to_string()));
        }
    }

    fn registry() -> Registry<JsTextHost> {
        let mut registry: Registry<JsTextHost> = Registry::new();
        registry.register::<PrimCell<TextPrim>, _>(|cx, p, children| {
            super::mount_text(cx, p.take(), children)
        });
        registry
    }

    fn fstring_text(sig: runtime_world::Signal<u32>) -> runtime_scene::Element {
        let assembled = __idealyst_text_from_parts(vec![
            TextSlotPart::Lit("g="),
            TextSlotPart::Slot(sig.__idealyst_text_slot(|d| format!("{d}"))),
        ]);
        builders::text().content(assembled).build()
    }

    /// Fast path (`hier_global`'s shape): the structured binding is
    /// registered ONCE, NO per-leaf effect runs on a commit — one
    /// per-signal notifier ships the formatted value; teardown releases
    /// binding + id.
    #[test]
    fn js_binding_fast_path_registers_and_fans_out_via_one_notifier() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsTextHost {
            supports_js: true,
            ..Default::default()
        }));
        let registry = Rc::new(registry());
        let (sig, realized) = world.enter(|| {
            let sig = signal(0u32);
            let realized = realize(
                &backend,
                &registry,
                runtime_scene::fragment(vec![fstring_text(sig), fstring_text(sig)]),
            );
            (sig, realized)
        });
        {
            let b = backend.borrow();
            assert_eq!(b.registered.len(), 2, "one registration per leaf");
            let (text_id, ids, parts, initials) = &b.registered[0];
            assert_eq!(*text_id, 0);
            assert_eq!(ids, &vec![sig.raw_id()]);
            assert_eq!(parts, &vec!["g=".to_string(), String::new()]);
            assert_eq!(initials, &vec!["0".to_string()]);
            // Seeding: the (deduped) notifier's creation run shipped the
            // initial value once for BOTH leaves.
            assert_eq!(&*b.notified.borrow(), &vec![(sig.raw_id(), "0".to_string())]);
            assert!(b.updates_by_id.is_empty(), "no per-leaf effect on the fast path");
        }

        // One commit → exactly ONE notify (not per leaf), and still no
        // Rust-side text updates.
        world.enter(|| sig.set(7));
        world.flush();
        {
            let b = backend.borrow();
            assert_eq!(
                &*b.notified.borrow(),
                &vec![
                    (sig.raw_id(), "0".to_string()),
                    (sig.raw_id(), "7".to_string()),
                ],
                "shared-signal fan-out is ONE notify per commit"
            );
            assert!(b.updates_by_id.is_empty());
        }

        // Teardown: release binding then id, per leaf.
        drop(realized);
        let b = backend.borrow();
        assert_eq!(b.released_bindings, vec![0, 1]);
        assert_eq!(b.released_ids, vec![0, 1]);
    }

    /// The per-signal notifier must die with the signal it reads. It was
    /// world-root-owned, so when ONE flush both changed a memo (queuing
    /// the notifier) and unmounted the subtree that owned the memo (the
    /// Inspector's Disconnect while a snapshot frame landed), the
    /// notifier still ran and read the freed memo: `stale-signal-handle`.
    #[test]
    fn regression_notifier_does_not_outlive_the_signal_it_reads() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsTextHost { supports_js: true, ..Default::default() }));
        let registry = Rc::new(registry());
        type Subtree = (runtime_scene::Realized<u32>, runtime_world::Owned);
        let held: Rc<RefCell<Option<Subtree>>> = Rc::default();
        let input = world.enter(|| {
            let input = signal(1u32);
            let (realized, owned) = runtime_world::collect_owned(|| {
                let doubled = runtime_world::memo(move || input.get() * 2);
                let assembled = __idealyst_text_from_parts(vec![
                    TextSlotPart::Lit("d="),
                    TextSlotPart::Slot(doubled.__idealyst_text_slot(|d| format!("{d}"))),
                ]);
                realize(&backend, &registry, builders::text().content(assembled).build())
            });
            *held.borrow_mut() = Some((realized, owned));
            // Created after the subtree, so it's queued ahead of the
            // notifier the memo's commit dirties: the unmount runs first
            // in the flush, exactly as the `if` driver did.
            let held = held.clone();
            let _unmount = runtime_world::effect(move || {
                if input.get() > 1 {
                    held.borrow_mut().take();
                }
            });
            input
        });
        assert_eq!(backend.borrow().notified.borrow().last().map(|(_, v)| v.clone()), Some("2".into()));

        world.enter(|| input.set(5));
        world.flush(); // panicked `stale-signal-handle` before the fix

        assert!(held.borrow().is_none(), "the subtree unmounted");
        assert_eq!(backend.borrow().released_bindings, vec![0]);
        assert!(
            backend.borrow().notified.borrow().iter().all(|(_, v)| v != "10"),
            "the freed memo's notifier never ran"
        );
    }

    /// The notifier is shared by every binding to its signal and lives
    /// exactly as long as the LAST of them: unmounting one binding keeps
    /// the others fed, unmounting all frees it, and a later binding
    /// installs (and seeds) a fresh one.
    #[test]
    fn notifier_lives_while_any_binding_does() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsTextHost { supports_js: true, ..Default::default() }));
        let registry = Rc::new(registry());
        let notified = backend.borrow().notified.clone();
        let (sig, first, second) = world.enter(|| {
            let sig = signal(0u32);
            (sig, realize(&backend, &registry, fstring_text(sig)), realize(&backend, &registry, fstring_text(sig)))
        });
        assert_eq!(notified.borrow().len(), 1, "one shared notifier, seeded once");

        drop(first);
        world.enter(|| sig.set(1));
        world.flush();
        assert_eq!(notified.borrow().last(), Some(&(sig.raw_id(), "1".to_string())), "the survivor is still fed");

        drop(second);
        world.enter(|| sig.set(2));
        world.flush();
        assert_eq!(notified.borrow().len(), 2, "no binding left: the notifier is gone");

        let _third = world.enter(|| realize(&backend, &registry, fstring_text(sig)));
        assert_eq!(notified.borrow().last(), Some(&(sig.raw_id(), "2".to_string())), "a new binding re-seeds");
        world.enter(|| sig.set(3));
        world.flush();
        assert_eq!(notified.borrow().last(), Some(&(sig.raw_id(), "3".to_string())));
    }

    /// Without JS-binding support the SAME source lowers to the Bound
    /// shape: batched-id effect via `compute_fallback` (reactivity
    /// identical, delivery via effect).
    #[test]
    fn js_binding_falls_back_to_bound_effect_without_support() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsTextHost {
            supports_js: false,
            ..Default::default()
        }));
        let registry = Rc::new(registry());
        let (sig, _realized) = world.enter(|| {
            let sig = signal(0u32);
            let realized = realize(&backend, &registry, fstring_text(sig));
            (sig, realized)
        });
        assert_eq!(
            backend.borrow().updates_by_id,
            vec![(0, "g=0".to_string())],
            "fallback effect's first fire renders the whole text"
        );
        assert!(backend.borrow().registered.is_empty(), "no JS registration");
        world.enter(|| sig.set(3));
        world.flush();
        assert_eq!(
            backend.borrow().updates_by_id.last(),
            Some(&(0, "g=3".to_string()))
        );
    }

    /// Only a LIVE `selectable` asks for a node that can be switched; a
    /// fixed one is created as before.
    #[test]
    fn a_live_selectable_creates_a_switchable_text() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsTextHost::default()));
        let registry = Rc::new(registry());
        let _realized = world.enter(|| {
            let on = signal(false);
            let fixed = realize(&backend, &registry, builders::text().content("a").selectable(true).build());
            let live = realize(
                &backend,
                &registry,
                builders::text().content("b").selectable(move || on.get()).build(),
            );
            (fixed, live)
        });
        assert_eq!(backend.borrow().switchable, vec![false]);
    }
}
