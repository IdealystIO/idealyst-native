//! The stage (spec 3868 UI-3, UI-4): the frames, or the state that says why
//! there are none, with the errors of a save over them.
//!
//! Each width is its own `<iframe>` of the renderer. All frames of a row
//! share one scale: each takes a share of the row in proportion to its
//! width, up to its width, so sizes can be compared, and the frame inside
//! keeps the full width, scaled down to the box, so the design always lays
//! out at its real viewport width.

use std::cell::RefCell;
use std::rc::Rc;

use icons_lucide::{FILE_CLOCK, FILE_X, MONITOR_X, MOUSE_POINTER_CLICK, SHAPES};
use idea_ui::{
    tone, variant, Button, ButtonSize, ButtonVariant, Spinner, Stack, StackAlign, StackAxis, StackGap, Tooltip, Typography, TypographyKind,
    MONO_FONT_STACK,
};
use idea_ui_layout::StateMessage;
use runtime_core::{
    after_animation_frame, component, on_scope_drop, rx, signal, stylesheet, ui, untrack, AlignItems, Element,
    FlexDirection, FontFamily, JustifyContent, LayoutSubscription, Length, Overflow, Position, Ref, Signal, StyleRules, Transform,
    ViewHandle,
};

use crate::copy::CopyForAgent;
use crate::logic::{self, Stage, Width};
use crate::project_renderer::ProjectNotice;
use crate::shell::{Form, Studio};
use crate::theme_page::ThemeFilePage;

/// The frames' gap, their inset from the stage's edges, and the alert's.
const FRAME_GAP: f32 = 16.0;
const STAGE_INSET: f32 = 12.0;
const ALERT_INSET: f32 = 16.0;
/// The alert's widest: centred before anything drew, or over the frames.
const NEVER_DRAWN_WIDTH: f32 = 480.0;
const STALE_WIDTH: f32 = 720.0;
/// The alert over the frames.
const ALERT_Z: i32 = 10;
/// How faint the last good save is while the newest can't be drawn.
const STALE_OPACITY: f32 = 0.45;
/// The smallest a frame shrinks, so a very narrow window still shows
/// something legible.
const MIN_SCALE: f32 = 0.1;
/// A width change smaller than this is layout noise, not a resize.
const WIDTH_EPSILON: f32 = 0.5;
/// How long a first load takes before the stage says it is opening.
const OPENING_AFTER_MS: i32 = 300;

/// The stage's content and, over its foot, a save's errors.
#[component]
pub(crate) fn StageArea(#[prop(required, static)] s: Studio) -> Element {
    let width = signal(0.0_f32);
    let seat: Ref<ViewHandle> = Ref::new();
    watch_width(seat.clone(), width);
    ui! {
        view(style = StageSeat(), test_id = "studio-stage", bind = seat) {
            if matches!(s.stage(), Stage::Frames { .. }) {
                ProjectNotice(s = s)
            }
            match s.stage_key() {
                key => { StageContent(s = s, stage = key.0.clone(), stage_width = width) }
            }
            if s.stage() == (Stage::Frames { stale: true }) {
                view(style = AlertSeat(), test_id = "studio-banner") {
                    ErrorPanel(s = s, never_drawn = false)
                }
            }
        }
    }
}

