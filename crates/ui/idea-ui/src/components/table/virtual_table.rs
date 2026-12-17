//! A virtualized [`Table`](super::Table): `Table(virtualized = Some(VirtualRows::new(…)))`.
//!
//! The rows are laid out on the framework's two-axis `virtual_grid`, which
//! mounts only the cells in view and holds the header row and the pinned
//! columns still at its edges (its frozen panes) while the rest scrolls
//! beneath them, on both axes. So a 100,000-row table builds about as many
//! cells as fit on screen, and frozen columns keep working with horizontal
//! scrolling.
//!
//! # Cell reuse
//!
//! The grid is built with a reusable renderer (`virtual_grid_recycled`):
//! as it scrolls, a cell that leaves is pointed at a row that enters, of the
//! same column, instead of being destroyed while another is built. Each body
//! cell reads its row through a memo — its style, tone, hover tint,
//! selection box and press all follow it. Content from [`VirtualRows::new`]
//! (built for one row) is rebuilt when the row changes, inside the kept box;
//! content from [`VirtualRows::reusing`] reads the row itself and is never
//! rebuilt, and nor is the text of [`VirtualRows::text`]. Header cells have
//! a reuse class of their own.
//!
//! A data update rebuilds `VirtualRows::new` content only for the rows it
//! changed: the rows' versions come from [`VirtualRows::row_version`], and
//! without it an update that only appends rows (the next page) keeps every
//! row before them — see [`VirtualRows::row_version`].
//!
//! # Where the rows come from
//!
//! A virtualized table's rows come from [`VirtualRows`], not from the
//! children block: the grid drops a cell that scrolls away and builds it
//! again when it comes back, and a built element can only be mounted once.
//! `cell(i, column)` is row `i`'s content for one column — the same
//! renderer [`TableCards`](super::TableCards) takes, so one source feeds
//! both forms. The header row is built from the column model
//! (`TableColumn::label`, with sort state from [`VirtualRows::sort`]).
//!
//! # Columns
//!
//! Every cell of a column is one width, and a row is one height, because
//! the grid places cells from per-column widths and per-row heights — the
//! content of cells that aren't mounted can't be measured. A column with a
//! `width` (or a live width from the width map) keeps it; every other
//! column shares the width the fixed ones leave, never below its
//! `min_width` (or [`COLUMN_RESIZE_MIN_PX`]) or above its `max_width`. A
//! `fill` column always shares: its width, saved or dragged, is its floor,
//! so it keeps taking the spare room and stays resizable. When the minimums
//! don't fit, the grid scrolls sideways.
//! Leading `ColumnPin::Left` columns (and the selection column) are frozen
//! at the left edge, trailing `ColumnPin::Right` ones at the right edge.
//!
//! # What it supports, and doesn't
//!
//! It is a table to assistive tech and locators: the grid takes the
//! `table` role, and the web grid gives each mounted row `role=row`
//! (`aria-rowindex`), the header cells `columnheader` and the rest `cell`
//! (`aria-colindex`), with `aria-rowcount` for the rows not mounted.
//!
//! The cell look is the same sheets' (`TableStyles::head_cell` /
//! `body_cell`, with the table's `styles` over them), as are density,
//! `variant`, the edge inset, frame slots, `selection` (select-all covers
//! every row, mounted or not), row tones, clickable rows (hover tints the
//! whole row), sort headers, resizable columns, `empty` and `scroller`.
//! The header cells select `head_edge: scrolled` while rows are scrolled
//! beneath the frozen header, from the grid's scroll report — the same
//! axis a `scroll_y` table's header selects.
//! [`VirtualRows`] also takes what the built grid's per-row and per-cell
//! wiring does there: `highlight_on_hover` (the hover tint without a
//! click), `hovered_row` (the row under the pointer, for content that
//! reacts to it), `column_styles` (a column's body-cell and `cell_inner`
//! overrides), `header_cell` (a column header's own content) and `hidden`
//! (rows folded in place, at no height).
//! `on_reorder` adds a frozen grip column and drag-to-reorder over row
//! indices, with autoscroll — see [`super::virtual_reorder`].
//! `on_column_reorder` moves a column by its header, with sideways
//! autoscroll — see [`super::virtual_column_reorder`]. Row groups
//! need every row mounted, so a virtualized table refuses
//! `on_group_reorder` and children with a panic naming the prop.
//!
//! Backends without a two-axis grid engine (Linux, Windows, terminal, the
//! CPU renderer, SSR) show the framework's unsupported-primitive
//! placeholder in place of the grid.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use dnd::Activation;
use runtime_core::primitives::virtual_grid::{virtual_grid_recycled, FrozenPanes, Scrollport, VirtualGridHandle};
use crate::components::typography::Typography;
use crate::typography_kind;
use runtime_core::{
    effect, memo, signal, tap, ui, Element, Length, Memo, Reactive, Ref, Signal, StyleApplication, StyleRules,
    TapRecognizer, Tokenized, TouchHandler, TouchPoint, VariantEnum, ViewHandle,
};

use super::columns::{live_width, ColumnResizeHandle};
use super::reorder::GRIP_COLUMN_WIDTH_PX;
use super::row_press::{row_drag_touch, row_press, RowMenu};
use super::scroller::detach_on_cleanup;
use super::select::{select_all_line, select_row_box_live};
use super::styles::{TableDivider, TableDrag, TableInteractive, TableRowHovered, TableSlotStyles, TableStyles};
use super::virtual_column_reorder::VirtualColumnReorder;
use super::virtual_reorder::VirtualReorder;
use super::cursor::{cell_axis, cursor_layer, reveal_span, CellGrid, CellMode, CellRef, Cursor};
use super::{
    added_column_growth, cell_text_children, select_cell_axes, side_inset, sort_indicator, CellTone, ColumnId,
    ColumnPin, ColumnWidths, InsetSide, RowId, RowTone, SortState, TableColumn, TableEmpty,
    TableInset, TableProps, TableVariant, COLUMN_RESIZE_MIN_PX, SELECT_COLUMN_WIDTH_PX,
};

/// Where a virtualized table's rows come from — see the module docs. Build
/// it with [`VirtualRows::new`] and chain the optional parts:
///
/// ```ignore
/// Table(
///     columns = columns,
///     virtualized = Some(
///         VirtualRows::new(
///             move || rows.get().len(),
///             move |i| rows.with(|r| r[i].id.clone().into()),
///             move |i, col| cell_for(i, col),
///         )
///         .on_row_click(move |i| open(i))
///         .on_end_reached(move || load_more()),
///     ),
///     selection = Some(picked),
///     max_height = Some(480.0),
/// )
/// ```
#[derive(Clone, runtime_core::Remote)]
pub struct VirtualRows {
    pub(super) count: Rc<dyn Fn() -> usize>,
    pub(super) id: Rc<dyn Fn(usize) -> RowId>,
    pub(super) cell: CellSource,
    pub(super) height: Option<f32>,
    pub(super) opacity: Option<Rc<dyn Fn(usize) -> f32>>,
    pub(super) opacity_transition: Option<runtime_core::Transition>,
    pub(super) tone: Option<Rc<dyn Fn(usize) -> RowTone>>,
    pub(super) on_row_click: Option<Rc<dyn Fn(usize)>>,
    pub(super) selectable: Option<Rc<dyn Fn(usize) -> bool>>,
    pub(super) sort: Option<Rc<dyn Fn(&ColumnId) -> Option<SortState>>>,
    pub(super) on_sort: Option<Rc<dyn Fn(&ColumnId, SortState)>>,
    pub(super) on_end_reached: Option<Rc<dyn Fn()>>,
    pub(super) end_threshold: f32,
    pub(super) on_row_menu: Option<Rc<dyn Fn(usize, TouchPoint)>>,
    pub(super) hover_tint: bool,
    pub(super) hovered: Option<Signal<Option<usize>>>,
    pub(super) column_styles: Option<Rc<dyn Fn(&ColumnId) -> Option<TableSlotStyles>>>,
    pub(super) header_cell: Option<Rc<dyn Fn(&ColumnId) -> Option<Element>>>,
    pub(super) hidden: Option<Rc<dyn Fn(usize) -> bool>>,
    pub(super) version: Option<Rc<dyn Fn(usize) -> u64>>,
    pub(super) card_max_cells: Option<usize>,
    pub(super) cell_empty: Option<Rc<dyn Fn(usize, &ColumnId) -> bool>>,
    pub(super) cell_caption: Option<Rc<dyn Fn(usize, &ColumnId) -> Option<String>>>,
}

/// Paint only, so a row cannot change the grid's measured cell geometry.
#[derive(Clone)]
pub(super) struct RowOpacity {
    read: Rc<dyn Fn(usize) -> f32>,
    transition: Option<runtime_core::Transition>,
}

impl RowOpacity {
    pub(super) fn apply(&self, i: usize, app: StyleApplication) -> StyleApplication {
        let alpha = (self.read)(i);
        app.with_inline_merged(StyleRules {
            opacity: Some(Tokenized::Literal(if alpha.is_nan() { 1.0 } else { alpha.clamp(0.0, 1.0) })),
            opacity_transition: self.transition,
            ..Default::default()
        })
    }
}

impl VirtualRows {
    pub(super) fn opacity_style(&self) -> Option<RowOpacity> {
        self.opacity.clone().map(|read| RowOpacity { read, transition: self.opacity_transition })
    }

    /// The rows: how many there are (read reactively — a closure over the
    /// app's rows signal), row `i`'s identity (what a selection holds and
    /// what keeps a row's cells across an insert), and row `i`'s content
    /// for one column.
    ///
    /// The content is built for one row, so when the grid points a cell at
    /// another row as it scrolls, the cell keeps its box and rebuilds the
    /// content. For text, [`Self::text`] skips that rebuild; for anything
    /// else, [`Self::reusing`] does.
    pub fn new(
        count: impl Fn() -> usize + 'static,
        id: impl Fn(usize) -> RowId + 'static,
        cell: impl Fn(usize, &ColumnId) -> Element + 'static,
    ) -> Self {
        Self::with_source(Rc::new(count), Rc::new(id), CellSource::Fixed(Rc::new(cell)))
    }

    /// [`Self::new`] with REUSABLE content: `cell(row, column)` is built once
    /// per cell and reads its row through `row` (a memo) — `rx!(name_of(row.get()))`
    /// — so as the grid scrolls, a cell that leaves is pointed at a row that
    /// enters and only what reads `row` updates; nothing is rebuilt. Read
    /// your rows' data reactively in it too: the cell is never rebuilt for a
    /// data change either.
    ///
    /// With [`Self::new`] the table still keeps each cell's box and rebuilds
    /// only your content when the row changes; this goes the rest of the way,
    /// and it is what keeps a fast flick through a large table smooth.
    ///
    /// ```ignore
    /// VirtualRows::reusing(
    ///     move || rows.with(|r| r.len()),
    ///     move |i| rows.with(|r| r[i].id.clone()),
    ///     move |row, col| match col.as_str() {
    ///         "name" => ui! { Typography(content = rx!(rows.with(|r| r[row.get()].name.clone()))) },
    ///         _ => ui! { Typography(content = rx!(rows.with(|r| r[row.get()].email.clone()))) },
    ///     },
    /// )
    /// ```
    pub fn reusing(
        count: impl Fn() -> usize + 'static,
        id: impl Fn(usize) -> RowId + 'static,
        cell: impl Fn(Memo<usize>, &ColumnId) -> Element + 'static,
    ) -> Self {
        Self::with_source(Rc::new(count), Rc::new(id), CellSource::Reusable(Rc::new(cell)))
    }

