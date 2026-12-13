//! Following the OS text-size setting: the platform's scaler, the app's
//! clamp, the per-text cap, and the one function that combines them.
//!
//! Phones, Windows and browsers let the user ask for bigger (or smaller)
//! text: Dynamic Type on iOS, Font size on Android, Text size on Windows,
//! the default font size in a browser. The platform answers one question,
//! *at the user's setting, how big is text the app designed at `size`?*,
//! and the answer is not always `size × k`: iOS grows each Apple text style
//! along its own curve, and Android 14 grows small text more than large.
//! So the setting is modelled as a function, a [`TextScaler`], which each
//! backend builds from its platform and reports here.
//!
//! On top of it the app sets a [`TextScaling`] (follow or not, a floor and
//! a ceiling relative to the designed size) and a text may tighten the
//! ceiling with the `font_scale` style property ([`FontScale`]).
//! [`effective_font_size`] combines the three; [`scale_text_rules`] applies
//! it to one node's resolved rules (its font size, and its line height and
//! letter spacing by the same ratio). Every native backend gets its text
//! scaled through that one function: the vocabulary calls it at the style
//! apply seam, so no backend carries its own clamp maths.
//!
//! The platform value follows the color scheme's shape: a backend calls
//! [`report_text_scale`] at boot and from its platform callback, then
//! flushes; [`observe_text_scale`] observers (each world's
//! `text_scale()` signal) hear each change; the Robot holds a value with
//! [`force_text_scale`]. A backend that knows its platform's curve for an
//! arbitrary factor installs [`install_text_scaler_for_factor`], so a held
//! factor looks like the real setting.

use std::cell::RefCell;
use std::rc::Rc;

use crate::{Length, StyleRules, Tokenized};

// ---------------------------------------------------------------------------
// TextScaler
// ---------------------------------------------------------------------------

/// The user's text-size setting as the platform applies it. Cheap to
/// clone; equal when the platform reports the same setting (the same
/// [`factor`](Self::factor), linear or curved).
#[derive(Clone)]
pub struct TextScaler {
    factor: f32,
    /// The platform's curve, `None` for linear (`size × factor`).
    curve: Option<Rc<dyn Fn(f32) -> f32>>,
}

impl TextScaler {
    /// The identity: `scale(s) == s`. macOS, the terminal, SSR, test hosts,
    /// and every backend before its first report.
    pub const NONE: TextScaler = TextScaler { factor: 1.0, curve: None };

    /// `size × factor`: Windows, GNOME, the browser's root size / 16, and
    /// Android before 14. A factor that is not finite and positive is 1.
    pub fn linear(factor: f32) -> TextScaler {
        TextScaler { factor: sane_factor(factor), curve: None }
    }

    /// A platform curve: `curve(size)` is the platform's size for text
    /// designed at `size`. `factor` names the setting as one number (iOS
    /// body ratio, Android `fontScale`) and is what makes two scalers equal,
    /// so it must differ between two settings that scale differently.
    ///
    /// The curve is called once per text apply for each distinct size;
    /// memoize inside it when it asks the platform (a JNI call, a
    /// `UIFontMetrics` lookup).
    pub fn with_curve(factor: f32, curve: impl Fn(f32) -> f32 + 'static) -> TextScaler {
        TextScaler { factor: sane_factor(factor), curve: Some(Rc::new(curve)) }
    }

    /// The platform's size for text designed at `size` px. A size that is
    /// not finite and positive comes back unchanged, as does a curve's
    /// answer that is not.
    pub fn scale(&self, size: f32) -> f32 {
        if !(size.is_finite() && size > 0.0) {
            return size;
        }
        let out = match &self.curve {
            Some(curve) => curve(size),
            None => size * self.factor,
        };
        if out.is_finite() && out > 0.0 {
            out
        } else {
            size
        }
    }

    /// The setting as one number (Android's `fontScale`, iOS body ratio,
    /// the browser's root size / 16): for display and logs, never for
    /// sizing text, which goes through [`scale`](Self::scale).
    pub fn factor(&self) -> f32 {
        self.factor
    }

    /// Whether this scaler leaves every size as it is.
    pub fn is_identity(&self) -> bool {
        self.curve.is_none() && self.factor == 1.0
    }
}

impl Default for TextScaler {
    fn default() -> Self {
        TextScaler::NONE
    }
}

impl PartialEq for TextScaler {
    fn eq(&self, other: &Self) -> bool {
        self.factor.to_bits() == other.factor.to_bits() && self.curve.is_some() == other.curve.is_some()
    }
}

