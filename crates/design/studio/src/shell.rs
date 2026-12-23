//! The studio's one screen: the design files and the project's images
//! beside the stage, and the stage's footer under the renders (the view mode and route at the
//! start, the connection and **Follow edits** at the end). No header: the
//! renders take the window's full height, which is what lets the page
//! stand in a narrow preview pane.

use std::cell::RefCell;
use std::rc::Rc;

use idea_ui::{
    install_idea_theme, light_theme, tone, Alert, ControlSize, ElementAlign, Field, FieldSize, List, ListItem, SegmentOption,
    SegmentedControl, Select, SelectOption, SelectSize, Stack, StackAlign, StackAxis, StackGap, StackPadding, Switch, Tooltip,
    Typography, TypographyKind,
};
use idea_ui_layout::{Blank, ListPhase, ListStates, Page, PageVariant, SplitMode, SplitView, StateMessage, Toolbar};
use runtime_core::{
    after_animation_frame, component, effect, on_scope_drop, rx, signal, stylesheet, ui, untrack, Element,
    AlignItems, FlexDirection, JustifyContent, LayoutSubscription, Length, Overflow, Position, Ref, Signal, StyleRules,
    Transform, ViewHandle,
};

use crate::assets::{AssetsPanel, Images};
use crate::bridge;
use crate::design3::{Format3, HarnessPanel, LookSwitch, ThemePicker};
use crate::logic::{self, DesignEvent, Entry, Follow, Mode, Revised, Route, Width};

/// The page's state. Every field is a signal, so the struct is a copy of
/// handles that callbacks and components share.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Studio {
    /// The project's design files, and whether the server has listed them yet.
    models: Signal<Vec<Entry>>,
    listed: Signal<bool>,
    /// The open file, `""` for none.
    current: Signal<String>,
    /// Open each file an agent writes (off: pinned to `current`).
    follow: Signal<bool>,
    mode: Signal<String>,
    custom: Signal<String>,
    /// The open app's routes (empty for a screen) and the chosen one.
    routes: Signal<Vec<Route>>,
    route: Signal<String>,
    /// Why the latest revision isn't drawn, if it isn't.
    problem: Signal<Option<String>>,
    /// The open file's event stream dropped and is retrying: its edits
    /// aren't arriving, so the footer says so.
    lost: Signal<bool>,
    /// Bumped to mount fresh renders.
    epoch: Signal<u64>,
    vocabulary_ready: Signal<bool>,
    /// Whether a revision has arrived for the open file.
    has_source: Signal<bool>,
    /// Whether the mounted renders have drawn (so they take revisions in place).
    drawn: Signal<bool>,
    /// The project's images and their panel's upload state.
    images: Images,
    /// A format-3 design's mode, theme, props harness and event log.
    d3: Format3,
}

std::thread_local! {
    /// The project's event stream and the open design's, held for as long
    /// as they should listen.
    static PROJECT_STREAM: RefCell<Option<bridge::Stream>> = const { RefCell::new(None) };
    static DESIGN_STREAM: RefCell<Option<bridge::Stream>> = const { RefCell::new(None) };
}

/// The studio, mounted by the web entry.
pub fn app() -> Element {
    ui! { StudioScreen() }
}

impl Studio {
    /// A studio with nothing listed or drawn yet, open on `current`.
    fn new(current: String) -> Self {
        Studio {
            models: signal(Vec::new()),
            listed: signal(false),
            current: signal(current),
            follow: signal(true),
            mode: signal(Mode::Both.id().to_string()),
            custom: signal(String::from("768")),
            routes: signal(Vec::new()),
            route: signal(String::new()),
            problem: signal(None),
            lost: signal(false),
            epoch: signal(0),
            vocabulary_ready: signal(false),
            has_source: signal(false),
            drawn: signal(false),
            images: Images::new(),
            d3: Format3::new(),
        }
    }
}

