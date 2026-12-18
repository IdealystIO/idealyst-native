//! Native (non-web) lowering tests for the table components. On native a
//! `TableRow` lowers to a marker of its cells (see the `table` SDK), so a
//! cell's wiring reads straight off the built tree without a backend.
//! Introspection goes through `test_support::classify`.

use super::*;
use std::cell::Cell;
use std::collections::BTreeSet;
use runtime_core::Cursor;
use crate::test_support::{classify, P};
use idea_theme::testing::with_test_world;

fn body_cell(text: &str) -> Element {
    TableCell(TableCellProps {
        text: Reactive::Static(Some(text.into())),
        ..Default::default()
    })
}

runtime_tls::thread_local! {
    /// Peeled row scopes, retained for the test's lifetime — a
    /// clickable row's marker arrives `Owned`-wrapped around the
    /// shared hover signal, and dropping the scope here would
    /// stale-handle the signal the cells' reactive styles read
    /// (same rationale as `test_support::classify`'s keepalive).
    static ROW_SCOPES: std::cell::RefCell<Vec<runtime_core::Owned>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn row_cells(mut row: Element) -> Vec<Element> {
    // Rows lower to the SDK's `TableRowPrim` marker item (the row
    // proxy work); its children are the cells.
    loop {
        match row {
            Element::Owned { element, owned, .. } => {
                ROW_SCOPES.with(|k| k.borrow_mut().push(owned));
                row = *element;
            }
            Element::Item { children, .. } => return children,
            _ => panic!("TableRow must lower to the SDK row marker item"),
        }
    }
}

/// With `on_row_click` set, every cell in the row becomes interactive:
/// it carries the tap handler (`on_touch`) and the shared hover handler
/// (`on_hover`), and its style is upgraded to a reactive source so the
/// whole-row hover highlight can re-apply. This is the whole feature —
/// if a refactor drops any of the three, the row stops being clickable
/// or stops highlighting. (The wiring goes through the table SDK's
/// `set_cell_style`/`set_cell_interaction` helpers — this test is what
/// fails if that seam regresses.)
/// Regression: a `--premint` build must not premint a table cell's
/// style.
///
/// A clickable row layers the pointer cursor + hover highlight over
/// each cell by re-deriving the cell's `StyleApplication` from the
/// built element. A preminted cell is an opaque class string with no
/// application behind it, so the derivation returns `None` and
/// `make_row_cell_interactive` silently skips the overlay — the row
/// stays clickable but loses its cursor and its highlight, with
/// nothing logged.
///
/// That shipped: `.into_style_application()` was written to keep cells
/// off the premint path, then `IntoStyleProp for StyleApplication`
/// gained a preminted fast path and preminted the application anyway.
/// Caught by a computed-style A/B of the catalog against a live build
/// (54 differing `cursor` properties across the table pages), not by a
/// test — which is why there are now two.
///
/// This half asserts the SEAM: the cell's style must be composable.
/// Under the default (non-premint) cfg it passes either way, so
/// `premint_must_not_reach_table_cell_styles` guards the actual
/// spelling.
#[test]
fn regression_premint_keeps_table_cells_on_the_live_engine() {
    with_test_world(|| {
        let cell = body_cell("x");
        assert!(
            table::map_cell_style(&cell, Rc::new(|app| app)),
            "a clickable row composes the pointer cursor + hover \
             highlight onto the cell's own style; a cell with no \
             application behind it is skipped silently"
        );
    });
}

/// The source-level half of the guard above.
///
/// Whether a style preminted is decided by a `--cfg` this test binary
/// is not built with, so no assertion on a value can observe the
/// regression here (same limitation `premint_only_surface.rs`
/// documents). What IS observable is the spelling: cells must hand
/// over an explicit `StyleProp::Sheet`, which no `IntoStyleProp` fast
/// path can reinterpret. A bare application can, and did.
#[test]
fn premint_must_not_reach_table_cell_styles() {
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/components/table/mod.rs"),
    )
    .expect("read table/mod.rs");
    // The application is built explicitly per role (so the `pinned`
    // axis can select on it)…
    for slot in ["head_cell", "body_cell"] {
        let needle = format!("let app = TableStyles::{slot}()");
        assert!(
            src.contains(&needle),
            "the {slot} cell application must be derived explicitly \
             before hand-off"
        );
    }
    // …and handed over as an explicit `StyleProp::Sheet` — a bare
    // application premints, and the clickable-row overlay is then
    // dropped without a word.
    assert!(
        src.contains("bound.with_style(StyleProp::Sheet(Box::new(app))).into_element()"),
        "cell styles must be handed over as an explicit `StyleProp::Sheet`"
    );
}

/// The clickable-row overlay must PREMINT: it selects the cell
/// sheet's `interactive`/`row_hovered` AXES, whose every arm has
/// build-time CSS, instead of layering runtime overrides — the
/// override spelling disqualified every clickable cell from
/// preminting (one of the last two `--premint-only` blockers on the
/// docs corpus). Fails against the override form: an overridden
/// application's `preminted_class_list()` is `None` by construction.
/// The live engine must resolve the same arms to the same rules the
/// overrides produced (pointer cursor; themed hover background).
#[test]
fn regression_clickable_row_overlay_premints_via_axes() {
    with_test_world(|| {
        let row = TableRow(TableRowProps {
            children: vec![body_cell("x")],
            on_row_click: Some(Rc::new(|| {})),
            ..Default::default()
        });
        let mut cells = row_cells(row);
        let style = match classify(cells.remove(0)) {
            P::View { style, .. } => style.expect("clickable cell keeps a style"),
            _ => panic!("native cell must classify as a View"),
        };
        // Evaluate the reactive style at its resting state (not hovered).
        let app = style.application();
        assert!(
            app.preminted_class_list().is_some(),
            "the axis-selected cell application must premint (overrides would return None)"
        );
        let resting = runtime_core::resolve_style(&app);
        assert_eq!(
            resting.cursor,
            Some(Cursor::Pointer),
            "interactive arm carries the pointer cursor"
        );
        // Resting STATES a background — transparent — rather than
        // saying nothing. That inversion is the fix for a stuck
        // highlight: an arm that sets no background produces a
        // re-resolve with no background in it, and a re-resolve that
        // mentions no background cannot undo one an earlier resolve
        // already applied to the view. The tint went on at press and
        // stayed on after release, on every backend that applies a
        // style by merging rather than replacing.
        //
        // Transparent, not a surface token: a body cell has no
        // background of its own, so this is the resting appearance
        // it always had — now spelled instead of implied.
        assert_eq!(
            resting.background.as_ref().map(|c| c.resolve().0),
            Some("transparent".to_string()),
            "resting (row_hovered=off) states a transparent background, so a \
             later resolve has something to overwrite the tint with"
        );

        // The hovered arm resolves to the themed row highlight.
        let hovered_app = TableStyles::body_cell()
            .into_style_application()
            .with("interactive", "on")
            .with("row_hovered", "on");
        assert!(hovered_app.preminted_class_list().is_some());
        let hovered = runtime_core::resolve_style(&hovered_app);
        // Asserted against the palette, not a literal: a restated hex
        // fallback can drift from the palette. Deriving the expectation
        // from `light_theme()` means the two can't disagree.
        let surface_alt = crate::light_theme().colors.surface_alt.value().0.to_ascii_lowercase();
        assert_eq!(
            hovered.background.as_ref().map(|b| b.resolve().0.to_ascii_lowercase()),
            Some(surface_alt),
            "row_hovered arm resolves the themed surface-alt highlight"
        );
    });
}

/// The header band reads its OWN token, not `color-surface-alt`, so
/// "retint table headers" doesn't drag every other `surface_alt`
/// consumer (cards, field wells, row hover) along. Asserting the
/// token NAME is the load-bearing half: a literal — or a
/// `color-surface-alt` reference — is exactly what an app-level
/// `color-table-header` override could never reach.
#[test]
fn head_cell_background_reads_the_table_header_token() {
    with_test_world(|| {
        let app = TableStyles::head_cell().into_style_application();
        let rules = runtime_core::resolve_style(&app);
        let bg = rules.background.as_ref().expect("head cells paint a background");
        assert_eq!(
            bg.name(),
            Some("color-table-header"),
            "the head-cell band must resolve through its own token"
        );

        // …and its default value is the `surface_alt` tint the band
        // had before the token existed, so adding the token is not
        // a visual change. Derived from the palette, never restated
        // as a literal (see `regression_clickable_row_premints…`).
        let colors = &crate::light_theme().colors;
        assert_eq!(
            colors.table_header.value().0.to_ascii_lowercase(),
            colors.surface_alt.value().0.to_ascii_lowercase(),
            "color-table-header ships as the surface-alt tint"
        );
        assert_eq!(
            bg.resolve().0.to_ascii_lowercase(),
            colors.table_header.value().0.to_ascii_lowercase(),
        );
    });
}

/// A cell styled REACTIVELY takes the row's hover the same as any
/// other. The app-side shape: an author who needs a width on a cell
/// (idea-ui's `TableCell` has none) drops to the SDK cell and hands it
/// a style CLOSURE, because the width has to move while a resize
/// handle is being dragged. A read-then-replace wiring that only sees a
/// static `StyleProp::Sheet` leaves every such column un-tinted in a
/// row whose other cells light up, with nothing logged. Composing means
/// the cell keeps its width and takes the axes.
#[test]
fn regression_reactive_cell_style_still_takes_the_row_hover() {
    with_test_world(|| {
        let width_pinned = table::table_cell(table::TableCellProps {
            header: false,
            children: Vec::new(),
            ..Default::default()
        })
        .with_style(|| {
            TableStyles::body_cell().into_style_application().with_overrides(StyleRules {
                width: Some(runtime_core::Tokenized::Literal(
                    runtime_core::Length::Px(240.0),
                )),
                ..Default::default()
            })
        })
        .into_element();

        let row = TableRow(TableRowProps {
            children: vec![width_pinned],
            on_row_click: Some(Rc::new(|| {})),
            ..Default::default()
        });
        let mut cells = row_cells(row);
        let style = match classify(cells.remove(0)) {
            P::View { style, .. } => style.expect("the cell keeps a style"),
            _ => panic!("native cell must classify as a View"),
        };
        let rules = runtime_core::resolve_style(&style.application());
        assert_eq!(
            rules.cursor,
            Some(Cursor::Pointer),
            "the interactive arm reaches a reactively-styled cell"
        );
        assert_eq!(
            rules.width,
            Some(runtime_core::Tokenized::Literal(runtime_core::Length::Px(240.0))),
            "and the cell's own width override survives the composition"
        );
    });
}

#[test]
fn clickable_row_makes_every_cell_interactive() {
    with_test_world(|| {
        let row = TableRow(TableRowProps {
            children: vec![body_cell("a"), body_cell("b")],
            on_row_click: Some(Rc::new(|| {})),
            ..Default::default()
        });
        let cells = row_cells(row);
        assert_eq!(cells.len(), 2, "both cells survive post-processing");
        for cell in cells {
            match classify(cell) {
                P::View {
                    on_hover,
                    on_touch,
                    style,
                    ..
                } => {
                    assert!(on_touch, "clickable cell carries a tap handler");
                    assert!(
                        on_hover,
                        "clickable cell reports hover into the shared row flag"
                    );
                    assert!(
                        style.expect("clickable cell keeps a style").is_reactive(),
                        "cell style is reactive so the row-hover highlight re-applies"
                    );
                }
                _ => panic!("native cell must classify as a View"),
            }
        }
    });
}

/// A pinned cell selects the sheet's `pinned` AXIS: `position:
/// Sticky` plus the matching zero inset, an opaque background
/// (content slides beneath a frozen column), and a preminting
/// application (the axis arms carry build-time CSS — a frozen
/// column must not knock the cell off the premint path). This is
/// the whole frozen-column feature at the component layer; the pin
/// itself is the sticky substrate's job.
#[test]
fn pinned_cell_selects_sticky_axis_and_premints() {
    with_test_world(|| {
        let left = TableCell(TableCellProps {
            text: Reactive::Static(Some("x".into())),
            pinned: Some(ColumnPin::Left),
            ..Default::default()
        });
        let app = match classify(left) {
            P::View { style, .. } => style
                .expect("pinned cell keeps an introspectable application")
                .application(),
            _ => panic!("native cell must classify as a View"),
        };
        assert!(
            app.preminted_class_list().is_some(),
            "the pinned axis must premint (build-time CSS arms)"
        );
        let rules = runtime_core::resolve_style(&app);
        assert_eq!(
            rules.position,
            Some(runtime_core::Position::Sticky),
            "pinned arm carries position: Sticky"
        );
        assert!(
            matches!(
                rules.left.as_ref().map(|t| t.resolve()),
                Some(runtime_core::Length::Px(v)) if v == 0.0
            ),
            "left-pinned arm pins at left: 0"
        );
        assert!(rules.right.is_none(), "left pin must not also set right");
        // `is_some()` is NOT enough, and that gap shipped: when
        // `row_hovered`'s resting arm began stating `transparent` it
        // won the merge (axes resolve in alphabetical axis order and
        // `"pinned" < "row_hovered"`), the resolve stayed `Some(...)`,
        // this assertion stayed green — and frozen columns went
        // see-through on a live device. Assert the VALUE.
        let bg = rules
            .background
            .as_ref()
            .map(|t| format!("{t:?}"))
            .expect("pinned body cell must state a background");
        assert!(
            !bg.contains("transparent"),
            "pinned body cell must be OPAQUE — content slides beneath a \
             frozen column — but resolved to `{bg}`"
        );

        let right = TableCell(TableCellProps {
            text: Reactive::Static(Some("x".into())),
            pinned: Some(ColumnPin::Right),
            ..Default::default()
        });
        let right_app = match classify(right) {
            P::View { style, .. } => style.expect("application").application(),
            _ => panic!("native cell must classify as a View"),
        };
        let rules = runtime_core::resolve_style(&right_app);
        assert_eq!(rules.position, Some(runtime_core::Position::Sticky));
        assert!(
            matches!(
                rules.right.as_ref().map(|t| t.resolve()),
                Some(runtime_core::Length::Px(v)) if v == 0.0
            ),
            "right-pinned arm pins at right: 0"
        );
        assert!(rules.left.is_none(), "right pin must not also set left");
    });
}

/// Regression: a plain `Table` — no `scroll_x`, no slot — rendered
/// square corners on web, because its sheet landed on the
/// collapsed-border `<table>`, where browsers ignore the radius (the
/// SDK wraps it; `table`'s
/// `regression_styled_plain_table_rounds_on_a_surface_not_the_collapsed_table`
/// pins that placement). The plain table's surface must carry the
/// radius AND the clip, or the header band paints square over the
/// corners the radius rounds.
#[test]
fn regression_plain_table_surface_rounds_and_clips() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![TableRow(TableRowProps {
                children: vec![body_cell("a")],
                ..Default::default()
            })],
            ..Default::default()
        });
        let vp = match peel_owned_keepalive(t) {
            Element::Item { data, .. } => data
                .downcast_ref::<runtime_vocabulary::prims::PrimCell<
                    runtime_vocabulary::prims::ViewPrim,
                >>()
                .expect("plain table root is the styled surface view")
                .take(),
            _ => panic!("plain table must lower to the surface view"),
        };
        let app = match vp.style.expect("surface carries the themed Table sheet") {
            runtime_vocabulary::StyleProp::Sheet(app) => *app,
            _ => panic!("Table sheet is a static application"),
        };
        let rules = runtime_core::resolve_style(&app);
        assert!(rules.border_top_left_radius.is_some(), "surface is rounded");
        assert_eq!(
            rules.overflow,
            Some(runtime_core::Overflow::Hidden),
            "plain table's surface must clip its cells to the rounded frame"
        );
    });
}

/// `Table(scroll_x = true)` lowers to the themed SURFACE wrapping
/// the SDK's horizontal scroller — the surface (border/radius/
/// background + overflow clip) must sit OUTSIDE the scroller so it
/// stays put while the columns scroll ("the card border scrolls
/// away and clips" regression), and without the scroller there is
/// nothing for a pinned column to pin against.
#[test]
fn scroll_x_table_lowers_to_surface_around_horizontal_scroller() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![TableRow(TableRowProps {
                children: vec![body_cell("a")],
                ..Default::default()
            })],
            scroll_x: true,
            ..Default::default()
        });
        let el = peel_owned_keepalive(t);
        // Root: the surface view carrying the themed Table sheet,
        // which must clip (rounded corners over scrolling columns).
        let mut surface_children = match el {
            Element::Item { data, children, .. } => {
                let vp = data
                    .downcast_ref::<runtime_vocabulary::prims::PrimCell<
                        runtime_vocabulary::prims::ViewPrim,
                    >>()
                    .expect("scroll_x root is the styled surface view")
                    .take();
                let style = vp.style.expect("surface carries the themed Table sheet");
                let app = match style {
                    runtime_vocabulary::StyleProp::Sheet(app) => *app,
                    _ => panic!("Table sheet is a static application"),
                };
                let rules = runtime_core::resolve_style(&app);
                assert_eq!(
                    rules.overflow,
                    Some(runtime_core::Overflow::Hidden),
                    "surface must clip the scrolling columns to its rounded frame"
                );
                assert!(rules.border_top_width.is_some(), "surface carries the border");
                children
            }
            _ => panic!("scroll_x table must lower to the surface view"),
        };
        // The scroller sits in the viewport holder that watches its edges
        // for the frozen columns' `pin_edge`.
        let holder = match peel_owned_keepalive(surface_children.pop().expect("surface wraps the scroller")) {
            Element::Item { mut children, .. } => children.pop().expect("the holder wraps the scroller"),
            _ => panic!("surface must wrap the scroller's holder"),
        };
        match peel_owned_keepalive(holder) {
            Element::Item { data, .. } => {
                assert!(
                    data.downcast_ref::<runtime_vocabulary::prims::PrimCell<
                        runtime_vocabulary::prims::ScrollViewPrim,
                    >>()
                    .is_some_and(|c| c.take().axis == runtime_core::ScrollAxis::Horizontal),
                    "surface must wrap a HORIZONTAL scroll_view"
                );
            }
            _ => panic!("surface must wrap the scroll_view item"),
        }
    });
}

/// Peel `Owned` wrappers, retaining the scopes (reactive styles
/// inside read signals those scopes own).
fn peel_owned_keepalive(mut el: Element) -> Element {
    loop {
        match el {
            Element::Owned { element, owned, .. } => {
                ROW_SCOPES.with(|k| k.borrow_mut().push(owned));
                el = *element;
            }
            other => return other,
        }
    }
}

/// A plain row (no `on_row_click`) leaves its cells untouched: no
/// handlers, and the static themed style is preserved. Guards against
/// accidentally making every table row interactive / reactive.
#[test]
fn static_row_leaves_cells_passive() {
    with_test_world(|| {
        let row = TableRow(TableRowProps {
            children: vec![body_cell("a")],
            on_row_click: None,
            ..Default::default()
        });
        let mut cells = row_cells(row);
        match classify(cells.remove(0)) {
            P::View {
                on_hover,
                on_touch,
                style,
                ..
            } => {
                assert!(!on_touch, "passive cell has no tap handler");
                assert!(!on_hover, "passive cell has no hover handler");
                assert!(
                    !style.expect("passive cell keeps its themed style").is_reactive(),
                    "passive cell keeps its static themed style (no per-node Effect)"
                );
            }
            _ => panic!("native cell must classify as a View"),
        }
    });
}

// =========================================================================
// CrewForge 10-09 table gaps — one regression per gap.
// =========================================================================

/// The cell's own node: a cell that sizes its column (`width`,
/// `min_width`, `max_width`, `flex`) arrives in the SDK's
/// `CellMarker`, which `table` unwraps; a test looking at one cell
/// outside a table looks through it (scopes kept alive).
fn cell_node(cell: Element) -> Element {
    match peel_owned_keepalive(cell) {
        Element::Item { data, mut children, .. }
            if data.downcast_ref::<runtime_vocabulary::prims::PrimCell<table::CellMarker>>().is_some() =>
        {
            children.pop().expect("a cell marker wraps the cell")
        }
        other => other,
    }
}

fn cell_app(cell: Element) -> runtime_core::StyleApplication {
    match classify(cell_node(cell)) {
        P::View { style, .. } => style.expect("cell keeps a style").application(),
        _ => panic!("native cell must classify as a View"),
    }
}