impl std::fmt::Debug for TextScaler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextScaler")
            .field("factor", &self.factor)
            .field("curve", &self.curve.is_some())
            .finish()
    }
}

fn sane_factor(factor: f32) -> f32 {
    if factor.is_finite() && factor > 0.0 {
        factor
    } else {
        1.0
    }
}

// ---------------------------------------------------------------------------
// TextScaling — the app-wide setting
// ---------------------------------------------------------------------------

/// How an app's text follows the OS text size: set per world with
/// `set_text_scaling`. The bounds are on the **result**, relative to the
/// designed size: `max: Some(2.0)` lets 15px text reach 30px and no
/// further, whatever curve the platform scales it along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextScaling {
    /// `false`: every text draws at its designed size.
    pub follow: bool,
    /// A floor on the result, × the designed size. `None`: no floor, so a
    /// user who asked for smaller text gets it.
    pub min: Option<f32>,
    /// A ceiling on the result, × the designed size. `None`: no ceiling.
    pub max: Option<f32>,
}

/// The default ceiling: Android's whole range and WCAG 1.4.4's 200%. It
/// stops iOS body text at 34pt instead of 53pt at the largest
/// accessibility size.
pub const DEFAULT_TEXT_SCALE_MAX: f32 = 2.0;

impl TextScaling {
    /// Follow the OS setting, no floor, at most [`DEFAULT_TEXT_SCALE_MAX`]×
    /// the designed size. The default.
    pub const fn follow() -> Self {
        TextScaling { follow: true, min: None, max: Some(DEFAULT_TEXT_SCALE_MAX) }
    }

    /// Ignore the OS setting: every text draws at its designed size.
    pub const fn fixed() -> Self {
        TextScaling { follow: false, min: None, max: None }
    }

    /// Never smaller than `m` × the designed size.
    pub const fn min(mut self, m: f32) -> Self {
        self.min = Some(m);
        self
    }

    /// Never larger than `m` × the designed size. `f32::INFINITY` lifts
    /// the ceiling, for an app whose layouts are checked at the largest
    /// sizes.
    pub const fn max(mut self, m: f32) -> Self {
        self.max = Some(m);
        self
    }
}

impl Default for TextScaling {
    fn default() -> Self {
        TextScaling::follow()
    }
}

// ---------------------------------------------------------------------------
// FontScale — the per-text override
// ---------------------------------------------------------------------------

/// A text's own limit on the OS text size: the `font_scale` style
/// property. It can only tighten the app's [`TextScaling`]: an app that
/// capped at 1.5 because its layouts break above that is not overridden by
/// a component deep in a library.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FontScale {
    /// Follow the app's scaling, but never past `m` × the designed size
    /// (the lower of `m` and the app's ceiling wins; the app's floor still
    /// applies). React Native's `maxFontSizeMultiplier`.
    Max(f32),
    /// Draw at the designed size whatever the OS setting (an avatar's
    /// initials, a clock face sized to its box). React Native's
    /// `allowFontScaling={false}`.
    Fixed,
}

// ---------------------------------------------------------------------------
// The clamp
// ---------------------------------------------------------------------------

/// What a text designed at `size` px draws at: the platform's answer,
/// bounded by the app's floor and ceiling and the text's own cap.
///
/// ```text
/// effective(size) = clamp(scaler.scale(size), size × min, size × max)
/// ```
///
/// with `max` the lower of the app's ceiling and a [`FontScale::Max`]. A
/// bound on the result works the same for a curve as for a line: at an
/// Android 14 setting of 2.0 a 14px caption may scale to 28 and a 32px
/// title to 44; with `max: 1.5` the caption stops at 21 and the title
/// keeps 44 (under its 48). When a floor and a ceiling cross, the ceiling
/// wins. `Fixed` text, an app that doesn't follow, and a size that is not
/// finite and positive all come back as `size`.
pub fn effective_font_size(size: f32, scaler: &TextScaler, scaling: &TextScaling, cap: Option<FontScale>) -> f32 {
    if !scaling.follow || matches!(cap, Some(FontScale::Fixed)) || !(size.is_finite() && size > 0.0) {
        return size;
    }
    let mut out = scaler.scale(size);
    if let Some(min) = scaling.min {
        out = out.max(size * min);
    }
    let max = match (scaling.max, cap) {
        (Some(app), Some(FontScale::Max(m))) => Some(app.min(m)),
        (None, Some(FontScale::Max(m))) => Some(m),
        (app, _) => app,
    };
    if let Some(max) = max {
        out = out.min(size * max);
    }
    out
}

