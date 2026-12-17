//! `table` — third-party Table SDK.
//!
//! Web emits real HTML `<table>` / `<thead>` / `<tbody>` / `<tr>` /
//! `<th>` / `<td>` so the browser's native table-layout algorithm
//! handles cross-row column alignment for free. Native (iOS / Android /
//! macOS / terminal / gpu / SSR) builds a single **CSS-grid**: every
//! row is flattened to its cells and the cells are parented directly
//! under one grid node whose `N` column tracks span all rows, giving
//! the same cross-row alignment the browser gives a real `<table>`.
//!
//! # Why this is an SDK and not a core primitive
//!
//! Web's `<table>` is a layout primitive with no native equivalent —
//! UITableView is a vertical list, Android RecyclerView the same,
//! macOS NSTableView is row-keyed. Putting a web-only-with-real-
//! behavior primitive in the framework would be a web capability
//! wearing a primitive's clothes. The SDK keeps that behavior
//! pluggable: web wires up a real `<table>` through the scene registry,
//! native composes a grid out of the framework's own layout primitives.
//!
//! # Rows a reactive region builds
//!
//! A table walks its rows once, at build, to resolve spans, column
//! tracks and row collapse, and native flattens them into one grid. A
//! keyed `for` over a signal or an `if` / `match` that reads one
//! ([`runtime_scene::is_region`]) builds its rows later, so the table
//! wraps the region's builds ([`map_region_rows`], over
//! [`runtime_scene::map_region_builds`]) and lowers each row as it is
//! built: spans resolved against the table's columns, collapse applied,
//! grid and role flags set on web, and on native the row turned into its
//! cells. A native grid with a region places every cell by column only
//! (`grid_column`, the row auto-placed), since a region's rows have no
//! row line to give. A row with a handle or a row style needs an
//! explicit row line, so it can't share a table with a region; the build
//! panics saying so. The row walks here ([`visit_rows`] and its kin) skip
//! regions: a caller stamping rows at build reaches region rows through
//! [`map_region_rows`] instead.
//!
//! A static `for` over a range with a one-node body is one repeat item
//! ([`Element::Many`]); the table, its rows and its sections expand it
//! (`glue::expand_repeats`) before reading their children.
//!
//! # Scroll-x mode & pinned columns
//!
//! `TableProps::scroll_x` restructures the table as
//! styled surface > horizontal scroller > columns: the author-style
//! surface (border/radius/background) stays put while the columns
//! scroll inside it, and the width strategy flips to "natural column
//! widths, floored at the scroller's width" (web: `min-width: 100%;
//! width: max-content` plus `border-collapse: separate` so cell
//! borders travel with sticky cells; native: a `min_width: 100%`
//! floor on the scroll content). A grid-column table with a `flex`
//! column is the exception on web: `width: 100%; min-width:
//! min-content`, so the flex column takes what the scroller leaves and
//! the table overflows only past its min-content width (an `fr` track's
//! max-content contribution is its whole content). Frozen columns are
//! pure STYLING on top:
//! a cell with `position: Sticky` + `left: 0` / `right: 0` pins inside
//! that scroller on every backend — the browser natively, native
//! through `runtime_shared::sticky` (which also raises pinned cells
//! above the content sliding beneath them). The SDK has no pin API of
//! its own; idea-ui's `TableCell(pinned = …)` axis is the author
//! surface.
//!
//! [`TableBound::on_scroll_edges`] reports which sides of the scroller
//! have columns scrolled out of view ([`ScrollEdges`]) — what a frozen
//! column needs to draw its edge only while content slides beneath it.
//! [`TableBound::on_viewport_width`] reports the scroller's visible width
//! — what content spanning the table (a group's band) is held to, so it
//! stays inside the screen with the columns scrolling beneath it.
//!
//! # Scroll-y mode & a pinned head
//!
//! `TableProps::scroll_y` makes the table own its VERTICAL scrolling too:
//! the rows scroll inside the table's own height, which the author bounds
//! on the table's style (`max_height`, `height`, or a flex fill — the
//! scroller shrinks to whatever the styled surface leaves it). With
//! `scroll_x` as well the rows' scroller is two-axis
//! ([`ScrollAxis::Both`](runtime_shared::ScrollAxis)), so frozen columns
//! keep pinning left/right while the rows scroll.
//!
//! The header rows — a [`table_head`] section, the table's first child —
//! lay out ABOVE the rows' scroller, outside the vertical scroll, so the
//! vertical scrollbar runs beside the body only, under the header (the
//! SPLIT HEAD, `split_head.rs`). The head is a strip of its own that keeps
//! the body's column tracks — each grid leads with a zero-height sizer row
//! the head measures and follows — and the body's horizontal scroll, in
//! both directions. On web the two `<table>`s sit in one `role="table"`
//! frame ([`TableFramePrim`]), each `role="presentation"` with its rows
//! and cells saying their roles, so assistive tech reads one table. A
//! `scroll_y` table without a head section keeps one scroller around all
//! its rows.
//!
//! # Grid columns
//!
//! A cell can size its column ([`TableCellProps::column`], a
//! [`ColumnTrack`]). `width` and `min_width` keep the auto-table sizing
//! described below. `flex` or `max_width` on any column switches the
//! table to explicit CSS grid columns on both lowerings — see
//! [`ColumnTrack`] for the column-to-track mapping. Native sets the
//! tracks on its grid; web keeps the `<table>` but makes it
//! `display: grid`, with its sections and rows `display: contents`, its
//! cells column flex boxes, explicit table roles, an explicit `<tbody>`
//! ([`TableBodyPrim`]) and, for a bound or styled row, the native row
//! backdrop.
//!
//! # Spans, footer sections, frame slots
//!
//! - [`TableCellProps::span`] ([`ColSpan`]) covers several columns:
//!   `colspan` on web (a `Rest` span resolved to a number before mount),
//!   a multi-track grid placement on native. A spanning native cell is
//!   carried in a [`CellMarker`] that [`table`] unwraps, and its
//!   presence switches the grid to explicit placement — the same switch a
//!   row proxy makes, for the same reason.
//! - [`table_foot`] is a footer section: `<tfoot>` on web; on native its
//!   rows flatten after every body row, wherever the section was written.
//! - [`table_head`] is a header section (`<thead>`); in a `scroll_y` table
//!   its rows are the pinned head (above).
//! - [`table_group`] is a group of body rows — its own `<tbody
//!   role="rowgroup">` on web, named by its label, so assistive tech
//!   announces the grouping; on native its rows lay out in place.
//! - [`set_row_collapsed`] collapses a row in place while a live flag
//!   holds: every cell clipped to zero height, no padding or divider (on
//!   an auto-layout web `<table>`, whose cells ignore `max-height`, each
//!   cell's content sits in a clip block, [`TableCellClipPrim`]).
//! - [`TableProps::header_slot`] / [`TableProps::footer_slot`] put
//!   content inside the styled surface but outside the horizontal
//!   scroller.
//!
//! # The author style never lands on the `<table>`
//!
//! On web, `.with_style(...)` styles a SURFACE view wrapped around the
//! `<table>` (the scroller sits between them in scroll-x mode), never the
//! `<table>` node: its `border-collapse: collapse` reset makes the browser
//! ignore `border-radius`, so a rounded frame drew square. Native already
//! styles an outer view around the grid, so both lowerings carry the
//! author style on the same node. An unstyled plain table stays a bare
//! `<table>`.
//!
//! # Row proxies (drag & drop geometry)
//!
//! A dissolved row has no node of its own, which made row-level
//! geometry (drop targeting, row frames) inexpressible. [`bind_row`]
//! fixes that: on web it hands out the real `<tr>`'s handle; on native
//! the table emits a row-spanning BACKDROP view (explicit grid
//! placement, painted beneath the row's cells) and hands out that.
//! When any row is bound (or styled), every cell is explicitly placed
//! — see [`build_table`]'s doc for why auto-flow and spanning items
//! cannot mix. Row TOUCH stays on the per-cell fan-out
//! ([`set_cell_interaction`]): a sibling backdrop can never receive
//! touches landing on cell content on native.
//!
//! # Two platform lowerings
//!
//! - **Web (wasm32)**: each primitive lowers to a scene
//!   [`Element::Item`] carrying a typed payload; the scene
//!   [`Registry`] dispatches to the handlers installed by
//!   [`register`], which emit the real `<table>` / `<tr>` /
//!   `<td>` / `<th>` DOM through the vocabulary's capability traits
//!   ([`create_element`](runtime_vocabulary::caps::DocumentOps::create_element))
//!   — the runtime's unified primitive==external contract. The
//!   handlers are generic over the caps traits, so the SSR backend
//!   reuses them for static rendering.
//! - **Native (non-wasm)**: each row lowers to a [`TableRowPrim`]
//!   MARKER item that [`table`] consumes at build time, flattening the
//!   row's cells so they are parented directly under one
//!   `display: grid` node with `N` `auto` column tracks, built with
//!   the vocabulary glue's `view` builder. Because the column tracks
//!   are shared, column `i` is one width across every row — the same
//!   cross-row alignment the browser gives a real `<table>`. No
//!   handler registration is needed; the built grid is plain views,
//!   handled by the vocabulary built-ins. (A `table_row` used OUTSIDE
//!   a `table` panics at realize as an unregistered payload — the
//!   loud failure the registry promises.)
//!
//! Unless the table uses grid columns (above), the columns are `auto`,
//! which `runtime-layout` treats as the `table-layout: auto` signal: it measures each column's content, then
//! short columns hug their content while a text-heavy column absorbs the
//! remaining width and wraps — the same layout a browser gives the web
//! `<table>`.
//!
//! Why a grid and not nested row/cell views: Taffy has no subgrid, and
//! `runtime_layout`'s `display: contents` emulation
//! (`LayoutTree::new_contents_node`) is a backend-internal tool for
//! reactive anchors, not something an author style can ask for — so a
//! grid can only align the columns of its *direct* children. Keeping
//! `TableRow` as a layout box would make each
//! row a single grid item and break alignment. On native a row therefore
//! lowers to an [`Element::Fragment`] (no box); the row look is carried
//! by per-cell styling (head/body surface + per-cell `border-bottom`
//! separators), exactly as on web.
//!
//! # Owned-scope peeling (native grid flattening)
//!
//! A `#[component]`-wrapped row (idea-ui's `TableRow` with
//! `on_row_click`) arrives as
//! `Element::Owned { element: Fragment(cells), owned }` — the row
//! body's collected scope (its shared hover signal) rides the wrapper.
//! Flattening must NOT drop that scope: the cells' reactive hover
//! style reads the signal for the cells' whole life. [`table`] peels
//! the wrapper, flattens the cells into the grid, and re-attaches
//! every peeled scope around the finished table element
//! (`runtime_scene::owned`), so the scopes live exactly as long as the
//! subtree that uses them.
//!
//! # Built-cell post-processing ([`map_cell_style`] & co.)
//!
//! idea-ui's clickable-row feature re-styles built cells and attaches
//! touch/hover handlers AFTER the cell element exists. An
//! `Element::Item` payload is type-erased, so this crate owns that
//! knowledge: the [`map_cell_style`] / [`set_cell_style`] /
//! [`set_cell_interaction`] helpers reach through the payload cell
//! (`PrimCell::with_mut` — the payload is not yet mounted, so in-place
//! mutation is sound) for BOTH lowerings (native `ViewPrim` grid item,
//! web [`TableCellPrim`]).
//!
//! [`map_cell_style`] is the one to reach for when layering axes over
//! a cell: it COMPOSES over whatever style the cell already has, so a
//! cell styled reactively (a column width that moves under a resize
//! drag) keeps its own reactivity and takes the overlay too. Reading a
//! cell's style and writing back a replacement ([`set_cell_style`]) only
//! works for cells styled with a STATIC sheet and silently skips every
//! other cell.
//!
//! # Theme-layer hooks: a table-level column model, row data, cells added
//!
//! A theme layer that owns its columns at the TABLE level (idea-ui's
//! column model) needs three more seams, because a table's body runs
//! after its rows and cells are built:
//!
//! - [`TableProps::columns`] sizes column `i` from one spec, overriding
//!   whatever the column's cells declare.
//! - [`set_row_data`] / [`row_data`] carry a row's own settings (its id,
//!   whether it may be selected or dragged) from the row to the table.
//! - [`visit_rows_mut`] + [`row_cells_mut`] insert cells the author never
//!   wrote (a selection column, a drag grip), [`push_cell_content`] adds
//!   an overlay to a built cell (a resize handle), [`visit_cell_content`]
//!   re-styles what a cell already holds, and [`set_cell_hover`] reports
//!   a cell's hover without touching its touch handler.
#![deny(missing_docs)]

mod split_head;

use std::rc::Rc;

use runtime_shared::primitives::scroll_view::ScrollViewHandle;
use runtime_shared::Ref;

use runtime_shared::{HoverHandler, TouchHandler};
use runtime_scene::{item, Element, Host, MountCx, Registry};
use runtime_vocabulary::caps::{InputOps, IntrospectionOps};
use runtime_vocabulary::robot_ext::register_extension_node;
use runtime_vocabulary::glue::{
    self, BuildElement, ChildList, DisplayKind, IntoElement, StyleApplication, StyleRules,
    StyleSheet, TrackSize, VariantSet,
};
use runtime_vocabulary::prims::{self, PrimCell};
use runtime_vocabulary::style_attach::{attach_style, IntoStyleProp, StyleProp, StyleServices};

// ============================================================================
// Props
// ============================================================================

/// Props for the outer `<table>` container.
///
/// `children` carries the rows. On web they become real DOM children
/// of the `<table>` element so the browser's table-layout algorithm
/// sees the full row set; on native the rows are flattened into one
/// grid (see the module docs).
#[derive(Default)]
pub struct TableProps {
    /// The table's rows. Populated by the `ui!` children block.
    pub children: Vec<Element>,
    /// Horizontal-scroll mode. When `true` the table is wrapped in a
    /// horizontal scroller (a DOM `overflow-x` container on web, the
    /// `scroll_view` primitive on native) and its width strategy flips
    /// from "fill and wrap" to "natural column widths, at least the
    /// scroller's width": columns lay out at their content width, the
    /// table overflows sideways when they don't fit, and still fills
    /// the scroller when they do. Pinned (frozen) columns are styled by
    /// the CALLER, not the SDK — give a cell `position: Sticky` with
    /// `left: 0` / `right: 0` (idea-ui's `TableCell(pinned = …)` axis
    /// does exactly this) and both lowerings pin it: the browser
    /// natively, the native backends through the shared sticky
    /// registry, which also raises pinned cells above the content
    /// sliding beneath them.
    pub scroll_x: bool,
    /// Vertical-scroll mode. When `true` the rows scroll inside the
    /// table's own height instead of growing it: bound the table with
    /// `max_height` / `height` (or a flex fill) on its style, and the
    /// scroller takes whatever the styled surface leaves after the
    /// slots. Combined with [`scroll_x`](Self::scroll_x) the rows'
    /// scroller is two-axis, so frozen columns pin sideways while the
    /// rows scroll. A [`table_head`] section lays out above the rows'
    /// scroller, keeping their column tracks and horizontal scroll (see
    /// the module docs). Uses the separate border model on web, as
    /// `scroll_x` does, so a pinned cell's hairlines travel with it.
    pub scroll_y: bool,
    /// Content drawn INSIDE the table's frame, above the rows and
    /// OUTSIDE the horizontal scroller — a caption, a strip of notices,
    /// a toolbar. It keeps still while a `scroll_x` table's columns
    /// scroll sideways beneath it, and it shares the table's border.
    /// Slots sit inside the styled surface wrapper (styled surface >
    /// content), which carries the author style on every table.
    pub header_slot: Option<Element>,
    /// Content drawn inside the frame BELOW the rows, outside the
    /// horizontal scroller — a blank-state sentence, an "Add entry"
    /// action, a pager. See [`header_slot`](Self::header_slot).
    pub footer_slot: Option<Element>,
    /// The table's column model: column `i`'s sizing, which takes
    /// precedence over any [`ColumnSpec`] a cell of that column declares
    /// ([`TableCellProps::column`]). A `None` entry, and every column past
    /// the end of the list, keeps reading its cells. A theme layer that
    /// owns its columns at the table level (idea-ui's `Table(columns =
    /// …)`) sets this so one spec drives the header and every body cell
    /// of a column, whatever the cells say.
    pub columns: Vec<Option<ColumnSpec>>,
    /// Web, [`scroll_y`](Self::scroll_y) with a [`table_head`]: the style
    /// of the HEAD CORNER — the box beside the head strip, above the rows'
    /// vertical scrollbar. The strip ends where the body's visible columns
    /// end, so a classic scrollbar leaves that corner outside every head
    /// cell; give it the head cells' band and divider (no padding) and it
    /// carries the header across. The corner GROWS into the row's
    /// remainder — the style needs no width — and is zero wide with an
    /// overlay scrollbar. `None` draws no corner. Native ignores it.
    pub head_corner: Option<StyleProp>,
}

/// Props for a footer section (`<tfoot>` on web). Holds one or more
/// rows — a totals row — that assistive tech announces as the table's
/// footer rather than as another row of data. A footer section always
/// renders after the body rows, wherever it sits among the table's
/// children (the browser does this for `<tfoot>`; native moves the rows
/// to the end of the grid to match).
#[derive(Default)]
pub struct TableFootProps {
    /// The footer rows. Populated by the `ui!` children block.
    pub children: Vec<Element>,
}

/// How many columns a cell covers — `colspan` on web, a multi-track
/// grid placement on native.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColSpan {
    /// Cover this many columns (`0` is treated as `1`).
    Columns(u16),
    /// Cover every column from this cell to the end of the row — the
    /// "blank row" / "add row" / group-title shape. Resolved against the
    /// table's column count (its widest row) when the table is built.
    Rest,
}

impl Default for ColSpan {
    fn default() -> Self {
        ColSpan::Columns(1)
    }
}

impl From<u16> for ColSpan {
    fn from(n: u16) -> Self {
        ColSpan::Columns(n)
    }
}

impl ColSpan {
    /// The column count this span covers given `remaining` columns to the
    /// end of the row. Never zero.
    pub fn resolve(self, remaining: usize) -> usize {
        match self {
            ColSpan::Columns(n) => (n as usize).max(1),
            ColSpan::Rest => remaining.max(1),
        }
    }

    /// The span's contribution to a row's column count before the
    /// table's width is known: `Rest` counts as one column (it stretches
    /// to fit whatever the other rows establish).
    fn min_columns(self) -> usize {
        self.resolve(1)
    }

    fn is_single(self) -> bool {
        self == ColSpan::Columns(1) || self == ColSpan::Columns(0)
    }
}

/// How one column is sized, read from its cells ([`TableCellProps::column`]).
///
/// A table whose columns set none of `max_width` / `flex` sizes them the
/// way a browser sizes an auto `<table>` (see the module docs). Setting
/// either on any column switches the WHOLE table to grid columns
/// ([`ColumnTrack::needs_grid`]), where each column is one CSS grid track:
///
/// | set | track | meaning |
/// | --- | --- | --- |
/// | `width` | `Npx` | exactly that wide (`flex` / `min` / `max` ignored) |
/// | `flex` | `minmax(min, fr)` | a share of the width the other columns leave, down to `min_width` (default 0, so its content truncates or wraps inside) |
/// | `flex` + `max_width` | `minmax(min, max)` | grows into the leftover width up to `max_width` |
/// | `max_width` | `fit-content(max)` | its content's width, at most `max_width` |
/// | nothing / `min_width` | `max-content` | its content's width, never squeezed (`min_width` floors it through the cell's own style) |
///
/// In this mode spare width goes only to `flex` columns: a grid-column
/// table without one is as wide as its columns, not its container.
///
/// Content-sized columns are `max-content`, not `auto`: the native
/// layout gives grid items `min-width: 0` (table semantics), and with it
/// Taffy widens an `auto` track beside an `fr` one and stretches a
/// `fit-content` track past its cap. `max-content` sizes the same on
/// every backend, browser included.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColumnTrack {
    /// Fixed width, px.
    pub width: Option<f32>,
    /// Floor, px.
    pub min_width: Option<f32>,
    /// Ceiling, px.
    pub max_width: Option<f32>,
    /// Share of the leftover width (CSS `fr`), relative to the table's
    /// other `flex` columns.
    pub flex: Option<f32>,
}

