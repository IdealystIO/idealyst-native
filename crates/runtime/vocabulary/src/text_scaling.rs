//! Author surface for the OS text-size setting, per world:
//! [`text_scale`] (the platform's setting, followed live),
//! [`set_text_scaling`] / [`text_scaling`] (the app's clamp), and
//! [`scaled_font_size`] (the size a text draws at, for text an app draws
//! itself).
//!
//! The maths lives in `runtime_shared::text_scale`; this module owns the
//! per-world state and the apply seam. Every style the vocabulary hands a
//! backend passes through [`scale_rules`] first, so a native backend
//! receives its text already at the effective size and needs no scaling
//! code of its own. A backend that scales text in its own rendering (web,
//! through CSS `rem`) opts out with `StyleOps::scales_text_itself`.
//!
//! The same seam gives a native `text` the theme's colour and font where its
//! rules name none ([`fill_text_defaults`]).
//!
//! ## A change restyles, nothing rebuilds
//!
//! A new platform setting or a `set_text_scaling` call re-applies every
//! mounted text style against the same resolved rules:
//!
//! - every static style (a sheet's, and raw rules that carry text) is in
//!   the theme cohort, whose driver subscribes to both signals here and
//!   fans the cohort out on a change;
//! - every dynamic style effect reads both signals in [`scale_rules`], so
//!   it re-runs.
//!
//! The backend then sees new font sizes, and its layout key (which holds
//! the size) re-measures the label; boxes around it grow through ordinary
//! layout. Component builds never re-run: mount-time applies read the
//! signals untracked.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::text_scale::{self as shared, FontScale, TextNode, TextScaler, TextScaling};
use runtime_shared::StyleRules;
use runtime_world::{inject, provide, signal, unscoped, untrack, ReadSignal, Signal};

/// The per-world signals: the platform's scaler and the app's scaling.
#[derive(Clone, Copy)]
pub(crate) struct TextScaleCtx {
    scale: Signal<TextScaler>,
    scaling: Signal<TextScaling>,
}

runtime_tls::thread_local! {
    /// Handler fallback (as `app_input`'s): author code reading these from
    /// an event handler runs outside `World::enter`.
    static LAST_CTX: RefCell<Option<TextScaleCtx>> = const { RefCell::new(None) };
    /// Set while a text or text-entry handler attaches its node's style
    /// ([`attaching`]), so the [`TextHost`] each style path captures knows
    /// the node draws text even when its rules set no size, and at which
    /// default size.
    static ATTACHING: std::cell::Cell<Option<TextKind>> = const { std::cell::Cell::new(None) };
}

/// Which kind of text a node draws, for its default size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextKind {
    /// A `text`: `StyleOps::unstyled_font_size`.
    Label,
    /// A `text_input` / `text_area`: `StyleOps::unstyled_input_font_size`.
    Entry,
    /// A `button`'s label: `StyleOps::unstyled_button_font_size`.
    Button,
}

/// Run `f` (a text or text-entry node's `attach_style`) with every
/// [`TextHost`] it captures marked [`TextNode::Text`] at `kind`'s size.
pub(crate) fn attaching<R>(kind: TextKind, f: impl FnOnce() -> R) -> R {
    let was = ATTACHING.with(|t| t.replace(Some(kind)));
    let out = f();
    ATTACHING.with(|t| t.set(was));
    out
}

/// [`attaching`] a `text` node.
pub(crate) fn attaching_text<R>(f: impl FnOnce() -> R) -> R {
    attaching(TextKind::Label, f)
}

pub(crate) fn ctx() -> TextScaleCtx {
    if !runtime_world::is_entered() {
        if let Some(c) = LAST_CTX.with(|c| *c.borrow()) {
            return c;
        }
    }
    if let Some(c) = inject::<TextScaleCtx>() {
        LAST_CTX.with(|l| *l.borrow_mut() = Some(c));
        return c;
    }
    let c = unscoped(|| TextScaleCtx {
        scale: signal(shared::text_scale()),
        scaling: signal(TextScaling::default()),
    });
    unscoped(|| provide(c));
    let scale = c.scale;
    shared::observe_text_scale(move |s| scale.set(s.clone()));
    LAST_CTX.with(|l| *l.borrow_mut() = Some(c));
    c
}