    /// [`Self::new`] for a table of text: `text(i, column)` is row `i`'s
    /// text in one column, drawn as a plain `Table`'s text cell (the body
    /// text style, the column's `align` and `truncate`). Each cell is
    /// built once: as the grid scrolls, a reused cell only changes its
    /// text. Read the rows reactively in `text`, and an edit to them
    /// updates the text in place too.
    ///
    /// ```ignore
    /// VirtualRows::text(
    ///     move || rows.with(|r| r.len()),
    ///     move |i| rows.with(|r| r[i].id.clone()),
    ///     move |i, col| rows.with(|r| match col.as_str() {
    ///         "name" => r[i].name.clone(),
    ///         _ => r[i].email.clone(),
    ///     }),
    /// )
    /// ```
    pub fn text(
        count: impl Fn() -> usize + 'static,
        id: impl Fn(usize) -> RowId + 'static,
        text: impl Fn(usize, &ColumnId) -> String + 'static,
    ) -> Self {
        Self::with_source(Rc::new(count), Rc::new(id), CellSource::Text(Rc::new(text)))
    }

    fn with_source(count: Rc<dyn Fn() -> usize>, id: Rc<dyn Fn(usize) -> RowId>, cell: CellSource) -> Self {
        Self {
            count,
            id,
            cell,
            height: None,
            opacity: None,
            opacity_transition: None,
            tone: None,
            on_row_click: None,
            selectable: None,
            sort: None,
            on_sort: None,
            on_end_reached: None,
            end_threshold: 0.0,
            on_row_menu: None,
            hover_tint: false,
            hovered: None,
            column_styles: None,
            header_cell: None,
            hidden: None,
            version: None,
            card_max_cells: None,
            cell_empty: None,
            cell_caption: None,
        }
    }

    /// Labelled cells a phone card shows before "+N more", when the table
    /// draws its rows as cards (`Table(cards_below = …)`): `TableCards`'
    /// `max_cells`. The grid ignores it.
    pub fn card_max_cells(mut self, cells: usize) -> Self {
        self.card_max_cells = Some(cells);
        self
    }

    /// Is row `i`'s value empty for this column? On a phone card the cell is
    /// then not drawn, rather than a label over a dash: `TableCards`'
    /// `cell_empty`. The grid ignores it.
    pub fn cell_empty(mut self, f: impl Fn(usize, &ColumnId) -> bool + 'static) -> Self {
        self.cell_empty = Some(Rc::new(f));
        self
    }

    /// Row `i`'s caption for a phone card's labelled cell, when it differs per
    /// row (`None` uses the column's label): `TableCards`' `cell_caption`. The
    /// grid ignores it.
    pub fn cell_caption(mut self, f: impl Fn(usize, &ColumnId) -> Option<String> + 'static) -> Self {
        self.cell_caption = Some(Rc::new(f));
        self
    }

    /// Row `i`'s content for one column as a phone card draws it: the same
    /// source the grid builds its cells from. A reusable cell gets a fixed
    /// row (a card is built for one row); a text cell is body text.
    pub(super) fn card_cell(&self) -> Rc<dyn Fn(usize, &ColumnId) -> Element> {
        match &self.cell {
            CellSource::Fixed(f) => f.clone(),
            CellSource::Reusable(f) => {
                let f = f.clone();
                Rc::new(move |i, col| f(memo(move || i), col))
            }
            CellSource::Text(f) => {
                let f = f.clone();
                Rc::new(move |i, col| {
                    let content = f(i, col);
                    ui! { Typography(content = content, kind = typography_kind::Body) }
                })
            }
        }
    }

    /// Every row's height, header included, in px. Defaults to a one-line
    /// row at the table's density, from the theme's cell padding and text
    /// line height.
    pub fn row_height(mut self, px: f32) -> Self {
        self.height = Some(px);
        self
    }

    /// Opacity of body row `i` (zero-based), clamped to 0..=1. Each mounted
    /// cell reads this reactively, including when reused for a different row.
    /// This affects paint only. Use [`Self::hidden`] to fold a row away.
    pub fn row_opacity(mut self, opacity: impl Fn(usize) -> f32 + 'static) -> Self {
        self.opacity = Some(Rc::new(opacity));
        self
    }

    /// Set the normal style transition for [`Self::row_opacity`] changes.
    pub fn row_opacity_transition(mut self, transition: runtime_core::Transition) -> Self {
        self.opacity_transition = Some(transition);
        self
    }

    /// Row `i`'s tint, as `TableRow(tone = …)`.
    pub fn tone(mut self, tone: impl Fn(usize) -> RowTone + 'static) -> Self {
        self.tone = Some(Rc::new(tone));
        self
    }

    /// Make every row clickable: the pointer cursor, a hover tint across
    /// the whole row, and `f(i)` on a press. A row's own controls (its
    /// selection box, a button in a cell) still take their own presses.
    pub fn on_row_click(mut self, f: impl Fn(usize) + 'static) -> Self {
        self.on_row_click = Some(Rc::new(f));
        self
    }

    /// Open row `i`'s menu: `f(i, point)` on a secondary press (right-click,
    /// two-finger click) or a hold (a long press, on touch), with the press
    /// point in window coordinates for anchoring the menu there. It shares
    /// the cells' press handler with [`Self::on_row_click`], so a hold opens
    /// the menu and not the row. A row's own controls keep their presses.
    pub fn on_row_menu(mut self, f: impl Fn(usize, TouchPoint) + 'static) -> Self {
        self.on_row_menu = Some(Rc::new(f));
        self
    }

    /// Tint the row under the pointer, as a clickable row is tinted, without
    /// making rows clickable (no pointer cursor, no press).
    pub fn highlight_on_hover(mut self) -> Self {
        self.hover_tint = true;
        self
    }

    /// Keep `hovered` at the index of the row under the pointer (`None`
    /// when it is over no row), for cell content that reacts to its row
    /// being hovered — a row's ⋯ shown only then:
    /// `rx!(hovered.get() == Some(row.get()) || menu_open.get())`. The
    /// app owns the signal; the table writes it.
    pub fn hovered_row(mut self, hovered: Signal<Option<usize>>) -> Self {
        self.hovered = Some(hovered);
        self
    }

    /// Per-column overrides of the body cells' slots, over the table's
    /// `styles`: `body_cell` (its padding, say) and `cell_inner` (a
    /// `flex_grow` that lets content span the cell). `None` for a column
    /// keeps the table's. A column's body cells share one row height, so
    /// keep vertical padding in step with [`Self::row_height`] or the
    /// table's `density`.
    pub fn column_styles(mut self, f: impl Fn(&ColumnId) -> Option<TableSlotStyles> + 'static) -> Self {
        self.column_styles = Some(Rc::new(f));
        self
    }

    /// A header cell's content in place of the column's label: a +
    /// button over the actions column, an icon. `None` for a column keeps
    /// its label (and its sort arrow). Called each time the cell is built,
    /// as the header scrolls sideways.
    pub fn header_cell(mut self, f: impl Fn(&ColumnId) -> Option<Element> + 'static) -> Self {
        self.header_cell = Some(Rc::new(f));
        self
    }

    /// Fold rows away in place: a row for which `hidden(i)` holds takes no
    /// height and draws nothing, and the rest close up — read reactively,
    /// so a fold is a signal write, with no change to the row count, the
    /// rows' identities or the scroll position above it. A type's units
    /// under its row, opened from a chevron on it, is the usual case.
    ///
    /// Not with `on_reorder`: a drag measures rows by one row height.
    pub fn hidden(mut self, f: impl Fn(usize) -> bool + 'static) -> Self {
        self.hidden = Some(Rc::new(f));
        self
    }

    /// Row `i`'s data version: a number that changes whenever row `i`'s
    /// data does — a revision counter, an `updated_at`. Read reactively.
    ///
    /// A cell built by [`Self::new`] is rebuilt when its row's version
    /// moves, and only then. Without it the table can't tell which row an
    /// update touched, so it rebuilds every mounted cell on any update to
    /// the rows, with one exception: the page `on_end_reached` asked for.
    /// An update that only adds rows at the end while that request is
    /// outstanding leaves the rows before it alone. Give a version when rows
    /// change in place often, or when the page a request brings can also
    /// carry edits to rows already shown.
    pub fn row_version(mut self, f: impl Fn(usize) -> u64 + 'static) -> Self {
        self.version = Some(Rc::new(f));
        self
    }

    /// Which rows `selection` may pick. Default: every row.
    pub fn selectable(mut self, f: impl Fn(usize) -> bool + 'static) -> Self {
        self.selectable = Some(Rc::new(f));
        self
    }

    /// Sort headers: `sort(column)` is `Some(state)` for a sortable column
    /// (read reactively, so the arrow follows the app's sort), and a press
    /// on its header calls `on_sort(column, state.next())`. The sorting
    /// itself is the app's.
    pub fn sort(
        mut self,
        sort: impl Fn(&ColumnId) -> Option<SortState> + 'static,
        on_sort: impl Fn(&ColumnId, SortState) + 'static,
    ) -> Self {
        self.sort = Some(Rc::new(sort));
        self.on_sort = Some(Rc::new(on_sort));
        self
    }

    /// Fetch the next page: called once as the reader comes within
    /// `threshold` px of the last row, and again after scrolling away and
    /// back. A screenful is the usual threshold.
    ///
    /// The end is also checked once the table is laid out and whenever the
    /// row count changes, so a page too short to scroll still asks for the
    /// next one, and a page that leaves the end in view asks again. A fetch
    /// that adds no rows does not.
    pub fn on_end_reached(mut self, threshold: f32, f: impl Fn() + 'static) -> Self {
        self.end_threshold = threshold.max(0.0);
        self.on_end_reached = Some(Rc::new(f));
        self
    }
}

/// How a body cell's content is built — see [`VirtualRows::new`],
/// [`VirtualRows::reusing`] and [`VirtualRows::text`].
#[derive(Clone)]
pub(super) enum CellSource {
    /// Built for one row; rebuilt when the cell is pointed at another.
    Fixed(Rc<dyn Fn(usize, &ColumnId) -> Element>),
    /// Built once, reading its row reactively.
    Reusable(Rc<dyn Fn(Memo<usize>, &ColumnId) -> Element>),
    /// The table's own text cell, built once, its text read per row.
    Text(Rc<dyn Fn(usize, &ColumnId) -> String>),
}

/// One column of the grid: a column the table adds (the reorder grip, the
/// selection boxes), or one of the author's.
#[derive(Clone)]
enum GridCol {
    Grip,
    Select,
    Author(TableColumn),
}

