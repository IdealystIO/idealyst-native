//! The split head of a [`TableProps::scroll_y`](super::TableProps) table:
//! the header rows ([`table_head`](super::table_head)) lay out in a strip
//! of their own ABOVE the rows' scroller, so the vertical scrollbar runs
//! beside the body only, under the header.
//!
//! ```text
//! surface (author style)
//! ├─ header slot
//! ├─ frame (role="table" on web)
//! │  ├─ head row
//! │  │  ├─ head strip — horizontal scroll_view, no scrollbar, as wide as
//! │  │  │  │            the body's viewport
//! │  │  │  └─ head content (as wide as the body's grid) > head grid
//! │  │  └─ head corner (web, when the theme gives one) — the rest of the
//! │  │                 row: the width of a classic scrollbar, or nothing
//! │  └─ body scroller (vertical, or both axes with scroll_x)
//! │     ├─ probe (absolute, zero height: the viewport's width)
//! │     └─ body grid
//! └─ footer slot
//! ```
//!
//! Two grids cannot share column tracks, so the head FOLLOWS the body:
//!
//! - **Column widths.** Each grid gets a zero-height SIZER row first — one
//!   empty cell per column, hidden from assistive tech — whose cells'
//!   widths are that grid's column widths. The head grid starts at its
//!   natural widths; once both are measured, the body sizer's cells take
//!   the head's natural widths as `min_width` floors (so a header label
//!   never ends up wider than its column), and the head grid's tracks
//!   become the body's measured widths, exactly. From then on the head
//!   follows every change of the body (a resize, a fill column, a
//!   resize drag); the floors are the head's widths as first laid out.
//! - **Width.** The head content is as wide as the body grid, and the head
//!   strip as wide as the body scroller's VIEWPORT (the probe) — on web a
//!   classic vertical scrollbar takes width from the viewport, and the
//!   head must end where the body's visible columns end, or a column
//!   frozen to the right would pin at a different x in the head. That
//!   leaves the strip short of the frame by the scrollbar's width, so the
//!   corner above the scrollbar would show no header band or divider: the
//!   theme hands the table a [`TableProps::head_corner`](super::TableProps)
//!   style (the head cells' band and divider, no padding, growing), and
//!   the corner takes whatever the row has left beside the strip — a
//!   classic scrollbar's width, zero with an overlay one. Nothing is
//!   measured for it, and no column moves.
//! - **Horizontal scroll.** The strip is a scroller too, kept at the
//!   body's horizontal offset (and the body at the strip's, when the
//!   strip is scrolled — a trackpad over the header). Frozen columns pin
//!   against each scroller the way they always do, so a frozen head cell
//!   lines up with its column on every backend.
//!
//! The head's floors are taken once, so a header whose content grows
//! after the table is laid out keeps its first width as the column's
//! floor; a table rebuilt for new data measures again.

use super::*;
use std::cell::{Cell, RefCell};

use runtime_shared::primitives::scroll_view::ScrollViewHandle;
use runtime_shared::{LayoutSubscription, Ref, ViewHandle};

/// The measurements and offsets that keep a split head in step with its
/// body. Ownership mirrors [`EdgeWatch`]: the layout callbacks hold
/// `Weak`s, and the building scope's drop disarms the subscriptions so a
/// late layout delivery never writes a dropped signal.
pub(super) struct HeadSync {
    /// The head's natural column widths, captured until the head is
    /// forced to the body's.
    head: RefCell<Vec<Option<f32>>>,
    /// The body's column widths, as last measured.
    body: RefCell<Vec<Option<f32>>>,
    /// The body sizer's `min_width` per column — the head's natural
    /// widths, once known.
    floors: glue::Signal<Option<Vec<f32>>>,
    /// The head grid's tracks — the body's widths, once known.
    forced: glue::Signal<Option<Vec<f32>>>,
    /// The body grid's width — the head content's.
    body_width: glue::Signal<Option<f32>>,
    /// The body scroller's viewport width — the head strip's.
    viewport: glue::Signal<Option<f32>>,
    /// The body grid's height — the rows'.
    body_height: glue::Signal<Option<f32>>,
    /// The body scroller's outer height (its holder's).
    outer_height: glue::Signal<Option<f32>>,
    /// The body scroller's client height (the column probe's): the outer
    /// height less a horizontal scrollbar.
    client_height: glue::Signal<Option<f32>>,
    head_ref: Ref<ScrollViewHandle>,
    body_ref: Ref<ScrollViewHandle>,
    body_x: Cell<f32>,
    body_y: Cell<f32>,
    head_x: Cell<f32>,
    /// Whether the body floors / the head tracks are set — kept here
    /// rather than read back from the signals, whose writes only stage
    /// until the turn's flush.
    floored: Cell<bool>,
    forced_on: Cell<bool>,
    armed: Cell<bool>,
    subs: RefCell<Vec<LayoutSubscription>>,
}

