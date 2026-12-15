//! `Calendar` / `RangeCalendar` — inline month-grid date selection.
//!
//! ```ignore
//! let picked: Signal<Option<CivilDate>> = signal(None);
//! ui! {
//!     Calendar(
//!         value = picked,
//!         on_change = move |d: CivilDate| picked.set(Some(d)),
//!         min = CivilDate::new(2026, 1, 1),
//!     )
//! }
//! ```
//!
//! Both components render the same chrome: a header (prev / title /
//! next), a Mon–Sun column row, and a fixed 6-week day grid (stable
//! height across months; adjacent-month days render muted and are
//! pickable). Pressing the title zooms out — Days → Months → Years —
//! and picking a month/year zooms back in, so reaching a birth year
//! never takes sixty clicks.
//!
//! `RangeCalendar` selects a `(start, end)` pair: the first press
//! anchors a pending start (shown selected), the second commits the
//! pair ordered chronologically and fires `on_change`.
//!
//! Selection state lives in the host's signal (controlled, like
//! `Select`); the visible month is component-local. Reactivity: the
//! grid REBUILDS only when the visible month / zoom / min / max
//! change ([`switch`] keyed on exactly that tuple); a selection change
//! only re-resolves the affected cells' styles (each cell's style
//! closure reads the selection live).

use std::rc::Rc;

use runtime_core::{
    component, component_styles, effect, pressable, signal, text, ui, view, AlignItems, Color, Cursor,
    Element, FillRule, FlexDirection, FontScale, FontWeight, IconData, IdealystSchema, IntoElement, JustifyContent, Length,
    Reactive, Signal, TextAlign,
};

use crate::theme::IdeaThemeRef;

use crate::variant;
use idea_theme::extensible::tone;

use crate::components::icon_button::{IconButton, IconButtonSize};
use crate::date::{CivilDate, DateLabels, Weekday};

/// How far the grid's numerals and weekday headings grow with the OS text
/// size: the 36px cells of a seven-column grid hold body text up to 1.3×.
const GRID_SCALE_MAX: f32 = 1.3;