fn rules_of_ref(cell: &Element) -> Rc<StyleRules> {
    runtime_core::resolve_style(&table::cell_application(cell).expect("a styled cell"))
}

fn rules_of(cell: Element) -> Rc<StyleRules> {
    runtime_core::resolve_style(&cell_app(cell))
}

fn bg_token(rules: &StyleRules) -> Option<String> {
    rules.background.as_ref().and_then(|b| b.name().map(str::to_string))
}

/// The text node a `text = Some(..)` cell renders, classified.
fn cell_text_rules(cell: Element) -> Rc<StyleRules> {
    let children = match classify(cell_node(cell)) {
        P::View { children, .. } => children,
        _ => panic!("native cell must classify as a View"),
    };
    match classify(children.into_iter().next().expect("cell has its text")) {
        P::Text { style, .. } => {
            runtime_core::resolve_style(&style.expect("text is styled").application())
        }
        _ => panic!("cell content must be its text node"),
    }
}

fn px_of(t: &Option<Tokenized<Length>>) -> Option<f32> {
    match t.as_ref().map(|t| t.resolve()) {
        Some(Length::Px(v)) => Some(v),
        _ => None,
    }
}

/// Gap #1: `TableCell` had no width or alignment, so CrewForge rebuilt
/// every sized column a layer below idea-ui and copied the themed
/// sheets by hand. A sized cell must carry the EXACT-column pair
/// (`width` + `max-width`: `width` alone is a floor in a browser's auto
/// table), a floor, and the alignment on the cell AND its text.
#[test]
fn regression_cell_width_floor_and_alignment() {
    with_test_world(|| {
        let make = || {
            TableCell(TableCellProps {
                text: Reactive::Static(Some("12.5".into())),
                width: Reactive::Static(Some(120.0)),
                min_width: Reactive::Static(Some(80.0)),
                align: CellAlign::Right,
                ..Default::default()
            })
        };
        let rules = rules_of(make());
        assert_eq!(px_of(&rules.width), Some(120.0));
        assert_eq!(px_of(&rules.max_width), Some(120.0), "exact column needs max-width too");
        assert_eq!(px_of(&rules.min_width), Some(80.0));
        assert_eq!(rules.text_align, Some(runtime_core::TextAlign::Right));
        assert_eq!(
            cell_text_rules(make()).text_align,
            Some(runtime_core::TextAlign::Right),
            "the text node (what native reads) aligns too"
        );
        // A cell with no geometry keeps the pure axis selection — it
        // still premints.
        let plain = cell_app(body_cell("x"));
        assert!(plain.preminted_class_list().is_some());
    });
}

/// Gap #1, resize half: a LIVE width re-styles the cell in place (the
/// column follows a drag) rather than being snapshotted at build.
#[test]
fn reactive_cell_width_follows_its_signal() {
    with_test_world(|| {
        let w = signal(Some(100.0_f32));
        let cell = TableCell(TableCellProps {
            width: Reactive::Dynamic(Rc::new(move || w.get())),
            ..Default::default()
        });
        let style = match classify(cell_node(cell)) {
            P::View { style, .. } => style.expect("styled"),
            _ => panic!("view"),
        };
        assert!(style.is_reactive(), "a live width is a reactive style");
        let at = |s: &crate::test_support::TStyle| {
            px_of(&runtime_core::resolve_style(&s.application()).width)
        };
        assert_eq!(at(&style), Some(100.0));
        w.set(Some(240.0));
        idea_theme::testing::commit();
        assert_eq!(at(&style), Some(240.0));
    });
}

/// Truncation (gap #1's "ends in …"): `max_lines: 1` on the cell —
/// what truncates on web, where the text is an inline span — and on
/// the text node, what truncates on native.
#[test]
fn truncate_limits_cell_and_text_to_one_line() {
    with_test_world(|| {
        let make = || {
            TableCell(TableCellProps {
                text: Reactive::Static(Some("A long crew member name".into())),
                width: Reactive::Static(Some(120.0)),
                truncate: true,
                ..Default::default()
            })
        };
        assert_eq!(rules_of(make()).max_lines, Some(1));
        assert_eq!(cell_text_rules(make()).max_lines, Some(1));
        assert_eq!(rules_of(body_cell("x")).max_lines, None, "off by default");
    });
}

/// The native grid a `Table` lowers to, and its cells.
fn grid_cells(t: Element) -> Vec<Element> {
    let outer = match peel_owned_keepalive(t) {
        Element::Item { children, .. } => children,
        _ => panic!("table lowers to its outer view"),
    };
    match peel_owned_keepalive(outer.into_iter().next().expect("outer wraps the grid")) {
        Element::Item { children, .. } => children,
        _ => panic!("grid view"),
    }
}

/// Gap #2: no colspan, so a "Nobody yet" message got column 1's width
/// and wrapped inside it. `ColSpan::Rest` must cover every column.
#[test]
fn regression_rest_span_covers_the_row() {
    with_test_world(|| {
        let head = TableRow(TableRowProps {
            children: (0..4).map(|_| body_cell("h")).collect(),
            ..Default::default()
        });
        let blank = TableRow(TableRowProps {
            children: vec![TableCell(TableCellProps {
                text: Reactive::Static(Some("Nobody yet".into())),
                span: ColSpan::Rest,
                ..Default::default()
            })],
            ..Default::default()
        });
        let cells = grid_cells(Table(TableProps {
            children: vec![head, blank],
            ..Default::default()
        }));
        assert_eq!(cells.len(), 5);
        let rules = rules_of(cells.into_iter().nth(4).unwrap());
        assert_eq!(
            rules.grid_column,
            Some(runtime_core::GridPlacement::Lines(1, 5)),
            "the blank message spans all four columns"
        );
    });
}

fn tone_row(tone: RowTone, clickable: bool, pinned: Option<ColumnPin>) -> Vec<Element> {
    row_cells(TableRow(TableRowProps {
        children: vec![TableCell(TableCellProps {
            text: Reactive::Static(Some("x".into())),
            pinned,
            ..Default::default()
        })],
        tone: Reactive::Static(tone),
        on_row_click: clickable.then(|| Rc::new(|| {}) as Rc<dyn Fn()>),
        ..Default::default()
    }))
}

/// Gap #3: tinting a row by overriding each cell's background beat the
/// hover axis, so a warning row stopped responding to the pointer, and
/// it was not preminted. A tone must be an axis that premints, keeps
/// the hover (as a deeper shade of its own tint), and stays opaque on
/// a frozen column.
#[test]
fn regression_row_tone_composes_with_hover_and_pin() {
    with_test_world(|| {
        // Static tone on a plain row: a static, preminted selection.
        let app = cell_app(tone_row(RowTone::Warning, false, None).remove(0));
        assert!(app.preminted_class_list().is_some(), "a row tone premints");
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&app)).as_deref(),
            Some("color-table-row-warning")
        );

        // Clickable + toned: resting shows the tone, hovered the tone's
        // hover shade — the hover is not lost.
        let resting = cell_app(tone_row(RowTone::Danger, true, None).remove(0));
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&resting)).as_deref(),
            Some("color-table-row-danger")
        );
        let hovered = resting.clone().with("row_hovered", "on");
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&hovered)).as_deref(),
            Some("color-table-row-danger-hover"),
            "a toned row still answers the pointer"
        );

        // Frozen + toned: the tone, not the pinned surface — and the
        // tone tokens are opaque in both themes.
        let pinned = cell_app(tone_row(RowTone::Highlight, true, Some(ColumnPin::Left)).remove(0));
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&pinned)).as_deref(),
            Some("color-table-row-highlight")
        );
        for theme in [crate::light_theme(), crate::dark_theme()] {
            let c = &theme.colors;
            for tok in [
                &c.table_row_highlight, &c.table_row_highlight_hover,
                &c.table_row_warning, &c.table_row_warning_hover,
                &c.table_row_danger, &c.table_row_danger_hover,
            ] {
                let v = tok.value().0.to_ascii_lowercase();
                assert!(
                    v.starts_with('#') && v.len() == 7,
                    "row tone tokens must be opaque hex (a frozen column covers \
                     content with them), got {v}"
                );
            }
        }
    });
}

/// CrewForge (want_801c68f9): an app-defined row tone did not paint a
/// frozen cell. A plain table's frozen cell takes its opaque `surface`
/// from the `(variant: plain, pinned, row_hovered: off)` compound, and
/// the documented `body_cell().arm(MY_TONE, …)` loses to every compound,
/// so the row's middle cells tinted and its frozen cells stayed white.
/// `TableRestyle::row_tone` states the tone as compounds, as the
/// built-in tones do: frozen cells tint, and the hover still answers.
#[test]
fn regression_app_row_tone_paints_frozen_cells_and_keeps_the_hover() {
    const LINE_BAND: TableTone = TableTone::define("line_band");
    with_test_world(|| {
        runtime_core::component_styles::__reset::<TableStyles>();
        idea_theme::theme::install_idea_theme(crate::light_theme());
        TableStyles::restyle(|s| {
            s.row_tone(
                LINE_BAND,
                |t| StyleRules { background: Some(t.intent.info.soft_bg()), ..Default::default() },
                |t| StyleRules { background: Some(t.color.surface_alt()), ..Default::default() },
            );
        });
        let bg = |pin: Option<ColumnPin>, hovered: &str| {
            let app = cell_app(tone_row(LINE_BAND, true, pin).remove(0))
                .with("variant", "plain")
                .with("row_hovered", hovered);
            bg_token(&runtime_core::resolve_style(&app))
        };
        for pin in [None, Some(ColumnPin::Left), Some(ColumnPin::Right)] {
            assert_eq!(bg(pin, "off").as_deref(), Some("intent-info-soft-bg"), "resting tone, pin {pin:?}");
            assert_eq!(bg(pin, "on").as_deref(), Some("color-surface-alt"), "hovered tone, pin {pin:?}");
        }
        runtime_core::component_styles::__reset::<TableStyles>();
    });
}

/// Gap #3, live half: a reactive tone re-tints the row in place.
#[test]
fn reactive_row_tone_retints_in_place() {
    with_test_world(|| {
        let tone = signal(RowTone::None);
        let cells = row_cells(TableRow(TableRowProps {
            children: vec![body_cell("x")],
            tone: Reactive::Dynamic(Rc::new(move || tone.get())),
            ..Default::default()
        }));
        let style = match classify(cells.into_iter().next().unwrap()) {
            P::View { style, .. } => style.expect("styled"),
            _ => panic!("view"),
        };
        let bg = |s: &crate::test_support::TStyle| {
            bg_token(&runtime_core::resolve_style(&s.application()))
        };
        assert_ne!(bg(&style).as_deref(), Some("color-table-row-warning"));
        tone.set(RowTone::Warning);
        idea_theme::testing::commit();
        assert_eq!(bg(&style).as_deref(), Some("color-table-row-warning"));
    });
}

/// Gap #4: no footer row — a totals row read as data. `TableFooter`
/// lowers to the SDK's footer section and tints its cells with the
/// header band, frozen ones included.
#[test]
fn regression_footer_row_is_a_section_with_the_band_tint() {
    with_test_world(|| {
        let footer = TableFooter(TableFooterProps {
            children: vec![TableRow(TableRowProps {
                children: vec![
                    TableCell(TableCellProps {
                        text: Reactive::Static(Some("Totals".into())),
                        pinned: Some(ColumnPin::Left),
                        ..Default::default()
                    }),
                    body_cell("38.5"),
                ],
                ..Default::default()
            })],
        });
        let rows = match peel_owned_keepalive(footer) {
            Element::Item { data, children, .. } => {
                assert!(
                    data.downcast_ref::<runtime_vocabulary::prims::PrimCell<table::TableFootPrim>>()
                        .is_some(),
                    "TableFooter lowers to the SDK footer section"
                );
                children
            }
            _ => panic!("footer section item"),
        };
        for cell in row_cells(rows.into_iter().next().unwrap()) {
            assert_eq!(bg_token(&rules_of(cell)).as_deref(), Some("color-table-header"));
        }
    });
}

/// Gap #5: content that must not scroll sideways with the columns had
/// to sit outside the table's frame. The slots land inside the clipped
/// surface, either side of the scroller, with the cells' padding.
#[test]
fn regression_frame_slots_sit_inside_the_surface() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![TableRow(TableRowProps {
                children: vec![body_cell("a")],
                ..Default::default()
            })],
            scroll_x: true,
            header_slot: Some(runtime_core::text("Holiday").into_element()),
            footer_slot: Some(runtime_core::text("Add entry").into_element()),
            ..Default::default()
        });
        let (style, kids) = match peel_owned_keepalive(t) {
            Element::Item { data, children, .. } => (
                data.downcast_ref::<runtime_vocabulary::prims::PrimCell<
                    runtime_vocabulary::prims::ViewPrim,
                >>()
                .expect("surface view")
                .take()
                .style,
                children,
            ),
            _ => panic!("surface"),
        };
        let surface = match style {
            Some(StyleProp::Sheet(app)) => runtime_core::resolve_style(&app),
            _ => panic!("themed surface sheet"),
        };
        assert_eq!(surface.overflow, Some(runtime_core::Overflow::Hidden), "surface clips");
        assert_eq!(kids.len(), 3, "header slot, scroller, footer slot");
        let mut kids = kids.into_iter();
        let header = rules_of(kids.next().unwrap());
        assert!(header.border_bottom_width.is_some(), "header slot draws its divider");
        assert!(header.padding_left.is_some(), "slot content gets the cells' padding");
    });
}

/// Gap #6: two pinned columns both stuck at `left: 0` and overlapped.
/// `pin_offset` insets the second; the first keeps the preminted zero.
#[test]
fn regression_second_pinned_column_insets_by_its_offset() {
    with_test_world(|| {
        let second = rules_of(TableCell(TableCellProps {
            pinned: Some(ColumnPin::Left),
            pin_offset: Some(48.0),
            ..Default::default()
        }));
        assert_eq!(second.position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&second.left), Some(48.0));
        let right = rules_of(TableCell(TableCellProps {
            pinned: Some(ColumnPin::Right),
            pin_offset: Some(30.0),
            ..Default::default()
        }));
        assert_eq!(px_of(&right.right), Some(30.0));
        assert!(right.left.is_none());
        let first = cell_app(TableCell(TableCellProps {
            pinned: Some(ColumnPin::Left),
            ..Default::default()
        }));
        assert!(first.preminted_class_list().is_some(), "offset 0 stays preminted");
    });
}

/// Gap #7: no ref on `TableRow`. `bind_to` routes to the SDK's row
/// proxy slot — the `<tr>` on web, the row backdrop on native.
#[test]
fn regression_row_bind_to_fills_the_row_proxy() {
    with_test_world(|| {
        let r: Ref<ViewHandle> = Ref::new();
        let mut row = TableRow(TableRowProps {
            children: vec![body_cell("x")],
            bind_to: Some(r),
            ..Default::default()
        });
        loop {
            match row {
                Element::Owned { element, owned, .. } => {
                    ROW_SCOPES.with(|k| k.borrow_mut().push(owned));
                    row = *element;
                }
                Element::Item { data, .. } => {
                    let prim = data
                        .downcast_ref::<runtime_vocabulary::prims::PrimCell<table::TableRowPrim>>()
                        .expect("row marker")
                        .take();
                    assert!(prim.ref_fill.is_some(), "bind_to sets the row proxy slot");
                    break;
                }
                _ => panic!("row marker item"),
            }
        }
    });
}

/// Gap #8: row padding was fixed at `spacing.md`. `density` reaches
/// every cell — head and body — as a static (preminted) selection.
#[test]
fn regression_table_density_reaches_every_cell() {
    with_test_world(|| {
        let spacing = &crate::light_theme().spacing;
        for (density, expect) in [
            (TableDensity::Compact, spacing.sm),
            (TableDensity::Standard, spacing.md),
            (TableDensity::Comfortable, spacing.lg),
        ] {
            let head = TableRow(TableRowProps {
                children: vec![TableCell(TableCellProps {
                    header: true,
                    text: Reactive::Static(Some("h".into())),
                    ..Default::default()
                })],
                ..Default::default()
            });
            let body = TableRow(TableRowProps {
                children: vec![body_cell("b")],
                ..Default::default()
            });
            let cells = grid_cells(Table(TableProps {
                children: vec![head, body],
                density,
                ..Default::default()
            }));
            for cell in cells {
                let app = cell_app(cell);
                assert!(app.preminted_class_list().is_some(), "density premints");
                let rules = runtime_core::resolve_style(&app);
                let pad = px_of(&rules.padding_top);
                assert_eq!(pad, Some(expect), "{density:?}");
            }
        }
    });
}

/// The cells of a table that may be WRAPPED (scroll-x / frame slots):
/// the surface view holds [header slot?, content, footer slot?], and a
/// scroll-x content is a horizontal scroller around the plain table (after
/// the viewport probe, when the table's bands listen for its width).
fn any_grid_cells(t: Element, wrapped: bool, header_slot: bool, scroll_x: bool) -> Vec<Element> {
    if !wrapped {
        return grid_cells(t);
    }
    let surface = match peel_owned_keepalive(t) {
        Element::Item { children, .. } => children,
        _ => panic!("a wrapped table lowers to its surface view"),
    };
    let content = surface.into_iter().nth(header_slot as usize).expect("surface holds the rows");
    if !scroll_x {
        return grid_cells(content);
    }
    // A `scroll_x` table watches its scroller's edges (the frozen columns'
    // `pin_edge`), so the scroller sits in its viewport holder.
    fn scroller_cells(el: Element) -> Vec<Element> {
        use runtime_vocabulary::prims::{PrimCell, ScrollViewPrim};
        match peel_owned_keepalive(el) {
            Element::Item { data, children, .. } => match data.downcast_ref::<PrimCell<ScrollViewPrim>>() {
                Some(_) => grid_cells(children.into_iter().last().expect("the scroller wraps the table")),
                None => scroller_cells(children.into_iter().next().expect("the holder wraps the scroller")),
            },
            _ => panic!("scroll-x content is the scroller"),
        }
    }
    scroller_cells(content)
}

/// Each rendered cell's bottom-divider width, in render order.
fn dividers(cells: Vec<Element>) -> Vec<Option<f32>> {
    cells
        .into_iter()
        .map(|cell| {
            let app = cell_app(cell);
            assert!(app.preminted_class_list().is_some(), "the divider selection premints");
            runtime_core::resolve_style(&app).border_bottom_width.as_ref().map(|w| w.resolve())
        })
        .collect()
}

fn row_of(cells: Vec<Element>) -> Element {
    TableRow(TableRowProps { children: cells, ..Default::default() })
}

fn head_cell(text: &str) -> Element {
    TableCell(TableCellProps {
        header: true,
        text: Reactive::Static(Some(text.into())),
        ..Default::default()
    })
}

/// REGRESSION (idea-ui 4.0.0): the bottom edge of every table was a
/// double line. Every cell drew its row divider — the last row's
/// included — and the frame drew its own 1px border right under it.
/// The row rendered last must drop its divider; every other row keeps
/// one.
#[test]
fn regression_table_bottom_edge_is_not_a_double_line() {
    with_test_world(|| {
        for scroll_x in [false, true] {
            let t = Table(TableProps {
                children: vec![
                    row_of(vec![head_cell("Name"), head_cell("Hours")]),
                    row_of(vec![body_cell("Ana"), body_cell("8")]),
                    row_of(vec![body_cell("Bo"), body_cell("6")]),
                ],
                scroll_x,
                ..Default::default()
            });
            assert_eq!(
                dividers(any_grid_cells(t, scroll_x, false, scroll_x)),
                vec![Some(1.0), Some(1.0), Some(1.0), Some(1.0), Some(0.0), Some(0.0)],
                "scroll_x = {scroll_x}: only the last row drops its divider"
            );
        }
    });
}

/// A footer renders after the body rows wherever it is written, so
/// ITS last row is the one against the frame — a totals foot doubled
/// the same way. Written first here to prove the choice follows render
/// order, not source order.
#[test]
fn regression_table_footer_is_the_last_row_wherever_written() {
    with_test_world(|| {
        let foot = TableFooter(TableFooterProps {
            children: vec![row_of(vec![body_cell("Total"), body_cell("14")])],
        });
        let t = Table(TableProps {
            children: vec![
                foot,
                row_of(vec![head_cell("Name"), head_cell("Hours")]),
                row_of(vec![body_cell("Ana"), body_cell("8")]),
            ],
            ..Default::default()
        });
        assert_eq!(
            dividers(grid_cells(t)),
            vec![Some(1.0), Some(1.0), Some(1.0), Some(1.0), Some(0.0), Some(0.0)],
            "the body's last row keeps its divider above the foot"
        );
    });
}