/// What the stage shows for `stage`, apart from the stale alert.
#[component]
fn StageContent(#[prop(required, static)] s: Studio, #[prop(required, static)] stage: Stage, #[prop(required, static)] stage_width: Signal<f32>) -> Element {
    let never_drawn_width = || StyleRules {
        flex_direction: Some(FlexDirection::Column),
        max_width: Some(Length::Px(NEVER_DRAWN_WIDTH).into()),
        width: Some(Length::Percent(100.0).into()),
        ..Default::default()
    };
    let labels = s.labels.get();
    let name = s.open_name();
    match stage {
        Stage::Idle => ui! {
            // idealyst-lint-disable-next-line prefer-list-states -- the stage holds frames, not a list's rows
            StateMessage(icon = Some(MOUSE_POINTER_CLICK), title = labels.pick_title.clone(), body = Some(labels.pick_body.clone()), test_id = "studio-idle")
        },
        Stage::Empty => ui! {
            // idealyst-lint-disable-next-line prefer-list-states -- the stage holds frames, not a list's rows
            StateMessage(icon = Some(SHAPES), title = labels.empty_title.clone(), body = Some(labels.empty_body.clone()), test_id = "studio-nothing")
        },
        Stage::Removed => {
            let path = s.current.peek();
            let title = (labels.removed_title)(&logic::stem(&path));
            let body = (labels.removed_body)(&path);
            ui! {
                // idealyst-lint-disable-next-line prefer-list-states -- the stage holds frames, not a list's rows
                StateMessage(icon = Some(FILE_X), title = title, body = Some(body), test_id = "studio-removed")
            }
        }
        Stage::Theme => ui! { ThemeFilePage(s = s) },
        Stage::Old(format) => {
            let text = logic::old_reference(&s.current.peek(), format);
            let copied: Rc<dyn Fn() -> String> = Rc::new(move || text.clone());
            let title = (labels.format_title)(&name, format);
            let body = labels.format_body.to_string();
            let copy_labels = labels.clone();
            let action = ui! { CopyForAgent(text = copied, labels = copy_labels) };
            ui! {
                // idealyst-lint-disable-next-line prefer-list-states -- the stage holds frames, not a list's rows
                StateMessage(icon = Some(FILE_CLOCK), title = title, body = Some(body), action = Some(action), test_id = "studio-old")
            }
        }
        Stage::Renderer(why) => {
            let retry: Rc<dyn Fn()> = Rc::new(move || s.retry_renderer());
            let action = ui! { Button(label = labels.try_again.clone(), on_click = retry, variant = variant::Outlined, size = ButtonSize::Sm) };
            ui! {
                // idealyst-lint-disable-next-line prefer-list-states -- the stage holds frames, not a list's rows
                StateMessage(icon = Some(MONITOR_X), title = labels.renderer_title.clone(), body = Some(why), action = Some(action), test_id = "studio-renderer")
            }
        }
        Stage::Opening => ui! { Opening(title = (labels.opening)(&name)) },
        Stage::NeverDrawn => ui! {
            view(style = NeverDrawnSeat()) {
                view(style = never_drawn_width) {
                    ErrorPanel(s = s, never_drawn = true)
                }
            }
        },
        Stage::Frames { .. } => ui! { Frames(s = s, stage_width = stage_width) },
    }
}

/// The spinner, once a first load has taken a moment.
#[component]
fn Opening(#[prop(static)] title: String) -> Element {
    let shown = signal(false);
    let task = runtime_core::after_ms(OPENING_AFTER_MS, move || {
        shown.set(true);
        runtime_shared::host::request_flush();
    });
    on_scope_drop(move || drop(task));
    ui! {
        view(style = NeverDrawnSeat(), test_id = "studio-opening") {
            if shown.get() {
                Stack(gap = StackGap::Sm, align = StackAlign::Center) {
                    Spinner()
                    Typography(content = title.clone(), muted = true)
                }
            }
        }
    }
}