component_styles! {
    /// The styled sections of [`Calendar`] and [`RangeCalendar`] (and of
    /// the date pickers' popup calendars). The `day` cell styles one grid
    /// cell across composable axes: `sel` (selection/range role), `today`
    /// and `blocked`; cells are fixed 36×36 so the grid is stable across
    /// months and the range band reads as one row (the `mid` arm squares
    /// its corners).
    pub Calendar<IdeaThemeRef> {
        /// The container — border off (`framed: off`) when embedded in a
        /// popup panel that already draws chrome.
        slot panel {
            base(t) {
                background: t.color.surface(),
                flex_direction: FlexDirection::Column,
                gap: t.spacing.xs(),
                padding: t.spacing.sm(),
                border_radius: t.radius.md(),
                // Hug by size, not an `align_self`, so the parent's alignment
                // places the panel.
                width: Length::FitContent,
                height: Length::FitContent,
            }
            // `framed` — standalone (inline) calendars draw their own border;
            // popup embeddings turn it off (the menu panel already has one).
            variant framed {
                #[default]
                on(t) {
                    border_width: 1.0,
                    border_color: t.color.border(),
                }
                off(_t) {}
            }
        }

        /// The prev / title / next row.
        slot header {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                gap: t.spacing.xs(),
            }
        }

        /// The pressable month/year title in the header — opens the month/year
        /// picker view. Styled like a quiet button.
        slot title {
            base(t) {
                background: Color("transparent".into()),
                color: t.color.text(),
                font_size: t.typography.body_size(),
                font_weight: FontWeight::SemiBold,
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.sm(),
                cursor: Cursor::Pointer,
            }
            state hovered(t) {
                background: t.color.surface_alt(),
            }
            transitions { background: 150ms EaseOut }
        }

        /// A weekday column heading.
        slot weekday {
            base(t) {
                width: 36.0,
                color: t.color.text_muted(),
                font_size: t.typography.body_sm_size(),
                font_scale: FontScale::Max(GRID_SCALE_MAX),
                font_weight: FontWeight::Medium,
                text_align: TextAlign::Center,
            }
        }

        /// One row of cells.
        slot week_row {
            base(_t) {
                flex_direction: FlexDirection::Row,
            }
        }

        /// The day cell is the BOX — fill, ring, radius. Its numeral's colour
        /// and size are on the numeral (the `day_label` slot), not here: a
        /// `color` on a container reaches a text child through CSS inheritance
        /// on web and through nothing at all on UIKit, where a `UILabel` draws
        /// its own `textColor` whatever its superview says. Measured on an
        /// iPhone 17 Pro Max simulator: the selected day's solid fill kept a
        /// dark numeral. `Button` splits the same way (its `label` slot).
        slot day {
            base(t) {
                width: 36.0,
                height: 36.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: t.radius.sm(),
                background: Color("transparent".into()),
                cursor: Cursor::Pointer,
            }
            // Selection / range role of the cell.
            variant sel {
                #[default]
                off(_t) {}
                // The single selection, or a range endpoint.
                on(t) {
                    background: t.intent.primary.solid_bg(),
                }
                // Interior of a selected range: soft wash, squared corners so
                // consecutive cells read as one band.
                mid(t) {
                    background: t.intent.primary.soft_bg(),
                    border_radius: Length::Px(0.0),
                }
            }
            variant today {
                #[default]
                off(_t) {}
                // Quiet marker that composes under every `sel` arm: a ring, not
                // a fill, so "today + selected" still reads as selected.
                on(t) {
                    border_width: 1.0,
                    border_color: t.intent.primary.fg(),
                }
            }
            // Un-pickable (min/max/disabled-fn). Rendered as a plain view (no
            // press handler), so this is a variant, not a pressed-state overlay.
            variant blocked {
                #[default]
                off(_t) {}
                on(_t) {
                    opacity: 0.35,
                    cursor: Cursor::Default,
                }
            }
            state hovered(t) {
                background: t.color.surface_alt(),
            }
            state focused(t) {
                border_width: 1.0,
                border_color: t.color.focus_ring(),
            }
            transitions {
                background: 120ms EaseOut,
            }
        }

        /// The day's numeral — see the `day` slot for why the colour is here.
        /// Takes the cell's `sel` and `muted` axes so the two resolve in step.
        /// `muted` is declared FIRST so that a selected day of an adjacent
        /// month reads as selected: the later arm wins, and a muted numeral on
        /// a solid fill would be the one unreadable combination.
        slot day_label {
            base(t) {
                color: t.color.text(),
                font_size: t.typography.body_size(),
                font_scale: FontScale::Max(GRID_SCALE_MAX),
            }
            // Leading/trailing days of the adjacent months.
            variant muted {
                #[default]
                off(_t) {}
                on(t) {
                    color: t.color.text_muted(),
                }
            }
            variant sel {
                #[default]
                off(_t) {}
                on(t) {
                    color: t.intent.primary.solid_text(),
                }
                mid(t) {
                    color: t.intent.primary.fg(),
                }
            }
            transitions {
                color: 120ms EaseOut,
            }
        }

        /// Month/year cells of the title-press zoomed-out view (3×4 month grid /
        /// 4×4 year grid).
        /// The box only — its label's colour is on the `zoom_label` slot, for
        /// the reason given on the `day` slot.
        slot zoom_cell {
            base(t) {
                width: 63.0,
                height: 40.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: t.radius.sm(),
                background: Color("transparent".into()),
                cursor: Cursor::Pointer,
            }
            variant active {
                #[default]
                off(_t) {}
                on(t) {
                    background: t.intent.primary.solid_bg(),
                }
            }
            state hovered(t) {
                background: t.color.surface_alt(),
            }
            transitions { background: 120ms EaseOut }
        }

        /// A month/year cell's label.
        slot zoom_label {
            base(t) {
                color: t.color.text(),
                font_size: t.typography.body_size(),
                font_scale: FontScale::Max(GRID_SCALE_MAX),
            }
            variant active {
                #[default]
                off(_t) {}
                on(t) {
                    color: t.intent.primary.solid_text(),
                }
            }
            transitions { color: 120ms EaseOut }
        }
    }
}

/// Header nav chevrons (same inline-`IconData` shape as `Select`'s
/// trigger chevron — no icon-pack dependency for built-in affordances).
pub(crate) const CHEVRON_LEFT: IconData = IconData {
    view_box: (24, 24),
    paths: &["M15 18l-6-6 6-6"],
    fill_rule: FillRule::NonZero,
    filled: false,
};
pub(crate) const CHEVRON_RIGHT: IconData = IconData {
    view_box: (24, 24),
    paths: &["M9 18l6-6-6-6"],
    fill_rule: FillRule::NonZero,
    filled: false,
};