impl ColumnTrack {
    /// Whether this column needs the grid sizing mode: `flex` and
    /// `max_width` have no meaning in a browser's auto table layout
    /// (`max-width` on a table cell is ignored), so a table with either
    /// on any column lays out as a grid on every backend.
    pub fn needs_grid(&self) -> bool {
        self.flex.is_some() || self.max_width.is_some()
    }

    /// This column's grid track (see the table on [`ColumnTrack`]).
    pub fn track(&self) -> TrackSize {
        let px = TrackSize::Px;
        if let Some(w) = self.width {
            return px(w);
        }
        match (self.flex, self.max_width) {
            (Some(f), max) => TrackSize::Minmax(
                Box::new(px(self.min_width.unwrap_or(0.0))),
                Box::new(match max {
                    Some(m) => px(m),
                    None => TrackSize::Fr(f),
                }),
            ),
            (None, Some(m)) => TrackSize::FitContent(m),
            (None, None) => TrackSize::MaxContent,
        }
    }
}

/// A column's sizing, possibly live: a [`ColumnTrack`] read each time the
/// table's columns are laid out, so a width that follows a resize drag
/// moves the grid track with it.
#[derive(Clone)]
pub struct ColumnSpec(Rc<dyn Fn() -> ColumnTrack>);

impl ColumnSpec {
    /// A fixed column.
    pub fn new(track: ColumnTrack) -> Self {
        ColumnSpec(Rc::new(move || track))
    }

    /// A column whose sizing is read live (signal reads inside `f`
    /// subscribe the table's column style).
    pub fn live(f: impl Fn() -> ColumnTrack + 'static) -> Self {
        ColumnSpec(Rc::new(f))
    }

    /// The column's current sizing.
    pub fn get(&self) -> ColumnTrack {
        (self.0)()
    }
}

/// Props for a single row (`<tr>`).
#[derive(Default)]
pub struct TableRowProps {
    /// The row's cells. Parented into the `<tr>` on web; on native the
    /// row lowers to a fragment and these cells become direct children
    /// of the table's grid. Populated by the `ui!` children block.
    pub children: Vec<Element>,
}

/// Props for a single cell. `header = true` renders `<th>` instead of
/// `<td>` so the browser applies its default header styling and
/// assistive tech announces it as a header.
#[derive(Default)]
pub struct TableCellProps {
    /// When `true`, render a `<th>` (header cell) instead of a `<td>`
    /// on web. On native `header` has no built-in visual effect (the
    /// cell is a grid item); the caller styles header cells via
    /// `.with_style(...)`.
    pub header: bool,
    /// How many columns this cell covers. See [`ColSpan`].
    pub span: ColSpan,
    /// This cell's column sizing (see [`ColumnTrack`]). A column takes
    /// its sizing from the first single-column cell that sets one, so
    /// set it on the header cell — or on every cell of the column, which
    /// is what keeps a column consistent whichever row renders first.
    pub column: Option<ColumnSpec>,
    /// The cell's contents (typically a `text`). Populated by the
    /// `ui!` children block.
    pub children: Vec<Element>,
}

// ============================================================================
// Web item payloads. Always COMPILED (the handlers are generic over the
// caps traits, so host-side tests drive them through the SSR backend);
// only the wasm32 CONSTRUCTOR arm emits them in an app tree.
// ============================================================================

/// Scene payload for the `<table>` container (web lowering). Wrapped in
/// [`PrimCell`] at the item boundary — the registry key is
/// `PrimCell<TablePrim>`.
pub struct TablePrim {
    /// Style attached to the `<table>` node after children mount (the
    /// standard handler ordering). [`table`] never sets it — the author
    /// style goes on the surface wrapper (see the module docs); it is
    /// here for direct item construction.
    pub style: Option<StyleProp>,
    /// Horizontal-scroll mode — flips the mount-time width strategy
    /// from `width: 100%` (fill, wrap) to `min-width: 100%; width:
    /// max-content` (natural column widths, overflow sideways). The
    /// scroller wrapper itself is added by [`table`] at the element
    /// level, outside this payload.
    pub scroll_x: bool,
    /// Vertical-scroll mode — the rows scroll inside the table's own
    /// height, so a sticky header pins. Switches the border model to
    /// `separate` (as `scroll_x` does) and leaves the width strategy to
    /// `scroll_x`.
    pub scroll_y: bool,
    /// Grid-column mode (a column sets `flex` / `max_width` — see
    /// [`ColumnTrack`]): the `<table>` is a CSS grid whose tracks ride in
    /// `style`, with an explicit `role="table"` because its rows and
    /// sections are `display: contents`. Set by [`table`].
    pub grid: bool,
    /// Grid-column mode with a `flex` column (see [`ColumnTrack`]): in a
    /// `scroll_x` table the `<table>` is the scroller's width, floored at
    /// its min-content width, instead of `max-content` — an `fr` track's
    /// max-content contribution is its content, so a fill column would
    /// size to its whole one-line text and never truncate. Set by
    /// [`table`].
    pub fills: bool,
    /// One half of a split-head table (see [`TableFramePrim`]): the
    /// `<table>` is `role="presentation"` inside the frame's
    /// `role="table"`, and its rows and cells say their roles explicitly.
    /// Set by [`table`].
    pub framed: bool,
    /// Filled with the `<table>`'s handle at mount — how
    /// [`TableBound::on_scroll_edges`] measures the scrolled content's
    /// width. Set by [`table`].
    pub ref_fill: Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>>,
}

/// Scene payload for a table row — the `<tr>` on web, and (since the
/// row-proxy work) the pre-flatten row MARKER on native: native
/// `table_row` lowers to this item so row-level slots survive until
/// [`table`] dissolves the row into the grid. [`table`] consumes the
/// marker at build time; it never reaches realize on native.
///
/// The `ref_fill` slot is what gives a dissolved row a real, bindable
/// surface (the "row proxy"): on web it hands out the `<tr>`'s own
/// handle; on native, [`table`] emits a row-spanning BACKDROP view
/// (explicit grid placement `grid_row: r`, `grid_column: 1 / -1`,
/// inserted before the row's cells so it paints beneath them) and the
/// handle is the backdrop's. Row geometry (drag-and-drop drop
/// targeting, row frames) reads through that handle. Row-level TOUCH
/// does NOT live here — a sibling backdrop can never receive touches
/// that land on cell content on native, so interaction stays on the
/// per-cell fan-out ([`set_cell_interaction`]), which is also how the
/// clickable-row feature already works.
pub struct TableRowPrim {
    /// Author style for the row node — the `<tr>` on web, the backdrop
    /// view on native (via the proxy, so row-level visuals behave
    /// uniformly).
    pub style: Option<StyleProp>,
    /// Filled with the row surface's handle at mount ([`bind_row`]).
    pub ref_fill: Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>>,
    /// Web, grid-column tables only: the `<tr>` is `display: contents`
    /// so its cells are items of the table's grid. Set by [`table`].
    pub grid: bool,
    /// Opaque data a theme layer attaches to a built row and reads back
    /// when the table is built ([`set_row_data`] / [`row_data`]) — how a
    /// row-level setting reaches the table, whose body runs after the
    /// row's. Never mounted; dropped with the payload.
    pub data: Option<Rc<dyn std::any::Any>>,
    /// Whether the row is collapsed — a live flag ([`set_row_collapsed`]).
    /// A collapsed row keeps its place but takes no height: [`table`]
    /// clips every cell of it to zero height with no padding or divider.
    pub collapsed: Option<Rc<dyn Fn() -> bool>>,
    /// Hide the row from assistive tech (`aria-hidden` on the `<tr>`) —
    /// the zero-height column-sizing rows [`table`] adds.
    pub presentational: bool,
    /// Say the row's role explicitly (`role="row"`): a row of a split-head
    /// table's `<table>`, which is a `rowgroup` rather than a table. Set
    /// by [`table`]; implied by `grid`.
    pub roles: bool,
}

/// Scene payload for a `<td>` / `<th>` (web lowering). The interaction
/// slots exist so [`set_cell_interaction`] can attach idea-ui's
/// clickable-row handlers to a BUILT cell.
pub struct TableCellPrim {
    /// `<th>` when `true`, `<td>` otherwise.
    pub header: bool,
    /// Columns covered. [`table`] resolves a [`ColSpan::Rest`] to a
    /// count against the table's column count before mount; the mount
    /// writes `colspan` when it is more than one.
    pub span: ColSpan,
    /// Author style, attached to the cell node.
    pub style: Option<StyleProp>,
    /// Touch handler installed on the cell node (clickable rows).
    pub on_touch: Option<TouchHandler>,
    /// Hover handler installed on the cell node (row hover highlight).
    pub on_hover: Option<HoverHandler>,
    /// Filled with the `<td>`/`<th>`'s handle at mount ([`bind_cell`]) —
    /// the anchor animated drag offsets attach to.
    pub ref_fill: Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>>,
    /// Robot/automation anchor ([`set_cell_test_id`]).
    pub test_id: Option<runtime_vocabulary::TestId>,
    /// The cell's column sizing ([`TableCellProps::column`]), read by
    /// [`table`] before mount.
    pub column: Option<ColumnSpec>,
    /// Web, grid-column tables only: the cell is a grid item (a span is
    /// `grid-column: span n`, and it carries an explicit cell role, since
    /// its `display: contents` row no longer gives it one). Set by
    /// [`table`].
    pub grid: bool,
    /// Say the cell's role explicitly (`columnheader` / `cell`) — see
    /// [`TableRowPrim::roles`]. Set by [`table`]; implied by `grid`.
    pub roles: bool,
}

/// Scene payload for a footer section — `<tfoot>` on web, and on native
/// a pre-flatten MARKER that [`table`] consumes (its rows are flattened
/// into the grid after every body row).
#[derive(Default)]
pub struct TableFootPrim {
    /// Web, grid-column tables only: the `<tfoot>` is `display: contents`.
    /// Set by [`table`].
    pub grid: bool,
}

/// Scene payload for a header section — `<thead>` on web, and on native
/// a pre-flatten MARKER that [`table`] consumes. In a
/// [`TableProps::scroll_y`] table its rows are the PINNED HEAD: they lay
/// out above the rows' scroller, outside the vertical scroll, in a strip
/// of their own that keeps the body's column tracks and follows its
/// horizontal scroll (see the module docs). Anywhere else its rows lay
/// out first, in place.
#[derive(Default)]
pub struct TableHeadPrim {
    /// Web, grid-column tables only: the `<thead>` is `display: contents`.
    /// Set by [`table`].
    pub grid: bool,
}

/// Scene payload for a group of body rows — its own `<tbody>` on web
/// (`role="rowgroup"`, named by `label`), and on native a pre-flatten
/// MARKER whose rows [`table`] lays out in place. The group is what
/// assistive tech announces; its rows stay ordinary rows of the table's
/// one grid, so the columns stay shared.
#[derive(Default)]
pub struct TableGroupPrim {
    /// The group's accessible name (`aria-label` on web).
    pub label: Option<String>,
    /// Web, grid-column tables only: the `<tbody>` is `display: contents`.
    /// Set by [`table`].
    pub grid: bool,
}

/// Scene payload for the split-head frame of a [`TableProps::scroll_y`]
/// table on web: a `role="table"` box holding the head strip and the rows'
/// scroller, so the two `<table>` elements it splits into (each
/// `role="presentation"`, their rows and cells with explicit roles) read
/// as one table. Built by [`table`].
#[derive(Default)]
pub struct TableFramePrim {
    /// Style for the box (its flex sizing in the surface).
    pub style: Option<StyleProp>,
}

/// Web-only wrapper around the content of a cell in a collapsible row
/// ([`set_row_collapsed`]) of an auto-layout `<table>`: a `<td>` ignores
/// `max-height`, so the collapse clips this block instead. It inherits
/// the cell's text alignment and one-line truncation. Built by [`table`].
pub struct TableCellClipPrim {
    /// The clip's style — its `max-height` while the row is collapsed.
    pub style: StyleProp,
}

/// Scene payload for a grid-column web table's body section — an explicit
/// `<tbody>`, `display: contents`. [`table`] wraps the body rows in one
/// in grid mode only, and only on the web lowering.
///
/// Why it exists: prerendered (SSR/SSG) markup `<table><tr>…` is
/// re-parsed by the browser, whose HTML parser inserts a `<tbody>` the
/// live DOM never had. That implicit `<tbody>` is an ordinary row-group
/// box, so it became the grid's ONE item and every cell landed in the
/// first column. Emitting the section ourselves gives parsed and live
/// DOM the same, grid-transparent structure.
#[derive(Default)]
pub struct TableBodyPrim;

/// Native-only marker carried by a cell that covers more than one
/// column or declares a [`ColumnSpec`]: the cell's view is its single
/// child. [`table`] unwraps it while flattening (the span becomes grid
/// placement, the spec a column track), so it never reaches realize (such
/// a `table_cell` used outside a `table` panics there as an unregistered
/// payload — the loud failure the registry promises). The cell helpers
/// ([`map_cell_style`] & co.) look through it.
pub struct CellMarker {
    /// The cell's span, resolved by [`table`].
    pub span: ColSpan,
    /// The cell's column sizing.
    pub column: Option<ColumnSpec>,
}

/// The marker's name before it also carried a cell's [`ColumnSpec`].
#[deprecated(note = "renamed to `CellMarker`")]
pub type CellSpanMarker = CellMarker;

// ============================================================================
// Builder wrappers — `.with_style(…)` → `IntoElement`, deferred-build
// so the style lands in the right slot on either lowering.
// ============================================================================

macro_rules! table_wrapper_common {
    ($wrapper:ident) => {
        impl $wrapper {
            /// Attach an author style — lands on the `<table>`/`<tr>`/
            /// `<td>` node on web, on the corresponding grid node on
            /// native. Replaces any previously set style.
            pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
                self.style = Some(style.into_style_prop());
                self
            }
        }

        impl ChildList for $wrapper {
            fn append_to(self, out: &mut Vec<Element>) {
                out.push(self.into_element());
            }
        }

        /// Element coercion for bare `{ … }` interpolation sites.
        impl From<$wrapper> for Element {
            fn from(w: $wrapper) -> Element {
                w.into_element()
            }
        }
    };
}

/// Deferred `Table` build — finish with `.with_style(…)` +
/// `.into_element()`.
pub struct TableBound {
    children: Vec<Element>,
    style: Option<StyleProp>,
    scroll_x: bool,
    scroll_y: bool,
    header_slot: Option<Element>,
    footer_slot: Option<Element>,
    columns: Vec<Option<ColumnSpec>>,
    on_edges: Option<Rc<dyn Fn(ScrollEdges)>>,
    on_viewport: Option<Rc<dyn Fn(f32)>>,
    head_corner: Option<StyleProp>,
    scroller: Option<ScrollerBinding>,
    surface: Option<Ref<runtime_shared::ViewHandle>>,
}
table_wrapper_common!(TableBound);

impl TableBound {
    /// Report which sides of a `scroll_x` table have columns scrolled out
    /// of view — see [`ScrollEdges`]. Called once the scroller and its
    /// content are measured, then again whenever the answer changes (a
    /// scroll, a resize, rows that widen a column); never twice with the
    /// same value. Ignored without `scroll_x`, where nothing scrolls.
    ///
    /// The callback stops when the scope that built the table drops.
    pub fn on_scroll_edges(mut self, f: impl Fn(ScrollEdges) + 'static) -> Self {
        self.on_edges = Some(Rc::new(f));
        self
    }

    /// Report the width of a `scroll_x` table's scroller VIEWPORT — the
    /// part of the columns on screen, a classic vertical scrollbar
    /// excluded — in logical px. Called once the scroller is laid out,
    /// then whenever the width changes; never twice with the same value.
    /// Ignored without `scroll_x`, where the table is its viewport.
    ///
    /// For content that must fit the visible part of a table wider than
    /// its scroller: a row spanning every column (a group's band) keeps
    /// its title and actions inside the viewport with it. The width comes
    /// from a zero-height probe placed across the scroller, so it is the
    /// same measurement on every backend.
    ///
    /// The callback stops when the scope that built the table drops.
    pub fn on_viewport_width(mut self, f: impl Fn(f32) + 'static) -> Self {
        self.on_viewport = Some(Rc::new(f));
        self
    }

    /// Hand out a scrolling table's scroller: `handle` is filled with it at
    /// mount, and `on_scroll` hears its offset, which a scroll view has no
    /// getter for. With a pinned head this is the rows' scroller. Ignored
    /// without `scroll_x` or `scroll_y`, where nothing scrolls.
    pub fn bind_scroller(mut self, handle: Ref<ScrollViewHandle>, on_scroll: impl Fn(f32, f32) + 'static) -> Self {
        let viewport = self.scroller.take().and_then(|b| b.viewport);
        self.scroller = Some(ScrollerBinding { handle, on_scroll: Rc::new(on_scroll), viewport });
        self
    }

    /// Fill `viewport` with the scroller's visible box at mount — its
    /// `absolute_frame` is the part of the rows on screen (a pinned head
    /// excluded), what a caller scrolling a cell into view measures
    /// against. Pair it with [`bind_scroller`](Self::bind_scroller), whose
    /// offsets it complements. Ignored without `scroll_x` or `scroll_y`.
    pub fn bind_viewport(mut self, viewport: Ref<runtime_shared::ViewHandle>) -> Self {
        let binding = self.scroller.take().unwrap_or_else(|| ScrollerBinding {
            handle: Ref::new(),
            on_scroll: Rc::new(|_, _| {}),
            viewport: None,
        });
        self.scroller = Some(ScrollerBinding { viewport: Some(viewport), ..binding });
        self
    }

    /// Fill `surface` with the table's outermost node at mount: the
    /// styled surface around the table (its frame, slots and scroller),
    /// or the table itself when there is nothing around it. Its
    /// `absolute_frame` is the whole table on screen, header and frame
    /// included: what a caller asks whether a press landed in the table.
    pub fn bind_surface(mut self, surface: Ref<runtime_shared::ViewHandle>) -> Self {
        self.surface = Some(surface);
        self
    }
}

