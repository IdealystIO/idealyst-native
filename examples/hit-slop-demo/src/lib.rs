//! `hit-slop-demo` — a checklist screen for hit slop (LumiTask #3956).
//!
//! Hit slop makes a press that lands just past a control's box go to that
//! control (`hit_slop_*`, `min_hit_size`; see "hit_slop" in `docs/styling.md`).
//! This app is for checking it by hand or by script on an iOS simulator, an
//! Android emulator and a phone browser. One vertical screen, one numbered
//! section per check, each control with its own press counter.
//!
//! Every control and every counter has a stable `test_id`, so Robot can find
//! both: a control `sN-…` and its counter `sN-…-count` (a counter reads
//! `<name>: <n>`). The sections follow the device checklists in
//! `crates/backend/ios/mobile/tests/hit_slop.rs` (T-14) and
//! `crates/backend/android/mobile/tests/hit-slop/CHECKLIST.md` (T-16).
//!
//! The "Show tap areas" switch at the top draws a dashed outline around each
//! small control's tap area. It is off by default and mounts nothing while
//! off: the outline is an absolutely positioned view with
//! `pointer_events: None`, but a layer that exists only while it is wanted
//! cannot change what a press does when it is off.

use std::borrow::Cow;
use std::rc::Rc;

use idea_ui::{
    install_idea_theme, light_theme, tone, Button, ButtonSize, Checkbox, IconButton, IconButtonSize,
    Popover, RadioGroup, RadioOption, ToastHost, ToastPlacement,
};
use runtime_core::{
    component, inject, provide, signal, stylesheet, ui, AlignItems,
    AnchorTarget, BorderStyle, Length, Children, Element, ElementAlign, ElementSide, FlexDirection,
    JustifyContent, LongPressRecognizer, PointerEvents, Position, PressActivation, PressableHandle,
    Ref, SafeAreaSides, Signal, TouchEvent, TouchResponse,
};

// ---------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------

stylesheet! {
    pub Root<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_grow: 1.0,
            background: t.color.background(),
        }
    }
}

stylesheet! {
    pub Page<()> {
        base(_t) {
            flex_grow: 1.0,
        }
    }
}

stylesheet! {
    /// Room under the last section for the pinned button and a toast.
    pub Content<idea_ui::IdeaThemeRef> {
        base(t) {
            padding_horizontal: t.spacing.lg(),
            padding_top: t.spacing.lg(),
            // idealyst-lint-disable-next-line theme-only -- clearance for the pinned button and a toast
            padding_bottom: Length::Px(120.0),
            gap: t.spacing.lg(),
        }
    }
}

stylesheet! {
    pub SectionBox<idea_ui::IdeaThemeRef> {
        base(t) {
            gap: t.spacing.sm(),
            padding: t.spacing.md(),
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.md(),
        }
    }
}

stylesheet! {
    pub Title<idea_ui::IdeaThemeRef> {
        base(t) {
            font_size: t.typography.body_lg_size(),
            color: t.color.text(),
        }
    }
}

stylesheet! {
    pub Hint<idea_ui::IdeaThemeRef> {
        base(t) {
            font_size: t.typography.caption_size(),
            color: t.color.text_muted(),
        }
    }
}

stylesheet! {
    pub Line<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.lg(),
        }
    }
}

stylesheet! {
    /// Boxes exactly 10 pt apart (section 2).
    pub TenApart<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FlexStart,
            // idealyst-lint-disable-next-line theme-only -- the check needs boxes exactly 10 pt apart
            gap: Length::Px(10.0),
        }
    }
}

stylesheet! {
    pub Stack<idea_ui::IdeaThemeRef> {
        base(t) {
            gap: t.spacing.sm(),
            align_items: AlignItems::FlexStart,
        }
    }
}

stylesheet! {
    /// The small control under test: a 28 pt box that asks for a 44 pt tap
    /// area, so its reach is 8 pt on each side.
    pub SmallBox<idea_ui::IdeaThemeRef> {
        base(t) {
            width: 28.0,
            height: 28.0,
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border_radius: t.radius.sm(),
            border_width: 1.0,
            border_color: t.color.border_strong(),
            background: t.color.control(),
            min_hit_size: 44.0,
        }
        state pressed(t) {
            background: t.color.border_strong(),
        }
    }
}