#[component]
fn StudioScreen() -> Element {
    install_idea_theme(light_theme());
    let s = Studio::new(logic::path_from_hash(&bridge::hash()).unwrap_or_default());
    bridge::install(
        move |metadata| {
            on_ready(s, &metadata);
            runtime_shared::host::request_flush();
        },
        move |event| {
            s.d3.on_event(&event);
            runtime_shared::host::request_flush();
        },
    );
    bridge::fetch_text("/vocabulary.json", move |result| {
        match result {
            Ok(text) => {
                bridge::set_vocabulary(text);
                s.vocabulary_ready.set(true);
            }
            Err(error) => s.problem.set(Some(format!("The kit vocabulary didn't load: {error}"))),
        }
        runtime_shared::host::request_flush();
    });
    let project = bridge::Stream::open("/live/project", &["models", "assets"], move |name, data| {
        on_project(s, name, &data);
        runtime_shared::host::request_flush();
    });
    PROJECT_STREAM.with(|p| *p.borrow_mut() = project);
    bridge::on_hash_change(move |hash| {
        s.current.set(logic::path_from_hash(&hash).unwrap_or_default());
        runtime_shared::host::request_flush();
    });
    effect(move || {
        let path = s.current.get();
        untrack(|| connect(s, path));
    });
    ui! { StudioPage(s = s) }
}

/// The page: the file list beside the stage, edge to edge and the
/// window's full height. It has no header and no toolbar: every row above
/// the renders is height a preview pane can't spare. A narrow toolbar, if
/// one comes, goes in the page's `toolbar` slot.
#[component]
fn StudioPage(#[prop(required, static)] s: Studio) -> Element {
    let open = rx!(!s.current.get().is_empty());
    let close: Rc<dyn Fn()> = Rc::new(move || open_file(s, String::new()));
    ui! {
        Page(
            variant = PageVariant::Blank,
            body = ui! {
                SplitView(
                    mode = SplitMode::Nav,
                    open = open,
                    on_close = Some(close),
                    grow = true,
                    first = ui! { Sidebar(s = s) },
                    second = ui! { Stage(s = s) },
                )
            },
        )
    }
}

/// Open `path` (empty: none), through the URL so back and reload agree.
fn open_file(s: Studio, path: String) {
    bridge::set_hash(&path);
    s.current.set(path);
}

/// Mount fresh renders: they read the current request as they load.
fn remount(s: Studio) {
    bridge::forget_frames();
    s.drawn.set(false);
    // `update`, not `set(peek() + 1)`: two remounts in one turn must both
    // count, and `peek` reads the committed value, not one staged earlier
    // in the same turn.
    s.epoch.update(|e| e + 1);
}

/// Show the open app's route `id`: rewrite the request the frames read
/// and mount fresh renders. The request is built from `id` itself, never
/// read back from `s.route`: the write is staged until the turn's flush,
/// so a read here would still see the previous route (#3912).
fn show_route(s: Studio, id: String) {
    if let Some(source) = bridge_source() {
        bridge::set_request(s.d3.request(&source, Some(id.as_str()).filter(|r| !r.is_empty())));
    }
    s.route.set(id);
    remount(s);
}

/// Listen to `path`'s design stream, dropping the previous file's.
fn connect(s: Studio, path: String) {
    DESIGN_STREAM.with(|d| *d.borrow_mut() = None);
    s.routes.set(Vec::new());
    s.route.set(String::new());
    s.problem.set(None);
    s.lost.set(false);
    s.has_source.set(false);
    s.d3.reset();
    remount(s);
    if path.is_empty() {
        return;
    }
    let url = format!("/live/events?path={}", logic::query_escape(&path));
    let stream = bridge::Stream::open(&url, &["revision", "problem"], move |name, data| {
        on_design(s, name, &data);
        runtime_shared::host::request_flush();
    });
    DESIGN_STREAM.with(|d| *d.borrow_mut() = stream);
}

