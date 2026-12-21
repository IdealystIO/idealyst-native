//! `Pagination` — a windowed page selector (‹ 1 … 4 5 6 … 20 ›).
//!
//! ```ignore
//! let page = signal(1usize);
//! ui! {
//!     Pagination(
//!         page = page,
//!         total = 20,
//!         on_change = move |p: usize| page.set(p),
//!     )
//! }
//! ```
//!
//! Controlled — `page` (1-based) is the source of truth, `on_change`
//! fires with the requested page. For large `total` the middle
//! collapses to ellipses around the current page; first and last are
//! always shown.
//!
//! The ‹ › steppers are glyph-only, so they carry accessible names
//! (`previous_label` / `next_label`, defaulting to the installed
//! [`UiLabels`](crate::UiLabels)). The current page's cell carries
//! `AccessibilityTraits::CURRENT` (web `aria-current="page"`), so assistive
//! tech hears which page is open.
//!
//! On phones every page number and stepper is at least
//! [`MIN_TOUCH_TARGET_PX`](crate::touch::MIN_TOUCH_TARGET_PX) square (the
//! kit's tap-target floor, [`crate::touch`]), the cells touch (a gap
//! would be a dead strip between two targets), and the window narrows to
//! the current page alone between first and last (‹ 1 … 5 … 20 ›, at most
//! five pages without ellipses), so the row stays 308 px wide at most and
//! fits a 360 px phone with its margins. From
//! `touch::touch_target_release()` up (`Md` by default) the cells are
//! 32 px with a gap, and the window shows the pages either side of the
//! current one (‹ 1 … 4 5 6 … 20 ›, at most seven without ellipses).

use std::rc::Rc;