/// Selection role of one day cell — maps onto the `day` slot's `sel` axis.
#[derive(Copy, Clone, PartialEq)]
pub(crate) enum DaySel {
    Off,
    /// The single selection or a range endpoint (solid fill).
    On,
    /// Interior of a committed range (soft band).
    Mid,
}

/// Zoom level of the picker body. Title press cycles Days → Months →
/// Years → Days; picking a year/month steps back toward Days.
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
enum Zoom {
    Days,
    Months,
    Years,
}

/// The `(back, forward)` chevron names for what the body shows at
/// `zoom`: a month of days steps a month, a year of months a year, a
/// 12-year page twelve years.
fn step_labels(labels: &DateLabels, zoom: Zoom) -> (&str, &str) {
    match zoom {
        Zoom::Days => (&labels.previous_month, &labels.next_month),
        Zoom::Months => (&labels.previous_year, &labels.next_year),
        Zoom::Years => (&labels.previous_years, &labels.next_years),
    }
}

/// First cell of the 6×7 grid showing `(year, month)` with columns
/// starting on `first_weekday` — the last `first_weekday` on or before
/// the 1st of the month. Pure; unit-tested below.
pub(crate) fn month_grid_start(year: i32, month: u8, first_weekday: Weekday) -> CivilDate {
    let first = CivilDate { year, month, day: 1 };
    let offset = i64::from(
        (i16::from(first.weekday().as_index()) - i16::from(first_weekday.as_index()))
            .rem_euclid(7),
    );
    first.add_days(-offset)
}

/// Everything the shared chrome needs, bundled once — `Calendar` and
/// `RangeCalendar` differ only in `sel_of` (how a cell classifies
/// itself) and `on_pick` (what committing a day means).
pub(crate) struct CalendarCore {
    /// `(year, month)` shown by the day grid.
    pub visible: Signal<(i32, u8)>,
    pub min: runtime_core::Reactive<Option<CivilDate>>,
    pub max: runtime_core::Reactive<Option<CivilDate>>,
    pub is_date_disabled: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    pub first_weekday: Weekday,
    pub labels: Rc<DateLabels>,
    /// Reads selection signals LIVE (called from cell style closures).
    pub sel_of: Rc<dyn Fn(CivilDate) -> DaySel>,
    pub on_pick: Rc<dyn Fn(CivilDate)>,
    pub framed: bool,
    /// The instance's per-slot overrides.
    pub styles: CalendarSlotStyles,
}

impl From<DaySel> for CalendarSel {
    fn from(sel: DaySel) -> Self {
        match sel {
            DaySel::Off => CalendarSel::Off,
            DaySel::On => CalendarSel::On,
            DaySel::Mid => CalendarSel::Mid,
        }
    }
}

impl CalendarCore {
    fn blocked(&self, min: Option<CivilDate>, max: Option<CivilDate>, d: CivilDate) -> bool {
        min.is_some_and(|m| d < m)
            || max.is_some_and(|m| d > m)
            || self.is_date_disabled.as_ref().is_some_and(|f| f(d))
    }
}

