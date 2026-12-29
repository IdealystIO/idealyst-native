//! The stage's footer (spec 3868 UI-5, UI-6): the file side's button, the
//! widths and Custom's width at the start; the connection, an app's route,
//! the mode and theme, and the settings pane's button at the end. When both
//! don't fit on a row the end wraps under the start. On a phone the end is
//! always the second row and its pickers share the width. A token or theme
//! file has no frames, so the widths and pickers give way to saying so.
//!
//! No control may cover another, whatever the row's width: each picker sits
//! in a seat that shrinks to [`PICKER_MIN`] and cuts its value with an
//! ellipsis, and the kit `Select`'s own 160 px floor is overridden.

use std::rc::Rc;

use icons_lucide::{PALETTE, PANEL_LEFT, PANEL_RIGHT, SUN_MOON};
use idea_ui::{
    tone, ControlSize, Field, FieldSize, IconButton, IconButtonVariant, SegmentOption, SegmentedControl, Select, SelectOption,
    SelectSize, SelectSlotStyles, Stack, StackAlign, StackAxis, StackGap, Tag, TagSlotStyles, Tooltip, Typography, TypographyKind,
};
use idea_ui_layout::Toolbar;
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{component, rx, signal, stylesheet, ui, Element, FlexDirection, FlexWrap, IconData, Length, StyleRules};

use crate::logic::{Mode, Route, SYSTEM};
use crate::shell::{Form, Studio};

/// The footer's height, which the file side's foot matches, so their rules
/// meet.
pub(crate) const FOOT_HEIGHT: f32 = 42.0;
/// Custom's width field.
const CUSTOM_WIDTH_FIELD: f32 = 84.0;
const MODE_WIDTH: f32 = 134.0;
const THEME_WIDTH: f32 = 128.0;
const ROUTE_WIDTH: f32 = 160.0;
/// The narrowest a picker or the connection's tag is drawn: its glyph, a few
/// letters and its chevron.
const PICKER_MIN: f32 = 72.0;

#[component]
pub(crate) fn StageFooter(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        view(style = FooterBar(), test_id = "studio-footer") {
            match s.form() {
                Form::Phone => {
                    Toolbar(
                        start = ui! { FooterStart(s = s, phone = true) },
                        below = ui! { FooterEnd(s = s, phone = true) },
                    )
                }
                _ => {
                    Toolbar(
                        start = ui! { FooterStart(s = s, phone = false) },
                        end = ui! { FooterEnd(s = s, phone = false) },
                    )
                }
            }
        }
    }
}

/// The file side's button and the widths; on a phone Custom's width goes to
/// the second row, which has the room.
#[component]
fn FooterStart(#[prop(required, static)] s: Studio, #[prop(static)] phone: bool) -> Element {
    ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
            FilesButton(s = s)
            if s.has_frames_controls() {
                Widths(s = s, custom = !phone)
            } else {
                view(style = Shrinks()) {
                    Typography(content = s.labels.get().no_frames, kind = TypographyKind::BodySm, muted = true)
                }
            }
        }
    }
}

/// The connection, the pickers and the settings pane's button.
#[component]
fn FooterEnd(#[prop(required, static)] s: Studio, #[prop(static)] phone: bool) -> Element {
    ui! {
        view(style = EndRow()) {
            if phone && s.has_frames_controls() && s.mode.get() == Mode::Custom.id() {
                CustomWidth(s = s)
            }
            if s.lost.get() {
                view(style = picker_seat(None, phone)) {
                    Tooltip(text = s.labels.get().disconnected_tooltip) {
                        Tag(
                            label = s.labels.get().disconnected,
                            tone = tone::Warning,
                            styles = shrinking_tag(),
                            test_id = Some("studio-disconnected"),
                        )
                    }
                }
            }
            if s.has_frames_controls() {
                match s.routes.get() {
                    routes => { RoutePicker(s = s, routes = routes.clone(), phone = phone) }
                }
                ModePicker(s = s, phone = phone)
                ThemePicker(s = s, phone = phone)
            }
            SettingsButton(s = s)
        }
    }
}

/// Shows and hides the file side.
#[component]
fn FilesButton(#[prop(required, static)] s: Studio) -> Element {
    let press: Rc<dyn Fn()> = Rc::new(move || s.toggle_files());
    ui! {
        view(style = Fixed()) {
            match s.files_open() {
                open => {
                    PaneButton(
                        icon = PANEL_LEFT,
                        name = if *open { s.labels.get().hide_files } else { s.labels.get().show_files },
                        open = *open,
                        on_press = press.clone(),
                        test_id = "studio-files-button",
                    )
                }
            }
        }
    }
}