use runtime_core::{
    component, component_styles, ui, AlignItems, Color, Cursor, Element, FlexDirection, FontScale, FontWeight,
    IdealystSchema, IntoElement, JustifyContent, Length, Reactive, Signal, SlotRestyle, StyleRules, TextAlign, Tokenized,
};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Pagination`].
    pub Pagination<IdeaThemeRef> {
        /// The cells in a row. No gap while the phone floor is on, `xs`
        /// from its release (`row_gap`).
        slot row {
            extend(row_gap)
            base(_t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
            }
        }

        /// A page number, and the ellipsis between runs of them. Floored at
        /// the phone tap target like `nav` (`compact_touch_target`): 44
        /// square through the `Sm` band, 32 from `Md` up.
        slot button {
            extend(compact_touch_target)
            base(t) {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                height: COMPACT_PX,
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.md(),
                background: Color("transparent".into()),
                color: t.color.text(),
                font_size: t.typography.body_sm_size(),
                font_scale: FontScale::Max(LABEL_SCALE_MAX),
                font_weight: FontWeight::Medium,
                text_align: TextAlign::Center,
                cursor: Cursor::Pointer,
            }
            variant active {
                #[default]
                off(_t) {}
                on(t) {
                    background: t.intent.primary.solid_bg(),
                    color: t.intent.primary.solid_text(),
                }
            }
            state hovered(t) { background: t.color.surface_alt() }
            // Focus mirrors hover (surface wash) — replaces the native macOS ring.
            state focused(t) { background: t.color.surface_alt() }
            state disabled(_t) { opacity: 0.4 }
            transitions { background: 120ms EaseOut, color: 120ms EaseOut }
        }

        /// The text of a page button or a ‹ › stepper: its color, size and
        /// weight, on the text itself. Native text inherits nothing from
        /// the pressable around it, so the `button` / `nav` slots' font
        /// facets reach only web's cascade (and the ellipsis, which is a
        /// `button`-styled text).
        slot label {
            base(t) {
                color: t.color.text(),
                font_size: t.typography.body_sm_size(),
                font_scale: FontScale::Max(LABEL_SCALE_MAX),
                font_weight: FontWeight::Medium,
            }
            variant active {
                #[default]
                off(_t) {}
                on(t) { color: t.intent.primary.solid_text() }
            }
            transitions { color: 120ms EaseOut }
        }

        /// The ‹ › steppers: the page button's look and floor
        /// (`compact_touch_target`). Their own slot, so an app can restyle
        /// the steppers apart from the page numbers.
        slot nav {
            extend(compact_touch_target)
            base(t) {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                height: COMPACT_PX,
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.md(),
                background: Color("transparent".into()),
                color: t.color.text(),
                font_size: t.typography.body_sm_size(),
                font_scale: FontScale::Max(LABEL_SCALE_MAX),
                font_weight: FontWeight::Medium,
                text_align: TextAlign::Center,
                cursor: Cursor::Pointer,
            }
            state hovered(t) { background: t.color.surface_alt() }
            state focused(t) { background: t.color.surface_alt() }
            state disabled(_t) { opacity: 0.4 }
            transitions { background: 120ms EaseOut, color: 120ms EaseOut }
        }
    }
}

/// How far a page number grows with the OS text size: 1.5× keeps the
/// label inside the 32px button (13px grows to 19.5).
const LABEL_SCALE_MAX: f32 = 1.5;

/// A cell's square side from the floor's release up: the page numbers'
/// and steppers' `height` and `min_width`.
const COMPACT_PX: f32 = 32.0;

/// The `button` and `nav` slots' phone floor: `touch_target` (44 min
/// square on phones, `auto` from its release breakpoint), then the compact
/// `min_width` restored over that release. `auto` would let a one-digit
/// page or the ‹ glyph shrink its cell below the others.
///
/// Set here and not in a slot's `base` block or an arm: an arm outranks
/// the breakpoint overlay that releases the floor, so it would hold at
/// every width.
fn compact_touch_target(s: &mut SlotRestyle<'_, PaginationStyles>) {
    crate::touch::touch_target(s);
    s.breakpoint(crate::touch::touch_target_release(), |_| StyleRules {
        min_width: Some(Tokenized::Literal(Length::Px(COMPACT_PX))),
        ..Default::default()
    });
}

/// The row's gap: none while the phone floor is on, where every cell is
/// already a full tap target and a gap would be a dead strip between two
/// of them (and room the row doesn't have); `xs` from the floor's release.
fn row_gap(s: &mut SlotRestyle<'_, PaginationStyles>) {
    s.base(|_| StyleRules { gap: Some(Tokenized::Literal(Length::Px(0.0))), ..Default::default() });
    s.breakpoint(crate::touch::touch_target_release(), |t| StyleRules {
        gap: Some(t.spacing.xs()),
        ..Default::default()
    });
}

/// How many page numbers a row shows: up to `full` pages all show;
/// above that, the first, the last, and `around` pages either side of
/// the current one, with an ellipsis for each gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    full: usize,
    around: usize,
}

/// From the floor's release up: ‹ 1 … 4 5 6 … 20 ›, nine cells at most.
const WINDOW_WIDE: Window = Window { full: 7, around: 1 };

/// While the phone floor is on: ‹ 1 … 5 … 20 ›, seven cells at most, so
/// seven 44 px cells (308 px) fit a 360 px phone with its margins.
const WINDOW_PHONE: Window = Window { full: 5, around: 0 };

/// The window for the current width: [`WINDOW_PHONE`] below the floor's
/// release, where every cell is a full tap target, [`WINDOW_WIDE`] from it.
/// TRACKED (reads the viewport's breakpoint).
fn window_now() -> Window {
    match runtime_core::current_breakpoint().get().is_at_least(crate::touch::touch_target_release()) {
        true => WINDOW_WIDE,
        false => WINDOW_PHONE,
    }
}

// Reactive-by-default: `#[props]` wraps the scalar `total` → `Reactive<usize>`;
// `page` (`Signal`) and `on_change` (Rc handler) are auto-skipped. `total`
// drives the windowed cell STRUCTURE (built imperatively in `build_row`); it's
// snapshotted at build — see the TODO in the body.
#[runtime_core::props(styles = PaginationStyles)]
#[derive(IdealystSchema)]
pub struct PaginationProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Current page, 1-based. The host owns the signal.
    pub page: Signal<usize>,
    /// Total number of pages (>= 1).
    #[schema(constraint = ">= 1 (clamped)")]
    #[prop(example = 10)]
    pub total: usize,
    /// Fires with the requested page when the user navigates.
    pub on_change: Rc<dyn Fn(usize)>,
    /// Accessible name of the ‹ stepper — what a screen reader announces
    /// and what a robot finds it by. Defaults to the installed
    /// [`UiLabels::previous_page`](crate::UiLabels::previous_page).
    #[prop(static)]
    pub previous_label: String,
    /// Accessible name of the › stepper. Defaults to the installed
    /// [`UiLabels::next_page`](crate::UiLabels::next_page).
    #[prop(static)]
    pub next_label: String,
}