/// Chain `fill` onto the handle binder of `el`'s outermost node (through
/// any `Owned` row scopes): a view (the surface, a native table's outer
/// node) or a web `<table>`. Returns whether there was one.
fn bind_outermost(el: &Element, fill: Box<dyn FnOnce(runtime_shared::ViewHandle)>) -> bool {
    match el {
        Element::Owned { element, .. } => bind_outermost(element, fill),
        Element::Item { data, .. } => {
            if let Some(c) = data.downcast_ref::<PrimCell<prims::ViewPrim>>() {
                c.with_mut(|p| p.ref_fill = Some(chain_fill(p.ref_fill.take(), fill)));
                true
            } else if let Some(c) = data.downcast_ref::<PrimCell<TablePrim>>() {
                c.with_mut(|p| p.ref_fill = Some(chain_fill(p.ref_fill.take(), fill)));
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

impl IntoElement for TableBound {
    fn into_element(self) -> Element {
        let surface = self.surface;
        let el = build_table(TableParts {
            // A `for i in 0..n` of rows is one repeat item until built
            // out; the table reads every row at build.
            rows: glue::expand_repeats(self.children),
            style: self.style,
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            header_slot: self.header_slot,
            footer_slot: self.footer_slot,
            columns: self.columns,
            on_edges: self.on_edges,
            on_viewport: self.on_viewport,
            head_corner: self.head_corner,
            scroller: self.scroller,
        });
        if let Some(surface) = surface {
            let bound = bind_outermost(&el, Box::new(move |h| glue::fill_ref_while_mounted(surface, h)));
            debug_assert!(bound, "a table lowers to a view or a <table> at its root");
        }
        el
    }
}

/// [`TableBound::bind_scroller`]'s two halves.
#[derive(Clone)]
struct ScrollerBinding {
    handle: Ref<ScrollViewHandle>,
    on_scroll: Rc<dyn Fn(f32, f32)>,
    /// [`TableBound::bind_viewport`].
    viewport: Option<Ref<runtime_shared::ViewHandle>>,
}

impl ScrollerBinding {
    /// The scroller's visible box, when [`TableBound::bind_viewport`] asked.
    fn viewport(binding: Option<&Self>) -> Option<Ref<runtime_shared::ViewHandle>> {
        binding.and_then(|b| b.viewport)
    }

    /// `extra` and the binding's own listener, as one `on_scroll`.
    fn listener(binding: Option<&Self>, extra: Option<Rc<dyn Fn(f32, f32)>>) -> Option<Rc<dyn Fn(f32, f32)>> {
        match (binding.map(|b| b.on_scroll.clone()), extra) {
            (Some(a), Some(b)) => Some(Rc::new(move |x, y| {
                a(x, y);
                b(x, y);
            })),
            (a, b) => a.or(b),
        }
    }

    /// Bind a scroller the table builds itself.
    fn bind(binding: Option<&Self>, scroller: glue::primitives::scroll_view::GlueScrollView) -> glue::primitives::scroll_view::GlueScrollView {
        match binding {
            Some(b) => scroller.bind(b.handle),
            None => scroller,
        }
    }
}

/// Deferred `TableRow` build.
pub struct TableRowBound {
    children: Vec<Element>,
    style: Option<StyleProp>,
}
table_wrapper_common!(TableRowBound);

impl IntoElement for TableRowBound {
    fn into_element(self) -> Element {
        // A `for i in 0..n` of cells is one repeat item until built out;
        // the table reads every cell at build.
        build_row(glue::expand_repeats(self.children), self.style)
    }
}

/// Deferred `TableCell` build.
pub struct TableCellBound {
    header: bool,
    span: ColSpan,
    column: Option<ColumnSpec>,
    children: Vec<Element>,
    style: Option<StyleProp>,
}
table_wrapper_common!(TableCellBound);

impl IntoElement for TableCellBound {
    fn into_element(self) -> Element {
        build_cell(self.header, self.span, self.column, self.children, self.style)
    }
}

// ============================================================================
// Constructors
// ============================================================================

/// Build a `Table` container. Web lowers to a scene item handled by
/// [`register`] (a real `<table>`); native lowers to a
/// CSS-grid whose column tracks span every row (see the module docs).
pub fn table(mut props: TableProps) -> TableBound {
    TableBound {
        children: std::mem::take(&mut props.children),
        style: None,
        scroll_x: props.scroll_x,
        scroll_y: props.scroll_y,
        header_slot: props.header_slot.take(),
        footer_slot: props.footer_slot.take(),
        columns: std::mem::take(&mut props.columns),
        on_edges: None,
        on_viewport: None,
        head_corner: props.head_corner.take(),
        scroller: None,
        surface: None,
    }
}

/// Build a table row. Web lowers to a `<tr>` item; native lowers to an
/// [`Element::Fragment`] of the row's cells — it produces no layout box
/// of its own (Taffy has no subgrid, so cells must be direct grid
/// children for cross-row column alignment).
pub fn table_row(mut props: TableRowProps) -> TableRowBound {
    TableRowBound {
        children: std::mem::take(&mut props.children),
        style: None,
    }
}

/// Build a table cell. `header = true` produces a `<th>` on web; on
/// native the cell is a grid item — visual treatment lives on the
/// caller's `.with_style(...)` (e.g. idea-ui's `TableHeadCell`).
pub fn table_cell(mut props: TableCellProps) -> TableCellBound {
    TableCellBound {
        header: props.header,
        span: props.span,
        column: props.column.take(),
        children: std::mem::take(&mut props.children),
        style: None,
    }
}

/// Build a footer section — `<tfoot>` on web; on native its rows are
/// flattened into the grid after every body row. Pass it as a child of
/// [`table`], holding [`table_row`]s.
pub fn table_foot(mut props: TableFootProps) -> Element {
    item(PrimCell::new(TableFootPrim::default()), glue::expand_repeats(std::mem::take(&mut props.children)))
}

/// Props for [`table_head`].
#[derive(Default)]
pub struct TableHeadProps {
    /// The header rows. Populated by the `ui!` children block.
    pub children: Vec<Element>,
}

/// Build a header section — `<thead>` on web. In a
/// [`TableProps::scroll_y`] table its rows are the pinned head, laid out
/// above the rows' scroller (see the module docs); anywhere else they
/// lay out first, in place. Pass it as the table's FIRST child.
pub fn table_head(mut props: TableHeadProps) -> Element {
    item(PrimCell::new(TableHeadPrim::default()), glue::expand_repeats(std::mem::take(&mut props.children)))
}

/// Props for [`table_group`].
#[derive(Default)]
pub struct TableGroupProps {
    /// The group's rows. Populated by the `ui!` children block.
    pub children: Vec<Element>,
    /// The group's accessible name.
    pub label: Option<String>,
}

/// Build a group of body rows — its own `<tbody role="rowgroup">` on web,
/// named by `label`; on native its rows lay out in place. The rows keep
/// the table's shared columns.
pub fn table_group(mut props: TableGroupProps) -> Element {
    item(
        PrimCell::new(TableGroupPrim { label: props.label.take(), grid: false }),
        glue::expand_repeats(std::mem::take(&mut props.children)),
    )
}

/// What kind of section a table child is (Owned-peeled), if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Head,
    Group,
    Foot,
}

fn section_of(el: &Element) -> Option<Section> {
    match el {
        Element::Owned { element, .. } => section_of(element),
        Element::Item { data, .. } => {
            if data.downcast_ref::<PrimCell<TableFootPrim>>().is_some() {
                Some(Section::Foot)
            } else if data.downcast_ref::<PrimCell<TableHeadPrim>>().is_some() {
                Some(Section::Head)
            } else if data.downcast_ref::<PrimCell<TableGroupPrim>>().is_some() {
                Some(Section::Group)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Flag a section's payload for a grid-column web table.
fn set_section_grid(el: &Element) {
    match el {
        Element::Owned { element, .. } => set_section_grid(element),
        Element::Item { data, .. } => {
            if let Some(c) = data.downcast_ref::<PrimCell<TableFootPrim>>() {
                c.with_mut(|p| p.grid = true);
            } else if let Some(c) = data.downcast_ref::<PrimCell<TableHeadPrim>>() {
                c.with_mut(|p| p.grid = true);
            } else if let Some(c) = data.downcast_ref::<PrimCell<TableGroupPrim>>() {
                c.with_mut(|p| p.grid = true);
            }
        }
        _ => {}
    }
}

/// Whether a table child is a header section ([`table_head`]),
/// Owned-peeled.
pub fn is_head(el: &Element) -> bool {
    section_of(el) == Some(Section::Head)
}

/// Whether a table child is a group section ([`table_group`]),
/// Owned-peeled.
pub fn is_group(el: &Element) -> bool {
    section_of(el) == Some(Section::Group)
}

/// Mark a built row collapsed while `collapsed()` is true: it keeps its
/// place among the rows but takes no height — every cell is clipped to
/// zero height with no padding or divider. The flag is read live, so a
/// signal read in it collapses and expands the row in place. No-op for a
/// non-row element.
pub fn set_row_collapsed(row: &Element, collapsed: Rc<dyn Fn() -> bool>) {
    match row {
        Element::Owned { element, .. } => set_row_collapsed(element, collapsed),
        Element::Item { data, .. } => {
            if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                c.with_mut(|p| p.collapsed = Some(collapsed));
            }
        }
        _ => {}
    }
}

/// The author-facing pieces of a table, gathered by [`TableBound`].
struct TableParts {
    rows: Vec<Element>,
    style: Option<StyleProp>,
    scroll_x: bool,
    scroll_y: bool,
    header_slot: Option<Element>,
    footer_slot: Option<Element>,
    columns: Vec<Option<ColumnSpec>>,
    on_edges: Option<Rc<dyn Fn(ScrollEdges)>>,
    on_viewport: Option<Rc<dyn Fn(f32)>>,
    head_corner: Option<StyleProp>,
    scroller: Option<ScrollerBinding>,
}

impl TableParts {
    /// Whether the author style lands on a surface WRAPPER around the
    /// table (a scroller, or a slot to draw inside the frame) rather than
    /// on the table node itself.
    fn wrapped(&self) -> bool {
        self.scroll_x || self.scroll_y || self.header_slot.is_some() || self.footer_slot.is_some()
    }
}

/// The axes a table's scroller scrolls: both when the table owns both
/// directions (so a sticky header and frozen columns pin against the
/// same scroller), else the one it owns.
fn scroller_axis(scroll_x: bool, scroll_y: bool) -> runtime_shared::ScrollAxis {
    use runtime_shared::ScrollAxis;
    match (scroll_x, scroll_y) {
        (true, true) => ScrollAxis::Both,
        (true, false) => ScrollAxis::Horizontal,
        _ => ScrollAxis::Vertical,
    }
}

/// Wrap `content` in the styled surface with the slots either side —
/// shared by both lowerings. The slots sit OUTSIDE `content` (which,
/// in scroll-x mode, is the horizontal scroller), so they keep still
/// while columns scroll and share the surface's border.
fn surface_with_slots(
    content: Element,
    style: Option<StyleProp>,
    header_slot: Option<Element>,
    footer_slot: Option<Element>,
) -> Element {
    let mut kids = Vec::with_capacity(3);
    kids.extend(header_slot);
    kids.push(content);
    kids.extend(footer_slot);
    let surface = glue::view(kids);
    match style {
        Some(style) => surface.with_style(style).into_element(),
        None => surface.into_element(),
    }
}

/// Which sides of a `scroll_x` table's scroller have columns out of
/// view — reported by [`TableBound::on_scroll_edges`]. A frozen column
/// on that side has content beneath it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollEdges {
    /// Columns are scrolled off the LEFT edge (the offset is past 0).
    pub left: bool,
    /// Columns run past the RIGHT edge (the scroll has further to go).
    pub right: bool,
}

impl ScrollEdges {
    /// The edges for a horizontal scroll `offset` into `content` seen
    /// through a `viewport`, all in logical px. Nothing is hidden until
    /// both widths are known, so a scroller that has not laid out yet
    /// does not flash an edge.
    pub fn measure(offset: f32, viewport: f32, content: f32) -> Self {
        // Half a pixel of slack either way: a `max-content` table lays
        // out at a fractional width the scroll offset never quite
        // reaches, so a table scrolled fully right would keep reporting
        // a sliver hidden.
        const SLACK: f32 = 0.5;
        if viewport <= 0.0 || content <= 0.0 {
            return Self::default();
        }
        Self {
            left: offset > SLACK,
            right: offset + viewport < content - SLACK,
        }
    }
}

/// The measurements behind [`TableBound::on_scroll_edges`]: the scroll
/// offset (from the scroller's `on_scroll`), the viewport width (a
/// holder view around the scroller) and the content width (the
/// `<table>` on web, the scroll content view on native). Each feeds in
/// as it changes, and the callback hears only a CHANGED answer.
///
/// Ownership: the scroller's scroll handler holds the strong `Rc`; the
/// layout callbacks hold `Weak`s, so the subscriptions they live in do
/// not keep their own owner alive. `disarm` (on the building scope's
/// drop) drops the subscriptions and the callback — a late
/// `ResizeObserver` delivery must not write the signals of a scope that
/// is gone.
struct EdgeWatch {
    offset: std::cell::Cell<f32>,
    viewport: std::cell::Cell<f32>,
    content: std::cell::Cell<f32>,
    last: std::cell::Cell<Option<ScrollEdges>>,
    report: std::cell::RefCell<Option<Rc<dyn Fn(ScrollEdges)>>>,
    subs: std::cell::RefCell<Vec<runtime_shared::LayoutSubscription>>,
}

impl EdgeWatch {
    fn new(report: Rc<dyn Fn(ScrollEdges)>) -> Rc<Self> {
        let watch = Rc::new(Self {
            offset: Default::default(),
            viewport: Default::default(),
            content: Default::default(),
            last: Default::default(),
            report: std::cell::RefCell::new(Some(report)),
            subs: Default::default(),
        });
        let on_drop = watch.clone();
        glue::on_scope_drop(move || on_drop.disarm());
        watch
    }

    fn set_offset(&self, x: f32) {
        self.offset.set(x);
        self.update();
    }

    fn update(&self) {
        let edges = ScrollEdges::measure(self.offset.get(), self.viewport.get(), self.content.get());
        if self.last.get() == Some(edges) {
            return;
        }
        self.last.set(Some(edges));
        // Cloned out so the callback runs with no borrow held.
        let report = self.report.borrow().clone();
        if let Some(report) = report {
            report(edges);
        }
    }

    /// Track `handle`'s laid-out width into the slot `pick` names.
    fn measure(
        self: &Rc<Self>,
        handle: runtime_shared::ViewHandle,
        pick: fn(&EdgeWatch) -> &std::cell::Cell<f32>,
    ) {
        if self.report.borrow().is_none() {
            return;
        }
        // Seeded from the current frame where the backend has one, so a
        // backend whose layout callback only fires on a CHANGE still
        // starts from a real width.
        if let Some(frame) = handle.frame() {
            pick(self).set(frame.width);
        }
        let weak = Rc::downgrade(self);
        let sub = handle.on_layout(move |w, _h| {
            if let Some(watch) = weak.upgrade() {
                pick(&watch).set(w);
                watch.update();
            }
        });
        self.subs.borrow_mut().push(sub);
        self.update();
    }

    fn disarm(&self) {
        self.report.borrow_mut().take();
        self.subs.borrow_mut().clear();
    }
}

/// The measurement behind [`TableBound::on_viewport_width`]: a probe
/// view across the scroller ([`split_head::probe_sheet`] — absolute,
/// `width: 100%`, zero height), whose laid-out width is the viewport's.
/// The callback hears only a CHANGED, non-zero width. Ownership mirrors
/// [`EdgeWatch`]: the layout subscription holds a `Weak`, and the
/// building scope's drop disarms it.
struct ViewportWatch {
    last: std::cell::Cell<Option<f32>>,
    report: std::cell::RefCell<Option<Rc<dyn Fn(f32)>>>,
    subs: std::cell::RefCell<Vec<runtime_shared::LayoutSubscription>>,
}

impl ViewportWatch {
    fn new(report: Rc<dyn Fn(f32)>) -> Rc<Self> {
        let watch = Rc::new(Self {
            last: Default::default(),
            report: std::cell::RefCell::new(Some(report)),
            subs: Default::default(),
        });
        let on_drop = watch.clone();
        glue::on_scope_drop(move || on_drop.disarm());
        watch
    }

    /// Record a measured width. Zero is a scroller not laid out yet, not
    /// a viewport — reporting it would collapse whatever sizes to it.
    fn record(&self, width: f32) {
        if width <= 0.0 || self.last.get() == Some(width) {
            return;
        }
        self.last.set(Some(width));
        // Cloned out so the callback runs with no borrow held.
        let report = self.report.borrow().clone();
        if let Some(report) = report {
            report(width);
        }
    }

    /// Track the probe's laid-out width.
    fn watch(self: &Rc<Self>, handle: runtime_shared::ViewHandle) {
        if self.report.borrow().is_none() {
            return;
        }
        // Seeded from the current frame where the backend has one, so a
        // backend whose layout callback only fires on a CHANGE still
        // reports.
        if let Some(frame) = handle.frame() {
            self.record(frame.width);
        }
        let weak = Rc::downgrade(self);
        let sub = handle.on_layout(move |w, _h| {
            if let Some(watch) = weak.upgrade() {
                watch.record(w);
            }
        });
        self.subs.borrow_mut().push(sub);
    }

    fn disarm(&self) {
        self.report.borrow_mut().take();
        self.subs.borrow_mut().clear();
    }
}

/// The viewport probe for [`TableBound::on_viewport_width`], placed as a
/// child of the table's scroller — `None` when nothing listens or the
/// table does not scroll sideways. The scroller must be its containing
/// block ([`split_head::body_scroller_sheet`]).
fn viewport_probe(scroll_x: bool, report: Option<Rc<dyn Fn(f32)>>) -> Option<Element> {
    let watch = ViewportWatch::new(report.filter(|_| scroll_x)?);
    Some(
        runtime_vocabulary::builders::view()
            .style(StyleProp::Sheet(Box::new(StyleApplication::new(split_head::probe_sheet()))))
            .on_handle(move |h| watch.watch(h))
            .build(),
    )
}

/// The scroller around a scrolling table's `content` (horizontal,
/// vertical, or both — [`scroller_axis`]), plus — when `watch` is set —
/// the scroll and viewport measurements for
/// [`TableBound::on_scroll_edges`]. The viewport is measured on a
/// holder view rather than the scroller itself (a scroll view hands out
/// no layout handle). The holder sits between the bounded surface and
/// the scroller, so it carries [`edge_watch_holder_rules`]:
/// sized like the scroller (content-sized, shrinkable to 0) so a bounded
/// surface still caps the scroller. A table that does not watch keeps
/// the bare scroller.
fn edge_watched_scroller(
    scroller: glue::primitives::scroll_view::GlueScrollView,
    axis: runtime_shared::ScrollAxis,
    watch: Option<Rc<EdgeWatch>>,
    on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
    viewport: Option<Ref<runtime_shared::ViewHandle>>,
) -> Element {
    // `bounces(false)`: a table's scroller is a bounded pane INSIDE a
    // page, and an overscroll spring there has no end to signal — the
    // thing that springs is not the thing the gesture appears to grab,
    // so it reads as a glitch rather than as a boundary. On web this
    // also stops the swipe chaining into the page behind the table once
    // the columns (or a scroll-y table's rows) run out.
    let scroller = scroller.axis(axis).bounces(false);
    if watch.is_none() && viewport.is_none() {
        return match on_scroll {
            Some(f) => scroller.on_scroll(move |x, y| f(x, y)).into_element(),
            None => scroller.into_element(),
        };
    }
    let edges = watch.clone();
    let scroller = scroller
        .on_scroll(move |x, y| {
            if let Some(edges) = &edges {
                edges.set_offset(x);
            }
            if let Some(f) = &on_scroll {
                f(x, y);
            }
        })
        .into_element();
    // The holder is the scroller's box, so it is also what
    // `TableBound::bind_viewport` hands out.
    runtime_vocabulary::builders::view()
        .children(vec![scroller])
        .style(StyleProp::Static(Rc::new(edge_watch_holder_rules())))
        .on_handle(move |h| {
            if let Some(viewport) = viewport {
                glue::fill_ref_while_mounted(viewport, h.clone());
            }
            if let Some(watch) = watch {
                watch.measure(h, |w| &w.viewport);
            }
        })
        .build()
}

/// The viewport-measuring holder `edge_watched_scroller` puts around a
/// watched (plain `scroll_x`) table's scroller. It must pass the
/// surface's bound through to the scroller: an unstyled node's
/// automatic minimum size is its content (a flex item's `min-height:
/// auto` on web, Taffy's content-based minimum natively), so it grew to
/// every row and the scroller inside it had nothing to scroll — a
/// `scroll_y` plain table showed its first rows and cut the rest off.
/// Content-sized like the scroller (`flex_grow: 0`, `flex_basis:
/// auto`), shrinkable to 0 on both axes, and a column so the scroller
/// fills its width and takes its height.
fn edge_watch_holder_rules() -> StyleRules {
    StyleRules {
        flex_direction: Some(glue::FlexDirection::Column),
        flex_grow: Some(glue::Tokenized::Literal(0.0)),
        flex_shrink: Some(glue::Tokenized::Literal(1.0)),
        flex_basis: Some(glue::Tokenized::Literal(glue::Length::Auto)),
        min_height: Some(glue::Tokenized::Literal(glue::Length::Px(0.0))),
        min_width: Some(glue::Tokenized::Literal(glue::Length::Px(0.0))),
        ..Default::default()
    }
}

/// Every row a table child holds: the row itself, or a footer
/// section's rows (Owned-peeled). Rows come back in order.
fn for_each_row<'a>(el: &'a Element, f: &mut dyn FnMut(&'a Element)) {
    match el {
        Element::Owned { element, .. } => for_each_row(element, f),
        Element::Item { children, .. } if section_of(el).is_some() => {
            for r in children {
                for_each_row(r, f);
            }
        }
        // A reactive `for` / `if`: its rows are built later, at realize,
        // and reach the table's passes through [`map_region_rows`].
        other if runtime_scene::is_region(other) => {}
        other => f(other),
    }
}

/// The span a built cell declares (Owned-peeled; either lowering). A
/// [`ColSpan::Rest`] stays `Rest` until [`table`] resolves it.
pub fn cell_span(cell: &Element) -> ColSpan {
    match cell {
        Element::Owned { element, .. } => cell_span(element),
        Element::Item { data, .. } => {
            if let Some(m) = data.downcast_ref::<PrimCell<CellMarker>>() {
                let mut span = ColSpan::default();
                m.with_mut(|m| span = m.span);
                span
            } else if let Some(c) = data.downcast_ref::<PrimCell<TableCellPrim>>() {
                let mut span = ColSpan::default();
                c.with_mut(|c| span = c.span);
                span
            } else {
                ColSpan::default()
            }
        }
        _ => ColSpan::default(),
    }
}

/// Overwrite a built cell's span (either lowering) — how [`table`]
/// resolves [`ColSpan::Rest`] to a count before mount.
fn set_cell_span(cell: &Element, span: ColSpan) {
    match cell {
        Element::Owned { element, .. } => set_cell_span(element, span),
        Element::Item { data, .. } => {
            if let Some(m) = data.downcast_ref::<PrimCell<CellMarker>>() {
                m.with_mut(|m| m.span = span);
            } else if let Some(c) = data.downcast_ref::<PrimCell<TableCellPrim>>() {
                c.with_mut(|c| c.span = span);
            }
        }
        _ => {}
    }
}

/// The table's column count — its widest row, counting each cell's span
/// (a [`ColSpan::Rest`] counts one) — after which every `Rest` span is
/// rewritten to the count it covers in its row. Both lowerings run
/// this before mount: the browser needs a number in `colspan`, the grid
/// needs a line.
///
/// Rows the table cannot see at build time (a reactive row region) are
/// not counted, the same limit the native grid flattening already has.
fn resolve_spans(rows: &[Element]) -> usize {
    let mut columns = 0usize;
    for r in rows {
        for_each_row(r, &mut |row| {
            let mut n = 0usize;
            visit_row_cells(row, |c| n += cell_span(c).min_columns());
            columns = columns.max(n);
        });
    }
    for r in rows {
        for_each_row(r, &mut |row| {
            let mut at = 0usize;
            visit_row_cells(row, |c| {
                let span = cell_span(c);
                let n = span.resolve(columns.saturating_sub(at));
                if span == ColSpan::Rest {
                    set_cell_span(c, ColSpan::Columns(n as u16));
                }
                at += n;
            });
        });
    }
    columns
}

/// The [`ColumnSpec`] a built cell declares (Owned-peeled; either
/// lowering).
fn cell_column(cell: &Element) -> Option<ColumnSpec> {
    match cell {
        Element::Owned { element, .. } => cell_column(element),
        Element::Item { data, .. } => {
            let mut column = None;
            if let Some(m) = data.downcast_ref::<PrimCell<CellMarker>>() {
                m.with_mut(|m| column = m.column.clone());
            } else if let Some(c) = data.downcast_ref::<PrimCell<TableCellPrim>>() {
                c.with_mut(|c| column = c.column.clone());
            }
            column
        }
        _ => None,
    }
}

/// Each column's sizing: the table-level spec ([`TableProps::columns`])
/// when it has one, else the first single-column cell, in row order, that
/// declares a [`ColumnSpec`]. Run after [`resolve_spans`].
fn column_specs(
    rows: &[Element],
    columns: usize,
    table_level: &[Option<ColumnSpec>],
) -> Vec<Option<ColumnSpec>> {
    let mut specs: Vec<Option<ColumnSpec>> =
        (0..columns).map(|i| table_level.get(i).cloned().flatten()).collect();
    for r in rows {
        for_each_row(r, &mut |row| {
            let mut at = 0usize;
            visit_row_cells(row, |c| {
                let span = cell_span(c).resolve(columns.saturating_sub(at));
                if span == 1 && at < columns && specs[at].is_none() {
                    specs[at] = cell_column(c);
                }
                at += span;
            });
        });
    }
    specs
}

/// Whether the table lays out as grid columns (see [`ColumnTrack`]). Read
/// untracked: the mode is decided once, when the table is built.
fn needs_grid(specs: &[Option<ColumnSpec>]) -> bool {
    glue::untrack(|| specs.iter().flatten().any(|s| s.get().needs_grid()))
}

/// Whether a grid-column table has a `flex` column — one that takes the
/// width the others leave. Read untracked, like [`needs_grid`].
fn has_flex_column(specs: &[Option<ColumnSpec>]) -> bool {
    glue::untrack(|| specs.iter().flatten().any(|s| s.get().flex.is_some()))
}

/// The table node's style in grid-column mode: `display: grid` and one
/// track per column, re-read live so a column width bound to a signal
/// moves its track. A column no cell sized is content-sized, like an
/// unsized [`ColumnTrack`].
///
/// `display: grid` is a constant sheet that premints; the track list is
/// continuous per table, so it rides the inline layer. A raw rules
/// closure would need the runtime style engine, which a `--premint-only`
/// web bundle does not ship.
fn grid_columns_style(specs: Vec<Option<ColumnSpec>>) -> StyleProp {
    fn grid_sheet() -> Rc<runtime_shared::StyleSheet> {
        static KEY: u8 = 0;
        runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
            runtime_shared::StyleSheet::r#static(StyleRules {
                display: Some(DisplayKind::Grid),
                ..Default::default()
            })
            .premint_as("table.v1.grid")
        })
    }
    StyleProp::SheetDynamic(Box::new(move || {
        runtime_shared::StyleApplication::new(grid_sheet()).with_inline(StyleRules {
            grid_template_columns: Some(
                specs
                    .iter()
                    .map(|s| s.as_ref().map_or(TrackSize::MaxContent, |s| s.get().track()))
                    .collect(),
            ),
            ..Default::default()
        })
    }))
}

/// Prepare a web table's rows for grid-column mode.
///
/// - Footer sections move after every body row. A `<tfoot>` is
///   `display: contents` here, so the grid would place its rows wherever
///   they sit in the DOM; the browser's own `<tfoot>`-last rule does not
///   apply to grid items. Native flattens the same way.
/// - Every row, footer section and cell is flagged `grid` for its mount
///   handler (`display: contents` on rows and sections, a span as
///   `grid-column: span n`, explicit table roles).
/// - A row with a style or a bound handle gets the native lowering's
///   row-spanning BACKDROP as its first child — its `<tr>` has no box
///   to paint or measure — and, as on native, every cell is then placed
///   explicitly at its `(row, column)`: a spanning backdrop and auto-flow
///   cells cannot share a grid.
fn into_grid_rows(rows: Vec<Element>) -> Vec<Element> {
    // Header sections first and footer sections last, as the browser
    // lays out `<thead>` / `<tfoot>` in a table — but not in a grid,
    // where they are `display: contents` and place by DOM order.
    let (mut head, mut body, mut foot) = (Vec::new(), Vec::new(), Vec::new());
    for r in rows {
        match section_of(&r) {
            Some(Section::Head) => head.push(r),
            Some(Section::Foot) => foot.push(r),
            _ => body.push(r),
        }
    }
    let head_n = head.len();
    let mut ordered = head;
    ordered.extend(body);
    let foot_from = ordered.len();
    ordered.extend(foot);

    let any_proxy = {
        let mut any = false;
        for r in &ordered {
            for_each_row(r, &mut |row| {
                if let Element::Item { data, .. } = row {
                    if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                        c.with_mut(|p| any |= p.style.is_some() || p.ref_fill.is_some());
                    }
                }
            });
        }
        any
    };
    assert!(!any_proxy || !has_region(&ordered), "{REGION_PROXY}");

    let mut row_line = 0i16;
    for r in ordered.iter_mut() {
        for_each_row_mut(r, &mut |row| {
            row_line += 1;
            // The row's slots (taken only when rows are placed explicitly).
            let mut slots: Option<TableRowPrim> = None;
            match row {
                Element::Item { data, .. } => {
                    if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                        c.with_mut(|p| {
                            p.grid = true;
                            if any_proxy && (p.style.is_some() || p.ref_fill.is_some()) {
                                slots = Some(TableRowPrim {
                                    style: p.style.take(),
                                    ref_fill: p.ref_fill.take(),
                                    grid: false,
                                    data: None,
                                    collapsed: None,
                                    presentational: false,
                                    roles: false,
                                });
                            }
                        });
                    }
                }
                _ => {}
            }
            let mut col_line = 1i16;
            visit_row_cells(row, |cell| {
                let span = cell_span(cell).resolve(1) as i16;
                visit_cell(cell, &mut |_, table_cell| {
                    if let Some(p) = table_cell {
                        p.grid = true;
                    }
                });
                if any_proxy {
                    place_cell(cell, row_line, col_line, span);
                    // The placement carries the span; no inline
                    // `grid-column: span n` to fight it.
                    set_cell_span(cell, ColSpan::Columns(1));
                }
                col_line += span;
            });
            if let Some(slots) = slots {
                if let Element::Item { children, .. } = row {
                    children.insert(0, build_row_backdrop(row_line, slots));
                }
            }
        });
    }
    // Loose body rows go in an explicit `<tbody>` (see [`TableBodyPrim`]),
    // one per run between groups (each group is its own `<tbody>`);
    // header sections lead and footer sections follow.
    let foot = ordered.split_off(foot_from);
    let body = ordered.split_off(head_n);
    let mut sections = ordered;
    let mut loose: Vec<Element> = Vec::new();
    let mut any_group = false;
    for r in body {
        if section_of(&r).is_some() {
            any_group = true;
            if !loose.is_empty() {
                sections.push(item(PrimCell::new(TableBodyPrim), std::mem::take(&mut loose)));
            }
            sections.push(r);
        } else {
            loose.push(r);
        }
    }
    if !loose.is_empty() || !any_group {
        sections.push(item(PrimCell::new(TableBodyPrim), loose));
    }
    sections.extend(foot);
    sections
}

