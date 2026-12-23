//! `Textarea` — multi-line text input. The multi-line sibling of
//! [`Field`](crate::components::field::Field): same label / helper /
//! error / tone / size surface, wrapping the framework's `text_area`
//! primitive instead of `text_input`.
//!
//! ```ignore
//! ui! {
//!     Textarea(
//!         label = Some("Bio".into()),
//!         value = bio,
//!         on_change = move |v: String| bio.set(v),
//!         placeholder = "Tell us about yourself…",
//!         rows = 3,
//!         max_rows = 8,
//!     )
//! }
//! ```
//!
//! The underlying `text_area` primitive is intrinsically sized to its
//! content, so a Textarea **grows to fit what's typed**. The two row
//! props bound that growth:
//!
//! - `rows` is the resting floor — the box is at least this tall and
//!   never shrinks below it (a `min_height`).
//! - `max_rows` is the ceiling — once content passes it the box stops
//!   growing and scrolls (a `max_height`). `0` (the default) leaves it
//!   uncapped, so it grows without bound.
//!
//! It reuses Field's input + help stylesheets so a Textarea sits flush
//! next to a Field, with the min/max-height contributed as a
//! `with_computed` layer (keyed by `rows`+`max_rows`+`size` so
//! identical configs share one backend class).
//!
//! `disabled` (reactive) makes it read-only and inert exactly like
//! [`Field`](crate::components::field::Field)'s: the `text_area`
//! primitive's `disabled` makes the native view non-editable and drops it
//! from keyboard focus, `on_change` never fires, and the shared input
//! sheet's `state disabled` overlay dims it.
//!
//! `variant = FieldAppearance::Inline` is Field's inline look: no box, the
//! text's own line, and the control fill behind the text while focused
//! (heard from the group's focus-within, since an inline box has no border
//! for a ring).
//!
//! `leading` / `trailing` take Field's [`Adornment`]s and draw them inside
//! the border: `leading` at the top edge, `trailing` at the bottom, so a
//! dictation mic or send button stays beside the last line as the box
//! grows, and the text wraps clear of both.
//!
//! `on_submit` makes it a chat box's: Enter sends instead of starting a
//! new line, and Shift+Enter or Alt/Option+Enter starts the line.
//! Ctrl/Cmd+Enter sends too, and an Enter confirming an input method's
//! composition doesn't. A phone's soft keyboard keeps its newline key
//! unless `return_key` labels it; set it (`ReturnKey::Send`) where the
//! soft keyboard's key should send as well:
//!
//! ```ignore
//! ui! {
//!     Textarea(
//!         value = draft,
//!         on_change = move |v: String| draft.set(v),
//!         rows = 1,
//!         max_rows = 10,
//!         on_submit = Some(handle(move || send(draft.get()))),
//!         return_key = ReturnKey::Send,
//!     )
//! }
//! ```
//!
//! `on_key_down` sees every other key first, with the caret in the event:
//! Up in an empty box can take back the last message sent. Return
//! `KeyOutcome::PreventDefault` to keep the key; `on_submit` then never
//! sees it.
//!
//! `field_ref` binds the underlying `text_area`'s handle, for inserting at
//! the caret with `insert_text` or moving focus from code. `on_focus_change`
//! reports focus arriving and leaving, for saving on blur:
//!
//! ```ignore
//! let body: Ref<TextAreaHandle> = Ref::new();
//! ui! {
//!     Textarea(
//!         value = text,
//!         on_change = move |v: String| text.set(v),
//!         field_ref = Some(body),
//!         on_focus_change = Some(Rc::new(move |focused: bool| if !focused { save() })),
//!     )
//!     Button(label = "Insert name", on_click = move || {
//!         if let Some(h) = body.get() {
//!             h.insert_text("{name}");
//!         }
//!     })
//! }
//! ```

use std::rc::Rc;

use runtime_core::primitives::key::{KeyEvent, KeyOutcome, KeySource};
use runtime_core::primitives::text_input::ReturnKey;
use runtime_core::{
    component, ui, Element, Handler, IdealystSchema, IntoElement, Length, Reactive, LiveValue, Signal, StyleRules, Tokenized,
};

use idea_theme::extensible::ToneRef;

pub use crate::components::field::{FieldAppearance, FieldSize, FieldSlotStyles, FieldStyles};
use crate::components::field::{
    field_tone_key, inner_input_appearance, render_adornment, Adornment, FieldAdorned, FieldDimmed, FieldEdge, FieldPlacement, FieldRing,
};

