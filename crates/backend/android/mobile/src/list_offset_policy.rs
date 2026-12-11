//! A `RecyclerView` list's exact scroll offset, in dp, from the rows' sizes.
//!
//! `RecyclerView.computeVerticalScrollOffset` is an estimate: the average
//! size of the rows laid out right now times the index of the first one. With
//! rows of different sizes it is wrong, so `scroll_to(y)` followed by
//! `scroll_offset()` did not give back `y`, and `on_scroll` reported a
//! position no other backend would. The other backends keep a prefix sum of
//! the row sizes (known, or measured with the estimate as a fallback) and
//! report the position in it; this module does the same over the sizes the
//! framework already tracks (`VirtualizerCallbacks::item_size`, which returns
//! a measured size once there is one).
//!
//! Positions are those of the rows' *decorated* boxes:
//! `RustGridSpacingDecoration` gives every row after the first its gap above
//! it, so row `r` (`r ≥ 1`) starts at `Σ size(q < r) + (r − 1) · gap` and the
//! reported offset is where the viewport's leading edge falls in that
//! content. A row is as tall as its tallest item, as in a `GridLayoutManager`.
//! `RustContentInsetDecoration` puts the list's start inset
//! (`ContentInset::start`) above the first row's items, so row 0's decorated
//! box is that much taller and every later row starts that much further on.

/// What a list's rows are made of.
pub(crate) struct Rows<'a> {
    /// Items in the list.
    pub count: usize,
    /// Items per row: the grid's live span count, 1 for a list.
    pub lanes: usize,
    /// The gap between rows along the scroll axis, in dp.
    pub gap: f32,
    /// The list's start inset, in dp: decoration above the first row.
    pub start_inset: f32,
    /// The main-axis size of item `i`, in dp.
    pub size: &'a dyn Fn(usize) -> f32,
}

impl Rows<'_> {
    fn lanes(&self) -> usize {
        self.lanes.max(1)
    }

    fn row_count(&self) -> usize {
        self.count.div_ceil(self.lanes())
    }

    fn row_size(&self, row: usize) -> f32 {
        let lanes = self.lanes();
        let first = row * lanes;
        (first..(first + lanes).min(self.count)).map(|i| (self.size)(i)).fold(0.0, f32::max)
    }
}

/// Row starts already summed, kept between calls: reading the offset on every
/// scroll frame would otherwise sum every row above the viewport each time.
/// Cleared when the data or a row's size changes.
#[derive(Default, Debug)]
pub(crate) struct RowStarts {
    lanes: usize,
    /// `starts[r]` is row `r`'s decorated leading edge, in dp.
    starts: Vec<f32>,
}

impl RowStarts {
    /// Forget the sums: the data or a size changed.
    pub fn invalidate(&mut self) {
        self.starts.clear();
    }

    /// Sum rows until `starts` covers row `row` (or `stop` returns true for
    /// the last start pushed), and return the index of the last start known.
    fn extend(&mut self, rows: &Rows, row: usize, stop: impl Fn(f32) -> bool) -> usize {
        if self.lanes != rows.lanes() {
            self.lanes = rows.lanes();
            self.starts.clear();
        }
        let last_row = rows.row_count().saturating_sub(1);
        let row = row.min(last_row);
        if self.starts.is_empty() {
            self.starts.push(0.0);
        }
        while self.starts.len() <= row {
            let prev = self.starts.len() - 1;
            if stop(self.starts[prev]) {
                break;
            }
            let gap = if prev == 0 { rows.start_inset } else { rows.gap };
            self.starts.push(self.starts[prev] + rows.row_size(prev) + gap);
        }
        (self.starts.len() - 1).min(row)
    }

    /// The scroll offset when item `first` is the first laid out and its
    /// decorated leading edge sits `leading` dp past the viewport's leading
    /// edge (negative once it has scrolled above it). Never below 0: an
    /// end-anchored list's short content is shifted down by its pad, which is
    /// not scroll range.
    pub fn offset(&mut self, rows: &Rows, first: usize, leading: f32) -> f32 {
        let row = first / rows.lanes();
        let row = self.extend(rows, row, |_| false);
        (self.starts.get(row).copied().unwrap_or(0.0) - leading).max(0.0)
    }

