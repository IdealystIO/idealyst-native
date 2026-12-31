//! `Example` and `Code`: a source file, and the component it defines running
//! above it.

use std::rc::Rc;

use codeblock::code_block;
use icons_lucide::{CHECK, CLOUD_OFF, COPY, MONITOR_OFF, X};
use idea_theme::IdeaThemeRef;
use idea_ui::{variant, Button, Skeleton, SkeletonWidth};
use idealyst::accessibility::Role;
use idealyst::{
    after_ms_scoped, component, component_styles, derived, memo, on_defer, platform, signal, spawn_then, stylesheet, ui,
    AlignItems, Color, Element, FlexDirection, FontWeight, Gradient, GradientKind, GradientStop, Handler, IconData,
    JustifyContent, Length, Overflow, Platform, Position, TextAlign, Tokenized,
};

use crate::context;
use crate::theme::{mono, palette, scheme};

/// A live example over its source. `file` is the file in `src/examples/`
/// that defines the component placed inside.
#[component(declarative, children)]
pub fn Example(#[prop(static)] file: String, children: Vec<Element>) -> Element {
    ui! { ExampleBox(file = file) { children } }
}

#[component(children)]
fn ExampleBox(#[prop(static)] file: String, children: Vec<Element>) -> Element {
    ui! {
        view(style = ExampleStyles::root(), a11y_role = Role::Group, a11y_label = file.clone()) {
            Stage { children }
            Source(file = file.clone())
        }
    }
}

component_styles! {
    pub Example<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                border_width: 1.0,
                border_color: t.color.border(),
                border_radius: t.radius.lg(),
                overflow: Overflow::Hidden,
            }
        }
    }
}

/// A source file with nothing running: something a page can't show, such as a
/// server function.
#[component]
pub fn Code(#[prop(static)] file: String) -> Element {
    ui! {
        view(style = ExampleStyles::root(), a11y_role = Role::Group, a11y_label = file.clone()) {
            Source(file = file)
        }
    }
}

/// Where the example runs, or why it can't.
#[component(children)]
pub(crate) fn Stage(children: Vec<Element>) -> Element {
    let platforms = context::page().and_then(|p| p.entry.page.platforms);
    let missing = missing_here(platform(), platforms);
    ui! {
        view(style = StageStyles::root()) {
            if let Some((title, body)) = missing {
                StageMessage(glyph = MONITOR_OFF, title = title, body = body)
            } else {
                children
            }
        }
    }
}

component_styles! {
    pub(crate) Stage<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                min_height: 208.0,
                padding_vertical: t.spacing.xxl(),
                padding_horizontal: t.spacing.xl(),
                background: t.color.control(),
                border_bottom_width: 1.0,
                border_bottom_color: t.color.border(),
            }
        }
        slot message { base(t) { flex_direction: FlexDirection::Column, align_items: AlignItems::Center, gap: t.spacing.sm() } }
        slot title {
            base(t) {
                font_size: t.typography.body_size(),
                font_weight: FontWeight::Medium,
                text_align: TextAlign::Center,
                color: t.color.text(),
            }
        }
        slot body { base(t) { font_size: t.typography.body_size(), text_align: TextAlign::Center, color: t.color.text_muted() } }
    }
}

/// A stage with something to say instead of an example.
#[component]
fn StageMessage(
    #[prop(static, required)] glyph: IconData,
    title: String,
    body: String,
    retry: Option<Handler>,
) -> Element {
    ui! {
        view(style = StageStyles::message()) {
            icon(data = glyph, size = 24.0, color = || idea_ui::tokens().color.text_muted().resolve())
            text(style = StageStyles::title()) { title }
            text(style = StageStyles::body()) { body }
            if let Some(retry) = retry {
                Button(label = "Retry", variant = variant::Outlined, on_click = retry)
            }
        }
    }
}

stylesheet! {
    /// The box a lazy example arrives in. Its default fills a screen and takes
    /// no height from what it holds, which would draw a tall example over the
    /// source under it.
    pub LazyExampleStyle<IdeaThemeRef> {
        base(_t) { flex_direction: FlexDirection::Column, width: Length::pct(100.0) }
    }
}

/// An example whose code is still arriving. It has the stage's height, so the
/// page doesn't move when the example does arrive.
#[component]
pub fn ExampleLoading() -> Element {
    ui! { Skeleton(width = SkeletonWidth::Full, height = 144.0) }
}

/// An example whose code didn't arrive.
#[component]
pub fn ExampleFailed(#[prop(required)] retry: Handler) -> Element {
    ui! {
        StageMessage(
            glyph = CLOUD_OFF,
            title = "This example didn't load",
            body = "Check your connection and try again.",
            retry = Some(retry),
        )
    }
}

