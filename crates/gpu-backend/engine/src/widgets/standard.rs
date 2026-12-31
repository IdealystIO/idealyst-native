//! The engine's own form widgets: what a skin that has no platform look
//! of its own draws (the default [`crate::Painter`] methods, so
//! [`crate::NativeSkin`] on a desktop window).
//!
//! These follow the author's style the way every other backend's native
//! controls do. The renderer draws a text field's box (fill, border,
//! corners, shadow) from its style like any view's, and these draw only
//! what sits inside it: the text, the placeholder and the caret, placed
//! in the field's content box (inside its border and padding). A field
//! the author leaves unstyled gets [`text_input_defaults`] underneath,
//! the counterpart of a browser's stylesheet for `<input>`. Toggles,
//! sliders and spinners draw a plain, neutral shape in their frame; an
//! author `background` tints the active part, as on the device skins.

use crate::text::TextBounds;
use render_text::Buffer;
use runtime_shared::{Color, Length, StyleRules, Tokenized};

use super::{rect_inst, rect_inst_rotated};
use crate::node::TEXT_INPUT_CARET_WIDTH;
use crate::pipeline::Instance as RectInstance;
use crate::painter::TextFieldPaint;
use crate::text::StagedText;

/// The accent an untinted toggle's ON track and slider fill use.
const ACCENT: [f32; 4] = [0.231, 0.443, 0.933, 1.0];
/// A text field's selection: the accent, translucent so the selected
/// text reads through it (the default `Painter::text_selection_color`).
pub const SELECTION: [f32; 4] = [ACCENT[0], ACCENT[1], ACCENT[2], 0.3];
/// A toggle's OFF track and a slider's empty track: a translucent gray
/// that reads on light and dark surfaces alike.
const TRACK: [f32; 4] = [0.5, 0.5, 0.52, 0.35];
/// Toggle and slider thumbs.
const THUMB: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
/// The thumb's hairline edge, so a white thumb holds its shape on a
/// white surface.
const THUMB_EDGE: [f32; 4] = [0.0, 0.0, 0.0, 0.18];
/// Inset of a toggle's thumb from its track.
const TOGGLE_THUMB_INSET: f32 = 2.0;
/// Slider track thickness and thumb diameter.
const SLIDER_TRACK: f32 = 4.0;
const SLIDER_THUMB: f32 = 20.0;
/// Spinner: an untinted one is a mid gray; bars, their size relative to
/// the spinner's diameter, and the faintest bar's alpha.
const SPINNER: [f32; 4] = [0.5, 0.5, 0.52, 1.0];
const SPINNER_BARS: usize = 8;
const SPINNER_BAR_WIDTH: f32 = 0.1;
const SPINNER_BAR_LENGTH: f32 = 0.28;
const SPINNER_ORBIT: f32 = 0.33;
const SPINNER_MIN_ALPHA: f32 = 0.25;
/// How much of the text color a placeholder keeps.
const PLACEHOLDER_ALPHA: f32 = 0.5;
/// An unstyled field's border, corner radius and padding.
const FIELD_BORDER: f32 = 1.0;
const FIELD_BORDER_COLOR: &str = "#8e8e9380";
const FIELD_RADIUS: f32 = 6.0;
const FIELD_PAD_V: f32 = 6.0;
const FIELD_PAD_H: f32 = 8.0;

/// The style an unstyled text input or text area starts from: a thin
/// border, rounded corners and padding. The author's style is merged on
/// top, so any field it sets wins.
pub fn text_input_defaults() -> StyleRules {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let border = Some(Tokenized::Literal(FIELD_BORDER));
    let color = Some(Tokenized::Literal(Color(FIELD_BORDER_COLOR.into())));
    StyleRules {
        border_top_width: border.clone(),
        border_right_width: border.clone(),
        border_bottom_width: border.clone(),
        border_left_width: border,
        border_top_color: color.clone(),
        border_right_color: color.clone(),
        border_bottom_color: color.clone(),
        border_left_color: color,
        border_top_left_radius: px(FIELD_RADIUS),
        border_top_right_radius: px(FIELD_RADIUS),
        border_bottom_left_radius: px(FIELD_RADIUS),
        border_bottom_right_radius: px(FIELD_RADIUS),
        padding_top: px(FIELD_PAD_V),
        padding_bottom: px(FIELD_PAD_V),
        padding_left: px(FIELD_PAD_H),
        padding_right: px(FIELD_PAD_H),
        ..Default::default()
    }
}