/// Split the column list into frozen bands: `(left, right)` frozen counts.
/// The added columns (grip, selection) and every LEADING `ColumnPin::Left`
/// column freeze at the left; every TRAILING `ColumnPin::Right` column at
/// the right.
///
/// # Panics
///
/// A pinned column that isn't in its edge run — a left pin after an
/// unpinned column — can't be frozen by the grid, which freezes the
/// columns at each END of the row.
fn frozen_columns(cols: &[GridCol]) -> (usize, usize) {
    let pin = |c: &GridCol| match c {
        GridCol::Grip | GridCol::Select => Some(ColumnPin::Left),
        GridCol::Author(c) => c.pinned,
    };
    let left = cols.iter().take_while(|c| pin(c) == Some(ColumnPin::Left)).count();
    let right = cols[left..].iter().rev().take_while(|c| pin(c) == Some(ColumnPin::Right)).count();
    for c in &cols[left..cols.len() - right] {
        if let GridCol::Author(c) = c {
            assert!(
                c.pinned.is_none(),
                "virtualized Table: column `{}` is pinned {:?} but not at that edge of the row — \
                 a virtualized table freezes the columns at each end, so put left-pinned columns \
                 first and right-pinned ones last",
                c.id.as_str(),
                c.pinned,
            );
        }
    }
    (left, right)
}

/// An author column's `(fixed, min, max)` for [`column_widths`], given its
/// live width (the width map's entry, else the spec's `width`). A column
/// with a live width keeps it — except a `fill` column, whose live width
/// is its FLOOR: it keeps taking the width the others leave, as on a plain
/// table (`columns.rs`), instead of becoming a fixed track that leaves the
/// rest of the row empty.
fn author_track(col: &TableColumn, live: Option<f32>) -> (Option<f32>, f32, f32) {
    let min = col.min_width.unwrap_or(COLUMN_RESIZE_MIN_PX);
    let (fixed, min) = match (col.fill, live) {
        (true, Some(w)) => (None, min.max(w)),
        (_, live) => (live, min),
    };
    let max = col.max_width.unwrap_or(f32::INFINITY).max(min);
    (fixed, min, max)
}

/// Column widths for a row `available` px wide, as CSS `minmax(min, 1fr)`
/// tracks: a column with a `fixed` width keeps it; the rest come out the
/// SAME width — whatever fills the row — held between their own `(min,
/// max)`. A column held at its max leaves the rest wider, one held at its
/// min leaves them narrower. When the minimums don't fit, every flexible
/// column takes its minimum (and the grid scrolls sideways).
fn column_widths(available: f32, cols: &[(Option<f32>, f32, f32)]) -> Vec<f32> {
    let fixed: f32 = cols.iter().filter_map(|c| c.0).sum();
    let room = available - fixed;
    let filled = |w: f32| -> f32 { cols.iter().filter(|c| c.0.is_none()).map(|c| w.clamp(c.1, c.2)).sum() };
    // `filled` grows with the common width, so bisect for the one that
    // fills the room. Below every minimum it is the minimums' sum.
    let (mut lo, mut hi) = (0.0_f32, room.max(0.0));
    if filled(lo) < room {
        for _ in 0..48 {
            let mid = (lo + hi) / 2.0;
            if filled(mid) < room { lo = mid } else { hi = mid }
        }
    }
    // Exact on the columns the bisected width leaves between their bounds:
    // they split what the held ones leave, so the row fills to the pixel.
    let free = |c: &&(Option<f32>, f32, f32)| c.0.is_none() && hi > c.1 && hi < c.2;
    let n_free = cols.iter().filter(free).count();
    let w = if n_free == 0 {
        hi
    } else {
        let held: f32 = cols.iter().filter(|c| c.0.is_none() && !free(c)).map(|c| hi.clamp(c.1, c.2)).sum();
        (room - held) / n_free as f32
    };
    cols.iter().map(|(f, min, max)| f.unwrap_or_else(|| w.clamp(*min, *max))).collect()
}

/// The height of a one-line row from the resolved cell and text sheets:
/// the cell's vertical padding and divider, plus the text's line height at
/// the OS text size the table mounts at (the line scales with its font,
/// under the text's `font_scale` cap, as the framework draws it). Read
/// untracked: the row height is fixed for the table's life, so a change of
/// the setting while it is mounted moves the text, not the rows, which the
/// cap keeps inside them.
fn one_line_height(cell: &StyleApplication, text: &StyleApplication) -> f32 {
    let px = |v: &Option<Tokenized<Length>>| match v.as_ref().map(|t| t.resolve()) {
        Some(Length::Px(v)) => v,
        _ => 0.0,
    };
    let c = runtime_core::resolve_style(cell);
    let t = runtime_core::resolve_style(text);
    let line = t
        .line_height
        .as_ref()
        .map(|l| l.resolve())
        .or_else(|| match t.font_size.as_ref().map(|f| f.resolve()) {
            Some(Length::Px(v)) => Some(v),
            _ => None,
        })
        .unwrap_or(0.0);
    let line = match t.font_size.as_ref().map(|f| f.resolve()) {
        Some(Length::Px(font)) if font > 0.0 => {
            let scaled = runtime_core::untrack(|| runtime_core::scaled_font_size(font, t.font_scale));
            line * scaled / font
        }
        _ => line,
    };
    let divider = c.border_bottom_width.as_ref().map(|w| w.resolve()).unwrap_or(0.0);
    px(&c.padding_top) + px(&c.padding_bottom) + line + divider
}

/// The grid's buffer above and below the visible rows, in viewport
/// extents per side — see where it's set.
const TABLE_OVERSCAN_Y: f32 = 0.5;

/// The grid's buffer past the visible columns, in viewport extents per
/// side: about one column of a desktop-width table, so the next column is
/// built when a sideways scroll starts. Kept small because every row the
/// reader scrolls to is built across every column in the window; the
/// grid mounts the rest as a sideways scroll reaches them.
const TABLE_OVERSCAN_X: f32 = 0.1;

/// Each row's id paired with the version of its data, after an update to
/// the rows read as `ids` (and the app's `versions`, from
/// [`VirtualRows::row_version`]) on the table's `generation`-th update.
///
/// With versions, a row's version is the app's. Without, every row takes
/// `generation`, since the table can't tell which row an update touched —
/// except for the page the table asked for (`page_requested`: an
/// `on_end_reached` call is outstanding): an update that only appends rows
/// then keeps the earlier rows' versions, every earlier id in place and the
/// list longer, so the next page landing rebuilds none of the rows on
/// screen. Any other append (the app adding a row on its own) may come
/// with edits to the rows above, which only a full rebuild shows.
fn row_versions(
    prev: &[(RowId, u64)],
    ids: Vec<RowId>,
    versions: Option<Vec<u64>>,
    generation: u64,
    page_requested: bool,
) -> Vec<(RowId, u64)> {
    if let Some(versions) = versions {
        return ids.into_iter().zip(versions).collect();
    }
    let appended =
        page_requested && ids.len() > prev.len() && prev.iter().zip(&ids).all(|((was, _), id)| was == id);
    ids.into_iter()
        .enumerate()
        .map(|(i, id)| {
            let v = if appended { prev.get(i).map_or(generation, |(_, v)| *v) } else { generation };
            (id, v)
        })
        .collect()
}

fn row_key(id: &RowId, version: u64, col: usize) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    version.hash(&mut h);
    col.hash(&mut h);
    h.finish()
}

/// Everything a cell needs, shared by every cell the grid mounts.
struct Shared {
    cols: Vec<GridCol>,
    frozen: (usize, usize),
    rows: VirtualRows,
    /// Each row's id, plus the version of the data its cells were built
    /// from — see [`row_versions`].
    items: Signal<Vec<(RowId, u64)>>,
    /// `on_end_reached` asked for a page that has not landed yet.
    page_requested: Rc<std::cell::Cell<bool>>,
    styles: TableSlotStyles,
    density: &'static str,
    plain: bool,
    inset_left: Reactive<TableInset>,
    inset_right: Reactive<TableInset>,
    selection: Option<Signal<BTreeSet<RowId>>>,
    select_row_label: Option<super::select::SelectRowLabel>,
    select_all: Option<runtime_core::Memo<Vec<RowId>>>,
    /// The row under the pointer and the row under a press: one signal for
    /// the whole table, since a row's cells mount independently and a
    /// signal created in one cell's scope would die with that cell.
    hovered: Signal<Option<usize>>,
    pressed: Signal<Option<usize>>,
    /// The grid's scroll offset and how far it can scroll sideways — what a
    /// plain table's frozen edges show by.
    scroll_x: Signal<(f32, f32)>,
    /// Whether rows have scrolled beneath the frozen header — the header
    /// cells' `head_edge` arm.
    head_scrolled: Signal<bool>,
    widths: Signal<ColumnWidths>,
    on_column_resize: Option<Rc<dyn Fn(ColumnId, Option<f32>)>>,
    /// Row reorder (`Table(on_reorder = …)`).
    reorder: Option<Rc<VirtualReorder>>,
    /// `Table(grip_on_hover = true)`: a row's grip shows while it is hovered.
    grip_on_hover: bool,
    /// `Table(drag_from_row = true)`: every body cell starts the reorder.
    drag_from_row: bool,
    /// Column `c`'s left edge in the scrollport now, for measuring a row
    /// drag from its row's corner. Set once the column widths are known.
    cell_left: RefCell<Option<Rc<dyn Fn(usize) -> f32>>>,
    /// Column reorder (`Table(on_column_reorder = …)`). Set once the
    /// column widths are known, before the grid mounts a cell.
    col_reorder: RefCell<Option<Rc<VirtualColumnReorder>>>,
    /// The current cell (`Table(cells = …)`).
    cursor: Option<Rc<Cursor>>,
}

impl Shared {
    /// `pinned` arm, and `pin_edge` for a frozen column: its inner edge
    /// draws only on the last frozen column of its side, and a plain
    /// table's only while columns are scrolled beneath it.
    fn frozen_axes(&self, col: usize, app: StyleApplication) -> StyleApplication {
        let (left, right) = self.frozen;
        let n = self.cols.len();
        let (arm, inner_edge, side) = if col < left {
            ("left", col + 1 == left, 0)
        } else if col >= n - right {
            ("right", col == n - right, 1)
        } else {
            return app;
        };
        let app = app.with("pinned", arm);
        if !inner_edge {
            return app.with("pin_edge", "interior");
        }
        if !self.plain {
            return app;
        }
        let (x, max) = self.scroll_x.get();
        let behind = if side == 0 { x > 0.5 } else { x < max - 0.5 };
        app.with("pin_edge", if behind { "shown" } else { "hidden" })
    }

    /// The edge inset on a row's first and last cell.
    fn inset(&self, col: usize, app: StyleApplication) -> StyleApplication {
        let app = if col == 0 { self.inset_left.get().apply(app, InsetSide::Left) } else { app };
        if col + 1 == self.cols.len() {
            self.inset_right.get().apply(app, InsetSide::Right)
        } else {
            app
        }
    }

    /// The app's overrides for an author column's body cells
    /// (`VirtualRows::column_styles`).
    fn column_styles(&self, col: usize) -> Option<TableSlotStyles> {
        match (&self.cols[col], self.rows.column_styles.as_ref()) {
            (GridCol::Author(c), Some(f)) => f(&c.id),
            _ => None,
        }
    }

