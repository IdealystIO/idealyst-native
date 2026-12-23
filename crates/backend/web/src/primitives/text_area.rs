//! The `text_area` primitive — a `<textarea>` with a controlled value
//! signal and a per-keystroke `on_change` callback. Mirrors the
//! shape of `text_input.rs`; the only difference is the element
//! tag (`<textarea>` instead of `<input type="text">`) and the
//! per-keystroke listener landing on the textarea's `value`
//! property rather than `<input>.value`.

use crate::WebBackend;
// `css_num`, not `f64: Display` — a bare `{}` on a float reinstates core's
// ~12-15 KB flt2dec float formatter in every bundle (see css::css_num).
use css::css_num;
use runtime_shared::primitives::key::{KeyDownHandler, KeyEvent, KeyOutcome};
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::primitives::text_area::{TextAreaHandle, TextAreaOps};
use std::any::Any;
use std::rc::Rc;
use web_glue::JsCast;
use web_glue::dom::Node;

pub(crate) fn create(
    b: &mut WebBackend,
    initial_value: &str,
    placeholder: Option<&str>,
    wrap: bool,
    min_rows: Option<u32>,
    max_rows: Option<u32>,
    on_change: Rc<dyn Fn(String)>,
    on_key_down: Option<KeyDownHandler>,
) -> Node {
    // Hydration adoption — see `text_input::create` for the rationale.
    let textarea: web_glue::dom::HtmlTextAreaElement = if let Some(el) = b.hydrate_next("textarea") {
        el.unchecked_into()
    } else {
        let fresh: web_glue::dom::HtmlTextAreaElement = b
            .doc
            .create_element("textarea")
            .expect("create_element textarea failed")
            .unchecked_into();
        let node: Node = fresh.clone().unchecked_into();
        b.hydrate_note_fresh(&node);
        fresh
    };
    textarea.set_value(initial_value);
    if let Some(p) = placeholder {
        textarea.set_placeholder(p);
    }
    // Lock down only the alignment-critical, mode-independent bits inline
    // so the framework `class` (which owns font / padding / color / size
    // AND border / focus ring) still drives appearance.
    //
    //   - `margin: 0` strips the browser-default margin.
    //   - `resize: none` — the corner grab handle is noise; the layout
    //     (intrinsic height / a sized parent) owns the box.
    //   - `box-sizing: border-box` — padding lives inside the declared
    //     height (so the `scrollHeight` autosize math and the fiddle
    //     overlay's padding both line up).
    //
    // NOTE: we deliberately do *not* strip `border`/`outline` here in
    // prose mode — that would override the field stylesheet's border and
    // `:focus` ring (the bug that made the idea-ui Textarea look bare
    // next to a bordered Field). `text_input` doesn't strip them either.
    // The code-editor shape *does* strip them (below), matching the
    // fiddle's borderless overlay editor.
    let mut style = String::from(
        "margin: 0; resize: none; box-sizing: border-box; tab-size: 4;",
    );
    if wrap {
        // Standard prose textarea: soft-wrap long lines, break long
        // unbroken tokens so they can't force horizontal scroll.
        // `overflow-y: hidden` is the *resting* state — `autosize` keeps
        // the box exactly as tall as its content, so there's nothing to
        // scroll. It flips overflow-y back to `auto` only once a
        // `max-height` cap clips the content. Crucially, measuring with
        // the scrollbar hidden stops a transient scrollbar from
        // narrowing the content width mid-measure and wrapping the text
        // an extra line early.
        style.push_str(
            " white-space: pre-wrap; overflow-wrap: break-word; word-break: break-word; \
             overflow-x: hidden; overflow-y: hidden;",
        );
    } else {
        // Code-editor shape: keep lines unwrapped and scroll both ways.
        // Pairs with `wrap="off"` below and the `text_area`-over-
        // `code_block` overlay pattern in the fiddle. A code editor is
        // fixed-height (sized by its parent), so it does not autosize.
        // Strip the browser-default border/outline so the editor sits
        // flush over its syntax-highlight overlay (the fiddle supplies
        // its own chrome via the attached class).
        // NOTE `overflow` is deliberately absent. An INLINE declaration
        // outranks every class rule, so pinning `overflow: auto` here
        // made the property unreachable from the style layer — and the
        // `<textarea>` UA sheet already defaults a no-wrap box to
        // `auto`, so scrolling behaviour is unchanged for anyone who
        // says nothing. What it unblocks is a consumer that must say
        // `Overflow::Hidden`: `codeblock`'s `code_editor` stretches the
        // editing layer over a decorated layer that does NOT scroll, so
        // a self-scrolling textarea slides the caret off the glyphs
        // underneath it (the two-layer desync `editor.rs` documents).
        // Regression: `code_shape_textarea_overflow_is_styleable`.
        style.push_str(" border: 0; outline: none; white-space: pre;");
    }
    let _ = textarea.set_attribute("style", &style);
    if wrap {
        // Soft wrap is the `<textarea>` default; be explicit so a
        // re-adopted (hydrated) node that previously had `wrap="off"`
        // is reset. The `wrap` attribute also *is* the autosize-eligible
        // signal read back by `autosize` / `update_value` — no separate
        // marker needed.
        let _ = textarea.set_attribute("wrap", "soft");
        // Baseline the `height: auto` measurement at a single line so
        // `scrollHeight` reflects only the real content. Without this a
        // `<textarea>` snaps to its default `rows` (2) when height is
        // `auto`, flooring every measurement at two lines. The resting
        // height still comes from the CSS `min-height` (the component's
        // `rows`), which clamps the inline height `autosize` writes.
        textarea.set_rows(1);
    } else {
        // The `wrap` attribute is the historical, still-honored way to
        // keep `<textarea>` lines unwrapped. Pairs with
        // `white-space: pre`. Code editing also disables the browser
        // text features that mangle source: `spellcheck` squiggles
        // under every ident; `autocapitalize` / `autocorrect` flip
        // keywords on iOS.
        let _ = textarea.set_attribute("wrap", "off");
        let _ = textarea.set_attribute("spellcheck", "false");
        let _ = textarea.set_attribute("autocapitalize", "off");
        let _ = textarea.set_attribute("autocorrect", "off");
        let _ = textarea.set_attribute("autocomplete", "off");
    }

    // Stash the row bounds as data-attributes so `autosize` (which runs later,
    // once the node is laid out and has a computed line-height) can derive the
    // pixel floor/cap from `rows × real line-height` — the same rows→px contract
    // the native backends honor via `resolve_text_area_height`, instead of the
    // CSS min/max-height idea-ui used to synthesize from an estimated line size.
    if let Some(r) = min_rows {
        let _ = textarea.set_attribute("data-min-rows", &r.to_string());
    }
    if let Some(r) = max_rows {
        let _ = textarea.set_attribute("data-max-rows", &r.to_string());
    }

    let textarea_clone = textarea.clone();
    let id = b.node_id(&textarea.clone().unchecked_into::<Node>());
    b.track_listener(id, &textarea, "input", false, move |_| {
        autosize(&textarea_clone);
        on_change(textarea_clone.value());
    });
    attach_key_listener_textarea(&textarea, id, b, on_key_down);
    // Consume the press from ancestor `on_touch` recognizers, as `button` and
    // `toggle` do: a field in a clickable row must not also trigger the row,
    // which is native's single-view delivery.
    super::touch::swallow_ancestor_touch_keeping_menu(textarea.as_ref());
    // Fit to the initial value. The element isn't in the document yet, so a
    // synchronous measure reads `scrollHeight == 0` AND `getComputedStyle`
    // returns nothing — so `line-height` resolves to 0 and the `min_rows`→px
    // floor collapses, pinning the box to ~0px ("very short on init"). The
    // controlled-value Effect the text-area handler installs does NOT save us:
    // it fires synchronously during the scene's build, while the node is still
    // detached, so it measures 0 too and only re-runs on a later `value`
    // change. So we measure once now (best-effort; covers an already-attached
    // hydrated node) and again after one animation frame — by which point the
    // mount has attached the node and the browser has laid it out, so both
    // `scrollHeight` and the computed `line-height` (the rows→px floor input)
    // are real. Mirrors `graphics::create`'s deferred first `on_ready`.
    autosize(&textarea);
    let textarea_for_raf = textarea.clone();
    crate::glue_dom::next_frame(move || autosize(&textarea_for_raf));
    textarea.unchecked_into::<Node>()
}