/// With a footer slot below the rows, the last row's divider IS the
/// line between rows and slot — the frame's border is under the slot —
/// so it stays.
#[test]
fn table_footer_slot_keeps_the_last_row_divider() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![head_cell("Name")]), row_of(vec![body_cell("Ana")])],
            footer_slot: Some(runtime_core::text("Add entry".to_string()).into_element()),
            ..Default::default()
        });
        assert_eq!(dividers(any_grid_cells(t, true, false, false)), vec![Some(1.0), Some(1.0)]);
    });
}

/// A table that is only its header row: the header cells are the last
/// row, so they carry the axis too.
#[test]
fn header_only_table_drops_the_header_divider() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![head_cell("Name"), head_cell("Hours")])],
            ..Default::default()
        });
        assert_eq!(dividers(grid_cells(t)), vec![Some(0.0), Some(0.0)]);
    });
}

/// The cells of a `Plain` + `scroll_x` table: the surface holds the
/// viewport holder the edge watch measures, around the scroller.
fn plain_scroll_cells(t: Element) -> Vec<Element> {
    let surface = match peel_owned_keepalive(t) {
        Element::Item { children, .. } => children,
        _ => panic!("a scroll-x table lowers to its surface view"),
    };
    let holder = match peel_owned_keepalive(surface.into_iter().next().expect("surface holds the rows")) {
        Element::Item { children, .. } => children,
        _ => panic!("a watched scroller sits in its viewport holder"),
    };
    match peel_owned_keepalive(holder.into_iter().next().expect("the holder wraps the scroller")) {
        Element::Item { children, .. } => {
            grid_cells(children.into_iter().last().expect("the scroller wraps the table"))
        }
        _ => panic!("the holder's child is the scroller"),
    }
}

fn pinned_head(text: &str, pin: ColumnPin) -> Element {
    TableCell(TableCellProps {
        header: true,
        text: Reactive::Static(Some(text.into())),
        pinned: Some(pin),
        ..Default::default()
    })
}

fn pinned_body(text: &str, pin: ColumnPin) -> Element {
    TableCell(TableCellProps {
        text: Reactive::Static(Some(text.into())),
        pinned: Some(pin),
        ..Default::default()
    })
}

fn is_transparent(c: &Option<Tokenized<runtime_core::Color>>) -> bool {
    c.as_ref().is_some_and(|c| c.resolve().0 == "transparent")
}

/// `Plain` drops the card: no frame, no radius, no fill of its own —
/// and `Framed` (the default) keeps every one of them.
#[test]
fn plain_table_surface_has_no_frame() {
    with_test_world(|| {
        let plain = runtime_core::resolve_style(
            &TableStyles::frame().into_style_application().with("variant", "plain"),
        );
        for w in [
            &plain.border_top_width,
            &plain.border_right_width,
            &plain.border_bottom_width,
            &plain.border_left_width,
        ] {
            assert_eq!(w.as_ref().map(|w| w.resolve()), Some(0.0), "plain draws no frame");
        }
        assert!(is_transparent(&plain.background), "plain paints no fill of its own");

        let framed = runtime_core::resolve_style(&TableStyles::frame().into_style_application());
        assert_eq!(framed.border_top_width.as_ref().map(|w| w.resolve()), Some(1.0));
        assert_eq!(bg_token(&framed).as_deref(), Some("color-table-surface"), "framed: the table's own fill");
    });
}

/// A plain table has no header band, but a FROZEN head cell must stay
/// opaque — the columns slide beneath it — so it paints the surface.
/// Every cell of the table takes the selection, as a static one.
#[test]
fn plain_table_drops_the_header_band_but_frozen_heads_stay_opaque() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![
                row_of(vec![pinned_head("Name", ColumnPin::Left), head_cell("Hours")]),
                row_of(vec![pinned_body("Ana", ColumnPin::Left), body_cell("8")]),
            ],
            variant: TableVariant::Plain,
            ..Default::default()
        });
        let mut cells = grid_cells(t).into_iter();
        let frozen_head = cell_app(cells.next().unwrap());
        let head = cell_app(cells.next().unwrap());
        assert!(head.preminted_class_list().is_some(), "the frame selection premints");
        assert!(
            is_transparent(&runtime_core::resolve_style(&head).background),
            "a plain head cell has no band"
        );
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&frozen_head)).as_deref(),
            Some("color-surface"),
            "a frozen plain head cell is opaque"
        );
    });
}

/// CrewForge (want_58b4a2a5): the pinned header row of a `Plain`
/// `scroll_y` table was transparent — `(variant: plain, row_hovered:
/// off)` cleared the band and nothing restated a fill for the pinned
/// row, so header text overprinted whatever passed behind it. The
/// pinned header paints the surface; an unpinned plain header stays
/// transparent, and a hovered (sortable) one keeps its hover tint.
#[test]
fn regression_plain_pinned_header_is_opaque() {
    with_test_world(|| {
        let head = |sticky: &'static str, hovered: &'static str| {
            runtime_core::resolve_style(
                &TableStyles::head_cell()
                    .into_style_application()
                    .with("variant", "plain")
                    .with("sticky_header", sticky)
                    .with("row_hovered", hovered),
            )
        };
        assert_eq!(bg_token(&head("on", "off")).as_deref(), Some("color-surface"), "pinned: opaque");
        assert!(is_transparent(&head("off", "off").background), "unpinned plain head has no band");
        assert_eq!(bg_token(&head("on", "on")).as_deref(), Some("color-surface-alt"), "hover still tints");
    });
}

/// The whole feature at the component layer: in a plain scroll-x
/// table, ONLY the frozen cells go reactive, and they start with their
/// inner edge hidden (nothing is measured as scrolled beneath them
/// yet). Every other cell stays a static, preminted selection — a
/// scroll must not re-style the table.
#[test]
fn plain_scroll_table_watches_only_the_frozen_cells() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![
                row_of(vec![
                    pinned_head("Name", ColumnPin::Left),
                    head_cell("Hours"),
                    pinned_head("", ColumnPin::Right),
                ]),
                row_of(vec![
                    pinned_body("Ana", ColumnPin::Left),
                    body_cell("8"),
                    pinned_body("…", ColumnPin::Right),
                ]),
            ],
            variant: TableVariant::Plain,
            scroll_x: true,
            ..Default::default()
        });
        for (i, cell) in plain_scroll_cells(t).into_iter().enumerate() {
            let style = match classify(cell_node(cell)) {
                P::View { style, .. } => style.expect("cell keeps a style"),
                _ => panic!("native cell must classify as a View"),
            };
            let rules = runtime_core::resolve_style(&style.application());
            match i % 3 {
                0 => {
                    assert!(style.is_reactive(), "cell {i}: a left-frozen cell follows the scroll");
                    assert_eq!(rules.border_right_width.as_ref().map(|w| w.resolve()), Some(1.0));
                    assert!(
                        is_transparent(&rules.border_right_color),
                        "cell {i}: the edge is hidden while nothing is behind it"
                    );
                }
                2 => {
                    assert!(style.is_reactive(), "cell {i}: a right-frozen cell follows the scroll");
                    assert!(is_transparent(&rules.border_left_color), "cell {i}");
                }
                _ => assert!(
                    !style.is_reactive() && style.application().preminted_class_list().is_some(),
                    "cell {i}: an unfrozen cell stays static"
                ),
            }
        }
    });
}

/// The edge follows the scroll: hidden at rest, shown once columns
/// are behind THAT edge, for the side the cell is frozen to only.
#[test]
fn pin_edge_shows_only_the_edge_with_content_behind_it() {
    with_test_world(|| {
        let edges = signal(table::ScrollEdges::default());
        let left = TableStyles::body_cell().into_style_application().with("pinned", "left");
        let right = TableStyles::body_cell().into_style_application().with("pinned", "right");
        let colours = || {
            let l = runtime_core::resolve_style(&pin_edge(left.clone(), edges));
            let r = runtime_core::resolve_style(&pin_edge(right.clone(), edges));
            (is_transparent(&l.border_right_color), is_transparent(&r.border_left_color))
        };
        assert_eq!(colours(), (true, true), "at rest with nothing behind: both hidden");
        edges.set(table::ScrollEdges { left: false, right: true });
        idea_theme::testing::commit();
        assert_eq!(colours(), (true, false), "columns run off the right: the right edge shows");
        edges.set(table::ScrollEdges { left: true, right: false });
        idea_theme::testing::commit();
        assert_eq!(colours(), (false, true), "scrolled to the end: the left edge shows");

        let shown = pin_edge(left.clone(), edges);
        assert!(shown.preminted_class_list().is_some(), "both arms premint");
        let unpinned = TableStyles::body_cell().into_style_application();
        assert!(
            !pin_edge(unpinned, edges).variants.0.contains_key("pin_edge"),
            "an unfrozen cell is returned untouched"
        );
    });
}

/// #3646 (CrewForge): a framed `scroll_x` table's frozen columns drew
/// their inner-edge hairline at rest — a card with a frozen Heading
/// column and a ⋯ column showed two vertical lines though it could not
/// scroll — because only a `Plain` table watched its scroller. Both
/// variants now hide the edge until columns scroll beneath it.
#[test]
fn regression_3646_a_framed_tables_frozen_edges_hide_until_columns_scroll_beneath() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![
                pinned_body("Ana", ColumnPin::Left),
                body_cell("8"),
                pinned_body("…", ColumnPin::Right),
            ])],
            scroll_x: true,
            ..Default::default()
        });
        let cells = any_grid_cells(t, true, false, true);
        let styles: Vec<_> = cells
            .into_iter()
            .map(|cell| match classify(cell_node(cell)) {
                P::View { style, .. } => style.expect("cell keeps a style"),
                _ => panic!("native cell must classify as a View"),
            })
            .collect();
        let rules: Vec<_> = styles.iter().map(|s| runtime_core::resolve_style(&s.application())).collect();
        assert!(styles[0].is_reactive() && styles[2].is_reactive(), "the frozen cells follow the scroll");
        assert_eq!(rules[0].border_right_width.as_ref().map(|w| w.resolve()), Some(1.0), "the edge keeps its width");
        assert!(is_transparent(&rules[0].border_right_color), "the left edge hides at rest");
        assert!(is_transparent(&rules[2].border_left_color), "the right edge hides until there is more to the right");
        assert!(!styles[1].is_reactive(), "an unfrozen cell stays static");
    });
}

/// A table without `scroll_x` has nothing to scroll beneath its frozen
/// columns: it watches nothing and its frozen cells stay static.
#[test]
fn a_frozen_column_without_scroll_x_stays_static() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![pinned_body("Ana", ColumnPin::Left), body_cell("8")])],
            ..Default::default()
        });
        let frozen = grid_cells(t).into_iter().next().unwrap();
        assert!(cell_app(frozen).preminted_class_list().is_some(), "a frozen cell stays a static selection");
    });
}

// =========================================================================
// Scroll-y (pinned header) and edge inset.
// =========================================================================

/// The surface and scroller of a scrolling table: (surface rules,
/// scroller axis, rendered cells).
fn scrolling_parts(t: Element) -> (Rc<StyleRules>, runtime_core::ScrollAxis, Vec<Element>) {
    let (surface, axis, head, body) = split_parts(t);
    (surface, axis, head.into_iter().chain(body).collect())
}

/// Whether a grid child is a table cell — not a split head's zero-height
/// sizer cell, whose sheet selects no axes (every themed cell selects
/// some).
fn is_table_cell(el: &Element) -> bool {
    table::cell_application(el).is_some_and(|app| !app.variants.0.is_empty())
}

/// The parts of a scrolling table: (surface rules, the rows' scroller
/// axis, the head strip's cells, the body's cells). A table with a header
/// and `scroll_y` splits — surface > frame > [head strip > content >
/// grid, body scroller > [probe, content > grid]]; any other scrolling
/// table is surface > scroller > content > grid, with no head strip.
fn split_parts(
    t: Element,
) -> (Rc<StyleRules>, runtime_core::ScrollAxis, Vec<Element>, Vec<Element>) {
    use runtime_vocabulary::prims::{PrimCell, ScrollViewPrim, ViewPrim};
    fn scroller(el: Element) -> (runtime_core::ScrollAxis, Vec<Element>) {
        match peel_owned_keepalive(el) {
            Element::Item { data, children, .. } => match data.downcast_ref::<PrimCell<ScrollViewPrim>>() {
                Some(sv) => (sv.take().axis, children),
                // A watched scroller sits in its viewport holder.
                None => scroller(children.into_iter().next().expect("the holder wraps the scroller")),
            },
            _ => panic!("expected a scroller"),
        }
    }
    let cells = |content: Element| grid_cells(content).into_iter().filter(is_table_cell).collect::<Vec<_>>();
    let (surface_rules, mut kids) = match peel_owned_keepalive(t) {
        Element::Item { data, children, .. } => {
            let vp = data.downcast_ref::<PrimCell<ViewPrim>>().expect("surface view").take();
            (surface_rules_of(vp.style), children)
        }
        _ => panic!("a scrolling table lowers to its surface view"),
    };
    let content = kids.pop().expect("surface wraps the rows");
    let content = peel_owned_keepalive(content);
    let is_scroller = matches!(&content, Element::Item { data, .. }
        if data.downcast_ref::<PrimCell<ScrollViewPrim>>().is_some());
    let is_holder = matches!(&content, Element::Item { children, .. }
        if children.len() == 1);
    if is_scroller || is_holder {
        let (axis, mut inner) = scroller(content);
        return (surface_rules, axis, Vec::new(), cells(inner.pop().expect("the scroller wraps the table")));
    }
    let mut frame = match content {
        Element::Item { children, .. } => children,
        _ => panic!("the frame view"),
    };
    let body = frame.pop().expect("frame: the body scroller");
    let strip = frame.pop().expect("frame: the head strip");
    let (strip_axis, mut strip_kids) = scroller(strip);
    assert_eq!(strip_axis, runtime_core::ScrollAxis::Horizontal, "the head strip scrolls sideways only");
    let head = cells(strip_kids.pop().expect("the strip wraps the head content"));
    let (axis, mut body_kids) = scroller(body);
    let body = cells(body_kids.pop().expect("the body scroller wraps the table"));
    (surface_rules, axis, head, body)
}

fn surface_rules_of(style: Option<runtime_vocabulary::StyleProp>) -> Rc<StyleRules> {
    match style.expect("surface carries the Table sheet") {
        runtime_vocabulary::StyleProp::Sheet(app) => runtime_core::resolve_style(&app),
        _ => panic!("the Table sheet is a static application"),
    }
}

fn z_of(rules: &StyleRules) -> Option<i32> {
    rules.z_index
}

/// CrewForge: a header row could not stay put while the rows scroll.
/// `scroll_y` marks the leading head row as the pinned header (top pin,
/// laid out in the head strip above the rows), and with `scroll_x` the
/// corner (a frozen head cell) pins on both axes, stacked above the
/// header row, which is stacked above the frozen body column. Body cells
/// take no top pin.
#[test]
fn regression_scroll_y_pins_the_header_row_and_stacks_the_corner_on_top() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![
                row_of(vec![pinned_head("Name", ColumnPin::Left), head_cell("Hours")]),
                row_of(vec![pinned_body("Ana", ColumnPin::Left), body_cell("8")]),
            ],
            scroll_x: true,
            scroll_y: true,
            ..Default::default()
        });
        let (_, axis, cells) = scrolling_parts(t);
        assert_eq!(axis, runtime_core::ScrollAxis::Both, "one two-axis scroller");
        let rules: Vec<_> = cells
            .into_iter()
            .map(|c| {
                let app = cell_app(c);
                assert!(app.preminted_class_list().is_some(), "the header pin premints");
                runtime_core::resolve_style(&app)
            })
            .collect();
        let (corner, head, frozen, body) = (&rules[0], &rules[1], &rules[2], &rules[3]);

        assert_eq!(corner.position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&corner.top), Some(0.0), "the corner pins to the top");
        assert_eq!(px_of(&corner.left), Some(0.0), "…and to the left");
        assert_eq!(head.position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&head.top), Some(0.0), "the header pins to the top");
        assert!(head.left.is_none(), "an unfrozen header cell scrolls sideways");
        assert!(frozen.top.is_none(), "a body cell never pins to the top");
        assert_eq!(px_of(&frozen.left), Some(0.0), "the frozen column keeps pinning left");
        assert_eq!(body.position, None, "a plain body cell stays in flow");

        let z = |r: &StyleRules| r.stacking_z();
        assert!(z(frozen) < z(head), "rows slide under the header row");
        assert!(z(head) < z(corner), "the header row slides under the corner");
        assert!(z(body) < z(frozen), "body cells slide under the frozen column");
        // A row lifted by a reorder drag rides above other rows' frozen
        // cells and still slides under the header row.
        let lifted = runtime_core::resolve_style(
            &TableStyles::body_cell().into_style_application().with("drag", "lifted"),
        );
        let lifted_frozen = runtime_core::resolve_style(
            &TableStyles::body_cell().into_style_application().with("drag", "lifted").with("pinned", "left"),
        );
        assert!(z(frozen) < z(&lifted), "a lifted row rides above frozen cells");
        assert!(z(&lifted) < z(&lifted_frozen), "its own frozen cell stays above its scrolling ones");
        assert!(z(&lifted_frozen) < z(head), "and the lifted row slides under the header");
        assert_eq!(z_of(corner), Some(5));
    });
}

/// CrewForge (want_9f817d95): a `scroll_y` table's vertical scrollbar
/// ran beside the pinned header, down the table's full height — the
/// header row was a sticky row inside the rows' scroller. The leading
/// head rows now lay out in the head strip above the rows' scroller: the
/// body scroller holds the body cells only, and the strip holds the head
/// cells (still marked as the pinned header row, so a plain table's
/// header stays opaque). With `scroll_x` the rows' scroller is two-axis.
#[test]
fn regression_scroll_y_header_sits_above_the_rows_scroller() {
    with_test_world(|| {
        for (scroll_x, axis) in [(false, runtime_core::ScrollAxis::Vertical), (true, runtime_core::ScrollAxis::Both)] {
            let t = Table(TableProps {
                children: vec![
                    row_of(vec![head_cell("Name"), head_cell("Hours")]),
                    row_of(vec![body_cell("Ana"), body_cell("8")]),
                    row_of(vec![body_cell("Ben"), body_cell("6")]),
                ],
                scroll_x,
                scroll_y: true,
                variant: TableVariant::Plain,
                ..Default::default()
            });
            let (_, body_axis, head, body) = split_parts(t);
            assert_eq!(body_axis, axis, "the rows' scroller (scroll_x: {scroll_x})");
            assert_eq!(head.len(), 2, "the header row sits in the head strip");
            assert_eq!(body.len(), 4, "the body scroller holds the body rows only");
            for c in head {
                let r = rules_of(c);
                assert_eq!(bg_token(&r).as_deref(), Some("color-surface"), "a plain header is opaque");
            }
        }
    });
}

/// Without `scroll_y` nothing pins to the top — the header scrolls
/// with the page, as before — and a scroll-y table without `scroll_x`
/// owns a vertical scroller.
#[test]
fn header_pins_only_in_a_scroll_y_table() {
    with_test_world(|| {
        let still = Table(TableProps {
            children: vec![row_of(vec![head_cell("Name")]), row_of(vec![body_cell("Ana")])],
            ..Default::default()
        });
        let head = rules_of(grid_cells(still).into_iter().next().unwrap());
        assert!(head.top.is_none() && head.position.is_none(), "{head:?}");

        let t = Table(TableProps {
            children: vec![row_of(vec![head_cell("Name")]), row_of(vec![body_cell("Ana")])],
            scroll_y: true,
            ..Default::default()
        });
        let (_, axis, cells) = scrolling_parts(t);
        assert_eq!(axis, runtime_core::ScrollAxis::Vertical);
        let head = rules_of(cells.into_iter().next().unwrap());
        assert_eq!(px_of(&head.top), Some(0.0));
    });
}