/// [`for_each_row`], mutably — and footer sections are flagged on the
/// way through.
fn for_each_row_mut(el: &mut Element, f: &mut dyn FnMut(&mut Element)) {
    if section_of(el).is_some() {
        set_section_grid(el);
    }
    match el {
        Element::Owned { element, .. } => for_each_row_mut(element, f),
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<TableFootPrim>>().is_some()
                || data.downcast_ref::<PrimCell<TableHeadPrim>>().is_some()
                || data.downcast_ref::<PrimCell<TableGroupPrim>>().is_some() =>
        {
            for r in children.iter_mut() {
                for_each_row_mut(r, f);
            }
        }
        other if runtime_scene::is_region(other) => {}
        other => f(other),
    }
}

// ============================================================================
// Web lowering (scene items). The item constructors are always
// compiled so host tests can drive the registry handlers through the
// SSR backend; the wasm32 build arm below uses them for the app tree.
// ============================================================================

/// Item-payload constructors for the web lowering. `#[doc(hidden)]`:
/// test/handler plumbing, not author surface — apps go through
/// [`table`] / [`table_row`] / [`table_cell`], which pick the right
/// lowering per target.
#[doc(hidden)]
pub mod item_lowering {
    use super::*;

    /// `<table>` item. The caller resolves cell spans first
    /// ([`table`] does, through `resolve_spans`).
    pub fn table_item(children: Vec<Element>, style: Option<StyleProp>, scroll_x: bool) -> Element {
        scrolling_table_item(children, style, scroll_x, false)
    }

    /// `<table>` item for a table that may also own vertical scrolling
    /// ([`TableProps::scroll_y`]).
    pub fn scrolling_table_item(
        children: Vec<Element>,
        style: Option<StyleProp>,
        scroll_x: bool,
        scroll_y: bool,
    ) -> Element {
        name_registration();
        item(
            PrimCell::new(TablePrim { style, scroll_x, scroll_y, grid: false, fills: false, framed: false, ref_fill: None }),
            children,
        )
    }

    /// The whole web table element — span resolution, the `<table>`
    /// item, and (scroll-x, a slot, or an author style) the surface
    /// wrapper. What
    /// [`table`] builds on wasm32; always compiled so host tests can
    /// render the real web shape through the SSR backend.
    pub fn web_table(
        rows: Vec<Element>,
        style: Option<StyleProp>,
        scroll_x: bool,
        header_slot: Option<Element>,
        footer_slot: Option<Element>,
    ) -> Element {
        web_table_from(TableParts {
            rows,
            style,
            scroll_x,
            scroll_y: false,
            header_slot,
            footer_slot,
            columns: Vec::new(),
            on_edges: None,
            on_viewport: None,
            head_corner: None,
            scroller: None,
        })
    }

    /// [`web_table`] for a table that may also own vertical scrolling
    /// ([`TableProps::scroll_y`]).
    pub fn web_scrolling_table(
        rows: Vec<Element>,
        style: Option<StyleProp>,
        scroll_x: bool,
        scroll_y: bool,
    ) -> Element {
        web_table_from(TableParts {
            rows,
            style,
            scroll_x,
            scroll_y,
            header_slot: None,
            footer_slot: None,
            columns: Vec::new(),
            on_edges: None,
            on_viewport: None,
            head_corner: None,
            scroller: None,
        })
    }

    /// [`web_table`] from gathered parts — what [`table`] builds on
    /// wasm32, edge watching included.
    pub(crate) fn web_table_from(parts: TableParts) -> Element {
        name_registration();
        let columns = resolve_spans(&parts.rows);
        let specs = column_specs(&parts.rows, columns, &parts.columns);
        let grid = needs_grid(&specs);
        let wrapped = parts.wrapped();
        let TableParts {
            mut rows, style, scroll_x, scroll_y, header_slot, footer_slot, on_edges, on_viewport, head_corner, scroller, ..
        } = parts;
        apply_row_collapse(&mut rows, !grid);
        let roles = scroll_y && rows.iter().any(is_head);
        lower_region_rows(&mut rows, RegionLowering { native: false, columns, grid, roles, clip: !grid });
        let watch = on_edges.filter(|_| scroll_x).map(EdgeWatch::new);
        let probe = viewport_probe(scroll_x, on_viewport);
        if scroll_y && rows.iter().any(is_head) {
            return split_head::web(
                rows,
                columns,
                specs,
                grid,
                style,
                scroll_x,
                header_slot,
                footer_slot,
                watch,
                probe,
                head_corner,
                scroller,
            );
        }
        // The `<table>` is the scrolled content, so its width is the
        // content width the edges are measured against.
        let ref_fill = watch.clone().map(|watch| {
            Box::new(move |h| watch.measure(h, |w| &w.content))
                as Box<dyn FnOnce(runtime_shared::ViewHandle)>
        });
        // A STYLED plain table is wrapped too, never styled on the
        // `<table>` itself: the reset gives the `<table>` `border-collapse:
        // collapse` (so the cells' dividers merge), and CSS ignores
        // `border-radius` on a table whose borders collapse — the author's
        // rounded frame rendered square. On a surface view the radius
        // applies, and the structure matches the native lowering, whose
        // author style always lands on an outer view around the grid.
        let table = if grid {
            let fills = has_flex_column(&specs);
            item(
                PrimCell::new(TablePrim {
                    style: Some(grid_columns_style(specs)),
                    scroll_x,
                    scroll_y,
                    grid: true,
                    fills,
                    framed: false,
                    ref_fill,
                }),
                into_grid_rows(rows),
            )
        } else {
            item(
                PrimCell::new(TablePrim { style: None, scroll_x, scroll_y, grid: false, fills: false, framed: false, ref_fill }),
                rows,
            )
        };
        if !wrapped && style.is_none() {
            return table;
        }
        // Structure: styled SURFACE > [header slot, content, footer slot],
        // where content is the scroller > `<table>` in scroll-x / scroll-y
        // mode and the bare `<table>` otherwise (slots, or just a style). The author style
        // (border/radius/background — idea-ui's themed surface) sits
        // OUTSIDE the scroller so the frame stays put while the columns
        // scroll inside it; a surface inside the scroller rode along with
        // the content and clipped its own border at the viewport edge.
        // Sticky-pinned cells still pin against the scroller (their NEAREST
        // scroll ancestor — the surface's own overflow clip is further out).
        // The scroller is a flex item of the surface with the browser's
        // default `flex-shrink: 1`, and a scroll container's automatic
        // minimum height is 0, so a `max_height` on the surface bounds it.
        let content = if scroll_x || scroll_y {
            let binding = scroller;
            // The viewport probe, when one listens, is placed against the
            // scroller, so the scroller is its containing block.
            let scroller = match probe {
                Some(probe) => glue::scroll_view(vec![probe, table]).with_style(StyleProp::Sheet(Box::new(
                    StyleApplication::new(split_head::body_scroller_sheet()),
                ))),
                None => glue::scroll_view(vec![table]),
            };
            edge_watched_scroller(
                ScrollerBinding::bind(binding.as_ref(), scroller),
                scroller_axis(scroll_x, scroll_y),
                watch,
                ScrollerBinding::listener(binding.as_ref(), None),
                ScrollerBinding::viewport(binding.as_ref()),
            )
        } else {
            table
        };
        surface_with_slots(content, style, header_slot, footer_slot)
    }

    /// `<tr>` item.
    pub fn row_item(children: Vec<Element>, style: Option<StyleProp>) -> Element {
        item(PrimCell::new(TableRowPrim { style, ref_fill: None, grid: false, data: None, collapsed: None, presentational: false, roles: false }), children)
    }

    /// `<td>` / `<th>` item.
    pub fn cell_item(
        header: bool,
        span: ColSpan,
        children: Vec<Element>,
        style: Option<StyleProp>,
    ) -> Element {
        item(
            PrimCell::new(TableCellPrim {
                header,
                span,
                style,
                on_touch: None,
                on_hover: None,
                ref_fill: None,
                test_id: None,
                column: None,
                grid: false,
                roles: false,
            }),
            children,
        )
    }

    /// Set a built `<td>`/`<th>` item's column sizing — what
    /// [`table_cell`]'s `column` lands as on web.
    pub fn set_cell_column(cell: &Element, column: Option<ColumnSpec>) {
        let mut column = Some(column);
        visit_cell(cell, &mut |_, table_cell| {
            if let (Some(p), Some(c)) = (table_cell, column.take()) {
                p.column = c;
            }
        });
    }
}

#[cfg(target_arch = "wasm32")]
fn build_table(parts: TableParts) -> Element {
    item_lowering::web_table_from(parts)
}

#[cfg(target_arch = "wasm32")]
fn build_row(children: Vec<Element>, style: Option<StyleProp>) -> Element {
    item_lowering::row_item(children, style)
}

#[cfg(target_arch = "wasm32")]
fn build_cell(
    header: bool,
    span: ColSpan,
    column: Option<ColumnSpec>,
    children: Vec<Element>,
    style: Option<StyleProp>,
) -> Element {
    let cell = item_lowering::cell_item(header, span, children, style);
    item_lowering::set_cell_column(&cell, column);
    cell
}