/// The ‹ stepper's accessible name in English.
pub const PREVIOUS_PAGE_LABEL: &str = crate::labels::EN_PREVIOUS_PAGE;
/// The › stepper's accessible name in English.
pub const NEXT_PAGE_LABEL: &str = crate::labels::EN_NEXT_PAGE;

impl Default for PaginationProps {
    fn default() -> Self {
        Self {
            test_id: None,
            page: runtime_core::signal(1),
            total: Reactive::Static(1),
            on_change: Rc::new(|_| {}),
            previous_label: crate::labels::ui_labels().previous_page.clone(),
            next_label: crate::labels::ui_labels().next_page.clone(),
            styles: Default::default(),
        }
    }
}

/// The page cells to render: `Some(n)` = a page button, `None` = an
/// ellipsis gap. First + last always present; `window` says how many
/// pages surround `current`.
fn cells(current: usize, total: usize, window: Window) -> Vec<Option<usize>> {
    if total <= window.full {
        return (1..=total).map(Some).collect();
    }
    let mut pages: Vec<usize> = Vec::new();
    let lo = current.saturating_sub(window.around).max(2);
    let hi = (current + window.around).min(total - 1);
    pages.push(1);
    for p in lo..=hi {
        pages.push(p);
    }
    pages.push(total);
    pages.dedup();

    // Insert ellipsis markers where there's a numeric gap > 1.
    let mut out: Vec<Option<usize>> = Vec::with_capacity(pages.len() + 2);
    for (i, &p) in pages.iter().enumerate() {
        if i > 0 && p - pages[i - 1] > 1 {
            out.push(None);
        }
        out.push(Some(p));
    }
    out
}

/// A ‹ / › stepper: `target` is the page it moves to, `None` at either
/// end (disabled). Named by `label` — the glyph alone says nothing to a
/// screen reader.
fn nav_button(
    glyph: &str,
    label: &str,
    target: Option<usize>,
    on_change: Rc<dyn Fn(usize)>,
    styles: &PaginationSlotStyles,
) -> Element {
    let disabled = target.is_none();
    let glyph = runtime_core::text(glyph.to_string())
        .with_style(PaginationStyles::label().overridden(styles.label.as_ref()))
        .into_element();
    let b = runtime_core::pressable(vec![glyph], move || {
        if let Some(t) = target {
            (on_change)(t);
        }
    })
    .with_style(PaginationStyles::nav().overridden(styles.nav.as_ref()))
    .a11y_label(label.to_string());
    let b = if disabled { b.disabled(true) } else { b };
    b.into_element()
}

/// One windowed cell: `Some(n)` a page button (active when it is
/// `current`), `None` an ellipsis.
fn page_cell(cell: Option<usize>, current: usize, on_change: Rc<dyn Fn(usize)>, styles: &PaginationSlotStyles) -> Element {
    match cell {
        Some(n) => {
            // `active` is baked from `current` (this row is rebuilt per
            // page change), not read reactively — no per-cell closure.
            let active = PaginationActive::from(current == n);
            let label = runtime_core::text(n.to_string())
                .with_style(PaginationStyles::label().set(active).overridden(styles.label.as_ref()))
                .into_element();
            let style = PaginationStyles::button().set(active).overridden(styles.button.as_ref());
            let cell = runtime_core::pressable(vec![label], move || (on_change)(n)).with_style(style);
            // The current page is `CURRENT` (web `aria-current="page"`,
            // selected natively), so assistive tech hears which page is
            // open, not only sees the fill.
            let cell = match current == n {
                true => cell.a11y_traits(runtime_core::accessibility::AccessibilityTraits::CURRENT),
                false => cell,
            };
            cell.into_element()
        }
        // The ellipsis takes a cell's box and a label's ink, as a page
        // number does: a bare text can't center its glyph in the floored
        // cell on native backends, where text takes no flex alignment.
        None => {
            let cell = PaginationStyles::button().overridden(styles.button.as_ref());
            let ink = PaginationStyles::label().overridden(styles.label.as_ref());
            let gap = "\u{2026}".to_string();
            ui! { view(style = cell) { text(style = ink) { gap } } }
        }
    }
}

