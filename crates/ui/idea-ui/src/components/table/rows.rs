//! Row identity and the row-level settings a [`super::TableRow`] hands to
//! its [`super::Table`].
//!
//! A table's body runs after its rows are built, and the rows run before
//! the table's settings are known — so a row cannot add the table's
//! built-in cells (selection, drag grip) itself. It records what the table
//! needs to build them ([`RowMeta`]) on its payload (`table::set_row_data`)
//! instead, including its tone and its click wiring, so a cell the table
//! adds tints and answers the pointer exactly like the row's own cells.

use std::fmt;
use std::rc::Rc;

use runtime_core::{Element, IdealystSchema, Reactive, LiveValue, Signal, TouchHandler};

use super::{RowTone, TableDensity, TableRowHovered};

/// A row's identity — what a selection holds and a reorder reports.
/// Cheap to clone; built from strings and integers.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, IdealystSchema)]
pub struct RowId(Rc<str>);

impl RowId {
    /// A row id from any string.
    pub fn new(id: impl Into<Rc<str>>) -> Self {
        RowId(id.into())
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RowId({:?})", &*self.0)
    }
}

impl fmt::Display for RowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for RowId {
    fn from(s: &str) -> Self {
        RowId(Rc::from(s))
    }
}

impl From<String> for RowId {
    fn from(s: String) -> Self {
        RowId(Rc::from(s))
    }
}

impl From<&String> for RowId {
    fn from(s: &String) -> Self {
        RowId(Rc::from(s.as_str()))
    }
}

macro_rules! row_id_from_int {
    ($($t:ty),*) => {$(
        impl From<$t> for RowId {
            fn from(n: $t) -> Self {
                RowId(Rc::from(n.to_string()))
            }
        }
    )*};
}
row_id_from_int!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

/// A clickable or hover-highlighted row's wiring, shared by every cell
/// of the row. `on_click` is `None` on a `highlight_on_hover` row: the
/// hover tint without the cursor or the press.
#[derive(Clone)]
pub(super) struct RowInteraction {
    pub hovered: Signal<bool>,
    pub pressed: Signal<bool>,
    pub on_click: Option<Rc<dyn Fn()>>,
}

/// What a row tells its table — see the module docs.
#[derive(Clone)]
pub(super) struct RowMeta {
    pub explicit_test_id: bool,
    pub id: Option<RowId>,
    pub selectable: bool,
    pub draggable: bool,
    /// The reorder scope (`TableRow(reorder_group = …)`, or its
    /// `TableGroup`'s id).
    pub group: Option<RowId>,
    pub tone: Reactive<RowTone>,
    pub interaction: Option<RowInteraction>,
    /// The row's own density, over the table's (`TableRow(density = …)`).
    pub density: Option<TableDensity>,
    /// Set on a `TableGroup`'s band row.
    pub band: Option<BandMeta>,
    /// Set on the rows of a `TableGroup` that indents them under its band.
    pub indent: Option<RowIndent>,
    /// Whether the row is folded away now (a collapsed `TableGroup`'s
    /// rows): the current cell passes over it.
    pub hidden: Option<Rc<dyn Fn() -> bool>>,
}

/// How far a group's row indents its first cell — see
/// `TableGroup(indent_rows = …)`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct RowIndent {
    /// The band has a collapse toggle, so its title starts past it: the
    /// row clears the toggle's width and the lead's gap as well.
    pub past_toggle: bool,
}

/// What a group's band row tells its table.
#[derive(Clone)]
pub(super) struct BandMeta {
    /// Whether the group moves as a whole in `Table(on_group_reorder = …)`.
    pub draggable: bool,
    /// The band content's left pin — the width of the frozen columns the
    /// table adds before it — the scroller's visible width in a `scroll_x`
    /// table, the table's leading edge inset when the band's cell is the
    /// row's first, and its trailing edge inset. The table sets them while it builds; the
    /// band's style reads them when it resolves.
    pub lead: Rc<std::cell::RefCell<BandLead>>,
}

