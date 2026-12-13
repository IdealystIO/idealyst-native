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

use runtime_shared::text_scale::{self as shared, FontScale, TextScaler, TextScaling};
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
}

/// What a text designed at `size` px draws at now, with the app's scaling
/// and an optional per-text cap: for text an app draws itself (graphics, a
/// canvas, an icon that should grow with the label beside it). Reactive:
/// read inside an effect or a reactive prop, it follows a change.
pub fn scaled_font_size(size: f32, cap: Option<FontScale>) -> f32 {
    let c = ctx();
    shared::effective_font_size(size, &c.scale.get(), &c.scaling.get(), cap)
}

/// What [`scale_rules`] needs, captured once per attach: the backend's
/// answers (`StyleOps::scales_text_itself`, `StyleOps::unstyled_font_size`)
/// and the world's signals, so a style effect re-firing pays no
/// world-context lookup.
#[derive(Clone, Copy)]
pub(crate) struct TextHost {
    pub scales_itself: bool,
    pub unstyled_size: f32,
    ctx: TextScaleCtx,
}

impl TextHost {
    pub(crate) fn of<H: crate::caps::StyleOps>(backend: &RefCell<H>) -> Self {
        let b = backend.borrow();
        TextHost { scales_itself: b.scales_text_itself(), unstyled_size: b.unstyled_font_size(), ctx: ctx() }
    }
}

/// `rules` with the OS text size applied for `host`: the same `Rc` when
/// nothing changes (no text property, the default setting, a backend that
/// scales text itself), else new rules at the effective size. Reads the
/// world's signals TRACKED: a style effect calling it re-runs on a change.
/// A mount-time apply wraps it in `untrack` and relies on the cohort.
pub(crate) fn scale_rules(rules: Rc<StyleRules>, host: TextHost) -> Rc<StyleRules> {
    if host.scales_itself || !has_text(&rules) {
        return rules;
    }
    let scaler = host.ctx.scale.get();
    let scaling = host.ctx.scaling.get();
    match shared::scale_text_rules(&rules, &scaler, &scaling, host.unstyled_size) {
        Some(scaled) => Rc::new(scaled),
        None => rules,
    }
}

/// [`scale_rules`] without subscribing the running effect.
pub(crate) fn scale_rules_untracked(rules: Rc<StyleRules>, host: TextHost) -> Rc<StyleRules> {
    if host.scales_itself || !has_text(&rules) {
        return rules;
    }
    untrack(|| scale_rules(rules, host))
}

/// Whether `rules` carry a property the OS text size moves.
pub(crate) fn has_text(rules: &StyleRules) -> bool {
    rules.font_size.is_some() || rules.line_height.is_some() || rules.letter_spacing.is_some()
}