/// The frames: one per width of the width choice and per mode shown,
/// mounted afresh for each epoch.
#[component]
fn Frames(#[prop(required, static)] s: Studio, #[prop(required, static)] stage_width: Signal<f32>) -> Element {
    let custom = s.custom.peek();
    let widths = logic::widths(logic::Mode::from_id(&s.mode.peek()), custom);
    let modes: Vec<Option<String>> = match untrack(|| s.frame_modes()) {
        modes if modes.is_empty() => vec![None],
        modes => modes.into_iter().map(Some).collect(),
    };
    let (width_count, mode_count) = (widths.len(), modes.len());
    let rows = logic::rows(&widths, &modes);
    let several = mode_count > 1;
    let stacked = runtime_core::memo(move || logic::stacked(s.form() == Form::Phone, width_count, mode_count, stage_width.get()));
    let direction = move || StyleRules {
        flex_direction: Some(if stacked.get() { FlexDirection::Column } else { FlexDirection::Row }),
        justify_content: Some(JustifyContent::Center),
        align_items: Some(AlignItems::Stretch),
        flex_grow: Some(1.0.into()),
        flex_basis: Some(Length::Px(0.0).into()),
        min_height: Some(Length::Px(0.0).into()),
        gap: Some(Length::Px(FRAME_GAP).into()),
        ..Default::default()
    };
    ui! {
        view(style = FramesColumn(), test_id = "studio-frames") {
            for row in rows {
                view(style = direction) {
                    for frame in row {
                        Render(s = s, width = frame.0, mode = frame.1.clone(), several = several, stacked = stacked)
                    }
                }
            }
            if s.blank.get() && !s.problem.get().is_some() {
                Typography(content = (s.labels.get().draws_nothing)(&s.open_name()), kind = TypographyKind::BodySm, muted = true)
                if !s.d3.samples.get() {
                    Button(label = s.labels.get().props.turn_samples_on, on_click = Rc::new(move || s.d3.set_samples(true)) as Rc<dyn Fn()>, size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                }
            }
        }
    }
}

/// One frame and its caption.
#[component]
fn Render(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] width: Width,
    #[prop(static)] mode: Option<String>,
    #[prop(static)] several: bool,
    #[prop(required, static)] stacked: runtime_core::Memo<bool>,
) -> Element {
    let box_width = signal(0.0_f32);
    let seat: Ref<ViewHandle> = Ref::new();
    watch_width(seat.clone(), box_width);
    let custom = logic::Mode::from_id(&s.mode.peek()) == logic::Mode::Custom;
    let want = move || match width {
        Width::Px(_) if custom => Some(s.custom.get()),
        Width::Px(px) => Some(px),
        Width::Fill => None,
    };
    let scale = move || match want() {
        Some(px) if box_width.get() > 0.0 => (box_width.get() / px).clamp(MIN_SCALE, 1.0),
        _ => 1.0,
    };
    let labels = s.labels.get();
    let name = match width {
        Width::Fill => labels.fit.clone(),
        _ if custom => labels.custom.clone(),
        Width::Px(px) if px == logic::PHONE_WIDTH => labels.phone.clone(),
        Width::Px(_) => labels.desktop.clone(),
    };
    // Beside its other mode, the caption says which.
    let said = mode.as_ref().filter(|_| several).map(|m| match m.as_str() {
        logic::DARK => labels.dark.clone(),
        logic::LIGHT => labels.light.clone(),
        other => other.to_owned(),
    });
    let join = labels.caption.clone();
    let caption = rx!({
        let width = want().unwrap_or_else(|| box_width.get());
        let parts = if width > 0.0 {
            logic::caption_parts(&name, said.as_deref(), width, scale())
        } else {
            vec![name.clone()]
        };
        join(&parts.iter().map(String::as_str).collect::<Vec<_>>())
    });
    // A share of the row in proportion to the width, never wider than it;
    // stacked, a share of the column's height at no more than the width.
    let column_style = move || {
        let mut rules = StyleRules {
            flex_direction: Some(FlexDirection::Column),
            flex_basis: Some(Length::Px(0.0).into()),
            flex_shrink: Some(1.0.into()),
            min_width: Some(Length::Px(0.0).into()),
            min_height: Some(Length::Px(0.0).into()),
            ..Default::default()
        };
        match want() {
            Some(px) if stacked.get() => {
                rules.flex_grow = Some(1.0.into());
                rules.width = Some(Length::Percent(100.0).into());
                rules.max_width = Some(Length::Px(px).into());
                rules.align_self = Some(runtime_core::AlignSelf::Center);
            }
            Some(px) => {
                rules.flex_grow = Some(px.into());
                rules.max_width = Some(Length::Px(px).into());
            }
            None => rules.flex_grow = Some(1.0.into()),
        }
        rules
    };
    let stale_style = move || StyleRules {
        flex_grow: Some(1.0.into()),
        overflow: Some(Overflow::Hidden),
        opacity: Some(if s.problem.get().is_some() { STALE_OPACITY } else { 1.0 }.into()),
        ..Default::default()
    };
    let frame_style = move || {
        let k = scale();
        StyleRules {
            width: Some(match want() {
                Some(px) => Length::Px(px),
                None => Length::Percent(100.0),
            }
            .into()),
            height: Some(Length::Percent(100.0 / k).into()),
            // Taller than its box before scaling: a flex item would be
            // shrunk back to the box's height.
            flex_shrink: Some(0.0.into()),
            transform: Some(vec![Transform::Scale(k)]),
            transform_origin: Some((Length::Px(0.0), Length::Px(0.0))),
            ..Default::default()
        }
    };
    let build = untrack(|| s.project.build_drawn());
    let frame = Element::from(
        webview::WebView(webview::WebViewProps { url: webview::url(logic::render_url(build.as_deref(), mode.as_deref())), ..Default::default() })
            .with_style(frame_style),
    );
    ui! {
        view(style = column_style, bind = seat) {
            Typography(content = caption.clone(), kind = TypographyKind::Overline, muted = true)
            view(style = FrameSeat()) {
                view(style = stale_style) {
                    frame
                }
            }
        }
    }
}