stylesheet! {
    /// The outline of a 44 pt tap area around a 28 pt box. Absolutely
    /// positioned and `pointer_events: None`, so it takes no part in layout
    /// or in a press.
    pub TapArea<idea_ui::IdeaThemeRef> {
        base(t) {
            position: Position::Absolute,
            left: -8.0,
            top: -8.0,
            right: -8.0,
            bottom: -8.0,
            border_width: 1.0,
            border_style: BorderStyle::Dashed,
            border_color: t.color.focus_ring(),
            pointer_events: PointerEvents::None,
        }
    }
}

stylesheet! {
    /// A pressable row (sections 3 and 11).
    pub TapRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            padding: t.spacing.md(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.md(),
            background: t.color.surface_alt(),
        }
        state pressed(t) {
            background: t.color.border(),
        }
    }
}

stylesheet! {
    /// A small scroller whose content ends flush with its bottom edge.
    pub EdgeScroller<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 72.0,
            background: t.color.surface_alt(),
            border_width: 1.0,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    pub EdgeContent<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 72.0,
            justify_content: JustifyContent::FlexEnd,
            align_items: AlignItems::FlexStart,
            padding_left: t.spacing.md(),
        }
    }
}

stylesheet! {
    /// Empty space under the scroller: a press here presses nothing.
    pub EmptyBelow<()> {
        base(_t) {
            height: 44.0,
        }
    }
}

stylesheet! {
    pub ListBox<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 260.0,
            background: t.color.surface_alt(),
            border_width: 1.0,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    pub ListItem<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            // The rows overflow the list, which would otherwise squash them
            // until no tap area is left above or below a button.
            flex_shrink: 0.0,
            height: 56.0,
            padding_horizontal: t.spacing.md(),
            border_bottom_width: 1.0,
            border_bottom_color: t.color.border(),
        }
    }
}

stylesheet! {
    pub HRail<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 96.0,
            background: t.color.surface_alt(),
            border_width: 1.0,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    pub HStrip<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.xl(),
            padding: t.spacing.lg(),
        }
    }
}

stylesheet! {
    pub HCell<idea_ui::IdeaThemeRef> {
        base(t) {
            align_items: AlignItems::FlexStart,
            gap: t.spacing.sm(),
        }
    }
}

stylesheet! {
    /// The pinned probe: a small button fixed near the viewport's bottom-left,
    /// where the default toast appears (section 6).
    pub Pinned<()> {
        base(_t) {
            position: Position::Absolute,
            left: 24.0,
            bottom: 40.0,
        }
    }
}

stylesheet! {
    pub TextField<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 28.0,
            padding_horizontal: t.spacing.sm(),
            border_width: 1.0,
            border_color: t.color.border_strong(),
            border_radius: t.radius.sm(),
            background: t.color.control(),
            hit_slop: 12.0,
        }
    }
}

stylesheet! {
    pub TextAreaField<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 64.0,
            padding: t.spacing.sm(),
            border_width: 1.0,
            border_color: t.color.border_strong(),
            border_radius: t.radius.sm(),
            background: t.color.control(),
            hit_slop: 12.0,
        }
    }
}

stylesheet! {
    pub NativeSmall<idea_ui::IdeaThemeRef> {
        base(t) {
            height: 28.0,
            min_hit_size: 44.0,
            padding_horizontal: t.spacing.sm(),
            background: t.color.control(),
        }
    }
}

stylesheet! {
    pub NativeSwitch<()> {
        base(_t) {
            min_hit_size: 44.0,
        }
    }
}

stylesheet! {
    /// The `on_touch` probe: a 40 pt box with 16 pt of slop on every side, so
    /// a press beside it reports a position outside the box.
    pub TouchProbe<idea_ui::IdeaThemeRef> {
        base(t) {
            width: 40.0,
            height: 40.0,
            flex_shrink: 0.0,
            border_width: 1.0,
            border_color: t.color.border_strong(),
            background: t.color.surface_alt(),
            hit_slop: 16.0,
        }
    }
}

stylesheet! {
    /// A focus-only view: a small box with slop, no press handler.
    pub FocusBox<idea_ui::IdeaThemeRef> {
        base(t) {
            width: 28.0,
            height: 28.0,
            flex_shrink: 0.0,
            border_width: 1.0,
            border_color: t.color.border_strong(),
            background: t.color.control(),
            min_hit_size: 44.0,
        }
    }
}

stylesheet! {
    pub SliderBox<()> {
        base(_t) {
            width: 160.0,
        }
    }
}