/// CrewForge: a header row whose cells carry a REACTIVE head style
/// (a resizable column's width follows a live drag) never pinned —
/// head-row detection read only static sheets, so the row did not
/// count as a header and `scroll_y` left it scrolling with the body.
#[test]
fn regression_scroll_y_pins_a_header_row_with_dynamic_cell_styles() {
    use runtime_vocabulary::style_attach::StyleProp;
    with_test_world(|| {
        let width = runtime_core::signal(120.0_f32);
        let dynamic_head = table::table_cell(Default::default())
            .with_style(StyleProp::SheetDynamic(Box::new(move || {
                let _ = width.get();
                TableStyles::head_cell().into_style_application().with("sticky_header", "off")
            })))
            .into_element();
        let t = Table(TableProps {
            children: vec![row_of(vec![dynamic_head]), row_of(vec![body_cell("Ana")])],
            scroll_y: true,
            ..Default::default()
        });
        let (_, _, cells) = scrolling_parts(t);
        let head = rules_of(cells.into_iter().next().unwrap());
        assert_eq!(head.position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&head.top), Some(0.0), "the dynamic header row pins to the top");
    });
}

/// Only the LEADING head rows pin: a row of head cells after the body
/// (a totals row built from head cells) scrolls with the rows.
#[test]
fn only_the_leading_head_rows_pin() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![
                row_of(vec![head_cell("Name")]),
                row_of(vec![head_cell("Group")]),
                row_of(vec![body_cell("Ana")]),
                row_of(vec![head_cell("Total")]),
            ],
            scroll_y: true,
            ..Default::default()
        });
        let (_, _, cells) = scrolling_parts(t);
        let tops: Vec<_> = cells.into_iter().map(|c| px_of(&rules_of(c).top)).collect();
        assert_eq!(tops, vec![Some(0.0), Some(0.0), None, None]);
    });
}

/// `scroll_y` makes the surface take its parent's height (grow, and
/// shrink below its rows) and `max_height` caps it; `max_height`
/// without `scroll_y` does nothing.
#[test]
fn scroll_y_surface_fills_and_max_height_caps_it() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![body_cell("Ana")])],
            scroll_y: true,
            max_height: Some(320.0),
            ..Default::default()
        });
        let (surface, _, _) = scrolling_parts(t);
        assert_eq!(surface.flex_grow.as_ref().map(|g| g.resolve()), Some(1.0));
        assert_eq!(px_of(&surface.min_height), Some(0.0), "may shrink below its rows");
        assert_eq!(px_of(&surface.max_height), Some(320.0));

        let unscrolled = Table(TableProps {
            children: vec![row_of(vec![body_cell("Ana")])],
            max_height: Some(320.0),
            footer_slot: Some(runtime_core::text("x".to_string()).into_element()),
            ..Default::default()
        });
        let surface = match peel_owned_keepalive(unscrolled) {
            Element::Item { data, .. } => data
                .downcast_ref::<runtime_vocabulary::prims::PrimCell<runtime_vocabulary::prims::ViewPrim>>()
                .unwrap()
                .take(),
            _ => panic!("surface"),
        };
        let rules = surface_rules_of(surface.style);
        assert!(rules.max_height.is_none(), "max_height is a scroll-y setting");
        assert!(rules.flex_grow.is_none());
    });
}

/// CrewForge: cell padding was fixed, so the row dividers could not run
/// the full width while the text kept a page margin. `inset_x` pads
/// the outer side of each row's FIRST and LAST cell only — the cells
/// between keep the base padding — and a single-cell row takes both.
#[test]
fn regression_inset_x_pads_only_the_edge_cells() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![
                row_of(vec![head_cell("A"), head_cell("B"), head_cell("C")]),
                row_of(vec![body_cell("1"), body_cell("2"), body_cell("3")]),
                row_of(vec![TableCell(TableCellProps {
                    span: ColSpan::Rest,
                    text: Reactive::Static(Some("Nobody yet".into())),
                    ..Default::default()
                })]),
            ],
            inset_x: Reactive::Static(TableInset::Xl),
            ..Default::default()
        });
        let lg = px_of(&rules_of(body_cell("x")).padding_left).expect("base cell padding");
        let mut pads = Vec::new();
        // (No premint assertion here: the spanning row switches the grid
        // to explicit placement, which rides an override on every cell.)
        for c in grid_cells(t) {
            let app = cell_app(c);
            let r = runtime_core::resolve_style(&app);
            pads.push((px_of(&r.padding_left).unwrap(), px_of(&r.padding_right).unwrap()));
        }
        let xl = pads[0].0;
        assert!(xl > lg, "the xl inset is wider than the base padding ({xl} vs {lg})");
        assert_eq!(
            pads,
            vec![(xl, lg), (lg, lg), (lg, xl), (xl, lg), (lg, lg), (lg, xl), (xl, xl)],
            "first cell: left inset; last cell: right inset; middle: neither"
        );
    });
}

/// An exact inset rides an override on the edge cells (and the frame
/// slots take the same inset on both sides, so slot content lines up
/// with the first column's text).
#[test]
fn inset_x_px_is_exact_and_reaches_the_slots() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![body_cell("1"), body_cell("2")])],
            inset_x: Reactive::Static(TableInset::Px(28.0)),
            header_slot: Some(runtime_core::text("note".to_string()).into_element()),
            ..Default::default()
        });
        let mut surface = match peel_owned_keepalive(t) {
            Element::Item { children, .. } => children,
            _ => panic!("surface"),
        };
        let holder = surface.pop().expect("grid holder");
        let slot = surface.pop().expect("header slot");
        let cells = grid_cells(holder);
        let r0 = rules_of(cells.into_iter().next().unwrap());
        assert_eq!(px_of(&r0.padding_left), Some(28.0));
        let slot_rules = match classify(slot) {
            P::View { style, .. } => runtime_core::resolve_style(&style.unwrap().application()),
            _ => panic!("slot is a view"),
        };
        assert_eq!(px_of(&slot_rules.padding_left), Some(28.0));
        assert_eq!(px_of(&slot_rules.padding_right), Some(28.0));
    });
}

/// One-sided inset: `inset_left` pads only the first cell of each row
/// (and the slots' leading edge); `inset_right` only the last; a side
/// left at `None` follows `inset_x`.
#[test]
fn inset_left_and_right_pad_one_edge_each() {
    with_test_world(|| {
        let pads = |left: TableInset, right: TableInset, x: TableInset| {
            let t = Table(TableProps {
                children: vec![row_of(vec![body_cell("1"), body_cell("2"), body_cell("3")])],
                inset_x: Reactive::Static(x),
                inset_left: Reactive::Static(left),
                inset_right: Reactive::Static(right),
                ..Default::default()
            });
            grid_cells(t)
                .into_iter()
                .map(|c| {
                    let r = rules_of(c);
                    (px_of(&r.padding_left).unwrap(), px_of(&r.padding_right).unwrap())
                })
                .collect::<Vec<_>>()
        };
        let lg = px_of(&rules_of(body_cell("x")).padding_left).expect("base cell padding");
        assert_eq!(
            pads(TableInset::Px(28.0), TableInset::None, TableInset::None),
            vec![(28.0, lg), (lg, lg), (lg, lg)],
            "inset_left alone pads the leading edge only"
        );
        assert_eq!(
            pads(TableInset::None, TableInset::Px(12.0), TableInset::Px(28.0)),
            vec![(28.0, lg), (lg, lg), (lg, 12.0)],
            "a side's own inset overrides inset_x there; the other side follows inset_x"
        );
    });
}

/// The compact padding of an icon column (`CellPadding::Icon`), px.
fn icon_pad() -> f32 {
    px_of(
        &runtime_core::resolve_style(
            &TableStyles::body_cell().into_style_application().with("cell_padding", "icon"),
        )
        .padding_right,
    )
    .expect("the icon padding")
}

/// CrewForge: `inset_x` re-added the page gutter to the right of the
/// frozen actions column, squeezing its icon button out of the fixed
/// width (they dropped `inset_x`). An author's icon column at the edge
/// (the actions column) keeps its compact padding; the added selection
/// column at the leading edge takes the inset but grows by it, so its
/// box keeps the same room.
#[test]
fn regression_edge_inset_never_squeezes_an_icon_column() {
    with_test_world(|| {
        let selection = runtime_core::signal(BTreeSet::<RowId>::new());
        let t = Table(TableProps {
            columns: vec![TableColumn::new("name"), TableColumn::actions("menu")],
            selection: Some(selection),
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("")]),
                id_row("a", &["Ana", "…"], true, true),
            ],
            inset_x: Reactive::Static(TableInset::Px(28.0)),
            ..Default::default()
        });
        let icon = icon_pad();
        for (i, c) in grid_cells(t).into_iter().enumerate() {
            let r = rules_of(c);
            let (l, rt) = (px_of(&r.padding_left).unwrap(), px_of(&r.padding_right).unwrap());
            match i % 3 {
                0 => {
                    let w = px_of(&r.width).unwrap();
                    assert_eq!(w - l - rt, SELECT_COLUMN_WIDTH_PX - 2.0 * icon, "the box keeps its room");
                }
                1 => assert_ne!(l, 28.0, "the name column is not an edge any more"),
                _ => assert_eq!((l, rt), (icon, icon), "the actions column keeps its padding"),
            }
        }
    });
}

/// CrewForge (want_2cd1b106): the selection and grip columns the table
/// adds sat left of the page gutter — the edge inset skipped them and
/// their tracks were fixed, so no prop could move them. The leading added
/// column now takes the inset like any first cell, its track grows by
/// what the inset adds over its compact padding, and everything measured
/// past it — the next added column's pin, the author's frozen columns,
/// the grid track — moves with it.
#[test]
fn regression_leading_added_column_takes_the_edge_inset() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let t = Table(TableProps {
            scroll_x: true,
            columns: vec![TableColumn::new("name").width(160.0).pinned(ColumnPin::Left), TableColumn::new("x")],
            selection: Some(signal(BTreeSet::new())),
            on_reorder: Some(Rc::new(|_, _| {})),
            inset_x: Reactive::Static(TableInset::Px(28.0)),
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("X")]),
                id_row("a", &["Ana", "1"], true, true),
            ],
            ..Default::default()
        });
        let grow = 28.0 - icon_pad();
        let cells: Vec<_> =
            any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect();
        assert_eq!(cells.len(), 8, "grip + select + 2 columns, two rows");
        let r: Vec<_> = cells.into_iter().map(|c| runtime_core::resolve_style(&cell_app(c))).collect();
        for row in [0, 4] {
            assert_eq!(px_of(&r[row].padding_left), Some(28.0), "the grip starts at the gutter");
            assert_eq!(px_of(&r[row].width), Some(GRIP_COLUMN_WIDTH_PX + grow));
            assert_eq!(px_of(&r[row + 1].padding_left), Some(icon_pad()), "the selection is not an edge");
            assert_eq!(px_of(&r[row + 1].left), Some(GRIP_COLUMN_WIDTH_PX + grow));
            assert_eq!(px_of(&r[row + 1].width), Some(SELECT_COLUMN_WIDTH_PX));
            assert_eq!(
                px_of(&r[row + 2].left),
                Some(GRIP_COLUMN_WIDTH_PX + SELECT_COLUMN_WIDTH_PX + grow),
                "the author's frozen column clears both"
            );
        }
    });
}

/// A live inset (a page margin stepping with the breakpoint) re-sizes the
/// leading added column in place, and moves the frozen columns and the
/// band's pin past it — no rebuild.
#[test]
fn live_inset_resizes_the_leading_added_column() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let inset = signal(TableInset::Px(16.0));
        let g = TableGroup(TableGroupProps {
            children: vec![id_row("a", &["Ana", "Lead"], true, true)],
            title: Reactive::Static("Operations".into()),
            ..Default::default()
        });
        let t = Table(TableProps {
            scroll_x: true,
            selection: Some(signal(BTreeSet::new())),
            inset_x: Reactive::Dynamic(Rc::new(move || inset.get())),
            columns: vec![TableColumn::new("name").width(160.0).pinned(ColumnPin::Left), TableColumn::new("role")],
            children: vec![row_of(vec![head_cell("Name"), head_cell("Role")]), g],
            ..Default::default()
        });
        let cells: Vec<_> = any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect();
        let style_of = |c: Element| match classify(cell_node(c)) {
            P::View { style, .. } => style.expect("styled"),
            _ => panic!("view"),
        };
        // header: select, name, role; band: select, band cell.
        let mut cells = cells.into_iter();
        let select = style_of(cells.next().unwrap());
        let name = style_of(cells.next().unwrap());
        let band_cell = cells.nth(2).expect("the band's cell");
        let band_bar = match classify(cell_content(band_cell).into_iter().next().unwrap()) {
            P::View { children, .. } => match classify(children.into_iter().next().unwrap()) {
                P::View { style, .. } => style.expect("styled"),
                _ => panic!("band bar"),
            },
            _ => panic!("the band content is a row"),
        };
        let icon = icon_pad();
        let check = |inset_px: f32| {
            let grow = inset_px - icon;
            let s = select.resolve();
            assert_eq!(px_of(&s.padding_left), Some(inset_px));
            assert_eq!(px_of(&s.width), Some(SELECT_COLUMN_WIDTH_PX + grow));
            assert_eq!(px_of(&name.resolve().left), Some(SELECT_COLUMN_WIDTH_PX + grow));
            assert_eq!(px_of(&band_bar.resolve().left), Some(SELECT_COLUMN_WIDTH_PX + grow));
        };
        check(16.0);
        inset.set(TableInset::Px(28.0));
        idea_theme::testing::commit();
        check(28.0);
        inset.set(TableInset::Xl);
        idea_theme::testing::commit();
        check(crate::light_theme().spacing.xl);
    });
}

/// A token inset is an axis selection, so the edge cells stay
/// preminted (build-time CSS per arm).
#[test]
fn token_inset_keeps_edge_cells_preminted() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![row_of(vec![head_cell("A"), head_cell("B")]), row_of(vec![body_cell("1"), body_cell("2")])],
            inset_x: Reactive::Static(TableInset::Xxl),
            ..Default::default()
        });
        for c in grid_cells(t) {
            assert!(cell_app(c).preminted_class_list().is_some());
        }
    });
}

// =========================================================================
// The column model, the added columns (selection, grip), the empty
// state, live inset, sort headers and cell tones.
// =========================================================================

fn text_of(cell: &str) -> Element {
    body_cell(cell)
}

/// A row with an id (and optional settings), of plain body cells.
fn id_row(id: &str, cells: &[&str], selectable: bool, draggable: bool) -> Element {
    TableRow(TableRowProps {
        children: cells.iter().map(|c| text_of(c)).collect(),
        id: Some(RowId::from(id)),
        selectable,
        draggable,
        ..Default::default()
    })
}

/// The raw view payload of a built element (Owned-peeled, through a
/// `CellMarker`) — for reading a handler `classify` collapses to a bool.
fn view_prim(el: Element) -> runtime_vocabulary::prims::ViewPrim {
    use runtime_vocabulary::prims::{PrimCell, ViewPrim};
    match cell_node(el) {
        Element::Item { data, .. } => data
            .downcast_ref::<PrimCell<ViewPrim>>()
            .expect("a view payload")
            .take(),
        _ => panic!("expected a view item"),
    }
}

/// Every pressable's click under `el`, depth first.
fn pressables(el: Element) -> Vec<Rc<dyn Fn()>> {
    let mut out = Vec::new();
    match classify(el) {
        P::Pressable { on_click, children, .. } => {
            out.push(on_click);
            for c in children {
                out.extend(pressables(c));
            }
        }
        P::View { children, .. } | P::Fragment { children } => {
            for c in children {
                out.extend(pressables(c));
            }
        }
        _ => {}
    }
    out
}

/// Whether a grid child is a row proxy's backdrop (a bound row — the
/// reorder drop target — puts one ahead of its cells on native): it
/// carries raw placement rules, never a cell sheet.
fn is_backdrop(el: &Element) -> bool {
    use runtime_vocabulary::prims::{PrimCell, ViewPrim};
    let mut el = el;
    while let Element::Owned { element, .. } = el {
        el = element;
    }
    match el {
        Element::Item { data, .. } => data.downcast_ref::<PrimCell<ViewPrim>>().is_some_and(|c| {
            let mut raw = false;
            c.with_mut(|p| raw = matches!(p.style, Some(StyleProp::Static(_))));
            raw
        }),
        _ => false,
    }
}

/// The content nodes of a cell.
fn cell_content(cell: Element) -> Vec<Element> {
    match classify(cell_node(cell)) {
        P::View { children, .. } => children,
        _ => panic!("native cell must classify as a View"),
    }
}

/// The grid node's live rules (`display: grid` + tracks).
fn grid_rules_of(t: Element) -> StyleRules {
    let outer = match peel_owned_keepalive(t) {
        Element::Item { children, .. } => children,
        _ => panic!("table lowers to its outer view"),
    };
    match classify(outer.into_iter().next().expect("outer wraps the grid")) {
        P::View { style, .. } => (*style.expect("the grid is styled").resolve()).clone(),
        _ => panic!("grid view"),
    }
}

fn touch(phase: runtime_core::TouchPhase, x: f32, t_ns: u64) -> runtime_core::TouchEvent {
    runtime_core::TouchEvent {
        id: runtime_core::TouchId(1),
        phase,
        position: runtime_core::TouchPoint::new(x, 0.0),
        window_position: runtime_core::TouchPoint::new(x, 0.0),
        timestamp_ns: t_ns,
        force: None,
    }
}

/// CrewForge (proposal item 1): every sized column was rebuilt a layer
/// below idea-ui so its header and body cells could share one width. One
/// table-level spec now sizes the column's header AND body cells, and
/// sets its alignment and truncation on the cell and the text a native
/// backend reads — with nothing on the cells themselves.
#[test]
fn regression_column_model_one_spec_sizes_header_and_body() {
    with_test_world(|| {
        let t = Table(TableProps {
            columns: vec![
                TableColumn::new("hours").width(160.0).align(CellAlign::Right).truncate(),
                TableColumn::new("notes"),
            ],
            children: vec![
                row_of(vec![head_cell("Hours"), head_cell("Notes")]),
                row_of(vec![body_cell("12.5"), body_cell("x")]),
            ],
            ..Default::default()
        });
        let cells = grid_cells(t);
        let mut it = cells.into_iter();
        let (h0, h1, b0) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
        for (name, cell) in [("header", h0), ("body", b0)] {
            let app = cell_app(cell);
            let r = runtime_core::resolve_style(&app);
            assert_eq!(px_of(&r.width), Some(160.0), "{name} cell takes the column width");
            assert_eq!(px_of(&r.max_width), Some(160.0), "{name}: an exact column");
            assert_eq!(r.text_align, Some(runtime_core::TextAlign::Right), "{name} aligns");
            assert_eq!(r.max_lines, Some(1), "{name} truncates");
        }
        assert!(rules_of(h1).width.is_none(), "an unsized column keeps its natural width");
        // The text node — what a native text reads its alignment from.
        let t = Table(TableProps {
            columns: vec![TableColumn::new("hours").align(CellAlign::Right).truncate()],
            children: vec![row_of(vec![body_cell("12.5")])],
            ..Default::default()
        });
        let text = cell_text_rules(grid_cells(t).remove(0));
        assert_eq!(text.text_align, Some(runtime_core::TextAlign::Right));
        assert_eq!(text.max_lines, Some(1));
    });
}