// Reactive-by-default: `#[props]` rewrites each scalar-DATA field `T` →
// `Reactive<T>` so a `ui!` call site can pass a `Signal`/`rx!` and have it
// carry through live. AUTO-SKIPPED: `value` (a `Signal` reactive source),
// `on_change` (an `Rc` handler), and `label`/`help`/`error` (already
// `Reactive`). The style-driving props (`tone`/`size`/`variant`/`min_height`/
// `width`) are routed into the reactive `make_input_style` closure; the
// row-count props (`rows`/`max_rows`) feed it through the height computation.
//
// `styles = FieldStyles`: a Textarea draws Field's slots (it is a
// multi-line Field), so its per-instance overrides are Field's too, and a
// `FieldStyles` restyle reaches it.
#[runtime_core::props(styles = FieldStyles)]
#[derive(IdealystSchema)]
pub struct TextareaProps {
    /// Optional label above the input.
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    #[prop(example = "Message")]
    pub label: Reactive<Option<String>>,
    /// A short muted note beside the label — "Optional", "Required",
    /// "Max 20". `Reactive<Option<String>>` — static or live. Default
    /// `None`.
    // Left out of the docs controls: the derive compares its controls as
    // one tuple, and std implements `PartialEq` for tuples of at most 12.
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    pub label_hint: Option<String>,
    /// Controlled text value. The host owns the signal.
    pub value: Signal<String>,
    /// Fires with the full new text on every edit.
    pub on_change: Rc<dyn Fn(String)>,
    /// Placeholder shown when the value is empty. `Reactive<Option<String>>`.
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    #[prop(example = Some(String::from("Write something…")))]
    pub placeholder: Option<String>,
    /// Helper text below the input.
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    pub help: Reactive<Option<String>>,
    /// Error text below the input; takes precedence over `help` and
    /// auto-applies the Danger tone.
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    pub error: Reactive<Option<String>>,
    /// Optional tone overlay (border + help-text color).
    pub tone: Option<ToneRef>,
    /// Padding/font scale (Sm, Md, Lg). Default Md.
    pub size: FieldSize,
    /// Visual shell: `Outline` (bordered, default), `Contained` (filled),
    /// or `Bare` (no chrome). All three keep a focus ring.
    pub variant: FieldAppearance,
    /// Resting height in text lines — the floor the box grows from and
    /// never shrinks below. Default 3.
    #[schema(constraint = "text lines; floored at 1")]
    pub rows: u32,
    /// Maximum height in text lines before the box stops growing and
    /// scrolls. `0` (the default) leaves the autogrow uncapped.
    #[schema(constraint = "text lines; 0 = uncapped, otherwise clamped up to `rows`")]
    pub max_rows: u32,
    /// Pin an exact minimum height in pixels, overriding the `rows`-derived
    /// floor. Use this to match a design's exact px min-height (e.g.
    /// `min_height = Some(92.0)`) instead of guessing a `rows` count.
    /// `None` (the default) keeps the `rows`/`size`-derived floor.
    #[schema(constraint = "pixels; None = rows-derived floor")]
    pub min_height: Option<f32>,
    /// Pin an exact width in pixels. `None` (the default) lets the input
    /// fill its column; `Some(px)` fixes the width.
    #[schema(constraint = "pixels; None = fill column")]
    pub width: Option<f32>,
    /// Focus the text area once, right after it mounts (HTML `autofocus`).
    /// Mount-time only; the last autofocus field mounted wins. Works inside
    /// a `Modal`/portal (the focus waits for attach). Default `false`.
    #[prop(static)]
    pub autofocus: bool,
    /// Bind the underlying `text_area` to a `Ref<TextAreaHandle>`, for
    /// `insert_text` at the caret and imperative `focus()` / `blur()`. The
    /// same prop as [`Field`](crate::components::field::Field)'s. `None`
    /// (the default) binds nothing.
    #[prop(static)]
    pub field_ref: Option<runtime_core::Ref<runtime_core::primitives::text_area::TextAreaHandle>>,
    /// Observe focus arriving (`true`) and leaving (`false`), e.g. to save
    /// on blur. The same prop as
    /// [`Field`](crate::components::field::Field)'s. `None` (the default)
    /// observes nothing.
    pub on_focus_change: Option<Rc<dyn Fn(bool)>>,
    /// Send on Enter, as a chat box does. When set, Enter (and
    /// Ctrl/Cmd+Enter) calls it and types no line break; Shift+Enter and
    /// Alt/Option+Enter still start a new line, and an Enter that confirms
    /// an input method's composition (Japanese, Chinese) goes to the input
    /// method. On a phone's soft keyboard the return key stays a newline
    /// unless `return_key` labels it (`ReturnKey::Send`). `None` (the
    /// default) leaves Enter starting a new line.
    #[prop(static)]
    pub on_submit: Option<Handler>,
    /// See every key pressed in the text area before it types, as
    /// [`Field`](crate::components::field::Field)'s `on_key_down` does:
    /// Up in an empty chat box recalling the last message, Escape
    /// cancelling an edit. The event carries the caret
    /// (`selection_start` / `selection_end`, UTF-16), so a handler can
    /// act on Up only from the first line. Return
    /// [`KeyOutcome::PreventDefault`] to swallow the key. It runs before
    /// `on_submit`'s Enter check, which runs only if this returned
    /// [`KeyOutcome::Default`]. `None` (the default) attaches nothing of
    /// its own.
    #[prop(static)]
    pub on_key_down: Option<Rc<dyn Fn(&KeyEvent) -> KeyOutcome>>,
    /// Images and files pasted into the text area (a screenshot, a copied
    /// file), as the same `DroppedFile`s a file drop delivers —
    /// `file_picker::pasted_files(e)` turns them into `PickedFile`s for
    /// the upload path picking and dropping already use. Runs only for a
    /// paste that carries at least one image or file, before its text
    /// lands; that text still inserts unless the handler calls
    /// `e.skip_text()` (a Finder file copy carries its name as text). A
    /// text-only paste never calls it. `None` (the default) attaches
    /// nothing and pastes text exactly as before. Set it with
    /// `Some(Rc::new(move |e: &PasteEvent| …))`.
    #[prop(static)]
    pub on_paste: Option<Handler<dyn Fn(&runtime_core::PasteEvent)>>,
    /// What the soft keyboard's return key says (`ReturnKey::Send` on a
    /// chat box). `Default` keeps the keyboard's own newline key; any other
    /// value labels the key and makes it report Enter, so with `on_submit`
    /// set it sends. Desktop platforms ignore it. Reactive.
    pub return_key: ReturnKey,
    /// Make the text area read-only and inert. While `true` it is not
    /// editable and not keyboard-focusable (it drops focus if it held it),
    /// `on_change` never fires, `autofocus` is skipped, and it dims (the
    /// shared Field input sheet's `state disabled` overlay). Default
    /// `false`. Reactive: pass a `Signal<bool>`/`rx!` and it enables and
    /// disables in place, without rebuilding the native view.
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub disabled: bool,
    /// Adornment drawn inside the box before the text, at its top edge: an
    /// icon, an element, or a button. The same [`Adornment`] as
    /// [`Field`](crate::components::field::Field)'s `leading`. Default
    /// [`Adornment::None`].
    #[prop(static)]
    pub leading: Adornment,
    /// Adornment drawn inside the box after the text, at its BOTTOM edge,
    /// so a growing box keeps it beside the last line (a dictation mic, a
    /// clear or send button, a unit). The text wraps clear of it. Default
    /// [`Adornment::None`].
    #[prop(static)]
    pub trailing: Adornment,
    /// The input's accessible name — what screen readers announce and what
    /// the robot reports as the input's `label`. Defaults to `label`. Set
    /// it when the visible label is drawn OUTSIDE this component (a custom
    /// label row), so the input is still named. Snapshot at build, like
    /// every a11y name here.
    #[prop(static)]
    pub accessibility_label: Option<String>,
    /// Optional robot/E2E test id, forwarded to the multi-line input
    /// itself (not the label column), so `app.test_id(…).fill(…)` types
    /// into it. Inert outside a robot build.
    pub test_id: Option<&'static str>,
}