/// The height a classic horizontal scrollbar takes from the body scroller:
/// its outer height past its client height. Zero until both are measured,
/// with an overlay scrollbar, and under a pixel (rounding).
///
/// Why it matters: the scroller is sized to its rows, and on web a classic
/// horizontal scrollbar is drawn INSIDE that height — so a table that only
/// scrolls sideways showed a vertical scrollbar too, for the rows the bar
/// covered. The scroller's starting height takes the bar as well; it still
/// shrinks under a bounded table, where vertical scrolling is real.
fn scrollbar_allowance(outer: Option<f32>, client: Option<f32>) -> f32 {
    match (outer, client) {
        (Some(o), Some(c)) if o - c >= 1.0 => o - c,
        _ => 0.0,
    }
}

/// Slack under which two horizontal offsets are the same — a programmatic
/// scroll lands on a whole device pixel.
const OFFSET_SLACK: f32 = 0.5;

impl HeadSync {
    pub(super) fn new(columns: usize) -> Rc<Self> {
        Self::with_body_ref(columns, None)
    }

    /// [`new`](Self::new), the rows' scroller filling `body_ref` when given:
    /// [`TableBound::bind_scroller`](super::TableBound::bind_scroller)'s handle.
    pub(super) fn with_body_ref(columns: usize, body_ref: Option<Ref<ScrollViewHandle>>) -> Rc<Self> {
        let sync = Rc::new(Self {
            head: RefCell::new(vec![None; columns]),
            body: RefCell::new(vec![None; columns]),
            floors: glue::signal(None),
            forced: glue::signal(None),
            body_width: glue::signal(None),
            viewport: glue::signal(None),
            body_height: glue::signal(None),
            outer_height: glue::signal(None),
            client_height: glue::signal(None),
            head_ref: Ref::new(),
            body_ref: body_ref.unwrap_or_else(Ref::new),
            body_x: Cell::new(0.0),
            body_y: Cell::new(0.0),
            head_x: Cell::new(0.0),
            floored: Cell::new(false),
            forced_on: Cell::new(false),
            armed: Cell::new(true),
            subs: RefCell::default(),
        });
        let on_drop = sync.clone();
        glue::on_scope_drop(move || on_drop.disarm());
        sync
    }

    fn disarm(&self) {
        self.armed.set(false);
        self.subs.borrow_mut().clear();
    }

    /// Track `handle`'s laid-out width and height into `record`.
    fn watch(self: &Rc<Self>, handle: ViewHandle, record: Rc<dyn Fn(&HeadSync, f32, f32)>) {
        if !self.armed.get() {
            return;
        }
        if let Some(frame) = handle.frame().filter(|f| f.width > 0.0) {
            record(self, frame.width, frame.height);
        }
        let weak = Rc::downgrade(self);
        let sub = handle.on_layout(move |w, h| {
            if let Some(sync) = weak.upgrade().filter(|s| s.armed.get()) {
                record(&sync, w, h);
            }
        });
        self.subs.borrow_mut().push(sub);
    }

    /// A binder that watches one cell of the head's sizer row.
    pub(super) fn head_cell(self: &Rc<Self>, i: usize) -> Box<dyn FnOnce(ViewHandle)> {
        let sync = self.clone();
        Box::new(move |h| {
            sync.watch(
                h,
                Rc::new(move |s, w, _h| {
                    // Natural widths only: once forced, the head's cells
                    // report the body's widths back.
                    if !s.forced_on.get() {
                        s.head.borrow_mut()[i] = Some(w);
                        s.settle();
                    }
                }),
            )
        })
    }

    /// A binder that watches one cell of the body's sizer row.
    pub(super) fn body_cell(self: &Rc<Self>, i: usize) -> Box<dyn FnOnce(ViewHandle)> {
        let sync = self.clone();
        Box::new(move |h| {
            sync.watch(
                h,
                Rc::new(move |s, w, _h| {
                    s.body.borrow_mut()[i] = Some(w);
                    s.settle();
                }),
            )
        })
    }

    /// A binder that watches the body grid's width.
    pub(super) fn body_grid(self: &Rc<Self>) -> Box<dyn FnOnce(ViewHandle)> {
        let sync = self.clone();
        Box::new(move |h| {
            sync.watch(
                h,
                Rc::new(|s, w, h| {
                    s.body_width.set(Some(w));
                    s.body_height.set(Some(h));
                }),
            )
        })
    }

    /// A binder that watches the body scroller's viewport (the probe).
    pub(super) fn probe(self: &Rc<Self>) -> Box<dyn FnOnce(ViewHandle)> {
        let sync = self.clone();
        Box::new(move |h| sync.watch(h, Rc::new(|s, w, _h| s.viewport.set(Some(w)))))
    }

