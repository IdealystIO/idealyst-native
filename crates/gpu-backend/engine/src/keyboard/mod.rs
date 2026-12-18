//! On-screen keyboard for the simulator preview.
//!
//! Painted as an overlay at the bottom of the viewport whenever
//! a `TextInput` is focused. Hit-tested by the host on
//! `pointer_down`: a tap on a key synthesizes a
//! [`render_api::KeyEvent`] that flows through the existing
//! `Host::key` path — so the same backspace / character-insert
//! / Escape logic that handles physical keys handles screen
//! taps too. No extra plumbing for the consumer.
//!
//! Glyph buffers for every key label are created once at
//! [`Host`](crate::Host) construction and live for the host's
//! lifetime — the renderer's read-only walk just borrows them.
//! Tiny memory cost (~3 dozen text Buffers) and zero per-tap
//! allocation.
//!
//! This module owns the **shared** layout engine. Per-platform
//! row content + visual skin lives in the active
//! [`Painter`](crate::Painter) implementation; the layout engine
//! consumes `skin.keyboard_rows()` + `skin.keyboard_layout_metrics()`,
//! and the paint pass calls `skin.paint_keyboard(...)`.
//!
//! The skin's rows are its text keyboard. The focused field's keyboard
//! kind and return key ([`SoftKeyboard`]) reshape them here, the same way
//! for every skin ([`rows_for`]): a digit pad for `Number`, `Decimal`,
//! `SignedDecimal` and `Phone`, `@` and `.` beside the space bar for
//! `Email`, `.` and `/` in place of it for `Url`, and the return key
//! labelled by `return_key` ("Go", "Next", …), so a preview shows the
//! keyboard a phone would raise for that field.

use std::collections::HashMap;

use render_text::{Attrs, Buffer, Family, FontSystem, Metrics};

use render_api::{Key, KeyEvent, KeyModifiers};

use runtime_shared::primitives::text_input::{KeyboardKind, ReturnKey};

use crate::host::SoftKeyboard;
use crate::node::{KEYBOARD_HEIGHT, KEYBOARD_KEY_FONT_SIZE};
use crate::painter::Painter;

// ---------------------------------------------------------------------------
// Key vocabulary — shared across all skins
// ---------------------------------------------------------------------------

/// What a key press synthesizes. Translated to a [`KeyEvent`] by
/// [`action_to_key_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Insert a printable character.
    Character(char),
    Backspace,
    Enter,
    Space,
}

/// Translate an on-screen key into the same [`KeyEvent`] vocabulary
/// the host shell hands us for physical keys. Goes straight
/// into `Host::key`.
pub fn action_to_key_event(action: KeyAction) -> KeyEvent {
    let (key, text) = match action {
        KeyAction::Character(c) => (Key::Character, Some(c.to_string())),
        KeyAction::Space => (Key::Character, Some(" ".to_string())),
        KeyAction::Backspace => (Key::Backspace, None),
        KeyAction::Enter => (Key::Enter, None),
    };
    KeyEvent {
        key,
        text,
        modifiers: KeyModifiers::default(),
        pressed: true,
        code: action_code(action).to_string(),
        repeat: false,
    }
}

/// Web `KeyboardEvent.code` for an on-screen key — the physical key a
/// US-layout keyboard would use for the same action. Empty for
/// characters with no dedicated key (punctuation on a symbols page).
pub fn action_code(action: KeyAction) -> &'static str {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] = [
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
        "Digit9",
    ];
    match action {
        KeyAction::Character(c) if c.is_ascii_alphabetic() => {
            LETTERS[(c.to_ascii_lowercase() as u8 - b'a') as usize]
        }
        KeyAction::Character(c) if c.is_ascii_digit() => DIGITS[(c as u8 - b'0') as usize],
        KeyAction::Character(_) => "",
        KeyAction::Space => "Space",
        KeyAction::Backspace => "Backspace",
        KeyAction::Enter => "Enter",
    }
}

#[cfg(test)]
mod action_code_tests {
    use super::*;