stylesheet! {
    /// The slider and its neighbour: 4 pt apart, so the neighbour's 8 pt of
    /// reach overlaps the slider's own box.
    pub SliderRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.xs(),
        }
    }
}

stylesheet! {
    /// The popover's content: a panel whose right edge is the small button's.
    pub PopPanel<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexEnd,
            width: 120.0,
            height: 36.0,
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border_strong(),
            border_radius: t.radius.sm(),
        }
    }
}

// ---------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------

/// The app-wide "show tap areas" flag, provided once by `app()`.
#[derive(Clone, Copy)]
struct ShowTapAreas(Signal<bool>);

/// Add one to a press counter.
fn bump(count: Signal<u32>) {
    count.set(count.get() + 1);
}

/// A numbered section: a title, the steps to run, then its controls.
#[component]
fn Section(
    #[prop(static)] title: &'static str,
    #[prop(static)] steps: &'static str,
    children: Children,
) -> Element {
    ui! {
        view(style = SectionBox()) {
            text(style = Title()) { title }
            text(style = Hint()) { steps }
            children
        }
    }
}

/// A press counter, read as `<name>: <n>`, with the `test_id` `<of>-count`:
/// `of` is the test id of the control it counts.
#[component]
fn Counter(
    #[prop(static)] name: &'static str,
    count: Signal<u32>,
    #[prop(static)] of: &'static str,
) -> Element {
    let id: Cow<'static, str> = Cow::Owned(format!("{of}-count"));
    ui! {
        text(test_id = id) { move || format!("{name}: {}", count.get()) }
    }
}

/// A test id built at run time for a row of a list. Leaked on purpose: a row
/// id names a node for the rest of the session, and the example builds each
/// row once, so the few bytes never matter.
fn row_id(prefix: &str, index: usize) -> &'static str {
    Box::leak(format!("{prefix}-{index}").into_boxed_str())
}

/// The small control under test: a 28 pt pressable with `min_hit_size: 44`.
/// Bumps `count` once per press; `activation` picks release or down, and a
/// disabled one stays inert.
#[component]
fn SmallButton(
    count: Signal<u32>,
    #[prop(static)] id: &'static str,
    #[prop(static, default = false)] disabled: bool,
    #[prop(static, default = PressActivation::Release)] activation: PressActivation,
) -> Element {
    let show = inject::<ShowTapAreas>().map(|s| s.0).unwrap_or_else(|| signal(false));
    ui! {
        pressable(
            style = SmallBox(),
            test_id = id,
            disabled = disabled,
            activation = activation,
            on_click = move || bump(count),
        ) {
            text { "+" }
            if show.get() {
                view(style = TapArea())
            }
        }
    }
}