/// Shows and hides the settings pane; absent when there is nothing to set.
#[component]
fn SettingsButton(#[prop(required, static)] s: Studio) -> Element {
    let press: Rc<dyn Fn()> = Rc::new(move || s.toggle_settings());
    ui! {
        view(style = Fixed()) {
            match (s.settings_available(), s.settings_open()) {
                (false, _) => {}
                (true, open) => {
                    PaneButton(
                        icon = PANEL_RIGHT,
                        name = if *open { s.labels.get().hide_settings } else { s.labels.get().show_settings },
                        open = *open,
                        on_press = press.clone(),
                        test_id = "studio-settings-button",
                    )
                }
            }
        }
    }
}

/// An icon button filled while its pane is open.
#[component]
fn PaneButton(
    #[prop(required, static)] icon: IconData,
    #[prop(static)] name: String,
    #[prop(static)] open: bool,
    #[prop(required, static)] on_press: Rc<dyn Fn()>,
    #[prop(static)] test_id: &'static str,
) -> Element {
    let look = if open { IconButtonVariant::Soft } else { IconButtonVariant::Ghost };
    ui! {
        IconButton(
            icon = Some(icon),
            label = Some(name.clone()),
            tooltip = Some(name.clone()),
            on_click = on_press,
            tone = tone::Neutral,
            variant = look,
            test_id = Some(test_id),
        )
    }
}

/// **Both | Phone | Desktop | Fit | Custom**, and with `custom` Custom's
/// width.
#[component]
fn Widths(#[prop(required, static)] s: Studio, #[prop(static)] custom: bool) -> Element {
    let labels = s.labels.get();
    let options: Vec<SegmentOption> = Mode::ALL
        .into_iter()
        .map(|m| {
            let label = match m {
                Mode::Both => labels.both.clone(),
                Mode::Phone => labels.phone.clone(),
                Mode::Desktop => labels.desktop.clone(),
                Mode::Fit => labels.fit.clone(),
                Mode::Custom => labels.custom.clone(),
            };
            SegmentOption::new(m.id(), label)
        })
        .collect();
    let pick: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.pick_width(id));
    ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
            SegmentedControl(value = rx!(s.mode.get()), on_change = pick, options = options, size = ControlSize::Sm)
            if custom && s.mode.get() == Mode::Custom.id() {
                CustomWidth(s = s)
            }
        }
    }
}

/// Custom's width in pixels, applied on Enter or on leaving the field.
#[component]
fn CustomWidth(#[prop(required, static)] s: Studio) -> Element {
    let text = signal(format!("{}", s.custom.peek()));
    let apply = move || s.apply_custom_width(text);
    let change: Rc<dyn Fn(String)> = Rc::new(move |typed: String| text.set(typed));
    let key: Rc<dyn Fn(&KeyEvent) -> KeyOutcome> = Rc::new(move |e: &KeyEvent| {
        if e.key == "Enter" {
            apply();
            return KeyOutcome::PreventDefault;
        }
        KeyOutcome::Default
    });
    let focus: Rc<dyn Fn(bool)> = Rc::new(move |focused: bool| {
        if !focused {
            apply();
        }
    });
    let labels = s.labels.get();
    ui! {
        view(style = Fixed()) {
            Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center) {
                Field(
                    value = text,
                    on_change = change,
                    on_key_down = Some(key),
                    on_focus_change = Some(focus),
                    accessibility_label = Some(labels.custom_width.clone()),
                    size = FieldSize::Sm,
                    width = Some(CUSTOM_WIDTH_FIELD),
                    test_id = Some("studio-custom"),
                )
                Typography(content = labels.px.clone(), kind = TypographyKind::BodySm, muted = true)
            }
        }
    }
}

/// An app's routes, when it has two or more.
#[component]
fn RoutePicker(#[prop(required, static)] s: Studio, #[prop(static)] routes: Vec<Route>, #[prop(static)] phone: bool) -> Element {
    let labels = s.labels.get();
    let options: Vec<SelectOption> = routes.iter().map(|r| SelectOption::new(r.id.clone(), (labels.route_option)(&r.label, &r.path))).collect();
    let choose: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.show_route(id));
    ui! {
        if routes.len() > 1 {
            view(style = picker_seat(Some(ROUTE_WIDTH), phone)) {
                Select(
                    value = s.route,
                    on_change = choose.clone(),
                    options = options.clone(),
                    size = SelectSize::Sm,
                    placeholder = Some(labels.route.clone()),
                    styles = shrinking_select(),
                )
            }
        }
    }
}

/// The mode, when the picked theme has more than one.
#[component]
fn ModePicker(#[prop(required, static)] s: Studio, #[prop(static)] phone: bool) -> Element {
    ui! {
        match Some(s.mode_options()).filter(|options| options.len() > 1) {
            Some(options) => {
                ModeSelect(s = s, options = options.clone(), phone = phone)
            }
            None => {}
        }
    }
}