/// See [`BandMeta::lead`].
#[derive(Clone)]
pub(super) struct BandLead {
    pub pin: Reactive<f32>,
    pub inset: Reactive<super::TableInset>,
    /// The table's trailing edge inset, for the band's actions — `None`
    /// when the rows' last column is an icon column (the actions column),
    /// which keeps its compact padding at the edge, so the actions line
    /// up with it.
    pub trail_inset: Reactive<super::TableInset>,
    /// A `scroll_x` table's scroller viewport width, once measured
    /// (`table::TableBound::on_viewport_width`). `None` outside a
    /// `scroll_x` table, where the band's cell is already the visible
    /// width.
    pub viewport: Option<runtime_core::Signal<Option<f32>>>,
    /// The frozen blocks' inner edges the band's bar draws across itself
    /// in a plain `scroll_x` table — see [`BandEdges`]. `None` elsewhere.
    pub edges: Option<BandEdges>,
}

/// The frozen columns' inner-edge hairlines, continued across a band: a
/// band's one spanning cell has no frozen cell of its own to draw them,
/// so its pinned bar draws a line at each frozen block's width while the
/// table's `ScrollEdges` say columns are scrolled beneath that edge.
#[derive(Clone)]
pub(super) struct BandEdges {
    pub scroll: runtime_core::Signal<table::ScrollEdges>,
    /// The left frozen block's width (the table's added columns with the
    /// author's left-pinned ones), when a column is pinned left.
    pub left: Option<Rc<dyn Fn() -> Option<f32>>>,
    /// The right frozen block's width, when a column is pinned right.
    pub right: Option<Rc<dyn Fn() -> Option<f32>>>,
    /// The band cell's resolved style, whose vertical padding and divider
    /// the lines reach across so they run the row's full height.
    pub cell: runtime_core::StyleApplication,
}

impl Default for BandLead {
    fn default() -> Self {
        BandLead {
            pin: Reactive::Static(0.0),
            inset: Reactive::Static(super::TableInset::None),
            trail_inset: Reactive::Static(super::TableInset::None),
            viewport: None,
            edges: None,
        }
    }
}

impl RowMeta {
    /// A copy with `f` applied, re-attached to `row`.
    pub(super) fn update(row: &Element, f: impl FnOnce(&mut RowMeta)) {
        if let Some(meta) = row_meta(row) {
            let mut meta = (*meta).clone();
            f(&mut meta);
            table::set_row_data(row, Rc::new(meta));
        }
    }
}

/// The [`RowMeta`] a built row carries, if it is a `TableRow`.
pub(super) fn row_meta(row: &Element) -> Option<Rc<RowMeta>> {
    table::row_data(row).and_then(|d| d.downcast::<RowMeta>().ok())
}

/// Tint `cell` with a row's tone — a static selection for a static tone
/// (the sheet stays preminted), a live one for a reactive tone.
pub(super) fn apply_row_tone(cell: &Element, tone: &Reactive<RowTone>) {
    match &tone.live() {
        LiveValue::Static(RowTone::None) => {}
        LiveValue::Static(tone) => {
            let tone = *tone;
            table::map_cell_application(cell, Rc::new(move |app| app.set_axis(tone)));
        }
        LiveValue::Dynamic(f) => {
            let f = f.clone();
            table::map_cell_style(cell, Rc::new(move |app| app.set_axis(f())));
        }
    }
}

/// Give a cell the table added the row's own treatment: its tone, and —
/// on a clickable row — the shared hover tint, the pointer cursor and the
/// row's tap. `touch` replaces the row's tap on this cell (the drag grip
/// takes the drag recognizer instead) while keeping the hover.
pub(super) fn decorate_added_cell(cell: Element, meta: &RowMeta, touch: Option<TouchHandler>) -> Element {
    apply_row_tone(&cell, &meta.tone);
    match (&meta.interaction, touch) {
        (Some(i), None) => {
            super::make_row_cell_interactive(cell, i.hovered, i.pressed, i.on_click.clone())
        }
        (Some(i), Some(touch)) => {
            let (hovered, pressed) = (i.hovered, i.pressed);
            table::map_cell_style(
                &cell,
                Rc::new(move |app| {
                    app.set_axis(TableRowHovered::from(hovered.get() || pressed.get()))
                }),
            );
            table::set_cell_interaction(&cell, touch, Rc::new(move |entering| hovered.set(entering)));
            cell
        }
        (None, Some(touch)) => {
            table::set_cell_touch(&cell, touch);
            cell
        }
        (None, None) => cell,
    }
}
