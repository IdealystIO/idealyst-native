//! BUILD-TREE introspection for idea-ui's (and idea-ui-nav's) unit
//! tests.
//!
//! `Element::Item { data: Box<dyn Any>, .. }` erases the primitive
//! payload, so a test can't pattern-match a built tree directly. This
//! module is the assertion surface instead: [`classify`] downcasts ONE
//! element's payload against each modeled primitive and maps it to the
//! normalized [`P`] mirror.
//!
//! Normalizations:
//! - reactive props are EVALUATED to their current value (`disabled`,
//!   icon `color`, text-input `secure`) — assertions compare values,
//!   not reactive wrappers;
//! - handler presence collapses to `bool` (`on_touch`, `on_hover`,
//!   `on_focus`, `ref_fill`) — tests only ever asserted `is_some()`;
//! - styles normalize to [`TStyle`] (sheet application vs raw rules,
//!   static vs closure), resolvable via [`TStyle::resolve`].
//!
//! Hidden from docs: test support, not component surface.

use std::rc::Rc;

use runtime_core::accessibility::AccessibilityProps;
use runtime_core::primitives::portal::PortalTarget;
use runtime_core::{resolve_style, Color, Element, IconData, StyleApplication, StyleRules};

/// Normalized style slot — see module docs.
pub enum TStyle {
    /// A static sheet application (`stylesheet!` builder output).
    App(StyleApplication),
    /// A reactive sheet application.
    AppFn(Box<dyn Fn() -> StyleApplication>),
    /// Pre-resolved rules (no sheet).
    Rules(Rc<StyleRules>),
    /// A reactive resolved-rules closure.
    RulesFn(Box<dyn Fn() -> Rc<StyleRules>>),
    /// A build-time-minted class stamp (premint-cfg builds only). Carries
    /// no resolvable rules — assertions compare the class list and the
    /// optional inline layer.
    Preminted {
        class: String,
        inline: Option<Rc<StyleRules>>,
    },
    /// The reactive preminted counterpart — evaluate for the current
    /// class list.
    PremintedFn(Box<dyn Fn() -> String>),
}

impl TStyle {
    /// Resolve to concrete rules (through the shared sheet engine for
    /// the application variants).
    pub fn resolve(&self) -> Rc<StyleRules> {
        match self {
            TStyle::App(app) => resolve_style(app),
            TStyle::AppFn(f) => resolve_style(&f()),
            TStyle::Rules(r) => r.clone(),
            TStyle::RulesFn(f) => f(),
            TStyle::Preminted { .. } | TStyle::PremintedFn(_) => panic!(
                "test_support: a preminted class stamp carries no resolvable \
                 rules — assert on the class list instead"
            ),
        }
    }

    /// The sheet application (static or evaluated). Panics for raw-rules
    /// styles — a test reaching for variants/sheet data on a rules-only
    /// style is asserting the wrong thing.
    pub fn application(&self) -> StyleApplication {
        match self {
            TStyle::App(app) => app.clone(),
            TStyle::AppFn(f) => f(),
            TStyle::Rules(_) | TStyle::RulesFn(_) => {
                panic!("test_support: style is raw rules, not a sheet application")
            }
            TStyle::Preminted { .. } | TStyle::PremintedFn(_) => {
                panic!("test_support: style is a preminted class stamp, not a sheet application")
            }
        }
    }

    /// Whether this is one of the REACTIVE variants.
    pub fn is_reactive(&self) -> bool {
        matches!(self, TStyle::AppFn(_) | TStyle::RulesFn(_) | TStyle::PremintedFn(_))
    }
}