    /// A binder that watches the body scroller's client height (the
    /// column probe) — its height less a horizontal scrollbar.
    pub(super) fn client_probe(self: &Rc<Self>) -> Box<dyn FnOnce(ViewHandle)> {
        let sync = self.clone();
        Box::new(move |h| sync.watch_height(h, Rc::new(|s, h| s.client_height.set(Some(h)))))
    }

    /// A binder that watches the body scroller's outer height (its holder).
    pub(super) fn scroller_holder(self: &Rc<Self>) -> Box<dyn FnOnce(ViewHandle)> {
        let sync = self.clone();
        Box::new(move |h| sync.watch_height(h, Rc::new(|s, h| s.outer_height.set(Some(h)))))
    }

    /// [`watch`](Self::watch) for a box that may lay out zero WIDE (the
    /// column probe): its height is recorded whatever its width.
    fn watch_height(self: &Rc<Self>, handle: ViewHandle, record: Rc<dyn Fn(&HeadSync, f32)>) {
        if !self.armed.get() {
            return;
        }
        if let Some(frame) = handle.frame() {
            record(self, frame.height);
        }
        let weak = Rc::downgrade(self);
        let sub = handle.on_layout(move |_w, h| {
            if let Some(sync) = weak.upgrade().filter(|s| s.armed.get()) {
                record(&sync, h);
            }
        });
        self.subs.borrow_mut().push(sub);
    }

    /// The body scroller's style: shrinkable as ever, but its starting
    /// height is the rows AND a horizontal scrollbar, when one shows — see
    /// [`scrollbar_allowance`].
    pub(super) fn body_scroller_style(self: &Rc<Self>) -> StyleProp {
        let (rows, outer, client) = (self.body_height, self.outer_height, self.client_height);
        StyleProp::SheetDynamic(Box::new(move || {
            let app = StyleApplication::new(body_scroller_sheet());
            match (rows.get(), scrollbar_allowance(outer.get(), client.get())) {
                (Some(rows), bar) if bar > 0.0 => app.with_inline(StyleRules {
                    flex_basis: Some(glue::Tokenized::Literal(glue::Length::Px(rows + bar))),
                    ..Default::default()
                }),
                _ => app,
            }
        }))
    }

    /// Take the next step once a side is fully measured: floor the body at
    /// the head's natural widths, then force the head to the body's.
    fn settle(&self) {
        let all = |v: &RefCell<Vec<Option<f32>>>| v.borrow().iter().copied().collect::<Option<Vec<f32>>>();
        if !self.floored.get() {
            match all(&self.head) {
                Some(head) => {
                    self.floored.set(true);
                    self.floors.set(Some(head));
                }
                None => return,
            }
        }
        if let Some(body) = all(&self.body) {
            self.forced_on.set(true);
            self.forced.set(Some(body));
        }
    }

    /// The head grid's column specs: column `i`'s own spec until the body
    /// is measured, then exactly the body's width.
    pub(super) fn head_specs(self: &Rc<Self>, specs: &[Option<ColumnSpec>]) -> Vec<Option<ColumnSpec>> {
        specs
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                let (forced, spec) = (self.forced, spec.clone());
                Some(ColumnSpec::live(move || match forced.with(|f| f.as_ref().and_then(|f| f.get(i).copied())) {
                    Some(w) => ColumnTrack { width: Some(w), ..Default::default() },
                    None => spec.as_ref().map(ColumnSpec::get).unwrap_or_default(),
                }))
            })
            .collect()
    }

    /// A sizer cell's style; the body's carries the head's floor.
    pub(super) fn sizer_style(self: &Rc<Self>, i: usize, floored: bool) -> StyleProp {
        self.sizer_style_for(i, floored, None)
    }

    /// The body sizer's style for column `i` with its spec. A column whose
    /// spec fixes its width takes no floor: its track is that width, and
    /// the head's natural width there is only the track's width when it
    /// was measured. Floored, a later narrower width (a resize reset, a
    /// narrower drag) left the sizer cell overflowing its fixed track —
    /// a grid's `px` track does not grow for an item's `min-width` — and
    /// the head followed the sizer's old width, out of line with the rows.
    pub(super) fn body_sizer_style(self: &Rc<Self>, i: usize, spec: Option<ColumnSpec>) -> StyleProp {
        self.sizer_style_for(i, true, spec)
    }

    fn sizer_style_for(self: &Rc<Self>, i: usize, floored: bool, spec: Option<ColumnSpec>) -> StyleProp {
        let floors = self.floors;
        StyleProp::SheetDynamic(Box::new(move || {
            let app = StyleApplication::new(sizer_sheet());
            let fixed = spec.as_ref().is_some_and(|s| s.get().width.is_some());
            let floor =
                (floored && !fixed).then(|| floors.with(|f| f.as_ref().and_then(|f| f.get(i).copied()))).flatten();
            match floor {
                Some(w) => app.with_inline(StyleRules { min_width: Some(px(w)), ..Default::default() }),
                None => app,
            }
        }))
    }

    /// The head strip's style: as wide as the body's viewport.
    pub(super) fn strip_style(self: &Rc<Self>) -> StyleProp {
        let viewport = self.viewport;
        StyleProp::SheetDynamic(Box::new(move || {
            let app = StyleApplication::new(strip_sheet());
            match viewport.get() {
                Some(w) => app.with_inline(StyleRules { width: Some(px(w)), ..Default::default() }),
                None => app,
            }
        }))
    }

    /// The head content's style: as wide as the body grid.
    pub(super) fn content_style(self: &Rc<Self>) -> StyleProp {
        let width = self.body_width;
        StyleProp::SheetDynamic(Box::new(move || {
            let app = StyleApplication::new(head_content_sheet());
            match width.get() {
                Some(w) => app.with_inline(StyleRules { width: Some(px(w)), ..Default::default() }),
                None => app,
            }
        }))
    }

    /// The body scrolled: move the head strip to the same horizontal
    /// offset.
    pub(super) fn on_body_scroll(&self, x: f32, y: f32) {
        self.body_x.set(x);
        self.body_y.set(y);
        if (self.head_x.get() - x).abs() > OFFSET_SLACK {
            self.head_x.set(x);
            self.head_ref.with(|h| h.scroll_to(x, 0.0));
        }
    }

    /// The head strip scrolled (a trackpad or drag over the header): move
    /// the body to the same horizontal offset, keeping its vertical one.
    pub(super) fn on_head_scroll(&self, x: f32) {
        self.head_x.set(x);
        if (self.body_x.get() - x).abs() > OFFSET_SLACK {
            self.body_x.set(x);
            self.body_ref.with(|h| h.scroll_to(x, self.body_y.get()));
        }
    }

    pub(super) fn head_ref(&self) -> Ref<ScrollViewHandle> {
        self.head_ref
    }

    pub(super) fn body_ref(&self) -> Ref<ScrollViewHandle> {
        self.body_ref
    }
}