/// Build the calendar chrome around a [`CalendarCore`].
pub(crate) fn calendar_view(core: Rc<CalendarCore>) -> Element {
    let zoom: Signal<Zoom> = signal(Zoom::Days);
    let visible = core.visible;

    // --- header -----------------------------------------------------------
    // Prev/next step by what the body currently shows: a month of days, a
    // year of months, or a 12-year page.
    let step = |dir: i32| {
        let core = core.clone();
        move || {
            let (y, m) = visible.peek();
            match zoom.peek() {
                Zoom::Days => {
                    let d = CivilDate { year: y, month: m, day: 1 }.add_months(dir);
                    visible.set((d.year, d.month));
                }
                Zoom::Months => visible.set((y + dir, m)),
                Zoom::Years => visible.set((y + dir * 12, m)),
            }
            let _ = &core; // keep the core alive as long as the handler
        }
    };
    let on_prev: Rc<dyn Fn()> = Rc::new(step(-1));
    let on_next: Rc<dyn Fn()> = Rc::new(step(1));

    let title_labels = core.labels.clone();
    let title_source = move || {
        let (y, m) = visible.get();
        match zoom.get() {
            Zoom::Days => format!("{} {}", title_labels.month_name(m), y),
            Zoom::Months => y.to_string(),
            Zoom::Years => {
                let base = y - i32::rem_euclid(y, 12);
                format!("{base} – {}", base + 11)
            }
        }
    };
    let on_title = move || {
        zoom.set(match zoom.peek() {
            Zoom::Days => Zoom::Months,
            Zoom::Months => Zoom::Years,
            Zoom::Years => Zoom::Days,
        })
    };
    let title = pressable(vec![text(title_source).into_element()], on_title)
        .with_style(CalendarStyles::title().overridden(core.styles.title.as_ref()))
        .into_element();

    // The step chevrons are glyph-only, so each carries an accessible
    // name — what they step by follows the zoom ("Previous month" over
    // days, "Previous year" over months, …), so each rebuilds when the
    // zoom changes (an a11y name is build-time data on a pressable).
    let back_labels = core.labels.clone();
    let fwd_labels = core.labels.clone();
    let header_style = CalendarStyles::header().overridden(core.styles.header.as_ref());
    let header = ui! {
        view(style = header_style) {
            match zoom.get() {
                z => {
                    IconButton(
                        icon = Some(CHEVRON_LEFT),
                        label = Some(step_labels(&back_labels, *z).0.to_string()),
                        on_click = on_prev.clone(),
                        tone = tone::Neutral,
                        variant = variant::Ghost,
                        size = IconButtonSize::Sm,
                    )
                }
            }
            title
            match zoom.get() {
                z => {
                    IconButton(
                        icon = Some(CHEVRON_RIGHT),
                        label = Some(step_labels(&fwd_labels, *z).1.to_string()),
                        on_click = on_next.clone(),
                        tone = tone::Neutral,
                        variant = variant::Ghost,
                        size = IconButtonSize::Sm,
                    )
                }
            }
        }
    };

    // --- body -------------------------------------------------------------
    // One grid per zoom level, rebuilt whenever anything the grid's
    // STRUCTURE depends on changes (the visible month, the zoom, the
    // bounds). Selection is deliberately absent from the key: it only
    // affects cell styles, which re-resolve live without a rebuild (and
    // without remounting pressables mid-drag).
    let body_core = core.clone();
    let key_core = core.clone();
    let body = ui! {
        match (visible.get(), zoom.get(), key_core.min.get(), key_core.max.get()) {
            (vis, Zoom::Days, min, max) => { day_grid(&body_core, *vis, *min, *max) }
            (vis, Zoom::Months, _, _) => { month_grid(&body_core, *vis, zoom) }
            (vis, Zoom::Years, _, _) => { year_grid(&body_core, *vis, zoom) }
        }
    };

    let panel_style = CalendarStyles::panel()
        .set(CalendarFramed::from(core.framed))
        .overridden(core.styles.panel.as_ref());
    ui! {
        view(style = panel_style) {
            header
            body
        }
    }
}

/// The Days body: weekday column headers + six 7-cell week rows.
fn day_grid(
    core: &Rc<CalendarCore>,
    (year, month): (i32, u8),
    min: Option<CivilDate>,
    max: Option<CivilDate>,
) -> Element {
    let today = CivilDate::today();

    let mut header_cells: Vec<Element> = Vec::with_capacity(7);
    for i in 0..7u8 {
        let wd = core.first_weekday.add(i);
        header_cells.push(
            text(core.labels.weekday_short(wd).to_string())
                .with_style(CalendarStyles::weekday().overridden(core.styles.weekday.as_ref()))
                .into_element(),
        );
    }
    let mut rows: Vec<Element> = Vec::with_capacity(7);
    rows.push(
        view(header_cells)
            .with_style(CalendarStyles::week_row().overridden(core.styles.week_row.as_ref()))
            .into_element(),
    );

    let mut d = month_grid_start(year, month, core.first_weekday);
    for _week in 0..6 {
        let mut cells: Vec<Element> = Vec::with_capacity(7);
        for _col in 0..7 {
            cells.push(day_cell(core, d, month, today, core.blocked(min, max, d)));
            d = d.add_days(1);
        }
        rows.push(
            view(cells)
                .with_style(CalendarStyles::week_row().overridden(core.styles.week_row.as_ref()))
                .into_element(),
        );
    }
    view(rows).into_element()
}