    fn column_axes(&self, col: usize) -> (&'static str, &'static str, &'static str) {
        match &self.cols[col] {
            GridCol::Grip | GridCol::Select => ("center", "off", "icon"),
            GridCol::Author(c) => (
                c.align.as_variant_str(),
                if c.truncate { "on" } else { "off" },
                c.padding.as_variant_str(),
            ),
        }
    }
}

/// Build a virtualized table. `props.virtualized` has been taken out into
/// `rows`.
pub(super) fn virtual_table(mut props: TableProps, rows: VirtualRows) -> Element {
    assert!(
        !props.columns.is_empty(),
        "virtualized Table: `columns` is required — the grid sizes and labels its columns from them"
    );
    assert!(
        props.children.is_empty(),
        "virtualized Table: rows come from `VirtualRows`, not the children block (the header is \
         built from `columns`)"
    );
    assert!(
        props.row_drag.is_none() || props.on_reorder.is_some(),
        "virtualized Table: `row_drag` offers the reorder drag to a drag context, so it needs \
         `on_reorder`"
    );
    assert!(
        rows.hidden.is_none() || props.on_reorder.is_none(),
        "virtualized Table: `VirtualRows::hidden` can't be combined with `on_reorder` — a drag \
         measures rows by one row height, and a folded row has none"
    );
    assert!(
        props.on_group_reorder.is_none(),
        "virtualized Table: `on_group_reorder` needs row groups, which a virtualized table doesn't \
         have"
    );

    // With no `on_reorder` there is nothing to drag (`drag_from_row`'s docs).
    props.drag_from_row &= props.on_reorder.is_some();
    let mut cols: Vec<GridCol> = Vec::with_capacity(props.columns.len() + 2);
    if props.on_reorder.is_some() && !props.drag_from_row {
        cols.push(GridCol::Grip);
    }
    if props.selection.is_some() {
        cols.push(GridCol::Select);
    }
    cols.extend(props.columns.iter().cloned().map(GridCol::Author));
    let frozen = frozen_columns(&cols);

    // Each row's id and the version of the data its cells were built from
    // (`row_versions`): a cell is keyed, and its `VirtualRows::new` content
    // rebuilt, when its row's version moves — not when any row changes.
    //
    // Seeded with the first read rather than set by the effect's first run:
    // a write staged at build would leave the grid's first fill (same turn)
    // reading an empty list.
    let read_rows = {
        let (count, id, version) = (rows.count.clone(), rows.id.clone(), rows.version.clone());
        move || {
            let n = count();
            let ids: Vec<RowId> = (0..n).map(|i| id(i)).collect();
            let versions = version.as_ref().map(|v| (0..n).map(|i| v(i)).collect::<Vec<u64>>());
            (ids, versions)
        }
    };
    let items: Signal<Vec<(RowId, u64)>> = signal(runtime_core::untrack(|| {
        let (ids, versions) = read_rows();
        row_versions(&[], ids, versions, 0, false)
    }));
    // Set when `on_end_reached` asks for the next page; the update that
    // brings it (the first one that adds rows) uses it up.
    let page_requested = Rc::new(std::cell::Cell::new(false));
    {
        let generation = std::cell::Cell::new(0u64);
        let page_requested = page_requested.clone();
        let _ = effect(move || {
            let g = generation.get();
            let (ids, versions) = read_rows();
            // The first run only subscribes: `items` already holds it.
            if g > 0 {
                let grew = items.with_untracked(|prev| ids.len() > prev.len());
                let requested = page_requested.get();
                if grew {
                    page_requested.set(false);
                }
                let next = items.with_untracked(|prev| row_versions(prev, ids, versions, g, requested));
                items.set(next);
            }
            generation.set(g + 1);
        });
    }
    // The current cell (`Table(cells = …)`): the cursor reads the rows the
    // grid shows, so a row's place follows a reload.
    let cursor = props.cells.take().map(|cells| {
        let grid = VirtualCellGrid {
            columns: props.columns.iter().map(|c| c.id.clone()).filter(|c| cells.holds(c)).collect(),
            items,
            hidden: rows.hidden.clone(),
        };
        let cursor = Cursor::new(cells, Rc::new(grid));
        cursor.listen();
        cursor
    });
    let select_all = props.selection.map(|_| {
        let selectable = rows.selectable.clone();
        memo(move || {
            items.with(|v| {
                v.iter()
                    .enumerate()
                    .filter(|(i, _)| selectable.as_ref().is_none_or(|f| f(*i)))
                    .map(|(_, (id, _))| id.clone())
                    .collect::<Vec<RowId>>()
            })
        })
    });

    let density = props.density.as_variant_str();
    let plain = props.variant == TableVariant::Plain;
    let row_height = rows.height.unwrap_or_else(|| {
        let cell = TableStyles::body_cell()
            .overridden(props.styles.body_cell.as_ref())
            .into_style_application()
            .with("density", density);
        let text = TableStyles::body_text().overridden(props.styles.body_text.as_ref()).into_style_application();
        one_line_height(&cell, &text)
    });
    let inset_left = side_inset(&props.inset_left, &props.inset_x);
    let inset_right = side_inset(&props.inset_right, &props.inset_x);
    let widths = props.column_widths.unwrap_or_else(|| signal(ColumnWidths::new()));
    let viewport_w = signal(0.0f32);
    let handle: Rc<RefCell<Option<VirtualGridHandle>>> = Rc::new(RefCell::new(None));
    // The app's signal when it asked to read the hovered row
    // (`VirtualRows::hovered_row`), the table's own otherwise.
    let hovered = rows.hovered.unwrap_or_else(|| signal(None));
    let reorder = props.on_reorder.clone().map(|on_reorder| {
        let count: Rc<dyn Fn() -> usize> = Rc::new(move || items.with_untracked(|v| v.len()));
        VirtualReorder::new(
            reorder_keeping_hover(on_reorder, hovered),
            row_height,
            count,
            handle.clone(),
            props.row_drag.clone(),
            props.on_row_drag_start.clone(),
        )
    });
    let shared = Rc::new(Shared {
        cols,
        frozen,
        rows,
        items,
        page_requested,
        styles: props.styles.clone(),
        density,
        plain,
        inset_left,
        inset_right,
        selection: props.selection,
        select_row_label: props.select_row_label.clone(),
        select_all,
        hovered,
        pressed: signal(None),
        scroll_x: signal((0.0, 0.0)),
        head_scrolled: signal(false),
        widths,
        on_column_resize: props.on_column_resize.clone(),
        reorder,
        grip_on_hover: props.grip_on_hover,
        drag_from_row: props.drag_from_row,
        cell_left: RefCell::new(None),
        col_reorder: RefCell::new(None),
        cursor,
    });

    // Column widths: live entries (a resize drag) and fixed specs keep
    // theirs; the rest share the scrollport's width. The grid re-lays out
    // when any of these reads change.
    let col_widths = {
        let shared = shared.clone();
        let live: Vec<Option<runtime_core::Memo<Option<f32>>>> = shared
            .cols
            .iter()
            .map(|c| match c {
                GridCol::Author(c) => Some(live_width(shared.widths, c)),
                GridCol::Grip | GridCol::Select => None,
            })
            .collect();
        let lead_growth = {
            let inset = shared.inset_left.clone();
            move || added_column_growth(inset.get())
        };
        memo(move || {
            let specs: Vec<(Option<f32>, f32, f32)> = shared
                .cols
                .iter()
                .zip(&live)
                .enumerate()
                .map(|(i, (c, live))| match c {
                    GridCol::Grip | GridCol::Select => {
                        let base = if matches!(c, GridCol::Grip) { GRIP_COLUMN_WIDTH_PX } else { SELECT_COLUMN_WIDTH_PX };
                        let w = base + if i == 0 { lead_growth() } else { 0.0 };
                        (Some(w), w, w)
                    }
                    GridCol::Author(c) => author_track(c, live.as_ref().and_then(|m| m.get())),
                })
                .collect();
            column_widths(viewport_w.get(), &specs)
        })
    };

    if let Some(on_reorder) = props.on_column_reorder.clone() {
        let cols: Vec<Option<&TableColumn>> = shared
            .cols
            .iter()
            .map(|c| match c {
                GridCol::Author(c) => Some(c),
                GridCol::Grip | GridCol::Select => None,
            })
            .collect();
        let widths: Rc<dyn Fn() -> Vec<f32>> = Rc::new(move || runtime_core::untrack(|| col_widths.get()));
        *shared.col_reorder.borrow_mut() =
            Some(VirtualColumnReorder::new(&cols, shared.frozen, widths, handle.clone(), on_reorder));
    }

    if shared.drag_from_row {
        let (frozen, handle) = (shared.frozen, handle.clone());
        *shared.cell_left.borrow_mut() = Some(Rc::new(move |c| {
            let widths = runtime_core::untrack(|| col_widths.get());
            let (left, right) = frozen;
            let before: f32 = widths.iter().take(c).sum();
            if c < left {
                before
            } else if c + right >= widths.len() {
                let port = runtime_core::untrack(|| viewport_w.get());
                port - widths.iter().skip(c).sum::<f32>()
            } else {
                before - handle.borrow().as_ref().map_or(0.0, |h| h.scroll_offset().0)
            }
        }));
    }

    // What a `RowDrag`'s drag layer draws for a held row: the row again,
    // at the columns' widths, cut to the table's visible width. Weak: the
    // reorder state is one of `shared`'s fields.
    if let (Some(reorder), true) = (shared.reorder.as_ref(), props.row_drag.is_some()) {
        let weak = Rc::downgrade(&shared);
        reorder.set_preview(Rc::new(move |row| match weak.upgrade() {
            Some(shared) => {
                let widths = runtime_core::untrack(|| col_widths.get());
                let visible = runtime_core::untrack(|| viewport_w.get());
                row_preview(shared, row, widths, visible, row_height)
            }
            None => ui! { view() },
        }));
    }

    // The scrollport subscription lives exactly as long as the table: it
    // is filled at mount (`on_handle`) and dropped with the table's scope.
    let port_sub: Rc<RefCell<Option<runtime_core::LayoutSubscription>>> = Rc::new(RefCell::new(None));
    {
        let (port_sub, handle) = (port_sub.clone(), handle.clone());
        runtime_core::on_scope_drop(move || {
            drop(port_sub.borrow_mut().take());
            drop(handle.borrow_mut().take());
        });
    }
    if let Some(scroller) = props.scroller.clone() {
        let (handle, items, hidden) = (handle.clone(), shared.items, shared.rows.hidden.clone());
        let token = scroller.attach(Rc::new(move |id: &RowId| {
            let Some(r) = items.with_untracked(|v| v.iter().position(|(i, _)| i == id)) else { return };
            if let Some(h) = handle.borrow().as_ref() {
                // Under the frozen header: row `r` is grid row `r + 1`, whose
                // offset less the header's is the rows shown before it.
                let shown = match hidden.as_ref() {
                    Some(hidden) => runtime_core::untrack(|| (0..r).filter(|&i| !hidden(i)).count()),
                    None => r,
                };
                let (x, _) = h.scroll_offset();
                h.scroll_to(x, shown as f32 * row_height);
            }
        }));
        detach_on_cleanup(scroller, token);
    }

    // `on_end_reached`: armed while the reader is further than the threshold
    // from the last row, fired once on crossing it. Checked on every scroll,
    // when the scrollport is first measured or resized, and when the row
    // count changes, so a first page shorter than the viewport (nothing to
    // scroll) still asks for the next one. A changed count re-arms it: a
    // page that added rows may still leave the end in view, while a fetch
    // that added none leaves the count, and so the check, quiet. Nothing
    // runs before the scrollport is known: a 0-high viewport would read as
    // "near the end" of any short list.
    let end_armed = Rc::new(std::cell::Cell::new(true));
    // How many rows are folded away (`VirtualRows::hidden`): the content is
    // that many rows shorter. A memo, so a scroll reads it without walking
    // every row.
    let folded: Option<Memo<usize>> = shared.rows.hidden.clone().map(|hidden| {
        let items = shared.items;
        memo(move || (0..items.with(|v| v.len())).filter(|&i| hidden(i)).count())
    });
    let check_end: Rc<dyn Fn(f32, f32)> = {
        let (shared, end_armed) = (shared.clone(), end_armed.clone());
        Rc::new(move |y: f32, vh: f32| {
            let Some(f) = shared.rows.on_end_reached.as_ref() else { return };
            let count = shared.items.with_untracked(|v| v.len())
                - folded.map_or(0, |m| runtime_core::untrack(|| m.get()));
            let content_h = (count + 1) as f32 * row_height;
            let near = y + vh >= content_h - shared.rows.end_threshold;
            if near && end_armed.get() {
                end_armed.set(false);
                shared.page_requested.set(true);
                f();
            } else if !near {
                end_armed.set(true);
            }
        })
    };
    // Re-check against the live scroll position and scrollport.
    let recheck: Rc<dyn Fn()> = {
        let (handle, check_end) = (handle.clone(), check_end.clone());
        Rc::new(move || {
            let at = handle.borrow().as_ref().and_then(|h| h.scrollport().map(|p| (h.scroll_offset().1, p.height)));
            if let Some((y, vh)) = at {
                check_end(y, vh);
            }
        })
    };
    if shared.rows.on_end_reached.is_some() {
        let (items, end_armed, recheck) = (shared.items, end_armed.clone(), recheck.clone());
        let last = std::cell::Cell::new(None::<usize>);
        effect(move || {
            let n = items.with(|v| v.len());
            if last.replace(Some(n)).is_some_and(|was| was != n) {
                end_armed.set(true);
            }
            runtime_core::untrack(|| recheck());
        });
    }
    // The scrollport as the grid last reported it (`on_scrollport`). A
    // scroll reads this rather than asking the grid: on web that asks the
    // box's layout (and its computed borders), inside the scroll event and
    // after the grid's writes, which forces a second layout per scroll.
    let port_now: Rc<std::cell::Cell<Option<Scrollport>>> = Rc::new(std::cell::Cell::new(None));
    // The current cell moved by the keyboard scrolls into view: past the
    // frozen header and the frozen columns, by as little as it takes.
    if let Some(cursor) = shared.cursor.as_ref() {
        let (handle, port_now, frozen, items) = (handle.clone(), port_now.clone(), shared.frozen, shared.items);
        let hidden = shared.rows.hidden.clone();
        let col_ids: Vec<Option<ColumnId>> = shared
            .cols
            .iter()
            .map(|c| match c {
                GridCol::Author(c) => Some(c.id.clone()),
                GridCol::Grip | GridCol::Select => None,
            })
            .collect();
        cursor.set_reveal(Rc::new(move |cell: &CellRef| {
            let Some(c) = col_ids.iter().position(|id| id.as_ref() == Some(&cell.column)) else { return };
            let Some(r) = items.with_untracked(|v| v.iter().position(|(id, _)| *id == cell.row)) else { return };
            let Some(port) = port_now.get() else { return };
            let Some(h) = handle.borrow().clone() else { return };
            let widths = runtime_core::untrack(|| col_widths.get());
            let (x, y) = h.scroll_offset();
            let (left, right) = frozen;
            let nx = if c < left || c + right >= widths.len() {
                x
            } else {
                let start: f32 = widths[..c].iter().sum();
                let lead: f32 = widths[..left].iter().sum();
                let trail: f32 = widths[widths.len() - right..].iter().sum();
                reveal_span(x, start, widths[c], port.width, lead, trail)
            };
            // Grid row 0 is the frozen header: body row `r` starts one row
            // down, past the rows shown before it.
            let shown = match hidden.as_ref() {
                Some(hidden) => runtime_core::untrack(|| (0..r).filter(|&i| !hidden(i)).count()),
                None => r,
            };
            let ny = reveal_span(y, (shown + 1) as f32 * row_height, row_height, port.height, row_height, 0.0);
            if (nx, ny) != (x, y) {
                h.scroll_to(nx, ny);
            }
        }));
    }

    let on_scroll = {
        let (shared, port_now, check_end) = (shared.clone(), port_now.clone(), check_end.clone());
        move |x: f32, y: f32| {
            if let Some(r) = shared.reorder.as_ref() {
                r.scrolled(x, y);
            }
            if let Some(r) = shared.col_reorder.borrow().as_ref() {
                r.scrolled(x, y);
            }
            shared.head_scrolled.set(super::rows_scrolled_under_head(y));
            let port = port_now.get();
            let (vw, vh) = port.map_or((0.0, 0.0), |p| (p.width, p.height));
            let content_w: f32 = runtime_core::untrack(|| col_widths.with(|w| w.iter().sum()));
            let max_x = (content_w - vw).max(0.0);
            if shared.plain && shared.frozen != (0, 0) {
                shared.scroll_x.set((x, max_x));
            }
            if port.is_some() {
                check_end(y, vh);
            }
        }
    };

    // Cells are REUSED as the grid scrolls (`virtual_grid_recycled`): a
    // body cell that leaves is pointed at a row that enters, of the same
    // column (its reuse class) — its box, style and the parts of its content
    // that read the row follow; nothing is rebuilt. A header cell has a class
    // of its own, so it is never pointed at a body row.
    let reuse_class = |c: usize, r: usize| if r == 0 { u64::MAX - c as u64 } else { c as u64 };
    let test_id = props.test_id;
    let render = {
        let shared = shared.clone();
        move |at: runtime_core::ReadSignal<(usize, usize)>| {
            let (c, r) = runtime_core::untrack(|| at.get());
            let cell = if r == 0 {
                head_cell(&shared, c)
            } else {
                body_cell(&shared, c, memo(move || at.get().1 - 1))
            };
            // A grid measures and recycles the cell's one root. Tag the
            // view directly so a fragment cannot add a measurement box.
            if c == 0 {
                if let Some(id) = crate::testing::part(test_id, if r == 0 { "header" } else { "row" }) {
                    table::set_cell_test_id(&cell, id);
                }
            }
            cell
        }
    };
    let key = {
        let items = shared.items;
        move |c: usize, r: usize| {
            if r == 0 {
                return row_key(&RowId::from("\u{0}head"), 0, c);
            }
            items.with(|v| v.get(r - 1).map_or(u64::MAX - c as u64, |(id, g)| row_key(id, *g, c)))
        }
    };
    // Whether the table has no rows: the empty state shows, and the grid
    // holds only its header. A memo, so the styles below re-run when the
    // table empties or fills, not on every change to its rows.
    let no_rows = {
        let items = shared.items;
        memo(move || items.with(|v| v.is_empty()))
    };
    let cap = props.max_height;
    let grid_style = move || match cap {
        // Fit the rows, up to the cap: the grid reports its content size.
        Some(h) => StyleRules {
            flex_grow: Some(Tokenized::Literal(0.0)),
            flex_basis: Some(Tokenized::Literal(Length::Auto)),
            max_height: Some(Tokenized::Literal(Length::Px(h))),
            ..Default::default()
        },
        // Just the header: fit it, so the empty state (the grid's next
        // sibling) stands under the header, as the plain Table's empty
        // row does. Filling here would push it to the box's foot.
        None if no_rows.get() => StyleRules {
            flex_grow: Some(Tokenized::Literal(0.0)),
            flex_basis: Some(Tokenized::Literal(Length::Auto)),
            ..Default::default()
        },
        // Fill the bounded box the table sits in.
        None => StyleRules {
            flex_grow: Some(Tokenized::Literal(1.0)),
            flex_basis: Some(Tokenized::Literal(Length::Px(0.0))),
            min_height: Some(Tokenized::Literal(Length::Px(0.0))),
            ..Default::default()
        },
    };
    let count = shared.items;
    let n_cols = shared.cols.len();
    let grid = virtual_grid_recycled(
        move || n_cols,
        move || count.with(|v| v.len()) + 1,
        move |c| col_widths.with(|w| w.get(c).copied().unwrap_or(0.0)),
        {
            // A folded body row takes no height (grid row 0 is the header).
            let hidden = shared.rows.hidden.clone();
            move |r: usize| match hidden.as_ref() {
                Some(hidden) if r > 0 && hidden(r - 1) => 0.0,
                _ => row_height,
            }
        },
        key,
        reuse_class,
        render,
    )
    .frozen(FrozenPanes { top: 1, left: frozen.0, right: frozen.1, ..FrozenPanes::NONE })
    // Half a viewport of rows ahead, and barely any columns past the
    // sides. Two-axis overscan multiplies: each new row is built across
    // every column in the window, so columns mounted off screen to either
    // side cost a cell in every row a vertical scroll brings in, and every
    // table cell is a small styled subtree.
    .overscan_axes(TABLE_OVERSCAN_X, TABLE_OVERSCAN_Y)
    // A table to assistive tech and locators, as the non-virtual Table's
    // `<table>` is: the grid gives its rows `row`, its header cells
    // `columnheader` and the rest `cell`, with their indices.
    .a11y(runtime_core::AccessibilityProps { role: Some(runtime_core::Role::Table), ..Default::default() })
    .on_scroll(on_scroll)
    .on_handle({
        let (handle, port_sub) = (handle.clone(), port_sub.clone());
        move |h| {
            // The scrollport's width is what flexible columns share.
            let (check_end, at, port_now) = (check_end.clone(), handle.clone(), port_now.clone());
            *port_sub.borrow_mut() = Some(h.on_scrollport(move |p| {
                port_now.set(Some(p));
                viewport_w.set(p.width);
                let y = at.borrow().as_ref().map_or(0.0, |h| h.scroll_offset().1);
                check_end(y, p.height);
            }));
            *handle.borrow_mut() = Some(h);
        }
    })
    .style(grid_style)
    .build();

    let empty = props.empty.map(|empty| {
        let content = match empty {
            TableEmpty::Text(text) => {
                let style = TableStyles::body_text()
                    .overridden(props.styles.body_text.as_ref())
                    .into_style_application()
                    .with("text_tone", CellTone::Muted.as_variant_str());
                ui! { text(style = style) { text } }
            }
            TableEmpty::Content(content) => content,
        };
        let app = TableStyles::body_cell()
            .overridden(props.styles.body_cell.as_ref())
            .into_style_application()
            .with("density", density)
            .set_axis(TableDivider::Off);
        // Shown while there are no rows, collapsed to nothing otherwise —
        // not rebuilt, since an element empty state can only be mounted
        // once and the rows can come and go (a filter, a page still loading).
        let style = move || {
            if no_rows.get() {
                app.clone()
            } else {
                let zero = || Some(Tokenized::Literal(Length::Px(0.0)));
                app.clone().with_inline_merged(StyleRules {
                    max_height: zero(),
                    padding_top: zero(),
                    padding_bottom: zero(),
                    border_bottom_width: Some(Tokenized::Literal(0.0)),
                    overflow: Some(runtime_core::Overflow::Hidden),
                    ..Default::default()
                })
            }
        };
        (content, style)
    });
    let frame = TableStyles::frame()
        .overridden(props.styles.frame.as_ref())
        .into_style_application()
        .with("variant", props.variant.as_variant_str())
        .with("scroll", "fill");
    let header_slot = props.header_slot;
    let footer_slot = props.footer_slot;
    let frame_ref = shared.cursor.as_ref().map_or_else(Ref::new, |c| c.frame);
    crate::testing::tag(ui! {
        view(style = frame, bind = frame_ref) {
            header_slot
            grid
            if let Some((content, style)) = empty {
                view(style = style) { content }
            }
            footer_slot
        }
    }, test_id)
}