// ============================================================================
// Native lowering (CSS-grid via the glue view builder).
// ============================================================================

/// Native `Table`: outer unstyled passthrough (the author-style target)
/// wrapping the inner grid whose direct children are ALL cells from ALL
/// rows. Peeled row scopes re-attach around the finished element (see
/// the module docs).
///
/// Rows with proxy slots (a bound handle or a row style — see
/// [`TableRowPrim`]) additionally get a row-spanning BACKDROP view.
/// Because a spanning grid item and auto-flow cells cannot mix (auto
/// placement skips occupied cells, which would push every cell out of
/// its row — see [`runtime_shared::GridPlacement`]), the moment ANY row
/// carries a proxy, EVERY cell is placed explicitly at its
/// `(grid_row, grid_column)`. The `table-layout: auto` water-fill in
/// `runtime-layout` attributes explicitly-placed cells to their named
/// column and skips spanning backdrops, so column sizing is identical
/// either way (`regression_table_grid_with_row_backdrops_keeps_column_sizing`
/// pins this).
#[cfg(not(target_arch = "wasm32"))]
fn build_table(parts: TableParts) -> Element {
    let wrapped = parts.wrapped();
    let TableParts {
        mut rows, style, scroll_x, scroll_y, header_slot, footer_slot, columns, on_edges, on_viewport, scroller, ..
    } = parts;
    let watch = on_edges.filter(|_| scroll_x).map(EdgeWatch::new);
    let probe = viewport_probe(scroll_x, on_viewport);
    apply_row_collapse(&mut rows, false);
    // The web clip's sheet, built here too: the premint dump runs this
    // (native) lowering, and emits CSS only for sheets it constructs —
    // a `--premint-only` web bundle panics on a sheet it never saw.
    let _ = clip_sheet();
    let columns_from_spans = resolve_spans(&rows);
    lower_region_rows(
        &mut rows,
        RegionLowering { native: true, columns: columns_from_spans, grid: false, roles: false, clip: false },
    );
    // Read before the rows are flattened: the specs ride the cells.
    let specs = column_specs(&rows, columns_from_spans, &columns);
    let split = scroll_y && rows.iter().any(is_head);
    let (head_rows, rows) = if split { split_head::take_head(rows) } else { (Vec::new(), rows) };
    let mut owneds: Vec<glue::Owned> = Vec::new();
    let mut body: Vec<NativeRow> = Vec::new();
    let mut foot: Vec<NativeRow> = Vec::new();
    for row in rows {
        extract_rows(row, &mut owneds, &mut body, &mut foot, false);
    }
    // A footer section renders after every body row wherever the author
    // put it — what the browser does with `<tfoot>`.
    let mut extracted = body;
    extracted.extend(foot);
    let mut head: Vec<NativeRow> = Vec::new();
    for row in head_rows {
        extract_rows(row, &mut owneds, &mut head, &mut Vec::new(), false);
    }
    let columns = extracted
        .iter()
        .chain(&head)
        .map(|r| r.spans.iter().sum::<usize>())
        .max()
        .unwrap_or(0)
        .max(columns_from_spans);

    if split {
        let sync = split_head::HeadSync::with_body_ref(columns, scroller.as_ref().map(|b| b.handle));
        extracted.insert(
            0,
            split_head::native_sizer_row(
                columns,
                |i| sync.body_sizer_style(i, specs.get(i).cloned().flatten()),
                |i| sync.body_cell(i),
            ),
        );
        head.insert(
            0,
            split_head::native_sizer_row(columns, |i| sync.sizer_style(i, false), |i| sync.head_cell(i)),
        );
        let head_specs = sync.head_specs(&specs);
        let fills = has_flex_column(&specs);
        let body_grid = native_grid(extracted, columns, specs, false);
        let head_grid = native_grid(head, columns, head_specs, true);
        let body_fill = sync.body_grid();
        let edges = watch.clone();
        let content = runtime_vocabulary::builders::view()
            .children(vec![body_grid])
            .style(StyleProp::Static(Rc::new(native_styles::scroll_content_rules(scroll_x, fills))))
            .on_handle(move |h| {
                if let Some(watch) = edges {
                    watch.measure(h.clone(), |w| &w.content);
                }
                body_fill(h);
            })
            .build();
        let on_scroll = sync.clone();
        let body_scroller = edge_watched_scroller(
            glue::scroll_view([split_head::probe(&sync)].into_iter().chain(probe).chain([content]).collect())
                .bind(sync.body_ref())
                .with_style(StyleProp::Sheet(Box::new(
                    StyleApplication::new(split_head::body_scroller_sheet())
                        .with_inline(native_styles::scroll_wrapper_rules(scroll_x)),
                ))),
            scroller_axis(scroll_x, true),
            watch,
            ScrollerBinding::listener(
                scroller.as_ref(),
                Some(Rc::new(move |x, y| on_scroll.on_body_scroll(x, y))),
            ),
            ScrollerBinding::viewport(scroller.as_ref()),
        );
        let frame = glue::view(vec![split_head::head_strip(&sync, head_grid), body_scroller])
            .with_style(StyleProp::Sheet(Box::new(StyleApplication::new(split_head::frame_sheet()))))
            .into_element();
        let mut el = surface_with_slots(frame, style, header_slot, footer_slot);
        for owned in owneds {
            el = runtime_scene::owned(el, owned);
        }
        return el;
    }

    let fills = has_flex_column(&specs);
    let inner = native_grid(extracted, columns, specs, false);
    let mut el = if scroll_x || scroll_y {
        // Structure: styled SURFACE > [header slot, scroll_view >
        // content > grid, footer slot] — the web lowering's mirror. The
        // author-style surface stays OUTSIDE the scroller so its
        // border/radius don't ride along with the scrolled columns or
        // rows. With `scroll_x` the content node carries the "at least
        // the scroller's width" floor so a narrow table still fills while
        // a wide one overflows and scrolls. Sticky cells (frozen columns,
        // a pinned header) register against this scroll view. The
        // scroller is content-sized but shrinkable (a scroll node's
        // automatic minimum size is 0), so a `max_height` on the surface
        // bounds it and the rows scroll — see `scroll_wrapper_rules`.
        // The content node is what scrolls, so its width is the content
        // width the edges are measured against.
        let binding = scroller;
        let mut content = runtime_vocabulary::builders::view()
            .children(vec![inner])
            .style(StyleProp::Static(Rc::new(native_styles::scroll_content_rules(scroll_x, fills))));
        if let Some(watch) = watch.clone() {
            content = content.on_handle(move |h| watch.measure(h, |w| &w.content));
        }
        // The viewport probe, when one listens, is placed against the
        // scroller, so the scroller is its containing block.
        let scroller = match probe {
            Some(probe) => glue::scroll_view(vec![probe, content.build()]).with_style(StyleProp::Sheet(Box::new(
                StyleApplication::new(split_head::body_scroller_sheet())
                    .with_inline(native_styles::scroll_wrapper_rules(scroll_x)),
            ))),
            None => glue::scroll_view(vec![content.build()]).with_style(StyleProp::Static(Rc::new(
                native_styles::scroll_wrapper_rules(scroll_x),
            ))),
        };
        let scroller = edge_watched_scroller(
            ScrollerBinding::bind(binding.as_ref(), scroller),
            scroller_axis(scroll_x, scroll_y),
            watch,
            ScrollerBinding::listener(binding.as_ref(), None),
            ScrollerBinding::viewport(binding.as_ref()),
        );
        surface_with_slots(scroller, style, header_slot, footer_slot)
    } else if wrapped {
        // Slots without scroll-x: surface > [header, grid holder,
        // footer]. The holder mirrors the plain table's outer node so
        // the grid still fills the surface's width.
        let holder = glue::view(vec![inner]).into_element();
        surface_with_slots(holder, style, header_slot, footer_slot)
    } else {
        // Outer node: the author-style target. The framework's default
        // cross-axis stretch makes the inner grid fill this node's width.
        let outer = glue::view(vec![inner]);
        match style {
            Some(style) => outer.with_style(style).into_element(),
            None => outer.into_element(),
        }
    };
    // Re-attach every peeled row scope: the cells' reactive props (the
    // clickable-row hover style) read signals those scopes own, so they
    // must live exactly as long as the flattened subtree.
    for owned in owneds {
        el = runtime_scene::owned(el, owned);
    }
    el
}

/// The native grid of `rows`: one node whose direct children are every
/// row's cells. Rows with proxy slots get their backdrop, and a span or a
/// proxy anywhere places every cell explicitly (see [`build_table`]).
///
/// The grid's sheet (display:grid + N tracks) is one level below the
/// author-style target so it survives a `.with_style(...)` on the outer
/// node. All-`auto` tracks get the browser auto-table sizing in
/// `runtime-layout`; a column with `flex` / `max_width` makes them
/// explicit grid tracks instead — and so does `tracks`, for a grid whose
/// tracks are always explicit (a split head's).
#[cfg(not(target_arch = "wasm32"))]
fn native_grid(rows: Vec<NativeRow>, columns: usize, specs: Vec<Option<ColumnSpec>>, tracks: bool) -> Element {
    let any_proxy = rows
        .iter()
        .any(|r| r.slots.as_ref().is_some_and(|s| s.style.is_some() || s.ref_fill.is_some()));
    // A spanning cell is a multi-track grid item, and auto-flow cannot
    // carry one safely: the layout's column attribution counts auto-flow
    // children in document order, and a span occupies several tracks
    // while counting as one child. Explicit placement throughout, as
    // for row proxies.
    let any_span = rows.iter().any(|r| r.spans.iter().any(|s| *s != 1));
    // Rows a reactive region builds come and go after the table is built,
    // so no cell can be given a row line. Every cell is placed by COLUMN
    // only (`grid_column`, the row auto): the grid's auto-placement then
    // walks the rows in order, starting a new row whenever a cell's
    // column is left of the previous one — spans included — and the
    // layout attributes each cell to the column its line names.
    let any_region = rows.iter().any(|r| r.region.is_some());

    let mut grid_children: Vec<Element> = Vec::new();
    if any_region {
        assert!(!any_proxy, "{REGION_PROXY}");
        for row in rows {
            if let Some(region) = row.region {
                grid_children.push(region);
                continue;
            }
            let mut col_line = 1i16;
            for (cell, span) in row.cells.into_iter().zip(row.spans) {
                place_cell_column(&cell, col_line, span as i16);
                col_line += span as i16;
                grid_children.push(cell);
            }
        }
    } else if !any_proxy && !any_span {
        // Fast path — auto-flow, exactly the pre-proxy lowering.
        for row in rows {
            grid_children.extend(row.cells);
        }
    } else {
        for (r, row) in rows.into_iter().enumerate() {
            let row_line = (r + 1) as i16;
            if let Some(slots) = row.slots {
                if slots.style.is_some() || slots.ref_fill.is_some() {
                    grid_children.push(build_row_backdrop(row_line, slots));
                }
            }
            let mut col_line = 1i16;
            for (cell, span) in row.cells.into_iter().zip(row.spans) {
                place_cell(&cell, row_line, col_line, span as i16);
                col_line += span as i16;
                grid_children.push(cell);
            }
        }
    }
    let grid = glue::view(grid_children);
    if tracks || needs_grid(&specs) {
        grid.with_style(grid_columns_style(specs)).into_element()
    } else {
        grid.with_style(native_styles::grid_sheet(columns)).into_element()
    }
}

/// One native row, mid-flatten: its cells plus the row marker's slots
/// (if the row lowered to a [`TableRowPrim`] marker).
#[cfg(not(target_arch = "wasm32"))]
struct NativeRow {
    cells: Vec<Element>,
    /// Columns each cell covers (parallel to `cells`, spans resolved).
    spans: Vec<usize>,
    slots: Option<TableRowPrim>,
    /// A reactive region standing where its rows will render, already
    /// mapped by [`lower_region_rows`]; `cells` is empty.
    region: Option<Element>,
}

/// Build the row-proxy backdrop: an empty view spanning every column of
/// its grid row, inserted BEFORE the row's cells so it paints beneath
/// them. Carries the row's style and hands its handle to `ref_fill` at
/// mount — the geometry surface for drop targeting / row frames. Native,
/// and a grid-column web table (whose `<tr>` is `display: contents`, so
/// it has no box of its own to hand out).
fn build_row_backdrop(row_line: i16, slots: TableRowPrim) -> Element {
    use runtime_shared::GridPlacement;
    let placement = StyleRules {
        grid_row: Some(GridPlacement::Line(row_line)),
        grid_column: Some(GridPlacement::SPAN_ALL),
        ..Default::default()
    };
    let style = compose_rules(slots.style, placement);
    let mut b = runtime_vocabulary::builders::view().style(style);
    if let Some(fill) = slots.ref_fill {
        b = b.on_handle(move |h| fill(h));
    }
    b.build()
}

/// Native `TableRow`: lowers to a [`TableRowPrim`] marker item wrapping
/// the cells. [`table`] consumes the marker at build time (flattening
/// the cells into the grid and turning the slots into the row
/// backdrop); it must not escape into realize — a `table_row` used
/// outside a `table` panics there as an unregistered payload, which is
/// the loud failure the scene registry promises.
#[cfg(not(target_arch = "wasm32"))]
fn build_row(children: Vec<Element>, style: Option<StyleProp>) -> Element {
    item(PrimCell::new(TableRowPrim { style, ref_fill: None, grid: false, data: None, collapsed: None, presentational: false, roles: false }), children)
}

/// Native `TableCell`: a plain view that becomes a grid item; the
/// column track sizes its width. Author style REPLACES the SDK's
/// default cell sheet. A cell covering more than one column, or
/// declaring a [`ColumnSpec`], is wrapped in a [`CellMarker`] that
/// [`table`] unwraps.
#[cfg(not(target_arch = "wasm32"))]
fn build_cell(
    _header: bool,
    span: ColSpan,
    column: Option<ColumnSpec>,
    children: Vec<Element>,
    style: Option<StyleProp>,
) -> Element {
    let styled = match style {
        Some(style) => glue::view(children).with_style(style),
        None => glue::view(children).with_style(native_styles::cell_sheet()),
    };
    let cell = styled.into_element();
    if span.is_single() && column.is_none() {
        cell
    } else {
        item(PrimCell::new(CellMarker { span, column }), vec![cell])
    }
}

/// Unwrap a native cell's [`CellMarker`] (Owned-peeled, scope
/// re-attached), returning the bare cell view and its column count.
fn unwrap_cell(cell: Element) -> (Element, usize) {
    match cell {
        Element::Owned { element, owned } => {
            let (inner, span) = unwrap_cell(*element);
            (runtime_scene::owned(inner, owned), span)
        }
        Element::Item { data, mut children, .. }
            if data.downcast_ref::<PrimCell<CellMarker>>().is_some() =>
        {
            let span = data
                .downcast_ref::<PrimCell<CellMarker>>()
                .expect("guard just checked this downcast")
                .take()
                .span
                .resolve(1);
            let inner = children.pop().expect("a span marker wraps exactly one cell");
            (inner, span)
        }
        other => (other, 1),
    }
}

/// Pull a table child's rows out so their cells can be parented
/// directly under the grid, sorting them into body and footer. A row
/// lowers to a [`TableRowPrim`] marker item (whose children are the
/// cells); a [`TableFootPrim`] section holds rows; a `#[component]` body
/// that created reactive state arrives `Owned`-wrapped — peel it and
/// KEEP the scope (pushed into `owneds`, re-attached by the caller). A
/// bare fragment (legacy shape) is a slotless row; any other stray
/// element is treated as a single one-cell row so nothing silently
/// vanishes.
#[cfg(not(target_arch = "wasm32"))]
fn extract_rows(
    el: Element,
    owneds: &mut Vec<glue::Owned>,
    body: &mut Vec<NativeRow>,
    foot: &mut Vec<NativeRow>,
    in_foot: bool,
) {
    let push = |row: NativeRow, body: &mut Vec<NativeRow>, foot: &mut Vec<NativeRow>| {
        if in_foot {
            foot.push(row)
        } else {
            body.push(row)
        }
    };
    let row_of = |cells: Vec<Element>, slots: Option<TableRowPrim>| {
        let (cells, spans): (Vec<Element>, Vec<usize>) = cells.into_iter().map(unwrap_cell).unzip();
        NativeRow { cells, spans, slots, region: None }
    };
    match el {
        // Guarded rather than destructure-and-rebuild: rebuilding an
        // `Element::Item` from its parts DROPS anything else the variant
        // carries (under `ui-overlay`, the node's origin tag), so a
        // non-row item is passed through whole by the catch-all arm
        // below instead.
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<TableRowPrim>>().is_some() =>
        {
            let cell = data
                .downcast_ref::<PrimCell<TableRowPrim>>()
                .expect("guard just checked this downcast");
            push(row_of(children, Some(cell.take())), body, foot);
        }
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<TableFootPrim>>().is_some() =>
        {
            for r in children {
                extract_rows(r, owneds, body, foot, true);
            }
        }
        // A header or group section: its rows lay out in place.
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<TableHeadPrim>>().is_some()
                || data.downcast_ref::<PrimCell<TableGroupPrim>>().is_some() =>
        {
            for r in children {
                extract_rows(r, owneds, body, foot, in_foot);
            }
        }
        Element::Fragment(children) => push(row_of(children, None), body, foot),
        Element::Owned { element, owned } => {
            owneds.push(owned);
            extract_rows(*element, owneds, body, foot, in_foot);
        }
        // Its rows render where it stands, lowered as they are built.
        region if runtime_scene::is_region(&region) => push(
            NativeRow { cells: Vec::new(), spans: Vec::new(), slots: None, region: Some(region) },
            body,
            foot,
        ),
        other => push(row_of(vec![other], None), body, foot),
    }
}

/// Layer `overlay` rules onto whatever [`StyleProp`] shape a node
/// already carries, returning the composed prop. Grid plumbing: native
/// always, web only for a grid-column table (an auto `<table>` takes no
/// placement).
fn compose_rules(prop: Option<StyleProp>, overlay: StyleRules) -> StyleProp {
    match prop {
        None => StyleProp::Static(Rc::new(overlay)),
        Some(StyleProp::Static(rules)) => {
            StyleProp::Static(Rc::new((*rules).clone().merge(&overlay)))
        }
        Some(StyleProp::Dynamic(f)) => {
            let overlay = Rc::new(overlay);
            StyleProp::Dynamic(Box::new(move || {
                Rc::new((*f()).clone().merge(&overlay))
            }))
        }
        Some(StyleProp::Sheet(app)) => {
            StyleProp::Sheet(Box::new(app.with_inline_merged(overlay)))
        }
        Some(StyleProp::SheetDynamic(f)) => {
            let overlay_cell = std::cell::RefCell::new(overlay);
            StyleProp::SheetDynamic(Box::new(move || {
                f().with_inline_merged(overlay_cell.borrow().clone())
            }))
        }
        Some(other) => {
            // Remaining shapes (signal-class selection) can't carry an
            // overlay; keep them and say so once rather than silently
            // dropping the placement.
            runtime_shared::unsupported::warn_once(
                "table.style_compose",
                "table SDK: a cell/backdrop style shape that cannot carry \
                 grid placement or width-floor overlays (signal-class \
                 selection) — the overlay was skipped; the table's layout \
                 may be wrong",
            );
            other
        }
    }
}

