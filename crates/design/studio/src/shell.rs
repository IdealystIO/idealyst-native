//! The studio's one screen (spec 3868 UI-1): the file side, the stage with
//! its footer, and the settings pane, edge to edge with no header. The page's
//! state is [`Studio`]; what arrives from the server and the frames changes
//! it here.
//!
//! The panes follow the window: all three side by side from 1024, the
//! settings pane over the stage under that, and under 768 one at a time,
//! the files first.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme, Toast, ToastHost, ToastPlacement};
use idea_ui_layout::{install_layout_labels, layout_labels, InspectorPhone, Page, PageVariant, SplitMode, SplitView};
use runtime_core::{
    component, current_breakpoint, effect, rx, signal, stylesheet, ui, untrack, Breakpoint, Element, FlexDirection, Length,
    ScheduledTask, Signal,
};
use runtime_vocabulary::key_input::on_key;
use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome, KeyPhase};

use crate::assets::Images;
use crate::bridge;
use crate::design3::Format3;
use crate::files::{Sidebar, FILES_SIDE};
use crate::footer::StageFooter;
use crate::labels::DesignLabels;
use crate::logic::{self, Crate, DesignEvent, Entry, Follow, Kept, Mode, Problem, Revised, Route, Stage, StageInput};
use crate::project_renderer::{protocol_mismatch, ProjectRenderer};
use crate::settings::{SettingsPane, PROPS_TAB};
use crate::stage::StageArea;
use crate::theme_page::Theming;

/// How long after a frame is used Follow edits holds still.
const HOLD_MS: f64 = 5000.0;
/// How long without a connection before the footer says so, so a restart
/// doesn't flash.
const LOST_AFTER_MS: i32 = 2000;
/// The navigation that returns to the route before.
const BACK: &str = "back";

/// The studio's own width (spec 3868 5.15): phone under 768, tablet to
/// 1023, desktop from 1024.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Phone,
    Tablet,
    Desktop,
}

/// Why the latest save isn't drawn: the server's text and its records.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Broken {
    pub(crate) error: String,
    pub(crate) problems: Vec<Problem>,
}

/// The page's state. Every field is a signal, so the struct is a copy of
/// handles that callbacks and components share.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Studio {
    pub(crate) labels: Signal<DesignLabels>,
    /// The project's designs and its token and theme files, and whether the
    /// server has listed them yet.
    pub(crate) models: Signal<Vec<Entry>>,
    pub(crate) themes: Signal<Vec<Entry>>,
    /// The dependency crates designs can place from, and those opened in
    /// the file list (kept).
    pub(crate) crates: Signal<Vec<Crate>>,
    pub(crate) open_crates: Signal<BTreeSet<String>>,
    pub(crate) listed: Signal<bool>,
    /// The open file, `""` for none.
    pub(crate) current: Signal<String>,
    /// Open each file an agent writes.
    pub(crate) follow: Signal<bool>,
    /// The width choice ([`Mode`]) and Custom's width.
    pub(crate) mode: Signal<String>,
    pub(crate) custom: Signal<f32>,
    /// The open app's routes (empty for a screen) and the current one: the
    /// route every frame draws and the picker shows ([`Studio::show_route`]
    /// moves them).
    pub(crate) routes: Signal<Vec<Route>>,
    pub(crate) route: Signal<String>,
    /// The routes left for the current one, for `back`.
    visited: Signal<Vec<String>>,
    /// Why the latest revision isn't drawn, if it isn't.
    pub(crate) problem: Signal<Option<Broken>>,
    /// Why the renderer can't start, if it can't.
    renderer: Signal<Option<String>>,
    /// The server stopped answering.
    pub(crate) lost: Signal<bool>,
    /// Bumped to mount fresh frames.
    epoch: Signal<u64>,
    vocabulary_ready: Signal<bool>,
    /// Whether a revision has arrived for the open file.
    has_source: Signal<bool>,
    /// Whether the mounted frames have drawn (so they take revisions in place).
    drawn: Signal<bool>,
    /// Every frame drew nothing to see.
    pub(crate) blank: Signal<bool>,
    /// The panes: the file side and, at desktop width, the settings pane
    /// (both kept); on a phone whether the files are on screen; under
    /// desktop width whether the settings lie over the stage.
    files: Signal<bool>,
    settings: Signal<bool>,
    phone_list: Signal<bool>,
    settings_over: Signal<bool>,
    /// The settings pane's tab, and the file side's (Files or Images).
    pub(crate) tab: Signal<String>,
    pub(crate) side: Signal<String>,
    pub(crate) filter: Signal<String>,
    /// The row the arrow keys are on, `""` for none.
    pub(crate) cursor: Signal<String>,
    /// Each file's revision when it was last open here.
    pub(crate) seen: Signal<BTreeMap<String, u64>>,
    /// Where the browser keeps this project's choices; `""` until the
    /// project is known, so nothing is written over before it is read.
    store: Signal<String>,
    /// The project's images and their panel's upload state.
    pub(crate) images: Images,
    /// The project's own renderer, and what it draws as the box.
    pub(crate) project: ProjectRenderer,
    /// A format-3 design's theme, mode, props harness and event log.
    pub(crate) d3: Format3,
    /// What the theme surfaces keep while the page is open.
    pub(crate) theming: Theming,
}