impl Default for TextareaProps {
    fn default() -> Self {
        Self {
            accessibility_label: None,
            test_id: None,
            label: Reactive::Static(None),
            label_hint: Reactive::Static(None),
            value: runtime_core::signal(String::new()),
            on_change: Rc::new(|_| {}),
            placeholder: Reactive::Static(None),
            help: Reactive::Static(None),
            error: Reactive::Static(None),
            tone: Reactive::Static(None),
            size: Reactive::Static(FieldSize::default()),
            variant: Reactive::Static(FieldAppearance::default()),
            rows: Reactive::Static(3),
            max_rows: Reactive::Static(0),
            min_height: Reactive::Static(None),
            width: Reactive::Static(None),
            autofocus: false,
            field_ref: None,
            on_focus_change: None,
            on_submit: None,
            on_key_down: None,
            on_paste: None,
            return_key: Reactive::Static(ReturnKey::Default),
            disabled: Reactive::Static(false),
            leading: Adornment::None,
            trailing: Adornment::None,
            styles: Default::default(),
        }
    }
}

/// Normalize the `rows` / `max_rows` props to the primitive's `min_rows` /
/// `max_rows` (in text lines). The primitive + each backend convert rows→px
/// using the REAL font line height, so idea-ui does not estimate pixels here.
///
/// - `rows` floors at 1 — a zero-row textarea is meaningless.
/// - `max_rows == 0` leaves the autogrow uncapped (`None`).
/// - a `max_rows` below the resting `rows` clamps up to `rows`, so "cap below
///   floor" degrades to "no growth past the floor" rather than an inverted
///   min > max.
/// - an explicit `min_height` px prop overrides the rows floor, so `min_rows`
///   is dropped (the px floor applies via style instead) when it's set.
fn row_bounds(rows: u32, max_rows: u32, has_min_height_override: bool) -> (Option<u32>, Option<u32>) {
    let rows = rows.max(1);
    let min_rows = if has_min_height_override { None } else { Some(rows) };
    let max_rows = if max_rows == 0 { None } else { Some(max_rows.max(rows)) };
    (min_rows, max_rows)
}