/// The platforms a page can say it runs on: the key `docs-build` writes, the
/// name in a table, and the name in a sentence.
pub(crate) const PLATFORMS: [(&str, &str, &str); 6] = [
    ("web", "Web", "web"),
    ("ios", "iOS", "iOS"),
    ("android", "Android", "Android"),
    ("macos", "macOS", "macOS"),
    ("windows", "Windows", "Windows"),
    ("linux", "Linux", "Linux"),
];

fn key(platform: Platform) -> &'static str {
    match platform {
        Platform::Web => "web",
        Platform::Ios => "ios",
        Platform::Android => "android",
        Platform::MacOs => "macos",
        other => other.canonical(),
    }
}

/// What to say when the page's `Platforms` leaves out `here`. A platform the
/// table has no row for (a TV, a terminal) is never said to be missing.
fn missing_here(here: Platform, platforms: Option<&[&str]>) -> Option<(String, String)> {
    let platforms = platforms?;
    let here = key(here);
    let (.., name) = PLATFORMS.iter().find(|(k, ..)| *k == here).filter(|_| !platforms.contains(&here))?;
    let runs: Vec<&str> = PLATFORMS.iter().filter(|(k, ..)| platforms.contains(k)).map(|(.., name)| *name).collect();
    let list = match runs.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => return None,
    };
    Some((format!("This example doesn't run on {name}"), format!("It runs on {list}.")))
}

/// The example's source, from the page.
#[component]
fn Source(#[prop(static)] file: String) -> Element {
    let text = context::page()
        .and_then(|p| p.entry.page.sources.iter().find(|(f, _)| *f == file).map(|(_, text)| *text))
        .unwrap_or_default();
    ui! { SourceBox(name = format!("{file}.rs"), code = text.trim_end().to_string(), rust = true) }
}

/// Source longer than this is folded.
const FOLD_OVER: usize = 18;
/// A line of source, in px.
const LINE: f32 = 20.0;

/// A file's name, a copy button and its text. A long file is folded: the whole
/// text is there, for search engines and find-in-page, and only its first
/// lines are in view.
#[component]
pub(crate) fn SourceBox(
    #[prop(static)] name: String,
    #[prop(static)] code: String,
    #[prop(static)] rust: bool,
) -> Element {
    let lines = code.lines().count();
    let folds = lines > FOLD_OVER;
    let open = signal(!folds);
    let dark = scheme().dark();
    let text: Rc<str> = code.as_str().into();
    // Each branch below keeps its own.
    let (on_dark, on_light) = (text.clone(), text.clone());
    let window = SourceBoxStyles::window()
        .fold(derived(move || if open.get() { SourceBoxFold::Open } else { SourceBoxFold::Closed }));
    ui! {
        view(style = SourceBoxStyles::root()) {
            view(style = SourceBoxStyles::bar()) {
                text(style = SourceBoxStyles::name()) { name.clone() }
                CopyButton(name = name.clone(), code = text.clone())
            }
            view(style = window) {
                // The colours are drawn into the text, so the other theme is
                // another text.
                if dark.get() {
                    Colored(code = on_dark.clone(), rust = rust, dark = true)
                } else {
                    Colored(code = on_light.clone(), rust = rust)
                }
                if !open.get() {
                    view(style = SourceFade()) {}
                }
            }
            if folds {
                pressable(style = SourceBoxStyles::more(), on_click = move || open.set(!open.peek())) {
                    text(style = SourceBoxStyles::more_label()) {
                        move || if open.get() { "Show less".to_string() } else { format!("Show all {lines} lines") }
                    }
                }
            }
        }
    }
}

component_styles! {
    pub(crate) SourceBox<IdeaThemeRef> {
        slot root { base(t) { flex_direction: FlexDirection::Column, background: t.color.surface_alt() } }
        slot bar {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                gap: t.spacing.md(),
                padding_left: t.spacing.lg(),
                padding_right: t.spacing.sm(),
                padding_vertical: t.spacing.xs(),
            }
        }
        slot name { base(t) { font_size: t.typography.body_sm_size(), font_weight: FontWeight::Medium, color: t.color.text_muted() } }
        slot window {
            base(_t) { flex_direction: FlexDirection::Column, position: Position::Relative }
            variant fold {
                #[default]
                open(_t) {}
                // Twelve lines and a half: half a line says there is more.
                closed(_t) { height: 256.0, overflow: Overflow::Hidden }
            }
        }
        slot code {
            base(t) {
                // Its whole height, cut off by a folded window: shrunk to fit it, it
                // would scroll inside.
                flex_shrink: 0.0,
                font_family: mono(),
                font_size: t.typography.body_sm_size(),
                line_height: LINE,
                padding_left: t.spacing.lg(),
                padding_right: t.spacing.lg(),
                padding_top: t.spacing.xs(),
                padding_bottom: t.spacing.lg(),
            }
        }
        slot more {
            base(t) {
                align_items: AlignItems::Center,
                padding_vertical: t.spacing.md(),
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
            state hovered(t) { background: t.color.border() }
        }
        slot more_label { base(t) { font_size: t.typography.body_size(), font_weight: FontWeight::Medium, color: t.color.text() } }
    }
}