/// A live `placeholder`; `None` clears it.
pub(crate) fn update_placeholder(node: &Node, placeholder: Option<&str>) {
    if let Some(textarea) = node.dyn_ref::<web_glue::dom::HtmlTextAreaElement>() {
        textarea.set_placeholder(placeholder.unwrap_or(""));
    }
}

/// Live `wrap` / `min_rows` / `max_rows`: what [`create`] writes for them,
/// property by property (the style attribute also holds the author's inline
/// layer), then a new fit.
pub(crate) fn update_layout(node: &Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
    let Some(textarea) = node.dyn_ref::<web_glue::dom::HtmlTextAreaElement>() else { return };
    let style = textarea.style();
    const WRAPPING: [(&str, &str); 5] = [
        ("white-space", "pre-wrap"),
        ("overflow-wrap", "break-word"),
        ("word-break", "break-word"),
        ("overflow-x", "hidden"),
        ("overflow-y", "hidden"),
    ];
    const UNWRAPPED: [(&str, &str); 3] = [("border", "0"), ("outline", "none"), ("white-space", "pre")];
    const CODE_ATTRS: [&str; 4] = ["spellcheck", "autocapitalize", "autocorrect", "autocomplete"];
    // Only on a change: a row-bound update must not disturb the box.
    if wrap != (textarea.wrap() != "off") {
        for (name, _) in WRAPPING.iter().chain(&UNWRAPPED) {
            let _ = style.remove_property(name);
        }
        let _ = style.remove_property("height");
        let declarations: &[(&str, &str)] = if wrap { &WRAPPING } else { &UNWRAPPED };
        for (name, value) in declarations {
            let _ = style.set_property(name, value);
        }
        let _ = textarea.set_attribute("wrap", if wrap { "soft" } else { "off" });
        for attr in CODE_ATTRS {
            let _ = if wrap {
                textarea.remove_attribute(attr)
            } else if attr == "spellcheck" {
                textarea.set_attribute(attr, "false")
            } else {
                textarea.set_attribute(attr, "off")
            };
        }
        if wrap {
            textarea.set_rows(1);
        }
    }
    for (attr, rows) in [("data-min-rows", min_rows), ("data-max-rows", max_rows)] {
        let _ = match rows {
            Some(r) => textarea.set_attribute(attr, &r.to_string()),
            None => textarea.remove_attribute(attr),
        };
    }
    autosize(textarea);
}