fn px(v: f32) -> glue::Tokenized<glue::Length> {
    glue::Tokenized::Literal(glue::Length::Px(v))
}

/// A sizer cell: no height, no padding, no border — it only measures (and
/// floors) its column.
fn sizer_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        let zero = || Some(px(0.0));
        runtime_shared::StyleSheet::r#static(StyleRules {
            height: zero(),
            min_height: zero(),
            padding_top: zero(),
            padding_bottom: zero(),
            padding_left: zero(),
            padding_right: zero(),
            border_top_width: Some(glue::Tokenized::Literal(0.0)),
            border_bottom_width: Some(glue::Tokenized::Literal(0.0)),
            border_left_width: Some(glue::Tokenized::Literal(0.0)),
            border_right_width: Some(glue::Tokenized::Literal(0.0)),
            overflow: Some(runtime_shared::Overflow::Hidden),
            ..Default::default()
        })
        .premint_as("table.v1.sizer")
    })
}

/// The head strip: a horizontal scroller with no scrollbar of its own (the
/// body's is the one to drag), content laid on its main axis at its own
/// width, never shrinking below its rows.
fn strip_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules {
            flex_direction: Some(glue::FlexDirection::Row),
            align_items: Some(glue::AlignItems::FlexStart),
            flex_grow: Some(glue::Tokenized::Literal(0.0)),
            flex_shrink: Some(glue::Tokenized::Literal(0.0)),
            flex_basis: Some(glue::Tokenized::Literal(glue::Length::Auto)),
            scrollbar: Some(runtime_shared::ScrollbarVisibility::Hidden),
            ..Default::default()
        })
        .premint_as("table.v1.head_strip")
    })
}

/// The head content: its own width (the body grid's once measured), never
/// squeezed by the strip.
fn head_content_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules {
            flex_shrink: Some(glue::Tokenized::Literal(0.0)),
            ..Default::default()
        })
        .premint_as("table.v1.head_content")
    })
}

/// The frame around the head strip and the body scroller: sized like the
/// scroller it replaces in the surface (content-sized, shrinkable to 0, so
/// a bounded surface still caps the rows) — see
/// [`edge_watch_holder_rules`].
pub(super) fn frame_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(edge_watch_holder_rules()).premint_as("table.v1.frame")
    })
}

/// The probe in the body scroller: absolutely placed across the
/// scroller's padding box at zero height, so its width is the viewport's
/// (a classic scrollbar excluded) whatever the content's width.
///
/// `width: 100%`, not `right: 0`: the body scroller scrolls along X when
/// the table does, and an X-scroller's child without a width of its own is
/// sized `max-content` (`css::HSCROLL_CONTENT_RESET`, and the same default
/// in `runtime_layout`) — which would make an empty probe 0 wide.
pub(super) fn probe_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules {
            position: Some(glue::Position::Absolute),
            left: Some(px(0.0)),
            width: Some(glue::Tokenized::Literal(glue::Length::Percent(100.0))),
            top: Some(px(0.0)),
            height: Some(px(0.0)),
            ..Default::default()
        })
        .premint_as("table.v1.probe")
    })
}