/// Renders prev/next chevrons around a windowed run of page buttons,
/// collapsing the middle to ellipses for large `total`. The button
/// matching `page` is marked active; navigation fires `on_change`.
///
/// The whole row is rebuilt through [`switch`](runtime_core::switch) keyed
/// on `(page, total, window)`, the window following the viewport's
/// breakpoint (see the module docs). A `#[component]` body builds **once**, so computing
/// the prev/next targets and the windowed cell list from a single
/// `page.get()` snapshot froze the arrows (they always fired the initial ±1
/// and the window never slid — only the fine-grained active-highlight
/// updated). `switch` re-runs the builder with the live page and page count
/// on every change, so the targets, the sliding window, and the highlight
/// all stay correct.
#[component]
pub fn Pagination(props: PaginationProps) -> Element {
    let test_id = props.test_id;
    let page = props.page;
    let total = props.total.clone();
    let parts = RowParts {
        on_change: props.on_change.clone(),
        styles: props.styles.clone(),
        previous_label: props.previous_label.clone(),
        next_label: props.next_label.clone(),
    };
    // A direct `switch`, not a `ui!` `match`: the row has ONE shape, rebuilt
    // whenever its derived key changes. `ui!` has no keyed-rebuild form —
    // the equivalent would be a single-arm `match (page.get(), …) { k => … }`,
    // which is this call in disguise.
    // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape
    runtime_core::switch(
        move || (page.get(), total.get().max(1), window_now()),
        move |&(current, total, window)| crate::testing::tag(build_row(current, total, window, parts.clone()), test_id),
    )
}

/// Build the pagination row for a concrete `current` page. Called fresh by
/// `switch` on every page, page-count or window change, so all derived
/// values (nav targets, the windowed cells, the active mark) are computed
/// live.
fn build_row(current: usize, total: usize, window: Window, row: RowParts) -> Element {
    let RowParts { on_change, styles, previous_label, next_label } = row;
    let prev_target = if current > 1 { Some(current - 1) } else { None };
    let next_target = if current < total { Some(current + 1) } else { None };
    let row_style = PaginationStyles::row().overridden(styles.row.as_ref());
    let shown = cells(current, total, window);
    ui! {
        view(style = row_style) {
            nav_button("\u{2039}", &previous_label, prev_target, on_change.clone(), &styles)
            for cell in shown {
                page_cell(cell, current, on_change.clone(), &styles)
            }
            nav_button("\u{203A}", &next_label, next_target, on_change.clone(), &styles)
        }
    }
}

/// What every rebuild of the row reuses: the handler, the instance's slot
/// overrides and the steppers' names.
#[derive(Clone)]
struct RowParts {
    on_change: Rc<dyn Fn(usize)>,
    styles: PaginationSlotStyles,
    previous_label: String,
    next_label: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::cells;
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;

    /// REGRESSION: the row must be REACTIVE on `page` so the prev/next arrows
    /// (and the windowed cells) recompute as the page changes. The original
    /// built the row once in the component body, freezing the nav targets —
    /// `›` advanced one page then stuck. A reactive `switch` fixes it, so
    /// `Pagination` must build a reactive node, not a static `View` row.
    /// (The switch root is opaque to build-tree introspection — a `Dyn`
    /// hole — so `classify` maps it to `P::Other`, which is exactly what
    /// distinguishes it from the buggy static `P::View`.)
    #[test]
    fn pagination_is_reactive_switch_not_static_row() {
        with_test_world(|| {
            let el = Pagination(PaginationProps {
                page: runtime_core::signal(3),
                total: Reactive::Static(20),
                on_change: Rc::new(|_| {}),
                ..Default::default()
            });
            let p = classify(el);
            assert!(
                !matches!(p, P::View { .. }),
                "Pagination must not build a static View row (the arrows would freeze)",
            );
            assert!(
                matches!(p, P::Other(_)),
                "Pagination must rebuild reactively via switch (else the arrows freeze)",
            );
    });
    }

