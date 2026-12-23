//! `Grid` — an N-column layout. Children flow left-to-right, top-to-
//! bottom, each column sharing the row width equally.
//!
//! ```ignore
//! ui! {
//!     Grid(columns = 3, gap = StackGap::Md) {
//!         Card { /* … */ }
//!         Card { /* … */ }
//!         Card { /* … */ }
//!         Card { /* … */ }  // wraps to row 2
//!     }
//! }
//! ```
//!
//! It's a real CSS grid: the container sets `display: grid` with
//! `columns` equal `1fr` tracks, and children flow into the tracks,
//! wrapping to implicit rows. Because children are placed by the layout
//! engine (not chunked into row-views at build time), a **reactive
//! list** works — a `for item in signal { … }` lowers to one
//! `Element::Each` that every backend splices as direct grid items, so
//! the rows land in successive cells instead of piling into one. A live
//! `columns` also re-resolves the tracks in place. This is a *layout*
//! grid (all children mount); for very large data sets that need
//! recycling, use `virtualized::grid`.

use runtime_core::{
    component, component_styles, DisplayKind, Element, IdealystSchema, IntoElement, Length, Reactive, LiveValue,
    StyleRules, TrackSize,
};

use crate::components::stack::StackGap;
use crate::theme::IdeaThemeRef;
// Named by `#[prop(example = …)]` values, which compile only in docs builds.
#[allow(unused_imports)]
use crate::{Card, CardPadding, Typography};
#[allow(unused_imports)]
use runtime_core::ui;

component_styles! {
    /// The styled sections of [`Grid`].
    pub Grid<IdeaThemeRef> {
        slot root {
            base(t) {
                display: DisplayKind::Grid,
                gap: t.spacing.md(),
            }
            variant gap {
                none(_t) { gap: Length::Px(0.0) }
                xs(t)    { gap: t.spacing.xs() }
                sm(t)    { gap: t.spacing.sm() }
                #[default]
                md(t)    { gap: t.spacing.md() }
                lg(t)    { gap: t.spacing.lg() }
                xl(t)    { gap: t.spacing.xl() }
            }
        }
    }
}

/// The `Stack` spacing scale converts into Grid's gap axis (same arm names).
impl From<StackGap> for GridGap {
    fn from(g: StackGap) -> Self {
        GridGap::define(g.key())
    }
}

impl From<StackGap> for Reactive<GridGap> {
    fn from(g: StackGap) -> Self {
        Reactive::Static(g.into())
    }
}

// Reactive-by-default: `#[props]` wraps `columns`/`gap` → `Reactive<…>`. Both
// route into the GridContainer style sink reading `.get()` live: `gap` picks the
// spacing variant, `columns` re-resolves the grid track list (a computed layer),
// so a live column count re-lays-out in place — no rebuild. `children` is the
// children category and stays bare.
#[runtime_core::props(styles = GridStyles)]
#[derive(IdealystSchema)]
pub struct GridProps {
    /// Number of columns (>= 1). Default 2.
    #[schema(constraint = ">= 1 (clamped)")]
    pub columns: u32,
    /// Gap between rows and between columns — Grid's own axis; a
    /// `StackGap` converts. Default Md.
    pub gap: GridGap,
    /// Cells, laid out left-to-right then wrapping to the next row.
    #[prop(example = ui! {
        Card(padding = CardPadding::Md) { Typography(content = "1") }
        Card(padding = CardPadding::Md) { Typography(content = "2") }
        Card(padding = CardPadding::Md) { Typography(content = "3") }
        Card(padding = CardPadding::Md) { Typography(content = "4") }
        Card(padding = CardPadding::Md) { Typography(content = "5") }
        Card(padding = CardPadding::Md) { Typography(content = "6") }
    })]
    pub children: Vec<Element>,
}

impl Default for GridProps {
    fn default() -> Self {
        Self {
            columns: Reactive::Static(2),
            gap: Reactive::Static(GridGap::default()),
            children: Vec::new(),
            styles: Default::default(),
        }
    }
}

