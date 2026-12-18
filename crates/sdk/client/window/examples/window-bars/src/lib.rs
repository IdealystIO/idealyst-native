//! `window-bars`: three custom window bars built with the `window` SDK, one
//! at a time, picked from the segmented control under the bar.
//!
//! - **Hidden title bar:** a 52 px header in the theme's primary colour,
//!   with the app's own title and buttons, the traffic lights centred in it
//!   (`set_system_button_placement`), and the header's content kept clear of
//!   them (`system_button_insets`).
//! - **Frameless:** no system buttons at all; the bar draws its own
//!   minimise, maximise / restore and close, the middle one swapping its icon
//!   with `is_maximized`.
//! - **Tinted title bar:** the standard title bar, tinted to a style token
//!   (`use_title_bar_color`), so it follows the dark-theme switch.
//!
//! Every bar dims while the window is inactive (`is_active`), and the body
//! shows the state signals and the insets as they change. Press and drag a
//! custom bar to move the window; double-click it to zoom (or whatever the
//! system's title-bar setting says).

use std::rc::Rc;

use idea_ui::{
    install_idea_theme_schemes, light_theme, dark_theme, set_idea_color_scheme, tokens, IconButton,
    IconButtonVariant, SegmentOption, SegmentedControl, Stack, StackGap, StackPadding, Switch, Typography,
};
use runtime_core::{
    component, effect, rx, signal, stylesheet, ui, ColorScheme, Element, Length, Signal, StyleRules,
};
use window::{DragRegion, Frame, SystemButtonPlacement};

/// The custom bars' height: taller than the system's title bar, which is
/// what centring the traffic lights is for.
const BAR_HEIGHT: f32 = 52.0;
/// A bar's opacity while the window is inactive, as the system fades its
/// own title bar.
const INACTIVE_OPACITY: f32 = 0.55;

/// The bar choices, as the segmented control's ids.
const HIDDEN: &str = "hidden";
const FRAMELESS: &str = "frameless";
const TINTED: &str = "tinted";

/// The bar on show.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bar {
    Hidden,
    Frameless,
    Tinted,
}

impl Bar {
    /// The bar a segmented-control id names.
    fn from_id(id: &str) -> Self {
        match id {
            HIDDEN => Bar::Hidden,
            FRAMELESS => Bar::Frameless,
            _ => Bar::Tinted,
        }
    }
}

stylesheet! {
    pub Screen<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_grow: 1.0,
            background: t.color.background(),
        }
    }
}

stylesheet! {
    /// The hidden title bar's header: the primary colour, the full bar
    /// height, its content in a row.
    pub PrimaryBar<idea_ui::IdeaThemeRef> {
        base(t) {
            height: BAR_HEIGHT,
            flex_direction: runtime_core::FlexDirection::Row,
            align_items: runtime_core::AlignItems::Center,
            gap: t.spacing.sm(),
            padding_right: t.spacing.md(),
            background: t.intent.primary.solid_bg(),
        }
    }
}