std::thread_local! {
    /// The project's event stream and the open design's, held for as long
    /// as they should listen, and the wait before "Disconnected".
    static PROJECT_STREAM: RefCell<Option<bridge::Stream>> = const { RefCell::new(None) };
    static DESIGN_STREAM: RefCell<Option<bridge::Stream>> = const { RefCell::new(None) };
    static LOST_TASK: RefCell<Option<ScheduledTask>> = const { RefCell::new(None) };
}

/// The studio, mounted by the web entry.
pub fn app() -> Element {
    ui! { StudioScreen() }
}

impl Studio {
    /// A studio with nothing listed or drawn yet, open on `current`.
    pub(crate) fn new(current: String) -> Self {
        Studio {
            labels: signal(DesignLabels::english()),
            models: signal(Vec::new()),
            themes: signal(Vec::new()),
            crates: signal(Vec::new()),
            open_crates: signal(BTreeSet::new()),
            listed: signal(false),
            phone_list: signal(current.is_empty()),
            current: signal(current),
            follow: signal(true),
            mode: signal(Mode::Both.id().to_string()),
            custom: signal(logic::CUSTOM_WIDTH),
            routes: signal(Vec::new()),
            route: signal(String::new()),
            visited: signal(Vec::new()),
            problem: signal(None),
            renderer: signal(None),
            lost: signal(false),
            epoch: signal(0),
            vocabulary_ready: signal(false),
            has_source: signal(false),
            drawn: signal(false),
            blank: signal(false),
            files: signal(true),
            settings: signal(true),
            settings_over: signal(false),
            tab: signal(PROPS_TAB.to_string()),
            side: signal(FILES_SIDE.to_string()),
            filter: signal(String::new()),
            cursor: signal(String::new()),
            seen: signal(BTreeMap::new()),
            store: signal(String::new()),
            images: Images::new(),
            project: ProjectRenderer::new(),
            d3: Format3::new(),
            theming: Theming::new(),
        }
    }

    pub(crate) fn form(self) -> Form {
        let at = current_breakpoint().get();
        if at.is_at_least(Breakpoint::Lg) {
            Form::Desktop
        } else if at.is_at_least(Breakpoint::Md) {
            Form::Tablet
        } else {
            Form::Phone
        }
    }

    /// The listed entry at `path`, design or theme file.
    fn entry(self, path: &str) -> Option<Entry> {
        self.models.with(|m| m.iter().find(|e| e.path == path).cloned()).or_else(|| self.themes.with(|t| t.iter().find(|e| e.path == path).cloned()))
    }

    /// The name of the listed file at `path`.
    pub(crate) fn listed_name(self, path: &str) -> Option<String> {
        self.entry(path).map(|e| logic::entry_name(&e))
    }

    /// What the open file is called.
    pub(crate) fn open_name(self) -> String {
        let path = self.current.get();
        self.listed_name(&path).unwrap_or_else(|| logic::stem(&path))
    }