/// Lays out `children` in `columns` equal-width columns, wrapping into
/// rows, with `gap` spacing between rows and columns.
#[component(children)]
pub fn Grid(props: GridProps) -> Element {
    // A single `display: grid` container. Children — static siblings AND a
    // reactive `for`'s spliced rows — are placed by the layout engine into the
    // track list, so nothing is chunked at build time. `gap` and `columns` both
    // read `.get()` INSIDE the style closure so either changing re-resolves the
    // grid in place (gap variant + the computed track list keyed by count).
    let cols = props.columns.clone();
    let tracks = |n: u32| StyleRules {
        display: Some(DisplayKind::Grid),
        // `minmax(0, 1fr)`, not bare `1fr`: an `fr` track's implied minimum
        // is the column's min-content, so a cell with unbreakable content
        // forces the whole grid wider than its container — the classic
        // CSS-grid horizontal-overflow footgun. A zero floor makes tracks
        // genuinely equal and lets content wrap/clip inside instead.
        grid_template_columns: Some(vec![
            TrackSize::Minmax(Box::new(TrackSize::Px(0.0)), Box::new(TrackSize::Fr(1.0)));
            n.max(1) as usize
        ]),
        ..Default::default()
    };
    // The track list is per-instance and unbounded, so it rides the INLINE
    // layer (out of the cache identity): the slot's base/gap arms ship as
    // build-time CSS and only the tracks are per-node.
    let style = GridStyles::root().set(props.gap.clone());
    let style = match cols.live() {
        LiveValue::Static(n) => style.inline(tracks(n)),
        live => style.inline_with(move || tracks(live.get())),
    };
    runtime_core::view(props.children)
        .with_style(style.overridden(props.styles.root.as_ref()))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::{view, StyleRules as RCStyleRules};

    fn leaf() -> Element {
        view(vec![]).into_element()
    }

    /// Resolve the grid container's (reactive) style to its `StyleRules`.
    /// `TStyle::resolve` evaluates the reactive-or-static style either way.
    fn container_rules(el: Element) -> std::rc::Rc<RCStyleRules> {
        match classify(el) {
            P::View { style, .. } => style.expect("Grid attaches a style").resolve(),
            _ => panic!("Grid renders a View"),
        }
    }

    // The Grid is a real CSS grid: `display: grid` with one `1fr` track per
    // column. This is what lets the layout engine place children into cells
    // (the previous build-time flex chunking couldn't, which broke reactive
    // lists — see the module docs).
    #[test]
    fn grid_is_a_css_grid_with_one_fr_track_per_column() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let grid = Grid(GridProps {
                columns: Reactive::Static(3),
                gap: Reactive::Static(GridGap::Md),
                children: vec![leaf(), leaf(), leaf(), leaf()],
                styles: Default::default(),
            });
            let rules = container_rules(grid);
            assert_eq!(rules.display, Some(DisplayKind::Grid), "container is display:grid");
            assert_eq!(
                rules.grid_template_columns.as_deref(),
                Some(
                    vec![
                        TrackSize::Minmax(
                            Box::new(TrackSize::Px(0.0)),
                            Box::new(TrackSize::Fr(1.0)),
                        );
                        3
                    ]
                    .as_slice()
                ),
                "3 columns → three equal 1fr tracks",
            );
    });
    }

    // Children pass through as DIRECT grid items — no per-cell wrapper views and
    // no row grouping. This is precisely why a reactive `for` (one Element::Each)
    // works: every backend splices its rows directly into this container, so
    // they become successive grid items instead of piling into a single wrapped
    // cell.
    #[test]
    fn children_are_direct_grid_items_not_wrapped() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let grid = Grid(GridProps {
                columns: Reactive::Static(2),
                gap: Reactive::Static(GridGap::Md),
                children: vec![leaf(), leaf(), leaf()],
                styles: Default::default(),
            });
            // 3 children in → 3 direct children out (no padding fillers, no row
            // views, no cell wrappers).
            assert_eq!(classify(grid).children().len(), 3, "children are the grid items themselves");
    });
    }

    // `columns` drives the track count directly.
    #[test]
    fn columns_prop_sets_track_count() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let grid = Grid(GridProps {
                columns: Reactive::Static(5),
                gap: Reactive::Static(GridGap::Sm),
                children: vec![leaf()],
                styles: Default::default(),
            });
            assert_eq!(
                container_rules(grid).grid_template_columns.as_ref().map(|t| t.len()),
                Some(5),
                "5 columns → five tracks",
            );

            // Clamps to at least one track.
            let zero = Grid(GridProps {
                columns: Reactive::Static(0),
                gap: Reactive::Static(GridGap::Sm),
                children: vec![],
                styles: Default::default(),
            });
            assert_eq!(
                container_rules(zero).grid_template_columns.as_ref().map(|t| t.len()),
                Some(1),
                "columns is clamped to >= 1",
            );
    });
    }
}