fn day_cell(
    core: &Rc<CalendarCore>,
    d: CivilDate,
    visible_month: u8,
    today: CivilDate,
    blocked: bool,
) -> Element {
    // The selection is read live, so a pick re-styles the cells in place.
    let sel = {
        let sel_of = core.sel_of.clone();
        move || -> Reactive<CalendarSel> {
            let sel_of = sel_of.clone();
            Reactive::Dynamic(Rc::new(move || CalendarSel::from(sel_of(d))))
        }
    };
    let style = CalendarStyles::day()
        .set(sel())
        .set(CalendarToday::from(d == today))
        .set(CalendarBlocked::from(blocked))
        .overridden(core.styles.day.as_ref());
    // The numeral carries its own colour (see the `day_label` slot), off
    // the same selection read as the cell so the two never disagree.
    let label = text(d.day.to_string())
        .with_style(
            CalendarStyles::day_label()
                .set(CalendarMuted::from(d.month != visible_month))
                .set(sel())
                .overridden(core.styles.day_label.as_ref()),
        )
        .into_element();
    if blocked {
        // A blocked day is inert — no press handler at all (a silent no-op
        // pressable would still hit-test and confuse event routing; see
        // CLAUDE.md §9.6).
        view(vec![label]).with_style(style).into_element()
    } else {
        let on_pick = core.on_pick.clone();
        let visible = core.visible;
        pressable(vec![label], move || {
            // Picking an adjacent-month day also navigates to it.
            if d.month != visible_month {
                visible.set((d.year, d.month));
            }
            (on_pick)(d);
        })
        .with_style(style)
        .into_element()
    }
}

/// The Months body: a 4×3 grid of short month names for `year`.
fn month_grid(core: &Rc<CalendarCore>, (_year, month): (i32, u8), zoom: Signal<Zoom>) -> Element {
    let visible = core.visible;
    let mut rows: Vec<Element> = Vec::with_capacity(4);
    for row in 0..4u8 {
        let mut cells: Vec<Element> = Vec::with_capacity(3);
        for col in 0..3u8 {
            let m = row * 3 + col + 1;
            let label = core.labels.months_short[usize::from(m - 1)].clone();
            let active = CalendarActive::from(m == month);
            let style = CalendarStyles::zoom_cell().set(active).overridden(core.styles.zoom_cell.as_ref());
            let label = text(label)
                .with_style(CalendarStyles::zoom_label().set(active).overridden(core.styles.zoom_label.as_ref()))
                .into_element();
            cells.push(
                pressable(vec![label], move || {
                    let (y, _) = visible.peek();
                    visible.set((y, m));
                    zoom.set(Zoom::Days);
                })
                .with_style(style)
                .into_element(),
            );
        }
        rows.push(
            view(cells)
                .with_style(CalendarStyles::week_row().overridden(core.styles.week_row.as_ref()))
                .into_element(),
        );
    }
    view(rows).into_element()
}

/// The Years body: the 12-year page containing `year`, aligned to a
/// 12-year boundary so paging is stable.
fn year_grid(core: &Rc<CalendarCore>, (year, _month): (i32, u8), zoom: Signal<Zoom>) -> Element {
    let visible = core.visible;
    let base = year - i32::rem_euclid(year, 12);
    let mut rows: Vec<Element> = Vec::with_capacity(4);
    for row in 0..4i32 {
        let mut cells: Vec<Element> = Vec::with_capacity(3);
        for col in 0..3i32 {
            let y = base + row * 3 + col;
            let active = CalendarActive::from(y == year);
            let style = CalendarStyles::zoom_cell().set(active).overridden(core.styles.zoom_cell.as_ref());
            let label = text(y.to_string())
                .with_style(CalendarStyles::zoom_label().set(active).overridden(core.styles.zoom_label.as_ref()))
                .into_element();
            cells.push(
                pressable(vec![label], move || {
                    let (_, m) = visible.peek();
                    visible.set((y, m));
                    zoom.set(Zoom::Months);
                })
                .with_style(style)
                .into_element(),
            );
        }
        rows.push(
            view(cells)
                .with_style(CalendarStyles::week_row().overridden(core.styles.week_row.as_ref()))
                .into_element(),
        );
    }
    view(rows).into_element()
}