/// Layer a LIVE overlay onto a node's style: `overlay()` is read on every
/// resolve, and `None` leaves the style as it is. A sheet application
/// stays an application (the overlay rides its inline layer), so a cell
/// keeps its preminted classes. See [`compose_rules`] for the static form.
fn compose_live(prop: Option<StyleProp>, overlay: Rc<dyn Fn() -> Option<StyleRules>>) -> StyleProp {
    match prop {
        Some(StyleProp::Sheet(app)) => StyleProp::SheetDynamic(Box::new(move || match overlay() {
            Some(rules) => app.clone().with_inline_merged(rules),
            None => (*app).clone(),
        })),
        Some(StyleProp::SheetDynamic(f)) => StyleProp::SheetDynamic(Box::new(move || match overlay() {
            Some(rules) => f().with_inline_merged(rules),
            None => f(),
        })),
        Some(StyleProp::Static(base)) => StyleProp::Dynamic(Box::new(move || match overlay() {
            Some(rules) => Rc::new((*base).clone().merge(&rules)),
            None => base.clone(),
        })),
        Some(StyleProp::Dynamic(f)) => StyleProp::Dynamic(Box::new(move || match overlay() {
            Some(rules) => Rc::new((*f()).clone().merge(&rules)),
            None => f(),
        })),
        None => StyleProp::Dynamic(Box::new(move || Rc::new(overlay().unwrap_or_default()))),
        Some(other) => {
            runtime_shared::unsupported::warn_once(
                "table.style_compose_live",
                "table SDK: a cell style shape that cannot carry a live overlay \
                 (signal-class selection) — a collapsed row's cell keeps its height",
            );
            other
        }
    }
}

/// What a collapsed row's cells take: no height, no vertical padding, no
/// divider, content clipped.
fn collapsed_cell_rules() -> StyleRules {
    let zero = || Some(glue::Tokenized::Literal(glue::Length::Px(0.0)));
    StyleRules {
        max_height: zero(),
        min_height: zero(),
        padding_top: zero(),
        padding_bottom: zero(),
        border_bottom_width: Some(glue::Tokenized::Literal(0.0)),
        border_top_width: Some(glue::Tokenized::Literal(0.0)),
        overflow: Some(runtime_shared::Overflow::Hidden),
        ..Default::default()
    }
}

/// The static sheet a collapsible cell's content clip carries (web auto
/// tables) — empty, so the clip premints; the collapse rides its inline
/// layer.
fn clip_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules::default()).premint_as("table.v1.clip")
    })
}

/// Apply every collapsible row's live collapse ([`set_row_collapsed`]) to
/// its cells, before the rows are laid out: each cell takes
/// [`collapsed_cell_rules`] while the row is collapsed. `clip_content`
/// (an auto-layout web `<table>`, whose `<td>` ignores `max-height`) also
/// wraps each cell's content in a [`TableCellClipPrim`] that clips to zero
/// height. Done for every cell the row holds at build, the ones a theme
/// layer added included.
fn apply_row_collapse(rows: &mut [Element], clip_content: bool) {
    for r in rows.iter_mut() {
        // `visit_rows_mut`, not `for_each_row_mut`: that one flags the
        // sections for grid mode, and an auto `<table>`'s sections must
        // keep their table display.
        visit_rows_mut(r, |row| collapse_row(row, clip_content));
    }
}

/// [`apply_row_collapse`] for one row.
fn collapse_row(row: &mut Element, clip_content: bool) {
    let mut collapsed: Option<Rc<dyn Fn() -> bool>> = None;
    if let Element::Item { data, .. } = &*row {
        if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
            c.with_mut(|p| collapsed = p.collapsed.clone());
        }
    }
    let Some(collapsed) = collapsed else { return };
    let Some(cells) = row_cells_mut(row) else { return };
    for cell in cells.iter_mut() {
        let flag = collapsed.clone();
        let overlay: Rc<dyn Fn() -> Option<StyleRules>> =
            Rc::new(move || flag().then(collapsed_cell_rules));
        let mut overlay = Some(overlay);
        visit_cell(cell, &mut |view, table_cell| {
            let slot = match (view, table_cell) {
                (Some(p), _) => &mut p.style,
                (_, Some(p)) => &mut p.style,
                _ => return,
            };
            if let Some(o) = overlay.take() {
                *slot = Some(compose_live(slot.take(), o));
            }
        });
        if clip_content {
            let flag = collapsed.clone();
            wrap_cell_content(cell, move |content| {
                let style = StyleProp::SheetDynamic(Box::new(move || {
                    let app = runtime_shared::StyleApplication::new(clip_sheet());
                    if flag() {
                        app.with_inline(StyleRules {
                            max_height: Some(glue::Tokenized::Literal(glue::Length::Px(0.0))),
                            ..Default::default()
                        })
                    } else {
                        app
                    }
                }));
                item(PrimCell::new(TableCellClipPrim { style }), content)
            });
        }
    }
}

/// Replace a built cell's content with `wrap(content)` (Owned-peeled,
/// through a [`CellMarker`]). No-op for a non-cell.
fn wrap_cell_content(cell: &mut Element, wrap: impl FnOnce(Vec<Element>) -> Element) {
    match cell {
        Element::Owned { element, .. } => wrap_cell_content(element, wrap),
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<CellMarker>>().is_some() =>
        {
            if let Some(inner) = children.first_mut() {
                wrap_cell_content(inner, wrap);
            }
        }
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<prims::ViewPrim>>().is_some()
                || data.downcast_ref::<PrimCell<TableCellPrim>>().is_some() =>
        {
            let content = std::mem::take(children);
            children.push(wrap(content));
        }
        _ => {}
    }
}

/// Post-process a built cell with its explicit grid position — the native
/// grid item's style, or a grid-column web table's `<td>`/`<th>`.
/// Reaches through the payload cell like [`set_cell_style`]; sound for
/// the same reason (pre-mount, taken exactly once by realize).
fn place_cell(cell: &Element, row_line: i16, col_line: i16, span: i16) {
    use runtime_shared::GridPlacement;
    let placement = StyleRules {
        grid_row: Some(GridPlacement::Line(row_line)),
        grid_column: Some(if span > 1 {
            GridPlacement::Lines(col_line, col_line + span)
        } else {
            GridPlacement::Line(col_line)
        }),
        ..Default::default()
    };
    let mut placement = Some(placement);
    visit_cell(cell, &mut |view, table_cell| {
        let slot = match (view, table_cell) {
            (Some(p), _) => &mut p.style,
            (_, Some(p)) => &mut p.style,
            _ => return,
        };
        if let Some(rules) = placement.take() {
            *slot = Some(compose_rules(slot.take(), rules));
        }
    });
}

/// Place a built cell by column only — `grid_column` at `col_line`
/// (spanning `span` tracks), the row left to auto-placement. How a native
/// table with reactive regions places every cell (see [`native_grid`]).
fn place_cell_column(cell: &Element, col_line: i16, span: i16) {
    use runtime_shared::GridPlacement;
    let placement = StyleRules {
        grid_column: Some(if span > 1 {
            GridPlacement::Lines(col_line, col_line + span)
        } else {
            GridPlacement::Line(col_line)
        }),
        ..Default::default()
    };
    let mut placement = Some(placement);
    visit_cell(cell, &mut |view, table_cell| {
        let slot = match (view, table_cell) {
            (Some(p), _) => &mut p.style,
            (_, Some(p)) => &mut p.style,
            _ => return,
        };
        if let Some(rules) = placement.take() {
            *slot = Some(compose_rules(slot.take(), rules));
        }
    });
}

/// Why a table can't mix reactive rows with a row proxy.
const REGION_PROXY: &str = "table: rows built by a reactive `for` or `if` (one that reads a signal) \
     can't share a table with a row that has a bound handle or a row style \
     (idea-ui: `TableRow(bind_to = …)`). Such a row is placed on an explicit grid \
     row, and a reactive row has none. Rebuild the table when the row list \
     changes instead: read the signal in a `match` outside the table and write \
     the rows with a plain `for` over a Vec.";

/// How [`build_table`] lowers the rows a reactive region builds — what it
/// does once, at build, to the rows written out.
struct RegionLowering {
    /// The native grid lowering: a row becomes its column-placed cells.
    /// Otherwise the web `<table>` lowering, which keeps the row. Chosen
    /// by the caller, not the target: host tests render the web lowering
    /// through the SSR backend.
    native: bool,
    /// The table's column count, for a [`ColSpan::Rest`] cell.
    columns: usize,
    /// A grid-column web table: rows, sections and cells flagged `grid`.
    grid: bool,
    /// A web split-head table: rows and cells say their roles.
    roles: bool,
    /// Wrap a collapsible row's cell content in a clip block (an auto web
    /// `<table>`, see [`apply_row_collapse`]).
    clip: bool,
}

/// Whether any of a table's children is (or holds, in a section) a
/// reactive region — a `for` over a signal, an `if` / `match` that reads
/// one — whose rows are built after the table.
pub fn has_region(rows: &[Element]) -> bool {
    fn walk(el: &Element) -> bool {
        match el {
            region if runtime_scene::is_region(region) => true,
            Element::Owned { element, .. } => walk(element),
            Element::Item { children, .. } if section_of(el).is_some() => children.iter().any(walk),
            _ => false,
        }
    }
    rows.iter().any(walk)
}

/// Lower, as they are built, the rows of every reactive region among
/// `rows` the way the table lowered its written rows. Native turns each
/// row into its cells, placed by column (see [`native_grid`]).
fn lower_region_rows(rows: &mut [Element], how: RegionLowering) {
    let RegionLowering { native, columns, grid, roles, clip } = how;
    let row: Rc<dyn Fn(&mut Element)> = Rc::new(move |row| {
        let mut is_row = false;
        if let Element::Item { data, .. } = &*row {
            if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                is_row = true;
                c.with_mut(|p| {
                    assert!(p.style.is_none() && p.ref_fill.is_none(), "{REGION_PROXY}");
                    p.grid = grid;
                    p.roles |= roles;
                });
            }
        }
        if !is_row {
            return;
        }
        let mut at = 0usize;
        visit_row_cells(row, |c| {
            let span = cell_span(c);
            let n = span.resolve(columns.saturating_sub(at));
            if span == ColSpan::Rest {
                set_cell_span(c, ColSpan::Columns(n as u16));
            }
            at += n;
            visit_cell(c, &mut |_, table_cell| {
                if let Some(p) = table_cell {
                    p.grid |= grid;
                    p.roles |= roles;
                }
            });
        });
        collapse_row(row, clip);
        if native {
            let Element::Item { children, .. } = row else { return };
            let mut col_line = 1i16;
            let cells: Vec<Element> = std::mem::take(children)
                .into_iter()
                .map(|cell| {
                    let (cell, span) = unwrap_cell(cell);
                    place_cell_column(&cell, col_line, span as i16);
                    col_line += span as i16;
                    cell
                })
                .collect();
            *row = Element::Fragment(cells);
        }
    });
    // A section a region builds: flagged for a grid table on web; on
    // native it dissolves into its (already lowered) rows, as the written
    // sections do.
    let section: Rc<dyn Fn(&mut Element)> = Rc::new(move |section| {
        if !native {
            if grid {
                set_section_grid(section);
            }
        } else if let Element::Item { children, .. } = section {
            *section = Element::Fragment(std::mem::take(children));
        }
    });
    let pass = RegionPass { row, section: Some(section) };
    for r in rows.iter_mut() {
        map_regions(r, &pass);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native_styles {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// The sizing function applied to every table column: `auto`.
    ///
    /// An all-`Auto` column grid is the signal `runtime-layout` uses to
    /// run its `table-layout: auto` column sizing (short columns hug
    /// content, a text-heavy column absorbs the remaining width and
    /// wraps). `min-content` is unusable as a track floor here —
    /// a text measure can report ~0 for a long unbroken token — so the water-fill
    /// column sizing in `runtime-layout` measures per-cell max-content
    /// instead.
    fn column_track() -> TrackSize {
        TrackSize::Auto
    }

    runtime_tls::thread_local! {
        // Cache one grid sheet per column count — the style resolver
        // dedups applications by sheet pointer, so reusing a sheet
        // across same-width tables keeps the class table small.
        static GRID_SHEETS: RefCell<HashMap<usize, Rc<StyleSheet>>> = RefCell::new(HashMap::new());
        static CELL_SHEET: RefCell<Option<Rc<StyleSheet>>> = RefCell::new(None);
    }

    /// Grid sheet for an `n`-column table: `display: grid` plus `n`
    /// identical column tracks (row-major auto-flow re-groups the
    /// flattened cells into rows).
    pub(super) fn grid_sheet(n: usize) -> Rc<StyleSheet> {
        // An empty table has no columns; a 1-track grid lays out a
        // single column harmlessly.
        let n = n.max(1);
        GRID_SHEETS.with(|slot| {
            slot.borrow_mut()
                .entry(n)
                .or_insert_with(|| {
                    let tracks: Vec<TrackSize> = (0..n).map(|_| column_track()).collect();
                    Rc::new(StyleSheet::new(move |_vs: &VariantSet| StyleRules {
                        display: Some(DisplayKind::Grid),
                        grid_template_columns: Some(tracks.clone()),
                        ..Default::default()
                    }))
                })
                .clone()
        })
    }

    /// The scroll content node's rules. With `scroll_x`, a width floor:
    /// at least the scroller's width (percent resolves against the enclosing scroll
    /// view), free to grow past it — the native mirror of the web
    /// `min-width: 100%; width: max-content` strategy. `flex_shrink: 0`
    /// is load-bearing: without it the scroller's flex line squeezes
    /// the surface back to the viewport width and nothing ever
    /// overflows (the horizontal twin of the vertical min-height-percent
    /// shrink trap). Pinned by
    /// `regression_scroll_x_table_floors_at_scroller_width_and_overflows_past_it`
    /// in `runtime-layout`.
    ///
    /// With a fill (`fr`) column (`fills`), the content is the scroller's
    /// width instead, floored at its min-content width: the fill column
    /// takes what the other columns leave and truncates, and the table
    /// overflows only once the other columns plus the fill column's
    /// `min_width` no longer fit — the web's `width: 100%; min-width:
    /// min-content`. The floor is the flex item's automatic minimum
    /// (`min_width: Auto`), which is its min-content width. Not the
    /// default above: as horizontal-scroll content an unsized node is
    /// laid out at max-content, which sizes an `fr` track to its whole
    /// one-line content. Pinned by `table_flex_column_scroll_x_layout`
    /// in idea-ui.
    ///
    /// A scroll-y-only table (`scroll_x == false`) takes no floor: its
    /// content is a cross-axis child of a column scroller and stretches
    /// to the scroller's width, so the columns fill and wrap as in a
    /// plain table. `flex_shrink: 0` still holds the rows at their full
    /// height on the scroll axis — without it they would squeeze into
    /// the bounded scroller and nothing would scroll.
    pub(super) fn scroll_content_rules(scroll_x: bool, fills: bool) -> StyleRules {
        let pct = |v| glue::Tokenized::Literal(glue::Length::Percent(v));
        let (width, min_width) = match (scroll_x, fills) {
            (true, true) => (Some(pct(100.0)), Some(glue::Tokenized::Literal(glue::Length::Auto))),
            (true, false) => (None, Some(pct(100.0))),
            (false, _) => (None, None),
        };
        StyleRules {
            width,
            min_width,
            flex_shrink: Some(glue::Tokenized::Literal(0.0)),
            ..Default::default()
        }
    }

    /// Style for the scroller itself. With `scroll_x`: content on the X
    /// MAIN axis, and CONTENT height. With the default Column direction the
    /// table content would be a CROSS-axis child — stretch-clamped to
    /// the scroller's width, never able to overflow it, so there would
    /// be nothing to scroll. `flex_grow: 0` + `flex_basis: auto`
    /// override the scroll primitive's fill-the-parent seed
    /// (`flex_grow: 1` / `flex_basis: 0`): inside the content-sized
    /// table surface that seed collapses the scroller to zero height —
    /// the same trap the idea-ui Modal hit
    /// (`regression_modal_scroller_content_sized_then_capped`).
    ///
    /// A `scroll_x` scroller also aligns its content to the START of the
    /// cross (Y) axis: a two-axis (`scroll_y`) scroller bounded by the
    /// surface is shorter than its content, and a stretched content node
    /// would be clamped to that height with the rows spilling out of it.
    /// A scroll-y-only scroller keeps the default Column direction, where
    /// Y is the main axis and the content's `flex_shrink: 0` holds it.
    /// Either way the scroller stays shrinkable (Taffy's default
    /// `flex_shrink: 1`, and a scroll node's automatic minimum is 0), so a
    /// bounded surface caps it. Pinned by
    /// `two_axis_table_scroller_hugs_short_content_and_caps_tall_content`
    /// in `runtime-layout`.
    pub(super) fn scroll_wrapper_rules(scroll_x: bool) -> StyleRules {
        StyleRules {
            flex_direction: scroll_x.then_some(glue::FlexDirection::Row),
            align_items: scroll_x.then_some(glue::AlignItems::FlexStart),
            flex_grow: Some(glue::Tokenized::Literal(0.0)),
            flex_basis: Some(glue::Tokenized::Literal(glue::Length::Auto)),
            ..Default::default()
        }
    }

    pub(super) fn cell_sheet() -> Rc<StyleSheet> {
        CELL_SHEET.with(|slot| {
            slot.borrow_mut()
                .get_or_insert_with(|| {
                    Rc::new(StyleSheet::new(|_vs: &VariantSet| StyleRules {
                        // A cell is a grid item; the column track sizes
                        // its width. Stack the cell's own content
                        // vertically so multi-line content wraps
                        // naturally inside the column.
                        flex_direction: Some(glue::FlexDirection::Column),
                        ..Default::default()
                    }))
                })
                .clone()
        })
    }
}

// ============================================================================
// Built-cell post-processing — the payload-side home of the cell
// introspection idea-ui's clickable-row feature needs (see the crate
// docs). Both lowerings are handled, so the callers stay
// target-agnostic.
// ============================================================================

/// Layer reactive axis selections over a built cell's EXISTING style,
/// whatever shape that style has. Returns whether a cell style was
/// actually wrapped.
///
/// This is what a row overlay reaches for. A read-then-replace pair
/// (read the style, write it back with [`set_cell_style`]) can only see
/// a STATIC [`StyleProp::Sheet`], so a cell whose
/// style is already reactive — a column pinned to a width that moves
/// under a resize drag, say — would silently keep its style and lose the
/// overlay entirely, with nothing logged. The failure is invisible in
/// the common case (most cells in the row are static, so the row looks
/// hovered) and reads as one column refusing to take the row's
/// highlight.
///
/// Both reactive shapes end up as [`StyleProp::SheetDynamic`]: a static
/// application is captured and re-mapped per evaluation, a dynamic one
/// is composed with `f` around it, so the cell's own reactive inputs
/// keep their subscriptions and `f`'s are added to them.
///
/// A style the sheet engine cannot see through — a preminted class, a
/// resolved-rules closure, or no style at all — is left exactly as it
/// was and `false` comes back: composition needs an application, and
/// there is none to compose with.
///
/// Sound for the same reason [`set_cell_style`] is: the payload is not
/// yet mounted, and realization takes it exactly once after this
/// returns.
pub fn map_cell_style(
    cell: &Element,
    f: Rc<dyn Fn(StyleApplication) -> StyleApplication>,
) -> bool {
    let mut f = Some(f);
    let mut wrapped = false;
    visit_cell(cell, &mut |view, table_cell| {
        let slot = if let Some(p) = view {
            &mut p.style
        } else if let Some(p) = table_cell {
            &mut p.style
        } else {
            return;
        };
        let Some(f) = f.take() else { return };
        match slot.take() {
            Some(StyleProp::Sheet(app)) => {
                let app = *app;
                *slot = Some(StyleProp::SheetDynamic(Box::new(move || f(app.clone()))));
                wrapped = true;
            }
            Some(StyleProp::SheetDynamic(g)) => {
                *slot = Some(StyleProp::SheetDynamic(Box::new(move || f(g()))));
                wrapped = true;
            }
            // Not an application — put it back untouched.
            other => *slot = other,
        }
    });
    wrapped
}

/// Re-select a built cell's sheet application WITHOUT making it
/// reactive: a static [`StyleProp::Sheet`] stays a static sheet (so it
/// can still premint), a reactive [`StyleProp::SheetDynamic`] has `f`
/// composed around it. Returns whether a cell style was mapped.
///
/// The static counterpart of [`map_cell_style`], for row- and
/// table-level settings that are fixed when the table is built — a
/// row's tone, a footer section, a table's density. Reaching for
/// [`map_cell_style`] there would turn every cell's style into a
/// closure for a selection that never changes.
pub fn map_cell_application(
    cell: &Element,
    f: Rc<dyn Fn(StyleApplication) -> StyleApplication>,
) -> bool {
    let mut f = Some(f);
    let mut mapped = false;
    visit_cell(cell, &mut |view, table_cell| {
        let slot = if let Some(p) = view {
            &mut p.style
        } else if let Some(p) = table_cell {
            &mut p.style
        } else {
            return;
        };
        let Some(f) = f.take() else { return };
        match slot.take() {
            Some(StyleProp::Sheet(app)) => {
                *slot = Some(StyleProp::Sheet(Box::new(f(*app))));
                mapped = true;
            }
            Some(StyleProp::SheetDynamic(g)) => {
                *slot = Some(StyleProp::SheetDynamic(Box::new(move || f(g()))));
                mapped = true;
            }
            other => *slot = other,
        }
    });
    mapped
}

/// A built cell's sheet application — `None` for a non-cell or a cell
/// with no sheet. A reactive [`StyleProp::SheetDynamic`] is evaluated
/// once, untracked, so the read never subscribes the caller: what it
/// reports is the cell's CURRENT selection, which suits arms a cell keeps
/// for its lifetime (header-ness, `pinned`). Lets a table-level pass read
/// what a cell selected (idea-ui reads its `pinned` arm and detects head
/// rows) without touching the cell.
pub fn cell_application(cell: &Element) -> Option<StyleApplication> {
    let mut app = None;
    visit_cell(cell, &mut |view, table_cell| {
        let slot = match (view, table_cell) {
            (Some(p), _) => &p.style,
            (_, Some(p)) => &p.style,
            _ => return,
        };
        match slot {
            Some(StyleProp::Sheet(a)) => app = Some((**a).clone()),
            Some(StyleProp::SheetDynamic(g)) => app = Some(glue::untrack(|| g())),
            _ => {}
        }
    });
    app
}

/// Visit every row a table child holds — the row itself, or each row
/// of a section ([`table_head`], [`table_group`], [`table_foot`]) — in
/// order, Owned-peeled.
/// Combine with [`visit_row_cells`] to reach every cell of a table
/// before it is built (idea-ui's table density does).
///
/// A reactive region (a `for` over a signal, an `if` that reads one) is
/// not visited: it holds no rows yet. Reach the rows it builds with
/// [`map_region_rows`].
pub fn visit_rows(el: &Element, mut f: impl FnMut(&Element)) {
    for_each_row(el, &mut |r| f(r));
}

/// Pass every row a reactive region among a table child's rows builds —
/// a `for` over a signal or an `if` / `match` that reads one, written
/// among the table's rows or a section's — through `f` before the table
/// lowers it. `f` sees each row the region builds, as [`visit_rows`]
/// shows a written row (Owned-peeled, sections opened), every time the
/// region builds: each new key of a list, each branch of an `if`.
///
/// This is how a theme layer that stamps rows at build (row kinds, cell
/// axes, column widths) reaches rows that do not exist yet when the table
/// is built. A layer calls it before handing the children to [`table`];
/// the table lowers each built row after `f` has run.
pub fn map_region_rows(el: &mut Element, f: Rc<dyn Fn(&mut Element)>) {
    map_regions(el, &RegionPass { row: f, section: None });
}

/// What [`map_regions`] does to each row (and, for the table's own
/// lowering, each section) a region builds.
#[derive(Clone)]
struct RegionPass {
    row: Rc<dyn Fn(&mut Element)>,
    /// Called on a section a region builds, after its rows.
    section: Option<Rc<dyn Fn(&mut Element)>>,
}

/// Wrap every region in a table child (the child itself, or among a
/// section's rows) so what it builds goes through `pass`.
fn map_regions(el: &mut Element, pass: &RegionPass) {
    let section = section_of(el).is_some();
    match el {
        Element::Owned { element, .. } if !runtime_scene::is_region(element) => map_regions(element, pass),
        Element::Item { children, .. } if section => {
            for r in children.iter_mut() {
                map_regions(r, pass);
            }
        }
        region if runtime_scene::is_region(region) => {
            let taken = std::mem::replace(region, Element::Fragment(Vec::new()));
            let pass = pass.clone();
            *region = runtime_scene::map_region_builds(taken, move |mut built| {
                pass_built_rows(&mut built, &pass);
                built
            });
        }
        _ => {}
    }
}

/// Run `pass` over what a region built: a row, several (a fragment), a
/// section, or another region nested in it.
fn pass_built_rows(el: &mut Element, pass: &RegionPass) {
    if section_of(el).is_some() {
        if let Element::Item { children, .. } = &mut *el {
            for r in children.iter_mut() {
                pass_built_rows(r, pass);
            }
        }
        if let Some(section) = &pass.section {
            section(el);
        }
        return;
    }
    match el {
        Element::Owned { element, .. } if !runtime_scene::is_region(element) => pass_built_rows(element, pass),
        Element::Fragment(children) => {
            *children = glue::expand_repeats(std::mem::take(children));
            for c in children.iter_mut() {
                pass_built_rows(c, pass);
            }
        }
        region if runtime_scene::is_region(region) => map_regions(region, pass),
        row => (pass.row)(row),
    }
}

/// Visit the row a table's children will RENDER last: the last row of the
/// last footer section when there is one (a footer renders after every
/// body row wherever it was written — `<tfoot>` on web, [`build_table`]'s
/// body-then-foot order on native), otherwise the last body row. No call
/// for a table with no rows. Owned-peeled, like [`visit_rows`].
///
/// The theme layer uses it to drop the last row's divider, which would
/// otherwise stack on the table frame's own bottom border.
///
/// No call either when a reactive region may render after that row: the
/// row a region builds last is not known until it renders, and the row
/// before the region is not the last one.
pub fn visit_last_rendered_row(children: &[Element], f: impl FnOnce(&Element)) {
    fn walk<'a>(el: &'a Element, last: &mut Option<&'a Element>) {
        match el {
            Element::Owned { element, .. } => walk(element, last),
            Element::Item { children, .. } if section_of(el).is_some() => {
                for r in children {
                    walk(r, last);
                }
            }
            // A region renders after every row written before it.
            other if runtime_scene::is_region(other) => *last = None,
            other => *last = Some(other),
        }
    }
    let any_foot = children.iter().any(is_footer);
    let mut last: Option<&Element> = None;
    for child in children.iter().filter(|c| is_footer(c) == any_foot) {
        walk(child, &mut last);
    }
    if let Some(row) = last {
        f(row);
    }
}