/// Emulate the intrinsic content-height that native toolkits get from a
/// measure function: fit a wrapping textarea's height to its content so
/// the box grows and shrinks with the text, bounded by the element's
/// CSS `min-height` / `max-height`.
///
/// `<textarea>` doesn't report content height to CSS layout, so we drive
/// it. The order matters — it's tuned to avoid the box gaining a line
/// *before* the text actually wraps:
///
/// 1. Pin `overflow-y: hidden` first. A visible vertical scrollbar steals
///    content width; if one flickers in during the measurement the text
///    re-wraps at the narrower width and `scrollHeight` over-reports by a
///    line. Hiding it keeps the measurement honest.
/// 2. Collapse `height` to `auto` so the box can *shrink* when text is
///    deleted (with `rows = 1` set at create time, `auto` is one line,
///    not the textarea's default two).
/// 3. Read `scrollHeight` (content + padding, since `box-sizing:
///    border-box`), add the border back ([`autosize_height`]), and pin
///    `height`. The CSS `min-height` / `max-height` then clamp the box.
/// 4. Decide the scrollbar from the `max-height` cap, NOT from a re-measure
///    ([`should_scroll`]). A scrollbar belongs here only when content
///    genuinely exceeds the cap; the box otherwise fits its content exactly
///    so `overflow-y: hidden` stays. (An uncapped textarea — the default
///    `max_rows = 0` — therefore never shows a scrollbar; it just grows.)
///
/// Why not the obvious `if scrollHeight > clientHeight { scroll }`? Those
/// are integers rounded from fractional layout: with the field's real
/// `line-height: normal` (~16.8px for 14px text), content height is
/// fractional, `scrollHeight` rounds *up*, `clientHeight` rounds *down*,
/// and they differ by 1px even on a perfectly-fitted box — so the box
/// permanently shows a spurious scrollbar. Comparing the (unclamped)
/// desired height against the cap sidesteps the rounding entirely.
///
/// Skipped when the author owns the box geometry, mirroring native
/// "style pins the height → fixed, don't grow":
///   - `wrap == off` — the code-editor shape scrolls, it doesn't grow.
///   - `position: absolute | fixed` — the box is placed/sized by the
///     author (e.g. the fiddle's `inset: 0` editor); an inline height
///     would fight that.
fn autosize(textarea: &web_glue::dom::HtmlTextAreaElement) {
    // `wrap == "off"` is the code-editor shape — never autosize it.
    if textarea.wrap() == "off" {
        return;
    }
    // A detached node has no layout: `scrollHeight` is 0 and computed
    // style is empty, so a measure here can only pin a wrong height —
    // and one that sticks. The create-time call runs detached (the rAF
    // pass below `create` is the one that sizes the box), and when that
    // later pass bails on author-owned geometry (`position: absolute`,
    // just below) nothing ever removes the `height: 0px` the detached
    // pass wrote. `codeblock`'s soft-wrap `code_editor` is that shape: an
    // absolutely positioned, inset-0 editing layer, collapsed to its
    // padding over the text it edits.
    // Regression: `regression_detached_autosize_leaves_absolute_textarea_unpinned`.
    if !textarea.is_connected() {
        return;
    }
    // Read border + the floor/cap inputs (and bail on author-owned geometry)
    // up front. All are constant w.r.t. the height we're about to pin, so
    // reading them before the `height: auto` write is correct and avoids a
    // second reflow.
    let mut vertical_border = 0.0_f64;
    let mut vertical_padding = 0.0_f64;
    let mut line_height = 0.0_f64;
    let mut css_max_height: Option<f64> = None;
    let mut css_min_height: Option<f64> = None;
    if let Some(win) = web_glue::dom::window() {
        if let Ok(Some(cs)) = win.get_computed_style(textarea) {
            let pos = cs.get_property_value("position").unwrap_or_default();
            if pos == "absolute" || pos == "fixed" {
                return;
            }
            let top = parse_px(&cs.get_property_value("border-top-width").unwrap_or_default());
            let bottom =
                parse_px(&cs.get_property_value("border-bottom-width").unwrap_or_default());
            vertical_border = top + bottom;
            vertical_padding = parse_px(&cs.get_property_value("padding-top").unwrap_or_default())
                + parse_px(&cs.get_property_value("padding-bottom").unwrap_or_default());
            line_height = resolve_line_height(&cs);
            // `none` (uncapped) / `auto` parse to `None`.
            css_max_height = parse_px_opt(&cs.get_property_value("max-height").unwrap_or_default());
            css_min_height = parse_px_opt(&cs.get_property_value("min-height").unwrap_or_default());
        }
    }
    // Border-box chrome added to every rows→px conversion (the box-sizing is
    // border-box, so a row count's pixel height includes padding + border).
    let row_chrome = vertical_padding + vertical_border;
    // Row floor/cap from the primitive's `min_rows`/`max_rows` × the REAL
    // computed line-height — the web side of the cross-backend rows→px contract.
    let row_floor = read_rows(textarea, "data-min-rows")
        .map(|r| r as f64 * line_height + row_chrome);
    let row_cap = read_rows(textarea, "data-max-rows")
        .map(|r| r as f64 * line_height + row_chrome);
    // The effective bounds combine rows with any explicit CSS override: the
    // floor is the taller of the two, the cap the shorter (an explicit px
    // min/max-height wins when it's the tighter constraint).
    let floor = max_opt(row_floor, css_min_height);
    let cap = min_opt(row_cap, css_max_height);

    let style = textarea.style();
    let _ = style.set_property("overflow-y", "hidden");
    let _ = style.set_property("height", "auto");
    // The content's natural border-box height (unclamped). Captured once: it's
    // both the clamp base and the scroll-decision input, and re-reading
    // `scrollHeight` after pinning `height` would cost a second reflow.
    let natural = autosize_height(textarea.scroll_height(), vertical_border);
    let mut desired = natural;
    if let Some(f) = floor {
        desired = desired.max(f);
    }
    if let Some(c) = cap {
        desired = desired.min(c);
    }
    let _ = style.set_property("height", &format!("{}px", css_num(desired as f32)));
    // Scroll only when the natural content genuinely outgrows the cap (the
    // pinned `height` is clamped to it), so the overflow scrolls, not clips.
    if should_scroll(natural, cap) {
        let _ = style.set_property("overflow-y", "auto");
    }
}