/// A `--premint-only` bundle ships no runtime style engine: a node renders
/// only through its preminted classes plus an inline style. A table's
/// continuous geometry — a column width (fixed or following a resize), a
/// frozen column's offset, a pixel edge inset, a grid track placement —
/// rode the override layer, which takes an application off the premint
/// path, so every sized or frozen cell panicked in such a bundle. That
/// geometry is per-instance and belongs on the inline layer: every cell
/// keeps its preminted classes AND resolves to the same rules.
#[test]
fn regression_table_geometry_keeps_cells_premintable() {
    with_test_world(|| {
        let widths = signal(ColumnWidths::new());
        let t = Table(TableProps {
            columns: vec![
                TableColumn::new("name").width(200.0).pinned(ColumnPin::Left).resizable(),
                TableColumn::new("hours").width(120.0).pinned(ColumnPin::Left),
                TableColumn::new("notes").fill(),
            ],
            column_widths: Some(widths),
            on_column_resize: Some(Rc::new(|_, _| {})),
            selection: Some(signal(BTreeSet::new())),
            inset_x: Reactive::Static(TableInset::Px(28.0)),
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("Hours"), head_cell("Notes")]),
                TableRow(TableRowProps {
                    id: Some("a".into()),
                    children: vec![body_cell("Ana"), body_cell("8"), body_cell("x")],
                    ..Default::default()
                }),
            ],
            ..Default::default()
        });
        let cells = grid_cells(t);
        assert!(!cells.is_empty());
        let mut saw_offset = false;
        for (i, cell) in cells.into_iter().enumerate() {
            let app = cell_app(cell);
            assert!(
                app.preminted_class_list().is_some(),
                "cell {i} must stay on the premint path (overrides: {:?})",
                app.overrides
            );
            let r = runtime_core::resolve_style(&app);
            if px_of(&r.left).is_some_and(|l| l > 0.0) {
                saw_offset = true;
            }
        }
        assert!(saw_offset, "the second frozen column still resolves its offset");

        // The scroll-y surface's `max_height` cap rides the same layer.
        use runtime_vocabulary::prims::{PrimCell, ViewPrim};
        let t = Table(TableProps {
            children: vec![row_of(vec![head_cell("Name")]), row_of(vec![body_cell("Ana")])],
            scroll_y: true,
            max_height: Some(300.0),
            ..Default::default()
        });
        let surface = match peel_owned_keepalive(t) {
            Element::Item { data, .. } => data.downcast_ref::<PrimCell<ViewPrim>>().expect("surface view").take(),
            _ => panic!("a scrolling table lowers to its surface view"),
        };
        match surface.style.expect("surface carries the Table sheet") {
            runtime_vocabulary::StyleProp::Sheet(app) => {
                assert!(app.preminted_class_list().is_some(), "the capped surface stays premintable");
                assert_eq!(px_of(&runtime_core::resolve_style(&app).max_height), Some(300.0));
            }
            _ => panic!("the Table sheet is a static application"),
        }
    });
}


/// A `fill` column takes the width the others leave: the table lays out
/// as grid tracks, the fixed column exact and the fill column `1fr`.
#[test]
fn column_model_fill_column_lays_the_table_out_as_tracks() {
    use runtime_core::TrackSize;
    with_test_world(|| {
        let t = Table(TableProps {
            columns: vec![TableColumn::new("name").width(160.0), TableColumn::new("notes").fill().min_width(80.0)],
            children: vec![row_of(vec![head_cell("Name"), head_cell("Notes")])],
            ..Default::default()
        });
        let rules = grid_rules_of(t);
        assert_eq!(
            rules.grid_template_columns,
            Some(vec![
                TrackSize::Px(160.0),
                TrackSize::Minmax(Box::new(TrackSize::Px(80.0)), Box::new(TrackSize::Fr(1.0))),
            ])
        );
    });
}

/// LumiTask #62: with every column sized and none `fill`, the table stayed
/// a browser auto table, which shares the spare width among EVERY column
/// — `width` / `max-width` on a cell are only hints there. In a 1280px
/// table the 52px actions column grew to 105px and its menu buttons left
/// a group band's. The unfrozen, non-icon columns now take the spare
/// width in proportion to their widths, as grid tracks; the frozen and
/// actions columns keep theirs.
#[test]
fn regression_sized_columns_without_fill_keep_the_actions_column_exact() {
    use runtime_core::TrackSize;
    with_test_world(|| {
        let grows = |w: f32| TrackSize::Minmax(Box::new(TrackSize::Px(w)), Box::new(TrackSize::Fr(w)));
        let t = Table(TableProps {
            scroll_x: false,
            columns: vec![
                TableColumn::new("unit").width(140.0).pinned(ColumnPin::Left),
                TableColumn::new("state").width(160.0),
                TableColumn::new("hours").width(120.0),
                TableColumn::actions("menu"),
            ],
            children: vec![row_of(vec![head_cell("Unit"), head_cell("State"), head_cell("Hours"), head_cell("")])],
            ..Default::default()
        });
        assert_eq!(
            grid_rules_of(t).grid_template_columns,
            Some(vec![
                TrackSize::Px(140.0),
                grows(160.0),
                grows(120.0),
                TrackSize::Px(ACTIONS_COLUMN_WIDTH_PX),
            ])
        );
        // A growing column's cells fill their track: a floor, no cap.
        let t = Table(TableProps {
            columns: vec![TableColumn::new("state").width(160.0), TableColumn::actions("menu")],
            children: vec![row_of(vec![head_cell("State"), head_cell("")])],
            ..Default::default()
        });
        let cells = grid_cells(t);
        let (state, menu) = (rules_of_ref(&cells[0]), rules_of_ref(&cells[1]));
        assert_eq!((px_of(&state.width), px_of(&state.max_width), px_of(&state.min_width)), (None, None, Some(160.0)));
        assert_eq!(px_of(&menu.max_width), Some(ACTIONS_COLUMN_WIDTH_PX), "the actions column stays exact");
    });
}

/// A content-sized column still takes the spare width the browser's way:
/// with one, the table stays an auto table and the sized columns keep
/// their exact cells.
#[test]
fn a_content_sized_column_keeps_the_auto_table() {
    with_test_world(|| {
        let t = Table(TableProps {
            columns: vec![TableColumn::new("name"), TableColumn::new("hours").width(120.0), TableColumn::actions("menu")],
            children: vec![row_of(vec![head_cell("Name"), head_cell("Hours"), head_cell("")])],
            ..Default::default()
        });
        let cells = grid_cells(t);
        assert_eq!(px_of(&rules_of_ref(&cells[1]).max_width), Some(120.0), "an exact column");
    });
}

/// A resizable column's header carries the drag handle (revealed by the
/// header's hover, so the cell reports hover and anchors the handle);
/// its cells follow the width map live — header and body alike — and
/// nothing else in the table re-styles.
#[test]
fn resizable_column_follows_the_width_map_across_header_and_body() {
    with_test_world(|| {
        let widths = signal(ColumnWidths::new());
        let t = Table(TableProps {
            columns: vec![TableColumn::new("name").width(120.0).resizable(), TableColumn::new("notes")],
            column_widths: Some(widths),
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("Notes")]),
                row_of(vec![body_cell("Ana"), body_cell("x")]),
            ],
            ..Default::default()
        });
        let mut cells = grid_cells(t).into_iter();
        let head = cells.next().unwrap();
        let notes_head = cells.next().unwrap();
        let body = cells.next().unwrap();
        let head_view = view_prim(head);
        assert!(head_view.on_hover.is_some(), "the header reports hover to reveal its handle");
        let head_style = match head_view.style {
            Some(StyleProp::SheetDynamic(f)) => f,
            _ => panic!("a resizable column's header follows the width map"),
        };
        let head_app = head_style();
        assert_eq!(head_app.variants.0.get("anchor").map(String::as_str), Some("on"));
        assert_eq!(
            runtime_core::resolve_style(&head_app).position,
            Some(runtime_core::Position::Relative),
            "the header cell anchors the absolutely-placed handle"
        );
        let body_style = match classify(cell_node(body)) {
            P::View { style, .. } => style.expect("styled"),
            _ => panic!("view"),
        };
        let w = |app: StyleApplication| px_of(&runtime_core::resolve_style(&app).width);
        assert_eq!(w(head_style()), Some(120.0), "the spec width until something resizes it");
        assert_eq!(w(body_style.application()), Some(120.0));
        let mut next = ColumnWidths::new();
        next.insert(ColumnId::from("name"), 200.0);
        widths.set(next);
        idea_theme::testing::commit();
        assert_eq!(w(head_style()), Some(200.0), "the header follows the drag");
        assert_eq!(w(body_style.application()), Some(200.0), "and so does every body cell");
        let notes = match classify(cell_node(notes_head)) {
            P::View { style, .. } => style.expect("styled"),
            _ => panic!("view"),
        };
        assert!(!notes.is_reactive(), "a column that is not resizable stays static");
    });
}

/// The handle's gesture: a drag writes the column's entry on every move
/// (clamped to its bounds) and reports the width on release; a press
/// without movement reports nothing; a double-click resets the column to
/// its spec; a cancelled drag restores what it found.
#[test]
fn resize_handle_drags_reports_resets_and_cancels() {
    use runtime_core::TouchPhase::{Began, Cancelled, Ended, Moved};
    with_test_world(|| {
        let widths = signal(ColumnWidths::new());
        let heard: Rc<std::cell::RefCell<Vec<Option<f32>>>> = Default::default();
        let sink = heard.clone();
        let t = Table(TableProps {
            columns: vec![TableColumn::new("name").width(120.0).min_width(60.0).max_width(300.0).resizable()],
            column_widths: Some(widths),
            on_column_resize: Some(Rc::new(move |id: ColumnId, w| {
                assert_eq!(id.as_str(), "name");
                sink.borrow_mut().push(w);
            })),
            children: vec![row_of(vec![head_cell("Name")])],
            ..Default::default()
        });
        let head = grid_cells(t).remove(0);
        let handle = cell_content(head).pop().expect("the handle is the header's last child");
        let on_touch = view_prim(handle).on_touch.expect("the handle takes the drag");
        let entry = || widths.with_untracked(|w| w.get(&ColumnId::from("name")).copied());

        // A press without movement: nothing written, nothing reported.
        let send = |phase, x, t| {
            on_touch(&touch(phase, x, t));
            idea_theme::testing::commit();
        };
        send(Began, 100.0, 1_000_000_000);
        send(Ended, 100.0, 1_010_000_000);
        assert_eq!(entry(), None);
        assert!(heard.borrow().is_empty());

        // A drag from the spec width (nothing laid out to measure here).
        send(Began, 100.0, 2_000_000_000);
        send(Moved, 140.0, 2_010_000_000);
        assert_eq!(entry(), Some(160.0), "live: the entry moves with the pointer");
        send(Moved, 900.0, 2_020_000_000);
        assert_eq!(entry(), Some(300.0), "clamped to the column's max_width");
        send(Ended, 900.0, 2_030_000_000);
        assert_eq!(*heard.borrow(), vec![Some(300.0)], "released: the width is reported");

        // A cancelled drag puts the entry back.
        send(Began, 0.0, 5_000_000_000);
        send(Moved, -500.0, 5_010_000_000);
        assert_eq!(entry(), Some(60.0), "clamped to the column's floor");
        send(Cancelled, -500.0, 5_020_000_000);
        assert_eq!(entry(), Some(300.0), "cancel restores");

        // A double-click resets to the spec width and reports `None`.
        send(Began, 0.0, 9_000_000_000);
        send(Ended, 0.0, 9_050_000_000);
        send(Began, 0.0, 9_200_000_000);
        assert_eq!(entry(), None, "reset: the entry is gone, so the spec width applies");
        assert_eq!(heard.borrow().last(), Some(&None));
    });
}

/// Frozen columns in the model inset by the widths of the frozen columns
/// between them and their edge, and only the innermost draws the frozen
/// block's edge. The actions preset is frozen right, compact, fixed.
#[test]
fn frozen_columns_inset_by_the_widths_before_them() {
    with_test_world(|| {
        let t = Table(TableProps {
            scroll_x: true,
            columns: vec![
                TableColumn::new("a").width(120.0).pinned(ColumnPin::Left),
                TableColumn::new("b").width(80.0).pinned(ColumnPin::Left),
                TableColumn::new("c"),
                TableColumn::actions("menu"),
            ],
            children: vec![row_of(vec![body_cell("1"), body_cell("2"), body_cell("3"), body_cell("⋮")])],
            ..Default::default()
        });
        let cells: Vec<_> = any_grid_cells(t, true, false, true).into_iter().map(cell_app).collect();
        let r: Vec<_> = cells.iter().map(runtime_core::resolve_style).collect();
        assert_eq!(px_of(&r[0].left), Some(0.0));
        assert_eq!(px_of(&r[1].left), Some(120.0), "b clears a");
        assert_eq!(cells[0].variants.0.get("pin_edge").map(String::as_str), Some("interior"));
        assert!(is_transparent(&r[0].border_right_color), "a's edge is inside the frozen block");
        assert_eq!(
            cells[1].variants.0.get("pin_edge").map(String::as_str),
            Some("hidden"),
            "b draws the frozen block's edge, hidden until columns scroll beneath it"
        );
        assert_eq!(r[2].position, None);
        assert_eq!(r[3].position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&r[3].right), Some(0.0), "the actions column is frozen right");
        assert_eq!(px_of(&r[3].width), Some(ACTIONS_COLUMN_WIDTH_PX));
        let lg = px_of(&rules_of(body_cell("x")).padding_left).unwrap();
        assert!(px_of(&r[3].padding_left).unwrap() < lg, "compact icon padding");
        assert_eq!(r[3].text_align, Some(runtime_core::TextAlign::Center));
    });
}

/// CrewForge (item 4): the row menu was a hand-built cell on the raw SDK.
/// `TableCell(padding = CellPadding::Icon, pinned = Right, width = …)` is
/// the same column without a column model.
#[test]
fn regression_actions_cell_is_a_table_cell() {
    with_test_world(|| {
        let r = rules_of(TableCell(TableCellProps {
            pinned: Some(ColumnPin::Right),
            width: Reactive::Static(Some(ACTIONS_COLUMN_WIDTH_PX)),
            padding: CellPadding::Icon,
            align: CellAlign::Center,
            ..Default::default()
        }));
        assert_eq!(r.position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&r.width), Some(ACTIONS_COLUMN_WIDTH_PX));
        let lg = px_of(&rules_of(body_cell("x")).padding_left).unwrap();
        assert!(px_of(&r.padding_left).unwrap() < lg);
        assert!(cell_app(TableCell(TableCellProps { padding: CellPadding::Icon, ..Default::default() }))
            .preminted_class_list()
            .is_some(), "the padding arm premints");
    });
}

/// The selection and grip columns freeze with a pinned first column, at
/// their fixed widths, and the author's frozen column clears them both.
#[test]
fn added_columns_freeze_with_a_pinned_first_column() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let t = Table(TableProps {
            scroll_x: true,
            columns: vec![TableColumn::new("name").width(160.0).pinned(ColumnPin::Left), TableColumn::new("x")],
            selection: Some(signal(BTreeSet::new())),
            on_reorder: Some(Rc::new(|_, _| {})),
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("X")]),
                id_row("a", &["Ana", "1"], true, true),
            ],
            ..Default::default()
        });
        let cells: Vec<_> =
            any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect();
        assert_eq!(cells.len(), 8, "grip + select + 2 columns, two rows");
        let r: Vec<_> = cells.into_iter().map(|c| runtime_core::resolve_style(&cell_app(c))).collect();
        for row in [0, 4] {
            assert_eq!(px_of(&r[row].left), Some(0.0), "the grip pins first");
            assert_eq!(px_of(&r[row].width), Some(GRIP_COLUMN_WIDTH_PX));
            assert_eq!(px_of(&r[row + 1].left), Some(GRIP_COLUMN_WIDTH_PX), "then the selection");
            assert_eq!(px_of(&r[row + 1].width), Some(SELECT_COLUMN_WIDTH_PX));
            assert_eq!(
                px_of(&r[row + 2].left),
                Some(GRIP_COLUMN_WIDTH_PX + SELECT_COLUMN_WIDTH_PX),
                "the author's frozen column clears both"
            );
            assert!(is_transparent(&r[row].border_right_color), "no edge inside the frozen block");
            assert!(is_transparent(&r[row + 1].border_right_color));
        }
    });
}

/// Without a column model the added columns still freeze with a pinned
/// first cell, and the author's own `pin_offset`s are moved past them.
#[test]
fn added_columns_shift_author_pin_offsets() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let pinned = |text: &str, offset: Option<f32>| {
            TableCell(TableCellProps {
                text: Reactive::Static(Some(text.into())),
                pinned: Some(ColumnPin::Left),
                pin_offset: offset,
                width: Reactive::Static(Some(100.0)),
                ..Default::default()
            })
        };
        let t = Table(TableProps {
            scroll_x: true,
            selection: Some(signal(BTreeSet::new())),
            children: vec![TableRow(TableRowProps {
                children: vec![pinned("a", None), pinned("b", Some(100.0))],
                id: Some(RowId::from("r")),
                ..Default::default()
            })],
            ..Default::default()
        });
        let r: Vec<_> = any_grid_cells(t, true, false, true).into_iter().map(rules_of).collect();
        assert_eq!(px_of(&r[0].left), Some(0.0));
        assert_eq!(px_of(&r[1].left), Some(SELECT_COLUMN_WIDTH_PX));
        assert_eq!(px_of(&r[2].left), Some(SELECT_COLUMN_WIDTH_PX + 100.0));
    });
}

/// CrewForge (item 2): a selection column of hand-built cells. The table
/// adds it: a box in the header and in each row with an id that is
/// selectable; other rows get an empty cell, so every row keeps its
/// columns.
#[test]
fn regression_selection_column_boxes_only_selectable_rows() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let selection = signal(BTreeSet::new());
        let t = Table(TableProps {
            selection: Some(selection),
            children: vec![
                row_of(vec![head_cell("Name")]),
                id_row("a", &["Ana"], true, true),
                id_row("b", &["Bo"], false, true),
                row_of(vec![body_cell("no id")]),
            ],
            ..Default::default()
        });
        let cells = grid_cells(t);
        assert_eq!(cells.len(), 8);
        let boxes: Vec<usize> = cells
            .into_iter()
            .step_by(2)
            .map(|c| cell_content(c).into_iter().map(pressables).map(|p| p.len()).sum())
            .collect();
        assert_eq!(boxes, vec![1, 1, 0, 0], "header and the selectable row");
    });
}

/// The header box is tri-state over the visible selectable rows and
/// toggles exactly those, keeping ids from elsewhere (another page).
#[test]
fn select_all_box_toggles_the_visible_rows() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let selection = signal(BTreeSet::from([RowId::from("elsewhere")]));
        let t = Table(TableProps {
            selection: Some(selection),
            children: vec![
                row_of(vec![head_cell("Name")]),
                id_row("a", &["Ana"], true, true),
                id_row("b", &["Bo"], true, true),
                id_row("c", &["Cy"], false, true),
            ],
            ..Default::default()
        });
        let mut cells = grid_cells(t).into_iter();
        let header_box = cell_content(cells.next().unwrap()).into_iter().flat_map(pressables).next().unwrap();
        cells.next();
        let a_box = cell_content(cells.next().unwrap()).into_iter().flat_map(pressables).next().unwrap();
        a_box();
        idea_theme::testing::commit();
        assert_eq!(selection.get(), BTreeSet::from([RowId::from("a"), RowId::from("elsewhere")]));
        header_box();
        idea_theme::testing::commit();
        assert_eq!(
            selection.get(),
            BTreeSet::from([RowId::from("a"), RowId::from("b"), RowId::from("elsewhere")]),
            "some → all of the visible selectable rows (not c)"
        );
        header_box();
        idea_theme::testing::commit();
        assert_eq!(selection.get(), BTreeSet::from([RowId::from("elsewhere")]), "all → none of them");
    });
}

/// A cell the table adds takes its row's tone and, on a clickable row,
/// the row's hover tint and tap — the whole row lights and answers.
#[test]
fn added_cells_take_the_row_tone_and_click() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let t = Table(TableProps {
            selection: Some(signal(BTreeSet::new())),
            children: vec![TableRow(TableRowProps {
                children: vec![body_cell("Ana")],
                id: Some(RowId::from("a")),
                tone: Reactive::Static(RowTone::Warning),
                on_row_click: Some(Rc::new(|| {})),
                ..Default::default()
            })],
            ..Default::default()
        });
        let select_cell = grid_cells(t).remove(0);
        match classify(cell_node(select_cell)) {
            P::View { on_touch, on_hover, style, .. } => {
                assert!(on_touch && on_hover, "the row's tap and hover");
                let r = runtime_core::resolve_style(&style.expect("styled").application());
                assert_eq!(bg_token(&r).as_deref(), Some("color-table-row-warning"));
                assert_eq!(r.cursor, Some(runtime_core::Cursor::Pointer));
            }
            _ => panic!("view"),
        }
    });
}