impl TextScaleCtx {
    /// Subscribe the running effect to both signals (the theme driver).
    pub(crate) fn track(&self) {
        let _ = self.scale.get();
        let _ = self.scaling.get();
    }

    /// The factor a backend that scales text itself draws at
    /// (`StyleOps::apply_text_scale`): the effective size of 16px text
    /// over 16, read tracked. 16 is the CSS default size the browser's
    /// setting is measured against; its scaler is linear, so any size
    /// gives the same ratio.
    pub(crate) fn self_scaled_factor(&self) -> f32 {
        const CSS_DEFAULT_SIZE: f32 = 16.0;
        shared::effective_font_size(CSS_DEFAULT_SIZE, &self.scale.get(), &self.scaling.get(), None) / CSS_DEFAULT_SIZE
    }
}

/// The platform's text-size setting, followed live: Dynamic Type on iOS,
/// Font size on Android, Text size on Windows, the browser's default font
/// size. [`TextScaler::NONE`] where the platform has no such setting
/// (macOS, the terminal, SSR) and before the backend's first report.
///
/// Text styled by the framework already follows it; read this for text
/// the app sizes itself, or to show the setting. `scale(size)` is the
/// platform's size for text designed at `size`; `factor()` is the setting
/// as one number, for display.
pub fn text_scale() -> ReadSignal<TextScaler> {
    ctx().scale.read_only()
}

/// The app's scaling, as [`set_text_scaling`] last set it
/// ([`TextScaling::follow`] by default), followed live.
pub fn text_scaling() -> ReadSignal<TextScaling> {
    ctx().scaling.read_only()
}

/// The app's scaling as a plain read, for reports from outside a build
/// (the Robot's `get_app_state`): the entered world's, else the last world
/// that read it, else the default. Creates no state.
pub(crate) fn current_text_scaling() -> TextScaling {
    let c = if runtime_world::is_entered() { Some(ctx()) } else { LAST_CTX.with(|l| *l.borrow()) };
    c.map_or_else(TextScaling::default, |c| untrack(|| c.scaling.get()))
}

/// Set how this world's text follows the OS text size. The default is
/// [`TextScaling::follow`]: follow, no floor, at most 2× the designed size.
///
/// ```ignore
/// set_text_scaling(TextScaling::fixed());            // ignore the setting
/// set_text_scaling(TextScaling::follow().max(1.5));  // a tighter ceiling
/// set_text_scaling(TextScaling::follow().max(f32::INFINITY)); // no ceiling
/// ```
///
/// Call it in the root component, like `install_breakpoints`. Calling it
/// again later restyles every mounted text with no rebuild (an in-app
/// "use system text size" switch). A text can tighten the ceiling with the
/// `font_scale` style property; it cannot loosen it.
pub fn set_text_scaling(scaling: TextScaling) {
    ctx().scaling.set(scaling);
    // `font_metrics` measures at the scaled size: ask again once the
    // write has committed.
    runtime_shared::scheduling::schedule_microtask(runtime_shared::font_metrics::fonts_changed);
}

/// What a text designed at `size` px draws at now, with the app's scaling
/// and an optional per-text cap: for text an app draws itself (graphics, a
/// canvas, an icon that should grow with the label beside it). Reactive:
/// read inside an effect or a reactive prop, it follows a change.
pub fn scaled_font_size(size: f32, cap: Option<FontScale>) -> f32 {
    let c = ctx();
    shared::effective_font_size(size, &c.scale.get(), &c.scaling.get(), cap)
}

