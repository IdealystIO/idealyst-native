//! Selecting text by touch, and the edit menu over it, for every touch
//! host (the phone shells, a touchscreen under `host-winit`).
//!
//! - A long press ([`LONG_PRESS`], within [`LONG_PRESS_SLOP`]) on a text
//!   field or on read-only text the reader may select selects the word
//!   under the finger; moving on before lifting extends the selection by
//!   words. A double-tap in a field selects a word too (the multi-click
//!   count a mouse uses).
//! - A selection made by touch draws a handle at each end
//!   ([`crate::painter::Painter::paint_selection_handle`]). Dragging one
//!   moves that end while the other stays put; in read-only text it
//!   crosses into other selectable texts, as a mouse drag does.
//! - The edit menu ([`EditMenu`]) opens when the finger lifts after a
//!   long press, a double-tap or a handle drag, and on a second tap on
//!   a focused field's caret. Any other press, a scroll, an edit, or a
//!   command closes it ([`EditCommand::SelectAll`] keeps it open over the
//!   larger selection). The engine only says where the menu goes and
//!   which commands apply: the shell shows the platform's own menu
//!   (`UIEditMenuInteraction`, a floating `ActionMode`) through
//!   [`crate::Host::edit_menu`], with the platform's own words, and runs
//!   the chosen command with [`crate::Host::run_edit_command`].

use std::time::Duration;

use crate::pipeline::Instance as RectInstance;

/// How long a still finger is held before it selects: UIKit's and
/// Android's long-press default.
pub(crate) const LONG_PRESS: Duration = Duration::from_millis(500);

/// How far a finger may drift before a held press stops being a long
/// press (and becomes a scroll): a little more than a finger's jitter.
pub(crate) const LONG_PRESS_SLOP: f32 = 10.0;

/// How near a selection handle a finger must land to take it: half of
/// the 44 px touch target UIKit and Material ask for.
pub(crate) const HANDLE_HIT_RADIUS: f32 = 22.0;

/// The knob at a handle's end, and its stem's width, in the default
/// [`crate::painter::Painter::paint_selection_handle`].
pub(crate) const HANDLE_KNOB_RADIUS: f32 = 6.0;
pub(crate) const HANDLE_STEM_WIDTH: f32 = 2.0;

/// A command in the edit menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditCommand {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// The edit menu the engine wants shown: where (the selection's bounds,
/// or the caret's when nothing is selected, in logical px from the
/// window's top-left), and the commands that apply now, in the order a
/// platform menu lists them.
#[derive(Clone, Debug, PartialEq)]
pub struct EditMenu {
    pub rect: (f32, f32, f32, f32),
    pub commands: Vec<EditCommand>,
}

/// Which end of a selection a handle marks: `Start` comes first in
/// reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionEnd {
    Start,
    End,
}

/// Where the last frame drew the active selection (a focused field's, or
/// the read-only one), in window coordinates: each end's caret as
/// `[x, line top, line height]` (`None` when scrolled out of sight), and
/// the bounds of its highlight, or of the caret when nothing is selected.
/// The renderer fills it; touches on handles and the menu's placement
/// read it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct DrawnSelection {
    pub start: Option<[f32; 3]>,
    pub end: Option<[f32; 3]>,
    pub bounds: Option<(f32, f32, f32, f32)>,
}

impl DrawnSelection {
    /// Grow the bounds to take in `rect`.
    pub fn include(&mut self, rect: (f32, f32, f32, f32)) {
        self.bounds = Some(match self.bounds {
            None => rect,
            Some(b) => {
                let left = b.0.min(rect.0);
                let top = b.1.min(rect.1);
                let right = (b.0 + b.2).max(rect.0 + rect.2);
                let bottom = (b.1 + b.3).max(rect.1 + rect.3);
                (left, top, right - left, bottom - top)
            }
        });
    }