    #[test]
    fn on_screen_keys_carry_physical_codes() {
        assert_eq!(action_code(KeyAction::Character('a')), "KeyA");
        assert_eq!(action_code(KeyAction::Character('Z')), "KeyZ");
        assert_eq!(action_code(KeyAction::Character('7')), "Digit7");
        assert_eq!(action_code(KeyAction::Character('?')), "");
        assert_eq!(action_code(KeyAction::Space), "Space");
        assert_eq!(action_code(KeyAction::Backspace), "Backspace");
        assert_eq!(action_code(KeyAction::Enter), "Enter");
        let ev = action_to_key_event(KeyAction::Character('w'));
        assert_eq!(ev.code, "KeyW");
        assert!(ev.pressed && !ev.repeat);
    }
}

#[cfg(test)]
mod rows_for_tests {
    use super::*;

    fn text_rows() -> Vec<Vec<KeySpec>> {
        vec![
            vec![letter('q', "q"), letter('w', "w")],
            vec![key("space", KeyAction::Space, 5.0), key("return", KeyAction::Enter, 2.0)],
        ]
    }

    fn labels(kb: SoftKeyboard) -> Vec<&'static str> {
        rows_for(text_rows(), kb).into_iter().flatten().map(|k| k.label).collect()
    }

    fn kb(kind: KeyboardKind, return_key: ReturnKey) -> SoftKeyboard {
        SoftKeyboard { kind, return_key, ..SoftKeyboard::default() }
    }

    #[test]
    fn default_keeps_the_skins_keyboard_and_labels_only_the_return_key() {
        assert_eq!(labels(SoftKeyboard::default()), ["q", "w", "space", "return"]);
        assert_eq!(labels(kb(KeyboardKind::Default, ReturnKey::Search)), ["q", "w", "space", "Search"]);
        for rk in ReturnKey::ALL {
            let want = return_label(rk).unwrap_or("return");
            for kind in KeyboardKind::ALL {
                assert!(labels(kb(kind, rk)).contains(&want), "{kind:?} {rk:?}");
            }
        }
    }

    #[test]
    fn number_kinds_get_a_digit_pad_with_their_extra_keys() {
        let pad = |extra: &[&'static str]| {
            let mut v = vec!["1", "2", "3", "4", "5", "6", "7", "8", "9"];
            v.extend_from_slice(extra);
            v.extend(["0", "⌫", "return"]);
            v
        };
        assert_eq!(labels(kb(KeyboardKind::Number, ReturnKey::Default)), pad(&[]));
        assert_eq!(labels(kb(KeyboardKind::Decimal, ReturnKey::Default)), pad(&["."]));
        assert_eq!(labels(kb(KeyboardKind::SignedDecimal, ReturnKey::Default)), pad(&["-", "."]));
        assert_eq!(labels(kb(KeyboardKind::Phone, ReturnKey::Default)), pad(&["+"]));
    }

    #[test]
    fn email_and_url_keep_the_row_width() {
        let width = |kind| rows_for(text_rows(), kb(kind, ReturnKey::Default))[1].iter().map(|k| k.width_units).sum::<f32>();
        assert_eq!(labels(kb(KeyboardKind::Email, ReturnKey::Default)), ["q", "w", "space", "@", ".", "return"]);
        assert_eq!(labels(kb(KeyboardKind::Url, ReturnKey::Default)), ["q", "w", ".", "/", "return"]);
        assert_eq!(width(KeyboardKind::Email), 7.0);
        assert_eq!(width(KeyboardKind::Url), 7.0);
    }

    #[test]
    fn a_skin_without_a_keyboard_draws_none() {
        assert!(rows_for(Vec::new(), kb(KeyboardKind::Number, ReturnKey::Go)).is_empty());
    }
}

/// A single keyboard key. `label` doubles as the glyph-buffer
/// cache key. `width_units` are relative widths within a row:
/// every letter key is 1.0, space is wider, backspace is ~1.5,
/// etc. The layout engine normalizes these to actual pixels.
pub struct KeySpec {
    pub label: &'static str,
    pub action: KeyAction,
    pub width_units: f32,
}

/// Convenience constructor for a letter key (width 1.0, action
/// = insert `c`).
pub fn letter(c: char, label: &'static str) -> KeySpec {
    KeySpec {
        label,
        action: KeyAction::Character(c),
        width_units: 1.0,
    }
}

const fn key(label: &'static str, action: KeyAction, width_units: f32) -> KeySpec {
    KeySpec { label, action, width_units }
}