/// CrewForge (item 6): the blank row counted the columns by hand (select,
/// grip and actions included) for its colspan. With no body rows the
/// table adds one row: empty cells under its added columns, then the
/// message spanning every author column.
#[test]
fn regression_empty_state_spans_past_the_added_columns() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let t = Table(TableProps {
            selection: Some(signal(BTreeSet::new())),
            empty: Some("Nobody yet".into()),
            children: vec![row_of(vec![head_cell("A"), head_cell("B"), head_cell("C")])],
            ..Default::default()
        });
        let cells = grid_cells(t);
        assert_eq!(cells.len(), 6, "4 header cells, then the blank select cell and the message");
        let mut it = cells.into_iter().skip(4);
        assert!(cell_content(it.next().unwrap()).is_empty());
        let message = it.next().unwrap();
        assert_eq!(rules_of(message).grid_column, Some(runtime_core::GridPlacement::Lines(2, 5)));
        let t = Table(TableProps {
            empty: Some("Nobody yet".into()),
            children: vec![row_of(vec![head_cell("A")])],
            ..Default::default()
        });
        let text = cell_text_rules(grid_cells(t).pop().unwrap());
        let muted = crate::light_theme().colors.text_muted.value().0.to_ascii_lowercase();
        assert_eq!(text.color.as_ref().map(|c| c.resolve().0.to_ascii_lowercase()), Some(muted));
    });
}

#[test]
fn empty_state_stays_out_of_a_table_with_rows() {
    with_test_world(|| {
        let t = Table(TableProps {
            empty: Some("Nobody yet".into()),
            children: vec![row_of(vec![head_cell("A")]), row_of(vec![body_cell("Ana")])],
            ..Default::default()
        });
        assert_eq!(grid_cells(t).len(), 2);
    });
}

/// CrewForge (item 7): a breakpoint change in the page margin rebuilt the
/// whole table, because `inset_x` was static. A live inset re-pads the
/// edge cells in place; the cells between keep their static style.
#[test]
fn regression_live_inset_repads_edge_cells_without_a_rebuild() {
    with_test_world(|| {
        let inset = signal(TableInset::Px(16.0));
        let t = Table(TableProps {
            inset_x: Reactive::Dynamic(Rc::new(move || inset.get())),
            header_slot: Some(runtime_core::text("note".to_string()).into_element()),
            children: vec![row_of(vec![body_cell("1"), body_cell("2"), body_cell("3")])],
            ..Default::default()
        });
        let mut surface = match peel_owned_keepalive(t) {
            Element::Item { children, .. } => children,
            _ => panic!("surface"),
        };
        let holder = surface.pop().expect("grid holder");
        let slot = surface.pop().expect("header slot");
        let mut cells = grid_cells(holder).into_iter();
        let first = match classify(cell_node(cells.next().unwrap())) {
            P::View { style, .. } => style.unwrap(),
            _ => panic!("view"),
        };
        let middle = match classify(cell_node(cells.next().unwrap())) {
            P::View { style, .. } => style.unwrap(),
            _ => panic!("view"),
        };
        let slot = match classify(slot) {
            P::View { style, .. } => style.unwrap(),
            _ => panic!("view"),
        };
        let pad = |s: &crate::test_support::TStyle| px_of(&s.resolve().padding_left);
        assert!(first.is_reactive() && !middle.is_reactive());
        assert_eq!(pad(&first), Some(16.0));
        assert_eq!(pad(&slot), Some(16.0));
        inset.set(TableInset::Px(28.0));
        idea_theme::testing::commit();
        assert_eq!(pad(&first), Some(28.0), "the edge cell re-pads in place");
        assert_eq!(pad(&slot), Some(28.0), "and so does the slot");
        inset.set(TableInset::Xl);
        idea_theme::testing::commit();
        assert_eq!(pad(&first), Some(crate::light_theme().spacing.xl), "token arms too");
    });
}

/// CrewForge (item 5): sort headers were hand-built. A header cell with
/// `sort` draws the direction beside its label, is a press target, and
/// asks for the next sort.
#[test]
fn regression_sort_header_draws_direction_and_asks_for_the_next() {
    use runtime_core::TouchPhase::{Began, Ended};
    with_test_world(|| {
        let asked: Rc<std::cell::Cell<Option<SortState>>> = Default::default();
        let sink = asked.clone();
        let sort = signal(Some(SortState::Asc));
        let cell = TableCell(TableCellProps {
            header: true,
            text: Reactive::Static(Some("Name".into())),
            sort: Reactive::Dynamic(Rc::new(move || sort.get())),
            on_sort: Some(Rc::new(move |s| sink.set(Some(s)))),
            ..Default::default()
        });
        let view = view_prim(cell);
        let app = match view.style {
            Some(StyleProp::Sheet(app)) => *app,
            _ => panic!("a static sheet"),
        };
        assert_eq!(runtime_core::resolve_style(&app).cursor, Some(runtime_core::Cursor::Pointer));
        let on_touch = view.on_touch.expect("the header is a press target");
        on_touch(&touch(Began, 5.0, 1));
        on_touch(&touch(Ended, 5.0, 2));
        assert_eq!(asked.get(), Some(SortState::Desc), "ascending asks for descending");
        sort.set(Some(SortState::Desc));
        idea_theme::testing::commit();
        on_touch(&touch(Began, 5.0, 3));
        on_touch(&touch(Ended, 5.0, 4));
        assert_eq!(asked.get(), Some(SortState::Asc));
    });
}

#[test]
fn sort_state_cycles_asc_desc() {
    assert_eq!(SortState::None.next(), SortState::Asc);
    assert_eq!(SortState::Asc.next(), SortState::Desc);
    assert_eq!(SortState::Desc.next(), SortState::Asc);
}

/// CrewForge (item 9): an overdue date needed app CSS. `TableCell(tone =
/// …)` colours one value — on the cell and its text — and leaves the row
/// alone.
#[test]
fn regression_cell_tone_colours_one_value() {
    with_test_world(|| {
        let make = || {
            TableCell(TableCellProps {
                text: Reactive::Static(Some("Overdue".into())),
                tone: Reactive::Static(CellTone::Danger),
                ..Default::default()
            })
        };
        let danger = crate::light_theme().intents.danger.fg.value().0.to_ascii_lowercase();
        let colour = |r: &StyleRules| r.color.as_ref().map(|c| c.resolve().0.to_ascii_lowercase());
        assert_eq!(colour(&cell_text_rules(make())), Some(danger.clone()), "the text node");
        let app = cell_app(make());
        assert!(app.preminted_class_list().is_some(), "a static tone premints");
        assert_eq!(colour(&runtime_core::resolve_style(&app)), Some(danger), "the cell (rich children inherit it on web)");
        assert!(is_transparent(&runtime_core::resolve_style(&app).background), "no row tint");
    });
}

/// A landed (deep-linked) row is a `RowTone::Highlight`, and it re-tints
/// in place when the landing moves — no app CSS.
#[test]
fn landed_row_is_a_reactive_highlight_tone() {
    with_test_world(|| {
        let landed = signal(false);
        let cells = row_cells(TableRow(TableRowProps {
            children: vec![body_cell("x")],
            tone: Reactive::Dynamic(Rc::new(move || if landed.get() { RowTone::Highlight } else { RowTone::None })),
            ..Default::default()
        }));
        let style = match classify(cells.into_iter().next().unwrap()) {
            P::View { style, .. } => style.unwrap(),
            _ => panic!("view"),
        };
        landed.set(true);
        idea_theme::testing::commit();
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&style.application())).as_deref(),
            Some("color-table-row-highlight")
        );
    });
}

/// Hover across a frozen segment on a plain table: a frozen cell takes
/// the row's hover tint like its neighbours, and stays opaque at rest.
#[test]
fn plain_table_hover_reaches_frozen_cells() {
    with_test_world(|| {
        let base = TableStyles::body_cell().into_style_application().with("variant", "plain").with("pinned", "left");
        let rest = runtime_core::resolve_style(&base.clone().with("row_hovered", "off"));
        let hover = runtime_core::resolve_style(&base.with("row_hovered", "on"));
        assert_eq!(bg_token(&rest).as_deref(), Some("color-surface"), "opaque at rest");
        assert_eq!(bg_token(&hover).as_deref(), Some("color-surface-alt"), "tinted with its row");
        let head = TableStyles::head_cell().into_style_application().with("variant", "plain").with("pinned", "left");
        let head_hover = runtime_core::resolve_style(&head.with("row_hovered", "on"));
        assert_eq!(bg_token(&head_hover).as_deref(), Some("color-surface-alt"));
    });
}

/// CrewForge (item 3): the grip was a hand-built cell. A reorderable
/// table adds a grip column: a grip on each draggable body row, an empty
/// cell elsewhere, and every body cell follows the drag.
#[test]
fn regression_reorder_adds_a_grip_to_draggable_rows() {
    with_test_world(|| {
        let t = Table(TableProps {
            on_reorder: Some(Rc::new(|_, _| {})),
            children: vec![
                row_of(vec![head_cell("Name")]),
                id_row("a", &["Ana"], true, true),
                id_row("b", &["Group"], true, false),
                id_row("c", &["Cy"], true, true),
            ],
            ..Default::default()
        });
        // A draggable row binds its proxy surface (the drop target), which
        // on native is a row-spanning backdrop view ahead of its cells:
        // skip those — they carry raw placement rules, not a cell sheet.
        let cells: Vec<_> = grid_cells(t)
            .into_iter()
            .filter_map(|c| match classify(cell_node(c)) {
                P::View { style: Some(crate::test_support::TStyle::Rules(_)), .. } => None,
                P::View { children, on_touch, .. } => Some((children.len(), on_touch)),
                _ => panic!("view"),
            })
            .collect();
        let grips: Vec<_> = cells.into_iter().step_by(2).collect();
        assert_eq!(grips[0], (0, false), "the header's grip cell is empty");
        assert_eq!(grips[1], (1, true), "a draggable row's grip holds the glyph and the drag");
        assert_eq!(grips[2], (0, false), "a row that does not drag has no grip");
        assert_eq!(grips[3], (1, true));
    });
}

/// The table-level axes are open: an app defines its own density, row
/// tone and variant (`TableDensity::define`, …) and gives them a look with
/// a restyle on the cell slots (an arm, or `row_tone`'s compounds for a
/// tone). `Table` / `TableRow` select it on cells that are already built,
/// and the restyled cells still premint.
/// A head and a body cell are separate slots of one `TableStyles`.
#[test]
fn app_defined_table_axes_reach_built_cells_and_premint() {
    const SPACIOUS: TableDensity = TableDensity::define("spacious");
    const INFO: TableTone = TableTone::define("info");
    with_test_world(|| {
        runtime_core::component_styles::__reset::<TableStyles>();
        idea_theme::theme::install_idea_theme(crate::light_theme());
        TableStyles::restyle(|s| {
            s.head_cell().arm(SPACIOUS, |t| StyleRules {
                padding_top: Some(t.spacing.xl()),
                padding_bottom: Some(t.spacing.xl()),
                ..Default::default()
            });
            s.body_cell().arm(SPACIOUS, |t| StyleRules {
                padding_top: Some(t.spacing.xl()),
                padding_bottom: Some(t.spacing.xl()),
                ..Default::default()
            });
            s.row_tone(
                INFO,
                |t| StyleRules { background: Some(t.intent.info.soft_bg()), ..Default::default() },
                |t| StyleRules { background: Some(t.intent.info.soft_bg()), ..Default::default() },
            );
        });
        let head = TableRow(TableRowProps {
            children: vec![TableCell(TableCellProps {
                header: true,
                text: Reactive::Static(Some("h".into())),
                ..Default::default()
            })],
            ..Default::default()
        });
        let body = TableRow(TableRowProps {
            children: vec![body_cell("b")],
            tone: Reactive::Static(INFO),
            ..Default::default()
        });
        let cells = grid_cells(Table(TableProps {
            children: vec![head, body],
            density: SPACIOUS,
            ..Default::default()
        }));
        let xl = crate::light_theme().spacing.xl;
        let mut apps = cells.into_iter().map(cell_app);
        let head_app = apps.next().expect("a head cell");
        let body_app = apps.next().expect("a body cell");
        for app in [&head_app, &body_app] {
            assert!(app.preminted_class_list().is_some(), "a restyled cell premints");
            assert_eq!(px_of(&runtime_core::resolve_style(app).padding_top), Some(xl));
        }
        assert_eq!(
            bg_token(&runtime_core::resolve_style(&body_app)).as_deref(),
            Some("intent-info-soft-bg"),
            "the app's row tone paints the body cell"
        );
        runtime_core::component_styles::__reset::<TableStyles>();
    });
}

// =========================================================================
// Row groups (`TableGroup`), group drag, the hover grip, row density.
// =========================================================================

fn group_of(id: &str, title: &str, rows: Vec<Element>, collapsed: Option<runtime_core::Signal<bool>>) -> Element {
    TableGroup(TableGroupProps {
        children: rows,
        id: Some(RowId::from(id)),
        title: Reactive::Static(title.into()),
        collapsed,
        ..Default::default()
    })
}

/// CrewForge (10a, 10b): a group is a band row and its rows. The band is
/// one cell spanning the table in the group tone (the header band's
/// neutral tint), never selectable or row-draggable; the rows take the
/// group as their reorder scope; and the group is a section named by its
/// title, which is what assistive tech announces.
#[test]
fn table_group_is_a_named_section_under_a_tinted_band() {
    with_test_world(|| {
        let g = group_of("ops", "Operations", vec![id_row("a", &["Ana"], true, true), id_row("b", &["Ben"], true, true)], None);
        assert!(table::is_group(&g), "a group lowers to the SDK's group section");
        let mut label = None;
        let mut section = &g;
        while let Element::Owned { element, .. } = section {
            section = element;
        }
        if let Element::Item { data, .. } = section {
            if let Some(c) = data.downcast_ref::<runtime_vocabulary::prims::PrimCell<table::TableGroupPrim>>() {
                c.with_mut(|p| label = p.label.clone());
            }
        }
        assert_eq!(label.as_deref(), Some("Operations"), "the group is named by its title");

        let mut metas = Vec::new();
        table::visit_rows(&g, |row| metas.push(rows::row_meta(row).expect("a TableRow")));
        assert_eq!(metas.len(), 3, "band, then the two rows");
        let band = &metas[0];
        assert!(band.band.is_some() && !band.selectable && !band.draggable, "the band is not a data row");
        for m in &metas[1..] {
            assert_eq!(m.group, Some(RowId::from("ops")), "a group's rows reorder among themselves");
        }

        let t = Table(TableProps { children: vec![row_of(vec![head_cell("Name")]), g], ..Default::default() });
        let cells = grid_cells(t);
        let band_cell = cells.into_iter().nth(1).expect("the band's cell");
        assert_eq!(table::cell_span(&band_cell), ColSpan::Columns(1), "one column table: the band spans it");
        let r = rules_of(band_cell);
        assert_eq!(bg_token(&r).as_deref(), Some("color-table-header"), "the band takes the group tone");
    });
}

/// CrewForge (10b): collapsing a group is a signal the app owns. Its rows
/// keep their place but take no height — every cell clipped to zero with
/// no padding or divider — and expand in place when it clears; the band
/// stays. No rebuild.
#[test]
fn collapsed_group_rows_take_no_height_until_expanded() {
    with_test_world(|| {
        let collapsed = runtime_core::signal(true);
        let t = Table(TableProps {
            children: vec![
                row_of(vec![head_cell("Name")]),
                group_of("ops", "Operations", vec![row_of(vec![body_cell("Ana")])], Some(collapsed)),
            ],
            ..Default::default()
        });
        let mut cells = grid_cells(t).into_iter();
        let (_head, band, member) = (cells.next().unwrap(), cells.next().unwrap(), cells.next().unwrap());
        let band_app = cell_app(band);
        let member_prim = view_prim(member);
        let height = |prim: &runtime_vocabulary::prims::ViewPrim| match prim.style.as_ref() {
            Some(StyleProp::SheetDynamic(f)) => runtime_core::resolve_style(&f()),
            _ => panic!("a collapsible cell's style is live"),
        };
        let r = height(&member_prim);
        assert_eq!(px_of(&r.max_height), Some(0.0), "collapsed: no height");
        assert_eq!(px_of(&r.padding_top), Some(0.0), "…no padding");
        assert_eq!(r.border_bottom_width.as_ref().map(|w| w.resolve()), Some(0.0), "…no divider");
        assert!(runtime_core::resolve_style(&band_app).max_height.is_none(), "the band stays");
        collapsed.set(false);
        idea_theme::testing::commit();
        assert!(height(&member_prim).max_height.is_none(), "expanded in place");
    });
}

/// The band's toggle is a button announced as expanded or collapsed (a
/// screen reader names the group it opens), and pressing it flips the
/// app's signal. The band rebuilds the toggle when the state flips, since
/// the announced state is part of the built button.
#[test]
fn group_toggle_announces_its_state_and_flips_the_signal() {
    use runtime_core::accessibility::AccessibilityTraits;
    with_test_world(|| {
        let collapsed = runtime_core::signal(false);
        let (on_click, a11y) = match classify(group::toggle_button(collapsed, false, "Operations")) {
            P::Pressable { on_click, accessibility, .. } => (on_click, accessibility),
            _ => panic!("the toggle is a pressable"),
        };
        assert!(a11y.traits.contains(AccessibilityTraits::EXPANDED), "an open group's toggle is expanded");
        assert_eq!(a11y.label.as_deref(), Some("Collapse Operations"));
        on_click();
        idea_theme::testing::commit();
        assert!(collapsed.get(), "pressing it collapses the group");
        match classify(group::toggle_button(collapsed, true, "Operations")) {
            P::Pressable { accessibility, .. } => {
                assert!(accessibility.traits.contains(AccessibilityTraits::COLLAPSED));
                assert_eq!(accessibility.label.as_deref(), Some("Expand Operations"));
            }
            _ => panic!("the toggle is a pressable"),
        }
    });
}

/// CrewForge (10g): a row's own density beats the table's — a denser
/// band in a comfortable table.
#[test]
fn row_density_overrides_the_table_density() {
    with_test_world(|| {
        let t = Table(TableProps {
            children: vec![
                row_of(vec![body_cell("Ana")]),
                TableRow(TableRowProps {
                    children: vec![body_cell("Band")],
                    density: Some(TableDensity::Compact),
                    ..Default::default()
                }),
            ],
            density: TableDensity::Comfortable,
            ..Default::default()
        });
        let pads: Vec<_> = grid_cells(t).into_iter().map(|c| px_of(&rules_of(c).padding_top)).collect();
        let at = |d: TableDensity| {
            px_of(&runtime_core::resolve_style(
                &TableStyles::body_cell().into_style_application().with("density", d.as_variant_str()),
            ).padding_top)
        };
        assert_eq!(pads, vec![at(TableDensity::Comfortable), at(TableDensity::Compact)]);
    });
}

/// CrewForge (10h): reorder grabs by the grip only. In a reorderable
/// table the author's cells carry no drag recognizer, so a clickable
/// first cell — a button, a link, a clickable row — keeps its own press;
/// only the grip cell starts a drag.
#[test]
fn regression_reorder_grabs_by_the_grip_only() {
    with_test_world(|| {
        let t = Table(TableProps {
            on_reorder: Some(Rc::new(|_, _| {})),
            children: vec![row_of(vec![head_cell("Name"), head_cell("Role")]), id_row("a", &["Ana", "Lead"], true, true)],
            ..Default::default()
        });
        let touches: Vec<bool> = grid_cells(t)
            .into_iter()
            .filter(|c| !is_backdrop(c))
            .map(|c| match classify(cell_node(c)) {
                P::View { on_touch, .. } => on_touch,
                _ => panic!("view"),
            })
            .collect();
        assert_eq!(touches, vec![false, false, false, true, false, false], "only the body row's grip takes a touch");
    });
}

/// CrewForge (10f): `grip_on_hover` hides a row's grip until the row is
/// hovered — transparent, still grabbable — and shows it while hovered.
#[test]
fn hover_grip_shows_while_its_row_is_hovered() {
    with_test_world(|| {
        let t = Table(TableProps {
            on_reorder: Some(Rc::new(|_, _| {})),
            grip_on_hover: true,
            children: vec![id_row("a", &["Ana"], true, true)],
            ..Default::default()
        });
        let mut cells = grid_cells(t).into_iter().filter(|c| !is_backdrop(c));
        let grip = cells.next().expect("the grip cell");
        let name = view_prim(cells.next().expect("the name cell"));
        let inner = cell_content(grip).into_iter().next().expect("the cell's content wrapper");
        let glyph = match classify(inner) {
            P::View { children, .. } => children.into_iter().next().expect("the grip glyph"),
            _ => panic!("the content wrapper is a view"),
        };
        let style = match classify(glyph) {
            P::View { style, .. } => style.expect("the glyph's reveal style"),
            _ => panic!("the glyph sits in a view"),
        };
        let opacity = || style.resolve().opacity.as_ref().map(|o| o.resolve());
        assert_eq!(opacity(), Some(0.0), "hidden until the row is hovered");
        (name.on_hover.expect("every cell of the row reports its hover"))(true);
        idea_theme::testing::commit();
        assert_eq!(opacity(), Some(1.0), "shown while the row is hovered");
    });
}

