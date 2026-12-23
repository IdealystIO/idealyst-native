//! [`TableGroup`] — a group of a table's rows under a band row: a settings
//! screen grouped by category, a crew grouped by heading.
//!
//! ```ignore
//! let open = signal(false);
//! ui! {
//!     Table(columns = columns, on_reorder = Some(move_row), on_group_reorder = Some(move_group)) {
//!         TableRow { … header … }
//!         for g in groups {
//!             TableGroup(
//!                 id = Some(g.id.clone().into()),
//!                 title = g.name.clone(),
//!                 collapsed = Some(g.collapsed),
//!                 actions = Some(ui! { IconButton(icon = Some(PLUS), label = Some("Add".into()), on_click = add(g.id.clone())) }),
//!             ) {
//!                 for item in g.items {
//!                     TableRow(id = Some(item.id.clone().into())) { … }
//!                 }
//!             }
//!         }
//!     }
//! }
//! ```
//!
//! - **The band** is a row of its own spanning the table's columns, in the
//!   group tone (`RowTone::Group`, the header band's neutral tint): the
//!   title, a collapse toggle when the group is collapsible, and trailing
//!   `actions`. In a `scroll_x` table the band's content is held to the
//!   scroller's visible width and pinned to its left edge (past the
//!   selection and grip columns) while the columns scroll beneath it: the
//!   title and toggle at the left, the actions at the right edge, and a
//!   one-line title truncates before the actions rather than running
//!   under them.
//! - **Collapsing.** `collapsed = Some(signal)` adds the toggle; the app
//!   owns the signal, so a collapse survives a rebuild of the table. A
//!   collapsed group's rows keep their place but take no height — the
//!   table is not rebuilt — and a column model keeps every column still.
//! - **Accessibility.** The group is its own row group (`<tbody
//!   role="rowgroup">` on web) named by its title, and the toggle is a
//!   button announced as expanded or collapsed.
//! - **Reorder.** A group's rows reorder among themselves only: the group
//!   is their `reorder_group` (a row's own `reorder_group` still wins).
//!   With `Table(on_group_reorder = …)` the band carries a grip, and
//!   dragging it moves the band with its rows among the draggable groups.
//! - **Indent.** A collapsible group's rows indent under the band: each
//!   row's first cell starts past the band's title by one `group_row`
//!   step, so a row reads as the band's child. `indent_rows = Some(…)`
//!   turns it on or off for any group.
//! - **Density.** `density` sets the band's own row padding — a band is
//!   usually denser than its rows.

use std::rc::Rc;

use runtime_core::accessibility::{AccessibilityTraits, Role};
use runtime_core::{
    component, signal, text as text_node, ui, ChildList, Element, IdealystSchema, IntoElement,
    Easing, Reactive, LiveValue, Signal, StyleApplication, StyleRules, Transition,
};

use super::rows::{BandLead, BandMeta, RowIndent, RowMeta};
use super::styles::TableStyles;
use super::{ColSpan, ColumnPin, InsetSide, RowId, RowTone, TableCell, TableDensity, TableRow};
use crate::components::icon::Icon;

/// The collapse toggle's chevron size, px.
const TOGGLE_ICON_PX: f32 = 16.0;

/// Chevron down: the group is open.
const EXPANDED_MARK: runtime_core::IconData = runtime_core::IconData {
    view_box: (24, 24),
    paths: &["M6 9l6 6 6-6"],
    fill_rule: runtime_core::FillRule::NonZero,
    filled: false,
};

/// Chevron right: the group is collapsed.
const COLLAPSED_MARK: runtime_core::IconData = runtime_core::IconData {
    view_box: (24, 24),
    paths: &["M9 6l6 6-6 6"],
    fill_rule: runtime_core::FillRule::NonZero,
    filled: false,
};

/// Props for [`TableGroup`].
#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct TableGroupProps {
    /// The group's rows — `TableRow`s.
    #[prop(example = ui! {
        TableRow {
            TableCell(text = Some("Drill 4".to_string()))
            TableCell(text = Some("Running".to_string()))
        }
        TableRow {
            TableCell(text = Some("Drill 7".to_string()))
            TableCell(text = Some("Idle".to_string()))
        }
    })]
    pub children: Vec<Element>,
    /// The group's identity: the `reorder_group` of its rows. `None`
    /// scopes the rows to the group all the same.
    #[prop(static)]
    pub id: Option<RowId>,
    /// The band's title, and the group's accessible name.
    #[prop(example = String::from("Group"))]
    pub title: String,
    /// Band content in place of the title text — an icon beside the name,
    /// a count. The title still names the group for assistive tech.
    #[prop(static)]
    pub header: Option<Element>,
    /// The band's trailing content — an add button, a menu — pinned to the
    /// scroller's right edge.
    #[prop(static)]
    pub actions: Option<Element>,
    /// Makes the group collapsible: the band gets a toggle, and while the
    /// signal is `true` the group's rows take no height. The app owns the
    /// signal, so the state survives a rebuild.
    #[prop(static)]
    pub collapsed: Option<Signal<bool>>,
    /// The band's tint. `RowTone::Group` (the default) is the header
    /// band's neutral tint.
    pub tone: RowTone,
    /// The band row's padding, over the table's `density`.
    #[prop(static)]
    pub density: Option<TableDensity>,
    /// Whether the band carries a grip in `Table(on_group_reorder = …)`.
    /// Default `true`.
    #[prop(static)]
    pub draggable: bool,
    /// Whether the group's rows indent under the band, so a row reads as
    /// its band's child: each row's first cell starts past the band's
    /// title (past the collapse toggle, when there is one) by one
    /// `group_row` step. `None` (the default) indents a collapsible
    /// group's rows and leaves a fixed group's alone.
    #[prop(static)]
    pub indent_rows: Option<bool>,
}

