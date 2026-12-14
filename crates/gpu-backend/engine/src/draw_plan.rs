//! The order a layer's rects, pictures and texts draw in.
//!
//! The walk stages rects, texts and pictures (images and `graphics`
//! nodes) into separate lists, back to front. Each pipeline draws a
//! contiguous range, so a layer is drawn as a sequence of ranges that
//! interleaves them in the order they were staged: a picture staged
//! before a sibling's background draws under it, and one staged after
//! it draws over it. Drawing every picture after every rect put a
//! picture in a list over an absolutely positioned panel that came
//! after the list (idealyst #3093).

use std::ops::Range;

/// How much of a layer was staged when a picture was: everything staged
/// before it draws under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PaintSlot {
    /// Rects staged before it.
    pub(crate) rects: usize,
    /// Texts staged before it.
    pub(crate) texts: usize,
    /// Pictures (images and graphics together) staged before it: orders
    /// pictures staged with nothing between them.
    pub(crate) pictures: usize,
}

/// What a picture draws as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PictureDraw {
    /// One textured quad: its index in the frame's image draws.
    Quad(u32),
    /// Rects (a failed image's placeholder): a range of the frame's rect
    /// buffer.
    Rects(Range<u32>),
}

/// One draw of a layer's plan, as ranges of the frame's buffers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Rects(Range<u32>),
    Quads(Range<u32>),
    Texts(Range<usize>),
}

/// The draws for one layer.
///
/// - `rects`: the layer's staged rects, as a range of the frame's rect
///   buffer.
/// - `texts`: the layer's texts, as a range of the frame's texts.
/// - `text_barriers`: for each text, how many of the layer's rects were
///   staged before it. `None` for a layer that draws its texts over all
///   its rects and pictures.
/// - `pictures`: the layer's pictures in staging order.
pub(crate) fn plan(
    rects: Range<u32>,
    texts: Range<usize>,
    text_barriers: Option<&[usize]>,
    pictures: &[(PaintSlot, PictureDraw)],
) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    let mut push = |step: Step| {
        let merged = match (steps.last_mut(), &step) {
            (Some(Step::Rects(a)), Step::Rects(b)) if a.end == b.start => {
                a.end = b.end;
                true
            }
            (Some(Step::Quads(a)), Step::Quads(b)) if a.end == b.start => {
                a.end = b.end;
                true
            }
            (Some(Step::Texts(a)), Step::Texts(b)) if a.end == b.start => {
                a.end = b.end;
                true
            }
            _ => false,
        };
        let empty = match &step {
            Step::Rects(r) | Step::Quads(r) => r.is_empty(),
            Step::Texts(r) => r.is_empty(),
        };
        if !merged && !empty {
            steps.push(step);
        }
    };
    let barriers = text_barriers.unwrap_or(&[]);
    let staged_texts = barriers.len();
    // Rects drawn so far, as a count of the layer's staged rects.
    let mut drawn = 0usize;
    let mut rects_up_to = |to: usize, push: &mut dyn FnMut(Step)| {
        let to = to.min(rects.len());
        if to > drawn {
            push(Step::Rects(rects.start + drawn as u32..rects.start + to as u32));
            drawn = to;
        }
    };
    let (mut t, mut p) = (0usize, 0usize);
    loop {
        // A text goes first when it was staged before the next picture.
        let text_next = t < staged_texts && pictures.get(p).is_none_or(|(slot, _)| t < slot.texts);
        if text_next {
            rects_up_to(barriers[t], &mut push);
            push(Step::Texts(texts.start + t..texts.start + t + 1));
            t += 1;
        } else if let Some((slot, draw)) = pictures.get(p) {
            rects_up_to(slot.rects, &mut push);
            push(match draw {
                PictureDraw::Quad(i) => Step::Quads(*i..*i + 1),
                PictureDraw::Rects(r) => Step::Rects(r.clone()),
            });
            p += 1;
        } else {
            break;
        }
    }
    rects_up_to(usize::MAX, &mut push);
    // A layer without barriers, or texts past the last barrier, draw on top.
    push(Step::Texts(texts.start + staged_texts.min(texts.len())..texts.end));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(rects: usize, texts: usize, pictures: usize) -> PaintSlot {
        PaintSlot { rects, texts, pictures }
    }

    #[test]
    fn a_layer_with_nothing_but_rects_draws_them_in_one_range() {
        assert_eq!(plan(0..5, 0..0, Some(&[]), &[]), vec![Step::Rects(0..5)]);
    }

    /// idealyst #3093: an image in a list, then a later absolutely
    /// positioned dock: the dock's rects draw over the image.
    #[test]
    fn a_rect_staged_after_a_picture_draws_over_it() {
        // Rects 0..2: the list and the bubble; the image; rects 2..4: the dock.
        let steps = plan(0..4, 0..0, Some(&[]), &[(slot(2, 0, 0), PictureDraw::Quad(0))]);
        assert_eq!(steps, vec![Step::Rects(0..2), Step::Quads(0..1), Step::Rects(2..4)]);
    }

    #[test]
    fn texts_and_pictures_keep_their_staging_order() {
        // rect 0, text 0 (barrier 1), image (after text 0), rect 1, text 1 (barrier 2), image.
        let steps = plan(
            10..12,
            3..5,
            Some(&[1, 2]),
            &[(slot(1, 1, 0), PictureDraw::Quad(7)), (slot(2, 2, 1), PictureDraw::Quad(8))],
        );
        assert_eq!(
            steps,
            vec![
                Step::Rects(10..11),
                Step::Texts(3..4),
                Step::Quads(7..8),
                Step::Rects(11..12),
                Step::Texts(4..5),
                Step::Quads(8..9),
            ]
        );
    }

    #[test]
    fn a_text_staged_after_a_picture_at_the_same_barrier_draws_over_it() {
        let steps = plan(0..1, 0..1, Some(&[1]), &[(slot(1, 0, 0), PictureDraw::Quad(0))]);
        assert_eq!(steps, vec![Step::Rects(0..1), Step::Quads(0..1), Step::Texts(0..1)]);
    }

    #[test]
    fn neighbouring_pictures_and_a_placeholder_draw_in_order() {
        let steps = plan(
            0..2,
            0..0,
            Some(&[]),
            &[
                (slot(1, 0, 0), PictureDraw::Quad(0)),
                (slot(1, 0, 1), PictureDraw::Quad(1)),
                (slot(1, 0, 2), PictureDraw::Rects(9..11)),
            ],
        );
        assert_eq!(steps, vec![Step::Rects(0..1), Step::Quads(0..2), Step::Rects(9..11), Step::Rects(1..2)]);
    }

    #[test]
    fn a_layer_without_barriers_draws_its_texts_last() {
        let steps = plan(0..3, 0..2, None, &[(slot(1, 1, 0), PictureDraw::Quad(0))]);
        assert_eq!(steps, vec![Step::Rects(0..1), Step::Quads(0..1), Step::Rects(1..3), Step::Texts(0..2)]);
    }
}