/// CrewForge (10c): with `on_group_reorder` a draggable group's band gets
/// the grip, and its rows do not (they reorder by their own grips with
/// `on_reorder`).
#[test]
fn group_drag_puts_the_grip_on_the_band() {
    with_test_world(|| {
        let t = Table(TableProps {
            on_group_reorder: Some(Rc::new(|_, _| {})),
            children: vec![
                group_of("a", "A", vec![id_row("a1", &["Ana"], true, true)], None),
                group_of("b", "B", vec![id_row("b1", &["Ben"], true, true)], None),
            ],
            ..Default::default()
        });
        let grips: Vec<bool> = grid_cells(t)
            .into_iter()
            .filter(|c| !is_backdrop(c))
            .step_by(2)
            .map(|c| match classify(cell_node(c)) {
                P::View { on_touch, children, .. } => on_touch && children.len() == 1,
                _ => panic!("view"),
            })
            .collect();
        assert_eq!(grips, vec![true, false, true, false], "bands drag; their rows do not without on_reorder");
    });
}

/// CrewForge (want_c80885d4): the band's trailing + centred 20px from the
/// table's edge while the rows' ⋯ in the actions column centred at 26px —
/// the band padded only its right side. The trailing box takes the
/// actions column's geometry, so one icon button of any size centres
/// over the column.
#[test]
fn regression_band_trailing_action_centres_over_the_actions_column() {
    with_test_world(|| {
        let r = runtime_core::resolve_style(&TableStyles::band_trail().into_style_application());
        let (min_w, l, rt) = (
            px_of(&r.min_width).expect("the trail spans the actions column"),
            px_of(&r.padding_left).unwrap(),
            px_of(&r.padding_right).unwrap(),
        );
        assert_eq!(r.justify_content, Some(runtime_core::JustifyContent::Center));
        let icon = icon_pad();
        assert_eq!((min_w, l, rt), (ACTIONS_COLUMN_WIDTH_PX, icon, icon), "the actions column's box");
        // A centred, symmetric box: a button that fits centres at half
        // its width from the edge — where the actions column centres it.
        for button in [24.0_f32, 32.0, ACTIONS_COLUMN_WIDTH_PX - 2.0 * icon] {
            let from_edge = rt + (min_w - l - rt - button) / 2.0 + button / 2.0;
            assert_eq!(from_edge, ACTIONS_COLUMN_WIDTH_PX / 2.0, "a {button}px button");
        }
    });
}

/// CrewForge (10e): in a `scroll_x` table the band's title stays in view —
/// the band's bar pins to the scroller's left edge, past the frozen
/// columns the table added (here a selection column frozen with the first
/// column), and holds the lead, the spacer and the actions.
#[test]
fn band_content_pins_to_the_scrollers_edges() {
    with_test_world(|| {
        let selection = runtime_core::signal(BTreeSet::<RowId>::new());
        let g = TableGroup(TableGroupProps {
            children: vec![id_row("a", &["Ana", "Lead"], true, true)],
            title: Reactive::Static("Operations".into()),
            actions: Some(runtime_core::text("+".to_string()).into_element()),
            ..Default::default()
        });
        let t = Table(TableProps {
            scroll_x: true,
            selection: Some(selection),
            columns: vec![TableColumn::new("name").width(160.0).pinned(ColumnPin::Left), TableColumn::new("role")],
            children: vec![row_of(vec![head_cell("Name"), head_cell("Role")]), g],
            ..Default::default()
        });
        let cells: Vec<_> = any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect();
        // header: select, name, role; band: select, band cell.
        let band_cell = cells.into_iter().nth(4).expect("the band's cell");
        let (bar, parts) = band_parts(band_cell);
        assert_eq!(bar.position, Some(runtime_core::Position::Sticky));
        assert_eq!(px_of(&bar.left), Some(SELECT_COLUMN_WIDTH_PX), "past the frozen selection column");
        assert_eq!(parts.len(), 5, "lead, spacer, actions, and the two frozen-edge lines");
        // Inside the pinned bar nothing pins on its own: a sticky inside a
        // sticky would be translated twice on the native backends.
        assert!(parts.iter().all(|p| p.position != Some(runtime_core::Position::Sticky)));
    });
}

/// CrewForge: with a pixel edge inset (`inset_x = Px(28)`, the page
/// gutter), a band's toggle and title sat 28px right of the rows' text.
/// A pixel inset pads an edge cell inline, which outranks the band cell's
/// `row_kind: band` arm, so the band's cell kept the inset AND its lead
/// took it too. The band's cell must hand the inset to its lead only.
#[test]
fn regression_band_lead_takes_a_pixel_inset_once() {
    with_test_world(|| {
        // header: name, role; band: its one cell; then the group's row.
        let cells = || {
            let g = TableGroup(TableGroupProps {
                children: vec![row_of(vec![body_cell("Ana"), body_cell("Lead")])],
                title: Reactive::Static("Operations".into()),
                ..Default::default()
            });
            let t = Table(TableProps {
                scroll_x: true,
                inset_x: Reactive::Static(TableInset::Px(28.0)),
                columns: vec![TableColumn::new("name").width(160.0), TableColumn::new("role")],
                children: vec![row_of(vec![head_cell("Name"), head_cell("Role")]), g],
                ..Default::default()
            });
            any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect::<Vec<_>>()
        };
        let head = cells().into_iter().next().expect("the header's first cell");
        assert_eq!(px_of(&rules_of(head).padding_left), Some(28.0), "the rows' text sits at the inset");
        let band_cell = || cells().into_iter().nth(2).expect("the band's cell");
        let band_pad = px_of(&rules_of(band_cell()).padding_left).unwrap_or(0.0);
        let (_, parts) = band_parts(band_cell());
        let lead_pad = px_of(&parts[0].padding_left).unwrap_or(0.0);
        assert_eq!(band_pad + lead_pad, 28.0, "the title lines up with the rows' text (cell {band_pad} + lead {lead_pad})");
    });
}

/// CrewForge (LumiTask #57, #43): under a pixel `inset_x` the band's
/// spanning cell took the trailing inset as inline padding, which its
/// `row_kind: band` arm cannot zero. In a table that fits, the band's `⋯`
/// stood one inset left of the rows' `⋯` in the actions column; in a
/// `scroll_x` table the bar (capped at the viewport) ran one inset past
/// the viewport and clipped its actions. The band's cell takes no
/// trailing inset; over an actions column its actions keep the column's
/// compact padding.
#[test]
fn regression_band_actions_skip_the_trailing_pixel_inset_over_an_actions_column() {
    with_test_world(|| {
        let cells = || {
            let g = TableGroup(TableGroupProps {
                children: vec![row_of(vec![body_cell("Ana"), body_cell("⋯")])],
                title: Reactive::Static("Operations".into()),
                actions: Some(runtime_core::text("⋯".to_string()).into_element()),
                ..Default::default()
            });
            let t = Table(TableProps {
                scroll_x: true,
                inset_x: Reactive::Static(TableInset::Px(28.0)),
                columns: vec![TableColumn::new("name").width(160.0), TableColumn::actions("menu")],
                children: vec![row_of(vec![head_cell("Name"), head_cell("")]), g],
                ..Default::default()
            });
            any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect::<Vec<_>>()
        };
        let band_cell = || cells().into_iter().nth(2).expect("the band's cell");
        assert_eq!(px_of(&rules_of(band_cell()).padding_right).unwrap_or(0.0), 0.0, "the band's cell is not inset");
        let (_, parts) = band_parts(band_cell());
        assert_eq!(px_of(&parts[2].padding_right), Some(icon_pad()), "the actions keep the actions column's padding");
        let row_menu = cells().into_iter().nth(4).expect("the row's actions cell");
        assert_eq!(px_of(&rules_of(row_menu).padding_right), Some(icon_pad()), "as the row's actions cell does");
    });
}

/// The other side of the case above: when the rows' last column is plain
/// text, it takes the trailing inset, so the band's actions take it too and
/// end where the rows' text ends.
#[test]
fn band_actions_take_the_trailing_inset_over_a_text_column() {
    with_test_world(|| {
        let g = TableGroup(TableGroupProps {
            children: vec![row_of(vec![body_cell("Ana"), body_cell("Lead")])],
            title: Reactive::Static("Operations".into()),
            actions: Some(runtime_core::text("+".to_string()).into_element()),
            ..Default::default()
        });
        let t = Table(TableProps {
            scroll_x: true,
            inset_x: Reactive::Static(TableInset::Px(28.0)),
            children: vec![row_of(vec![head_cell("Name"), head_cell("Role")]), g],
            ..Default::default()
        });
        let band_cell = any_grid_cells(t, true, false, true)
            .into_iter()
            .filter(|c| !is_backdrop(c))
            .nth(2)
            .expect("the band's cell");
        let app = table::cell_application(&band_cell).expect("the band cell's style");
        let cell_pad = px_of(&runtime_core::resolve_style(&app).padding_right);
        assert_eq!(cell_pad.unwrap_or(0.0), 0.0);
        let (_, parts) = band_parts(band_cell);
        assert_eq!(px_of(&parts[2].padding_right), Some(28.0), "the actions end at the inset");
    });
}

/// CrewForge (LumiTask #42): in a collapsible group the band's title sat
/// past its 24px toggle while the rows' first cell started at the plain
/// cell padding, so each child row read further LEFT than its parent. The
/// rows indent past the band's title by one `group_row` step; a fixed
/// group (no toggle) keeps its rows where they were unless it asks.
#[test]
fn regression_collapsible_group_rows_indent_past_the_band_title() {
    with_test_world(|| {
        let px = |l: &Option<Tokenized<Length>>| px_of(l).unwrap_or(0.0);
        let resolved = |slot: StyleApplication| runtime_core::resolve_style(&slot);
        let step = px(&resolved(TableStyles::group_row().into_style_application()).padding_left);
        let toggle = px(&resolved(TableStyles::group_toggle().into_style_application()).width);
        let gap = px(&resolved(TableStyles::band_lead().into_style_application()).gap);
        assert!(step > 0.0 && toggle > 0.0, "the sheets size the indent");
        // header: name, role; band: its cell; then the group's row.
        let first_row_pad = |collapsed: Option<runtime_core::Signal<bool>>, indent_rows: Option<bool>, inset: TableInset| {
            let g = TableGroup(TableGroupProps {
                children: vec![row_of(vec![body_cell("L-1402"), body_cell("Running")])],
                title: Reactive::Static("Loader".into()),
                collapsed,
                indent_rows,
                ..Default::default()
            });
            let t = Table(TableProps {
                scroll_x: true,
                inset_x: Reactive::Static(inset),
                children: vec![row_of(vec![head_cell("Unit"), head_cell("State")]), g],
                ..Default::default()
            });
            let mut cells =
                any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c));
            let head = px(&rules_of(cells.next().expect("the header's first cell")).padding_left);
            let _ = cells.next();
            let (_, parts) = band_parts(cells.next().expect("the band's cell"));
            let lead = px(&parts[0].padding_left);
            let row = px(&rules_of(cells.next().expect("the row's first cell")).padding_left);
            (head, lead, row)
        };
        for inset in [TableInset::None, TableInset::Px(28.0)] {
            let (head, lead, row) = first_row_pad(Some(runtime_core::signal(false)), None, inset);
            let title_start = lead + toggle + gap;
            assert_eq!(row, title_start + step, "{inset:?}: a collapsible group's row starts past the title");
            assert!(row > title_start, "the child reads to the right of its band");
            assert_eq!(head, lead, "the header stays at the band's leading edge");
            // A fixed group's rows stay put by default…
            let (_, lead, row) = first_row_pad(None, None, inset);
            assert_eq!(row, lead, "{inset:?}: no toggle, no indent by default");
            // …and indent by one step when asked.
            let (_, lead, row) = first_row_pad(None, Some(true), inset);
            assert_eq!(row, lead + step, "{inset:?}: indent_rows on a fixed group");
        }
        // Opting out of the default.
        let (_, lead, row) = first_row_pad(Some(runtime_core::signal(false)), Some(false), TableInset::None);
        assert_eq!(row, lead);
    });
}

/// CrewForge (LumiTask #60): in a plain `scroll_x` table with frozen
/// columns, every row's frozen cell draws its inner-edge hairline while
/// columns scroll beneath it — but a band is one spanning cell with no
/// frozen cell, so the line stopped at every band. The band's bar draws
/// both edges at the frozen blocks' widths, across the cell's full
/// height, from the same `ScrollEdges`.
#[test]
fn regression_band_continues_the_frozen_columns_scroll_edge_hairline() {
    with_test_world(|| {
        const NAME_W: f32 = 120.0;
        let g = TableGroup(TableGroupProps {
            children: vec![row_of(vec![body_cell("L-1402"), body_cell("Running"), body_cell("Pit 3"), body_cell("⋮")])],
            title: Reactive::Static("Loader".into()),
            actions: Some(runtime_core::text("⋮".to_string()).into_element()),
            ..Default::default()
        });
        let mut lead = None;
        table::visit_rows(&g, |row| {
            if let Some(b) = rows::row_meta(row).and_then(|m| m.band.clone()) {
                lead = Some(b.lead);
            }
        });
        let lead = lead.expect("the band row");
        let t = Table(TableProps {
            scroll_x: true,
            variant: TableVariant::Plain,
            columns: vec![
                TableColumn::new("name").width(NAME_W).pinned(ColumnPin::Left),
                TableColumn::new("state").width(300.0),
                TableColumn::new("site").width(300.0),
                TableColumn::actions("menu"),
            ],
            children: vec![
                row_of(vec![head_cell("Unit"), head_cell("State"), head_cell("Site"), head_cell("")]),
                g,
            ],
            ..Default::default()
        });
        let edges = lead.borrow().edges.clone().expect("a plain scroll_x table with frozen columns draws them");
        let resolved = |side| runtime_core::resolve_style(&group::band_edge_style(&lead.borrow(), side));
        let transparent = |r: &StyleRules| is_transparent(&r.border_left_color);
        // Nothing scrolled: both lines hidden, like the frozen cells'.
        let (l, r) = (resolved(ColumnPin::Left), resolved(ColumnPin::Right));
        assert!(transparent(&l) && transparent(&r), "no edge before anything scrolls beneath it");
        assert_eq!(px_of(&l.left), Some(NAME_W - 1.0), "on the name column's inner border");
        assert_eq!(px_of(&r.right), Some(ACTIONS_COLUMN_WIDTH_PX - 1.0), "on the actions column's inner border");
        // The line spans the band cell's padding and divider, as a frozen
        // cell's border spans its box.
        let cell = runtime_core::resolve_style(&edges.cell);
        assert!(px_of(&cell.padding_top).unwrap_or(0.0) > 0.0, "the band cell has vertical padding to span");
        assert_eq!(px_of(&l.top), Some(-px_of(&cell.padding_top).unwrap()));
        // Scrolled to the middle: both edges draw.
        edges.scroll.set(table::ScrollEdges { left: true, right: true });
        idea_theme::testing::commit();
        let (l, r) = (resolved(ColumnPin::Left), resolved(ColumnPin::Right));
        assert!(!transparent(&l) && !transparent(&r), "both edges continue across the band");
        assert_eq!(l.border_left_width.as_ref().map(|w| w.resolve()), Some(1.0));
        // Scrolled to the end: only the left one.
        edges.scroll.set(table::ScrollEdges { left: true, right: false });
        idea_theme::testing::commit();
        assert!(!transparent(&resolved(ColumnPin::Left)) && transparent(&resolved(ColumnPin::Right)));
        drop(t);
    });
}

/// A band continues the frozen edges in any `scroll_x` table (#3646:
/// framed too); without `scroll_x` its edge lines stay inert.
#[test]
fn band_edges_draw_only_in_a_scroll_x_table() {
    with_test_world(|| {
        let g = TableGroup(TableGroupProps {
            children: vec![row_of(vec![body_cell("Ana"), body_cell("⋮")])],
            title: Reactive::Static("Ops".into()),
            ..Default::default()
        });
        let mut lead = None;
        table::visit_rows(&g, |row| {
            if let Some(b) = rows::row_meta(row).and_then(|m| m.band.clone()) {
                lead = Some(b.lead);
            }
        });
        let lead = lead.expect("the band row");
        let _t = Table(TableProps {
            columns: vec![TableColumn::new("name").width(120.0).pinned(ColumnPin::Left), TableColumn::actions("menu")],
            children: vec![row_of(vec![head_cell("Name"), head_cell("")]), g],
            ..Default::default()
        });
        assert!(lead.borrow().edges.is_none(), "a table without scroll_x draws no frozen edges");
        let r = runtime_core::resolve_style(&group::band_edge_style(&lead.borrow(), ColumnPin::Left));
        assert!(r.border_left_width.is_none(), "an inert line draws nothing");

        let g = TableGroup(TableGroupProps {
            children: vec![row_of(vec![body_cell("Ana"), body_cell("⋮")])],
            title: Reactive::Static("Ops".into()),
            ..Default::default()
        });
        let mut lead = None;
        table::visit_rows(&g, |row| {
            if let Some(b) = rows::row_meta(row).and_then(|m| m.band.clone()) {
                lead = Some(b.lead);
            }
        });
        let lead = lead.expect("the band row");
        let _framed = Table(TableProps {
            scroll_x: true,
            columns: vec![TableColumn::new("name").width(120.0).pinned(ColumnPin::Left), TableColumn::actions("menu")],
            children: vec![row_of(vec![head_cell("Name"), head_cell("")]), g],
            ..Default::default()
        });
        assert!(lead.borrow().edges.is_some(), "a framed scroll_x table's band draws the frozen edges");
    });
}

/// A band cell's bar and its parts (lead, spacer, actions), resolved.
fn band_parts(band_cell: Element) -> (Rc<runtime_core::StyleRules>, Vec<Rc<runtime_core::StyleRules>>) {
    let inner = cell_content(band_cell).into_iter().next().expect("the band content");
    let bar = match classify(inner) {
        P::View { children, .. } => children.into_iter().next().expect("the band bar"),
        _ => panic!("the band content is a row"),
    };
    let (bar, parts) = match classify(bar) {
        P::View { style, children, .. } => (style.expect("styled bar").resolve(), children),
        _ => panic!("the band bar is a view"),
    };
    let parts = parts
        .into_iter()
        .map(|p| match classify(p) {
            P::View { style, .. } => style.expect("styled").resolve(),
            _ => panic!("band part"),
        })
        .collect();
    (bar, parts)
}

/// CrewForge (want_682ae4c8, want_1749af8b): a card's fields were always
/// half a line wide, so a card's ONLY field (an Autocomplete seat picker)
/// got a ~154px cell inside a ~340px card and clipped, and the last field
/// of an odd count sat in the left half with the right half empty. The
/// real `card_fields` / `card_field` styles, laid out by the Taffy wrapper
/// the native backends use: two fields share a line, and a field alone on
/// its line takes all of it.
#[test]
fn regression_a_card_field_alone_on_its_line_takes_the_full_width() {
    use runtime_layout::LayoutTree;
    const CARD_WIDTH: f32 = 340.0;
    with_test_world(|| {
        let fields_rules = runtime_core::resolve_style(&TableStyles::card_fields().into_style_application());
        let field_rules = runtime_core::resolve_style(&TableStyles::card_field().into_style_application());
        let widths = |n: usize| -> Vec<f32> {
            let mut layout = LayoutTree::new();
            let row = layout.new_node();
            layout.set_style(row, &fields_rules);
            let fields: Vec<_> = (0..n)
                .map(|_| {
                    let f = layout.new_node();
                    layout.set_style(f, &field_rules);
                    layout.add_child(row, f);
                    f
                })
                .collect();
            layout.compute(row, CARD_WIDTH, 800.0);
            fields.iter().map(|f| layout.frame_of(*f).width).collect()
        };
        let half = CARD_WIDTH / 2.0;
        assert_eq!(widths(1), vec![CARD_WIDTH], "a card's only field takes the line");
        assert_eq!(widths(2), vec![half, half], "two fields share a line");
        assert_eq!(widths(3), vec![half, half, CARD_WIDTH], "the odd one out takes its line");
    });
}