/// The options in order, a rule above the first named mode (UI-6).
pub(crate) fn mode_rows(s: Studio, options: &[String]) -> Vec<SelectOption> {
    let named = options.iter().position(|id| id.starts_with("mode:"));
    options
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let row = SelectOption::new(id.clone(), s.mode_label(id));
            if Some(i) == named && options.iter().take(i).any(|o| o == SYSTEM || !o.starts_with("mode:")) {
                row.rule_before()
            } else {
                row
            }
        })
        .collect()
}

#[component]
fn ModeSelect(#[prop(required, static)] s: Studio, #[prop(static)] options: Vec<String>, #[prop(static)] phone: bool) -> Element {
    let choose: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.d3.pick_look(id));
    let choices = mode_rows(s, &options);
    ui! {
        view(style = picker_seat(Some(MODE_WIDTH), phone)) {
            Select(
                value = s.d3.mode_value,
                on_change = choose,
                options = choices,
                placeholder = Some(s.labels.get().mode),
                leading_icon = Some(SUN_MOON),
                size = SelectSize::Sm,
                styles = shrinking_select(),
                test_id = Some("studio-mode"),
            )
        }
    }
}

/// The theme, when the design offers more than one.
#[component]
fn ThemePicker(#[prop(required, static)] s: Studio, #[prop(static)] phone: bool) -> Element {
    ui! {
        match s.d3.design.get().map(|d| d.themes.into_iter().map(|t| t.name).collect::<Vec<_>>()).filter(|t| t.len() > 1) {
            Some(themes) => {
                ThemeSelect(s = s, themes = themes.clone(), phone = phone)
            }
            None => {}
        }
    }
}

#[component]
fn ThemeSelect(#[prop(required, static)] s: Studio, #[prop(static)] themes: Vec<String>, #[prop(static)] phone: bool) -> Element {
    let choose: Rc<dyn Fn(String)> = Rc::new(move |name: String| s.d3.pick_theme(name));
    let choices: Vec<SelectOption> = themes.iter().map(|t| SelectOption::new(t.clone(), t.clone())).collect();
    ui! {
        view(style = picker_seat(Some(THEME_WIDTH), phone)) {
            Tooltip(text = rx!(s.d3.theme_value.get())) {
                Select(
                    value = s.d3.theme_value,
                    on_change = choose,
                    options = choices,
                    placeholder = Some(s.labels.get().theme),
                    leading_icon = Some(PALETTE),
                    size = SelectSize::Sm,
                    styles = shrinking_select(),
                    test_id = Some("studio-theme"),
                )
            }
        }
    }
}

/// The kit `Select` let shrink below its 160 px floor, its value cut with an
/// ellipsis.
fn shrinking_select() -> SelectSlotStyles {
    SelectSlotStyles::default()
        .trigger(StyleRules { min_width: Some(Length::Px(0.0).into()), ..Default::default() })
        .label(StyleRules { max_lines: Some(1), ..shrinks() })
}

/// The kit `Tag` let shrink with its seat.
fn shrinking_tag() -> TagSlotStyles {
    TagSlotStyles::default()
        .root(shrinks())
        .label(StyleRules { max_lines: Some(1), ..shrinks() })
}

fn shrinks() -> StyleRules {
    StyleRules { flex_shrink: Some(1.0.into()), min_width: Some(Length::Px(0.0).into()), ..Default::default() }
}

/// A picker's seat: `width` wide (its content's width with `None`), giving
/// way down to [`PICKER_MIN`]. On a phone the seats share their row instead,
/// each at most `width`.
fn picker_seat(width: Option<f32>, phone: bool) -> StyleRules {
    let mut rules = StyleRules {
        flex_direction: Some(FlexDirection::Column),
        flex_shrink: Some(1.0.into()),
        min_width: Some(Length::Px(PICKER_MIN).into()),
        ..Default::default()
    };
    if phone {
        rules.flex_grow = Some(1.0.into());
        rules.flex_basis = Some(Length::Px(0.0).into());
        rules.max_width = width.map(|w| Length::Px(w).into());
    } else {
        rules.width = width.map(|w| Length::Px(w).into());
    }
    rules
}

stylesheet! {
    /// The footer: a [`FOOT_HEIGHT`] band under the stage, ruled off from it.
    FooterBar<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            min_height: Length::Px(FOOT_HEIGHT),
            justify_content: runtime_core::JustifyContent::Center,
            padding_left: t.spacing.sm(),
            padding_right: t.spacing.sm(),
            padding_top: t.spacing.xs(),
            padding_bottom: t.spacing.xs(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            background: t.color.surface(),
        }
    }
}

stylesheet! {
    // The end of the footer: it wraps only when its seats are all at their
    // narrowest, so a control is never pushed over another or cut off.
    EndRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: runtime_core::AlignItems::Center,
            justify_content: runtime_core::JustifyContent::FlexEnd,
            column_gap: t.spacing.sm(),
            row_gap: t.spacing.sm(),
            flex_shrink: 1.0,
            flex_grow: 1.0,
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    Shrinks<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    Fixed<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_shrink: 0.0,
        }
    }
}