impl Default for TableGroupProps {
    fn default() -> Self {
        Self {
            children: Vec::new(),
            id: None,
            title: Reactive::Static(String::new()),
            header: None,
            actions: None,
            collapsed: None,
            tone: Reactive::Static(RowTone::Group),
            density: None,
            draggable: true,
            indent_rows: None,
        }
    }
}

/// A group of rows under a band row — see the module docs. Place it
/// among a `Table`'s rows, after the header.
#[component(children)]
pub fn TableGroup(props: TableGroupProps) -> Element {
    let mut rows: Vec<Element> = Vec::with_capacity(props.children.len() + 1);
    for c in props.children {
        ChildList::append_to(c, &mut rows);
    }
    let label = props.title.get();
    let collapsed = props.collapsed;

    // The rows: scoped to the group for reorder, indented under the band,
    // and collapsible.
    let indent = props
        .indent_rows
        .unwrap_or(collapsed.is_some())
        .then_some(RowIndent { past_toggle: collapsed.is_some() });
    for row in &rows {
        RowMeta::update(row, |m| {
            if m.group.is_none() {
                m.group = props.id.clone();
            }
            m.indent = indent;
            if let Some(c) = collapsed {
                m.hidden = Some(Rc::new(move || c.get()));
            }
        });
        if let Some(c) = collapsed {
            table::set_row_collapsed(row, Rc::new(move || c.get()));
        }
    }

    // The band's content pins past the columns the table adds, and in a
    // `scroll_x` table is no wider than the scroller's viewport past them
    // — widths only the table knows, so it fills them in.
    let band_lead = Rc::new(std::cell::RefCell::new(BandLead::default()));
    let bar_of = band_lead.clone();
    let bar_style = move || {
        let lead = bar_of.borrow();
        TableStyles::band_bar().into_style_application().with_inline_merged(band_bar_rules(
            lead.pin.get(),
            lead.viewport.and_then(|v| v.get()),
        ))
    };
    let lead_of = band_lead.clone();
    let lead_style = move || {
        let lead = lead_of.borrow();
        lead.inset.get().apply(TableStyles::band_lead().into_style_application(), InsetSide::Left)
    };
    let title = props.title.clone();
    let lead = match props.header {
        Some(header) => header,
        None => band_title(title),
    };
    let toggle = collapsed.map(|c| ui! { GroupToggle(collapsed = c, title = label.clone()) });
    let trail_of = band_lead.clone();
    let trail_style = move || {
        let lead = trail_of.borrow();
        lead.trail_inset.get().apply(TableStyles::band_trail().into_style_application(), InsetSide::Right)
    };
    let trail = props.actions.map(|a| ui! { view(style = trail_style) { a } });
    let (left_of, right_of) = (band_lead.clone(), band_lead.clone());
    let left_edge = move || band_edge_style(&left_of.borrow(), ColumnPin::Left);
    let right_edge = move || band_edge_style(&right_of.borrow(), ColumnPin::Right);
    let band = ui! {
        TableRow(tone = props.tone, selectable = false, draggable = false, density = props.density) {
            TableCell(span = ColSpan::Rest) {
                view(style = bar_style) {
                    view(style = lead_style) {
                        toggle
                        lead
                    }
                    view(style = TableStyles::band_spacer()) {}
                    trail
                    view(style = left_edge) {}
                    view(style = right_edge) {}
                }
            }
        }
    };
    // The band's cell hands its horizontal padding to the pinned content.
    table::visit_row_cells(&band, |cell| {
        table::map_cell_application(cell, Rc::new(|app| app.with("row_kind", "band")));
    });
    RowMeta::update(&band, |m| m.band = Some(BandMeta { draggable: props.draggable, lead: band_lead }));
    rows.insert(0, band);
    table::table_group(table::TableGroupProps { children: rows, label: Some(label) })
}

/// The band bar's placement: pinned `pin` px from the scroller's left
/// edge (past the columns the table adds), and — once a `scroll_x`
/// table's viewport is measured — no wider than the viewport past them,
/// so its actions end at the viewport's right edge and the title
/// truncates before them. A cap, not a width: a table no wider than its
/// viewport keeps the bar at its cell's width.
pub(super) fn band_bar_rules(pin: f32, viewport: Option<f32>) -> runtime_core::StyleRules {
    let px = |v: f32| Some(runtime_core::Tokenized::Literal(runtime_core::Length::Px(v)));
    runtime_core::StyleRules {
        left: px(pin),
        max_width: viewport.and_then(|w| px((w - pin).max(0.0))),
        ..Default::default()
    }
}

