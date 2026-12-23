//! Text (plain, styled-runs, batched-id fast path, JS bindings) and
//! button capabilities.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::icon::IconData;
use runtime_shared::styled_text::{plain_text_of, TextRun};
use runtime_shared::{Action, ButtonHandle, TextHandle};
use runtime_scene::Host;

use super::noop;

/// The `text` primitive: plain and styled-run creation/update, the
/// batched `*_by_id` FFI fast path, and backend-side reactive text
/// bindings. Mounted by `handlers/text.rs`.
pub trait TextOps: Host {
    /// A live `text(selectable = …)`, on a node made by any of the text
    /// create methods.
    #[allow(unused_variables)]
    fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
        unimplemented!("set_text_selectable not implemented for this backend")
    }

    /// Create a text node with static content.
    fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node;

    /// Text node whose content is a list of inline-styled runs.
    /// Default lowers to [`create_text`](Self::create_text) with the
    /// concatenated plain text (styling degrades, words render).
    fn create_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        self.create_text(&plain_text_of(runs), a11y)
    }

    /// A text node the reader can select and copy (`text(selectable =
    /// true)`), with the platform's own selection. Default: an ordinary
    /// [`create_text`](Self::create_text) — a backend without selectable
    /// text renders it unselectable. A separate create rather than a
    /// setter because a backend may need a different native widget for
    /// selectable text (Android: a `TextView`, not its self-drawing
    /// label), which only creation can choose.
    fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        self.create_text(content, a11y)
    }

    /// [`create_styled_text`](Self::create_styled_text), selectable. See
    /// [`create_selectable_text`](Self::create_selectable_text).
    fn create_selectable_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        self.create_styled_text(runs, a11y)
    }

    /// A text whose `selectable` is live: created showing `selectable`,
    /// switched later through
    /// [`set_text_selectable`](Self::set_text_selectable). The default is
    /// the node a fixed value gets. A backend whose selectable text is a
    /// different native widget overrides this with one that can switch
    /// (Android).
    fn create_switchable_text(&mut self, content: &str, selectable: bool, a11y: &AccessibilityProps) -> Self::Node {
        if selectable {
            self.create_selectable_text(content, a11y)
        } else {
            self.create_text(content, a11y)
        }
    }

    /// [`create_switchable_text`](Self::create_switchable_text) for styled
    /// runs.
    fn create_switchable_styled_text(&mut self, runs: &[TextRun], selectable: bool, a11y: &AccessibilityProps) -> Self::Node {
        if selectable {
            self.create_selectable_styled_text(runs, a11y)
        } else {
            self.create_styled_text(runs, a11y)
        }
    }

    /// Re-realize a styled text node's runs (theme/token swap).
    /// Default mirrors `create_styled_text`: plain-concat via
    /// [`update_text`](Self::update_text).
    fn update_styled_text(&mut self, node: &Self::Node, runs: &[TextRun]) {
        self.update_text(node, &plain_text_of(runs));
    }

    /// Give a styled text node the callback its link runs
    /// ([`TextRun::link`](runtime_shared::TextRun::link)) activate. The
    /// backend keeps it for the node's life (it survives
    /// [`update_styled_text`](Self::update_styled_text)) and calls it with
    /// the run's target when a link is activated: a primary click or tap
    /// on the run, Enter on a focused link, or the accessibility
    /// "activate" action. A backend that renders link runs also shows a
    /// pointer cursor over them and exposes them with the link role.
    ///
    /// The text handler (and the markdown SDK) installs it right after
    /// creation, on every node built from a run list that has, or may
    /// later get, a link; the callback already applies the app's
    /// `on_link` and the open-by-default rule
    /// ([`activate_link`](runtime_shared::styled_text::activate_link)), so
    /// the backend only reports which target was hit. Default: no-op — a
    /// backend without link runs renders them as their styled words, inert.
    #[allow(unused_variables)]
    fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {}

    /// Replace a text node's content.
    fn update_text(&mut self, node: &Self::Node, content: &str);

    /// Optional batched-text-update fast path: return `Some((node, id))`
    /// to receive subsequent updates via
    /// [`update_text_by_id`](Self::update_text_by_id).
    fn create_text_with_id(
        &mut self,
        _content: &str,
        _a11y: &AccessibilityProps,
    ) -> Option<(Self::Node, u32)> {
        None
    }

    /// Companion to [`create_text_with_id`](Self::create_text_with_id).
    /// Takes `String` by value so the caller's allocation moves into
    /// the backend's pending buffer.
    fn update_text_by_id(&mut self, _id: u32, _content: String) {
        unreachable!(
            "update_text_by_id called without a matching create_text_with_id override; \
             a backend that returns Some(_) from create_text_with_id must also override \
             update_text_by_id"
        )
    }

    /// Release an id assigned by [`create_text_with_id`](Self::create_text_with_id).
    fn release_text_id(&mut self, _id: u32) {}

    /// `true` if this backend implements
    /// [`register_reactive_text_binding`](Self::register_reactive_text_binding).
    fn supports_js_text_bindings(&self) -> bool {
        false
    }

    /// Register a pre-decomposed reactive text binding with the
    /// backend's own fan-out path (no Rust Effect per fire).
    fn register_reactive_text_binding(
        &mut self,
        _text_id: u32,
        _signal_ids: &[u64],
        _template_parts: &[&str],
        _initial_values: &[&str],
        _stringifiers: &[Rc<dyn Fn() -> String>],
    ) {
        unreachable!(
            "register_reactive_text_binding called without an override; \
             a backend that returns true from supports_js_text_bindings must \
             also override register_reactive_text_binding"
        )
    }

    /// Release a binding registered via
    /// [`register_reactive_text_binding`](Self::register_reactive_text_binding).
    fn release_reactive_text_binding(&mut self, _text_id: u32) {}

    /// The string sibling of `StyleOps::notify_signal_value_js`: ship a
    /// `(signal_id, formatted value)` change to the backend's JS-side
    /// binding dispatcher. World signals have no write hook, so the text
    /// handler's per-signal notifier effect (see
    /// `style_attach::acquire_signal_notifier`) delivers
    /// commits through this method instead. Default no-op — only
    /// backends returning `true` from
    /// [`supports_js_text_bindings`](Self::supports_js_text_bindings)
    /// need to override.
    fn notify_signal_text_js(&mut self, _signal_id: u64, _value: &str) {}

    /// The metrics of `spec` as this backend's text primitive lays it out
    /// (`runtime_shared::font_metrics`): the advance of one `M`, the line
    /// height a `text` in that font gets, ascent, descent, whether the
    /// resolved face is fixed-pitch, and its family. Resolve the family the
    /// way the text path does, so the numbers match real text.
    /// `spec.size` arrives already scaled by the OS text size and the
    /// app's `TextScaling`, the size such a text draws at; measure at it
    /// as given.
    ///
    /// `None` when there is no answer now. A backend that answers later
    /// (runtime-server's round trip to the client) calls
    /// `runtime_shared::backend::report_font_metrics`; any backend calls
    /// `runtime_shared::backend::fonts_changed` when its fonts change (a
    /// web font loads, a typeface registers). Default: `None`, a backend
    /// without text measurement.
    #[allow(unused_variables)]
    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        None
    }

    /// Imperative-ref handle for a text node. Default: no-op.
    #[allow(unused_variables)]
    fn make_text_handle(&self, node: &Self::Node) -> TextHandle {
        TextHandle::new(Rc::new(()), &noop::NoopTextOps)
    }
}