    pub(crate) fn stage(self) -> Stage {
        let current = self.current.get();
        let renderer = self.renderer.get();
        let has_source = self.has_source.get() && self.vocabulary_ready.get();
        let problem = self.problem.with(Option::is_some);
        self.models.with(|models| {
            self.themes.with(|themes| {
                logic::stage(StageInput {
                    current: &current,
                    listed: self.listed.get(),
                    models,
                    themes,
                    renderer: renderer.as_deref(),
                    has_source,
                    problem,
                })
            })
        })
    }

    /// Whether the stage holds the frames, stale or not. TRACKED. A `ui!` `if`
    /// calls it: one on `matches!(…)` is taken for a plain value and never
    /// changes.
    pub(crate) fn shows_frames(self) -> bool {
        matches!(self.stage(), Stage::Frames { .. })
    }

    /// What the stage's content is rebuilt for: everything but whether the
    /// frames are stale, each fresh mount and opened file, and the renderer
    /// the frames load.
    pub(crate) fn stage_key(self) -> (Stage, u64, String, Option<String>) {
        let stage = match self.stage() {
            Stage::Frames { .. } => Stage::Frames { stale: false },
            other => other,
        };
        (stage, self.epoch.get(), self.current.get(), self.project.build_drawn())
    }

    /// Whether the footer offers widths and pickers: not for a theme or
    /// token file, which has no frames.
    pub(crate) fn has_frames_controls(self) -> bool {
        self.stage() != Stage::Theme
    }

    /// Whether there is anything for the settings pane to show.
    pub(crate) fn settings_available(self) -> bool {
        let readable = self.entry(&self.current.get()).is_none_or(|e| e.kind != logic::UNREADABLE);
        readable && matches!(self.stage(), Stage::Frames { .. } | Stage::Opening | Stage::NeverDrawn | Stage::Renderer(_))
    }

    pub(crate) fn files_open(self) -> bool {
        self.form() != Form::Phone && self.files.get()
    }

    /// The footer's `panel-left`: on a phone, back to the files.
    pub(crate) fn toggle_files(self) {
        if untrack(|| self.form()) == Form::Phone {
            self.phone_list.set(true);
        } else {
            self.files.update(|open| !open);
        }
    }

    pub(crate) fn settings_open(self) -> bool {
        match self.form() {
            Form::Desktop => self.settings.get(),
            _ => self.settings_over.get(),
        }
    }

    pub(crate) fn toggle_settings(self) {
        match untrack(|| self.form()) {
            Form::Desktop => self.settings.update(|open| !open),
            _ => self.settings_over.update(|open| !open),
        }
    }

    /// Open `path` (empty: none), through the URL so back and reload agree.
    pub(crate) fn open_file(self, path: String) {
        bridge::set_hash(&path);
        self.show_file(path);
    }

    fn show_file(self, path: String) {
        self.phone_list.set(path.is_empty());
        self.settings_over.set(false);
        self.cursor.set(String::new());
        self.current.set(path);
    }

    /// The file list as it is drawn. TRACKED.
    pub(crate) fn sections(self) -> Vec<logic::Section> {
        logic::sections(&logic::ListInput {
            models: &self.models.get(),
            themes: &self.themes.get(),
            crates: &self.crates.get(),
            filter: &self.filter.get(),
            open: &self.open_crates.get(),
            seen: &self.seen.get(),
        })
    }

    /// Whether crate `name`'s rows show: opened, or the filter found some.
    /// TRACKED.
    pub(crate) fn crate_open(self, name: &str) -> bool {
        !self.filter.get().trim().is_empty() || self.open_crates.with(|open| open.contains(name))
    }

    /// Open or close crate `name` in the file list. While the filter has
    /// text it decides what is open.
    pub(crate) fn toggle_crate(self, name: &str) {
        if !self.filter.peek().trim().is_empty() {
            return;
        }
        self.open_crates.update(|open| {
            let mut open = open.clone();
            if !open.remove(name) {
                open.insert(name.to_owned());
            }
            open
        });
    }