/// Read a `data-*` row-count attribute (`data-min-rows` / `data-max-rows`) set
/// at create time, returning `None` when absent or unparseable.
fn read_rows(textarea: &web_glue::dom::HtmlTextAreaElement, attr: &str) -> Option<u32> {
    textarea.get_attribute(attr).and_then(|v| v.trim().parse().ok())
}

/// Resolve the computed `line-height` to pixels. `getComputedStyle` usually
/// returns a px value, but `normal` (and some engines) yield a keyword — fall
/// back to `font-size × 1.2`, the conventional `normal` ratio, so the rows→px
/// conversion still lands close to the real line box.
fn resolve_line_height(cs: &web_glue::dom::CssStyleDeclaration) -> f64 {
    if let Some(px) = parse_px_opt(&cs.get_property_value("line-height").unwrap_or_default()) {
        return px;
    }
    let font_size = parse_px(&cs.get_property_value("font-size").unwrap_or_default());
    if font_size > 0.0 {
        font_size * 1.2
    } else {
        0.0
    }
}

/// `max(a, b)` over optionals — `None` is the absence of a bound, so it never
/// tightens the result. Used to combine the rows-derived floor with a CSS
/// `min-height` override (the taller wins).
fn max_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

/// `min(a, b)` over optionals — `None` means "no cap", so it never tightens the
/// result. Combines the rows-derived cap with a CSS `max-height` override (the
/// shorter wins).
fn min_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    }
}

/// Border-box autosize height. `scrollHeight` reports content + padding
/// only — it never includes the border (per spec, measured like
/// `clientHeight`). But with `box-sizing: border-box` the CSS `height` we
/// pin *is* the border box (content + padding + border). Pinning
/// `height = scrollHeight` therefore lands `vertical_border` px short, so
/// the content overflows by exactly the border and a scrollbar pops in.
/// Adding the border back makes the border box exactly tall enough.
fn autosize_height(scroll_height: i32, vertical_border: f64) -> f64 {
    scroll_height as f64 + vertical_border
}

/// Sub-pixel slack on the `max-height` cap comparison. A box sitting
/// *exactly* at the cap (desired ≈ max, off only by fractional rounding)
/// must NOT flip a scrollbar; a genuine overflow is a whole extra line
/// (>16px past the cap), comfortably clear of this tolerance.
const AUTOSIZE_CAP_TOLERANCE_PX: f64 = 1.0;

/// Whether the autosized box needs a vertical scrollbar: only when a real
/// `max-height` cap exists *and* the content's desired height exceeds it
/// (beyond [`AUTOSIZE_CAP_TOLERANCE_PX`]). An uncapped box (`None`) fits its
/// content exactly and never scrolls — this is the fix for the spurious
/// scrollbar that a `scrollHeight > clientHeight` re-measure produced on a
/// perfectly-fitted box (those integers round in opposite directions).
fn should_scroll(desired_height: f64, max_height: Option<f64>) -> bool {
    match max_height {
        Some(max) => desired_height > max + AUTOSIZE_CAP_TOLERANCE_PX,
        None => false,
    }
}

/// Parse a computed `<len>px` string into pixels, defaulting unparseable
/// input (the empty string for an unset property) to `0`. See
/// [`parse_px_opt`] for the cap case where "unset/none" must be
/// distinguished from a real `0px`.
fn parse_px(value: &str) -> f64 {
    parse_px_opt(value).unwrap_or(0.0)
}

/// Parse a computed `<len>px` string into pixels, returning `None` for any
/// value without a `px` suffix — notably `"none"` (an uncapped
/// `max-height`) and `""`. `getComputedStyle` always resolves lengths to
/// `px`, so a trailing-`px` strip + parse covers every real length.
fn parse_px_opt(value: &str) -> Option<f64> {
    value.trim().strip_suffix("px")?.trim().parse().ok()
}

/// The text area's `keydown`: the author's `on_key_down` first (see
/// `text_input::attach_key_listener_input` for the design notes; the only
/// difference is the DOM type we read selection from), then the line break
/// a browser leaves out.
///
/// Alt/Option+Enter types a line break in a text area on every other
/// backend (an AppKit or UIKit text view, GTK, Android, the GPU editor);
/// a browser's `<textarea>` types nothing for it. So an Alt+Enter the
/// handler didn't prevent is typed here, through the undo history like a
/// keystroke. Attached to every text area, handler or not.
fn attach_key_listener_textarea(
    textarea: &web_glue::dom::HtmlTextAreaElement,
    id: u32,
    b: &mut WebBackend,
    handler: Option<KeyDownHandler>,
) {
    let textarea_clone = textarea.clone();
    b.track_listener(id, textarea, "keydown", false, move |e: web_glue::dom::Event| {
        if let Ok(ke) = web_glue::JsCast::dyn_into::<web_glue::dom::KeyboardEvent>(e) {
            let event = crate::primitives::keyboard::key_event_from(
                &ke,
                textarea_clone.selection_start().ok().flatten().unwrap_or(0) as usize,
                textarea_clone.selection_end().ok().flatten().unwrap_or(0) as usize,
            );
            if let Some(handler) = handler.as_ref() {
                if handler(&event) == KeyOutcome::PreventDefault {
                    ke.prevent_default();
                    return;
                }
            }
            if types_missing_line_break(&event) {
                ke.prevent_default();
                if textarea_clone.insert_text_undoable("\n") {
                    notify_selection(&textarea_clone);
                }
            }
        }
    });
}