/// The style a grid cell starts from: its sheet with the table's override,
/// placed in the grid, at the table's density and variant, with its
/// column's alignment, truncation and padding.
fn cell_app(shared: &Shared, head: bool, col: usize) -> StyleApplication {
    let app = if head {
        TableStyles::head_cell()
            .overridden(shared.styles.head_cell.as_ref())
            .into_style_application()
            .with("sticky_header", "off")
    } else {
        let column = shared.column_styles(col);
        TableStyles::body_cell()
            .overridden(shared.styles.body_cell.as_ref())
            .overridden(column.as_ref().and_then(|c| c.body_cell.as_ref()))
            .into_style_application()
    };
    let (align, truncate, padding) = shared.column_axes(col);
    let app = select_cell_axes(app, None, align, truncate, padding)
        .with("placed", "grid")
        .with("density", shared.density)
        .with("variant", if shared.plain { "plain" } else { "framed" });
    // The cell fills its slot; the grid sets its size.
    app.with_inline_merged(StyleRules {
        width: Some(Tokenized::Literal(Length::Percent(100.0))),
        height: Some(Tokenized::Literal(Length::Percent(100.0))),
        ..Default::default()
    })
}

/// The row inside every cell, header and body alike, that places the
/// cell's content by its column's `align`. A body cell's takes its
/// column's override (`VirtualRows::column_styles`) too.
fn cell_inner(shared: &Shared, col: usize, head: bool) -> StyleApplication {
    let column = if head { None } else { shared.column_styles(col) };
    TableStyles::cell_inner()
        .overridden(shared.styles.cell_inner.as_ref())
        .overridden(column.as_ref().and_then(|c| c.cell_inner.as_ref()))
        .into_style_application()
        .with("align", shared.column_axes(col).0)
}

