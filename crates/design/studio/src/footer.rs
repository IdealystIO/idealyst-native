//! The stage's footer (spec 3868 UI-5, UI-6): the file side's button, the
//! widths and Custom's width at the start; the connection, an app's route,
//! the mode and theme, and the settings pane's button at the end. When both
//! don't fit on a row the end wraps under the start. A token or theme file
//! has no frames, so the widths and pickers give way to saying so.

use std::rc::Rc;

use icons_lucide::{PALETTE, PANEL_LEFT, PANEL_RIGHT, SUN_MOON};
use idea_ui::{
    tone, ControlSize, Field, FieldSize, IconButton, IconButtonVariant, SegmentOption, SegmentedControl, Select, SelectOption, SelectSize,
    Stack, StackAlign, StackAxis, StackGap, Tag, Tooltip, Typography, TypographyKind,
};
use idea_ui_layout::Toolbar;
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{component, rx, signal, stylesheet, ui, Element, FlexDirection, Length, StyleRules};

use crate::logic::{Mode, Route};
use crate::shell::Studio;

/// Custom's width field.
const CUSTOM_WIDTH_FIELD: f32 = 84.0;
const MODE_WIDTH: f32 = 134.0;
const THEME_WIDTH: f32 = 128.0;

#[component]
pub(crate) fn StageFooter(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        view(style = FooterBar(), test_id = "studio-footer") {
            Toolbar(
                start = ui! {
                    Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, wrap = true) {
                        FilesButton(s = s)
                        if s.has_frames_controls() {
                            Widths(s = s)
                        } else {
                            Typography(content = s.labels.get().no_frames, kind = TypographyKind::BodySm, muted = true)
                        }
                    }
                },
                end = ui! {
                    Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, wrap = true) {
                        if s.lost.get() {
                            Tooltip(text = s.labels.get().disconnected_tooltip) {
                                Tag(label = s.labels.get().disconnected, tone = tone::Warning, test_id = Some("studio-disconnected"))
                            }
                        }
                        if s.has_frames_controls() {
                            match s.routes.get() {
                                routes => { RoutePicker(s = s, routes = routes.clone()) }
                            }
                            ModePicker(s = s)
                            ThemePicker(s = s)
                        }
                        SettingsButton(s = s)
                    }
                },
            )
        }
    }
}

/// Shows and hides the file side.
#[component]
fn FilesButton(#[prop(required, static)] s: Studio) -> Element {
    let press: Rc<dyn Fn()> = Rc::new(move || s.toggle_files());
    ui! {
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

/// Shows and hides the settings pane; absent when there is nothing to set.
#[component]
fn SettingsButton(#[prop(required, static)] s: Studio) -> Element {
    let press: Rc<dyn Fn()> = Rc::new(move || s.toggle_settings());
    ui! {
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

/// An icon button filled while its pane is open.
#[component]
fn PaneButton(
    #[prop(required, static)] icon: runtime_core::IconData,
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

/// **Both | Phone | Desktop | Fit | Custom**, and Custom's width.
#[component]
fn Widths(#[prop(required, static)] s: Studio) -> Element {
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
        Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, wrap = true) {
            SegmentedControl(value = rx!(s.mode.get()), on_change = pick, options = options, size = ControlSize::Sm)
            if s.mode.get() == Mode::Custom.id() {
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

/// An app's routes, when it has two or more.
#[component]
fn RoutePicker(#[prop(required, static)] s: Studio, #[prop(static)] routes: Vec<Route>) -> Element {
    let labels = s.labels.get();
    let options: Vec<SelectOption> = routes.iter().map(|r| SelectOption::new(r.id.clone(), (labels.route_option)(&r.label, &r.path))).collect();
    let choose: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.show_route(id));
    ui! {
        if routes.len() > 1 {
            Select(value = s.route, on_change = choose.clone(), options = options.clone(), size = SelectSize::Sm, placeholder = Some(labels.route.clone()))
        }
    }
}

/// The mode, when the picked theme has more than one.
#[component]
fn ModePicker(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        match Some(s.mode_options()).filter(|options| options.len() > 1) {
            Some(options) => {
                ModeSelect(s = s, options = options.clone())
            }
            None => {}
        }
    }
}

#[component]
fn ModeSelect(#[prop(required, static)] s: Studio, #[prop(static)] options: Vec<String>) -> Element {
    let choose: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.d3.pick_look(id));
    let choices: Vec<SelectOption> = options.iter().map(|id| SelectOption::new(id.clone(), s.mode_label(id))).collect();
    ui! {
        view(style = picker_seat(MODE_WIDTH)) {
            Select(
                value = s.d3.mode_value,
                on_change = choose,
                options = choices,
                placeholder = Some(s.labels.get().mode),
                icon = Some(SUN_MOON),
                size = SelectSize::Sm,
                test_id = Some("studio-mode"),
            )
        }
    }
}

/// The theme, when the design offers more than one.
#[component]
fn ThemePicker(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        match s.d3.design.get().map(|d| d.themes.into_iter().map(|t| t.name).collect::<Vec<_>>()).filter(|t| t.len() > 1) {
            Some(themes) => {
                ThemeSelect(s = s, themes = themes.clone())
            }
            None => {}
        }
    }
}

#[component]
fn ThemeSelect(#[prop(required, static)] s: Studio, #[prop(static)] themes: Vec<String>) -> Element {
    let choose: Rc<dyn Fn(String)> = Rc::new(move |name: String| s.d3.pick_theme(name));
    let choices: Vec<SelectOption> = themes.iter().map(|t| SelectOption::new(t.clone(), t.clone())).collect();
    ui! {
        Tooltip(text = rx!(s.d3.theme_value.get())) {
            view(style = picker_seat(THEME_WIDTH)) {
                Select(
                    value = s.d3.theme_value,
                    on_change = choose,
                    options = choices,
                    placeholder = Some(s.labels.get().theme),
                    icon = Some(PALETTE),
                    size = SelectSize::Sm,
                    test_id = Some("studio-theme"),
                )
            }
        }
    }
}

stylesheet! {
    /// The footer: a 42 px band under the stage, ruled off from it.
    FooterBar<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            min_height: Length::Px(42.0),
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

/// A picker's width: the Select's trigger takes its seat's.
fn picker_seat(width: f32) -> StyleRules {
    StyleRules { flex_direction: Some(FlexDirection::Column), width: Some(Length::Px(width).into()), ..Default::default() }
}