/// The return key's label for a labelled [`ReturnKey`]; `None` for
/// `Default`, which keeps the skin's own label.
pub fn return_label(return_key: ReturnKey) -> Option<&'static str> {
    match return_key {
        ReturnKey::Default => None,
        ReturnKey::Next => Some("Next"),
        ReturnKey::Go => Some("Go"),
        ReturnKey::Done => Some("Done"),
        ReturnKey::Send => Some("Send"),
        ReturnKey::Search => Some("Search"),
    }
}

/// The rows to draw for `keyboard`, from the skin's text keyboard
/// `text_rows` (`Painter::keyboard_rows`). Shared by every skin so the
/// preview's keyboard follows the field the same way under each:
///
/// - `Number`, `Decimal`, `SignedDecimal`, `Phone`: a three-column digit
///   pad. Its bottom row holds the kind's extra keys (`.`; `-` and `.`;
///   `+`), `0`, backspace and the return key, so Enter still submits.
/// - `Email`: `@` and `.` beside a narrower space bar.
/// - `Url`: `.` and `/` where the space bar was (an address has no spaces).
/// - `Default`: the text keyboard as the skin draws it.
///
/// Every layout labels its Enter key by `return_key` ([`return_label`]),
/// or keeps the skin's label for `Default`. A skin with no rows draws no
/// keyboard, whatever the field.
pub fn rows_for(text_rows: Vec<Vec<KeySpec>>, keyboard: SoftKeyboard) -> Vec<Vec<KeySpec>> {
    if text_rows.is_empty() {
        return text_rows;
    }
    let skin_enter = text_rows
        .iter()
        .flatten()
        .find(|k| k.action == KeyAction::Enter)
        .map(|k| k.label)
        .unwrap_or("return");
    let enter_label = return_label(keyboard.return_key).unwrap_or(skin_enter);
    let digit = |c: char, label: &'static str| letter(c, label);
    let pad = |bottom: Vec<KeySpec>| {
        vec![
            vec![digit('1', "1"), digit('2', "2"), digit('3', "3")],
            vec![digit('4', "4"), digit('5', "5"), digit('6', "6")],
            vec![digit('7', "7"), digit('8', "8"), digit('9', "9")],
            bottom,
        ]
    };
    let backspace = || key("⌫", KeyAction::Backspace, 1.0);
    let enter = |w: f32| key(enter_label, KeyAction::Enter, w);
    match keyboard.kind {
        KeyboardKind::Number => pad(vec![digit('0', "0"), backspace(), enter(1.0)]),
        KeyboardKind::Decimal => pad(vec![digit('.', "."), digit('0', "0"), backspace(), enter(1.0)]),
        KeyboardKind::SignedDecimal => {
            pad(vec![digit('-', "-"), digit('.', "."), digit('0', "0"), backspace(), enter(1.0)])
        }
        KeyboardKind::Phone => pad(vec![digit('+', "+"), digit('0', "0"), backspace(), enter(1.0)]),
        KeyboardKind::Default | KeyboardKind::Email | KeyboardKind::Url => text_rows
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .flat_map(|k| match (k.action, keyboard.kind) {
                        (KeyAction::Enter, _) => vec![enter(k.width_units)],
                        (KeyAction::Space, KeyboardKind::Email) => vec![
                            key(k.label, KeyAction::Space, (k.width_units - 2.0).max(1.0)),
                            letter('@', "@"),
                            letter('.', "."),
                        ],
                        (KeyAction::Space, KeyboardKind::Url) => {
                            vec![letter('.', "."), key("/", KeyAction::Character('/'), (k.width_units - 1.0).max(1.0))]
                        }
                        _ => vec![k],
                    })
                    .collect()
            })
            .collect(),
    }
}

/// Every keyboard [`rows_for`] can produce, one per kind × return key.
fn every_keyboard() -> impl Iterator<Item = SoftKeyboard> {
    KeyboardKind::ALL.into_iter().flat_map(|kind| {
        ReturnKey::ALL.into_iter().map(move |return_key| SoftKeyboard { kind, return_key, ..SoftKeyboard::default() })
    })
}