/// The body scroller: the probe's containing block. Both lowerings use
/// it — the premint dump runs the native lowering, so a web-only sheet
/// would have no CSS in a `--premint-only` bundle.
pub(super) fn body_scroller_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules {
            position: Some(glue::Position::Relative),
            ..Default::default()
        })
        .premint_as("table.v1.body_scroller")
    })
}

/// Split a table's children into its header sections and the rest.
pub(super) fn take_head(rows: Vec<Element>) -> (Vec<Element>, Vec<Element>) {
    rows.into_iter().partition(is_head)
}

/// The head row: the strip, then the corner beside it.
fn head_row_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules {
            flex_direction: Some(glue::FlexDirection::Row),
            align_items: Some(glue::AlignItems::Stretch),
            flex_shrink: Some(glue::Tokenized::Literal(0.0)),
            ..Default::default()
        })
        .premint_as("table.v1.head_row")
    })
}

/// The head strip, and the corner beside it when there is one.
fn head_with_corner(strip: Element, corner: Option<StyleProp>) -> Element {
    match corner {
        None => strip,
        Some(style) => {
            let corner = runtime_vocabulary::builders::view().style(style).build();
            glue::view(vec![strip, corner])
                .with_style(StyleProp::Sheet(Box::new(StyleApplication::new(head_row_sheet()))))
                .into_element()
        }
    }
}

/// The column probe in the body scroller: absolutely placed down the
/// scroller's padding box at zero width, so its height is the client
/// height (a horizontal scrollbar excluded) whatever the rows' height.
fn client_probe_sheet() -> Rc<runtime_shared::StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        runtime_shared::StyleSheet::r#static(StyleRules {
            position: Some(glue::Position::Absolute),
            left: Some(px(0.0)),
            top: Some(px(0.0)),
            bottom: Some(px(0.0)),
            width: Some(px(0.0)),
            ..Default::default()
        })
        .premint_as("table.v1.client_probe")
    })
}

/// The column probe view.
fn client_probe(sync: &Rc<HeadSync>) -> Element {
    let fill = sync.client_probe();
    runtime_vocabulary::builders::view()
        .style(StyleProp::Sheet(Box::new(StyleApplication::new(client_probe_sheet()))))
        .on_handle(move |h| fill(h))
        .build()
}

/// The holder around the body scroller: content-sized and shrinkable like
/// the frame (so a bounded table still caps the rows), measured for the
/// scroller's outer height.
fn scroller_holder(sync: &Rc<HeadSync>, scroller: Element) -> Element {
    let fill = sync.scroller_holder();
    runtime_vocabulary::builders::view()
        .children(vec![scroller])
        .style(StyleProp::Sheet(Box::new(StyleApplication::new(frame_sheet()))))
        .on_handle(move |h| fill(h))
        .build()
}

/// The probe view.
pub(super) fn probe(sync: &Rc<HeadSync>) -> Element {
    let fill = sync.probe();
    runtime_vocabulary::builders::view()
        .style(StyleProp::Sheet(Box::new(StyleApplication::new(probe_sheet()))))
        .on_handle(move |h| fill(h))
        .build()
}

/// The head strip around the head grid.
pub(super) fn head_strip(sync: &Rc<HeadSync>, head_grid: Element) -> Element {
    let content = glue::view(vec![head_grid]).with_style(sync.content_style()).into_element();
    let on_scroll = sync.clone();
    glue::scroll_view(vec![content])
        .axis(runtime_shared::ScrollAxis::Horizontal)
        .bounces(false)
        .on_scroll(move |x, _y| on_scroll.on_head_scroll(x))
        .bind(sync.head_ref())
        .with_style(sync.strip_style())
        .into_element()
}

// ============================================================================
// Web
// ============================================================================

/// Say every row's and cell's role explicitly — the rows of a split-head
/// table's `<table>`s, which are presentational (the frame is the table).
fn set_roles(rows: &mut [Element]) {
    for r in rows.iter_mut() {
        visit_rows_mut(r, |row| {
            if let Element::Item { data, .. } = &*row {
                if let Some(c) = data.downcast_ref::<PrimCell<TableRowPrim>>() {
                    c.with_mut(|p| p.roles = true);
                }
            }
            visit_row_cells(row, |cell| {
                visit_cell(cell, &mut |_, table_cell| {
                    if let Some(p) = table_cell {
                        p.roles = true;
                    }
                });
            });
        });
    }
}