/// The `(year, month)` a calendar should open on: the selection if any,
/// else today.
pub(crate) fn initial_visible(selected: Option<CivilDate>) -> (i32, u8) {
    let d = selected.unwrap_or_else(CivilDate::today);
    (d.year, d.month)
}

// ---------------------------------------------------------------------------
// Calendar — single date
// ---------------------------------------------------------------------------

// Reactive-by-default: `min`/`max`/`first_weekday`/`framed` are DATA
// (`Reactive<T>`); AUTO-SKIPPED: `value` (Signal source), `on_change` /
// `is_date_disabled` (handlers). `labels` is structural (name lookups
// happen at grid build) — `#[prop(static)]`.
#[runtime_core::props(styles = CalendarStyles)]
#[derive(IdealystSchema)]
pub struct CalendarProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Controlled selection. The host owns the signal; picking a day
    /// fires `on_change` (the host writes the signal, like `Select`).
    pub value: Signal<Option<CivilDate>>,
    /// Fires with the picked day.
    pub on_change: Rc<dyn Fn(CivilDate)>,
    /// Earliest pickable day (inclusive). Earlier days render blocked.
    pub min: Option<CivilDate>,
    /// Latest pickable day (inclusive).
    pub max: Option<CivilDate>,
    /// Per-day veto (e.g. weekends, fully-booked days). Blocked days
    /// render dimmed and take no press handler.
    pub is_date_disabled: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    /// First column of the grid. Default Monday (ISO).
    pub first_weekday: Weekday,
    /// Month/weekday display names for this calendar. `None` reads the
    /// installed [`UiLabels::date`](crate::UiLabels::date).
    #[prop(static)]
    pub labels: Option<Rc<DateLabels>>,
    /// Draw the panel border. Turn off when embedding in a popup that
    /// already has chrome (the pickers do).
    pub framed: bool,
}

impl Default for CalendarProps {
    fn default() -> Self {
        Self {
            test_id: None,
            value: runtime_core::signal(None),
            on_change: Rc::new(|_| {}),
            min: runtime_core::Reactive::Static(None),
            max: runtime_core::Reactive::Static(None),
            is_date_disabled: None,
            first_weekday: runtime_core::Reactive::Static(Weekday::Monday),
            labels: None,
            framed: runtime_core::Reactive::Static(true),
            styles: Default::default(),
        }
    }
}

/// Inline single-date month calendar. See the module docs.
#[component]
pub fn Calendar(props: CalendarProps) -> Element {
    let value = props.value;
    crate::testing::transition(props.test_id, &[], 150, false, move || value.get());
    let visible = signal(initial_visible(value.peek()));

    // Follow EXTERNAL selection writes (a typed commit in `DateInput`,
    // a programmatic set) to their month. `peek` on `visible` keeps the
    // effect off the nav signal — stepping months must not snap back.
    effect!({
        if let Some(d) = value.get() {
            if visible.peek() != (d.year, d.month) {
                visible.set((d.year, d.month));
            }
        }
    });

    let core = CalendarCore {
        visible,
        min: props.min.clone(),
        max: props.max.clone(),
        is_date_disabled: props.is_date_disabled.clone(),
        first_weekday: props.first_weekday.get(),
        labels: props.labels.clone().unwrap_or_else(|| crate::labels::ui_labels().date.clone()),
        sel_of: Rc::new(move |d| {
            if value.get() == Some(d) {
                DaySel::On
            } else {
                DaySel::Off
            }
        }),
        on_pick: props.on_change.clone(),
        framed: props.framed.get(),
        styles: props.styles.clone(),
    };
    crate::testing::tag(calendar_view(Rc::new(core)), props.test_id)
}

// ---------------------------------------------------------------------------
// RangeCalendar — (start, end) pair
// ---------------------------------------------------------------------------