/// Per-skin inter-key spacing knobs. The shared layout engine
/// uses these instead of hard-coding gaps so iOS and Android
/// (and any future skin) can each pack keys at its native
/// density.
pub struct LayoutMetrics {
    pub key_gap: f32,
    pub row_gap: f32,
    pub side_margin: f32,
    pub vert_margin: f32,
}

/// Construct text buffers for every label the given `skin`
/// can show. Caller stores the result on the host and re-uses
/// the buffers across frames. If the skin changes at runtime
/// (e.g. iOS↔Android flip), the host rebuilds.
pub fn build_glyph_cache(
    font_system: &mut FontSystem,
    skin: &dyn Painter,
) -> HashMap<&'static str, Buffer> {
    let mut cache = HashMap::new();
    // Every label any field's keyboard can show, so a focus change to a
    // number field finds its digits already shaped.
    let rows = every_keyboard().flat_map(|kb| rows_for(skin.keyboard_rows(), kb));
    for row in rows {
        for k in row {
            if cache.contains_key(k.label) {
                continue;
            }
            let mut buf = Buffer::new(
                font_system,
                Metrics::new(KEYBOARD_KEY_FONT_SIZE, KEYBOARD_KEY_FONT_SIZE * 1.2),
            );
            buf.set_text(
                font_system,
                k.label,
                &Attrs::new().family(Family::SansSerif),
            );
            cache.insert(k.label, buf);
        }
    }
    cache
}

// ---------------------------------------------------------------------------
// Geometry — shared layout engine
// ---------------------------------------------------------------------------

/// Outer rect of the keyboard at the given `slide` value, in
/// logical px. `slide` in `[0.0, 1.0]`: `1.0` = fully on-screen
/// at the bottom edge; `0.0` = fully off-screen below the
/// viewport. Returns `None` for a degenerate viewport.
pub fn keyboard_rect(viewport: (f32, f32), slide: f32) -> Option<(f32, f32, f32, f32)> {
    if viewport.0 <= 0.0 || viewport.1 <= 0.0 {
        return None;
    }
    let h = KEYBOARD_HEIGHT.min(viewport.1);
    let s = slide.clamp(0.0, 1.0);
    let y = viewport.1 - h + (1.0 - s) * h;
    Some((0.0, y, viewport.0, h))
}