/// The size a text designed at `size` px draws at now, as a plain read
/// from outside a build: the platform's text size (or the Robot's held
/// one) and the app's scaling ([`current_text_scaling`]). What
/// `font_metrics` measures at, so its numbers match the scaled text.
pub(crate) fn scaled_size_now(size: f32) -> f32 {
    shared::effective_font_size(size, &shared::text_scale(), &current_text_scaling(), None)
}

/// What [`scale_rules`] needs, captured once per attach: the backend's
/// answers (`StyleOps::scales_text_itself`, `StyleOps::unstyled_font_size`),
/// whether the node draws text, and the world's signals, so a style effect
/// re-firing pays no world-context lookup.
#[derive(Clone, Copy)]
pub(crate) struct TextHost {
    pub scales_itself: bool,
    /// `StyleOps::token_updates_propagate_via_cascade`: the theme driver
    /// never fans the cohort out on such a backend, so a cohort entry
    /// there would never run.
    cascade: bool,
    pub unstyled_size: f32,
    pub node: TextNode,
    /// A `text` node on a backend without `keeps_own_text_defaults`: the
    /// theme fills the colour and font its rules leave out.
    pub themed: bool,
    ctx: TextScaleCtx,
}

impl TextHost {
    /// For the node being attached: [`TextNode::Text`] inside
    /// [`attaching`] (at its kind's default size), else [`TextNode::Any`].
    pub(crate) fn of<H: crate::caps::StyleOps>(backend: &RefCell<H>) -> Self {
        let b = backend.borrow();
        let kind = ATTACHING.with(|t| t.get());
        let (node, unstyled_size) = match kind {
            Some(TextKind::Label) => (TextNode::Text, b.unstyled_font_size()),
            Some(TextKind::Entry) => (TextNode::Text, b.unstyled_input_font_size()),
            Some(TextKind::Button) => (TextNode::Text, b.unstyled_button_font_size()),
            None => (TextNode::Any, b.unstyled_font_size()),
        };
        TextHost {
            scales_itself: b.scales_text_itself(),
            cascade: b.token_updates_propagate_via_cascade(),
            unstyled_size,
            node,
            themed: kind == Some(TextKind::Label) && !b.keeps_own_text_defaults(),
            ctx: ctx(),
        }
    }

    /// Whether rules applied through this host can be moved by the
    /// setting: a text node always can, any other node only when its rules
    /// carry a text property.
    pub(crate) fn may_scale(&self, rules: &StyleRules) -> bool {
        !self.scales_itself && (self.node == TextNode::Text || has_text(rules))
    }

    /// Whether a static apply of `rules` should join the theme cohort to
    /// follow a text-size change, or a theme font change on a themed text.
    pub(crate) fn follows_in_cohort(&self, rules: &StyleRules) -> bool {
        self.themed || (!self.cascade && self.may_scale(rules))
    }

    /// The scaler and scaling now, tracked.
    pub(crate) fn current(&self) -> (TextScaler, TextScaling) {
        (self.ctx.scale.get(), self.ctx.scaling.get())
    }
}

/// `rules` with the theme's text colour and default font where they name
/// none, on a themed `host`; the same `Rc` otherwise. **The one place a
/// native text gets them** (`runtime_shared::text_defaults`), whether its
/// style is absent, static or reactive.
///
/// The font is read at each apply, so callers must hand in rules that have
/// not had it filled earlier: a kept copy would hold the old theme's font
/// across a swap. Re-firing on a swap is the caller's (the theme cohort, or
/// an effect subscribed to the theme version).
pub(crate) fn fill_text_defaults(rules: Rc<StyleRules>, host: TextHost) -> Rc<StyleRules> {
    if !host.themed {
        return rules;
    }
    let font = if rules.font_family.is_none() { crate::theme::default_text_font() } else { None };
    if rules.color.is_some() && font.is_none() {
        return rules;
    }
    let mut owned = (*rules).clone();
    owned.color = Some(runtime_shared::effective_text_color(owned.color.as_ref()));
    owned.font_family = owned.font_family.or(font);
    Rc::new(owned)
}