fn on_design(s: Studio, name: &str, data: &str) {
    match DesignEvent::parse(name, data) {
        Some(DesignEvent::Revision { source, .. }) => {
            let routes = logic::routes(&source);
            // The route this revision draws: the chosen one while the app
            // still has it, else its first. Held here and passed on, since
            // the write below is staged and `s.route` reads the old route
            // until the turn's flush (#3912).
            let mut route = s.route.peek();
            if !routes.iter().any(|r| r.id == route) {
                route = routes.first().map(|r| r.id.clone()).unwrap_or_default();
                s.route.set(route.clone());
            }
            s.routes.set(routes);
            s.lost.set(false);
            // A design that changed format can't be taken in place.
            let flipped = s.d3.on_source(&source);
            bridge::set_request(s.d3.request(&source, Some(route.as_str()).filter(|r| !r.is_empty())));
            s.has_source.set(true);
            if flipped || !s.drawn.peek() || bridge::frame_count() == 0 {
                return remount(s);
            }
            // Each drawn render takes the revision in place, keeping the
            // state, scroll and route it can.
            let answers: Vec<Revised> = bridge::revise_all(&source).iter().map(|a| Revised::parse(a)).collect();
            if answers.is_empty() || answers.contains(&Revised::Reload) {
                return remount(s);
            }
            match answers.into_iter().find_map(|a| if let Revised::Failed(e) = a { Some(e) } else { None }) {
                Some(error) => s.problem.set(Some(error)),
                None => s.problem.set(None),
            }
        }
        Some(DesignEvent::Problem { error, .. }) => {
            s.lost.set(false);
            s.problem.set(Some(error));
        }
        None => match name {
            "lost" => s.lost.set(true),
            "open" => s.lost.set(false),
            _ => {}
        },
    }
}

/// A render's report after loading.
fn on_ready(s: Studio, metadata: &str) {
    let value: serde_json::Value = serde_json::from_str(metadata).unwrap_or_default();
    match value["error"].as_str() {
        Some(error) => s.problem.set(Some(error.to_owned())),
        None => {
            s.drawn.set(true);
            s.problem.set(None);
        }
    }
}

fn on_project(s: Studio, name: &str, data: &str) {
    if name == "assets" {
        return s.images.on_event(data);
    }
    if name != "models" {
        return;
    }
    let Ok(event) = serde_json::from_str::<logic::Models>(data) else { return };
    s.models.set(event.models.clone());
    s.listed.set(true);
    let open = s.current.peek();
    if s.follow.peek() && !open.is_empty() && !event.models.iter().any(|m| m.path == open) {
        // The open file went away: follow to what is left.
        return open_file(s, logic::replacement(&event.models).unwrap_or_default());
    }
    if !s.follow.peek() || event.written.is_empty() {
        return;
    }
    let current = s.current.peek();
    let current = Some(current.as_str()).filter(|c| !c.is_empty());
    match logic::follow(current, &s.routes.peek(), &event.written, &event.models) {
        Follow::Stay => {}
        Follow::Open(path) => open_file(s, path),
        Follow::Route(id) => show_route(s, id),
    }
}

/// The request's source, read back (the studio keeps one copy of it, in
/// the bridge, for the renders).
fn bridge_source() -> Option<String> {
    let request: serde_json::Value = serde_json::from_str(&bridge::request()).ok()?;
    request["source"].as_str().map(str::to_owned)
}