/// One of the frozen blocks' inner-edge lines across the band's bar (see
/// `BandEdges`): at the block's width from the scroller's edge (the bar
/// starts `pin` px in on the left, and ends at the viewport on the right
/// while columns overflow it), reaching across the band cell's vertical
/// padding and divider so it runs the row's height like a frozen cell's
/// border. Not drawn outside a plain `scroll_x` table, or while the
/// table's `ScrollEdges` say nothing is scrolled beneath that edge.
pub(super) fn band_edge_style(lead: &BandLead, side: ColumnPin) -> StyleApplication {
    use runtime_core::{Length, Tokenized};
    let app = TableStyles::band_edge().into_style_application();
    let Some(edges) = &lead.edges else { return app };
    let (block, behind) = match side {
        ColumnPin::Left => (&edges.left, edges.scroll.get().left),
        ColumnPin::Right => (&edges.right, edges.scroll.get().right),
    };
    let Some(width) = block.as_ref().and_then(|w| w()) else { return app };
    let cell = runtime_core::resolve_style(&edges.cell);
    let px = |l: &Option<Tokenized<Length>>| match l.as_ref().map(|l| l.resolve()) {
        Some(Length::Px(v)) => v,
        _ => 0.0,
    };
    let lit = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let above = px(&cell.padding_top);
    let below = px(&cell.padding_bottom) + cell.border_bottom_width.as_ref().map_or(0.0, |w| w.resolve());
    // The frozen cell's border is its innermost pixel: the block's width
    // less one, from its edge.
    let offset = width - 1.0;
    let rules = match side {
        ColumnPin::Left => StyleRules { left: lit(offset - lead.pin.get()), ..Default::default() },
        ColumnPin::Right => StyleRules { right: lit(offset), ..Default::default() },
    };
    app.with("drawn", if behind { "shown" } else { "hidden" }).with_inline_merged(StyleRules {
        top: lit(-above),
        bottom: lit(-below),
        ..rules
    })
}

/// The band's title text.
fn band_title(title: Reactive<String>) -> Element {
    let style = TableStyles::band_title();
    match title.live() {
        LiveValue::Static(s) => text_node(s).with_style(style).into_element(),
        LiveValue::Dynamic(f) => text_node(move || f()).with_style(style).into_element(),
    }
}

/// Props for [`GroupToggle`].
#[runtime_core::props]
#[derive(IdealystSchema)]
struct GroupToggleProps {
    /// The group's collapsed state.
    #[prop(static)]
    pub collapsed: Signal<bool>,
    /// The group's name, for the toggle's accessible label.
    #[prop(static)]
    pub title: String,
}

impl Default for GroupToggleProps {
    fn default() -> Self {
        Self { collapsed: signal(false), title: String::new() }
    }
}

/// The band's collapse toggle: a chevron button announced as expanded or
/// collapsed. Rebuilt when the state flips — the accessibility state is
/// part of the built button.
#[component]
fn GroupToggle(props: &GroupToggleProps) -> Element {
    let collapsed = props.collapsed;
    // One copy of the name per branch: each branch is its own closure.
    let (expand, collapse) = (props.title.clone(), props.title.clone());
    ui! {
        if collapsed.get() {
            { toggle_button(collapsed, true, &expand) }
        } else {
            { toggle_button(collapsed, false, &collapse) }
        }
    }
}

/// The toggle for one state — see [`GroupToggle`].
pub(super) fn toggle_button(collapsed: Signal<bool>, is_collapsed: bool, title: &str) -> Element {
    let labels = crate::labels::ui_labels();
    let (mark, name, traits) = if is_collapsed {
        (COLLAPSED_MARK, (labels.expand_group)(title), AccessibilityTraits::COLLAPSED)
    } else {
        (EXPANDED_MARK, (labels.collapse_group)(title), AccessibilityTraits::EXPANDED)
    };
    let icon = ui! { Icon(data = mark, size = TOGGLE_ICON_PX, tone = Some(crate::tone::Neutral.into())) };
    runtime_core::pressable(vec![icon], move || collapsed.update(|c| !*c))
        .with_style(TableStyles::group_toggle().into_style_application())
        .a11y_role(Role::Button)
        .a11y_traits(traits)
        .a11y_label(name)
        .into_element()
}

/// The band row's group grip and hover-revealed grip glyph style: shown
/// while `revealed` holds, with no show/hide fade while `quiet` holds.
pub(super) fn grip_style(
    revealed: Option<Rc<dyn Fn() -> bool>>,
    quiet: Option<Rc<dyn Fn() -> bool>>,
) -> impl Fn() -> StyleApplication {
    move || {
        let app = TableStyles::grip().into_style_application();
        let app = match &revealed {
            Some(f) => app.with("shown", if f() { "on" } else { "off" }),
            None => app,
        };
        match &quiet {
            Some(q) if q() => app.with_inline_merged(StyleRules {
                opacity_transition: Some(Transition::new(0, Easing::Linear)),
                ..Default::default()
            }),
            _ => app,
        }
    }
}