/// The header row's cell for grid column `col`.
fn head_cell(shared: &Rc<Shared>, col: usize) -> Element {
    let base = cell_app(shared, true, col);
    let column = match &shared.cols[col] {
        GridCol::Grip | GridCol::Select => {
            let content = match (&shared.cols[col], shared.selection, shared.select_all) {
                (GridCol::Select, Some(s), Some(all)) => Some(select_all_line(s, all, Reactive::Static(None))),
                _ => None,
            };
            let style = {
                let shared = shared.clone();
                move || super::head_edge(shared.inset(col, shared.frozen_axes(col, base.clone())), shared.head_scrolled.get())
            };
            // Inside the same `cell_inner` row the body cells use, so the
            // select-all box centres in its column exactly as the row boxes
            // do (straight in the column flex it sat at the start, 3.5px
            // left of them).
            let inner = cell_inner(shared, col, true);
            return ui! { view(style = style) { view(style = inner) { content } } };
        }
        GridCol::Author(c) => c.clone(),
    };
    let (align, truncate, _) = shared.column_axes(col);
    let sort: Option<Reactive<Option<SortState>>> = shared.rows.sort.as_ref().map(|f| {
        let (f, id) = (f.clone(), column.id.clone());
        Reactive::Dynamic(Rc::new(move || f(&id)))
    });
    // The app's own header content (`VirtualRows::header_cell`) replaces
    // the label and the sort arrow.
    let custom = shared.rows.header_cell.as_ref().and_then(|f| f(&column.id));
    let sortable = custom.is_none() && sort.as_ref().is_some_and(|s| s.get().is_some());
    let content = match custom {
        Some(content) => vec![content],
        None => {
            let mut content = cell_text_children(
                true,
                Reactive::Static(column.label.clone()),
                align,
                truncate,
                Reactive::Static(CellTone::None),
                &shared.styles,
            );
            if let (true, Some(sort)) = (sortable, sort.clone()) {
                content.push(sort_indicator(sort));
            }
            content
        }
    };
    let inner = cell_inner(shared, col, true);
    let anchor = column.resizable;
    let col_reorder = shared.col_reorder.borrow().clone();
    let style = {
        let (shared, col_reorder) = (shared.clone(), col_reorder.clone());
        move || {
            let app = shared.inset(col, shared.frozen_axes(col, base.clone()));
            let app = super::head_edge(app, shared.head_scrolled.get());
            let app = if sortable { app.set_axis(TableInteractive::On) } else { app };
            let app = if anchor { app.with("anchor", "on") } else { app };
            match col_reorder.as_ref() {
                Some(r) => r.drag_arm(col, app),
                None => app,
            }
        }
    };
    let press = match (sortable, sort, shared.rows.on_sort.clone()) {
        (true, Some(sort), Some(on_sort)) => {
            let id = column.id.clone();
            let press = tap(TapRecognizer::new(), move || on_sort(&id, sort.get().unwrap_or_default().next()));
            Some(Rc::new(move |ev: &runtime_core::TouchEvent| press(ev)) as runtime_core::TouchHandler)
        }
        _ => None,
    };
    // A movable column's header takes the column drag beside its sort tap:
    // both hear every event, and the tap's slop cancels it once the pointer
    // travels far enough to start the drag.
    let press = match col_reorder.as_ref().filter(|r| r.movable(col)) {
        Some(r) => {
            let drag = r.header_handler(col);
            Some(match press {
                Some(press) => Rc::new(move |ev: &runtime_core::TouchEvent| {
                    let (d, p) = (drag(ev), press(ev));
                    d.or(p)
                }) as runtime_core::TouchHandler,
                None => drag,
            })
        }
        None => press,
    };
    let cell_ref: Ref<ViewHandle> = Ref::new();
    if let Some(r) = col_reorder.as_ref() {
        r.bind_cell(col, cell_ref);
    }
    let heading_hovered = signal(false);
    let handle = column.resizable.then(|| {
        let on_resize = shared.on_column_resize.clone();
        ui! {
            ColumnResizeHandle(
                column = column.clone(),
                widths = shared.widths,
                cell = cell_ref.clone(),
                heading_hovered = heading_hovered,
                on_resize = on_resize,
            )
        }
    });
    let hover = move |entering: bool| heading_hovered.set(entering);
    match press {
        Some(press) => ui! {
            view(style = style, bind = cell_ref, on_hover = hover, on_touch = move |ev| press(ev)) {
                view(style = inner) { content }
                handle
            }
        },
        None => ui! {
            view(style = style, bind = cell_ref, on_hover = hover) {
                view(style = inner) { content }
                handle
            }
        },
    }
}