/// The stage's footer: the view mode, Custom's width and an app's route at
/// the start; the connection, when it drops, and **Follow edits** at the
/// end, away from the controls that change what is drawn. A
/// [`Toolbar`] row, so on a narrow stage the end wraps under the start
/// rather than squeezing the mode control.
#[component]
fn StageFooter(#[prop(required, static)] s: Studio) -> Element {
    let options: Vec<SegmentOption> = Mode::ALL
        .into_iter()
        .map(|m| {
            SegmentOption::new(
                m.id(),
                match m {
                    Mode::Both => "Both",
                    Mode::Phone => "Phone",
                    Mode::Desktop => "Desktop",
                    Mode::Fit => "Fit",
                    Mode::Custom => "Custom",
                },
            )
        })
        .collect();
    let pick: Rc<dyn Fn(String)> = Rc::new(move |id: String| {
        if s.mode.peek() != id {
            s.mode.set(id);
            remount(s);
        }
    });
    let width: Rc<dyn Fn(String)> = Rc::new(move |text: String| s.custom.set(text));
    let follow: Rc<dyn Fn(bool)> = Rc::new(move |on: bool| s.follow.set(on));
    let look: Rc<dyn Fn(String)> = Rc::new(move |id: String| {
        if s.d3.pick_look(id) {
            remount(s);
        }
    });
    ui! {
        view(style = FooterBar(), test_id = "studio-footer") {
            Toolbar(
                start = ui! {
                    Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
                        SegmentedControl(value = rx!(s.mode.get()), on_change = pick, options = options, size = ControlSize::Sm)
                        if s.mode.get() == Mode::Custom.id() {
                            Field(
                                value = s.custom,
                                on_change = width.clone(),
                                placeholder = Some("Width".to_string()),
                                accessibility_label = Some("Custom width in pixels".to_string()),
                                size = FieldSize::Sm,
                                width = Some(CUSTOM_WIDTH_FIELD),
                            )
                        }
                        match s.routes.get() {
                            routes => { RoutePicker(s = s, routes = routes.clone()) }
                        }
                        LookSwitch(f = s.d3, on_pick = look.clone())
                        ThemePicker(f = s.d3)
                    }
                },
                end = ui! {
                    Stack(axis = StackAxis::Row, gap = StackGap::Md, align = StackAlign::Center) {
                        if s.lost.get() {
                            Typography(content = "Disconnected · retrying", kind = TypographyKind::BodySm, muted = true)
                        }
                        Tooltip(text = "Open each design file as it's written, so the preview follows the agent's edits", align = ElementAlign::End) {
                            Switch(
                                label = Some("Follow edits".to_string()),
                                value = s.follow,
                                on_change = follow,
                                size = ControlSize::Sm,
                                test_id = Some("studio-follow"),
                            )
                        }
                    }
                },
            )
        }
    }
}

/// The open app's routes; nothing for a screen.
#[component]
fn RoutePicker(#[prop(required, static)] s: Studio, #[prop(static)] routes: Vec<Route>) -> Element {
    let options: Vec<SelectOption> = routes.iter().map(|r| SelectOption::new(r.id.clone(), format!("{} · {}", r.label, r.path))).collect();
    let choose: Rc<dyn Fn(String)> = Rc::new(move |id: String| show_route(s, id));
    ui! {
        if !routes.is_empty() {
            Select(value = s.route, on_change = choose.clone(), options = options.clone(), size = SelectSize::Sm)
        }
    }
}

/// The project's design files, then its images.
#[component]
fn Sidebar(#[prop(required, static)] s: Studio) -> Element {
    let models = s.models;
    ui! {
        Stack(gap = StackGap::Lg, padding = StackPadding::Sm) {
            ListStates(
                phase = rx!(if s.listed.get() { ListPhase::Ready } else { ListPhase::Loading }),
                is_empty = rx!(models.get().is_empty()),
                blank = Blank::new("No design files yet").body("design_new writes one."),
                rows = move || ui! {
                    List {
                        for entry in models, key = entry.path.clone() {
                            ModelRow(s = s, entry = entry.clone())
                        }
                    }
                },
            )
            HarnessPanel(f = s.d3)
            AssetsPanel(images = s.images)
        }
    }
}