    /// The handle a finger at `at` lands on, nearest first.
    pub fn handle_at(&self, at: (f32, f32)) -> Option<SelectionEnd> {
        [(SelectionEnd::Start, self.start), (SelectionEnd::End, self.end)]
            .into_iter()
            .filter_map(|(end, caret)| caret.map(|c| (end, handle_distance(c, end, at))))
            .filter(|(_, d)| *d <= HANDLE_HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(end, _)| end)
    }
}

/// Where a handle's knob sits for a caret `[x, top, height]`: above the
/// start's line, below the end's, so the two never cover the selection.
pub(crate) fn knob_center(caret: [f32; 3], end: SelectionEnd) -> (f32, f32) {
    let [x, top, height] = caret;
    match end {
        SelectionEnd::Start => (x, top - HANDLE_KNOB_RADIUS),
        SelectionEnd::End => (x, top + height + HANDLE_KNOB_RADIUS),
    }
}

/// How far `at` is from the handle: from the nearest point of its stem
/// and knob, so a finger on the line or on the knob both take it.
fn handle_distance(caret: [f32; 3], end: SelectionEnd, at: (f32, f32)) -> f32 {
    let [x, top, height] = caret;
    let knob = knob_center(caret, end);
    let (lo, hi) = (top.min(knob.1), (top + height).max(knob.1));
    let dy = if at.1 < lo { lo - at.1 } else if at.1 > hi { at.1 - hi } else { 0.0 };
    let dx = at.0 - x;
    (dx * dx + dy * dy).sqrt()
}

/// Where a finger holding a handle points the selection's moving end:
/// the middle of the caret's line, offset from the finger by where it
/// first took the handle, so the end doesn't jump under the finger.
pub(crate) fn caret_mid(caret: [f32; 3]) -> (f32, f32) {
    (caret[0], caret[1] + caret[2] * 0.5)
}

/// The default handle: a stem the line's height at the caret, with a
/// round knob above the start's line or below the end's.
pub(crate) fn paint_default_handle(caret: [f32; 3], end: SelectionEnd, color: [f32; 4], rects: &mut Vec<RectInstance>) {
    let [x, top, height] = caret;
    rects.push(crate::widgets::rect_inst(
        x - HANDLE_STEM_WIDTH * 0.5,
        top,
        HANDLE_STEM_WIDTH,
        height,
        color,
        [0.0; 4],
        [0.0; 4],
        0.0,
    ));
    let (cx, cy) = knob_center(caret, end);
    let r = HANDLE_KNOB_RADIUS;
    rects.push(crate::widgets::rect_inst(cx - r, cy - r, r * 2.0, r * 2.0, color, [r; 4], [0.0; 4], 0.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARET: [f32; 3] = [100.0, 50.0, 20.0];

    #[test]
    fn a_handle_is_taken_on_its_line_or_its_knob_and_not_far_off() {
        let drawn = DrawnSelection { start: Some(CARET), end: None, bounds: None };
        assert_eq!(drawn.handle_at((100.0, 60.0)), Some(SelectionEnd::Start), "on the line");
        assert_eq!(drawn.handle_at((104.0, 44.0)), Some(SelectionEnd::Start), "on the knob above it");
        assert_eq!(drawn.handle_at((100.0 + HANDLE_HIT_RADIUS + 1.0, 60.0)), None, "beside it, past the radius");
    }

    #[test]
    fn the_nearer_handle_wins_when_both_are_in_reach() {
        let drawn = DrawnSelection { start: Some(CARET), end: Some([110.0, 50.0, 20.0]), bounds: None };
        assert_eq!(drawn.handle_at((109.0, 60.0)), Some(SelectionEnd::End));
        assert_eq!(drawn.handle_at((101.0, 60.0)), Some(SelectionEnd::Start));
    }

    #[test]
    fn bounds_grow_to_take_in_each_rect() {
        let mut drawn = DrawnSelection::default();
        drawn.include((10.0, 10.0, 5.0, 5.0));
        drawn.include((0.0, 20.0, 30.0, 4.0));
        assert_eq!(drawn.bounds, Some((0.0, 10.0, 30.0, 14.0)));
    }
}