stylesheet! {
    // Over the last lines of folded source.
    SourceFade<IdeaThemeRef> {
        base(t) {
            position: Position::Absolute,
            left: 0.0,
            right: 0.0,
            bottom: 0.0,
            height: 72.0,
            background_gradient: fade_to(t.color.surface_alt()),
        }
    }
}

fn fade_to(color: Tokenized<Color>) -> Gradient {
    let clear = Tokenized::Literal(Color("transparent".into()));
    Gradient {
        kind: GradientKind::Linear { angle_deg: 180.0 },
        stops: vec![GradientStop { offset: 0.0, color: clear }, GradientStop { offset: 1.0, color }],
    }
}

/// Source in one theme's colours.
#[component]
fn Colored(
    #[prop(static, required)] code: Rc<str>,
    #[prop(static)] rust: bool,
    #[prop(static)] dark: bool,
) -> Element {
    let colors = palette(dark);
    let runs = if rust {
        codeblock::rust::spans(&code, &colors)
    } else {
        vec![(code.to_string(), Color(colors.ink.into()))]
    };
    code_block(runs).with_style(SourceBoxStyles::code()).into()
}

/// How long the button says how the copy went.
const SAID_MS: i32 = 2000;

#[derive(Clone, Copy, PartialEq)]
enum Copy {
    Ready,
    Done,
    Refused,
}

#[component]
fn CopyButton(#[prop(static)] name: String, #[prop(required)] code: Rc<str>) -> Element {
    let state = signal(Copy::Ready);
    // From this component's scope: a timer started in the clipboard task's own
    // callback would have nothing to belong to, and never fire.
    on_defer(state, move |now: &Copy, _| {
        if *now != Copy::Ready {
            after_ms_scoped(SAID_MS, move || state.set(Copy::Ready));
        }
    });
    let glyph = memo(move || match state.get() {
        Copy::Ready => COPY,
        Copy::Done => CHECK,
        Copy::Refused => X,
    });
    let copy = move || {
        let code = code.clone();
        spawn_then(async move { clipboard::set_text(&code).await }, move |result| {
            state.set(if result.is_ok() { Copy::Done } else { Copy::Refused });
        });
    };
    ui! {
        pressable(style = CopyButtonStyles::root(), on_click = copy, a11y_label = format!("Copy {name}")) {
            icon(data = move || glyph.get(), size = 15.0, color = || idea_ui::tokens().color.text_muted().resolve())
            text(style = CopyButtonStyles::label()) {
                move || match state.get() {
                    Copy::Ready => "Copy",
                    Copy::Done => "Copied",
                    Copy::Refused => "Couldn't copy",
                }
            }
        }
    }
}

component_styles! {
    pub(crate) CopyButton<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.xs(),
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.sm(),
            }
            state hovered(t) { background: t.color.border() }
        }
        slot label { base(t) { font_size: t.typography.body_sm_size(), font_weight: FontWeight::Medium, color: t.color.text_muted() } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-12, the words: what a reader is told where the SDK has no mechanism.
    /// A chart in a lazy example was drawn over the source below it: the
    /// framework's own box starts from no height and shrinks to nothing.
    #[test]
    fn a_lazy_example_has_its_own_height() {
        let rules = idealyst::resolve_style(&LazyExampleStyle().into_style_application());
        assert!(rules.flex_basis.is_none() && rules.flex_grow.is_none() && rules.min_height.is_none());
    }

    #[test]
    fn an_example_says_where_it_runs_when_it_cannot_run_here() {
        let on = Some(&["web", "ios", "android"][..]);
        assert_eq!(missing_here(Platform::Web, on), None);
        assert_eq!(missing_here(Platform::Web, None), None);
        let (title, body) = missing_here(Platform::Custom("windows"), on).unwrap();
        assert_eq!(title, "This example doesn't run on Windows");
        assert_eq!(body, "It runs on web, iOS and Android.");
        assert_eq!(missing_here(Platform::MacOs, Some(&["web"])).unwrap().1, "It runs on web.");
        assert_eq!(missing_here(Platform::TvOs, on), None);
    }
}