/// The normalized primitive mirror — one arm per modeled primitive.
pub enum P {
    View {
        children: Vec<Element>,
        style: Option<TStyle>,
        preserves_focus: bool,
        keeps_keyboard: bool,
        on_touch: bool,
        on_hover: bool,
        on_focus: bool,
        ref_fill: bool,
        accessibility: AccessibilityProps,
        /// `Some` for a `keyboard_avoiding_view`.
        keyboard_avoid: Option<runtime_core::KeyboardAvoid>,
    },
    Text {
        /// Current content when statically knowable (`None` for bound /
        /// styled-runs sources).
        text: Option<String>,
        style: Option<TStyle>,
        accessibility: AccessibilityProps,
    },
    Pressable {
        children: Vec<Element>,
        on_click: Rc<dyn Fn()>,
        style: Option<TStyle>,
        /// Evaluated current value.
        disabled: Option<bool>,
        preserves_focus: bool,
        ref_fill: bool,
        accessibility: AccessibilityProps,
    },
    Icon {
        data: IconData,
        /// Evaluated current value.
        color: Option<Color>,
        style: Option<TStyle>,
    },
    TextInput {
        /// Current controlled value.
        value: String,
        on_change: Rc<dyn Fn(String)>,
        on_focus: bool,
        /// The `on_paste` handler, when one is attached.
        on_paste: Option<Rc<dyn Fn(&runtime_core::PasteEvent)>>,
        /// Evaluated current value.
        secure: bool,
        /// Evaluated current soft-keyboard hint.
        keyboard: runtime_core::KeyboardKind,
        /// Evaluated current return-key label.
        return_key: runtime_core::ReturnKey,
        /// Evaluated current placeholder ink.
        placeholder_color: Option<Color>,
        /// The mount-time `autofocus` flag.
        autofocus: bool,
        /// The input's accessible name (`a11y.label`).
        a11y_label: Option<String>,
        style: Option<TStyle>,
    },
    TextArea {
        /// The `on_paste` handler, when one is attached.
        on_paste: Option<Rc<dyn Fn(&runtime_core::PasteEvent)>>,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        /// Evaluated current placeholder ink.
        placeholder_color: Option<Color>,
        /// The mount-time `autofocus` flag.
        autofocus: bool,
        /// The text area's accessible name (`a11y.label`).
        a11y_label: Option<String>,
        style: Option<TStyle>,
        ref_fill: bool,
    },
    ScrollView {
        children: Vec<Element>,
        style: Option<TStyle>,
    },
    ActivityIndicator {
        /// The explicit accent, `None` = the backend default (web:
        /// `currentColor`).
        color: Option<Color>,
    },
    Portal {
        children: Vec<Element>,
        target: PortalTarget,
        /// Whether the portal installs a focus trap. Modelled because a
        /// trap on the WRONG portal is invisible in the tree shape and
        /// very visible to a user: an empty trapping portal bounces focus
        /// out of every sibling portal (see
        /// `popover::dismiss_catcher`'s note).
        trap_focus: bool,
        style: Option<TStyle>,
    },
    Fragment {
        children: Vec<Element>,
    },
    /// A `presence` hole. `child` is the per-mount builder (call it to get
    /// the subtree a mount would build NOW); `exit_ms` is the exit hold.
    Presence {
        child: Box<dyn Fn() -> Element>,
        exit_ms: Option<u32>,
    },
    /// Anything the mirror doesn't model (reactive holes, keyed lists,
    /// external, …) — carries a diagnostic kind name.
    Other(&'static str),
}

impl P {
    /// Children for the container-shaped kinds; panics otherwise (use in
    /// tests that KNOW the shape).
    pub fn children(self) -> Vec<Element> {
        match self {
            P::View { children, .. }
            | P::Pressable { children, .. }
            | P::ScrollView { children, .. }
            | P::Portal { children, .. }
            | P::Fragment { children } => children,
            _ => panic!("test_support: node kind carries no children"),
        }
    }