    /// The resolved style of the one text inside a pressable cell.
    fn cell_text_style(el: Element) -> Rc<runtime_core::StyleRules> {
        let P::Pressable { mut children, .. } = classify(el) else { panic!("a cell is a pressable") };
        assert_eq!(children.len(), 1, "a cell holds one text");
        match classify(children.remove(0)) {
            P::Text { style: Some(crate::test_support::TStyle::App(app)), .. } => runtime_core::resolve_style(&app),
            _ => panic!("the cell's text must carry its own style"),
        }
    }

    /// REGRESSION (#2836): a page number and a ‹ › glyph were bare `text`
    /// inside a styled pressable. Only web's cascade carries the
    /// pressable's color, size and weight to its text, so on iOS and
    /// Android the numbers drew at the platform default size and the
    /// active page lost its on-fill color on the primary fill. The text
    /// must carry its own style.
    #[test]
    fn regression_page_and_stepper_text_carry_their_own_style() {
        with_test_world(|| {
            crate::theme::install_idea_theme(crate::theme::light_theme());
            let styles = PaginationSlotStyles::default();
            let on_change: Rc<dyn Fn(usize)> = Rc::new(|_| {});
            let idle = cell_text_style(page_cell(Some(2), 3, on_change.clone(), &styles));
            let active = cell_text_style(page_cell(Some(3), 3, on_change.clone(), &styles));
            let nav = cell_text_style(nav_button("\u{203A}", "Next", Some(4), on_change, &styles));
            for (what, s) in [("page", &idle), ("active page", &active), ("stepper", &nav)] {
                assert!(s.font_size.is_some(), "the {what} text carries its own size");
                assert_eq!(s.font_weight, Some(FontWeight::Medium), "the {what} text carries its own weight");
                assert!(s.color.is_some(), "the {what} text carries its own color");
            }
            let ink = |s: &runtime_core::StyleRules| s.color.clone().map(|c| c.resolve().0.to_ascii_lowercase());
            assert_ne!(ink(&idle), ink(&active), "the active page's text takes the on-fill color");
        });
    }