/// Replace a built cell's style in place (no-op for non-cells, so a
/// caller that hands over an unexpected element shape is harmless).
/// Sound because the payload is not yet mounted: realization takes it
/// exactly once, after this returns.
pub fn set_cell_style(cell: &Element, style: impl IntoStyleProp) {
    let prop = style.into_style_prop();
    let mut prop = Some(prop);
    visit_cell(cell, &mut |view, table_cell| {
        if let Some(p) = view {
            p.style = prop.take();
        } else if let Some(p) = table_cell {
            p.style = prop.take();
        }
    });
}

/// Attach clickable-row interaction to a built cell: the tap handler
/// and the shared row-hover reporter land on the cell's own node
/// (native grid item / web `<td>`-`<th>`), so a button inside a
/// clickable row still eats its own click.
pub fn set_cell_interaction(cell: &Element, on_touch: TouchHandler, on_hover: HoverHandler) {
    let mut handlers = Some((on_touch, on_hover));
    visit_cell(cell, &mut |view, table_cell| {
        if let Some(p) = view {
            if let Some((t, h)) = handlers.take() {
                p.on_touch = Some(t);
                p.on_hover = Some(h);
            }
        } else if let Some(p) = table_cell {
            if let Some((t, h)) = handlers.take() {
                p.on_touch = Some(t);
                p.on_hover = Some(h);
            }
        }
    });
}

/// Replace a built cell's touch handler with `f(current)`: compose a
/// recognizer over whatever the cell already handles (a clickable row's
/// tap) rather than replacing it, as [`set_cell_touch`] does.
pub fn map_cell_touch(cell: &Element, f: impl FnOnce(Option<TouchHandler>) -> Option<TouchHandler>) {
    let mut f = Some(f);
    visit_cell(cell, &mut |view, table_cell| {
        let slot = match (view, table_cell) {
            (Some(p), _) => &mut p.on_touch,
            (None, Some(p)) => &mut p.on_touch,
            (None, None) => return,
        };
        if let Some(f) = f.take() {
            *slot = f(slot.take());
        }
    });
}

/// Give a built cell's own node (native grid item / web `<td>`-`<th>`) a
/// robot/automation anchor. A cell is the row's one node every lowering has:
/// a native row dissolves into the grid, and the row's tap lands on its cells.
pub fn set_cell_test_id(cell: &Element, id: impl Into<std::borrow::Cow<'static, str>>) {
    let id = runtime_vocabulary::automation_id(id);
    visit_cell(cell, &mut |view, table_cell| {
        if let Some(p) = view {
            p.test_id = id.clone();
        } else if let Some(p) = table_cell {
            p.test_id = id.clone();
        }
    });
}

/// Bind a built row's proxy surface: `fill` receives the row's
/// [`ViewHandle`](runtime_shared::ViewHandle) at mount — the `<tr>`'s
/// on web, the row-spanning backdrop view's on native (emitting the
/// backdrop is what setting this slot opts the table into; see
/// [`TableRowPrim`]). Row GEOMETRY flows through this handle — drag &
/// drop's `Droppable::bind`, row frame reads. Row TOUCH does not:
/// install touch/hover per cell via [`set_cell_interaction`] (a
/// native backdrop is a sibling of the cells and never receives
/// touches landing on cell content).
///
/// Binders compose: every `bind_row` on a row gets the handle, in the
/// order they were bound.
///
/// No-op for non-row elements. Sound for the same reason the cell
/// helpers are: the payload is pre-mount, taken exactly once by the
/// consumer ([`table`] natively, realize on web).
pub fn bind_row(row: &Element, fill: impl FnOnce(runtime_shared::ViewHandle) + 'static) {
    fn walk(el: &Element, fill: &mut Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>>) {
        match el {
            Element::Owned { element, .. } => walk(element, fill),
            Element::Item { data, .. } => {
                if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                    c.with_mut(|p| {
                        if let Some(f) = fill.take() {
                            p.ref_fill = Some(chain_fill(p.ref_fill.take(), f));
                        }
                    });
                }
            }
            _ => {}
        }
    }
    let mut slot: Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>> = Some(Box::new(fill));
    walk(row, &mut slot);
}

/// Attach opaque data to a built row ([`TableRowPrim::data`]) — a theme
/// layer's row-level settings, read back by its table with [`row_data`].
/// Replaces any data already attached. No-op for a non-row element.
pub fn set_row_data(row: &Element, data: Rc<dyn std::any::Any>) {
    let mut data = Some(data);
    match row {
        Element::Owned { element, .. } => {
            if let Some(d) = data.take() {
                set_row_data(element, d);
            }
        }
        Element::Item { data: payload, .. } => {
            if let Some(c) = payload.downcast_ref::<PrimCell<TableRowPrim>>() {
                c.with_mut(|p| p.data = data.take());
            }
        }
        _ => {}
    }
}

/// The data [`set_row_data`] attached to a built row, if any.
pub fn row_data(row: &Element) -> Option<Rc<dyn std::any::Any>> {
    match row {
        Element::Owned { element, .. } => row_data(element),
        Element::Item { data, .. } => {
            let mut out = None;
            if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                c.with_mut(|p| out = p.data.clone());
            }
            out
        }
        _ => None,
    }
}

/// Whether a table child is a footer section ([`table_foot`]),
/// Owned-peeled.
pub fn is_footer(el: &Element) -> bool {
    section_of(el) == Some(Section::Foot)
}

/// [`visit_rows`], with mutable access to each row — for a table-level
/// pass that adds cells to the rows it was handed ([`row_cells_mut`]).
pub fn visit_rows_mut(el: &mut Element, mut f: impl FnMut(&mut Element)) {
    fn walk(el: &mut Element, f: &mut dyn FnMut(&mut Element)) {
        match el {
            Element::Owned { element, .. } => walk(element, f),
            Element::Item { data, children, .. }
                if data.downcast_ref::<PrimCell<TableFootPrim>>().is_some()
                    || data.downcast_ref::<PrimCell<TableHeadPrim>>().is_some()
                    || data.downcast_ref::<PrimCell<TableGroupPrim>>().is_some() =>
            {
                for r in children.iter_mut() {
                    walk(r, f);
                }
            }
            other if runtime_scene::is_region(other) => {}
            other => f(other),
        }
    }
    walk(el, &mut f);
}

/// A built row's cell list (Owned-peeled), for inserting or removing
/// cells before the table is built — `None` for a non-row element.
/// Indices are the row's cell order, which is its column order.
pub fn row_cells_mut(row: &mut Element) -> Option<&mut Vec<Element>> {
    match row {
        Element::Owned { element, .. } => row_cells_mut(element),
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<TableRowPrim>>().is_some() =>
        {
            Some(children)
        }
        Element::Fragment(children) => Some(children),
        _ => None,
    }
}

/// Visit a built cell's CONTENT — the direct children of the cell node
/// (the native grid item's or the web `<td>`/`<th>`'s), Owned-peeled and
/// looking through a [`CellMarker`]. Lets a table-level pass re-select an
/// axis on what a cell already holds (its text node's alignment).
pub fn visit_cell_content(cell: &Element, mut f: impl FnMut(&Element)) {
    fn walk(cell: &Element, f: &mut dyn FnMut(&Element)) {
        match cell {
            Element::Owned { element, .. } => walk(element, f),
            Element::Item { data, children, .. }
                if data.downcast_ref::<PrimCell<CellMarker>>().is_some() =>
            {
                if let Some(inner) = children.first() {
                    walk(inner, f);
                }
            }
            Element::Item { data, children, .. }
                if data.downcast_ref::<PrimCell<prims::ViewPrim>>().is_some()
                    || data.downcast_ref::<PrimCell<TableCellPrim>>().is_some() =>
            {
                for c in children {
                    f(c);
                }
            }
            _ => {}
        }
    }
    walk(cell, &mut f);
}

/// Append `child` to a built cell's content (Owned-peeled, through a
/// [`CellMarker`]) — how a theme layer adds an overlay a cell's author
/// never wrote (a column's resize handle). Returns whether `cell` was a
/// cell; a non-cell drops `child`.
pub fn push_cell_content(cell: &mut Element, child: Element) -> bool {
    match cell {
        Element::Owned { element, .. } => push_cell_content(element, child),
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<CellMarker>>().is_some() =>
        {
            match children.first_mut() {
                Some(inner) => push_cell_content(inner, child),
                None => false,
            }
        }
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<prims::ViewPrim>>().is_some()
                || data.downcast_ref::<PrimCell<TableCellPrim>>().is_some() =>
        {
            children.push(child);
            true
        }
        _ => false,
    }
}

/// Install a hover reporter on a built cell WITHOUT touching its touch
/// handler — a header cell that reveals something while hovered. A
/// hover reporter the cell already carries (a clickable row's) keeps
/// running: both hear every change.
pub fn set_cell_hover(cell: &Element, on_hover: HoverHandler) {
    let mut handler = Some(on_hover);
    let compose = |slot: &mut Option<HoverHandler>, h: HoverHandler| {
        *slot = Some(match slot.take() {
            Some(prev) => Rc::new(move |entering| {
                prev(entering);
                h(entering);
            }),
            None => h,
        });
    };
    visit_cell(cell, &mut |view, table_cell| {
        let Some(h) = handler.take() else { return };
        if let Some(p) = view {
            compose(&mut p.on_hover, h);
        } else if let Some(p) = table_cell {
            compose(&mut p.on_hover, h);
        }
    });
}

/// Visit a built row's cells in order (Owned-peeled). The visitor gets
/// each cell ELEMENT — combine with [`set_cell_touch`] /
/// [`set_cell_style`] / [`bind_cell`] for per-cell fan-out of row-level
/// behavior (the pattern row interaction uses on every lowering).
pub fn visit_row_cells(row: &Element, mut f: impl FnMut(&Element)) {
    fn walk(el: &Element, f: &mut dyn FnMut(&Element)) {
        match el {
            Element::Owned { element, .. } => walk(element, f),
            Element::Item { data, children, .. } => {
                if data.downcast_ref::<PrimCell<TableRowPrim>>().is_some() {
                    for c in children {
                        f(c);
                    }
                }
            }
            // Legacy fragment shape (a stray non-marker row).
            Element::Fragment(children) => {
                for c in children {
                    f(c);
                }
            }
            _ => {}
        }
    }
    walk(row, &mut f);
}

/// Install ONLY a touch handler on a built cell — [`set_cell_interaction`]
/// without the hover half, for behaviors that have no hover component
/// (a drag recognizer). Installing a no-op hover handler instead would
/// be the silent-no-op shape idea-ui's rule 9.6 forbids.
pub fn set_cell_touch(cell: &Element, on_touch: TouchHandler) {
    let mut handler = Some(on_touch);
    visit_cell(cell, &mut |view, table_cell| {
        if let Some(p) = view {
            if let Some(t) = handler.take() {
                p.on_touch = Some(t);
            }
        } else if let Some(p) = table_cell {
            if let Some(t) = handler.take() {
                p.on_touch = Some(t);
            }
        }
    });
}

/// Bind a built cell's node handle: `fill` receives the cell's
/// [`ViewHandle`](runtime_shared::ViewHandle) at mount — the native
/// grid item's or the web `<td>`/`<th>`'s. Animated drag offsets
/// anchor here (`AnimatedValue::bind` on a `Ref` filled by this).
/// Binders compose, like [`bind_row`]'s.
pub fn bind_cell(cell: &Element, fill: impl FnOnce(runtime_shared::ViewHandle) + 'static) {
    let mut slot: Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>> = Some(Box::new(fill));
    visit_cell(cell, &mut |view, table_cell| {
        if let Some(p) = view {
            if let Some(f) = slot.take() {
                p.ref_fill = Some(chain_fill(p.ref_fill.take(), f));
            }
        } else if let Some(p) = table_cell {
            if let Some(f) = slot.take() {
                p.ref_fill = Some(chain_fill(p.ref_fill.take(), f));
            }
        }
    });
}

/// A handle binder that runs `prev` (if any) and then `next` — so several
/// binders of one row or cell (a reorder, a group reorder, a resize
/// handle, the table's own measurements) each get the handle.
fn chain_fill(
    prev: Option<Box<dyn FnOnce(runtime_shared::ViewHandle)>>,
    next: Box<dyn FnOnce(runtime_shared::ViewHandle)>,
) -> Box<dyn FnOnce(runtime_shared::ViewHandle)> {
    match prev {
        None => next,
        Some(prev) => Box::new(move |h: runtime_shared::ViewHandle| {
            prev(h.clone());
            next(h);
        }),
    }
}

/// Shared Owned-peeling walk for the post-processing helpers: calls `f`
/// with whichever cell payload shape the element carries (exactly one
/// of the two arguments is `Some`).
fn visit_cell(
    cell: &Element,
    f: &mut dyn FnMut(Option<&mut prims::ViewPrim>, Option<&mut TableCellPrim>),
) {
    match cell {
        Element::Owned { element, .. } => visit_cell(element, f),
        Element::Item { data, children, .. }
            if data.downcast_ref::<PrimCell<CellMarker>>().is_some() =>
        {
            // A spanning native cell: the view is the marker's child.
            if let Some(inner) = children.first() {
                visit_cell(inner, f);
            }
        }
        Element::Item { data, .. } => {
            if let Some(c) = data.downcast_ref::<PrimCell<prims::ViewPrim>>() {
                c.with_mut(|p| f(Some(p), None));
            } else if let Some(c) = data.downcast_ref::<PrimCell<TableCellPrim>>() {
                c.with_mut(|p| f(None, Some(p)));
            }
        }
        _ => {}
    }
}