/// A small button with its counter beside it.
#[component]
fn Probe(#[prop(static)] name: &'static str, #[prop(static)] id: &'static str) -> Element {
    let count = signal(0u32);
    ui! {
        view(style = Line()) {
            SmallButton(count = count, id = id)
            Counter(name = name, count = count, of = id)
        }
    }
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

/// 1. One 28 pt pressable with a 44 pt tap area.
#[component]
fn NearMiss() -> Element {
    ui! {
        Section(
            title = "1. Near miss",
            steps = "Press 6 pt above, below, left and right of the box, on empty space: it shows pressed and fires on release (taps +1). Lift 6 pt away, still near it: fires. Lift 30 pt away: nothing.",
        ) {
            Probe(name = "taps", id = "s1-button")
        }
    }
}

/// 2. Two such buttons, 10 pt apart.
#[component]
fn Neighbours() -> Element {
    let left = signal(0u32);
    let right = signal(0u32);
    ui! {
        Section(
            title = "2. Two neighbours",
            steps = "Boxes are 10 pt apart. 4 pt from the left box presses the left; on the right box's own box presses the right, though the left one's tap area covers it. The gap splits at its middle.",
        ) {
            view(style = TenApart()) {
                SmallButton(count = left, id = "s2-left")
                SmallButton(count = right, id = "s2-right")
            }
            view(style = Line()) {
                Counter(name = "left", count = left, of = "s2-left")
                Counter(name = "right", count = right, of = "s2-right")
            }
        }
    }
}

/// 3. A pressable row with a small trailing button.
#[component]
fn RowButton() -> Element {
    let row = signal(0u32);
    let button = signal(0u32);
    ui! {
        Section(
            title = "3. Button in a row",
            steps = "Press 5 pt from the trailing button: the button fires, the row does not. Press elsewhere on the row: the row fires.",
        ) {
            pressable(style = TapRow(), test_id = "s3-row", on_click = move || bump(row)) {
                text { "Tap the row" }
                SmallButton(count = button, id = "s3-button")
            }
            view(style = Line()) {
                Counter(name = "row", count = row, of = "s3-row")
                Counter(name = "button", count = button, of = "s3-button")
            }
        }
    }
}

/// 4. A button flush with the bottom edge of a small scroller.
#[component]
fn ScrollerEdge() -> Element {
    let count = signal(0u32);
    ui! {
        Section(
            title = "4. Scrolled edge",
            steps = "The button sits flush with the scroller's bottom edge. Press just above it: fires. Press in the empty space below the scroller: nothing fires.",
        ) {
            scroll_view(style = EdgeScroller(), test_id = "s4-scroller") {
                view(style = EdgeContent()) {
                    SmallButton(count = count, id = "s4-button")
                }
            }
            view(style = EmptyBelow(), test_id = "s4-below") {}
            Counter(name = "taps", count = count, of = "s4-button")
        }
    }
}

/// One row of section 5's list: a label, a small button and its counter.
#[component]
fn ListRow(#[prop(static)] index: usize) -> Element {
    let count = signal(0u32);
    let list_id = row_id("s5-list", index);
    ui! {
        view(style = ListItem()) {
            text { format!("Row {index}") }
            view(style = Line()) {
                SmallButton(count = count, id = list_id)
                Counter(name = "taps", count = count, of = list_id)
            }
        }
    }
}

/// One cell of section 5's horizontal strip.
#[component]
fn StripCell(#[prop(static)] index: usize) -> Element {
    let count = signal(0u32);
    let strip_id = row_id("s5-strip", index);
    ui! {
        view(style = HCell()) {
            SmallButton(count = count, id = strip_id)
            Counter(name = "taps", count = count, of = strip_id)
        }
    }
}

/// 5. A scrolling list and a horizontal scroller, with small buttons.
#[component]
fn ListSwipe() -> Element {
    let offset = signal(0.0f32);
    let strip_offset = signal(0.0f32);
    ui! {
        Section(
            title = "5. Swipe that starts in slop",
            steps = "Put the finger 6 to 10 pt below (or above) a small button and swipe: the list scrolls from the first pixel and nothing fires. Same sideways in the strip.",
        ) {
            scroll_view(
                style = ListBox(),
                test_id = "s5-list",
                on_scroll = move |_x: f32, y: f32| offset.set(y),
            ) {
                for index in 0..14usize {
                    ListRow(index = index)
                }
            }
            text(test_id = "s5-list-offset") { move || format!("list offset: {:.0}", offset.get()) }
            scroll_view(
                style = HRail(),
                test_id = "s5-strip",
                horizontal = true,
                on_scroll = move |x: f32, _y: f32| strip_offset.set(x),
            ) {
                view(style = HStrip()) {
                    for index in 0..10usize {
                        StripCell(index = index)
                    }
                }
            }
            text(test_id = "s5-strip-offset") { move || format!("strip offset: {:.0}", strip_offset.get()) }
        }
    }
}

/// 6. A toast over a small button. The pinned button lives in `app()`.
#[component]
fn ToastCover(pinned: Signal<u32>) -> Element {
    let shown = signal(0u32);
    ui! {
        Section(
            title = "6. Covered by a toast",
            steps = "A small pinned button sits at the bottom-left of the screen, where the toast appears. Show the toast, then press the card near the pinned button: the card takes it and the button does not fire. Before and after the toast, a press in the button's slop fires it.",
        ) {
            Button(
                label = "Show toast".to_string(),
                tone = tone::Neutral,
                test_id = Some("s6-show"),
                on_click = move || {
                    bump(shown);
                    idea_ui::push_toast("A toast over the pinned button", tone::Primary);
                },
            )
            view(style = Line()) {
                Counter(name = "toasts", count = shown, of = "s6-show")
                Counter(name = "pinned", count = pinned, of = "s6-pinned")
            }
        }
    }
}

/// 7. A single-line field and a multi-line area, each with `hit_slop`.
#[component]
fn TextFields() -> Element {
    let line = signal(String::new());
    let area = signal(String::new());
    let focuses = signal(0u32);
    let focused = signal(false);
    ui! {
        Section(
            title = "7. Text field and area",
            steps = "Both have 12 pt of slop. Press 5 pt above the field: it takes focus, the keyboard comes up and stays up when you lift. Same for the area. Press the button below (with a field focused): it fires and the keyboard stays up. Press empty space: it closes.",
        ) {
            text_input(
                style = TextField(),
                test_id = "s7-input",
                value = line,
                on_change = move |v: String| line.set(v),
                placeholder = "single line",
                on_focus = move |on: bool| {
                    focused.set(on);
                    if on {
                        bump(focuses);
                    }
                },
            )
            view(style = EmptyBelow()) {}
            text_area(
                style = TextAreaField(),
                test_id = "s7-area",
                value = area,
                on_change = move |v: String| area.set(v),
                placeholder = "multi line",
            )
            text(test_id = "s7-input-state") { move || format!("input focused: {}", focused.get()) }
            Counter(name = "input focuses", count = focuses, of = "s7-input")
            text(test_id = "s7-area-chars") { move || format!("area chars: {}", area.get().chars().count()) }
            Probe(name = "taps", id = "s7-button")
        }
    }
}

/// 8. idea-ui controls as they come, with no style from this app.
#[component]
fn IdeaDefaults() -> Element {
    let button_sm = signal(0u32);
    let button_md = signal(0u32);
    let button_lg = signal(0u32);
    let icon_sm = signal(0u32);
    let icon_md = signal(0u32);
    let icon_lg = signal(0u32);
    let bare = signal(false);
    let labelled = signal(false);
    let bare_changes = signal(0u32);
    let labelled_changes = signal(0u32);
    let plan = signal("free".to_string());
    let plan_changes = signal(0u32);
    ui! {
        Section(
            title = "8. idea-ui defaults",
            steps = "No style from the app. Button, IconButton, a Checkbox's box and a Radio's ring carry the 44 pt tap area; press 6 pt from each (checkbox and radio: from the box, not the label).",
        ) {
            view(style = Line()) {
                Button(label = "Sm".to_string(), size = ButtonSize::Sm, tone = tone::Neutral, test_id = Some("s8-button-sm"), on_click = move || bump(button_sm))
                Button(label = "Md".to_string(), size = ButtonSize::Md, tone = tone::Neutral, test_id = Some("s8-button-md"), on_click = move || bump(button_md))
                Button(label = "Lg".to_string(), size = ButtonSize::Lg, tone = tone::Neutral, test_id = Some("s8-button-lg"), on_click = move || bump(button_lg))
            }
            view(style = Line()) {
                Counter(name = "sm", count = button_sm, of = "s8-button-sm")
                Counter(name = "md", count = button_md, of = "s8-button-md")
                Counter(name = "lg", count = button_lg, of = "s8-button-lg")
            }
            view(style = Line()) {
                IconButton(glyph = "+".to_string(), size = IconButtonSize::Sm, tone = tone::Neutral, test_id = Some("s8-icon-sm"), on_click = move || bump(icon_sm))
                IconButton(glyph = "+".to_string(), size = IconButtonSize::Md, tone = tone::Neutral, test_id = Some("s8-icon-md"), on_click = move || bump(icon_md))
                IconButton(glyph = "+".to_string(), size = IconButtonSize::Lg, tone = tone::Neutral, test_id = Some("s8-icon-lg"), on_click = move || bump(icon_lg))
            }
            view(style = Line()) {
                Counter(name = "sm", count = icon_sm, of = "s8-icon-sm")
                Counter(name = "md", count = icon_md, of = "s8-icon-md")
                Counter(name = "lg", count = icon_lg, of = "s8-icon-lg")
            }
            Checkbox(
                value = bare,
                on_change = move |v: bool| {
                    bare.set(v);
                    bump(bare_changes);
                },
                test_id = Some("s8-checkbox"),
            )
            Counter(name = "checkbox changes", count = bare_changes, of = "s8-checkbox")
            Checkbox(
                label = Some("With a label".to_string()),
                value = labelled,
                on_change = move |v: bool| {
                    labelled.set(v);
                    bump(labelled_changes);
                },
                test_id = Some("s8-checkbox-label"),
            )
            Counter(name = "labelled changes", count = labelled_changes, of = "s8-checkbox-label")
            RadioGroup(
                test_id = Some("s8-radio-group"),
                value = plan,
                on_change = move |id: String| {
                    plan.set(id);
                    bump(plan_changes);
                },
                options = vec![
                    RadioOption::new("free", "Free").test_id("s8-radio-free"),
                    RadioOption::new("pro", "Pro").test_id("s8-radio-pro"),
                    RadioOption::new("team", "Team").test_id("s8-radio-team"),
                ],
            )
            text(test_id = "s8-radio-value") { move || format!("radio value: {}", plan.get()) }
            Counter(name = "radio changes", count = plan_changes, of = "s8-radio")
        }
    }
}

/// 9. The native `button` and `toggle` primitives with `min_hit_size`.
#[component]
fn NativeControls() -> Element {
    let button = signal(0u32);
    let flips = signal(0u32);
    let on = signal(false);
    ui! {
        Section(
            title = "9. Native button and toggle",
            steps = "A UIKit/Material/HTML button and a switch, each 28 pt tall with min_hit_size 44. Press 6 pt outside each: it fires from slop. This is the part only a device proves.",
        ) {
            view(style = Line()) {
                button(
                    label = "Native",
                    style = NativeSmall(),
                    test_id = "s9-button",
                    on_click = move || bump(button),
                )
                toggle(
                    value = on,
                    style = NativeSwitch(),
                    test_id = "s9-toggle",
                    on_change = move |v: bool| {
                        on.set(v);
                        bump(flips);
                    },
                )
            }
            view(style = Line()) {
                Counter(name = "button", count = button, of = "s9-button")
                Counter(name = "toggle", count = flips, of = "s9-toggle")
            }
        }
    }
}

/// 10. Press-down, raw touch and long press, all with slop.
#[component]
fn TouchKinds() -> Element {
    let down = signal(0u32);
    let longs = signal(0u32);
    let report = signal(String::from("no touch yet"));
    let long_press = runtime_core::long_press(LongPressRecognizer::new(), move || bump(longs));
    ui! {
        Section(
            title = "10. Press-down, touch positions, long press",
            steps = "Press-down button: a press in slop fires on the down, not the lift. Touch box (16 pt slop): press beside it and read the phase and position, which are the finger's, outside the box. Long-press box: hold in its slop for the usual delay: once. Pressables have no long press of their own, so this one is a view with a long-press recognizer.",
        ) {
            view(style = Line()) {
                SmallButton(count = down, id = "s10-down", activation = PressActivation::Down)
                Counter(name = "down presses", count = down, of = "s10-down")
            }
            view(style = Line()) {
                view(
                    style = TouchProbe(),
                    test_id = "s10-touch",
                    on_touch = move |ev: &TouchEvent| {
                        report.set(format!(
                            "{:?} local ({:.0}, {:.0}) window ({:.0}, {:.0})",
                            ev.phase, ev.position.x, ev.position.y, ev.window_position.x, ev.window_position.y
                        ));
                        TouchResponse::OBSERVED
                    },
                ) {}
                text(test_id = "s10-touch-report") { move || report.get() }
            }
            view(style = Line()) {
                view(
                    style = SmallBox(),
                    test_id = "s10-long",
                    on_touch = move |ev: &TouchEvent| long_press(ev),
                ) {
                    text { "L" }
                }
                Counter(name = "long presses", count = longs, of = "s10-long")
            }
        }
    }
}

/// 11. A disabled control with slop on top of a pressable row.
#[component]
fn DisabledSlop() -> Element {
    let row = signal(0u32);
    let disabled = signal(0u32);
    ui! {
        Section(
            title = "11. Disabled with slop",
            steps = "The small button is disabled. Press it, and press in its slop (still on the row): nothing fires, neither the button nor the row. Press elsewhere on the row: the row fires.",
        ) {
            pressable(style = TapRow(), test_id = "s11-row", on_click = move || bump(row)) {
                text { "Row with a disabled button" }
                SmallButton(count = disabled, id = "s11-button", disabled = true)
            }
            view(style = Line()) {
                Counter(name = "row", count = row, of = "s11-row")
                Counter(name = "disabled button", count = disabled, of = "s11-button")
            }
        }
    }
}

/// 12. A focus-only view with slop, and a slider beside a control with slop.
#[component]
fn FocusAndSlider() -> Element {
    let focused = signal(false);
    let focus_count = signal(0u32);
    let level = signal(50.0f32);
    let beside = signal(0u32);
    ui! {
        Section(
            title = "12. Focus and slider",
            steps = "Focus box: a press in its slop focuses it (it has no press handler). Slider: the small button 4 pt to its right has slop that overlaps the slider's own box; a press there moves the slider, since a view's own box beats a neighbour's slop. A press in the slop on the far side fires the button.",
        ) {
            view(style = Line()) {
                view(
                    style = FocusBox(),
                    test_id = "s12-focus",
                    focusable = true,
                    on_focus_change = move |on: bool| {
                        focused.set(on);
                        if on {
                            bump(focus_count);
                        }
                    },
                ) {}
                text(test_id = "s12-focus-state") { move || format!("focused: {}", focused.get()) }
            }
            Counter(name = "focus gains", count = focus_count, of = "s12-focus")
            view(style = SliderRow()) {
                slider(
                    style = SliderBox(),
                    test_id = "s12-slider",
                    value = level,
                    min = 0.0,
                    max = 100.0,
                    on_change = move |v: f32| level.set(v),
                )
                SmallButton(count = beside, id = "s12-beside")
            }
            text(test_id = "s12-slider-value") { move || format!("slider: {:.0}", level.get()) }
            Counter(name = "beside", count = beside, of = "s12-beside")
        }
    }
}

/// 13. A popover with a small button at its edge.
#[component]
fn PopoverEdge() -> Element {
    let open = signal(false);
    let trigger: Ref<PressableHandle> = Ref::new();
    let edge = signal(0u32);
    let dismissed = signal(0u32);
    let opened = signal(0u32);
    let close: Rc<dyn Fn()> = Rc::new(move || {
        open.set(false);
        bump(dismissed);
    });
    ui! {
        Section(
            title = "13. Popover edge",
            steps = "Open the popover. Its small button is flush with the panel's right edge. Press just outside the panel, beside that button: the popover closes and the button does not fire. Press the button's box: it fires.",
        ) {
            Button(
                label = "Open popover".to_string(),
                tone = tone::Neutral,
                test_id = Some("s13-open"),
                bind_to = Some(trigger),
                on_click = move || {
                    bump(opened);
                    open.set(true);
                },
            )
            if open.get() {
                Popover(
                    test_id = Some("s13-popover"),
                    target = Some(AnchorTarget::from(trigger)),
                    side = ElementSide::Below,
                    align = ElementAlign::Start,
                    min_width = 0.0,
                    bare = true,
                    sheet_on_phone = false,
                    on_dismiss = Some(close.clone()),
                ) {
                    view(style = PopPanel()) {
                        SmallButton(count = edge, id = "s13-edge")
                    }
                }
            }
            view(style = Line()) {
                Counter(name = "opened", count = opened, of = "s13-open")
                Counter(name = "edge button", count = edge, of = "s13-edge")
                Counter(name = "dismissed", count = dismissed, of = "s13-dismiss")
            }
        }
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

pub fn app() -> Element {
    install_idea_theme(light_theme());
    let show = signal(false);
    provide(ShowTapAreas(show));
    let pinned = signal(0u32);

    ui! {
        view(style = Root(), safe_area = SafeAreaSides::TOP) {
            scroll_view(style = Page(), test_id = "page") {
                view(style = Content()) {
                    text(style = Title()) { "Hit slop checklist" }
                    text(style = Hint()) {
                        "Each control has a counter beside it. A press that should reach a control fires once and shows the pressed style while the finger is down."
                    }
                    view(style = Line()) {
                        toggle(
                            value = show,
                            test_id = "tap-areas-toggle",
                            on_change = move |v: bool| show.set(v),
                        )
                        text { "Show tap areas (off by default)" }
                    }
                    NearMiss()
                    Neighbours()
                    RowButton()
                    ScrollerEdge()
                    ListSwipe()
                    ToastCover(pinned = pinned)
                    TextFields()
                    IdeaDefaults()
                    NativeControls()
                    TouchKinds()
                    DisabledSlop()
                    FocusAndSlider()
                    PopoverEdge()
                }
            }
            view(style = Pinned()) {
                SmallButton(count = pinned, id = "s6-pinned")
            }
            ToastHost(placement = ToastPlacement::BottomLeft, test_id = Some("toasts"))
        }
    }
}

/// The Android wrapper's entry (see `examples/README.md`).
pub fn scene_app() -> Element {
    app()
}

/// SDK-handler registration seam. This app registers nothing.
pub fn register_scene_extensions<H: runtime_scene::Host>(
    _registry: &mut runtime_scene::Registry<H>,
) {
}