/// A web sizer row: `<tr aria-hidden>` of `columns` empty `<td>`s.
fn web_sizer_row(
    columns: usize,
    style: impl Fn(usize) -> StyleProp,
    fill: impl Fn(usize) -> Box<dyn FnOnce(ViewHandle)>,
) -> Element {
    let cells = (0..columns)
        .map(|i| {
            let cell = item_lowering::cell_item(false, ColSpan::default(), Vec::new(), Some(style(i)));
            let mut f = Some(fill(i));
            visit_cell(&cell, &mut |_, table_cell| {
                if let (Some(p), Some(f)) = (table_cell, f.take()) {
                    p.ref_fill = Some(f);
                    p.roles = true;
                }
            });
            cell
        })
        .collect();
    item(
        PrimCell::new(TableRowPrim {
            style: None,
            ref_fill: None,
            grid: false,
            data: None,
            collapsed: None,
            presentational: true,
            roles: true,
        }),
        cells,
    )
}

/// The web split-head table (see the module docs). `rows` are the
/// table's children with spans resolved and row collapse applied; `grid`
/// is the body's layout mode.
#[allow(clippy::too_many_arguments)]
pub(super) fn web(
    rows: Vec<Element>,
    columns: usize,
    specs: Vec<Option<ColumnSpec>>,
    grid: bool,
    style: Option<StyleProp>,
    scroll_x: bool,
    header_slot: Option<Element>,
    footer_slot: Option<Element>,
    watch: Option<Rc<EdgeWatch>>,
    viewport_probe: Option<Element>,
    head_corner: Option<StyleProp>,
    scroller: Option<ScrollerBinding>,
) -> Element {
    let sync = HeadSync::with_body_ref(columns, scroller.as_ref().map(|b| b.handle));
    let (mut head, mut body) = take_head(rows);
    set_roles(&mut head);
    set_roles(&mut body);

    // Body: the sizer row first, then the rows, in the body's own mode.
    body.insert(
        0,
        web_sizer_row(
            columns,
            |i| sync.body_sizer_style(i, specs.get(i).cloned().flatten()),
            |i| sync.body_cell(i),
        ),
    );
    let body_fill: Box<dyn FnOnce(ViewHandle)> = {
        let measure = sync.body_grid();
        match watch.clone() {
            Some(watch) => Box::new(move |h: ViewHandle| {
                watch.measure(h.clone(), |w| &w.content);
                measure(h);
            }),
            None => measure,
        }
    };
    let fills = grid && has_flex_column(&specs);
    let body_table = if grid {
        item(
            PrimCell::new(TablePrim {
                style: Some(grid_columns_style(specs.clone())),
                scroll_x,
                scroll_y: true,
                grid: true,
                fills,
                framed: true,
                ref_fill: Some(body_fill),
            }),
            into_grid_rows(body),
        )
    } else {
        item(
            PrimCell::new(TablePrim {
                style: None,
                scroll_x,
                scroll_y: true,
                grid: false,
                fills: false,
                framed: true,
                ref_fill: Some(body_fill),
            }),
            body,
        )
    };

    // Head: always grid tracks, so they can be forced to the body's.
    head.push(web_sizer_row(columns, |i| sync.sizer_style(i, false), |i| sync.head_cell(i)));
    let head_table = item(
        PrimCell::new(TablePrim {
            style: Some(grid_columns_style(sync.head_specs(&specs))),
            // Natural widths, never wrapped: the head starts at its
            // content's width and is then held to the body's.
            scroll_x: true,
            scroll_y: true,
            grid: true,
            fills: false,
            framed: true,
            ref_fill: None,
        }),
        into_grid_rows(head),
    );

    let on_scroll = sync.clone();
    let body_scroller = edge_watched_scroller(
        glue::scroll_view(
            [probe(&sync), client_probe(&sync)].into_iter().chain(viewport_probe).chain([body_table]).collect(),
        )
            .bind(sync.body_ref())
            .with_style(sync.body_scroller_style()),
        scroller_axis(scroll_x, true),
        watch,
        ScrollerBinding::listener(scroller.as_ref(), Some(Rc::new(move |x, y| on_scroll.on_body_scroll(x, y)))),
        ScrollerBinding::viewport(scroller.as_ref()),
    );
    let frame = item(
        PrimCell::new(TableFramePrim {
            style: Some(StyleProp::Sheet(Box::new(StyleApplication::new(frame_sheet())))),
        }),
        vec![head_with_corner(head_strip(&sync, head_table), head_corner), scroller_holder(&sync, body_scroller)],
    );
    surface_with_slots(frame, style, header_slot, footer_slot)
}

// ============================================================================
// Native
// ============================================================================