/// CrewForge (want_1749af8b): a long text field could only sit in half a line
/// beside another field. `CardSlot::FieldWide` (the `span: wide` arm) takes the
/// whole line whatever its neighbours are, laid out by the same Taffy wrapper.
#[test]
fn regression_a_wide_card_field_takes_its_line_beside_a_half_field() {
    use runtime_layout::LayoutTree;
    const CARD_WIDTH: f32 = 340.0;
    with_test_world(|| {
        let fields_rules = runtime_core::resolve_style(&TableStyles::card_fields().into_style_application());
        let half = runtime_core::resolve_style(&TableStyles::card_field().into_style_application());
        let wide = runtime_core::resolve_style(&TableStyles::card_field().set(TableSpan::Wide).into_style_application());
        let mut layout = LayoutTree::new();
        let row = layout.new_node();
        layout.set_style(row, &fields_rules);
        let frames: Vec<_> = [&half, &wide, &half]
            .into_iter()
            .map(|rules| {
                let f = layout.new_node();
                layout.set_style(f, rules);
                layout.add_child(row, f);
                f
            })
            .collect();
        layout.compute(row, CARD_WIDTH, 800.0);
        let widths: Vec<f32> = frames.iter().map(|f| layout.frame_of(*f).width).collect();
        assert_eq!(widths, vec![CARD_WIDTH, CARD_WIDTH, CARD_WIDTH], "the wide field pushes its neighbours onto their own lines");
    });
}

/// The hairline row: no frame, the theme's border underneath, and the floor a
/// one-line record needs.
#[test]
fn card_row_is_unframed_with_a_hairline_under_it() {
    with_test_world(|| {
        let r = runtime_core::resolve_style(&TableStyles::card_row().into_style_application());
        assert!(r.border_top_width.is_none() && r.border_left_width.is_none(), "no frame");
        assert!(r.border_top_left_radius.is_none(), "no card corners");
        assert_eq!(
            r.border_bottom_color.as_ref().map(|c| c.clone().resolve()),
            Some(idea_theme::tokens().color.border().resolve()),
            "the theme's border separates the rows"
        );
        assert_eq!(r.min_height, Some(runtime_core::Tokenized::Literal(Length::Px(CARD_ROW_MIN_HEIGHT_PX))));
    });
}

/// CrewForge (want_23538e50): a cell's `text` had no line height, so it
/// computed to `line-height: normal` (about 16px at 14px) and a value
/// that wraps — a `flex` column's prose — stacked its lines with no
/// leading. The body text states its leading; a header's text is one
/// short label and keeps its own.
#[test]
fn regression_cell_text_states_a_line_height_for_wrapped_values() {
    with_test_world(|| {
        let rules = cell_text_rules(body_cell("a sentence long enough to wrap inside a flex column"));
        assert_eq!(rules.line_height.as_ref().map(|l| l.resolve()), Some(20.0));
    });
}

/// CrewForge (A7, /settings/employee-fields at 390pt): a `TableGroup` band
/// in a `scroll_x` table spans the whole table, wider than the phone, and
/// nothing held its content to the visible width — so a one-line title
/// ("States: Employment Details" + its tag) never truncated and ran under
/// the band's ⋯ (pinned to the viewport's right edge). The band's bar is
/// now capped at the scroller's viewport past the frozen columns: laid
/// out by the Taffy wrapper the native backends use, at scroll 0, the
/// actions end at the viewport's right edge and the title truncates
/// before them. The web band carries the same rules.
#[test]
fn regression_band_title_truncates_before_its_actions_in_a_phone_width_scroll_x_table() {
    use runtime_layout::{AvailableSpace, LayoutTree, MeasureFn, Size};
    const VIEWPORT: f32 = 390.0;
    const TABLE_W: f32 = 900.0;
    // The title's one-line width: far wider than the phone.
    const TITLE_W: f32 = 600.0;
    const LINE_H: f32 = 20.0;
    const ACTION_W: f32 = 32.0;
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let g = TableGroup(TableGroupProps {
            children: vec![id_row("a", &["Ana", "Lead"], true, true)],
            title: Reactive::Static("States: Employment Details".into()),
            actions: Some(runtime_core::text("+".to_string()).into_element()),
            ..Default::default()
        });
        // The band's handle, to play the scroller's viewport probe.
        let mut band = None;
        table::visit_rows(&g, |row| {
            if let Some(b) = rows::row_meta(row).and_then(|m| m.band.clone()) {
                band = Some(b.lead);
            }
        });
        let band = band.expect("the band row");
        let t = Table(TableProps {
            scroll_x: true,
            selection: Some(signal(BTreeSet::new())),
            columns: vec![TableColumn::new("name").width(160.0).pinned(ColumnPin::Left), TableColumn::new("role")],
            children: vec![row_of(vec![head_cell("Name"), head_cell("Role")]), g],
            ..Default::default()
        });
        let viewport = band.borrow().viewport.expect("a scroll_x table measures its viewport for its bands");
        viewport.set(Some(VIEWPORT));
        idea_theme::testing::commit();
        let cells: Vec<_> = any_grid_cells(t, true, false, true).into_iter().filter(|c| !is_backdrop(c)).collect();
        // header: select, name, role; band: select, band cell.
        let (bar, parts) = band_parts(cells.into_iter().nth(4).expect("the band's cell"));
        let pin = SELECT_COLUMN_WIDTH_PX;
        assert_eq!(px_of(&bar.max_width), Some(VIEWPORT - pin), "the bar is held to the visible width");
        let title_rules = runtime_core::resolve_style(&TableStyles::band_title().into_style_application());

        // scroller > content (the table's width) > [selection cell, band cell > bar].
        let mut layout = LayoutTree::new();
        let root = layout.new_node();
        let scroller = layout.new_node();
        layout.set_overflow_scroll(scroller, true);
        layout.add_child(root, scroller);
        let content = layout.new_node();
        layout.set_style(
            content,
            &runtime_core::StyleRules {
                width: Some(Tokenized::Literal(Length::Px(TABLE_W))),
                flex_direction: Some(runtime_core::FlexDirection::Row),
                ..Default::default()
            },
        );
        layout.add_child(scroller, content);
        let select = layout.new_node();
        layout.set_style(
            select,
            &runtime_core::StyleRules {
                width: Some(Tokenized::Literal(Length::Px(pin))),
                flex_shrink: Some(Tokenized::Literal(0.0)),
                ..Default::default()
            },
        );
        layout.add_child(content, select);
        let cell = layout.new_node();
        layout.set_style(
            cell,
            &runtime_core::StyleRules {
                flex_grow: Some(Tokenized::Literal(1.0)),
                flex_direction: Some(runtime_core::FlexDirection::Row),
                ..Default::default()
            },
        );
        layout.add_child(content, cell);
        // The bar's own style, sticky `left` included: the layout tree treats
        // a sticky inset as a pin threshold (the backend pins after layout),
        // so at scroll 0 the bar rests in flow past the frozen columns.
        let bar_node = layout.new_node();
        layout.set_style(bar_node, &bar);
        layout.add_child(cell, bar_node);
        let nodes: Vec<_> = parts
            .iter()
            .map(|rules| {
                let n = layout.new_node();
                layout.set_style(n, rules);
                layout.add_child(bar_node, n);
                n
            })
            .collect();
        let (lead, trail) = (nodes[0], nodes[2]);
        let title = layout.new_node();
        layout.set_style(title, &title_rules);
        let one_line: MeasureFn = Rc::new(|known: Size<Option<f32>>, avail: Size<AvailableSpace>| Size {
            width: known.width.unwrap_or(match avail.width {
                AvailableSpace::Definite(w) => TITLE_W.min(w),
                _ => TITLE_W,
            }),
            height: LINE_H,
        });
        layout.set_measure_fn(title, one_line);
        layout.add_child(lead, title);
        let action = layout.new_node();
        layout.set_intrinsic_size(action, ACTION_W, ACTION_W);
        layout.add_child(trail, action);
        layout.compute(root, VIEWPORT, 800.0);

        // Window x of a node: its frame plus its ancestors' up to the content.
        let x_in = |chain: &[runtime_layout::LayoutNode]| chain.iter().map(|n| layout.frame_of(*n).x).sum::<f32>();
        let bar_x = x_in(&[cell, bar_node]);
        let title_right = x_in(&[cell, bar_node, lead, title]) + layout.frame_of(title).width;
        let trail_left = x_in(&[cell, bar_node, trail]);
        let trail_right = trail_left + layout.frame_of(trail).width;
        assert_eq!(bar_x, pin, "the bar starts past the frozen selection column");
        assert!(trail_right <= VIEWPORT + 0.5, "the actions end inside the viewport, got {trail_right}");
        assert!(title_right <= trail_left + 0.5, "the title ends at {title_right}, under the actions at {trail_left}");
        assert!(layout.frame_of(title).width < TITLE_W, "the title truncates");
    });
}

// =========================================================================
// Per-table cell styles: `Table.styles.head_cell` / `body_cell` reach
// every cell, the ones the table adds included.
// =========================================================================

fn no_rule() -> StyleRules {
    StyleRules { border_bottom_width: Some(Tokenized::Literal(0.0)), ..Default::default() }
}

fn pad_top(px: f32) -> StyleRules {
    StyleRules { padding_top: Some(Tokenized::Literal(Length::Px(px))), ..Default::default() }
}

/// A selection table with a header, two selectable rows and a third row
/// so the rows under test are not the last one (which drops its divider).
fn selection_table(styles: TableSlotStyles, head: Vec<Element>, body: Vec<Element>) -> Element {
    let selection = signal(BTreeSet::new());
    Table(TableProps {
        selection: Some(selection),
        children: vec![
            row_of(head),
            TableRow(TableRowProps { children: body, id: Some(RowId::from("a")), selectable: true, ..Default::default() }),
            id_row("b", &["Bo", "b@x"], true, false),
        ],
        styles,
        ..Default::default()
    })
}

/// REGRESSION (idea-ui 21.1.0): a selection table's select-all cell was
/// built with default props, so `Table(styles = …head_cell(no rule))`
/// removed the rule under every head cell but that one — a short 1px
/// line stayed under the checkbox.
#[test]
fn regression_table_head_cell_override_reaches_the_select_all_cell() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let t = selection_table(
            TableSlotStyles::default().head_cell(no_rule()),
            vec![head_cell("Name"), head_cell("Email")],
            vec![body_cell("Ana"), body_cell("a@x")],
        );
        let widths: Vec<Option<f32>> = grid_cells(t)
            .into_iter()
            .map(|c| rules_of(c).border_bottom_width.as_ref().map(|w| w.resolve()))
            .collect();
        // Head row (select-all + 2 author cells) loses its rule; the body
        // rows keep the theme's divider.
        assert_eq!(&widths[..3], &[Some(0.0); 3], "every head cell, the select-all one included");
        assert_eq!(&widths[3..6], &[Some(1.0); 3], "a head override must not reach body cells");
    });
}

/// `Table.styles.body_cell` is the default for every body cell — the
/// row's selection box included — without repeating it on each
/// `TableCell`; a cell's own `styles` still wins over it.
#[test]
fn table_body_cell_override_is_every_cells_default_under_the_cells_own() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let own = TableCell(TableCellProps {
            text: Reactive::Static(Some("a@x".into())),
            styles: TableSlotStyles::default().body_cell(pad_top(7.0)),
            ..Default::default()
        });
        let t = selection_table(
            TableSlotStyles::default().body_cell(pad_top(3.0)),
            vec![head_cell("Name"), head_cell("Email")],
            vec![body_cell("Ana"), own],
        );
        let pads: Vec<Option<f32>> = grid_cells(t).into_iter().map(|c| px_of(&rules_of(c).padding_top)).collect();
        assert_ne!(pads[0], Some(3.0), "a body override must not reach head cells");
        assert_eq!(&pads[3..6], &[Some(3.0), Some(3.0), Some(7.0)], "select box, plain cell, cell's own override");
        assert_eq!(&pads[6..9], &[Some(3.0); 3]);
    });
}

/// The table's override sits UNDER the geometry it computes for a cell:
/// a sized column keeps its width when the override sets one too.
#[test]
fn table_cell_override_does_not_beat_table_geometry() {
    with_test_world(|| {
        idea_theme::theme::install_idea_theme(crate::light_theme());
        let wide = StyleRules { width: Some(Tokenized::Literal(Length::Px(500.0))), ..Default::default() };
        let t = selection_table(
            TableSlotStyles::default().body_cell(wide),
            vec![head_cell("Name"), head_cell("Email")],
            vec![body_cell("Ana"), body_cell("a@x")],
        );
        let select_box = grid_cells(t).into_iter().nth(3).unwrap();
        assert_eq!(px_of(&rules_of(select_box).width), Some(SELECT_COLUMN_WIDTH_PX));
    });
}

/// CrewForge: `drag_from_row` on a plain table adds no grip; every body
/// cell starts the row's drag, composed over the row's own click — a
/// press that moves picks the row up (and clicks nothing), a still press
/// clicks.
#[test]
fn drag_from_row_drags_a_plain_row_from_its_cells_and_keeps_its_click() {
    use runtime_core::{TouchEvent, TouchId, TouchPhase, TouchPoint};
    with_test_world(|| {
        let clicks = Rc::new(Cell::new(0u32));
        let starts: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
        let (c, s) = (clicks.clone(), starts.clone());
        let t = Table(TableProps {
            on_reorder: Some(Rc::new(|_, _| {})),
            drag_from_row: true,
            on_row_drag_start: Some(Rc::new(move |k| s.borrow_mut().push(k))),
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("Role")]),
                TableRow(TableRowProps {
                    children: vec![text_of("Ana"), text_of("Lead")],
                    id: Some(RowId::from("a")),
                    draggable: true,
                    on_row_click: Some(Rc::new(move || c.set(c.get() + 1))),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        });
        let mut cells: Vec<Element> = grid_cells(t).into_iter().filter(|c| !is_backdrop(c)).collect();
        assert_eq!(cells.len(), 4, "no grip column: two head cells, two body cells");
        let role = view_prim(cells.remove(3)).on_touch.expect("a body cell takes the row's drag");
        let ev = |phase, x: f32, t_ms: u64| TouchEvent {
            id: TouchId(1),
            phase,
            position: TouchPoint::new(x, 10.0),
            window_position: TouchPoint::new(x, 10.0),
            timestamp_ns: t_ms * 1_000_000,
            force: None,
        };

        role(&ev(TouchPhase::Began, 10.0, 0));
        role(&ev(TouchPhase::Ended, 10.0, 60));
        assert_eq!(clicks.get(), 1, "a still press clicks the row");
        assert!(starts.borrow().is_empty());

        role(&ev(TouchPhase::Began, 10.0, 1_000));
        role(&ev(TouchPhase::Moved, 40.0, 1_016));
        assert_eq!(*starts.borrow(), vec![0], "a press that moves picks the row up");
        role(&ev(TouchPhase::Ended, 40.0, 1_032));
        assert_eq!(clicks.get(), 1, "and clicks nothing");
    });
}

/// REGRESSION (CrewForge): `drag_from_row` without `on_reorder` panicked, so
/// a table whose reordering is off while it is sorted another way crashed
/// the app. The rows are plain rows: no grip, nothing to drag, and a press
/// is the row's click.
#[test]
fn regression_drag_from_row_without_on_reorder_is_a_plain_table() {
    use runtime_core::{TouchEvent, TouchId, TouchPhase, TouchPoint};
    with_test_world(|| {
        let clicks = Rc::new(Cell::new(0u32));
        let c = clicks.clone();
        let t = Table(TableProps {
            drag_from_row: true,
            children: vec![
                row_of(vec![head_cell("Name"), head_cell("Role")]),
                TableRow(TableRowProps {
                    children: vec![text_of("Ana"), text_of("Lead")],
                    id: Some(RowId::from("a")),
                    on_row_click: Some(Rc::new(move || c.set(c.get() + 1))),
                    ..Default::default()
                }),
            ],
            ..Default::default()
        });
        let mut cells: Vec<Element> = grid_cells(t).into_iter().filter(|c| !is_backdrop(c)).collect();
        assert_eq!(cells.len(), 4, "no grip column");
        let ev = |phase, x: f32, t_ms: u64| TouchEvent {
            id: TouchId(1),
            phase,
            position: TouchPoint::new(x, 10.0),
            window_position: TouchPoint::new(x, 10.0),
            timestamp_ns: t_ms * 1_000_000,
            force: None,
        };
        if let Some(role) = view_prim(cells.remove(3)).on_touch {
            role(&ev(TouchPhase::Began, 10.0, 0));
            role(&ev(TouchPhase::Moved, 40.0, 16));
            role(&ev(TouchPhase::Ended, 40.0, 32));
        }
    });
}

/// CrewForge: an app with white framed tables on a grey page had no one
/// place to set a framed table's fill. A restyle of the frozen cells
/// beat the row tones (restyle compounds land after the sheet's), so a
/// toned row lost its tint on its frozen cells. A framed table now reads
/// `color-table-surface` for its frame, frozen cells, the rows behind a
/// drag, and its cards; a plain table keeps `color-surface` (it has no
/// fill of its own); and a row's tone, its footer and its hover still
/// win on a frozen cell.
#[test]
fn regression_a_framed_table_fills_from_its_own_token_under_the_row_tones() {
    with_test_world(|| {
        let bg = |app: runtime_core::StyleApplication| bg_token(&runtime_core::resolve_style(&app));
        let cell = || TableStyles::body_cell().into_style_application();
        let plain = || cell().with("variant", "plain");

        assert_eq!(bg(TableStyles::frame().into_style_application()).as_deref(), Some("color-table-surface"));
        assert_eq!(bg(TableStyles::card().into_style_application()).as_deref(), Some("color-table-surface"));
        for pin in ["left", "right"] {
            let frozen = cell().with("pinned", pin).with("row_hovered", "off");
            assert_eq!(bg(frozen.clone()).as_deref(), Some("color-table-surface"), "framed {pin}");
            let plain_frozen = plain().with("pinned", pin).with("row_hovered", "off");
            assert_eq!(bg(plain_frozen.clone()).as_deref(), Some("color-surface"), "plain {pin}");
            for frozen in [frozen, plain_frozen] {
                assert_eq!(
                    bg(frozen.clone().with("tone", "highlight")).as_deref(),
                    Some("color-table-row-highlight"),
                    "a toned row keeps its tint on its frozen cells"
                );
                assert_eq!(bg(frozen.clone().with("section", "foot")).as_deref(), Some("color-table-header"));
                assert_eq!(bg(frozen.with("row_hovered", "on")).as_deref(), Some("color-surface-alt"));
            }
        }
        let behind = |app: runtime_core::StyleApplication| bg(app.with("drag", "behind").with("row_hovered", "off"));
        assert_eq!(behind(cell()).as_deref(), Some("color-table-surface"));
        assert_eq!(behind(plain()).as_deref(), Some("color-surface"));
    });
}

/// CrewForge: a read-only `ScreenTable` wanted the hover tint without
/// clickable rows, and could only get it by picking `row_hovered` by
/// string through `map_cell_style`. `highlight_on_hover` gives each cell
/// the shared hover reporter and the tint, with no tap and no pointer.
#[test]
fn highlight_on_hover_row_tints_without_becoming_clickable() {
    with_test_world(|| {
        let row = TableRow(TableRowProps {
            children: vec![body_cell("a"), body_cell("b")],
            highlight_on_hover: true,
            ..Default::default()
        });
        for cell in row_cells(row) {
            let P::View { on_hover, on_touch, style, .. } = classify(cell) else {
                panic!("native cell must classify as a View");
            };
            assert!(on_hover, "each cell reports hover into the shared row flag");
            assert!(!on_touch, "no tap: the row is not clickable");
            let style = style.expect("the cell keeps a style");
            assert!(style.is_reactive(), "the tint follows the hover flag");
            let rules = runtime_core::resolve_style(&style.application());
            assert_ne!(rules.cursor, Some(Cursor::Pointer), "no pointer cursor");
        }
        let plain = TableRow(TableRowProps { children: vec![body_cell("a")], ..Default::default() });
        for cell in row_cells(plain) {
            let P::View { on_hover, .. } = classify(cell) else { panic!("a View") };
            assert!(!on_hover, "a plain row reports no hover");
        }
    });
}