    /// LumiTask #3778: at 390 the page numbers measured 32 × 32, under the
    /// 44 pt phone floor the ‹ › steppers beside them already met. Page
    /// numbers (and the ellipsis cells between them) now take the steppers'
    /// floor: 44 square through the `Sm` band, back to the compact 32 at
    /// `Md`. The row drops its gap while the floor is on.
    #[test]
    fn regression_3778_page_numbers_meet_the_touch_floor_on_phones_only() {
        use crate::touch::MIN_TOUCH_TARGET_PX;
        fn at(app: &runtime_core::StyleApplication, overlays: &[&'static str]) -> Rc<StyleRules> {
            runtime_core::resolve_style(&overlays.iter().fold(app.clone(), |a, axis| a.with(*axis, "on")))
        }
        let min = |r: &StyleRules| (r.min_width.as_ref().map(|t| t.resolve()), r.min_height.as_ref().map(|t| t.resolve()));
        with_test_world(|| {
            crate::theme::install_idea_theme(crate::theme::light_theme());
            let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
            let compact = Some(Length::Px(COMPACT_PX));
            for (what, app) in [
                ("page", PaginationStyles::button().into_style_application()),
                ("current page", PaginationStyles::button().set(PaginationActive::On).into_style_application()),
                ("stepper", PaginationStyles::nav().into_style_application()),
            ] {
                assert_eq!(min(&at(&app, &[])), (floor, floor), "{what} at Xs");
                assert_eq!(min(&at(&app, &["__bp_sm"])), (floor, floor), "{what} at Sm");
                let wide = at(&app, &["__bp_sm", "__bp_md"]);
                assert_eq!(min(&wide), (compact, Some(Length::Auto)), "{what} at Md");
                assert_eq!(wide.height.as_ref().map(|t| t.resolve()), compact, "{what} is 32 tall at Md");
            }
            let row = PaginationStyles::row().into_style_application();
            let gap = |r: &StyleRules| r.gap.as_ref().map(|t| t.resolve());
            assert_eq!(gap(&at(&row, &[])), Some(Length::Px(0.0)), "phone cells touch");
            let xs = idea_theme::tokens().spacing.xs().resolve();
            assert_eq!(gap(&at(&row, &["__bp_sm", "__bp_md"])), Some(xs), "the gap is back at Md");
        });
    }

    /// LumiTask #3778: with every cell 44 square and touching, the phone
    /// window keeps the row at seven cells (‹ 1 … 10 … 20 ›, or five pages
    /// and the steppers), 308 px, inside a 360 px phone less a 16 px
    /// margin each side. The wide window is unchanged.
    #[test]
    fn regression_3778_phone_window_fits_a_small_phone() {
        use crate::touch::MIN_TOUCH_TARGET_PX;
        /// A 360 px phone (the narrowest common Android width) less a
        /// 16 px page margin each side.
        const SMALL_PHONE_ROW_PX: f32 = 360.0 - 2.0 * 16.0;
        const STEPPERS: usize = 2;
        with_test_world(|| {
            assert_eq!(cells(10, 20, WINDOW_PHONE), vec![Some(1), None, Some(10), None, Some(20)]);
            assert_eq!(cells(1, 20, WINDOW_PHONE), vec![Some(1), None, Some(20)]);
            assert_eq!(cells(2, 20, WINDOW_PHONE), vec![Some(1), Some(2), None, Some(20)]);
            assert_eq!(cells(20, 20, WINDOW_PHONE), vec![Some(1), None, Some(20)]);
            assert_eq!(cells(3, 5, WINDOW_PHONE), vec![Some(1), Some(2), Some(3), Some(4), Some(5)]);
            for total in 1..=60 {
                for current in 1..=total {
                    let row = cells(current, total, WINDOW_PHONE);
                    assert!(row.contains(&Some(current)), "page {current} of {total} shows the current page");
                    let width = (row.len() + STEPPERS) as f32 * MIN_TOUCH_TARGET_PX;
                    assert!(width <= SMALL_PHONE_ROW_PX, "page {current} of {total}: {width} px");
                }
            }
        });
    }

    #[test]
    fn small_total_shows_every_page_no_ellipsis() {
        with_test_world(|| {
            assert_eq!(
                cells(1, 5, WINDOW_WIDE),
                vec![Some(1), Some(2), Some(3), Some(4), Some(5)]
            );
            assert!(cells(3, 7, WINDOW_WIDE).iter().all(|c| c.is_some()));
    });
    }

    #[test]
    fn first_and_last_always_present() {
        with_test_world(|| {
            let c = cells(10, 20, WINDOW_WIDE);
            assert_eq!(c.first(), Some(&Some(1)));
            assert_eq!(c.last(), Some(&Some(20)));
            assert!(c.contains(&Some(10)), "current page present");
    });
    }

    #[test]
    fn middle_collapses_to_ellipses_around_current() {
        with_test_world(|| {
            // current=10/20 → 1 … 9 10 11 … 20
            assert_eq!(
                cells(10, 20, WINDOW_WIDE),
                vec![Some(1), None, Some(9), Some(10), Some(11), None, Some(20)]
            );
    });
    }

    #[test]
    fn near_start_has_only_trailing_ellipsis() {
        with_test_world(|| {
            // current=2/20 → 1 2 3 … 20
            assert_eq!(cells(2, 20, WINDOW_WIDE), vec![Some(1), Some(2), Some(3), None, Some(20)]);
    });
    }

    #[test]
    fn near_end_has_only_leading_ellipsis() {
        with_test_world(|| {
            // current=19/20 → 1 … 18 19 20
            assert_eq!(cells(19, 20, WINDOW_WIDE), vec![Some(1), None, Some(18), Some(19), Some(20)]);
    });
    }
}
