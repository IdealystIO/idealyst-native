use charts::{ChartHover, MarkBounds, Point};

const GAP: f32 = 12.0;
const MARGIN: f32 = 8.0;

/// The point to put the bubble beside, in the window's pixels: the middle of
/// a bar's right edge, or the mark itself.
pub fn anchor(hover: &ChartHover) -> Point {
    let hit = hover.entries[0];
    let local = match hit.bounds {
        MarkBounds::Rect(bar) => Point { x: bar.x + bar.w, y: bar.y + bar.h / 2.0 },
        _ => hit.position,
    };
    hover.at.to_viewport(local)
}

/// The bubble's top left corner. Past the right edge it moves to the other
/// side of the anchor. Up and down, it stops at the edge.
pub fn keep_on_screen(anchor: Point, bubble: (f32, f32), window: (f32, f32)) -> Point {
    let right = anchor.x + GAP;
    let left = anchor.x - GAP - bubble.0;
    let x = if right + bubble.0 + MARGIN > window.0 && left >= MARGIN {
        left
    } else {
        right.min((window.0 - bubble.0 - MARGIN).max(MARGIN))
    };
    let lowest = (window.1 - bubble.1 - MARGIN).max(MARGIN);
    Point { x, y: (anchor.y - bubble.1 / 2.0).clamp(MARGIN, lowest) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bubble_past_the_right_edge_moves_to_the_left() {
        let at = |x| keep_on_screen(Point { x, y: 100.0 }, (120.0, 40.0), (400.0, 300.0));
        assert_eq!(at(100.0), Point { x: 112.0, y: 80.0 });
        assert_eq!(at(380.0), Point { x: 248.0, y: 80.0 });
    }
}