stylesheet! {
    /// The frameless bar: a quiet surface with a bottom rule.
    pub SurfaceBar<idea_ui::IdeaThemeRef> {
        base(t) {
            height: BAR_HEIGHT,
            flex_direction: runtime_core::FlexDirection::Row,
            align_items: runtime_core::AlignItems::Center,
            gap: t.spacing.sm(),
            padding_left: t.spacing.md(),
            padding_right: t.spacing.sm(),
            background: t.color.surface_alt(),
            border_bottom_width: 1.0,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    /// Text on the primary header.
    pub OnPrimary<idea_ui::IdeaThemeRef> {
        base(t) {
            color: t.intent.primary.solid_text(),
            font_weight: runtime_core::FontWeight::SemiBold,
        }
    }
}

stylesheet! {
    /// Text on the frameless bar.
    pub OnSurface<idea_ui::IdeaThemeRef> {
        base(t) {
            color: t.color.text(),
            font_weight: runtime_core::FontWeight::SemiBold,
        }
    }
}

stylesheet! {
    /// Takes the room between a bar's title and its buttons.
    pub Fill<()> {
        base(_t) {
            flex_grow: 1.0,
        }
    }
}

/// A bar's content, faded while the window is inactive.
fn dimmed(active: bool) -> StyleRules {
    StyleRules {
        flex_grow: Some(1.0.into()),
        flex_direction: Some(runtime_core::FlexDirection::Row.into()),
        align_items: Some(runtime_core::AlignItems::Center.into()),
        opacity: Some(if active { 1.0 } else { INACTIVE_OPACITY }.into()),
        ..StyleRules::default()
    }
}

/// The room the traffic lights take at the bar's leading edge.
fn clear_of_buttons(left: f32) -> StyleRules {
    StyleRules { width: Some(Length::Px(left).into()), ..StyleRules::default() }
}

/// Hidden title bar: the traffic lights stay, centred in the header.
#[component]
fn HiddenBar() -> Element {
    let insets = window::system_button_insets();
    let active = window::is_active();
    let shared: Rc<dyn Fn()> = Rc::new(|| runtime_core::log_info!("window-bars: share"));
    ui! {
        DragRegion {
            view(style = PrimaryBar()) {
                view(style = move || clear_of_buttons(insets.get().left))
                view(style = move || dimmed(active.get())) {
                    text(style = OnPrimary()) { "Window bars" }
                    view(style = Fill())
                    IconButton(
                        icon = Some(icons_lucide::SHARE),
                        variant = IconButtonVariant::Soft,
                        label = Some("Share".to_string()),
                        on_click = shared,
                        test_id = Some("share"),
                    )
                }
            }
        }
    }
}

/// Frameless: the bar's own window buttons, driven by the window's state.
#[component]
fn FramelessBar() -> Element {
    let maximized = window::is_maximized();
    let active = window::is_active();
    let minimize: Rc<dyn Fn()> = Rc::new(window::minimize);
    let restore: Rc<dyn Fn()> = Rc::new(window::restore);
    let maximize: Rc<dyn Fn()> = Rc::new(window::maximize);
    let close: Rc<dyn Fn()> = Rc::new(window::close);
    ui! {
        DragRegion {
            view(style = SurfaceBar()) {
                view(style = move || dimmed(active.get())) {
                    text(style = OnSurface()) { "Window bars" }
                    view(style = Fill())
                    IconButton(
                        icon = Some(icons_lucide::MINUS),
                        variant = IconButtonVariant::Ghost,
                        label = Some("Minimise".to_string()),
                        on_click = minimize,
                        test_id = Some("minimise"),
                    )
                    if maximized.get() {
                        IconButton(
                            icon = Some(icons_lucide::COPY),
                            variant = IconButtonVariant::Ghost,
                            label = Some("Restore".to_string()),
                            on_click = restore.clone(),
                            test_id = Some("restore"),
                        )
                    } else {
                        IconButton(
                            icon = Some(icons_lucide::SQUARE),
                            variant = IconButtonVariant::Ghost,
                            label = Some("Maximise".to_string()),
                            on_click = maximize.clone(),
                            test_id = Some("maximise"),
                        )
                    }
                    IconButton(
                        icon = Some(icons_lucide::X),
                        variant = IconButtonVariant::Ghost,
                        label = Some("Close".to_string()),
                        on_click = close,
                        test_id = Some("close"),
                    )
                }
            }
        }
    }
}

/// The standard title bar, tinted to the primary colour's soft fill. The
/// token resolves inside the `rx!`, so a theme swap re-tints it.
#[component]
fn TintedBar() -> Element {
    window::use_title_bar_color(rx!(Some(tokens().intent.primary.soft_bg().resolve())));
    ui! { view {} }
}

/// The window's state, as the signals report it.
#[component]
fn StateReadout() -> Element {
    let maximized = window::is_maximized();
    let fullscreen = window::is_fullscreen();
    let active = window::is_active();
    let insets = window::system_button_insets();
    ui! {
        Stack(gap = StackGap::Xs) {
            Typography(content = rx!(format!("Maximised: {}", maximized.get())))
            Typography(content = rx!(format!("Full screen: {}", fullscreen.get())))
            Typography(content = rx!(format!("Active: {}", active.get())))
            Typography(content = rx!({
                let i = insets.get();
                format!("System buttons take {} × {} px", i.left, i.top)
            }))
        }
    }
}

/// Put the window in the frame `bar` needs.
fn show_bar(bar: Bar) {
    match bar {
        Bar::Hidden => {
            window::set_system_button_placement(Some(SystemButtonPlacement::centered_in(BAR_HEIGHT)));
            window::set_frame(Frame::HiddenTitleBar);
        }
        Bar::Frameless => window::set_frame(Frame::Frameless),
        Bar::Tinted => window::set_frame(Frame::Standard),
    }
}

/// The app.
pub fn app() -> Element {
    install_idea_theme_schemes(light_theme(), dark_theme());
    let bar: Signal<String> = signal(HIDDEN.to_string());
    let dark = signal(runtime_core::color_scheme() == ColorScheme::Dark);
    effect!({
        show_bar(Bar::from_id(&bar.get()));
    });
    let pick: Rc<dyn Fn(String)> = Rc::new(move |id| bar.set(id));
    let set_dark: Rc<dyn Fn(bool)> = Rc::new(move |on| {
        dark.set(on);
        set_idea_color_scheme(if on { ColorScheme::Dark } else { ColorScheme::Light });
    });
    let options = vec![
        SegmentOption::new(HIDDEN, "Hidden title bar"),
        SegmentOption::new(FRAMELESS, "Frameless"),
        SegmentOption::new(TINTED, "Tinted title bar"),
    ];
    ui! {
        view(style = Screen()) {
            match Bar::from_id(&bar.get()) {
                Bar::Hidden => { HiddenBar() }
                Bar::Frameless => { FramelessBar() }
                Bar::Tinted => { TintedBar() }
            }
            Stack(gap = StackGap::Md, padding = StackPadding::Xl) {
                SegmentedControl(value = bar, on_change = pick, options = options, test_id = Some("bar"))
                Switch(label = Some("Dark theme".to_string()), value = dark, on_change = set_dark, test_id = Some("dark"))
                StateReadout()
            }
        }
    }
}

/// No SDK payloads to register: `DragRegion` is a plain component.
pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}