    /// The offset that puts item `index`'s row at the viewport's leading
    /// edge, just past the start inset, as `scroll_to_index` does on every
    /// backend (web's `scrollToIndex`, UIKit and AppKit's
    /// `ScrollPositionTop`). Row 0's decorated box holds the inset, so it
    /// reads 0; a later row's decorated start already counts the inset, which
    /// is taken back off so the row clears whatever the inset makes room for.
    /// The list clamps an offset past its end when it scrolls.
    pub fn index_offset(&mut self, rows: &Rows, index: usize) -> f32 {
        if rows.count == 0 {
            return 0.0;
        }
        let row = index.min(rows.count - 1) / rows.lanes();
        let row = self.extend(rows, row, |_| false);
        if row == 0 {
            return 0.0;
        }
        (self.starts[row] - rows.start_inset).max(0.0)
    }

    /// Where offset `y` falls: the first item of the row it lands in, and
    /// that row's decorated leading edge relative to the viewport's (0 or
    /// negative), for `scrollToPositionWithOffset`.
    pub fn locate(&mut self, rows: &Rows, y: f32) -> (usize, f32) {
        if rows.count == 0 {
            return (0, 0.0);
        }
        let y = y.max(0.0);
        // Sum until the start past `y`; the row before it holds `y`.
        let known = self.extend(rows, usize::MAX, |start| start > y);
        let row = (0..=known).rev().find(|&r| self.starts[r] <= y).unwrap_or(0);
        (row * rows.lanes(), self.starts[row] - y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<'a>(sizes: &'a [f32], lanes: usize, gap: f32, size: &'a dyn Fn(usize) -> f32) -> Rows<'a> {
        Rows { count: sizes.len(), lanes, gap, start_inset: 0.0, size }
    }

    /// REGRESSION (#902): with rows of mixed sizes, the offset is the sum of
    /// the sizes above the first row, not its index times an average.
    #[test]
    fn regression_mixed_row_sizes_give_the_exact_offset() {
        let sizes = [50.0, 120.0, 50.0, 30.0, 200.0];
        let size = |i: usize| sizes[i];
        let r = rows(&sizes, 1, 0.0, &size);
        let mut s = RowStarts::default();
        // Row 3 starts at 50 + 120 + 50 = 220; it sits 10dp above the top.
        assert_eq!(s.offset(&r, 3, -10.0), 230.0);
        // RecyclerView's estimate here: 3 rows × the 90dp average − (−10).
        assert_ne!(s.offset(&r, 3, -10.0), 3.0 * 90.0 + 10.0);
    }

    /// `scroll_to(y)` then `scroll_offset()`: `locate` puts the row holding
    /// `y` where `offset` reads `y` back, for every `y` in the content.
    #[test]
    fn regression_scroll_to_reads_back_its_own_offset() {
        let sizes = [50.0, 120.0, 50.0, 30.0, 200.0, 75.0];
        let size = |i: usize| sizes[i];
        for (lanes, gap) in [(1, 0.0), (1, 8.0), (2, 4.0), (3, -2.0)] {
            let r = rows(&sizes, lanes, gap, &size);
            let mut s = RowStarts::default();
            for y in [0.0, 1.0, 49.5, 50.0, 169.0, 170.0, 333.0, 400.0] {
                let (first, leading) = s.locate(&r, y);
                assert_eq!(first % lanes, 0, "a row's first item");
                assert!(leading <= 0.0);
                assert!((s.offset(&r, first, leading) - y).abs() < 1e-3, "lanes {lanes} gap {gap} y {y}");
            }
        }
    }

    #[test]
    fn gaps_sit_between_rows_and_grid_rows_take_their_tallest_item() {
        let sizes = [50.0, 80.0, 40.0, 10.0, 30.0];
        let size = |i: usize| sizes[i];
        let mut s = RowStarts::default();
        // Rows of two: [50, 80] → 80, [40, 10] → 40, [30].
        let r = rows(&sizes, 2, 6.0, &size);
        assert_eq!(s.offset(&r, 2, 0.0), 80.0, "row 1 starts with its gap: 80, not 86");
        assert_eq!(s.offset(&r, 4, 0.0), 80.0 + 6.0 + 40.0);
        assert_eq!(s.locate(&r, 85.0), (2, -5.0));
    }

    #[test]
    fn a_changed_span_or_size_is_summed_again() {
        let sizes = std::cell::RefCell::new(vec![50.0; 6]);
        let size = |i: usize| sizes.borrow()[i];
        let mut s = RowStarts::default();
        assert_eq!(s.offset(&Rows { count: 6, lanes: 1, gap: 0.0, start_inset: 0.0, size: &size }, 4, 0.0), 200.0);
        assert_eq!(s.offset(&Rows { count: 6, lanes: 2, gap: 0.0, start_inset: 0.0, size: &size }, 4, 0.0), 100.0, "span change");
        sizes.borrow_mut()[0] = 90.0;
        s.invalidate();
        assert_eq!(s.offset(&Rows { count: 6, lanes: 2, gap: 0.0, start_inset: 0.0, size: &size }, 4, 0.0), 140.0);
    }

    #[test]
    fn short_content_pad_and_past_the_end_clamp() {
        let sizes = [50.0, 50.0];
        let size = |i: usize| sizes[i];
        let r = rows(&sizes, 1, 0.0, &size);
        let mut s = RowStarts::default();
        assert_eq!(s.offset(&r, 0, 300.0), 0.0, "rows padded down read 0, not −300");
        assert_eq!(s.locate(&r, 10_000.0), (1, 50.0 - 10_000.0), "the last row; the toolkit clamps");
        assert_eq!(s.locate(&r, -5.0), (0, 0.0));
        let empty = Rows { count: 0, lanes: 1, gap: 0.0, start_inset: 0.0, size: &size };
        assert_eq!(s.locate(&empty, 30.0), (0, 0.0));
    }

    /// #2866: the start inset is decoration on row 0, so rows after it
    /// start that much further on, and offsets still read back.
    #[test]
    fn the_start_inset_is_part_of_row_zero() {
        let sizes = [50.0, 50.0, 50.0];
        let size = |i: usize| sizes[i];
        let r = Rows { count: 3, lanes: 1, gap: 4.0, start_inset: 30.0, size: &size };
        let mut s = RowStarts::default();
        assert_eq!(s.offset(&r, 0, 0.0), 0.0, "the top of the inset is offset 0");
        assert_eq!(s.offset(&r, 1, 0.0), 30.0 + 50.0, "row 1 starts past the inset and row 0");
        assert_eq!(s.offset(&r, 2, -10.0), 30.0 + 50.0 + 4.0 + 50.0 + 10.0);
        for y in [0.0, 29.0, 80.0, 100.0] {
            let (first, leading) = s.locate(&r, y);
            assert!((s.offset(&r, first, leading) - y).abs() < 1e-3, "y {y}");
        }
    }

    /// REGRESSION (#2902): `scroll_to_index` scrolled with `scrollToPosition`,
    /// which only brings the row into view, so a row below the viewport landed
    /// at the trailing edge. The target is the row's leading edge.
    #[test]
    fn regression_scroll_to_index_targets_the_rows_leading_edge() {
        let sizes = [50.0, 120.0, 50.0, 30.0, 200.0];
        let size = |i: usize| sizes[i];
        let r = rows(&sizes, 1, 0.0, &size);
        let mut s = RowStarts::default();
        assert_eq!(s.index_offset(&r, 0), 0.0);
        assert_eq!(s.index_offset(&r, 3), 220.0, "row 3 starts at 50 + 120 + 50");
        assert_eq!(s.index_offset(&r, 99), 250.0, "past the end: the last row");
    }

    /// With gaps, a start inset and lanes: the row lands just past the start
    /// inset (as on web, iOS and macOS), and an item resolves to its row.
    #[test]
    fn scroll_to_index_lands_past_the_start_inset_in_a_grid() {
        let sizes = [40.0; 6];
        let size = |i: usize| sizes[i];
        let r = Rows { count: 6, lanes: 2, gap: 8.0, start_inset: 30.0, size: &size };
        let mut s = RowStarts::default();
        assert_eq!(s.index_offset(&r, 1), 0.0, "row 0 sits at the inset already");
        // Row 1's decorated start: 40 + 30 (inset); less the inset → 40.
        assert_eq!(s.index_offset(&r, 2), 40.0);
        assert_eq!(s.index_offset(&r, 3), 40.0, "item 3 shares row 1");
        // Row 2: 40 + 30 + 40 + 8 = 118, less the inset → 88.
        assert_eq!(s.index_offset(&r, 5), 88.0);
        let empty = Rows { count: 0, lanes: 1, gap: 0.0, start_inset: 0.0, size: &size };
        assert_eq!(s.index_offset(&empty, 3), 0.0);
    }
}