/// What a node's rules describe, for [`scale_text_rules`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextNode {
    /// Any node: only the text properties the rules carry are scaled.
    Any,
    /// A text node: it draws text even when its rules set no `font_size`
    /// (at the backend's `default_size`), so a missing size is written in
    /// at the scaled default. A label styled only with a color still
    /// follows the setting.
    Text,
}

/// One node's rules with the OS text size applied, or `None` when nothing
/// changes (so the caller keeps its `Rc` and pays no allocation).
///
/// - `font_size` (px) → [`effective_font_size`], written as a literal.
/// - `line_height` and `letter_spacing` → × `effective / designed`, so
///   leading and tracking stay proportional to the glyphs (idea-ui states
///   line heights in px; scaling the size alone overlaps lines).
/// - Rules with no font size take `default_size`, the backend's size for
///   text whose style sets none, which is the size that node draws at: its
///   line height and spacing scale by the ratio there, and a
///   [`TextNode::Text`] node gets the scaled default written as its size.
/// - A size in `%` (relative to the parent) is left alone.
///
/// Token values resolve here (a reactive read, so the caller's effect
/// follows a theme swap as it would in the backend's own resolve).
pub fn scale_text_rules(
    rules: &StyleRules,
    scaler: &TextScaler,
    scaling: &TextScaling,
    default_size: f32,
    node: TextNode,
) -> Option<StyleRules> {
    let is_text = node == TextNode::Text;
    if !is_text && rules.font_size.is_none() && rules.line_height.is_none() && rules.letter_spacing.is_none() {
        return None;
    }
    if !scaling.follow || matches!(rules.font_scale, Some(FontScale::Fixed)) {
        return None;
    }
    // The common case (macOS, web, a phone at its default size): nothing
    // moves, so skip the token reads. Only an app floor above 1 can raise
    // text an identity scaler leaves alone.
    if scaler.is_identity() && scaling.min.map_or(true, |m| m <= 1.0) {
        return None;
    }
    let designed = match rules.font_size.as_ref().map(Tokenized::<Length>::resolve) {
        Some(Length::Px(px)) => Some(px),
        Some(_) => return None,
        None => None,
    };
    let base = designed.unwrap_or(default_size);
    let effective = effective_font_size(base, scaler, scaling, rules.font_scale);
    if effective == base || !(base > 0.0) {
        return None;
    }
    let ratio = effective / base;
    let mut out = rules.clone();
    if designed.is_some() || is_text {
        out.font_size = Some(Tokenized::Literal(Length::Px(effective)));
    }
    if let Some(lh) = &rules.line_height {
        out.line_height = Some(Tokenized::Literal(lh.resolve() * ratio));
    }
    if let Some(ls) = &rules.letter_spacing {
        out.letter_spacing = Some(Tokenized::Literal(ls.resolve() * ratio));
    }
    Some(out)
}

/// A styled run's size, scaled as its node's: [`effective_font_size`] on
/// the run's own px size, under the node's `cap`. A run with no size, or a
/// size in `%`, keeps it (it takes the node's size, which its style
/// already scaled). `None` when nothing changes.
pub fn scale_run_size(
    run_size: Option<&Tokenized<Length>>,
    scaler: &TextScaler,
    scaling: &TextScaling,
    cap: Option<FontScale>,
) -> Option<Tokenized<Length>> {
    let Some(Length::Px(px)) = run_size.map(Tokenized::<Length>::resolve) else {
        return None;
    };
    let effective = effective_font_size(px, scaler, scaling, cap);
    (effective != px).then_some(Tokenized::Literal(Length::Px(effective)))
}

// ---------------------------------------------------------------------------
// The platform value
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    static CURRENT_TEXT_SCALE: RefCell<TextScaler> = const { RefCell::new(TextScaler::NONE) };
    /// What the platform last reported, kept while [`force_text_scale`]
    /// holds a value, so releasing it returns to the platform's.
    static PLATFORM_TEXT_SCALE: RefCell<TextScaler> = const { RefCell::new(TextScaler::NONE) };
    static FORCED_TEXT_SCALE: RefCell<Option<f32>> = const { RefCell::new(None) };
    static TEXT_SCALE_OBSERVERS: RefCell<Vec<Rc<dyn Fn(&TextScaler)>>> = const { RefCell::new(Vec::new()) };
    static SCALER_FOR_FACTOR: RefCell<Option<Rc<dyn Fn(f32) -> TextScaler>>> = const { RefCell::new(None) };
}