// ============================================================================
// Registry handlers (web lowering). Generic over the caps traits so the
// SSR backend reuses them — the same contract as the vocabulary's own
// handlers and the website's codeblock precedent.
// ============================================================================

/// Mount the `<table>` container: `create_element("table")`, the
/// browser-default reset set inline (`border-collapse: collapse;
/// width: 100%; table-layout: auto`), children, then the author style.
fn mount_table<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TablePrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("table");
    // Robot identity, so the cells below parent into a real tree.
    let _robot = register_extension_node(&backend, &node, None);
    if data.framed {
        // One half of a split-head table: the frame is the table, and the
        // rows and cells below say their roles explicitly.
        backend.borrow().attach_html_attribute(&node, "role", "presentation");
    } else if data.grid {
        // Its rows are `display: contents`, which drops the implicit
        // table semantics in some engines; say them explicitly.
        backend.borrow().attach_html_attribute(&node, "role", "table");
    }
    {
        // Reset the browser's default table chrome — apps style via the
        // stylesheet system. `border-collapse: collapse` keeps the cell
        // borders the author draws from doubling up. Inline
        // declarations (not a class), so `attach_style` below still
        // wins where the author sets the same property.
        let b = backend.borrow();
        if data.scroll_x || data.scroll_y {
            // Scrolling border model: `separate` (spacing 0), NOT
            // `collapse`. Collapsed borders belong to the table's own
            // paint layer — the layer that scrolls — so a sticky cell
            // (a frozen column, a pinned header) kept its dividers
            // behind while its opaque background rode the pin over them:
            // hairlines vanished into white-on-white. `separate` makes
            // every cell paint its own borders, which then travel with
            // the pinned cell. The idea-ui cells draw only their bottom
            // (+ pin-edge) hairlines, so nothing doubles up without
            // collapsing.
            b.attach_html_style(&node, "border-collapse", "separate");
            b.attach_html_style(&node, "border-spacing", "0");
        } else {
            b.attach_html_style(&node, "border-collapse", "collapse");
        }
        if data.scroll_x && data.fills {
            // A grid with a fill column: the scroller's width, so the
            // `fr` track takes what the other columns leave and its
            // content truncates — floored at the grid's min-content
            // width, where the fill column is its `min_width` and every
            // other column its full size, so the table overflows (and
            // scrolls) only once those no longer fit. `max-content`
            // here sized the fill column to its whole one-line content.
            b.attach_html_style(&node, "width", "100%");
            b.attach_html_style(&node, "min-width", "min-content");
        } else if data.scroll_x {
            // Width strategy: natural column widths (a table at
            // `width: max-content` never wraps its cells), floored
            // at the scroller's width so a narrow table still fills.
            // `width: 100%` would instead squeeze and wrap the columns
            // — no overflow, nothing to scroll.
            b.attach_html_style(&node, "min-width", "100%");
            b.attach_html_style(&node, "width", "max-content");
        } else {
            b.attach_html_style(&node, "width", "100%");
        }
        b.attach_html_style(&node, "table-layout", "auto");
    }
    cx.realize_children_into(&mut node, children);
    if let Some(style) = data.style {
        attach_style(&backend, &node, style);
    }
    if let Some(fill) = data.ref_fill {
        let handle = backend.borrow().make_view_handle(&node);
        fill(handle);
    }
    node
}

/// Mount a `<tr>`: children, then the (rarely used) author style.
fn mount_row<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableRowPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("tr");
    let _robot = register_extension_node(&backend, &node, None);
    if data.grid {
        // Grid-column table: the cells are the grid's items. A row style
        // or handle was moved to the row's backdrop by `table`.
        let b = backend.borrow();
        b.attach_html_style(&node, "display", "contents");
        b.attach_html_attribute(&node, "role", "row");
    } else if data.roles {
        backend.borrow().attach_html_attribute(&node, "role", "row");
    }
    if data.presentational {
        backend.borrow().attach_html_attribute(&node, "aria-hidden", "true");
    }
    cx.realize_children_into(&mut node, children);
    if let Some(style) = data.style {
        attach_style(&backend, &node, style);
    }
    // Row proxy: hand the `<tr>`'s own handle to the binder — row
    // geometry (drop targeting, row frames) reads through it. The
    // native lowering's equivalent surface is the row backdrop.
    if let Some(fill) = data.ref_fill {
        let handle = backend.borrow().make_view_handle(&node);
        fill(handle);
    }
    node
}

/// Mount a `<td>` / `<th>`: children, author style, then the
/// clickable-row interaction handlers (if [`set_cell_interaction`]
/// attached any). No inline defaults on the cell — an inline style
/// would beat the author's class-based `apply_style`.
fn mount_cell<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableCellPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let tag = if data.header { "th" } else { "td" };
    let mut node = backend.borrow_mut().create_element(tag);
    let mut element = runtime_vocabulary::robot_ext::ExtensionElement::view();
    if let Some(id) = data.test_id.clone() {
        element = element.test_id(id);
    }
    let robot = element.register(&backend, &node);
    // `table` resolved any `Rest` span to a count before mount.
    let span = data.span.resolve(1);
    if span > 1 {
        backend.borrow().attach_html_attribute(&node, "colspan", &span.to_string());
    }
    if data.roles && !data.grid {
        let role = if data.header { "columnheader" } else { "cell" };
        backend.borrow().attach_html_attribute(&node, "role", role);
    }
    if data.grid {
        let b = backend.borrow();
        b.attach_html_attribute(&node, "role", if data.header { "columnheader" } else { "cell" });
        // Not a table cell any more. A `display: table-cell` box whose row
        // is `display: contents` is wrapped, with its siblings, in an
        // anonymous table before grid layout runs — the whole row set
        // becomes ONE grid item in the first column. A column flex box is
        // what a native cell is (a view), and `justify-content: center`
        // keeps the vertical centring a `<td>` has.
        b.attach_html_style(&node, "display", "flex");
        b.attach_html_style(&node, "flex-direction", "column");
        b.attach_html_style(&node, "justify-content", "center");
        if span > 1 {
            // `colspan` means nothing to a grid item.
            b.attach_html_style(&node, "grid-column", &format!("span {span}"));
        }
    }
    cx.realize_children_into(&mut node, children);
    if let Some(style) = data.style {
        attach_style(&backend, &node, style);
    }
    if let Some(h) = data.on_touch {
        // The clickable-row tap recognizer: robot `click` on anything in
        // the cell bubbles to it, as a real tap does.
        robot.attach_touch(&h);
        backend.borrow_mut().install_touch_handler(&node, h);
    }
    if let Some(h) = data.on_hover {
        backend.borrow_mut().install_hover_handler(&node, h);
    }
    if let Some(fill) = data.ref_fill {
        let handle = backend.borrow().make_view_handle(&node);
        fill(handle);
    }
    node
}

/// Mount a `<tfoot>`: the footer section's rows. The browser lays a
/// footer group out after every body row, wherever it sits among the
/// table's children.
fn mount_foot<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableFootPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("tfoot");
    let _robot = register_extension_node(&backend, &node, None);
    if data.grid {
        let b = backend.borrow();
        b.attach_html_style(&node, "display", "contents");
        b.attach_html_attribute(&node, "role", "rowgroup");
    }
    cx.realize_children_into(&mut node, children);
    node
}

/// Mount a `<thead>` ([`TableHeadPrim`]): the header section's rows.
fn mount_head<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableHeadPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("thead");
    let _robot = register_extension_node(&backend, &node, None);
    if data.grid {
        let b = backend.borrow();
        b.attach_html_style(&node, "display", "contents");
        b.attach_html_attribute(&node, "role", "rowgroup");
    }
    cx.realize_children_into(&mut node, children);
    node
}

/// Mount a group's `<tbody>` ([`TableGroupPrim`]): `role="rowgroup"`,
/// named by its label.
fn mount_group<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableGroupPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("tbody");
    let _robot = register_extension_node(&backend, &node, None);
    {
        let b = backend.borrow();
        b.attach_html_attribute(&node, "role", "rowgroup");
        if let Some(label) = &data.label {
            b.attach_html_attribute(&node, "aria-label", label);
        }
        if data.grid {
            b.attach_html_style(&node, "display", "contents");
        }
    }
    cx.realize_children_into(&mut node, children);
    node
}

/// Mount a split-head table's frame ([`TableFramePrim`]): a
/// `role="table"` column box around the head strip and the rows'
/// scroller.
fn mount_frame<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableFramePrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let data = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("div");
    let _robot = register_extension_node(&backend, &node, None);
    {
        let b = backend.borrow();
        b.attach_html_attribute(&node, "role", "table");
        b.attach_html_style(&node, "display", "flex");
        b.attach_html_style(&node, "flex-direction", "column");
    }
    cx.realize_children_into(&mut node, children);
    if let Some(style) = data.style {
        attach_style(&backend, &node, style);
    }
    node
}

/// Mount a collapsible cell's content clip ([`TableCellClipPrim`]): a
/// block that inherits the cell's alignment and one-line truncation and
/// clips to the collapse's `max-height`.
fn mount_clip<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableCellClipPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let style = prim.take().style;
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("div");
    let _robot = register_extension_node(&backend, &node, None);
    {
        let b = backend.borrow();
        b.attach_html_style(&node, "display", "block");
        b.attach_html_style(&node, "overflow", "hidden");
        b.attach_html_style(&node, "text-overflow", "inherit");
    }
    cx.realize_children_into(&mut node, children);
    attach_style(&backend, &node, style);
    node
}

/// Mount a grid-column table's `<tbody>` ([`TableBodyPrim`]):
/// `display: contents`, so its rows' cells stay the grid's items.
fn mount_body<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<PrimCell<TableBodyPrim>>,
    children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + InputOps + IntrospectionOps,
{
    let _ = prim.take();
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_element("tbody");
    let _robot = register_extension_node(&backend, &node, None);
    {
        let b = backend.borrow();
        b.attach_html_style(&node, "display", "contents");
        b.attach_html_attribute(&node, "role", "rowgroup");
    }
    cx.realize_children_into(&mut node, children);
    node
}

/// Name [`register`] as the call that installs the web table's handlers,
/// so an app that forgot it gets a realize panic quoting the call. The
/// table root is the first table payload realize reaches, so it is the
/// one that needs the hint.
fn name_registration() {
    runtime_scene::name_registration::<PrimCell<TablePrim>>("table::register(registry)");
}

/// Register the Table SDK's payload handlers on a scene registry — the
/// boot registration seam. Web boots pass this to
/// `backend_web::newcore::start_in`'s `register` argument; SSR renders
/// pass it to `backend_ssr::newcore::render_path_with`. Only the WEB
/// lowering needs it: native trees lower to plain grid views handled by
/// the vocabulary built-ins.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: StyleServices + InputOps + IntrospectionOps + 'static,
{
    registry.register::<PrimCell<TablePrim>, _>(mount_table::<H>);
    registry.register::<PrimCell<TableRowPrim>, _>(mount_row::<H>);
    registry.register::<PrimCell<TableCellPrim>, _>(mount_cell::<H>);
    registry.register::<PrimCell<TableFootPrim>, _>(mount_foot::<H>);
    registry.register::<PrimCell<TableBodyPrim>, _>(mount_body::<H>);
    registry.register::<PrimCell<TableHeadPrim>, _>(mount_head::<H>);
    registry.register::<PrimCell<TableGroupPrim>, _>(mount_group::<H>);
    registry.register::<PrimCell<TableFramePrim>, _>(mount_frame::<H>);
    registry.register::<PrimCell<TableCellClipPrim>, _>(mount_clip::<H>);
}

/// Declare this SDK's payload kinds **late-bound** instead of installing
/// their handlers — the boot half of lazy registration. Pair with
/// [`register_from_chunk`] called from inside a `#[component(lazy)]`
/// body; realize parks a table item behind a placeholder until that
/// chunk lands, rather than panicking on it.
///
/// This exists so an app never has to spell the registry keys: there are
/// nine of them and each is wrapped in [`PrimCell`], a framework
/// internal an app would otherwise have to import to write
/// `registry.defer::<PrimCell<TablePrim>>()`.
///
/// Only web code-splits, so on every other target this installs the
/// handlers eagerly exactly as [`register`] does. That is deliberate:
/// deferring a kind nothing later registers leaves the payload parked
/// behind a placeholder forever — no panic, no log — and native has no
/// chunk to arrive. Calling `defer` is therefore always safe: it splits
/// where splitting exists and is a plain `register` elsewhere.
pub fn defer<H>(registry: &mut Registry<H>)
where
    H: Host + StyleServices + InputOps + IntrospectionOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        registry.defer::<PrimCell<TablePrim>>();
        registry.defer::<PrimCell<TableRowPrim>>();
        registry.defer::<PrimCell<TableCellPrim>>();
        registry.defer::<PrimCell<TableFootPrim>>();
        registry.defer::<PrimCell<TableBodyPrim>>();
        registry.defer::<PrimCell<TableHeadPrim>>();
        registry.defer::<PrimCell<TableGroupPrim>>();
        registry.defer::<PrimCell<TableFramePrim>>();
        registry.defer::<PrimCell<TableCellClipPrim>>();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        register(registry);
    }
}

/// Install this SDK's payload handlers from inside a lazy chunk — the
/// chunk half of lazy registration. Requires [`defer`] at boot.
///
/// Generic over the host because this crate takes no backend dependency;
/// the caller pins `H` to its concrete backend, e.g.
/// `register_from_chunk::<backend_web::WebBackend>()`. Only the WEB
/// lowering has handlers to split — native tables lower to plain grid
/// views handled by the vocabulary built-ins — and web is the only
/// target that code-splits at all.
///
/// Inert off-web, where [`defer`] already registered eagerly: queueing a
/// late registration for a kind that was never declared deferred panics
/// in `Registry::register_deferred`. The stub keeps a
/// `#[component(lazy)]` body that calls this compiling on every target.
pub fn register_from_chunk<H>()
where
    H: Host + StyleServices + InputOps + IntrospectionOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        runtime_scene::defer_registration::<H, _>(|registry| {
            registry.register_deferred::<PrimCell<TablePrim>, _>(mount_table::<H>);
            registry.register_deferred::<PrimCell<TableRowPrim>, _>(mount_row::<H>);
            registry.register_deferred::<PrimCell<TableCellPrim>, _>(mount_cell::<H>);
            registry.register_deferred::<PrimCell<TableFootPrim>, _>(mount_foot::<H>);
            registry.register_deferred::<PrimCell<TableBodyPrim>, _>(mount_body::<H>);
            registry.register_deferred::<PrimCell<TableHeadPrim>, _>(mount_head::<H>);
            registry.register_deferred::<PrimCell<TableGroupPrim>, _>(mount_group::<H>);
            registry.register_deferred::<PrimCell<TableFramePrim>, _>(mount_frame::<H>);
            registry.register_deferred::<PrimCell<TableCellClipPrim>, _>(mount_clip::<H>);
        });
    }
}

// ============================================================================
// `ui!` dispatch — type aliases + BuildElement impls (glue dispatch).
// ============================================================================

/// `ui!` tag alias for the table container — `ui! { Table { … } }`
/// resolves to this type and dispatches through [`BuildElement`].
pub type Table = TableProps;
/// `ui!` tag alias for a table row.
pub type TableRow = TableRowProps;
/// `ui!` tag alias for a table cell.
pub type TableCell = TableCellProps;
/// `ui!` tag alias for a footer section.
pub type TableFoot = TableFootProps;

impl BuildElement for TableFootProps {
    fn build(self) -> Element {
        table_foot(self)
    }
}

impl BuildElement for TableProps {
    fn build(self) -> Element {
        table(self).into_element()
    }
}

impl BuildElement for TableRowProps {
    fn build(self) -> Element {
        table_row(self).into_element()
    }
}

impl BuildElement for TableCellProps {
    fn build(self) -> Element {
        table_cell(self).into_element()
    }
}

// ============================================================================
// Prelude
// ============================================================================

/// Glob-importable bundle of the table tags, props, and constructors
/// for use at `ui!` call sites.
pub mod prelude {
    pub use super::{
        table, table_cell, table_foot, table_row, ColSpan, Table, TableBound, TableCell,
        TableCellBound, TableCellProps, TableFoot, TableFootProps, TableProps, TableRow,
        TableRowBound, TableRowProps,
    };
}

#[cfg(test)]
mod scroll_edges_tests {
    use super::*;

    /// At rest with columns running off the right, only the RIGHT edge
    /// is hidden; scrolled to the middle, both; scrolled to the end, only
    /// the left. A table that fits hides neither.
    #[test]
    fn edges_follow_the_offset_through_the_scroll() {
        assert_eq!(ScrollEdges::measure(0.0, 400.0, 900.0), ScrollEdges { left: false, right: true });
        assert_eq!(ScrollEdges::measure(200.0, 400.0, 900.0), ScrollEdges { left: true, right: true });
        assert_eq!(ScrollEdges::measure(500.0, 400.0, 900.0), ScrollEdges { left: true, right: false });
        assert_eq!(ScrollEdges::measure(0.0, 400.0, 400.0), ScrollEdges::default());
    }

    /// A `max-content` table lays out at a fractional width the offset
    /// never quite reaches; fully scrolled must still read as the end,
    /// or the right edge never goes away.
    #[test]
    fn subpixel_remainders_are_not_hidden_columns() {
        assert_eq!(ScrollEdges::measure(499.7, 400.0, 900.1), ScrollEdges { left: true, right: false });
        assert_eq!(ScrollEdges::measure(0.3, 400.0, 900.0).left, false);
    }

    /// Before both widths are measured nothing is hidden — a scroller
    /// that has not laid out yet must not flash an edge.
    #[test]
    fn unmeasured_scroller_hides_nothing() {
        assert_eq!(ScrollEdges::measure(0.0, 0.0, 900.0), ScrollEdges::default());
        assert_eq!(ScrollEdges::measure(0.0, 400.0, 0.0), ScrollEdges::default());
    }

    /// The viewport callback hears each changed width once, never a zero
    /// (a scroller not laid out yet — a band sized to it would collapse),
    /// and nothing after disarm.
    #[test]
    fn viewport_watch_reports_changed_widths_only_and_stops_when_disarmed() {
        let world = runtime_world::World::new();
        let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = heard.clone();
        let watch = world.enter(|| ViewportWatch::new(Rc::new(move |w| sink.borrow_mut().push(w))));
        watch.record(0.0);
        watch.record(390.0);
        watch.record(390.0);
        watch.record(844.0);
        watch.disarm();
        watch.record(390.0);
        assert_eq!(*heard.borrow(), vec![390.0, 844.0]);
    }

    /// The callback hears each CHANGE once — a scroll delivers an event
    /// per pixel, and every one re-reporting the same edges would
    /// re-style every frozen cell per pixel — and nothing after disarm.
    #[test]
    fn watch_reports_changes_only_and_stops_when_disarmed() {
        let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = heard.clone();
        let watch = EdgeWatch::new(Rc::new(move |e| sink.borrow_mut().push(e)));
        watch.viewport.set(400.0);
        watch.content.set(900.0);
        watch.update();
        watch.set_offset(10.0);
        watch.set_offset(20.0);
        watch.set_offset(30.0);
        watch.set_offset(500.0);
        watch.disarm();
        watch.set_offset(0.0);
        assert_eq!(
            *heard.borrow(),
            vec![
                ScrollEdges { left: false, right: true },
                ScrollEdges { left: true, right: true },
                ScrollEdges { left: true, right: false },
            ]
        );
    }
}