/// Whether the browser leaves out the line break `event` types on every
/// other backend: Alt/Option+Enter, outside an IME composition. Ctrl and
/// Cmd+Enter type nothing anywhere.
pub(crate) fn types_missing_line_break(event: &KeyEvent) -> bool {
    event.key == "Enter" && event.alt && !event.ctrl && !event.meta && !event.composing
}

pub(crate) fn update_value(node: &Node, value: &str) {
    if let Ok(textarea) = node.clone().dyn_into::<web_glue::dom::HtmlTextAreaElement>() {
        // Same cursor-jump avoidance as `text_input::update_value`:
        // skip the write when the signal-driven update would set
        // back the same value we just read off the `input` event.
        if textarea.value() != value {
            textarea.set_value(value);
        }
        // Re-fit after a controlled-signal write (programmatic set, or
        // the post-mount Effect that runs once the node is laid out).
        // The `input` listener only fires for user edits, so without
        // this a content-sized box wouldn't track external value
        // changes. `autosize` itself no-ops for code-mode / pinned boxes.
        autosize(&textarea);
    }
}

pub(crate) fn make_handle(node: &Node) -> TextAreaHandle {
    let textarea: web_glue::dom::HtmlTextAreaElement = node
        .clone()
        .dyn_into()
        .expect("text_area node is not an HtmlTextAreaElement");
    TextAreaHandle::new(Rc::new(textarea), &WebTextAreaOps)
}

struct WebTextAreaOps;
impl TextAreaOps for WebTextAreaOps {
    fn focus(&self, node: &dyn Any) {
        if let Some(t) = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>() {
            // Attach-safe (see `pending_focus`).
            crate::pending_focus::request_focus(t.as_ref());
        }
    }
    fn blur(&self, node: &dyn Any) {
        if let Some(t) = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>() {
            crate::pending_focus::cancel(t.as_ref());
            crate::pending_focus::moving_focus(|| {
                let _ = t.blur();
            });
        }
    }
    fn select_all(&self, node: &dyn Any) {
        if let Some(t) = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>() {
            t.select();
        }
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        if let Some(t) = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>() {
            // Focused (a typeahead pick, a Tab handler): through the undo
            // history, so Cmd+Z takes the insertion back. The browser fires
            // `input` and leaves the caret after the text.
            if t.insert_text_undoable(text) {
                notify_selection(t);
                return;
            }
            // Not focused: no history to join, so splice it in directly.
            let start = t.selection_start().ok().flatten().unwrap_or(0);
            let end = t.selection_end().ok().flatten().unwrap_or(start);
            // `setRangeText`'s default mode leaves a collapsed caret where
            // it was, i.e. BEFORE the inserted text; the contract puts it
            // after.
            let _ = t.set_range_text_with_start_and_end(text, start, end);
            let caret = start + text.encode_utf16().count() as u32;
            let _ = t.set_selection_range(caret, caret);
            if let Ok(event) = web_glue::dom::Event::new("input") {
                let _ = t.dispatch_event(&event);
            }
            notify_selection(t);
        }
    }
    fn value(&self, node: &dyn Any) -> String {
        node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>().map(|t| t.value()).unwrap_or_default()
    }
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let t = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>()?;
        let start = t.selection_start().ok().flatten()? as usize;
        let end = t.selection_end().ok().flatten().map_or(start, |e| e as usize);
        Some((start.min(end), end.max(start)))
    }
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        if let Some(t) = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>() {
            let _ = t.set_selection_range(start as u32, end as u32);
            notify_selection(t);
        }
    }
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        let t = node.downcast_ref::<web_glue::dom::HtmlTextAreaElement>()?;
        let pos = t.selection_end().ok().flatten()?;
        let r = t.caret_rect(pos)?;
        Some(ViewportRect { x: r.x() as f32, y: r.y() as f32, width: r.width() as f32, height: r.height() as f32 })
    }
}

/// The event a programmatic selection move dispatches on the textarea.
/// The DOM's own `selectionchange` is queued as a task and only fires for
/// a change it can see; a handle call wants its report to arrive the same
/// way every time, so it says so itself.
const SELECTION_MOVED: &str = "idealyst-selection";

fn notify_selection(t: &web_glue::dom::HtmlTextAreaElement) {
    if let Ok(event) = web_glue::dom::Event::new(SELECTION_MOVED) {
        let _ = t.dispatch_event(&event);
    }
}