/// A text input's or text area's contents (see [`TextFieldPaint`]): the
/// selection highlight, the line or lines (the placeholder in a faded
/// text color), and on a focused field the caret on its line. A single
/// line sits centered in the content box, as a browser centers an
/// `<input>`'s line; a text area's lines start at its top, less how far
/// they are scrolled. The frame clips the text, the highlight and the
/// caret, so a line running past the padding, or scrolled out of the
/// box, still stops at the field's edge.
pub fn paint_text_field<'a>(paint: &TextFieldPaint<'a>, rects: &mut Vec<RectInstance>, texts: &mut Vec<StagedText<'a>>) {
    let (fx, fy, fw, fh) = paint.frame;
    let (cx, cy, cw, ch) = paint.content;
    let line_h = paint.buffer.metrics().line_height;
    let text_y = if paint.multiline { cy } else { cy + (ch - line_h) * 0.5 } + paint.text_offset_y;
    let text_x = cx + paint.text_offset_x;
    let (left, right) = (cx.max(fx), (cx + cw).min(fx + fw));
    for &[x, top, w, h] in &paint.selection {
        let (l, r) = ((text_x + x).max(left), (text_x + x + w).min(right));
        if let (true, Some((t, h))) = (r > l, paint.rows_in_frame(text_y + top, h)) {
            rects.push(rect_inst(l, t, r - l, h, paint.selection_color, [0.0; 4], [0.0; 4], 0.0));
        }
    }
    let color = if paint.is_placeholder {
        let c = paint.text_color;
        paint.placeholder_color.unwrap_or([c[0], c[1], c[2], c[3] * PLACEHOLDER_ALPHA])
    } else {
        paint.text_color
    };
    texts.push(StagedText {
        opacity: 1.0,
        buffer: paint.buffer,
        x: text_x,
        y: text_y,
        color,
        clip: TextBounds { left: left as i32, top: fy as i32, right: right as i32, bottom: (fy + fh) as i32 },
    });
    if paint.draw_caret {
        let [x, top, h] = paint.caret;
        // An empty field's caret waits where typing starts, not after
        // the placeholder.
        let caret_x = if paint.is_placeholder { cx } else { text_x + x };
        if let Some((t, h)) = paint.rows_in_frame(text_y + top, h) {
            rects.push(rect_inst(caret_x, t, TEXT_INPUT_CARET_WIDTH, h, paint.text_color, [0.0; 4], [0.0; 4], 0.0));
        }
    }
}

/// A text input's or text area's contents, inside `content` (its content
/// box, absolute): the line or lines, the placeholder in a faded text
/// color, and on a focused field the caret. A single line sits centered
/// in the content box, as a browser centers an `<input>`'s line; a text
/// area's lines start at its top. `frame` clips the text, so a line
/// running past the padding still stops at the field's edge.
#[allow(clippy::too_many_arguments)]
pub fn paint_text_input<'a>(
    frame: (f32, f32, f32, f32),
    content: (f32, f32, f32, f32),
    multiline: bool,
    draw_caret: bool,
    is_placeholder: bool,
    buffer: &'a Buffer,
    caret_x_local: f32,
    text_offset_x: f32,
    text_color: [f32; 4],
    rects: &mut Vec<RectInstance>,
    texts: &mut Vec<StagedText<'a>>,
) {
    let (fx, fy, fw, fh) = frame;
    let (cx, cy, cw, ch) = content;
    let line_h = buffer.metrics().line_height;
    let text_y = if multiline { cy } else { cy + (ch - line_h) * 0.5 };
    let text_x = cx + text_offset_x;
    let color = if is_placeholder {
        [text_color[0], text_color[1], text_color[2], text_color[3] * PLACEHOLDER_ALPHA]
    } else {
        text_color
    };
    texts.push(StagedText {
        buffer,
        opacity: 1.0,
        x: text_x,
        y: text_y,
        color,
        clip: TextBounds {
            left: cx.max(fx) as i32,
            top: fy as i32,
            right: (cx + cw).min(fx + fw) as i32,
            bottom: (fy + fh) as i32,
        },
    });
    if draw_caret {
        // An empty field's caret waits where typing starts, not after
        // the placeholder.
        let caret_x = if is_placeholder { cx } else { text_x + caret_x_local };
        rects.push(rect_inst(
            caret_x,
            text_y,
            TEXT_INPUT_CARET_WIDTH,
            line_h,
            text_color,
            [0.0; 4],
            [0.0; 4],
            0.0,
        ));
    }
}