#[component]
fn ModelRow(#[prop(required, static)] s: Studio, #[prop(required, static)] entry: Entry) -> Element {
    let path = entry.path.clone();
    let active = rx!(s.current.get() == path);
    let target = entry.path.clone();
    let press: Rc<dyn Fn()> = Rc::new(move || open_file(s, target.clone()));
    // Live: the row stays mounted (keyed by path) while its file's kind changes.
    let models = s.models;
    let named = entry.path.clone();
    let label = rx!(logic::label_in(&models.get(), &named));
    let shown = entry.path.clone();
    ui! {
        ListItem(
            label = label,
            active = active,
            on_press = Some(press),
            // The open file's mark leads the row, where a long name can't push it out.
            leading = Some(ui! {
                if s.current.get() == shown {
                    Typography(content = "●", kind = TypographyKind::Caption, tone = Some(tone::Primary.into()))
                }
            }),
        )
    }
}

/// The renders, with the problem banner laid over their foot, and the
/// footer under them.
#[component]
fn Stage(#[prop(required, static)] s: Studio) -> Element {
    let body = rx!(s.problem.get());
    ui! {
        view(style = StageColumn()) {
            view(style = StageArea(), test_id = "studio-stage") {
                StageContent(s = s)
                // Over the renders, not above them: a banner that took
                // a row would shrink every render each time a save broke
                // and grow them back on the next good one. At the foot,
                // beside the footer, so it never covers the scale
                // captions or the top of the design, where most edits land.
                if s.problem.get().is_some() {
                    view(style = BannerSeat(), test_id = "studio-banner") {
                        Alert(
                            title = rx!(if s.drawn.get() { "Showing the last good revision".to_string() } else { "Not drawn".to_string() }),
                            body = body.clone(),
                            tone = tone::Danger,
                        )
                    }
                }
            }
            StageFooter(s = s)
        }
    }
}

/// What the stage shows: a prompt, the wait for the first revision, or
/// the renders.
#[component]
fn StageContent(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        match (s.epoch.get(), s.vocabulary_ready.get() && s.has_source.get(), s.current.get().is_empty()) {
            (_, _, true) => {
                // idealyst-lint-disable-next-line prefer-list-states -- the stage holds renders, not a list's rows
                StateMessage(title = "Pick a design", body = Some("Choose a screen or app from the list. It redraws as the file changes.".to_string()), test_id = "studio-empty")
            }
            (_, false, false) => {
                // idealyst-lint-disable-next-line prefer-list-states -- the stage holds renders, not a list's rows
                StateMessage(title = "Waiting for the design", body = Some("The first revision draws here.".to_string()), test_id = "studio-waiting")
            }
            (epoch, true, false) => {
                Renders(s = s, epoch = *epoch)
            }
        }
    }
}

/// One render per width of the current mode, mounted afresh for each
/// `epoch`.
#[component]
fn Renders(#[prop(required, static)] s: Studio, #[prop(static)] epoch: u64) -> Element {
    let _ = epoch;
    let mode = Mode::from_id(&s.mode.peek());
    let widths = logic::widths(mode, &s.custom.peek());
    // Format 3 with a light and a dark mode: each frame in the look's
    // mode, every width twice for Both.
    let frames = logic::frames(&widths, untrack(|| s.d3.look()));
    let captioned = frames.len() > 1;
    ui! {
        view(style = RenderRow()) {
            for frame in frames {
                Render(s = s, width = frame.0, look = frame.1, captioned = captioned)
            }
        }
    }
}