    /// A key in the file side: the arrows move the cursor over the rows,
    /// Enter opens it, Escape clears the filter. Whether the key was used.
    pub(crate) fn file_key(self, key: &str) -> bool {
        if key == "Escape" {
            self.filter.set(String::new());
            self.cursor.set(String::new());
            return true;
        }
        let rows: Vec<String> = untrack(|| self.sections()).into_iter().flat_map(|s| s.rows.into_iter().map(|r| r.path)).collect();
        let cursor = self.cursor.peek();
        let at = rows.iter().position(|p| *p == cursor).or_else(|| rows.iter().position(|p| *p == self.current.peek()));
        match key {
            "ArrowDown" | "ArrowUp" if !rows.is_empty() => {
                let next = match (at, key) {
                    (None, _) => 0,
                    (Some(i), "ArrowDown") => (i + 1).min(rows.len() - 1),
                    (Some(i), _) => i.saturating_sub(1),
                };
                self.cursor.set(rows[next].clone());
                true
            }
            "Enter" => match rows.iter().find(|p| **p == cursor) {
                Some(path) => {
                    self.open_file(path.clone());
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    /// A key pressed with focus in the file side, outside its filter (which
    /// takes its own). Enter is used only while the arrows have a row: the
    /// focused row would otherwise open itself instead of the cursor's.
    pub(crate) fn files_key_event(self, e: &AppKeyEvent) -> KeyOutcome {
        let in_files = e.phase == KeyPhase::Down
            && bridge::focus_within(&self.labels.peek().files)
            && !runtime_shared::focus::text_entry_focused()
            && matches!(e.key.as_str(), "ArrowUp" | "ArrowDown" | "Escape" | "Enter");
        if in_files && self.file_key(&e.key) {
            KeyOutcome::PreventDefault
        } else {
            KeyOutcome::Default
        }
    }

    pub(crate) fn pick_width(self, id: String) {
        if self.mode.peek() != id {
            self.mode.set(id);
            remount(self);
        }
    }

    /// Custom's field was left or Enter was pressed: take its number, moved
    /// into the limits, or put the last width back.
    pub(crate) fn apply_custom_width(self, text: Signal<String>) {
        let width = logic::custom_width(&text.peek()).unwrap_or_else(|| self.custom.peek());
        self.custom.set(width);
        text.set(format!("{width}"));
    }

    /// Go to the open app's route `id`, or `back` to the one before: the
    /// one navigation, from the route picker, a link in any frame or Follow
    /// edits. Every frame and the picker move together; the drawn frames
    /// move in place, and with none drawn fresh ones are mounted.
    ///
    /// The request is built from the new route itself, never read back from
    /// `self.route`: the write is staged until the turn's flush, so a read
    /// here would still see the previous route (#3912).
    pub(crate) fn show_route(self, id: String) {
        let routes = self.routes.peek();
        let has = |id: &str| routes.iter().any(|r| r.id == id);
        let current = self.route.peek();
        let mut visited = self.visited.peek();
        let next = if id == BACK {
            // A route the app has since dropped is passed over.
            let Some(before) = std::iter::from_fn(|| visited.pop()).find(|r| has(r)) else { return };
            before
        } else {
            if !has(&id) {
                return;
            }
            if id != current && !current.is_empty() {
                visited.push(current);
            }
            id
        };
        self.visited.set(visited);
        if let Some(source) = bridge_source() {
            bridge::set_request(self.d3.request(&source, Some(next.as_str())));
        }
        self.route.set(next.clone());
        if !move_frames(&next) {
            remount(self);
        }
    }

    /// What a frame reported: a navigation (`{"navigate"}`), else a
    /// format-3 `emit` or call for the event log.
    pub(crate) fn on_frame_event(self, data: &str) {
        let report: serde_json::Value = serde_json::from_str(data).unwrap_or_default();
        match report["navigate"].as_str() {
            Some(id) => self.show_route(id.to_owned()),
            None => self.d3.on_event(data),
        }
    }

    /// The mode picker's options for the theme drawn.
    pub(crate) fn mode_options(self) -> Vec<String> {
        self.d3.theme_choice().map(|t| logic::mode_choices(&t)).unwrap_or_default()
    }

    pub(crate) fn mode_label(self, id: &str) -> String {
        let labels = self.labels.get();
        match id {
            logic::SYSTEM => labels.system,
            logic::LIGHT => labels.light,
            logic::DARK => labels.dark,
            logic::LIGHT_AND_DARK => labels.light_and_dark,
            named => named.strip_prefix("mode:").unwrap_or(named).to_owned(),
        }
    }

    /// The modes of the frames; empty before the design is read.
    pub(crate) fn frame_modes(self) -> Vec<String> {
        self.d3.mode_choice().map(|m| logic::frame_modes(&m)).unwrap_or_default()
    }

    /// What **Copy for your agent** writes for the open design (UI-14).
    pub(crate) fn head_reference(self) -> String {
        untrack(|| {
            let path = self.current.get();
            let design = self.d3.design.get().unwrap_or_default();
            let name = Some(design.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.open_name());
            let theme = self.d3.drawn_theme().unwrap_or_default();
            let mode = self.d3.mode_choice().unwrap_or_default();
            let default_mode = design.theme.as_deref().and_then(|t| design.theme_choice(t)).map(|t| logic::mode_for(t, ""));
            let changed = design.theme.as_deref().is_some_and(|t| t != theme) || default_mode.is_some_and(|d| d != mode);
            let mode = logic::reference_mode(&mode);
            logic::design_reference(&path, &name, &self.d3.values.get(), changed.then_some((theme.as_str(), mode.as_str())))
        })
    }

    /// The renderer's **Try again**.
    pub(crate) fn retry_renderer(self) {
        self.renderer.set(None);
        load_vocabulary(self);
        remount(self);
    }

    /// Draw the boxed native nodes as themselves again.
    pub(crate) fn unbox(self) {
        self.project.unbox();
        remount(self);
    }

    /// Listen to the server again, from the file list's **Try again**.
    pub(crate) fn reconnect(self) {
        self.lost.set(false);
        listen(self);
        connect(self, self.current.peek());
    }

    /// Follow edits holds still while a settings control has focus or a
    /// frame was just used.
    fn held(self) -> bool {
        bridge::focus_within(&self.labels.peek().settings) || bridge::now_ms() - bridge::last_frame_input() < HOLD_MS
    }

    /// What is kept in the browser.
    fn kept(self) -> Kept {
        Kept {
            width: self.mode.get(),
            custom: self.custom.get(),
            follow: self.follow.get(),
            files: self.files.get(),
            settings: self.settings.get(),
            seen: self.seen.get(),
            crates: self.open_crates.get(),
        }
    }

    /// Take up the choices stored for the project at `root`.
    pub(crate) fn restore(self, root: &str) {
        let key = logic::storage_key(root);
        let stored = bridge::storage_get(&key);
        let mut kept = Kept::read(stored.as_deref());
        // A phone starts at the screen's own width.
        if stored.is_none() && untrack(|| self.form()) == Form::Phone {
            kept.width = Mode::Fit.id().into();
        }
        if kept.width != self.mode.peek() {
            self.mode.set(kept.width);
            remount(self);
        }
        self.custom.set(kept.custom);
        self.follow.set(kept.follow);
        self.files.set(kept.files);
        self.settings.set(kept.settings);
        self.seen.set(kept.seen);
        self.open_crates.set(kept.crates);
        self.store.set(key);
    }
}

#[component]
fn StudioScreen() -> Element {
    install_idea_theme(light_theme());
    let s = Studio::new(logic::path_from_hash(&bridge::hash()).unwrap_or_default());
    let mut kit = (*layout_labels()).clone();
    kit.close = s.labels.peek().close_settings;
    install_layout_labels(kit);
    bridge::install(
        move |metadata| {
            on_ready(s, &metadata);
            runtime_shared::host::request_flush();
        },
        move |event| {
            s.on_frame_event(&event);
            runtime_shared::host::request_flush();
        },
        move |blank| {
            s.blank.set(blank);
            runtime_shared::host::request_flush();
        },
    );
    load_vocabulary(s);
    bridge::fetch_text("/live", move |result| {
        let root = result.ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["root"].as_str().map(str::to_owned));
        s.restore(&root.unwrap_or_default());
        runtime_shared::host::request_flush();
    });
    listen(s);
    bridge::on_hash_change(move |hash| {
        s.show_file(logic::path_from_hash(&hash).unwrap_or_default());
        runtime_shared::host::request_flush();
    });
    effect(move || {
        let path = s.current.get();
        untrack(|| connect(s, path));
    });
    watch_state(s);
    on_key(move |e| s.files_key_event(e));
    ui! { StudioPage(s = s) }
}

/// The effects that keep derived state: the pickers' values, the frames'
/// mode, what was seen, and what the browser keeps.
pub(crate) fn watch_state(s: Studio) {
    s.d3.watch_pickers();
    s.theming.watch(s.themes);
    // Another renderer means fresh frames, which the stage mounts by its key.
    // A new build may have mended what an old one had to box.
    let drawn: Rc<RefCell<Option<String>>> = Rc::default();
    effect(move || {
        let build = s.project.build_drawn();
        untrack(|| {
            if drawn.replace(build.clone()) != build {
                s.project.unbox();
                forget_frames(s);
            }
        });
    });
    // The frames' mode: switched in place, except to and from Light + dark,
    // which changes how many there are.
    let shown: Rc<RefCell<Vec<String>>> = Rc::default();
    effect(move || {
        let modes = s.frame_modes();
        untrack(|| {
            let was = shown.replace(modes.clone());
            if was.is_empty() || modes.is_empty() || was == modes {
                return;
            }
            if was.len() != modes.len() {
                remount(s);
            } else {
                bridge::control_all(&serde_json::json!({"mode": modes[0]}).to_string());
            }
        });
    });
    effect(move || {
        let path = s.current.get();
        let revision = s.entry(&path).and_then(|e| e.revision);
        untrack(|| {
            if let Some(revision) = revision {
                if s.seen.peek().get(&path) != Some(&revision) {
                    let mut seen = s.seen.peek();
                    seen.insert(path.clone(), revision);
                    s.seen.set(seen);
                }
            }
        });
    });
    // Image samples and pickers read the project's images.
    effect(move || {
        let images = s.images.list.with(|l| l.iter().map(|a| a.path.clone()).collect());
        untrack(|| s.d3.set_images(images));
    });
    effect(move || {
        let kept = s.kept();
        let key = s.store.get();
        if !key.is_empty() {
            bridge::storage_set(&key, &kept.write());
        }
    });
}

fn load_vocabulary(s: Studio) {
    bridge::fetch_text("/vocabulary.json", move |result| {
        match result {
            Ok(text) => {
                bridge::set_vocabulary(text);
                s.vocabulary_ready.set(true);
            }
            Err(error) => s.renderer.set(Some(error)),
        }
        runtime_shared::host::request_flush();
    });
}

/// Listen to the project's list, dropping any earlier stream.
fn listen(s: Studio) {
    PROJECT_STREAM.with(|p| *p.borrow_mut() = None);
    let stream = bridge::Stream::open("/live/project", &["models", "assets", "renderer"], move |name, data| {
        on_project(s, name, &data);
        runtime_shared::host::request_flush();
    });
    PROJECT_STREAM.with(|p| *p.borrow_mut() = stream);
}

/// The page: the file side, the stage with its footer, the settings pane.
#[component]
pub(crate) fn StudioPage(#[prop(required, static)] s: Studio) -> Element {
    let list_open = rx!(!s.phone_list.get());
    let full = rx!(!s.files.get() && s.form() != Form::Phone);
    // Files dropped anywhere on the studio are added to the project.
    let zone = s.images.drop_zone(move || {
        s.side.set(crate::files::IMAGES_SIDE.to_string());
        s.phone_list.set(true);
    });
    ui! {
        Page(
            variant = PageVariant::Blank,
            body = ui! {
                view(style = Root()) {
                    SplitView(
                        mode = SplitMode::Nav,
                        open = list_open,
                        full = full,
                        side_scrolls = false,
                        bare = true,
                        grow = true,
                        first = ui! { Sidebar(s = s) },
                        second = ui! { Workbench(s = s) },
                    )
                    // Clear of the file side's foot, the footer and the
                    // settings head.
                    ToastHost(placement = ToastPlacement::TopCenter)
                }
                .on_file_drop(zone.handler())
            },
        )
    }
}

/// The stage and footer beside the settings pane.
#[component]
fn Workbench(#[prop(required, static)] s: Studio) -> Element {
    let open = rx!(s.settings_available() && s.settings_over.get());
    // Beside the stage the pane is always there, so a closed one takes no
    // width; over it, the kit's `open` hides it.
    let width = rx!((s.form() == Form::Desktop && !(s.settings_available() && s.settings.get())).then_some(0.0_f32));
    let close: Rc<dyn Fn()> = Rc::new(move || s.settings_over.set(false));
    ui! {
        SplitView(
            mode = SplitMode::Inspector,
            phone = InspectorPhone::Swap,
            open = open,
            width = width,
            on_close = Some(close),
            bare = true,
            side_scrolls = false,
            grow = true,
            first = ui! {
                view(style = StageColumn()) {
                    StageArea(s = s)
                    StageFooter(s = s)
                }
            },
            second = ui! { SettingsSeat(s = s) },
        )
    }
}

#[component]
fn SettingsSeat(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        if s.settings_available() {
            SettingsPane(s = s)
        }
    }
}

/// Tell the drawn frames to draw route `id`; `false` when none took it.
fn move_frames(id: &str) -> bool {
    !bridge::control_all(&serde_json::json!({"route": id}).to_string()).is_empty()
}

/// The frames on screen are going.
fn forget_frames(s: Studio) {
    bridge::forget_frames();
    s.drawn.set(false);
    s.blank.set(false);
}

/// Mount fresh frames: they read the current request as they load.
fn remount(s: Studio) {
    forget_frames(s);
    // `update`, not `set(peek() + 1)`: two remounts in one turn must both
    // count, and `peek` reads the committed value, not one staged earlier
    // in the same turn.
    s.epoch.update(|e| e + 1);
}

/// Listen to `path`'s design stream, dropping the previous file's.
pub(crate) fn connect(s: Studio, path: String) {
    DESIGN_STREAM.with(|d| *d.borrow_mut() = None);
    s.routes.set(Vec::new());
    s.route.set(String::new());
    s.visited.set(Vec::new());
    s.problem.set(None);
    s.has_source.set(false);
    // A renderer error is one design's: the next file gets a fresh try, and a
    // vocabulary that never loaded is asked for again.
    if s.renderer.peek().is_some() {
        s.renderer.set(None);
        if !s.vocabulary_ready.peek() {
            load_vocabulary(s);
        }
    }
    s.d3.open(&path);
    s.project.unbox();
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

pub(crate) fn on_design(s: Studio, name: &str, data: &str) {
    match DesignEvent::parse(name, data) {
        Some(DesignEvent::Revision { source, renderer, .. }) => {
            s.project.on_revision(&renderer);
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
            s.problem.set(None);
            // A design that changed format can't be taken in place.
            let flipped = s.d3.on_source(&source);
            bridge::set_request(s.d3.request(&source, Some(route.as_str()).filter(|r| !r.is_empty())));
            s.has_source.set(true);
            if flipped || !s.drawn.peek() || bridge::frame_count() == 0 {
                return remount(s);
            }
            // Each drawn frame takes the revision in place, keeping the
            // state, scroll and route it can.
            let answers: Vec<Revised> = bridge::revise_all(&source).iter().map(|a| Revised::parse(a)).collect();
            s.d3.send(&source);
            // A frame keeps its screen across a revision, and the chosen
            // route may be one this revision dropped.
            if !route.is_empty() {
                move_frames(&route);
            }
            if answers.is_empty() || answers.contains(&Revised::Reload) {
                return remount(s);
            }
            if let Some(error) = answers.into_iter().find_map(|a| if let Revised::Failed(e) = a { Some(e) } else { None }) {
                s.problem.set(Some(Broken { error, problems: Vec::new() }));
            }
        }
        Some(DesignEvent::Problem { error, problems, .. }) => s.problem.set(Some(Broken { error, problems })),
        None => on_connection(s, name),
    }
}

/// A stream connected or dropped. The footer says "Disconnected" only after
/// a moment, and on reconnecting everything reloads once.
pub(crate) fn on_connection(s: Studio, name: &str) {
    match name {
        "lost" => {
            if LOST_TASK.with(|t| t.borrow().is_none()) {
                let task = runtime_core::after_ms(LOST_AFTER_MS, move || {
                    s.lost.set(true);
                    runtime_shared::host::request_flush();
                });
                LOST_TASK.with(|t| *t.borrow_mut() = Some(task));
            }
        }
        "open" => {
            LOST_TASK.with(|t| t.borrow_mut().take());
            if s.lost.peek() {
                s.lost.set(false);
                // Fresh frames, with the props in their request.
                s.drawn.set(false);
            }
        }
        _ => {}
    }
}

/// A frame's report after loading.
fn on_ready(s: Studio, metadata: &str) {
    let value: serde_json::Value = serde_json::from_str(metadata).unwrap_or_default();
    let error = value["error"].as_str();
    // One component stopped the frame: draw it again without that one.
    if let (Some(error), Some(path)) = (error, value["native"].as_str()) {
        if s.project.box_native(path, error) {
            remount(s);
        }
        return;
    }
    // A project renderer that can't draw here gives way to the stock one.
    if let Some(build) = untrack(|| s.project.build_drawn()) {
        let why = match error {
            Some(error) => (!s.drawn.peek()).then(|| error.to_owned()),
            None => protocol_mismatch(value["protocol"].as_u64(), &s.labels.peek()),
        };
        if let Some(why) = why {
            return s.project.refuse(build, why);
        }
    }
    match error {
        // Frames that drew keep their last good drawing, but a panic ended the
        // module behind one, which takes no more saves: the next loads new ones.
        Some(error) if s.drawn.peek() => {
            bridge::drop_frames();
            s.problem.set(Some(Broken { error: error.to_owned(), problems: Vec::new() }))
        }
        Some(error) => s.renderer.set(Some(error.to_owned())),
        None => s.drawn.set(true),
    }
}

pub(crate) fn on_project(s: Studio, name: &str, data: &str) {
    if name == "assets" {
        return s.images.on_event(data);
    }
    if name == "renderer" {
        return s.project.on_event(data);
    }
    if name != "models" {
        return on_connection(s, name);
    }
    let Ok(event) = serde_json::from_str::<logic::Models>(data) else { return };
    s.models.set(event.models.clone());
    s.themes.set(event.themes.clone());
    s.crates.set(event.crates.clone());
    s.listed.set(true);
    if event.written.is_empty() {
        return;
    }
    let current = s.current.peek();
    // A file written while elsewhere is marked as changed, though it was
    // never open here.
    let written: Vec<String> = event.written.iter().filter(|w| **w != current).cloned().collect();
    s.seen.update(|seen| {
        let mut seen = seen.clone();
        for path in &written {
            seen.entry(path.clone()).or_insert(0);
        }
        seen
    });
    if !s.follow.peek() || s.held() {
        return;
    }
    let open = Some(current.clone()).filter(|c| !c.is_empty());
    let placed = s.d3.design.peek().map(|d| d.placed).unwrap_or_default();
    match logic::follow(open.as_deref(), &s.routes.peek(), &event.written, &event.models, &placed) {
        Follow::Stay => {}
        Follow::Open(path) => {
            let name = event.models.iter().find(|m| m.path == path).map(logic::entry_name).unwrap_or_else(|| logic::stem(&path));
            s.open_file(path);
            announce(s, &name, move || s.open_file(current.clone()));
        }
        Follow::Route(id) => {
            let label = s.routes.peek().iter().find(|r| r.id == id).map(|r| r.label.clone()).unwrap_or_else(|| id.clone());
            let previous = s.route.peek();
            s.show_route(id);
            announce(s, &label, move || s.show_route(previous.clone()));
        }
    }
}

/// Say that Follow edits moved the stage, with **Go back**, which returns
/// and turns following off.
fn announce(s: Studio, name: &str, back: impl Fn() + 'static) {
    let labels = s.labels.peek();
    Toast::new((labels.opened)(name))
        .action_button(labels.go_back.clone(), move || go_back(s, &back))
        .push();
}

pub(crate) fn go_back(s: Studio, back: &dyn Fn()) {
    s.follow.set(false);
    back();
}

/// The request's source, read back (the studio keeps one copy of it, in
/// the bridge, for the frames).
fn bridge_source() -> Option<String> {
    let request: serde_json::Value = serde_json::from_str(&bridge::request()).ok()?;
    request["source"].as_str().map(str::to_owned)
}

stylesheet! {
    Root<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    StageColumn<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
        }
    }
}

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod navigate_tests;
#[cfg(test)]
mod project_tests;
#[cfg(test)]
mod route_tests;