/// Why a save isn't drawn: three errors at most, **Copy for your agent**,
/// **Open** the file they are in when it is another, and the warnings'
/// count.
#[component]
fn ErrorPanel(#[prop(required, static)] s: Studio, #[prop(static)] never_drawn: bool) -> Element {
    ui! {
        match s.problem.get() {
            None => {}
            Some(broken) => {
                ErrorCard(s = s, never_drawn = never_drawn, broken = broken.clone())
            }
        }
    }
}

#[component]
fn ErrorCard(#[prop(required, static)] s: Studio, #[prop(static)] never_drawn: bool, #[prop(required, static)] broken: crate::shell::Broken) -> Element {
    let labels = s.labels.get();
    let title = if never_drawn { (labels.never_drawn_title)(&s.open_name()) } else { labels.last_good_title.clone() };
    // Without records, the server's text.
    let text = (!broken.problems.iter().any(|p| p.is_error())).then(|| broken.error.clone());
    let reference: Rc<dyn Fn() -> String> = {
        let broken = broken.clone();
        Rc::new(move || match broken.problems.is_empty() {
            true => format!("{}\n{}", s.head_reference(), broken.error),
            false => logic::error_reference(&s.head_reference(), &broken.problems),
        })
    };
    ui! { ErrorAlert(s = s, title = title, text = text, problems = broken.problems.clone(), reference = reference, test_id = "studio-alert") }
}