/// One `<iframe>` of the renderer. A fixed width shrinks with the stage
/// (its box takes a share of the row in proportion to its width, up to the
/// width itself) and the frame inside keeps the full width, scaled down to
/// the box, so the design always lays out at its real viewport width.
#[component]
fn Render(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] width: Width,
    #[prop(static)] look: Option<&'static str>,
    #[prop(static)] captioned: bool,
) -> Element {
    let box_width = signal(0.0_f32);
    let seat: Ref<ViewHandle> = Ref::new();
    watch_width(seat.clone(), box_width);
    let want = move || match width {
        Width::Px(_) if Mode::from_id(&s.mode.get()) == Mode::Custom => Some(logic::custom_width(&s.custom.get())),
        Width::Px(px) => Some(px),
        Width::Fill => None,
    };
    let scale = move || match want() {
        Some(px) if box_width.get() > 0.0 => (box_width.get() / px).clamp(MIN_SCALE, 1.0),
        _ => 1.0,
    };
    let name = match width {
        Width::Px(px) if px == logic::PHONE_WIDTH => "Phone",
        _ => "Desktop",
    };
    // Side by side with its other mode (Both): the caption says which.
    let name = match look {
        Some(mode) if untrack(|| s.d3.look()) == Some(logic::Look::Both) => format!("{name} · {mode}"),
        _ => name.to_string(),
    };
    // The width and, when shrunk to fit, how far.
    let caption = rx!(match want() {
        Some(px) => logic::caption(&name, px, scale()),
        None => String::new(),
    });
    // The column takes a share of the row in proportion to its width,
    // never wider than the width; a fill render takes the whole row.
    let column_style = move || {
        let mut rules = StyleRules {
            flex_direction: Some(FlexDirection::Column),
            flex_basis: Some(Length::Px(0.0).into()),
            flex_shrink: Some(1.0.into()),
            min_width: Some(Length::Px(0.0).into()),
            ..Default::default()
        };
        match want() {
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
    let frame = Element::from(
        webview::WebView(webview::WebViewProps { url: webview::url(logic::render_url(look)), ..Default::default() }).with_style(frame_style),
    );
    ui! {
        view(style = column_style, bind = seat) {
            if captioned {
                Typography(content = caption.clone(), kind = TypographyKind::Caption, muted = true)
            }
            view(style = RenderSeat()) {
                view(style = stale_style) {
                    frame
                }
            }
        }
    }
}

/// The smallest a side-by-side render shrinks, so a very narrow window
/// still shows something legible to scroll to.
const MIN_SCALE: f32 = 0.1;
/// How faint a drawing is while the newest revision can't be drawn.
const STALE_OPACITY: f32 = 0.45;
/// The Custom width field's width: four digits and room to edit them.
const CUSTOM_WIDTH_FIELD: f32 = 96.0;
/// The widest the problem banner gets over a wide stage, so a long error
/// wraps into a readable column instead of one line across the renders.
const BANNER_MAX_WIDTH: f32 = 720.0;
/// The banner over the renders.
const BANNER_Z: i32 = 10;
/// A width change smaller than this is layout noise, not a resize.
const WIDTH_EPSILON: f32 = 0.5;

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
    /// The stage: the renders filling the height, the footer under them.
    StageColumn<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    /// Where the renders draw: everything the footer leaves. Relative, so
    /// the banner lays over it.
    StageArea<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
            position: Position::Relative,
            padding: t.spacing.md(),
        }
    }
}

stylesheet! {
    /// The problem banner, laid over the foot of the renders and centred,
    /// so it moves nothing when it comes and goes.
    BannerSeat<idea_ui::IdeaThemeRef> {
        base(t) {
            position: Position::Absolute,
            left: t.spacing.md(),
            right: t.spacing.md(),
            bottom: t.spacing.md(),
            max_width: Length::Px(BANNER_MAX_WIDTH),
            margin_left: Length::Auto,
            margin_right: Length::Auto,
            z_index: BANNER_Z,
        }
    }
}

stylesheet! {
    /// The footer: a compact band under the renders, ruled off from them.
    FooterBar<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            padding_left: t.spacing.md(),
            padding_right: t.spacing.md(),
            padding_top: t.spacing.xs(),
            padding_bottom: t.spacing.xs(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            background: t.color.surface(),
        }
    }
}

stylesheet! {
    /// A render's frame: a surface with a border, so the phone's edge and
    /// the desktop's stand out from the page.
    RenderSeat<idea_ui::IdeaThemeRef> {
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
    /// The renders side by side, centred, sharing the stage's height.
    RenderRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Stretch,
            flex_grow: 1.0,
            gap: t.spacing.lg(),
            min_height: Length::Px(0.0),
        }
    }
}

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod route_tests;