// Same routing rationale as `CalendarProps`.
#[runtime_core::props(styles = CalendarStyles)]
#[derive(IdealystSchema)]
pub struct RangeCalendarProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Controlled committed range (chronologically ordered). The host
    /// owns the signal; a completed pick fires `on_change`.
    pub value: Signal<Option<(CivilDate, CivilDate)>>,
    /// Fires with `(start, end)`, ordered, when the second endpoint is
    /// picked.
    pub on_change: Rc<dyn Fn(CivilDate, CivilDate)>,
    /// Earliest pickable day (inclusive).
    pub min: Option<CivilDate>,
    /// Latest pickable day (inclusive).
    pub max: Option<CivilDate>,
    /// Per-day veto — see [`CalendarProps::is_date_disabled`].
    pub is_date_disabled: Option<Rc<dyn Fn(CivilDate) -> bool>>,
    /// First column of the grid. Default Monday (ISO).
    pub first_weekday: Weekday,
    /// Month/weekday display names. `None` reads the installed
    /// [`UiLabels::date`](crate::UiLabels::date).
    #[prop(static)]
    pub labels: Option<Rc<DateLabels>>,
    /// Panel border — see [`CalendarProps::framed`].
    pub framed: bool,
}

impl Default for RangeCalendarProps {
    fn default() -> Self {
        Self {
            test_id: None,
            value: runtime_core::signal(None),
            on_change: Rc::new(|_, _| {}),
            min: runtime_core::Reactive::Static(None),
            max: runtime_core::Reactive::Static(None),
            is_date_disabled: None,
            first_weekday: runtime_core::Reactive::Static(Weekday::Monday),
            labels: None,
            framed: runtime_core::Reactive::Static(true),
            styles: Default::default(),
        }
    }
}

/// Inline range calendar: first press anchors the start, second press
/// commits the ordered pair. See the module docs.
#[component]
pub fn RangeCalendar(props: RangeCalendarProps) -> Element {
    let value = props.value;
    let on_change = props.on_change.clone();
    // The in-progress first endpoint. Component-local: a half-picked
    // range is UI state, not a committed value.
    let pending: Signal<Option<CivilDate>> = signal(None);

    crate::testing::transition(props.test_id, &[], 150, false, move || (value.get(), pending.get()));
    let visible = signal(initial_visible(value.peek().map(|(s, _)| s)));
    effect!({
        if let Some((s, _)) = value.get() {
            if visible.peek() != (s.year, s.month) {
                visible.set((s.year, s.month));
            }
        }
    });

    let core = CalendarCore {
        visible,
        min: props.min.clone(),
        max: props.max.clone(),
        is_date_disabled: props.is_date_disabled.clone(),
        first_weekday: props.first_weekday.get(),
        labels: props.labels.clone().unwrap_or_else(|| crate::labels::ui_labels().date.clone()),
        sel_of: Rc::new(move |d| {
            // A pending anchor takes over the display — the old committed
            // range would otherwise show two competing selections.
            if let Some(s) = pending.get() {
                return if d == s { DaySel::On } else { DaySel::Off };
            }
            match value.get() {
                Some((a, b)) if d == a || d == b => DaySel::On,
                Some((a, b)) if a < d && d < b => DaySel::Mid,
                _ => DaySel::Off,
            }
        }),
        on_pick: Rc::new(move |d| match pending.peek() {
            None => pending.set(Some(d)),
            Some(s) => {
                pending.set(None);
                let (lo, hi) = if d < s { (d, s) } else { (s, d) };
                (on_change)(lo, hi);
            }
        }),
        framed: props.framed.get(),
        styles: props.styles.clone(),
    };
    crate::testing::tag(calendar_view(Rc::new(core)), props.test_id)
}

#[cfg(test)]
mod tests {
    use runtime_core::StyleApplication;
    use super::*;
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::resolve_style;

    #[test]
    fn grid_start_lands_on_the_first_weekday_on_or_before_the_1st() {
        // Aug 2026: the 1st is a Saturday → Monday-first grid starts Jul 27.
        assert_eq!(
            month_grid_start(2026, 8, Weekday::Monday),
            CivilDate::new(2026, 7, 27).unwrap()
        );
        // Sunday-first grid starts Jul 26.
        assert_eq!(
            month_grid_start(2026, 8, Weekday::Sunday),
            CivilDate::new(2026, 7, 26).unwrap()
        );
        // Jun 2026: the 1st IS a Monday → the grid starts on it exactly.
        assert_eq!(
            month_grid_start(2026, 6, Weekday::Monday),
            CivilDate::new(2026, 6, 1).unwrap()
        );
        // Grid always spans 42 days; day 42 must be in the next month.
        let start = month_grid_start(2026, 8, Weekday::Monday);
        assert_eq!(start.add_days(41).month, 9);
    }