/// The rules a backend is handed for `rules`: themed
/// ([`fill_text_defaults`]), then with the OS text size applied for `host`.
/// The same `Rc` when neither changes anything. Reads the world's signals
/// TRACKED: a style effect calling it re-runs on a change. A mount-time
/// apply wraps it in `untrack` and relies on the cohort.
pub(crate) fn scale_rules(rules: Rc<StyleRules>, host: TextHost) -> Rc<StyleRules> {
    let rules = fill_text_defaults(rules, host);
    if !host.may_scale(&rules) {
        return rules;
    }
    let (scaler, scaling) = host.current();
    match shared::scale_text_rules(&rules, &scaler, &scaling, host.unstyled_size, host.node) {
        Some(scaled) => Rc::new(scaled),
        None => rules,
    }
}

/// [`scale_rules`] without subscribing the running effect.
pub(crate) fn scale_rules_untracked(rules: Rc<StyleRules>, host: TextHost) -> Rc<StyleRules> {
    if !host.themed && !host.may_scale(&rules) {
        return rules;
    }
    untrack(|| scale_rules(rules, host))
}

/// `runs` with each run's own px size scaled as its node's text, under
/// the node's `cap` (its style's `font_scale`): the same list when nothing
/// changes. Untracked; a styled node re-realizes from the theme cohort on
/// a change, like any static style.
pub(crate) fn scale_runs(
    runs: &Rc<Vec<runtime_shared::TextRun>>,
    host: TextHost,
    cap: Option<FontScale>,
) -> Rc<Vec<runtime_shared::TextRun>> {
    if host.scales_itself {
        return runs.clone();
    }
    let (scaler, scaling) = untrack(|| host.current());
    let mut out: Option<Vec<runtime_shared::TextRun>> = None;
    for (i, run) in runs.iter().enumerate() {
        let Some(style) = &run.style else { continue };
        if let Some(size) = shared::scale_run_size(style.font_size.as_ref(), &scaler, &scaling, cap) {
            let list = out.get_or_insert_with(|| runs.as_ref().clone());
            if let Some(s) = list[i].style.as_mut() {
                s.font_size = Some(size);
            }
        }
    }
    out.map_or_else(|| runs.clone(), Rc::new)
}

/// The size cap a text's style sets, for its runs: read from static rules
/// or a static sheet (resolved once, untracked). A reactive style's cap
/// is not known before it first applies, so its runs follow the app's
/// scaling alone.
pub(crate) fn style_cap(style: Option<&crate::StyleProp>) -> Option<FontScale> {
    match style? {
        crate::StyleProp::Static(rules) => rules.font_scale,
        crate::StyleProp::Sheet(app) => untrack(|| runtime_shared::resolve_style(app).font_scale),
        _ => None,
    }
}

/// Style a text, button or text-entry node whose element carries no style.
///
/// **A text ([`TextKind::Label`]) gets the theme's text colour and font**
/// ([`fill_text_defaults`]). Native text takes only its own style, so
/// without these the node keeps the toolkit's own label colour (UIKit's
/// `labelColor`, white in dark mode) and the system font.
///
/// **Every kind follows the OS text size**: it draws at the backend's
/// unstyled size for its `kind`, which the setting moves like any other.
/// While the scaled default differs from it, the node gets rules with that
/// size. A button or text entry keeps its widget's own colour and font, so at
/// the default setting nothing is applied to it, and when the scaled size no
/// longer differs it gets empty rules back.
pub(crate) fn follow_unstyled<H: crate::style_attach::StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    kind: TextKind,
) {
    let host = attaching(kind, || TextHost::of(backend));
    if !host.follows_in_cohort(&StyleRules::default()) {
        return;
    }
    // Before the first apply: the driver's first run flushes the installed
    // tokens and default typeface to the backend.
    crate::theme::ensure_theme_driver(backend);
    let ctx = crate::theme::theme_ctx();
    let applied = Rc::new(std::cell::Cell::new(false));
    let apply = {
        let b = backend.clone();
        let n = node.clone();
        let applied = applied.clone();
        move || {
            let empty = Rc::new(StyleRules::default());
            let rules = scale_rules_untracked(empty.clone(), host);
            if !Rc::ptr_eq(&rules, &empty) {
                b.borrow_mut().apply_style(&n, &rules);
                applied.set(true);
            } else if applied.replace(false) {
                b.borrow_mut().apply_style(&n, &empty);
            }
        }
    };
    apply();
    let id = crate::theme::cohort_register(Rc::new(apply));
    let b = backend.clone();
    let n = node.clone();
    crate::style_attach::on_teardown(move || {
        ctx.cohort_unregister(id);
        if applied.get() {
            b.borrow_mut().on_node_unstyled(&n);
        }
    });
}