/// A body cell of grid column `col`, showing body row `row` — a memo, since
/// the grid reuses the cell for other rows as it scrolls. Everything that
/// varies by row reads it: the content, the selection box, the tone, the
/// hover tint, the press and, with reorder, the drag offset.
fn body_cell(shared: &Rc<Shared>, col: usize, row: Memo<usize>) -> Element {
    let base = cell_app(shared, false, col);
    let items = shared.items;
    let content: Element = match &shared.cols[col] {
        GridCol::Grip => grip_glyph(shared, row),
        GridCol::Select => match shared.selection {
            Some(selection) => {
                let selectable = shared.rows.selectable.clone();
                let id: Rc<dyn Fn() -> Option<RowId>> =
                    Rc::new(move || items.with(|v| v.get(row.get()).map(|(id, _)| id.clone())));
                let shown = {
                    let id = id.clone();
                    move || id().is_some() && selectable.as_ref().is_none_or(|f| f(row.get()))
                };
                // The box's accessible name is set once, when it is made:
                // rebuilt (keyed by the name) when the reused cell moves to
                // a row named differently. The checked state follows the
                // row without one.
                let label = shared.select_row_label.clone();
                let name = {
                    let id = id.clone();
                    move || id().map(|id| super::select::row_box_name(label.as_ref(), &id))
                };
                // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape
                runtime_core::switch(
                    move || if shown() { name() } else { None },
                    move |name: &Option<String>| match name {
                        Some(name) => select_row_box_live(selection, id.clone(), name.clone()),
                        None => ui! { view() },
                    },
                )
            }
            None => ui! { view() },
        },
        GridCol::Author(c) => match &shared.rows.cell {
            CellSource::Reusable(f) => f(row, &c.id),
            CellSource::Text(f) => {
                let (f, id) = (f.clone(), c.id.clone());
                let (align, truncate, _) = shared.column_axes(col);
                // Empty for a row past the end: the grid can ask in the turn
                // the rows shrink, before it drops the cell.
                let label = move || {
                    let r = row.get();
                    let live = items.with(|v| r < v.len());
                    live.then(|| f(r, &id))
                };
                let mut text = cell_text_children(
                    false,
                    Reactive::Dynamic(Rc::new(label)),
                    align,
                    truncate,
                    Reactive::Static(CellTone::None),
                    &shared.styles,
                );
                text.pop().unwrap_or_else(|| ui! { view() })
            }
            CellSource::Fixed(f) => {
                // Content built for one row: rebuilt when the cell is pointed
                // at another, or that row's version moves (`row_versions`) —
                // the cell's box around it is kept.
                let (f, id) = (f.clone(), c.id.clone());
                // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape
                runtime_core::switch(
                    move || {
                        let r = row.get();
                        (r, items.with(|v| v.get(r).map(|(_, g)| *g)))
                    },
                    move |&(r, version)| match version {
                        Some(_) => f(r, &id),
                        None => ui! { view() },
                    },
                )
            }
        },
    };
    let inner = cell_inner(shared, col, false);
    let tone = shared.rows.tone.clone();
    let opacity = shared.rows.opacity_style();
    let clickable = shared.rows.on_row_click.is_some();
    let tinted = clickable || shared.rows.hover_tint;
    let hidden = shared.rows.hidden.clone();
    // Whether THIS row is lit (hovered or pressed). The style reads this
    // memo, not the table-wide signals: a memo re-runs on every pointer move
    // but only re-runs the style when its own answer changes, so moving the
    // pointer one row restyles that row and the row it left — not every
    // mounted cell (each restyle also dirties the cell's layout on native).
    let lit = tinted.then(|| {
        let (hovered, pressed) = (shared.hovered, shared.pressed);
        memo(move || {
            let r = Some(row.get());
            hovered.get() == r || pressed.get() == r
        })
    });
    // The cell's own `cursor` axis (`TableCells::ring(false)` styles the
    // current cell here): a memo, so moving the current cell restyles the
    // cell it left and the one it reached. `None` for a column that can't
    // hold the cursor.
    let cursor_mode = match (shared.cursor.as_ref(), &shared.cols[col]) {
        (Some(cursor), GridCol::Author(c)) if cursor.holds(&c.id) => {
            let (cursor, column) = (cursor.clone(), c.id.clone());
            Some(memo(move || {
                let r = row.get();
                items.with(|v| v.get(r).map(|(id, _)| id.clone())).map_or(CellMode::Off, |id| cursor.mode(&id, &column))
            }))
        }
        _ => None,
    };
    let style = {
        let shared = shared.clone();
        move || {
            let app = shared.inset(col, shared.frozen_axes(col, base.clone()));
            let app = match cursor_mode {
                Some(mode) => app.set_axis(cell_axis(mode.get())),
                None => app,
            };
            let app = match tone.as_ref().map(|f| f(row.get())) {
                Some(t) if t != RowTone::None => app.set_axis(t),
                _ => app,
            };
            let app = match lit {
                None => app,
                Some(lit) => {
                    let app = if clickable { app.set_axis(TableInteractive::On) } else { app };
                    app.set_axis(TableRowHovered::from(lit.get()))
                }
            };
            // Read the position inside the style effect. Rebinding the cell
            // must unsubscribe from the old row even when content is reused.
            let app = match &opacity {
                Some(opacity) => opacity.apply(row.get(), app),
                None => app,
            };
            // A folded row (`VirtualRows::hidden`): its grid row has no
            // height, so the cell draws nothing — no padding, divider or
            // content spilling out of the empty row.
            let app = match hidden.as_ref() {
                Some(hidden) if hidden(row.get()) => {
                    let zero = || Some(Tokenized::Literal(Length::Px(0.0)));
                    app.with_inline_merged(StyleRules {
                        padding_top: zero(),
                        padding_bottom: zero(),
                        border_bottom_width: Some(Tokenized::Literal(0.0)),
                        overflow: Some(runtime_core::Overflow::Hidden),
                        ..Default::default()
                    })
                }
                _ => app,
            };
            // While a row is held or landing: it rides above the rest with
            // the hover tint (opaque), and the rows it crosses paint their
            // surface — with no background or opacity fade (see
            // `virtual_reorder`, "No fades").
            let app = match shared.col_reorder.borrow().as_ref() {
                Some(r) => r.drag_arm(col, app),
                None => app,
            };
            let Some(reorder) = shared.reorder.as_ref() else { return app };
            let app = match reorder.drag_arm(row.get()) {
                Some("lifted") => app.set_axis(TableDrag::Lifted).set_axis(TableRowHovered::On),
                Some(arm) => app.with("drag", arm),
                None => app,
            };
            reorder.hidden_while_ghosted(row.get(), reorder.quiet_fades(app))
        }
    };
    let cell_ref: Ref<ViewHandle> = Ref::new();
    if let Some(reorder) = shared.reorder.as_ref() {
        reorder.bind_cell(row, cell_ref);
    }
    if let Some(r) = shared.col_reorder.borrow().as_ref() {
        r.bind_cell(col, cell_ref);
    }
    let here = move || runtime_core::untrack(|| row.get());
    // The grip takes the drag; the other cells of a clickable row its press.
    let touch: Option<TouchHandler> = match (&shared.cols[col], shared.reorder.as_ref()) {
        (GridCol::Grip, Some(reorder)) => Some(reorder.grip_handler(row)),
        (GridCol::Grip, None) => None,
        (_, Some(reorder)) if shared.drag_from_row => Some(row_drag_cell(&shared, reorder, row, col)),
        _ => {
            let pressed = shared.pressed;
            let on_tap = cell_tap(shared, row, col);
            let on_menu = shared.rows.on_row_menu.clone().map(|f| Rc::new(move |at| f(here(), at)) as RowMenu);
            row_press(on_tap, on_menu, move |down| pressed.set(down.then(here)))
        }
    };
    // The current cell's ring, or its editor over the content.
    let layer = match (shared.cursor.as_ref(), &shared.cols[col]) {
        (Some(cursor), GridCol::Author(c)) if cursor.holds(&c.id) => Some(cursor_layer(
            cursor,
            c.id.clone(),
            move || {
                let r = row.get();
                items.with(|v| v.get(r).map(|(id, _)| (id.clone(), Some(r))))
            },
            &shared.styles,
        )),
        _ => None,
    };
    // The row under the pointer: for a clickable row's tint, and for a grip
    // revealed on hover.
    let tracks_hover = tinted
        || shared.rows.hovered.is_some()
        || (shared.reorder.is_some() && shared.grip_on_hover);
    let hover = tracks_hover.then(|| {
        let hovered = shared.hovered;
        Rc::new(move |entering: bool| {
            if entering {
                hovered.set(Some(here()));
            } else if hovered.peek() == Some(here()) {
                hovered.set(None);
            }
        }) as Rc<dyn Fn(bool)>
    });
    match (touch, hover) {
        (Some(touch), Some(hover)) => ui! {
            view(style = style, bind = cell_ref, on_hover = move |e| hover(e), on_touch = move |ev| touch(ev)) {
                view(style = inner) { content }
                layer
            }
        },
        (Some(touch), None) => ui! {
            view(style = style, bind = cell_ref, on_touch = move |ev| touch(ev)) {
                view(style = inner) { content }
                layer
            }
        },
        (None, Some(hover)) => ui! {
            view(style = style, bind = cell_ref, on_hover = move |e| hover(e)) {
                view(style = inner) { content }
                layer
            }
        },
        (None, None) => ui! {
            view(style = style, bind = cell_ref) {
                view(style = inner) { content }
                layer
            }
        },
    }
}

/// A grip cell's glyph: the plain table's, revealed on hover when the table
/// asks (`grip_on_hover`) — while its row is hovered or held, and always
/// where the primary pointer cannot hover.
fn grip_glyph(shared: &Shared, row: Memo<usize>) -> Element {
    // The grip's show/hide fade is off while a row is held or landing, like
    // the cells' (`virtual_reorder`, "No fades"): the grip at the held row's
    // old index belongs to the next row once it drops.
    let quiet: Option<Rc<dyn Fn() -> bool>> =
        shared.reorder.clone().map(|o| Rc::new(move || o.quiet()) as Rc<dyn Fn() -> bool>);
    let revealed: Option<Rc<dyn Fn() -> bool>> = shared.grip_on_hover.then(|| {
        let (hovered, reorder) = (shared.hovered, shared.reorder.clone());
        let pointer = runtime_core::primary_pointer();
        Rc::new(move || {
            let r = row.get();
            hovered.get() == Some(r)
                || reorder.as_ref().is_some_and(|o| o.is_held(r))
                || pointer.get() == runtime_core::PointerKind::Coarse
        }) as Rc<dyn Fn() -> bool>
    });
    super::grip_mark_revealed(revealed, quiet)
}

/// A body cell's tap: the row's click (`VirtualRows::on_row_click`) and,
/// with a current cell (`Table(cells = …)`), the cell's select-or-edit
/// first. A press on a column with an editor is the cell's alone: it never
/// also opens the row.
fn cell_tap(shared: &Rc<Shared>, row: Memo<usize>, col: usize) -> Option<Rc<dyn Fn()>> {
    let here = move || runtime_core::untrack(|| row.get());
    let click = shared.rows.on_row_click.clone().map(|cb| Rc::new(move || cb(here())) as Rc<dyn Fn()>);
    let (Some(cursor), GridCol::Author(c)) = (shared.cursor.clone(), &shared.cols[col]) else { return click };
    if !cursor.holds(&c.id) {
        return click;
    }
    let column = c.id.clone();
    let items = shared.items;
    Some(Rc::new(move || {
        let mut editable = false;
        if let Some(id) = items.with_untracked(|v| v.get(here()).map(|(id, _)| id.clone())) {
            editable = cursor.editable(&id, &column);
            cursor.press(CellRef { row: id, column: column.clone() });
        }
        if let (false, Some(click)) = (editable, click.as_ref()) {
            click();
        }
    }))
}

/// The cursor's view of a virtualized table: the author columns, and the
/// rows the grid shows.
struct VirtualCellGrid {
    columns: Vec<ColumnId>,
    items: Signal<Vec<(RowId, u64)>>,
    hidden: Option<Rc<dyn Fn(usize) -> bool>>,
}

impl CellGrid for VirtualCellGrid {
    fn columns(&self) -> Vec<ColumnId> {
        self.columns.clone()
    }
    fn len(&self) -> usize {
        self.items.with_untracked(|v| v.len())
    }
    fn row_id(&self, i: usize) -> Option<RowId> {
        self.items.with_untracked(|v| v.get(i).map(|(id, _)| id.clone()))
    }
    fn hidden(&self, i: usize) -> bool {
        self.hidden.as_ref().is_some_and(|h| runtime_core::untrack(|| h(i)))
    }
    fn index_of(&self, id: &RowId) -> Option<usize> {
        self.items.with_untracked(|v| v.iter().position(|(i, _)| i == id))
    }
}

/// A body cell's touch with `Table(drag_from_row = true)`: the row's press
/// (tap, menu) and the reorder drag in one handler ([`row_drag_touch`]).
/// With a mouse the drag picks the row up once it has moved the slop. On a
/// touch screen, where a vertical swipe must scroll, a hold opens the
/// row's menu and moving on from it picks the row up; with no menu the
/// hold itself picks it up.
fn row_drag_cell(shared: &Rc<Shared>, reorder: &Rc<VirtualReorder>, row: Memo<usize>, col: usize) -> TouchHandler {
    let here = move || runtime_core::untrack(|| row.get());
    let touch_first = runtime_core::platform().is_mobile();
    let gated = touch_first && shared.rows.on_row_menu.is_some();
    let activation = if touch_first && !gated { Activation::long_press() } else { Activation::immediate() };
    let arm: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let pressed = shared.pressed;
    let on_tap = cell_tap(shared, row, col);
    let on_menu = shared.rows.on_row_menu.clone().map(|f| {
        let arm = arm.clone();
        Rc::new(move |at| {
            f(here(), at);
            let arm = arm.borrow().clone();
            if let Some(arm) = arm {
                arm();
            }
        }) as RowMenu
    });
    let press = row_press(on_tap, on_menu, move |down| pressed.set(down.then(here)));
    let drag = Rc::new(RefCell::new(None));
    let touch = row_drag_touch(press, drag.clone(), gated, None);
    *arm.borrow_mut() = Some(touch.arm.clone());
    let cell_left = {
        let shared = shared.clone();
        Rc::new(move || shared.cell_left.borrow().as_ref().map_or(0.0, |f| f(col))) as Rc<dyn Fn() -> f32>
    };
    *drag.borrow_mut() = Some(reorder.drag_handler(row, activation, cell_left, touch.committed.clone()));
    touch.handler
}