/// A toggle: a pill track, `tint` (else the accent) when ON and gray
/// when OFF, with a round thumb at `t` (0 = OFF, 1 = ON).
pub fn paint_toggle(x: f32, y: f32, w: f32, h: f32, t: f32, tint: Option<[f32; 4]>, rects: &mut Vec<RectInstance>) {
    let t = t.clamp(0.0, 1.0);
    let on = tint.unwrap_or(ACCENT);
    let track: [f32; 4] = std::array::from_fn(|i| TRACK[i] + (on[i] - TRACK[i]) * t);
    rects.push(rect_inst(x, y, w, h, track, [h * 0.5; 4], [0.0; 4], 0.0));
    let d = (h - TOGGLE_THUMB_INSET * 2.0).max(0.0);
    let off_x = x + TOGGLE_THUMB_INSET;
    let on_x = x + w - TOGGLE_THUMB_INSET - d;
    let thumb_x = off_x + (on_x - off_x) * t;
    rects.push(rect_inst(thumb_x, y + TOGGLE_THUMB_INSET, d, d, THUMB, [d * 0.5; 4], THUMB_EDGE, 0.5));
}

/// A slider: a thin gray track across the frame, filled with `tint`
/// (else the accent) up to `value`, and a round thumb there.
#[allow(clippy::too_many_arguments)]
pub fn paint_slider(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    value: f32,
    min: f32,
    max: f32,
    tint: Option<[f32; 4]>,
    rects: &mut Vec<RectInstance>,
) {
    let inset = SLIDER_THUMB * 0.5;
    let track_x = x + inset;
    let track_w = (w - SLIDER_THUMB).max(0.0);
    let track_y = y + (h - SLIDER_TRACK) * 0.5;
    let t = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
    let r = [SLIDER_TRACK * 0.5; 4];
    rects.push(rect_inst(track_x, track_y, track_w, SLIDER_TRACK, TRACK, r, [0.0; 4], 0.0));
    if t > 0.0 {
        rects.push(rect_inst(track_x, track_y, track_w * t, SLIDER_TRACK, tint.unwrap_or(ACCENT), r, [0.0; 4], 0.0));
    }
    let thumb_x = track_x + track_w * t - inset;
    let thumb_y = y + (h - SLIDER_THUMB) * 0.5;
    rects.push(rect_inst(thumb_x, thumb_y, SLIDER_THUMB, SLIDER_THUMB, THUMB, [inset; 4], THUMB_EDGE, 0.5));
}

/// A spinner: a ring of capsule bars fading behind the leading one,
/// which `phase` (`0..1`) carries once around.
#[allow(clippy::too_many_arguments)]
pub fn paint_activity_indicator(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    phase: f32,
    tint: Option<[f32; 4]>,
    rects: &mut Vec<RectInstance>,
) {
    let d = w.min(h);
    if d <= 0.0 {
        return;
    }
    let base = tint.unwrap_or(SPINNER);
    let (cx, cy) = (x + w * 0.5, y + h * 0.5);
    let (bw, bh, orbit) = (d * SPINNER_BAR_WIDTH, d * SPINNER_BAR_LENGTH, d * SPINNER_ORBIT);
    let n = SPINNER_BARS as f32;
    for i in 0..SPINNER_BARS {
        let slot = i as f32;
        let angle = (phase - slot / n) * std::f32::consts::TAU;
        let (dx, dy) = (angle.sin() * orbit, -angle.cos() * orbit);
        let alpha = SPINNER_MIN_ALPHA + (1.0 - SPINNER_MIN_ALPHA) * (1.0 - slot / n);
        let color = [base[0], base[1], base[2], base[3] * alpha];
        rects.push(rect_inst_rotated(cx + dx - bw * 0.5, cy + dy - bh * 0.5, bw, bh, color, [bw * 0.5; 4], [0.0; 4], 0.0, angle));
    }
}