    /// The style slot for the styled kinds; panics for kinds without one.
    pub fn style(self) -> Option<TStyle> {
        match self {
            P::View { style, .. }
            | P::Text { style, .. }
            | P::Pressable { style, .. }
            | P::Icon { style, .. }
            | P::TextInput { style, .. }
            | P::TextArea { style, .. }
            | P::ScrollView { style, .. }
            | P::Portal { style, .. } => style,
            _ => panic!("test_support: node kind carries no style slot"),
        }
    }
}

pub use imp::{classify, keep_scope};

/// The placeholder ink of every editor (`text_input` / `text_area`) in
/// `el`'s tree, in order.
pub fn editor_placeholder_inks(el: Element) -> Vec<Option<Color>> {
    let mut out = Vec::new();
    fn walk(el: Element, out: &mut Vec<Option<Color>>) {
        match classify(el) {
            P::TextInput { placeholder_color, .. } | P::TextArea { placeholder_color, .. } => out.push(placeholder_color),
            p @ (P::View { .. } | P::Pressable { .. } | P::ScrollView { .. } | P::Portal { .. } | P::Fragment { .. }) => {
                for c in p.children() {
                    walk(c, out);
                }
            }
            _ => {}
        }
    }
    walk(el, &mut out);
    out
}

/// Assert every text node in `el` carries its own color and font size
/// (see [`text_nodes`]), and that there is at least one.
pub fn assert_text_carries_ink(el: Element) {
    let nodes = text_nodes(el);
    assert!(!nodes.is_empty(), "no text nodes found");
    for (text, rules) in nodes {
        let r = rules.unwrap_or_else(|| panic!("text {text:?} is unstyled: native draws it in the system ink and size"));
        assert!(r.color.is_some(), "text {text:?} has no color of its own");
        assert!(r.font_size.is_some(), "text {text:?} has no font size of its own");
    }
}

/// Every text node in `el`'s tree, as its content (when static) and its
/// resolved rules (`None` for an unstyled text). Native text inherits no
/// ink or type from its container, so a component's text must carry its
/// own: tests assert on this.
pub fn text_nodes(el: Element) -> Vec<(Option<String>, Option<Rc<StyleRules>>)> {
    let mut out = Vec::new();
    fn walk(el: Element, out: &mut Vec<(Option<String>, Option<Rc<StyleRules>>)>) {
        match classify(el) {
            P::Text { text, style, .. } => out.push((text, style.map(|s| s.resolve()))),
            p @ (P::View { .. } | P::Pressable { .. } | P::ScrollView { .. } | P::Portal { .. } | P::Fragment { .. }) => {
                for c in p.children() {
                    walk(c, out);
                }
            }
            _ => {}
        }
    }
    walk(el, &mut out);
    out
}

/// The portals `el` mounts, in order: an overlay with a backdrop lowers to
/// `[backdrop portal, content portal]`, one without to its portal alone.
/// Anything that is not a portal comes back as itself.
pub fn portals(el: Element) -> Vec<P> {
    match classify(el) {
        P::Fragment { children } => children.into_iter().flat_map(portals).collect(),
        other => vec![other],
    }
}

mod imp {
    use super::*;
    use runtime_core::{Owned, __Value as Value};
    use runtime_vocabulary::prims::{self, PrimCell};
    use std::cell::RefCell;

    runtime_tls::thread_local! {
        /// Peeled component `Owned` scopes, retained so reactive style
        /// closures extracted from a classified subtree can still read
        /// the component body's signals. Entries become inert when the
        /// test's world drops (`Owned::drop` skips dead arenas), so the
        /// accumulation is bounded by the test process.
        static KEEPALIVE: RefCell<Vec<Owned>> = const { RefCell::new(Vec::new()) };
    }

    fn style(src: Option<runtime_vocabulary::StyleProp>) -> Option<TStyle> {
        use runtime_vocabulary::StyleProp as SP;
        src.map(|s| match s {
            SP::Sheet(app) => TStyle::App(*app),
            SP::SheetDynamic(f) => TStyle::AppFn(f),
            SP::Static(rules) => TStyle::Rules(rules),
            SP::Dynamic(f) => TStyle::RulesFn(f),
            SP::Preminted { class, inline, .. } => {
                TStyle::Preminted { class: class.into_owned(), inline }
            }
            SP::PremintedDynamic { class_of, .. } => TStyle::PremintedFn(class_of),
            _ => panic!("test_support: style prop kind not modeled by the test mirror"),
        })
    }

    fn eval<T: 'static>(v: Value<T>) -> T {
        match v {
            Value::Const(t) => t,
            Value::Dyn(f) => f(),
        }
    }

    /// The accessibility bag as it reads now: a live field's current value.
    fn a11y_now(
        mut prop: runtime_vocabulary::a11y_prop::A11yProp,
    ) -> runtime_core::accessibility::AccessibilityProps {
        match prop.resolve() {
            Some(live) => live.current(),
            None => (*prop).clone(),
        }
    }