/// Row `row` drawn on its own, for a [`RowDrag`](super::RowDrag)'s drag
/// layer: each column's cell at its width in `widths`, in the held row's
/// tint, lifted, and no wider than `visible` (the table's scrollport) — a
/// row of a table that scrolls sideways is carried as the part on show.
fn row_preview(shared: Rc<Shared>, row: usize, widths: Vec<f32>, visible: f32, row_height: f32) -> Element {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let total: f32 = widths.iter().sum();
    let width = if visible > 0.0 { total.min(visible) } else { total };
    let size = StyleRules { width: px(width), height: px(row_height), ..Default::default() };
    ui! {
        view(style = RowPreview().into_style_application().with_inline_merged(size)) {
            for col in 0..shared.cols.len() {
                preview_cell(&shared, row, col, widths.get(col).copied().unwrap_or(0.0), row_height)
            }
        }
    }
}

/// One cell of [`row_preview`]: column `col`'s content for `row`, in a box
/// `width` by `height`, in the held row's opaque tint.
fn preview_cell(shared: &Rc<Shared>, row: usize, col: usize, width: f32, height: f32) -> Element {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let content: Element = match &shared.cols[col] {
        GridCol::Grip => super::grip_mark_revealed(None, None),
        GridCol::Select => ui! { view() },
        GridCol::Author(c) => match &shared.rows.cell {
            CellSource::Reusable(f) => f(memo(move || row), &c.id),
            CellSource::Fixed(f) => f(row, &c.id),
            CellSource::Text(f) => {
                let (align, truncate, _) = shared.column_axes(col);
                let text = Reactive::Static(Some(f(row, &c.id)));
                let mut text = cell_text_children(false, text, align, truncate, Reactive::Static(CellTone::None), &shared.styles);
                text.pop().unwrap_or_else(|| ui! { view() })
            }
        },
    };
    let cell = shared.inset(col, cell_app(shared, false, col)).set_axis(TableRowHovered::On).set_axis(TableDivider::Off);
    let seat = StyleRules {
        width: px(width),
        height: px(height),
        flex_shrink: Some(Tokenized::Literal(0.0)),
        ..Default::default()
    };
    ui! {
        view(style = seat) {
            view(style = cell) {
                view(style = cell_inner(shared, col, false)) { content }
            }
        }
    }
}

runtime_core::stylesheet! {
    // The dragged row as the drag layer carries it: a strip cut from the
    // table, lifted off the page.
    RowPreview<crate::theme::IdeaThemeRef> {
        base(t) {
            flex_direction: runtime_core::FlexDirection::Row,
            overflow: runtime_core::Overflow::Hidden,
            background: t.color.surface(),
            border_radius: t.radius.md(),
            shadow: runtime_core::Shadow {
                x: 0.0,
                y: ROW_PREVIEW_SHADOW_Y,
                blur: ROW_PREVIEW_SHADOW_BLUR,
                color: t.effect.shadow(),
            },
        }
    }
}

/// The carried row's lift off the page.
const ROW_PREVIEW_SHADOW_Y: f32 = 4.0;
const ROW_PREVIEW_SHADOW_BLUR: f32 = 16.0;

/// `on_reorder`, followed by moving the hovered row to the slot the row
/// landed in. The table knows the hovered row by INDEX, and a drop puts
/// the dragged row (the one under the pointer) at another index with no
/// pointer event to say so: left alone, the grip and the tint show on
/// whichever row now holds the old index until the pointer leaves.
fn reorder_keeping_hover(
    on_reorder: Rc<dyn Fn(usize, usize)>,
    hovered: Signal<Option<usize>>,
) -> Rc<dyn Fn(usize, usize)> {
    Rc::new(move |from, to| {
        on_reorder(from, to);
        hovered.set(Some(to));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A virtualized table's rows are one fixed height, so a row must be
    /// tall enough for its text at the OS text size it mounts at: the line
    /// scales with the font under the cell text's 1.5× cap, padding stays.
    #[test]
    fn the_row_height_follows_the_text_size_under_the_cell_cap() {
        use runtime_shared::text_scale as ts;
        let height_at = |factor: f32| {
            ts::reset_text_scale_for_tests();
            ts::report_text_scale(ts::TextScaler::linear(factor));
            idea_theme::testing::with_test_world(|| {
                let cell = TableStyles::body_cell().into_style_application().with("density", "standard");
                let text = TableStyles::body_text().into_style_application();
                one_line_height(&cell, &text)
            })
        };
        let base = height_at(1.0);
        let grown = height_at(1.2);
        let capped = height_at(3.0);
        ts::reset_text_scale_for_tests();
        // body_text: 14px font, 20px line.
        assert!((grown - base - 20.0 * 0.2).abs() < 0.01, "1.2x grows the line by 4px: {base} -> {grown}");
        assert!((capped - base - 20.0 * 0.5).abs() < 0.01, "3x stops at the 1.5x cap: {base} -> {capped}");
    }

    /// The CrewForge report (11-19): after dropping row 3 on slot 7 the
    /// grip showed on the row that had moved up into index 3, because the
    /// hovered index was never told about the move.
    #[test]
    fn regression_the_hovered_row_follows_a_reordered_row_to_its_slot() {
        idea_theme::testing::with_test_world(|| {
            let hovered: Signal<Option<usize>> = signal(Some(3));
            let seen = Rc::new(std::cell::Cell::new(None));
            let out = seen.clone();
            let moved = reorder_keeping_hover(Rc::new(move |from, to| out.set(Some((from, to)))), hovered);
            moved(3, 7);
            idea_theme::testing::commit();
            assert_eq!(seen.get(), Some((3, 7)), "the app's callback still runs");
            assert_eq!(hovered.get(), Some(7), "the landed row is the hovered one");
        });
    }

    /// Fixed columns keep their width; the rest share the remainder
    /// equally; a capped column gives its surplus to the others.
    #[test]
    fn flexible_columns_share_the_width_the_fixed_ones_leave() {
        let w = column_widths(600.0, &[(Some(100.0), 100.0, 100.0), (None, 50.0, f32::INFINITY), (None, 50.0, f32::INFINITY)]);
        assert_eq!(w, vec![100.0, 250.0, 250.0]);
        let w = column_widths(600.0, &[(None, 50.0, 120.0), (None, 50.0, f32::INFINITY)]);
        assert_eq!(w, vec![120.0, 480.0], "the capped column's surplus goes to the other");
        let w = column_widths(600.0, &[(None, 48.0, f32::INFINITY), (None, 120.0, f32::INFINITY)]);
        assert_eq!(w, vec![300.0, 300.0], "different minimums, the same width once both fit");
        let w = column_widths(300.0, &[(None, 48.0, f32::INFINITY), (None, 200.0, f32::INFINITY)]);
        assert_eq!(w, vec![100.0, 200.0], "a column held at its minimum leaves the rest narrower");
    }

    /// When the minimums don't fit, every flexible column takes its minimum
    /// — the grid scrolls sideways rather than squeezing columns to nothing.
    #[test]
    fn columns_hold_their_minimum_when_the_row_is_too_narrow() {
        let w = column_widths(100.0, &[(Some(80.0), 80.0, 80.0), (None, 60.0, f32::INFINITY), (None, 70.0, 200.0)]);
        assert_eq!(w, vec![80.0, 60.0, 70.0]);
        let w = column_widths(0.0, &[(None, 60.0, f32::INFINITY)]);
        assert_eq!(w, vec![60.0], "before the scrollport is known");
    }

    /// A fill column's live width (a saved resize, or its `width`) is its
    /// floor, not a fixed width — the reported repro: a fill column at a
    /// saved 300 beside a 120 column, 1200 px of room.
    #[test]
    fn regression_a_fill_column_with_a_width_still_takes_the_spare_room() {
        let name = TableColumn::new("name").fill().min_width(200.0);
        let b = TableColumn::new("b").width(120.0);
        let tracks = [author_track(&name, Some(300.0)), author_track(&b, Some(120.0))];
        assert_eq!(tracks[0], (None, 300.0, f32::INFINITY), "the saved width is the floor");
        assert_eq!(column_widths(1200.0, &tracks), vec![1080.0, 120.0], "the row fills the table");
        // Narrower than the floor allows: the fill column holds its floor
        // and the grid scrolls sideways.
        assert_eq!(column_widths(350.0, &tracks), vec![300.0, 120.0]);
        // A non-fill column's live width stays exact.
        let plain = TableColumn::new("c").min_width(200.0);
        assert_eq!(author_track(&plain, Some(300.0)), (Some(300.0), 200.0, f32::INFINITY));
        // A floor above the cap lifts the cap rather than inverting the range.
        let capped = TableColumn::new("d").fill().max_width(250.0);
        assert_eq!(author_track(&capped, Some(300.0)), (None, 300.0, 300.0));
    }

    /// The requested page's append keeps the earlier rows' versions;
    /// anything else (an edit, a removal, an insert above, an append the
    /// table did not ask for) moves every row; app versions win.
    #[test]
    fn row_versions_keep_the_rows_a_requested_page_left_in_place() {
        let ids = |n: usize| (0..n).map(|i| RowId::from(format!("r{i}"))).collect::<Vec<_>>();
        let first = row_versions(&[], ids(2), None, 0, false);
        let appended = row_versions(&first, ids(4), None, 1, true);
        assert_eq!(appended.iter().map(|(_, v)| *v).collect::<Vec<_>>(), vec![0, 0, 1, 1]);
        let unasked = row_versions(&appended, ids(5), None, 2, false);
        assert!(unasked.iter().all(|(_, v)| *v == 2), "an append nobody asked for may carry edits: every row moves");
        let same = row_versions(&unasked, ids(5), None, 3, true);
        assert!(same.iter().all(|(_, v)| *v == 3), "same ids, same count: an edit, request or not");
        let mut above = ids(6);
        above.rotate_right(1);
        assert!(row_versions(&same, above, None, 4, true).iter().all(|(_, v)| *v == 4), "an insert above");
        let app = row_versions(&same, ids(2), Some(vec![7, 9]), 5, false);
        assert_eq!(app.iter().map(|(_, v)| *v).collect::<Vec<_>>(), vec![7, 9]);
    }

    fn col(id: &str, pin: Option<ColumnPin>) -> GridCol {
        let c = TableColumn::new(id);
        GridCol::Author(match pin {
            Some(p) => c.pinned(p),
            None => c,
        })
    }

    #[test]
    fn edge_pinned_columns_and_the_selection_column_freeze() {
        let cols = [GridCol::Select, col("a", Some(ColumnPin::Left)), col("b", None), col("c", Some(ColumnPin::Right))];
        assert_eq!(frozen_columns(&cols), (2, 1));
        assert_eq!(frozen_columns(&[col("a", None), col("b", None)]), (0, 0));
    }

    #[test]
    #[should_panic(expected = "pinned")]
    fn a_pinned_column_away_from_its_edge_is_refused() {
        frozen_columns(&[col("a", None), col("b", Some(ColumnPin::Left)), col("c", None)]);
    }
}