/// Report every caret and selection move on `node` to `listener` in UTF-16
/// units. `selectionchange` on the element covers typing, arrow keys,
/// clicks and drags in every current engine; `input` and `select` repeat
/// it for engines that queue it late, and [`SELECTION_MOVED`] covers the
/// handle's own moves. Repeats are dropped by the vocabulary.
pub(crate) fn set_selection_listener(b: &mut WebBackend, node: &Node, listener: Rc<dyn Fn(usize, usize)>) {
    let Ok(textarea) = node.clone().dyn_into::<web_glue::dom::HtmlTextAreaElement>() else {
        return;
    };
    let id = b.node_id(node);
    for event in ["selectionchange", "input", "select", SELECTION_MOVED] {
        let t = textarea.clone();
        let l = listener.clone();
        b.track_listener(id, &textarea, event, false, move |_| {
            let start = t.selection_start().ok().flatten().unwrap_or(0) as usize;
            let end = t.selection_end().ok().flatten().map_or(start, |e| e as usize);
            l(start.min(end), end.max(start));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use web_glue::JsCast;
    use wasm_bindgen_test::*;

    #[wasm_bindgen_test]
    fn autosize_height_adds_vertical_border() {
        // Border-box: the pinned height must add back the border that
        // `scrollHeight` omits, or the box lands short and overflows.
        assert_eq!(autosize_height(40, 2.0), 42.0);
        assert_eq!(autosize_height(40, 0.0), 40.0);
    }

    /// Regression: the code-editor shape (`wrap = false`) pinned
    /// `overflow: auto` INLINE, which outranks every class rule and so
    /// put the property out of the style layer's reach entirely.
    /// `codeblock`'s `code_editor` needs `Overflow::Hidden` on this
    /// node — its editing layer is stretched over a decorated layer
    /// that does not scroll, so a self-scrolling textarea drags the
    /// caret off the glyphs it is supposed to sit on.
    ///
    /// Both halves matter: a consumer that says nothing must still
    /// scroll (the UA default), and a consumer that says `hidden` must
    /// win. A browser test because "which declaration wins" is a
    /// cascade question — a unit test on the seed string could not
    /// answer it.
    #[wasm_bindgen_test]
    fn code_shape_textarea_overflow_is_styleable() {
        crate::tests::install_mount();
        let mut backend = WebBackend::new("#app");
        let node = create(
            &mut backend,
            "a line wider than the box, by a long way indeed",
            None,
            false, // code-editor shape
            None,
            None,
            Rc::new(|_| {}),
            None,
        );
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let ta: web_glue::dom::HtmlTextAreaElement = node.clone().unchecked_into();
        let el: web_glue::dom::Element = node.clone().unchecked_into();
        doc.body().unwrap().append_child(&node).unwrap();

        let inline = ta.get_attribute("style").unwrap_or_default();
        assert!(
            !inline.contains("overflow"),
            "overflow must not be pinned inline — the style layer can never \
             outrank it: {inline}"
        );

        let win = web_glue::dom::window().unwrap();
        let computed = |el: &web_glue::dom::Element| {
            win.get_computed_style(el)
                .unwrap()
                .unwrap()
                .get_property_value("overflow-x")
                .unwrap()
        };
        assert_eq!(
            computed(&el),
            "auto",
            "saying nothing must keep the UA default: a no-wrap textarea scrolls"
        );

        // Now the case the code editor needs: a class rule clips it.
        let style_tag = doc.create_element("style").unwrap();
        style_tag.set_text_content(Some(".clip-me { overflow: hidden; }"));
        doc.head().unwrap().append_child(&style_tag).unwrap();
        el.set_class_name("clip-me");
        assert_eq!(
            computed(&el),
            "hidden",
            "a class rule must be able to stop the editing layer scrolling itself"
        );

        doc.body().unwrap().remove_child(&node).unwrap();
        style_tag.remove();
    }

    #[wasm_bindgen_test]
    fn parse_px_handles_values_and_garbage() {
        assert_eq!(parse_px("1px"), 1.0);
        assert_eq!(parse_px(" 0.5px "), 0.5);
        assert_eq!(parse_px(""), 0.0);
        assert_eq!(parse_px("auto"), 0.0);
    }

    #[wasm_bindgen_test]
    fn parse_px_opt_distinguishes_none_from_zero() {
        assert_eq!(parse_px_opt("204px"), Some(204.0));
        assert_eq!(parse_px_opt("0px"), Some(0.0));
        // Uncapped / unset must be `None`, NOT `Some(0.0)` — a `0` cap would
        // make every box "scroll" while `none` means "never scroll".
        assert_eq!(parse_px_opt("none"), None);
        assert_eq!(parse_px_opt(""), None);
    }

    /// The core of the spurious-scrollbar fix: scrolling is decided from the
    /// `max-height` cap, never from a re-measure. An uncapped box never
    /// scrolls no matter how tall it grew; a capped box scrolls only once
    /// content clears the cap by more than the sub-pixel tolerance.
    #[wasm_bindgen_test]
    fn should_scroll_only_when_content_clears_the_cap() {
        // Uncapped (the default `max_rows = 0`) → never scroll, even tall.
        assert!(!should_scroll(10_000.0, None));
        // Comfortably under the cap → fits, no scrollbar.
        assert!(!should_scroll(100.0, Some(200.0)));
        // Sitting essentially at the cap (off by sub-pixel rounding) → the
        // tolerance suppresses the flicker.
        assert!(!should_scroll(200.4, Some(200.0)));
        // A genuine extra line past the cap → scroll.
        assert!(should_scroll(217.0, Some(200.0)));
    }

    /// Regression for the reported bug: an uncapped, bordered, `border-box`
    /// wrapping textarea with a realistic fractional `line-height` showed a
    /// permanent vertical scrollbar even though its content fit — because
    /// the old `scrollHeight > clientHeight` re-measure compares two
    /// integers that round in opposite directions, differing by 1px on a
    /// perfectly-fitted box. After the fix an uncapped box decides "no
    /// scroll" from the absent cap, so `overflow-y` stays `hidden`.
    ///
    /// Lives here (not a Rust unit test) because the bug only manifests in
    /// real layout — it needs a browser to round `scrollHeight`/
    /// `clientHeight` against a fractional content height, which only
    /// `wasm-bindgen-test` provides.
    #[wasm_bindgen_test]
    fn regression_uncapped_textarea_never_shows_scrollbar() {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let ta: web_glue::dom::HtmlTextAreaElement =
            doc.create_element("textarea").unwrap().unchecked_into();
        // Mirror the idea-ui Field input geometry: 1px border, `border-box`,
        // soft wrap, a fixed narrow width so content wraps to several lines,
        // and crucially `line-height: normal` (fractional for 14px text) —
        // the exact condition that made the re-measure round to a 1px
        // overflow. No `max-height` → uncapped (the `max_rows = 0` default).
        ta.set_attribute(
            "style",
            "box-sizing: border-box; border: 1px solid #000; padding: 8px; \
             width: 120px; margin: 0; resize: none; white-space: pre-wrap; \
             overflow-wrap: break-word; line-height: normal; font-size: 14px; \
             font-family: sans-serif;",
        )
        .unwrap();
        ta.set_attribute("wrap", "soft").unwrap();
        ta.set_rows(1);
        ta.set_value("123 123 123 123 123 123 o123 o12y oiu2y3 41y23o 4y 1o234ui");
        doc.body().unwrap().append_child(&ta).unwrap();

        autosize(&ta);

        // The reported symptom: a scrollbar on a box that fits. An uncapped
        // box must never enable scrolling.
        assert_eq!(
            ta.style().get_property_value("overflow-y").unwrap(),
            "hidden",
            "uncapped autosized textarea must not show a scrollbar",
        );
        // And it grew to fit rather than collapsing.
        assert!(
            ta.client_height() >= 20,
            "autosized box should be at least one line tall, got {}",
            ta.client_height(),
        );

        doc.body().unwrap().remove_child(&ta).unwrap();
    }

    /// Await a single animation frame so a deferred (rAF) `autosize` has run.
    async fn next_animation_frame() {
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            let resolve = resolve.clone();
            crate::glue_dom::next_frame(move || {
                let _ = resolve.call0(&web_glue::JsValue::NULL);
            });
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// REGRESSION for "textarea very short on init" (the reported bug).
    ///
    /// `create` measures the box in JS (`scrollHeight` + the `min_rows`→px
    /// floor). Both the create-time measure and the controlled-value Effect
    /// run while the node is still DETACHED, where `getComputedStyle` is empty
    /// → `line-height` resolves to 0 → the rows floor collapses → the box pins
    /// to ~0px. Nothing re-measured after attach, so the field shipped a
    /// single squashed line. The fix defers one `autosize` to the next
    /// animation frame, by which point the node is attached + laid out.
    ///
    /// This drives the real `create` path, attaches the node, then awaits a
    /// frame. PRE-FIX the height stays at the detached ~0px collapse; POST-FIX
    /// the deferred measure floors it to `rows` (3) lines. It genuinely fails
    /// before the fix — the only thing that sizes the box is the rAF this test
    /// adds coverage for. Must be a browser `wasm-bindgen-test`: the bug only
    /// exists against real layout (a detached node's empty computed style).
    #[wasm_bindgen_test]
    async fn regression_textarea_not_collapsed_on_init() {
        install_mount_body();
        let mut backend = crate::WebBackend::new("#app");

        // A wrapping (prose) textarea with a 3-row floor and empty initial
        // value — exactly the idea-ui `Textarea(rows = 3)` default shape.
        let node = create(
            &mut backend,
            "",
            Some("placeholder"),
            /* wrap */ true,
            /* min_rows */ Some(3),
            /* max_rows */ None,
            Rc::new(|_| {}),
            None,
        );
        // Give it a known, non-collapsing line box so the 3-row floor is a
        // concrete pixel target regardless of UA form-control defaults.
        let ta: web_glue::dom::HtmlTextAreaElement = node.clone().unchecked_into();
        let _ = ta.style().set_property("line-height", "20px");
        let _ = ta.style().set_property("font-size", "14px");
        let _ = ta.style().set_property("width", "200px");

        // Attach into the live document, then let one frame pass so the
        // deferred autosize fires against real layout.
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        doc.get_element_by_id("app").unwrap().append_child(&node).unwrap();
        next_animation_frame().await;

        // 3 rows × 20px = 60px floor (plus any padding/border). Pre-fix the box
        // was the detached ~0px collapse (well under one line). Assert it
        // cleared two lines — the floor is honored once laid out.
        let pinned = parse_px(&ta.style().get_property_value("height").unwrap());
        assert!(
            pinned >= 56.0,
            "textarea must autosize to its 3-row floor (~60px) after attach, got {pinned}px"
        );
    }

    /// REGRESSION: a wrapping textarea that is absolutely positioned and
    /// stretched (`inset: 0`) over another element — `codeblock`'s
    /// soft-wrap `code_editor` editing layer — collapsed to its padding.
    /// `create` ran `autosize` while the node was DETACHED, which pinned
    /// an inline `height: 0px`; the post-attach rAF pass then correctly
    /// bailed on the author-owned (absolute) geometry, and nothing ever
    /// removed the stale height. Detached nodes are no longer measured.
    #[wasm_bindgen_test]
    async fn regression_detached_autosize_leaves_absolute_textarea_unpinned() {
        install_mount_body();
        let mut backend = crate::WebBackend::new("#app");
        let doc = web_glue::dom::window().unwrap().document().unwrap();

        // A positioned 200×180 box, like the code editor's stack.
        let stack = doc.create_element("div").unwrap();
        stack
            .set_attribute("style", "position: relative; width: 200px; height: 180px;")
            .unwrap();
        doc.get_element_by_id("app").unwrap().append_child(&stack).unwrap();

        let node = create(
            &mut backend,
            "some text",
            None,
            /* wrap */ true,
            None,
            None,
            Rc::new(|_| {}),
            None,
        );
        let ta: web_glue::dom::HtmlTextAreaElement = node.clone().unchecked_into();
        // The editing layer's geometry (in the SDK it arrives as a class).
        for (prop, value) in [
            ("position", "absolute"),
            ("top", "0"),
            ("right", "0"),
            ("bottom", "0"),
            ("left", "0"),
            ("padding", "12px"),
        ] {
            let _ = ta.style().set_property(prop, value);
        }
        stack.append_child(&node).unwrap();
        next_animation_frame().await;

        assert_eq!(
            ta.style().get_property_value("height").unwrap(),
            "",
            "no height may be pinned on an absolutely positioned textarea"
        );
        assert_eq!(ta.offset_height(), 180, "the textarea must stretch to its inset box");
    }

    /// `#app` mount that survives an async test (the shared `tests::install_mount`
    /// isn't reachable from this module; inline the minimal equivalent).
    fn install_mount_body() {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        if let Some(existing) = doc.get_element_by_id("app") {
            existing.remove();
        }
        let div = doc.create_element("div").unwrap();
        div.set_id("app");
        doc.body().unwrap().append_child(&div).unwrap();
    }

    /// Complement: a *capped* textarea (`max_rows`-equivalent `max-height`)
    /// whose content overflows the cap DOES scroll — the fix must not
    /// suppress legitimate scrollbars.
    #[wasm_bindgen_test]
    fn capped_textarea_scrolls_when_content_exceeds_cap() {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let ta: web_glue::dom::HtmlTextAreaElement =
            doc.create_element("textarea").unwrap().unchecked_into();
        ta.set_attribute(
            "style",
            "box-sizing: border-box; border: 1px solid #000; padding: 8px; \
             width: 120px; max-height: 60px; margin: 0; resize: none; \
             white-space: pre-wrap; overflow-wrap: break-word; \
             line-height: 20px; font-size: 14px; font-family: sans-serif;",
        )
        .unwrap();
        ta.set_attribute("wrap", "soft").unwrap();
        ta.set_rows(1);
        // Many lines — far past the 60px (~2 line) cap.
        ta.set_value("one two three four five six seven eight nine ten eleven twelve");
        doc.body().unwrap().append_child(&ta).unwrap();

        autosize(&ta);

        assert_eq!(
            ta.style().get_property_value("overflow-y").unwrap(),
            "auto",
            "capped textarea with overflowing content must scroll",
        );

        doc.body().unwrap().remove_child(&ta).unwrap();
    }

    /// The handle's selection API on a real `<textarea>`: UTF-16 offsets
    /// in and out, `insert_text` leaving the caret AFTER the text (a bare
    /// `setRangeText` leaves it before — the bug a typeahead would hit on
    /// its second pick), the listener hearing programmatic moves, and a
    /// caret rect that moves right along a line and down a line break.
    #[wasm_bindgen_test]
    fn regression_text_area_selection_and_caret_rect() {
        crate::tests::install_mount();
        let mut backend = WebBackend::new("#app");
        let node = create(&mut backend, "ab😀cd\nnext", None, true, None, None, Rc::new(|_| {}), None);
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        doc.body().unwrap().append_child(&node).unwrap();
        let heard: Rc<std::cell::RefCell<Vec<(usize, usize)>>> = Rc::default();
        let h = heard.clone();
        set_selection_listener(&mut backend, &node, Rc::new(move |a, b| h.borrow_mut().push((a, b))));
        let ops = &WebTextAreaOps;
        let t: web_glue::dom::HtmlTextAreaElement = node.clone().unchecked_into();

        ops.set_selection_utf16(&t, 2, 4);
        assert_eq!(ops.selection_utf16(&t), Some((2, 4)));
        assert_eq!(heard.borrow().last(), Some(&(2, 4)), "a programmatic move is reported");

        ops.insert_text(&t, "{x}");
        assert_eq!(ops.value(&t), "ab{x}cd\nnext");
        assert_eq!(ops.selection_utf16(&t), Some((5, 5)), "the caret lands after the inserted text");
        assert_eq!(heard.borrow().last(), Some(&(5, 5)));

        ops.set_selection_utf16(&t, 1, 1);
        let a = ops.caret_rect(&t).expect("attached: measurable");
        ops.set_selection_utf16(&t, 4, 4);
        let b = ops.caret_rect(&t).expect("measurable");
        assert!(b.x > a.x && (b.y - a.y).abs() < 0.5, "same line, further right: {a:?} then {b:?}");
        assert!(a.height > 0.0, "one line tall: {a:?}");
        ops.set_selection_utf16(&t, 9, 9);
        let c = ops.caret_rect(&t).expect("measurable");
        assert!(c.y > a.y, "after the line break, a line lower: {a:?} then {c:?}");
        let tr = t.get_bounding_client_rect();
        assert!(a.x >= tr.x() as f32 && a.y >= tr.y() as f32, "inside the box: {a:?}");
        t.remove();
    }


    web_glue::import! {
        fn js_test_undo() -> u32 = "() => document.execCommand('undo') ? 1 : 0";
    }

    /// Regression: `insert_text` spliced with `setRangeText`, which never
    /// enters the browser's undo history, so Cmd+Z after a typeahead pick
    /// did nothing (or undid the typing before it). A focused insert now
    /// goes through the history: one undo takes it back.
    #[wasm_bindgen_test]
    fn regression_a_focused_insert_text_is_undoable() {
        crate::tests::install_mount();
        let mut backend = WebBackend::new("#app");
        let changes: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let c = changes.clone();
        let node = create(&mut backend, "ab {de", None, true, None, None, Rc::new(move |v| c.borrow_mut().push(v)), None);
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        doc.body().unwrap().append_child(&node).unwrap();
        let t: web_glue::dom::HtmlTextAreaElement = node.clone().unchecked_into();
        let _ = t.focus();
        let ops = &WebTextAreaOps;
        ops.set_selection_utf16(&t, 3, 6);
        ops.insert_text(&t, "{delta}");
        assert_eq!(ops.value(&t), "ab {delta}");
        assert_eq!(ops.selection_utf16(&t), Some((10, 10)), "the caret after the text");
        assert_eq!(changes.borrow().last().map(String::as_str), Some("ab {delta}"), "on_change heard it");
        assert_eq!(unsafe { js_test_undo() }, 1, "the browser has an edit to undo");
        assert_eq!(ops.value(&t), "ab {de", "one undo takes the insertion back");
        t.remove();
    }

}