    /// Peel `Owned`/single-`Fragment` wrappers, then downcast the erased
    /// `Item` payload against each modeled prim.
    /// Retain a component scope peeled off by hand for the rest of the
    /// test, as [`classify`] does, so a handler taken out of its tree can
    /// still reach the body's signals.
    pub fn keep_scope(owned: Owned) {
        KEEPALIVE.with(|k| k.borrow_mut().push(owned));
    }

    pub fn classify(el: Element) -> P {
        match el {
            Element::Owned { element, owned, .. } => {
                keep_scope(owned);
                classify(*element)
            }
            Element::Fragment(children) => P::Fragment { children },
            Element::Dyn(_) => P::Other("dyn"),
            Element::Keyed { .. } => P::Other("keyed"),
            Element::Many { .. } => P::Other("many"),
            Element::Item { data, children, .. } => classify_item(data, children),
            _ => P::Other("unmodeled"),
        }
    }

    fn classify_item(data: Box<dyn std::any::Any>, children: Vec<Element>) -> P {
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::ViewPrim>>() {
            let p = cell.take();
            return P::View {
                children,
                style: style(p.style),
                preserves_focus: p.preserves_focus.map(|v| eval(*v)).unwrap_or(false),
                keeps_keyboard: p.keeps_keyboard,
                on_touch: p.on_touch.is_some(),
                on_hover: p.on_hover.is_some(),
                on_focus: p.on_focus.is_some(),
                ref_fill: p.ref_fill.is_some(),
                accessibility: a11y_now(p.a11y),
                keyboard_avoid: p.keyboard_avoid.map(|k| runtime_core::KeyboardAvoid {
                    behavior: eval(k.behavior),
                    animated: eval(k.animated),
                }),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::TextPrim>>() {
            let p = cell.take();
            return P::Text {
                text: match p.content {
                    prims::TextSourceProp::Value(Value::Const(s)) => Some(s),
                    _ => None,
                },
                style: style(p.style),
                accessibility: a11y_now(p.a11y),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::PressablePrim>>() {
            let p = cell.take();
            return P::Pressable {
                children,
                on_click: p.on_press,
                style: style(p.style),
                disabled: p.disabled.map(eval),
                preserves_focus: eval(p.preserves_focus),
                ref_fill: p.ref_fill.is_some(),
                accessibility: a11y_now(p.a11y),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::IconPrim>>() {
            let p = cell.take();
            return P::Icon {
                data: eval(p.data),
                color: p.color.map(eval),
                style: style(p.style),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::TextInputPrim>>() {
            let p = cell.take();
            return P::TextInput {
                value: eval(p.value),
                on_change: p.on_change,
                on_focus: p.on_focus.is_some(),
                on_paste: p.on_paste,
                secure: eval(p.secure),
                keyboard: eval(p.keyboard),
                return_key: eval(p.return_key),
                placeholder_color: eval(p.placeholder_color),
                autofocus: p.autofocus,
                a11y_label: a11y_now(p.a11y).label,
                style: style(p.style),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::TextAreaPrim>>() {
            let p = cell.take();
            return P::TextArea {
                on_paste: p.on_paste,
                min_rows: p.min_rows.map(eval),
                max_rows: p.max_rows.map(eval),
                placeholder_color: eval(p.placeholder_color),
                autofocus: p.autofocus,
                a11y_label: a11y_now(p.a11y).label,
                style: style(p.style),
                ref_fill: p.ref_fill.is_some(),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::ScrollViewPrim>>() {
            let p = cell.take();
            return P::ScrollView { children, style: style(p.style) };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::ActivityIndicatorPrim>>() {
            let p = cell.take();
            return P::ActivityIndicator { color: p.color.map(eval) };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::PortalPrim>>() {
            let p = cell.take();
            return P::Portal {
                children,
                target: eval(p.target),
                trap_focus: eval(p.trap_focus),
                style: style(p.style),
            };
        }
        if let Some(cell) = data.downcast_ref::<PrimCell<prims::PresencePrim>>() {
            let p = cell.take();
            return P::Presence { child: p.child, exit_ms: p.exit.map(|a| eval(a).duration_ms) };
        }
        P::Other("unmodeled-item")
    }
}