/// The `button` primitive. `: TextOps` because the
/// `update_button_label` default lowers to
/// `update_text` (most platforms share the underlying set-text API).
pub trait ButtonOps: TextOps {
    /// A live `leading_icon` / `trailing_icon`: both, as they now are.
    #[allow(unused_variables)]
    fn update_button_icons(&mut self, node: &Self::Node, leading: Option<&runtime_shared::primitives::icon::IconData>,
        trailing: Option<&runtime_shared::primitives::icon::IconData>) {
        unimplemented!("update_button_icons not implemented for this backend")
    }

    /// Create a button with label, action, and optional icons.
    fn create_button(
        &mut self,
        label: &str,
        on_click: &Action,
        leading_icon: Option<&IconData>,
        trailing_icon: Option<&IconData>,
        a11y: &AccessibilityProps,
    ) -> Self::Node;

    /// Update a button's visible label (reactive label prop).
    #[allow(unused_variables)]
    fn update_button_label(&mut self, node: &Self::Node, label: &str) {
        self.update_text(node, label);
    }

    /// Imperative-ref handle for a button. Default: no-op.
    #[allow(unused_variables)]
    fn make_button_handle(&self, node: &Self::Node) -> ButtonHandle {
        ButtonHandle::new(Rc::new(()), &noop::NoopButtonOps)
    }
}