/// Whether `Textarea`'s `on_submit` takes this key. Enter (or
/// Ctrl/Cmd+Enter) sends; with Shift or Alt/Option it is left to the text
/// area, which types a line break on every backend. An Enter that confirms
/// an IME composition belongs to the IME. The soft keyboard's return key
/// sends only when `return_key` labels it as an action; the default
/// newline key types a line break.
fn submits(e: &KeyEvent, return_key: ReturnKey) -> bool {
    e.key == "Enter"
        && !e.shift
        && !e.alt
        && !e.composing
        && (e.source != KeySource::SoftKeyboard || return_key != ReturnKey::Default)
}

/// Renders a controlled multi-line text input with optional label,
/// helper/error text, and tone, auto-growing between the `rows` floor
/// and the `max_rows` cap.
#[component]
pub fn Textarea(props: &TextareaProps) -> Element {
    let value = props.value;
    let on_change = props.on_change.clone();

    let styles = props.styles.clone();
    let explicit_tone = props.tone.clone();
    let error = props.error.clone();
    // The effective tone key (mirrors Field; see its `INVARIANT (D9)`
    // note): read LIVE, so a live `tone` or a live error re-styles the
    // border in place.
    let tone_key_for = {
        let explicit_tone = explicit_tone.clone();
        let error = error.clone();
        move || field_tone_key(explicit_tone.get(), error.get().is_some())
    };
    let tone_is_static =
        explicit_tone.is_static() && (!matches!(explicit_tone.live(), LiveValue::Static(None)) || error.is_static());
    let values = FieldStyles::values().set(props.size.clone()).set(props.variant.clone());

    // Field's input slot. The rows-derived floor/cap live on the PRIMITIVE
    // (`min_rows`/`max_rows`, converted to px from the real font line height
    // per backend); the style carries only the author's px `min_height`
    // override + `width`, on the inline layer (continuous values).
    let mut input_style = FieldStyles::input().values(&values);
    input_style = if tone_is_static {
        input_style.raw("tone", tone_key_for())
    } else {
        input_style.raw_with("tone", tone_key_for.clone())
    };
    let dims = |mh: Option<f32>, w: Option<f32>| StyleRules {
        min_height: mh.map(|h| Tokenized::Literal(Length::Px(h))),
        width: w.map(|w| Tokenized::Literal(Length::Px(w))),
        ..Default::default()
    };
    input_style = match (props.min_height.live(), props.width.live()) {
        (LiveValue::Static(None), LiveValue::Static(None)) => input_style,
        (LiveValue::Static(mh), LiveValue::Static(w)) => input_style.inline(dims(mh, w)),
        (mh, w) => input_style.inline_with(move || dims(mh.get(), w.get())),
    };
    let input_style = input_style.overridden(styles.input.as_ref());

    let help_style = if tone_is_static {
        FieldStyles::help().values(&values).raw("tone", tone_key_for())
    } else {
        FieldStyles::help().values(&values).raw_with("tone", tone_key_for.clone())
    };

    let label_node =
        crate::components::field_label_line(props.label.clone(), props.label_hint.clone(), &styles);

    let help_combined = match (props.error.live(), props.help.live()) {
        (LiveValue::Static(e), LiveValue::Static(h)) => Reactive::Static(e.or(h)),
        (e, h) => Reactive::Dynamic(Rc::new(move || e.get().or_else(|| h.get()))),
    };
    let help_node =
        crate::components::optional_reactive_text(help_combined, help_style.overridden(styles.help.as_ref()));

    let mut input = runtime_core::text_area(value, move |v: String| (on_change)(v))
        .placeholder_color(crate::components::placeholder_ink())
        .autofocus(props.autofocus);
    // Autogrow bounds now ride on the PRIMITIVE so every backend converts
    // rows→px from its real line height (web included). Snapshotted at build —
    // a live `rows`/`max_rows` source isn't routed through yet (mirrors the
    // `placeholder` snapshot above; the primitive has no reactive row setter).
    let (min_rows, max_rows_bound) =
        row_bounds(props.rows.get(), props.max_rows.get(), props.min_height.get().is_some());
    if let Some(r) = min_rows {
        input = input.min_rows(r);
    }
    if let Some(r) = max_rows_bound {
        input = input.max_rows(r);
    }
    // TODO(reactive-sweep): the `text_area` primitive has no reactive
    // placeholder setter (unlike `text_input::placeholder_reactive`), so a
    // live `placeholder` source is snapshotted here rather than routed to the
    // native placeholder live. Route `props.placeholder` reactively once
    // `text_area` grows a `placeholder_reactive`.
    if let Some(p) = props.placeholder.get() {
        input = input.placeholder(p);
    }
    // Accessible name: the explicit override, else the visible label. The
    // label is a sibling of the input, so the input can't derive it.
    // Snapshot — the a11y prop bag is plain data (Checkbox does the same).
    if let Some(name) = props.accessibility_label.clone().or_else(|| props.label.get()) {
        input = input.a11y_label(name);
    }
    input = with_test_id!(input, props.test_id);
    if let Some(field_ref) = props.field_ref {
        input = input.bind(field_ref);
    }
    // The app's handler first; `on_submit` takes Enter only from a key it
    // left alone.
    match (props.on_key_down.clone(), props.on_submit.clone()) {
        (None, None) => {}
        (Some(on_key), None) => input = input.on_key_down(move |e: &KeyEvent| on_key(e)),
        (on_key, Some(on_submit)) => {
            let return_key = props.return_key.clone();
            input = input.on_key_down(move |e: &KeyEvent| {
                if let Some(on_key) = &on_key {
                    if on_key(e) == KeyOutcome::PreventDefault {
                        return KeyOutcome::PreventDefault;
                    }
                }
                if submits(e, return_key.get()) {
                    on_submit();
                    KeyOutcome::PreventDefault
                } else {
                    KeyOutcome::Default
                }
            });
        }
    }
    if let Some(on_paste) = props.on_paste.clone() {
        input = input.on_paste(move |e| on_paste(e));
    }
    if !matches!(props.return_key.live(), LiveValue::Static(ReturnKey::Default)) {
        input = input.return_key(props.return_key.clone());
    }
    // `disabled` rides the primitive (native inert + out of keyboard focus,
    // the `on_change` gate, the DISABLED state bit that resolves the sheet's
    // `state disabled` dim). Attached only when it can be disabled.
    let input = match props.disabled.live() {
        LiveValue::Static(false) => input,
        LiveValue::Static(true) => input.disabled(true),
        live => input.disabled(move || live.get()),
    };
    let size = props.size.get();
    let leading = render_adornment(&props.leading, size, &props.disabled, &styles);
    let trailing = render_adornment(&props.trailing, size, &props.disabled, &styles);
    // INVARIANT (D9): see Field. A live-error-derived (or any live
    // style-driving) border is a reactive slot style, so it re-resolves in
    // place; with every style prop fixed it stays a static application.
    // An inline text area has no border for a focus ring: it shows focus
    // as the `ring` arm's fill, fed from the group's focus-within (a plain
    // text area otherwise relies on the input's own `focused` state). Only
    // wired where the appearance can be inline, so every other text area
    // keeps its static, preminted input style.
    let inline_focus = !matches!(&props.variant.live(), LiveValue::Static(a) if *a != FieldAppearance::Inline);
    let group_focused = runtime_core::signal(false);
    let input_node = if leading.is_empty() && trailing.is_empty() {
        let input_style = match inline_focus {
            true => input_style.set(runtime_core::derived(move || FieldRing::from(group_focused.get()))),
            false => input_style,
        };
        input.with_style(input_style).into_element()
    } else {
        // ADORNED, as Field: the chrome (border, tone, dims) moves to a row
        // SHELL and the text area goes flat inside it, filling the row
        // between the adornment columns. The shell is a plain view, so the
        // focus ring rides the `ring` axis from its focus-within, and the
        // disabled dim the `dimmed` axis.
        let focused = runtime_core::signal(false);
        let disabled = props.disabled.clone();
        let shell_style = input_style
            .set(FieldAdorned::On)
            .set(runtime_core::derived(move || FieldRing::from(focused.get())))
            .set(runtime_core::derived(move || FieldDimmed::from(disabled.get())));
        let inner_appearance = match props.variant.live() {
            LiveValue::Static(a) => Reactive::Static(inner_input_appearance(a)),
            live => Reactive::Dynamic(Rc::new(move || inner_input_appearance(live.get()))),
        };
        let bare_style = FieldStyles::input()
            .values(&values)
            .set(inner_appearance)
            .set(FieldPlacement::Shell)
            .overridden(styles.input.as_ref());
        let input_node = input.with_style(bare_style).into_element();
        let edge = |at: FieldEdge, items: Vec<Element>| {
            (!items.is_empty()).then(|| {
                let style = FieldStyles::edge_adornment()
                    .values(&values)
                    .set(at)
                    .overridden(styles.edge_adornment.as_ref());
                ui! { view(style = style) { items } }
            })
        };
        let leading = edge(FieldEdge::Leading, leading);
        let trailing = edge(FieldEdge::Trailing, trailing);
        ui! {
            view(style = shell_style, on_focus = move |f: bool| focused.set(f)) {
                leading
                input_node
                trailing
            }
        }
    };
    let group_style = FieldStyles::group().values(&values).overridden(styles.group.as_ref());

    // `label_node` / `help_node` are `Option<Element>` — an absent one
    // splats to nothing. Focus is heard on the group, whose only focus target
    // is the input: `view`'s focus-within already reports it on every backend.
    let on_focus_change = props.on_focus_change.clone();
    let hears_focus = on_focus_change.is_some() || inline_focus;
    match hears_focus {
        true => ui! {
            view(style = group_style, on_focus = move |focused: bool| {
                if inline_focus {
                    group_focused.set(focused);
                }
                if let Some(on_focus) = &on_focus_change {
                    on_focus(focused);
                }
            }) {
                label_node
                input_node
                help_node
            }
        },
        false => ui! {
            view(style = group_style) {
                label_node
                input_node
                help_node
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: the editor left its placeholder in the native toolkit's
    /// own color, which follows the OS appearance, not the theme — dark gray
    /// on a dark theme on iOS. It sets the theme's muted text as the ink.
    #[test]
    fn regression_textarea_sets_the_theme_placeholder_ink() {
        idea_theme::testing::with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let inks = crate::test_support::editor_placeholder_inks(Textarea(&TextareaProps::default()));
            assert_eq!(inks, vec![Some(idea_theme::tokens().color.text_muted().resolve())]);
        });
    }

    #[test]
    fn row_bounds_uncapped_passes_floor_only() {
        with_test_world(|| {
            // rows=3, max_rows=0 (uncapped), no px override → min_rows=3, no cap.
            assert_eq!(row_bounds(3, 0, false), (Some(3), None));
    });
    }

    #[test]
    fn row_bounds_caps_at_max_rows() {
        with_test_world(|| {
            assert_eq!(row_bounds(2, 8, false), (Some(2), Some(8)), "max_rows is the cap");
    });
    }

    #[test]
    fn row_bounds_floors_rows_at_one() {
        with_test_world(|| {
            // A zero-row textarea floors at one line.
            assert_eq!(row_bounds(0, 0, false), (Some(1), None));
    });
    }

    #[test]
    fn row_bounds_clamps_cap_below_floor_up_to_floor() {
        with_test_world(|| {
            // max_rows(2) below rows(4): the cap clamps up to the floor so the box
            // can't grow past its resting height, never an inverted min > max.
            assert_eq!(row_bounds(4, 2, false), (Some(4), Some(4)));
    });
    }

    #[test]
    fn row_bounds_min_height_override_drops_min_rows() {
        with_test_world(|| {
            // An explicit px `min_height` owns the floor → no `min_rows` (the px
            // floor applies via style instead); the cap still rides on rows.
            assert_eq!(row_bounds(3, 8, true), (None, Some(8)));
    });
    }

    use crate::test_support::{classify, P, TStyle};
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::resolve_style;

    /// Pull the normalized style off the `text_area` node inside a built
    /// `Textarea` element tree.
    fn input_style_source(ta: Element) -> TStyle {
        let children = match classify(ta) {
            P::View { children, .. } => children,
            _ => panic!("Textarea renders a view wrapper"),
        };
        for c in children {
            if let P::TextArea { style, .. } = classify(c) {
                return style.expect("Textarea's text_area always has a style");
            }
        }
        panic!("Textarea tree has no text_area node");
    }

    /// Without a handle or a focus callback, an app wanting to insert at the
    /// caret or save on blur had to drop to the bare `text_area`.
    #[test]
    fn regression_field_ref_and_on_focus_change_reach_the_text_area() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let shape = |ta: Element| {
                let P::View { children, on_focus, .. } = classify(ta) else { panic!("a view wrapper") };
                let bound = children
                    .into_iter()
                    .find_map(|c| match classify(c) {
                        P::TextArea { ref_fill, .. } => Some(ref_fill),
                        _ => None,
                    })
                    .expect("a text_area node");
                (bound, on_focus)
            };
            let wired = TextareaProps {
                field_ref: Some(runtime_core::Ref::new()),
                on_focus_change: Some(Rc::new(|_| {})),
                ..Default::default()
            };
            assert_eq!(shape(Textarea(&wired)), (true, true));
            assert_eq!(shape(Textarea(&TextareaProps::default())), (false, false), "bound only when given");
        });
    }

    /// `on_paste` reaches the `text_area` primitive (ade's reply box takes
    /// a pasted screenshot through it), and nothing is attached without it.
    #[test]
    fn on_paste_forwards_to_the_text_area() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let handler = |ta: Element| {
                let P::View { children, .. } = classify(ta) else { panic!("a view wrapper") };
                children
                    .into_iter()
                    .find_map(|c| match classify(c) {
                        P::TextArea { on_paste, .. } => Some(on_paste),
                        _ => None,
                    })
                    .expect("a text_area node")
            };
            let seen = Rc::new(std::cell::Cell::new(0usize));
            let s = seen.clone();
            let props = TextareaProps {
                on_paste: Some(Rc::new(move |e: &runtime_core::PasteEvent| s.set(e.files.len()))),
                ..Default::default()
            };
            let attached = handler(Textarea(&props)).expect("attached when set");
            attached(&runtime_core::PasteEvent::new(
                vec![runtime_core::DroppedFile {
                    name: "shot.png".into(),
                    mime: "image/png".into(),
                    size: None,
                    path: None,
                    source: None,
                }],
                false,
            ));
            assert_eq!(seen.get(), 1, "the author's handler ran");
            assert!(handler(Textarea(&TextareaProps::default())).is_none(), "nothing attached without on_paste");
        });
    }

    /// `autofocus` reaches the `text_area` primitive, and defaults off.
    #[test]
    fn autofocus_forwards_to_the_text_area() {
        let flag = |ta: Element| -> bool {
            let P::View { children, .. } = classify(ta) else { panic!("Textarea renders a view wrapper") };
            children
                .into_iter()
                .find_map(|c| match classify(c) {
                    P::TextArea { autofocus, .. } => Some(autofocus),
                    _ => None,
                })
                .expect("Textarea tree has a text_area node")
        };
        with_test_world(|| {
            install_idea_theme(light_theme());
            assert!(flag(Textarea(&TextareaProps { autofocus: true, ..Default::default() })));
            assert!(!flag(Textarea(&TextareaProps::default())));
        });
    }

    /// Same gap as Field: the visible label never named the text area.
    #[test]
    fn regression_textarea_label_names_its_input() {
        let name = |ta: Element| -> Option<String> {
            let P::View { children, .. } = classify(ta) else { panic!("Textarea renders a view wrapper") };
            children
                .into_iter()
                .find_map(|c| match classify(c) {
                    P::TextArea { a11y_label, .. } => Some(a11y_label),
                    _ => None,
                })
                .expect("Textarea tree has a text_area node")
        };
        with_test_world(|| {
            install_idea_theme(light_theme());
            let labeled = TextareaProps { label: Reactive::Static(Some("Notes".into())), ..Default::default() };
            assert_eq!(name(Textarea(&labeled)).as_deref(), Some("Notes"));
            let external = TextareaProps { accessibility_label: Some("Home Address".into()), ..Default::default() };
            assert_eq!(name(Textarea(&external)).as_deref(), Some("Home Address"));
        });
    }

    /// Pull the primitive `min_rows`/`max_rows` off the built `text_area` node.
    fn input_row_bounds(ta: Element) -> (Option<u32>, Option<u32>) {
        let children = match classify(ta) {
            P::View { children, .. } => children,
            _ => panic!("Textarea renders a view wrapper"),
        };
        for c in children {
            if let P::TextArea { min_rows, max_rows, .. } = classify(c) {
                return (min_rows, max_rows);
            }
        }
        panic!("Textarea tree has no text_area node");
    }

    // End-to-end: the component's `rows`/`max_rows` props reach the PRIMITIVE
    // (not a synthesized style) so the backend converts them with real metrics.
    #[test]
    fn rows_props_flow_to_the_primitive() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let props = TextareaProps {
                rows: Reactive::Static(4),
                max_rows: Reactive::Static(10),
                ..Default::default()
            };
            assert_eq!(input_row_bounds(Textarea(&props)), (Some(4), Some(10)));
    });
    }

    // The min_height px override drops `min_rows` from the primitive (the px
    // floor takes over via style) while the cap still rides on `max_rows`.
    #[test]
    fn min_height_override_drops_primitive_min_rows() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let props = TextareaProps {
                rows: Reactive::Static(3),
                max_rows: Reactive::Static(8),
                min_height: Reactive::Static(Some(92.0)),
                ..Default::default()
            };
            assert_eq!(input_row_bounds(Textarea(&props)), (None, Some(8)));
    });
    }

    // D9 regression (mirror of Field): a live `error` signal must drive
    // the border color reactively, not snapshot it at build.
    // Same regression as Field's: a live error channel must not mount an
    // empty help line while `None` (the empty text held a caption line
    // box + gap slot, inflating the box for no visual payoff).
    #[test]
    fn regression_live_error_none_mounts_no_empty_help_line() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let err: Signal<Option<String>> = runtime_core::signal(None);
            let props = TextareaProps {
                error: err.into(),
                ..Default::default()
            };
            for c in classify(Textarea(&props)).children() {
                assert!(
                    !matches!(classify(c), P::Text { .. }),
                    "no help text node may be mounted while the live error is None"
                );
            }
        });
    }

    #[test]
    fn reactive_error_drives_border_color_live() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let err: Signal<Option<String>> = runtime_core::signal(None);
            let props = TextareaProps {
                error: err.into(),
                ..Default::default()
            };
            let closure = match input_style_source(Textarea(&props)) {
                TStyle::AppFn(f) => f,
                _ => panic!(
                    "a Textarea with a reactive `error` must attach a reactive style \
                     source (D9 regression)"
                ),
            };
            let border_none = resolve_style(&closure()).border_top_color.clone();
            err.set(Some("Required".into()));
            idea_theme::testing::commit();
            let border_err = resolve_style(&closure()).border_top_color.clone();
            assert!(border_none.is_some() && border_err.is_some());
            assert_ne!(
                border_none, border_err,
                "flipping the error signal must change the border color"
            );
    });
    }

    #[test]
    fn fixed_tone_uses_static_style_source() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let props = TextareaProps {
                error: Reactive::Static(Some("bad".into())),
                ..Default::default()
            };
            assert!(matches!(
                input_style_source(Textarea(&props)),
                TStyle::App(_)
            ));
    });
    }

    // D6: an explicit `min_height` prop overrides the rows-derived floor.
    #[test]
    fn min_height_prop_overrides_rows_floor() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let props = TextareaProps {
                // rows would derive a different floor; the prop wins.
                rows: Reactive::Static(3),
                min_height: Reactive::Static(Some(92.0)),
                ..Default::default()
            };
            let rules = match input_style_source(Textarea(&props)) {
                TStyle::App(app) => resolve_style(&app),
                _ => panic!("no reactive error → static"),
            };
            assert_eq!(
                rules.min_height,
                Some(Tokenized::Literal(Length::Px(92.0))),
                "min_height prop pins the exact px floor, overriding rows"
            );
    });
    }

    // D6: width prop pins an exact px width.
    #[test]
    fn width_prop_sets_width_style() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let props = TextareaProps {
                width: Reactive::Static(Some(320.0)),
                ..Default::default()
            };
            let rules = match input_style_source(Textarea(&props)) {
                TStyle::App(app) => resolve_style(&app),
                _ => unreachable!(),
            };
            assert_eq!(rules.width, Some(Tokenized::Literal(Length::Px(320.0))));
    });
    }

    /// A growing text box could not hold a mic, clear button or unit inside
    /// its border: `Textarea` had no adornments. With one, the chrome moves
    /// to a row shell holding [leading column, flat text area, trailing
    /// column], the trailing column pinned to the bottom edge.
    #[test]
    fn regression_textarea_takes_leading_and_trailing_adornments() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let ta = Textarea(&TextareaProps {
                leading: Adornment::element(|| runtime_core::text("L").into_element()),
                trailing: Adornment::element(|| runtime_core::text("T").into_element()),
                ..Default::default()
            });
            let shell = classify(ta)
                .children()
                .into_iter()
                .map(classify)
                .find(|c| matches!(c, P::View { .. }))
                .expect("the adorned box is a view shell");
            let P::View { children, style, .. } = shell else { unreachable!() };
            let shell_rules = style.expect("the shell carries the field chrome").resolve();
            assert_eq!(shell_rules.flex_direction, Some(runtime_core::FlexDirection::Row));
            let kids: Vec<P> = children.into_iter().map(classify).collect();
            assert_eq!(kids.len(), 3, "leading, the text area, trailing");
            assert!(matches!(kids[1], P::TextArea { .. }), "the text sits between the columns");
            let align = |p: &P| match p {
                P::View { style, .. } => style.as_ref().expect("edge style").resolve().align_self,
                _ => panic!("an adornment column is a view"),
            };
            assert_eq!(align(&kids[0]), Some(runtime_core::AlignSelf::FlexStart));
            assert_eq!(align(&kids[2]), Some(runtime_core::AlignSelf::FlexEnd), "trailing sits at the bottom edge");

            // No adornment: the text area is the box itself, as before.
            let plain = classify(Textarea(&TextareaProps::default())).children();
            assert!(plain.into_iter().map(classify).any(|c| matches!(c, P::TextArea { .. })));
        });
    }
}