    #[test]
    fn day_sheet_selection_arms_resolve_distinctly() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let on = resolve_style(
                &StyleApplication::new(CalendarStyles::day().sheet()).with("sel", "on".to_string()),
            );
            let mid = resolve_style(
                &StyleApplication::new(CalendarStyles::day().sheet()).with("sel", "mid".to_string()),
            );
            let off = resolve_style(&StyleApplication::new(CalendarStyles::day().sheet()));

            // Endpoint = solid fill; interior = a different (soft) wash;
            // resting cells are transparent. If these collapse the range
            // band becomes unreadable.
            assert_ne!(on.background, mid.background);
            assert_ne!(on.background, off.background);
            // The interior band squares its corners so consecutive cells
            // read as one strip.
            assert_eq!(
                mid.border_top_left_radius.clone().map(|r| r.resolve()),
                Some(runtime_core::Length::Px(0.0))
            );
        });
    }

    /// The numeral's colour is on the TEXT node's sheet, not the cell's:
    /// UIKit does not inherit a superview's colour into a `UILabel`, so a
    /// colour left on `CalendarDay` alone is a web-only fact. Guards both
    /// that the label sheet inverts on selection and that the cell sheet
    /// does not pretend to.
    #[test]
    fn day_numeral_colour_lives_on_the_label() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let off = resolve_style(&StyleApplication::new(CalendarStyles::day_label().sheet()));
            let on = resolve_style(
                &StyleApplication::new(CalendarStyles::day_label().sheet()).with("sel", "on".to_string()),
            );
            assert_ne!(on.color, off.color, "a selected numeral inverts");
            // Selection beats the adjacent-month dimming: a muted numeral
            // on the solid fill would be the one unreadable pairing.
            let muted_sel = resolve_style(
                &StyleApplication::new(CalendarStyles::day_label().sheet())
                    .with("muted", "on".to_string())
                    .with("sel", "on".to_string()),
            );
            assert_eq!(muted_sel.color, on.color);
            let cell = resolve_style(
                &StyleApplication::new(CalendarStyles::day().sheet()).with("sel", "on".to_string()),
            );
            assert!(cell.color.is_none(), "the cell carries no colour to inherit");
            let zoom_on = resolve_style(
                &StyleApplication::new(CalendarStyles::zoom_label().sheet()).with("active", "on".to_string()),
            );
            let zoom_off = resolve_style(&StyleApplication::new(CalendarStyles::zoom_label().sheet()));
            assert_ne!(zoom_on.color, zoom_off.color);
        });
    }

    #[test]
    fn day_sheet_today_ring_survives_selection() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            // `today on` + `sel on` must keep the selected fill (the today
            // marker is a ring, not a competing background).
            let both = resolve_style(
                &StyleApplication::new(CalendarStyles::day().sheet())
                    .with("sel", "on".to_string())
                    .with("today", "on".to_string()),
            );
            let sel_only = resolve_style(
                &StyleApplication::new(CalendarStyles::day().sheet()).with("sel", "on".to_string()),
            );
            assert_eq!(both.background, sel_only.background);
            assert!(both.border_top_color.is_some(), "today draws its ring");
        });
    }

    #[test]
    fn calendar_sheets_premint() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            // The calendar first constructs when a picker OPENS — the
            // premint dump's crawl never gets there, so only build-time
            // CSS can style it under `--premint-only` (same constraint as
            // SelectMenu; see select.rs's premint test).
            for (name, sheet) in [
                ("CalendarPanel", CalendarStyles::panel().sheet()),
                ("CalendarDay", CalendarStyles::day().sheet()),
                ("CalendarDayLabel", CalendarStyles::day_label().sheet()),
                ("CalendarZoomCell", CalendarStyles::zoom_cell().sheet()),
                ("CalendarZoomLabel", CalendarStyles::zoom_label().sheet()),
                ("CalendarWeekdayCell", CalendarStyles::weekday().sheet()),
                ("CalendarWeekRow", CalendarStyles::week_row().sheet()),
                ("CalendarHeader", CalendarStyles::header().sheet()),
                ("CalendarTitleButton", CalendarStyles::title().sheet()),
            ] {
                assert!(
                    StyleApplication::new(sheet).preminted_class_list().is_some(),
                    "{name} must premint"
                );
            }
        });
    }
}