/// UI-4's alert, for a design that can't be drawn and a theme with errors
/// (UI-11): the title, three errors at most (each its place over its
/// message), **Copy for your agent**, **Open** the file an error is in when
/// that is another than the one open, and the warnings' count. `text` stands
/// in for errors the server gave no records of.
#[component]
pub(crate) fn ErrorAlert(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] title: String,
    #[prop(static)] text: Option<String>,
    #[prop(required, static)] problems: Vec<logic::Problem>,
    #[prop(required, static)] reference: Rc<dyn Fn() -> String>,
    #[prop(required, static)] test_id: &'static str,
) -> Element {
    let labels = s.labels.get();
    let errors: Vec<logic::Problem> = problems.iter().filter(|p| p.is_error()).cloned().collect();
    let warnings: Vec<String> = problems.iter().filter(|p| !p.is_error()).map(|p| format!("{}: {}", p.place(), p.message)).collect();
    let warnings = (!warnings.is_empty()).then(|| ((labels.warnings)(warnings.len()), warnings.join("\n")));
    let shown: Vec<logic::Problem> = errors.iter().take(logic::SHOWN_ERRORS).cloned().collect();
    let more = errors.len() - shown.len();
    let elsewhere = errors.iter().map(|p| p.file.clone()).find(|f| *f != s.current.peek() && s.listed_name(f).is_some());
    let open = elsewhere.map(|file| {
        let label = (labels.open_file)(&s.listed_name(&file).unwrap_or_default());
        let press: Rc<dyn Fn()> = Rc::new(move || s.open_file(file.clone()));
        (label, press)
    });
    ui! {
        view(style = ErrorBox(), test_id = test_id) {
            Typography(content = title, kind = TypographyKind::BodyLg, tone = Some(tone::Danger.into()), weight = Some(runtime_core::FontWeight::SemiBold))
            if let Some(text) = text {
                Typography(content = text, kind = TypographyKind::BodySm)
            }
            for problem in shown {
                view(style = ErrorLine()) {
                    Typography(content = problem.place(), kind = TypographyKind::Caption, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
                    Typography(content = problem.message.clone(), kind = TypographyKind::BodySm)
                }
            }
            if more > 0 {
                Typography(content = (labels.and_more)(more), kind = TypographyKind::Caption, muted = true)
            }
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, wrap = true) {
                CopyForAgent(text = reference, labels = labels.clone())
                if let Some((label, press)) = open {
                    Button(label = label, on_click = press, size = ButtonSize::Sm, variant = variant::Ghost)
                }
                if let Some((count, list)) = warnings {
                    Tooltip(text = list.clone()) {
                        Typography(content = count.clone(), kind = TypographyKind::Caption, muted = true)
                    }
                }
            }
        }
    }
}

/// Keep `into` at `view`'s width while the calling scope lives.
fn watch_width(view: Ref<ViewHandle>, into: Signal<f32>) {
    let held: Rc<RefCell<Option<LayoutSubscription>>> = Rc::new(RefCell::new(None));
    let holder = held.clone();
    // A frame later: the ref is filled at mount, after this runs.
    let task = after_animation_frame(move || {
        if let Some(width) = view.with(|h| h.frame().map(|r| r.width)).flatten() {
            into.set(width);
        }
        let sub = view.with(|h| {
            h.on_layout(move |width, _| {
                if (into.peek() - width).abs() > WIDTH_EPSILON {
                    into.set(width);
                }
            })
        });
        if let Some(sub) = sub {
            *holder.borrow_mut() = Some(sub);
        }
    });
    on_scope_drop(move || {
        drop(task);
        drop(held);
    });
}

stylesheet! {
    /// Everything the footer leaves. Relative, so the alert lays over it.
    StageSeat<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
            position: Position::Relative,
            padding: Length::Px(STAGE_INSET),
            background: t.color.background(),
        }
    }
}

stylesheet! {
    FramesColumn<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            gap: Length::Px(FRAME_GAP),
        }
    }
}

stylesheet! {
    /// A frame: a surface with a border, so the phone's edge and the
    /// desktop's stand out from the stage.
    FrameSeat<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            overflow: Overflow::Hidden,
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.md(),
        }
    }
}

stylesheet! {
    NeverDrawnSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            min_height: Length::Px(0.0),
        }
    }
}

stylesheet! {
    /// The alert over the frames' foot, centred, moving nothing.
    AlertSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            position: Position::Absolute,
            flex_direction: FlexDirection::Column,
            left: Length::Px(ALERT_INSET),
            right: Length::Px(ALERT_INSET),
            bottom: Length::Px(ALERT_INSET),
            max_width: Length::Px(STALE_WIDTH),
            margin_left: Length::Auto,
            margin_right: Length::Auto,
            z_index: ALERT_Z,
        }
    }
}

stylesheet! {
    ErrorBox<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.sm(),
            padding: t.spacing.md(),
            border_width: 1.0,
            border_color: t.intent.danger.solid_bg(),
            border_radius: t.radius.md(),
            background: t.color.surface(),
        }
    }
}

stylesheet! {
    ErrorLine<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
        }
    }
}