/// The platform's text-size setting: what the backend reported at boot,
/// then each change since, or the value [`force_text_scale`] holds.
/// [`TextScaler::NONE`] before any report and on a platform without the
/// setting.
///
/// A plain read, not a subscription: follow changes with the per-world
/// `text_scale()` signal.
pub fn text_scale() -> TextScaler {
    CURRENT_TEXT_SCALE.with(|c| c.borrow().clone())
}

/// The platform's text-size setting changed (or is known for the first
/// time, at boot): store it and tell every [`observe_text_scale`] observer
/// when it differs from the last one. A backend calls it from its platform
/// callback, then schedules its usual post-event flush so world signals
/// commit. While [`force_text_scale`] holds a value, the report is kept for
/// its release.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
pub fn report_text_scale(scaler: TextScaler) {
    PLATFORM_TEXT_SCALE.with(|c| *c.borrow_mut() = scaler.clone());
    if FORCED_TEXT_SCALE.with(|f| f.borrow().is_none()) {
        publish_text_scale(scaler);
    }
}

/// Teach the Robot's [`force_text_scale`] the platform's curve: `f` builds
/// the scaler the platform would report at `factor` (Android's
/// `FontScaleConverterFactory.forScale`, iOS's nearest content size
/// category). Without one a held factor is linear.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
pub fn install_text_scaler_for_factor(f: impl Fn(f32) -> TextScaler + 'static) {
    SCALER_FOR_FACTOR.with(|s| *s.borrow_mut() = Some(Rc::new(f)));
}

/// The scaler the platform would report at `factor`: through the curve
/// [`install_text_scaler_for_factor`] installed, else linear.
pub fn text_scaler_for_factor(factor: f32) -> TextScaler {
    let build = SCALER_FOR_FACTOR.with(|s| s.borrow().clone());
    match build {
        Some(build) => build(factor),
        None => TextScaler::linear(factor),
    }
}

/// Hold [`text_scale`] at `factor` whatever the platform reports, or with
/// `None` return to the platform's value. The Robot's `set_text_scale`
/// verb: a test of the app at 2× text, the same on every backend. The held
/// scaler follows the platform's curve when the backend installed one
/// ([`install_text_scaler_for_factor`]). It changes what the app sees, not
/// the platform's own text (a system alert, the keyboard).
pub fn force_text_scale(factor: Option<f32>) {
    FORCED_TEXT_SCALE.with(|f| *f.borrow_mut() = factor);
    let scaler = match factor {
        Some(factor) => text_scaler_for_factor(factor),
        None => PLATFORM_TEXT_SCALE.with(|c| c.borrow().clone()),
    };
    publish_text_scale(scaler);
}

/// The factor [`force_text_scale`] holds, if any.
pub fn forced_text_scale() -> Option<f32> {
    FORCED_TEXT_SCALE.with(|f| *f.borrow())
}

fn publish_text_scale(scaler: TextScaler) {
    let changed = CURRENT_TEXT_SCALE.with(|c| {
        let mut current = c.borrow_mut();
        if *current == scaler {
            false
        } else {
            *current = scaler.clone();
            true
        }
    });
    if !changed {
        return;
    }
    // Snapshot outside the borrow: an observer may register another.
    let observers: Vec<Rc<dyn Fn(&TextScaler)>> = TEXT_SCALE_OBSERVERS.with(|o| o.borrow().clone());
    for observer in observers {
        observer(&scaler);
    }
}

/// Run `f` with each change [`report_text_scale`] or [`force_text_scale`]
/// makes. Observers live for the thread (each world's signal).
pub fn observe_text_scale(f: impl Fn(&TextScaler) + 'static) {
    TEXT_SCALE_OBSERVERS.with(|o| o.borrow_mut().push(Rc::new(f)));
}

/// Reset to [`TextScaler::NONE`] and drop the observers and the curve.
/// Test isolation only.
#[doc(hidden)]
pub fn reset_text_scale_for_tests() {
    CURRENT_TEXT_SCALE.with(|c| *c.borrow_mut() = TextScaler::NONE);
    PLATFORM_TEXT_SCALE.with(|c| *c.borrow_mut() = TextScaler::NONE);
    FORCED_TEXT_SCALE.with(|f| *f.borrow_mut() = None);
    TEXT_SCALE_OBSERVERS.with(|o| o.borrow_mut().clear());
    SCALER_FOR_FACTOR.with(|s| *s.borrow_mut() = None);
}

#[cfg(test)]
mod tests;