/// A laid-out key with its absolute screen rect. Used by both
/// the paint path and the hit-tester so they agree exactly on
/// where each key sits.
pub struct LaidKey {
    pub label: &'static str,
    pub action: KeyAction,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Lay out the rows from `skin` into absolute rects within the
/// viewport. Each row of total `Σ width_units` is stretched to
/// fit the keyboard's content width. `slide` shifts the whole
/// keyboard down — anywhere in `[0.0, 1.0]`.
pub fn layout(
    skin: &dyn Painter,
    viewport: (f32, f32),
    slide: f32,
) -> (Option<(f32, f32, f32, f32)>, Vec<LaidKey>) {
    layout_for(skin, SoftKeyboard::default(), viewport, slide)
}

/// [`layout`] for the field's `keyboard` ([`rows_for`]).
pub fn layout_for(
    skin: &dyn Painter,
    keyboard: SoftKeyboard,
    viewport: (f32, f32),
    slide: f32,
) -> (Option<(f32, f32, f32, f32)>, Vec<LaidKey>) {
    let Some(kb_rect) = keyboard_rect(viewport, slide) else {
        return (None, Vec::new());
    };
    let (kb_x, kb_y, kb_w, kb_h) = kb_rect;
    let metrics = skin.keyboard_layout_metrics();
    let content_w = (kb_w - metrics.side_margin * 2.0).max(0.0);

    let rows = rows_for(skin.keyboard_rows(), keyboard);
    let row_count = rows.len() as f32;
    if row_count == 0.0 {
        return (Some(kb_rect), Vec::new());
    }
    let total_row_gap = metrics.row_gap * (row_count - 1.0).max(0.0);
    let avail = (kb_h - metrics.vert_margin * 2.0 - total_row_gap).max(0.0);
    let row_h = (avail / row_count).max(0.0);

    let mut out = Vec::with_capacity(rows.iter().map(|r| r.len()).sum());
    let mut y = kb_y + metrics.vert_margin;
    for row in rows {
        let total_units: f32 = row.iter().map(|k| k.width_units).sum();
        let key_count = row.len() as f32;
        let total_gap = metrics.key_gap * (key_count - 1.0).max(0.0);
        let unit_w = if total_units > 0.0 {
            (content_w - total_gap) / total_units
        } else {
            0.0
        };
        let mut x = kb_x + metrics.side_margin;
        for k in row {
            let w = unit_w * k.width_units;
            out.push(LaidKey {
                label: k.label,
                action: k.action,
                x,
                y,
                w,
                h: row_h,
            });
            x += w + metrics.key_gap;
        }
        y += row_h + metrics.row_gap;
    }
    (Some(kb_rect), out)
}

// ---------------------------------------------------------------------------
// Hit-test
// ---------------------------------------------------------------------------

/// Returns `(keyboard_rect, Option<key_action_at_point>)`. The
/// `keyboard_rect` is `None` if the keyboard isn't visible (no
/// viewport / degenerate size); otherwise the rect is always
/// returned so the host can know whether a press fell inside
/// the keyboard area at all (vs. landing on the app content
/// above it).
pub fn hit_test(
    skin: &dyn Painter,
    viewport: (f32, f32),
    slide: f32,
    point: (f32, f32),
) -> (Option<(f32, f32, f32, f32)>, Option<KeyAction>) {
    let (rect, key) = hit_test_for(skin, SoftKeyboard::default(), viewport, slide, point);
    (rect, key.map(|k| k.1))
}

/// [`hit_test`] for the field's `keyboard`, answering the key's label too
/// (for the press flash).
pub fn hit_test_for(
    skin: &dyn Painter,
    keyboard: SoftKeyboard,
    viewport: (f32, f32),
    slide: f32,
    point: (f32, f32),
) -> (Option<(f32, f32, f32, f32)>, Option<(&'static str, KeyAction)>) {
    let (kb_rect, keys) = layout_for(skin, keyboard, viewport, slide);
    let Some(rect) = kb_rect else {
        return (None, None);
    };
    let in_kb = point.0 >= rect.0
        && point.0 <= rect.0 + rect.2
        && point.1 >= rect.1
        && point.1 <= rect.1 + rect.3;
    if !in_kb {
        return (Some(rect), None);
    }
    for k in keys {
        if point.0 >= k.x && point.0 <= k.x + k.w && point.1 >= k.y && point.1 <= k.y + k.h {
            return (Some(rect), Some((k.label, k.action)));
        }
    }
    // Inside keyboard frame but in a gutter between keys — swallow
    // the event (don't let it reach the content beneath).
    (Some(rect), None)
}

// ---------------------------------------------------------------------------
// Paint — dispatches to the skin
// ---------------------------------------------------------------------------

/// Paint the keyboard overlay through `skin`. The layout engine
/// produces the rect + laid keys; the skin owns all the chrome
/// + label drawing. `pressed_label` is the label of a key
/// currently shown as pressed (for the brief tap-feedback
/// highlight); `None` if no key is held.
pub fn paint<'a>(
    skin: &dyn Painter,
    viewport: (f32, f32),
    slide: f32,
    pressed_label: Option<&'static str>,
    glyphs: &'a HashMap<&'static str, Buffer>,
    rects: &mut Vec<crate::pipeline::Instance>,
    texts: &mut Vec<crate::text::StagedText<'a>>,
) {
    paint_for(skin, SoftKeyboard::default(), viewport, slide, pressed_label, glyphs, rects, texts)
}

/// [`paint`] for the field's `keyboard` ([`rows_for`]).
#[allow(clippy::too_many_arguments)]
pub fn paint_for<'a>(
    skin: &dyn Painter,
    keyboard: SoftKeyboard,
    viewport: (f32, f32),
    slide: f32,
    pressed_label: Option<&'static str>,
    glyphs: &'a HashMap<&'static str, Buffer>,
    rects: &mut Vec<crate::pipeline::Instance>,
    texts: &mut Vec<crate::text::StagedText<'a>>,
) {
    let (kb_rect, keys) = layout_for(skin, keyboard, viewport, slide);
    let Some(rect) = kb_rect else { return };
    skin.paint_keyboard(rect, &keys, pressed_label, glyphs, rects, texts);
}