/// A native sizer row: `columns` empty grid cells.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn native_sizer_row(
    columns: usize,
    style: impl Fn(usize) -> StyleProp,
    fill: impl Fn(usize) -> Box<dyn FnOnce(ViewHandle)>,
) -> NativeRow {
    let cells = (0..columns)
        .map(|i| {
            let f = fill(i);
            runtime_vocabulary::builders::view().style(style(i)).on_handle(move |h| f(h)).build()
        })
        .collect();
    NativeRow { cells, spans: vec![1; columns], slots: None, region: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_world::World;

    fn widths(spec: &[Option<ColumnSpec>]) -> Vec<Option<f32>> {
        spec.iter().map(|s| s.as_ref().and_then(|s| s.get().width)).collect()
    }

    fn record_head(sync: &HeadSync, i: usize, w: f32) {
        if !sync.forced_on.get() {
            sync.head.borrow_mut()[i] = Some(w);
            sync.settle();
        }
    }

    fn record_body(sync: &HeadSync, i: usize, w: f32) {
        sync.body.borrow_mut()[i] = Some(w);
        sync.settle();
    }

    /// Run `f` in `world`, then commit what it staged.
    /// Regression: a classic vertical scrollbar narrows the body's
    /// viewport and the strip ends there (so a right-frozen column pins at
    /// the body's x), which left the corner above the scrollbar without a
    /// header band or divider. A theme's corner style now sits BESIDE the
    /// strip in one row and grows into the remainder; without one the strip
    /// stands alone, as before.
    #[test]
    fn regression_the_head_corner_sits_beside_the_strip() {
        let world = World::new();
        let (with, without) = world.enter(|| {
            let strip = || glue::view(vec![]).into_element();
            let corner = StyleProp::Static(Rc::new(StyleRules {
                flex_grow: Some(glue::Tokenized::Literal(1.0)),
                ..Default::default()
            }));
            (head_with_corner(strip(), Some(corner)), head_with_corner(strip(), None))
        });
        match &with {
            Element::Item { children, .. } => {
                assert_eq!(children.len(), 2, "the strip, then the corner");
                match &children[1] {
                    Element::Item { data, .. } => {
                        let style = data.downcast_ref::<PrimCell<prims::ViewPrim>>().expect("the corner is a view").take().style;
                        assert!(matches!(style, Some(StyleProp::Static(ref r)) if r.flex_grow.is_some()), "it carries the theme's style");
                    }
                    _ => panic!("corner item"),
                }
            }
            _ => panic!("head row item"),
        }
        match &without {
            Element::Item { children, .. } => assert!(children.is_empty(), "no corner: the strip itself, unwrapped"),
            _ => panic!("strip item"),
        }
    }

    /// Regression: the rows scroller's starting height was its rows', and a
    /// classic horizontal scrollbar is drawn inside that height, so it
    /// covered the last rows and brought up a vertical scrollbar with
    /// nothing to scroll. The starting height now adds the bar's height;
    /// with an overlay scrollbar it stays the rows'.
    #[test]
    fn regression_the_rows_scroller_starts_tall_enough_for_a_horizontal_scrollbar() {
        let world = World::new();
        let sync = world.enter(|| HeadSync::new(1));
        let basis = || {
            world.enter(|| match sync.body_scroller_style() {
                StyleProp::SheetDynamic(f) => f().inline().and_then(|r| r.flex_basis.clone()),
                _ => panic!("a dynamic sheet"),
            })
        };
        // 294 px of rows; the holder 309 px tall, the probe's client 294.
        step(&world, || {
            sync.body_height.set(Some(294.0));
            sync.outer_height.set(Some(309.0));
            sync.client_height.set(Some(294.0));
        });
        assert_eq!(basis(), Some(glue::Tokenized::Literal(glue::Length::Px(309.0))), "the rows and the bar");

        // An overlay scrollbar takes no height: no starting height is set.
        step(&world, || sync.outer_height.set(Some(294.0)));
        assert_eq!(basis(), None);
    }

    /// The scroller's starting height takes a classic horizontal
    /// scrollbar (outer past client), and nothing for an overlay one.
    #[test]
    fn the_scrollbar_allowance_is_outer_past_client() {
        assert_eq!(scrollbar_allowance(Some(309.0), Some(294.0)), 15.0);
        assert_eq!(scrollbar_allowance(Some(294.0), Some(294.0)), 0.0);
        assert_eq!(scrollbar_allowance(Some(294.4), Some(294.0)), 0.0, "rounding");
        assert_eq!(scrollbar_allowance(None, Some(294.0)), 0.0);
    }

    fn step<R>(world: &World, f: impl FnOnce() -> R) -> R {
        let r = world.enter(f);
        world.flush();
        r
    }

    /// The head waits for both sides, floors the body at its natural
    /// widths, then takes the body's widths exactly — and keeps following
    /// the body, never re-reading its own (forced) widths as natural.
    #[test]
    fn head_floors_the_body_then_follows_it() {
        let world = World::new();
        let (sync, head) = step(&world, || {
            let sync = HeadSync::new(2);
            let specs = vec![Some(ColumnSpec::new(ColumnTrack { width: Some(120.0), ..Default::default() })), None];
            let head = sync.head_specs(&specs);
            (sync, head)
        });
        let floors = || world.enter(|| sync.floors.with_untracked(|f| f.clone()));
        assert_eq!(world.enter(|| widths(&head)), vec![Some(120.0), None], "unforced: the columns' own specs");

        step(&world, || {
            record_body(&sync, 0, 120.0);
            record_body(&sync, 1, 40.0);
        });
        assert_eq!(floors(), None, "no floors before the head is measured");
        assert_eq!(world.enter(|| widths(&head)), vec![Some(120.0), None], "not forced before the head is measured");

        step(&world, || {
            record_head(&sync, 0, 120.0);
            record_head(&sync, 1, 64.0);
        });
        assert_eq!(floors(), Some(vec![120.0, 64.0]));
        assert_eq!(world.enter(|| widths(&head)), vec![Some(120.0), Some(40.0)], "forced to the body's widths");

        // The floor takes: the body's column grows, the head follows.
        step(&world, || record_body(&sync, 1, 64.0));
        assert_eq!(world.enter(|| widths(&head)), vec![Some(120.0), Some(64.0)]);
        // A forced head reports the body's width back; it is not a new
        // natural width.
        step(&world, || {
            record_head(&sync, 1, 64.0);
            record_body(&sync, 1, 300.0);
        });
        assert_eq!(floors(), Some(vec![120.0, 64.0]), "floors are taken once");
        assert_eq!(world.enter(|| widths(&head)), vec![Some(120.0), Some(300.0)], "a wider body column widens the head's");
    }

    /// LumiTask #72: resetting a resized column (to 280px, from a width
    /// the table was laid out at, 334px) left the header at 334 while the
    /// rows went back to 280. The body sizer kept the head's natural width
    /// as its floor; in a fixed `px` track a `min-width` overflows the
    /// track instead of growing it, the sizer measured 334, and the head
    /// followed it. A fixed-width column's sizer takes no floor.
    #[test]
    fn regression_a_fixed_width_column_takes_no_floor() {
        let world = World::new();
        let (sync, width) = step(&world, || {
            let sync = HeadSync::new(2);
            sync.floors.set(Some(vec![334.0, 72.0]));
            (sync, glue::signal(Some(280.0_f32)))
        });
        world.enter(|| {
            let min = |prop: StyleProp| match prop {
                StyleProp::SheetDynamic(f) => f().inline().and_then(|r| r.min_width.clone()),
                _ => panic!("sizer styles are live sheet applications"),
            };
            let fixed = ColumnSpec::live(move || ColumnTrack { width: width.get(), ..Default::default() });
            assert_eq!(min(sync.body_sizer_style(0, Some(fixed.clone()))), None, "a fixed column: no floor");
            // A content-sized column keeps the floor the header needs.
            assert_eq!(min(sync.body_sizer_style(1, None)), Some(px(72.0)));
            let fill = ColumnSpec::new(ColumnTrack { flex: Some(1.0), ..Default::default() });
            assert_eq!(min(sync.body_sizer_style(1, Some(fill))), Some(px(72.0)), "a fill column too");
            // A resizable column whose width is cleared goes back to sizing
            // by content, and takes the floor again.
            width.set(None);
        });
        world.flush();
        world.enter(|| {
            let min = |prop: StyleProp| match prop {
                StyleProp::SheetDynamic(f) => f().inline().and_then(|r| r.min_width.clone()),
                _ => panic!("sizer styles are live sheet applications"),
            };
            let cleared = ColumnSpec::live(move || ColumnTrack { width: width.get(), ..Default::default() });
            assert_eq!(min(sync.body_sizer_style(0, Some(cleared))), Some(px(334.0)));
        });
    }

    /// A body cell's sizer carries the head's floor; the head's does not.
    #[test]
    fn only_the_body_sizer_is_floored() {
        let world = World::new();
        let sync = step(&world, || {
            let sync = HeadSync::new(1);
            sync.floors.set(Some(vec![72.0]));
            sync
        });
        world.enter(|| {
            let min = |prop: StyleProp| match prop {
                StyleProp::SheetDynamic(f) => f().inline().and_then(|r| r.min_width.clone()),
                _ => panic!("sizer styles are live sheet applications"),
            };
            assert_eq!(min(sync.sizer_style(0, true)), Some(px(72.0)));
            assert_eq!(min(sync.sizer_style(0, false)), None);
        });
    }

    /// Scrolling either side moves the other to the same horizontal
    /// offset once — the echo of that programmatic scroll is a no-op.
    #[test]
    fn scroll_offsets_sync_both_ways_without_echo() {
        let world = World::new();
        world.enter(|| {
            let sync = HeadSync::new(1);
            sync.on_body_scroll(80.0, 30.0);
            assert_eq!(sync.head_x.get(), 80.0, "the head strip is sent to the body's offset");
            sync.on_head_scroll(80.0);
            assert_eq!(sync.body_x.get(), 80.0, "the strip's echo does not move the body");
            sync.on_head_scroll(140.0);
            assert_eq!(sync.body_x.get(), 140.0, "scrolling the strip moves the body");
            assert_eq!(sync.body_y.get(), 30.0, "…keeping its vertical offset");
        });
    }
}