/// Whether `rules` carry a property the OS text size moves.
pub(crate) fn has_text(rules: &StyleRules) -> bool {
    rules.font_size.is_some() || rules.line_height.is_some() || rules.letter_spacing.is_some()
}


#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::text_scale::{self as ts, TextScaler, TextScaling};
    use runtime_shared::{Length, StyleRules, Tokenized};
    use runtime_world::World;

    use crate::style_attach::attach_style;
    use crate::StyleProp;

    /// A backend that scales text itself, as web does through CSS: it
    /// receives designed sizes and one factor.
    #[derive(Default)]
    struct CssHost {
        applied: Vec<Rc<StyleRules>>,
        factors: Vec<f32>,
    }
    impl Host for CssHost {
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
    impl crate::caps::ViewOps for CssHost {
        fn create_view(&mut self, _a11y: &AccessibilityProps) -> u32 {
            0
        }
    }
    impl crate::caps::DocumentOps for CssHost {}
    impl crate::caps::AssetOps for CssHost {}
    impl crate::caps::AppEnvOps for CssHost {}
    impl crate::caps::StyleOps for CssHost {
        fn apply_style(&mut self, _node: &u32, style: &Rc<StyleRules>) {
            self.applied.push(style.clone());
        }
        fn token_updates_propagate_via_cascade(&self) -> bool {
            true
        }
        fn scales_text_itself(&self) -> bool {
            true
        }
        fn apply_text_scale(&mut self, factor: f32) {
            self.factors.push(factor);
        }
    }

    /// A backend that scales text itself gets designed sizes, and the
    /// clamped factor from the theme driver on every change of the setting
    /// or of the app's scaling: the web half of following the OS text size.
    #[test]
    fn a_self_scaling_backend_gets_designed_sizes_and_the_clamped_factor() {
        ts::reset_text_scale_for_tests();
        let world = World::new();
        let backend = Rc::new(RefCell::new(CssHost::default()));
        let rules = StyleRules { font_size: Some(Tokenized::Literal(Length::Px(15.0))), ..Default::default() };
        ts::report_text_scale(TextScaler::linear(1.5));
        let _owned = world.enter(|| {
            runtime_world::collect_owned(|| {
                attach_style(&backend, &0, StyleProp::Static(Rc::new(rules.clone())));
            })
        });
        world.flush();
        assert_eq!(*backend.borrow().applied[0], rules, "designed size: CSS scales it");
        assert_eq!(backend.borrow().factors.last(), Some(&1.5));

        ts::report_text_scale(TextScaler::linear(3.0));
        world.flush();
        assert_eq!(backend.borrow().factors.last(), Some(&2.0), "the default 2x ceiling");

        world.enter(|| super::set_text_scaling(TextScaling::fixed()));
        world.flush();
        assert_eq!(backend.borrow().factors.last(), Some(&1.0), "fixed() draws designed sizes");
        assert_eq!(backend.borrow().applied.len(), 1, "no style re-applies: the factor is enough");
        ts::reset_text_scale_for_tests();
    }

}
