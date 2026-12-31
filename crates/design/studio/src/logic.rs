//! What the studio decides, apart from the browser: the server's events
//! read into values, which file to follow after a write, an app's routes,
//! the file list's groups and marks, what the stage shows, the frame widths
//! and captions, what is remembered in the browser, the text **Copy for your
//! agent** writes, the request a frame reads,
//! and the project's images: the server's list, what the panel shows of
//! each, and how an upload's answer reads. For a format-3 design also the
//! controls around the renders ([`Design3`]): the mode and theme pickers'
//! choices ([`ThemeChoice`], [`mode_choices`]), the props harness's
//! controls and the `updates` pairing ([`paired`]), and the event log's
//! lines ([`Emitted`]).
//! Plain functions, so they are tested natively.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{json, Value as Json};

pub use crate::theme_data::TokenGroup;

/// One file the server lists (`/live/project`): a design (`models`) or a
/// token set or theme (`themes`), with what S-1 and S-2 say about it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Entry {
    /// Relative to the project, `/`-separated.
    pub path: String,
    /// `screen`, `component`, `app`, `unreadable`, `tokens` or `theme`.
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub format: Option<u64>,
    /// Errors its check finds.
    #[serde(default)]
    pub errors: usize,
    /// Changes on each save.
    #[serde(default)]
    pub revision: Option<u64>,
    /// A token or theme file's findings.
    #[serde(default)]
    pub problems: Vec<Problem>,
    /// A token or theme file that doesn't load.
    #[serde(default)]
    pub unreadable: bool,
    /// A theme's values as the server resolves them (S-3).
    #[serde(default)]
    pub resolved: Option<Json>,
    /// The project's default theme.
    #[serde(default)]
    pub default: bool,
    /// A token set's groups, in the file's order.
    #[serde(default)]
    pub groups: Vec<TokenGroup>,
}

/// One finding of a check (S-4).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Problem {
    /// `error` or `warning`.
    pub severity: String,
    #[serde(default)]
    pub rule: String,
    /// The project-relative file it is in.
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    #[serde(default)]
    pub col: Option<u64>,
    pub message: String,
}

impl Problem {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    /// Where it is: `panel › go.on_click`, `src/ui/panel.rs:41:17`, or the
    /// file alone.
    pub fn place(&self) -> String {
        match (self.line, self.col) {
            (Some(line), Some(col)) => return format!("{}:{line}:{col}", self.file),
            (Some(line), None) => return format!("{}:{line}", self.file),
            _ => {}
        }
        let inside = match (&self.node, &self.at) {
            (Some(node), Some(at)) => Some(format!("{node}.{at}")),
            (Some(node), None) => Some(node.clone()),
            (None, Some(at)) => Some(at.clone()),
            (None, None) => None,
        };
        match inside {
            Some(inside) => format!("{} › {inside}", stem(&self.file)),
            None => self.file.clone(),
        }
    }
}

/// A `models` event: the project's designs, its token and theme files, and
/// the designs written since the last event (empty on the first).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Models {
    pub models: Vec<Entry>,
    #[serde(default)]
    pub themes: Vec<Entry>,
    #[serde(default)]
    pub written: Vec<String>,
    #[serde(default)]
    pub crates: Vec<Crate>,
}

/// A dependency crate the project's designs can place from (S-9).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Crate {
    /// What a placement calls it, which `Cargo.toml` may have renamed.
    pub name: String,
    #[serde(default)]
    pub package: String,
    #[serde(default)]
    pub version: String,
    /// Its public components.
    #[serde(default)]
    pub components: Vec<CrateComponent>,
}

/// One component of a [`Crate`], read from its Rust source.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct CrateComponent {
    /// The path that places it, which is also what opens it:
    /// `idea_ui::Divider`.
    pub path: String,
    pub name: String,
    /// Whether it has a definition to draw and open.
    #[serde(default)]
    pub declarative: bool,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub line: u64,
    /// Why its definition can't be read.
    #[serde(default)]
    pub errors: Vec<String>,
}

/// Whether `path` names a component written in Rust (`idea_ui::Divider`,
/// `src/ui/badge.rs::Badge`), not a design file.
pub fn names_rust(path: &str) -> bool {
    path.contains("::") && !path.ends_with(".json")
}

/// A design stream's event.
#[derive(Clone, Debug, PartialEq)]
pub enum DesignEvent {
    /// The upload to draw (what design_preview draws), at a revision, and
    /// the renderer it needs: `stock` or `project`.
    Revision { revision: u64, source: String, renderer: String },
    /// Why the files can't be drawn now, and the findings as records.
    Problem { revision: u64, error: String, problems: Vec<Problem> },
}

impl DesignEvent {
    /// Read event `name` with `data` (JSON), or `None` for anything else.
    pub fn parse(name: &str, data: &str) -> Option<DesignEvent> {
        let value: Json = serde_json::from_str(data).ok()?;
        let revision = value["revision"].as_u64()?;
        match name {
            "revision" => Some(DesignEvent::Revision {
                revision,
                source: value["source"].as_str()?.to_owned(),
                renderer: value["renderer"].as_str().unwrap_or("stock").to_owned(),
            }),
            "problem" => Some(DesignEvent::Problem {
                revision,
                error: value["error"].as_str()?.to_owned(),
                problems: serde_json::from_value(value["problems"].clone()).unwrap_or_default(),
            }),
            _ => None,
        }
    }
}

/// One route of an app upload.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Route {
    pub id: String,
    pub label: String,
    pub path: String,
    pub screen: String,
}

/// The routes of an app upload (`{"app": …, "screens": …}`, or a format-3
/// upload of an app); empty for a screen or component, also a format-3 one
/// that runs under an app.
pub fn routes(source: &str) -> Vec<Route> {
    let Ok(value) = serde_json::from_str::<Json>(source) else { return Vec::new() };
    if value["format"].as_u64() == Some(3) && value["kind"] != "app" {
        return Vec::new();
    }
    serde_json::from_value(value["app"]["routes"].clone()).unwrap_or_default()
}

/// Where following the agent goes after `written` files changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Follow {
    /// The open design already shows the change (its own stream redraws).
    Stay,
    /// Open this file instead.
    Open(String),
    /// The open app's screen at this route changed: show that route.
    Route(String),
}

/// After `written` changed on disk (UI-14): stay on the open design when it
/// is one of them, or when what was written is only a component it places
/// (its own stream redraws it); show the open app's route whose screen
/// changed; else open a written file, an app first, then a screen, then a
/// component, the first by name. Token and theme files are never written
/// designs, so they never move the stage.
pub fn follow(current: Option<&str>, routes: &[Route], written: &[String], models: &[Entry], placed: &[String]) -> Follow {
    if current.is_some_and(|c| written.iter().any(|w| w == c)) {
        return Follow::Stay;
    }
    if let Some(route) = routes.iter().find(|r| written.contains(&r.screen)) {
        return Follow::Route(route.id.clone());
    }
    let rank = |m: &Entry| match m.kind.as_str() {
        "app" => 0,
        "screen" => 1,
        _ => 2,
    };
    let is_placed = |m: &Entry| m.kind == "component" && placed.contains(&format!("app::{}", entry_name(m)));
    let best = written
        .iter()
        .filter_map(|w| models.iter().find(|m| &m.path == w))
        .filter(|m| !is_placed(m))
        .min_by_key(|m| (rank(m), entry_name(m), m.path.clone()));
    match best {
        Some(entry) => Follow::Open(entry.path.clone()),
        None => Follow::Stay,
    }
}

/// The footer's width choices (UI-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Phone and desktop.
    Both,
    Phone,
    Desktop,
    Fit,
    Custom,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Both, Mode::Phone, Mode::Desktop, Mode::Fit, Mode::Custom];

    pub fn id(self) -> &'static str {
        match self {
            Mode::Both => "both",
            Mode::Phone => "phone",
            Mode::Desktop => "desktop",
            Mode::Fit => "fit",
            Mode::Custom => "custom",
        }
    }

    pub fn from_id(id: &str) -> Mode {
        Mode::ALL.into_iter().find(|m| m.id() == id).unwrap_or(Mode::Both)
    }
}

/// The phone render's width: the width design_preview renders phones at.
pub const PHONE_WIDTH: f32 = 390.0;
/// The desktop render's width.
pub const DESKTOP_WIDTH: f32 = 1280.0;
/// The narrowest and widest custom width.
pub const MIN_WIDTH: f32 = 240.0;
pub const MAX_WIDTH: f32 = 3840.0;
/// Custom's width before one is typed.
pub const CUSTOM_WIDTH: f32 = 768.0;
/// A frame drawn narrower than this says only its name.
pub const CAPTION_MIN_WIDTH: f32 = 140.0;
/// Under this stage width, light and dark at one width stack.
pub const STACK_BELOW: f32 = 600.0;

/// One render's width: a number of CSS pixels, or the stage's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    Px(f32),
    Fill,
}

/// The renders `mode` shows; `custom` is Custom's width.
pub fn widths(mode: Mode, custom: f32) -> Vec<Width> {
    match mode {
        Mode::Both => vec![Width::Px(PHONE_WIDTH), Width::Px(DESKTOP_WIDTH)],
        Mode::Phone => vec![Width::Px(PHONE_WIDTH)],
        Mode::Desktop => vec![Width::Px(DESKTOP_WIDTH)],
        Mode::Fit => vec![Width::Fill],
        Mode::Custom => vec![Width::Px(custom)],
    }
}

/// The custom width field's text, moved into the limits; `None` when it
/// holds no number.
pub fn custom_width(text: &str) -> Option<f32> {
    text.trim().parse::<f32>().ok().filter(|w| w.is_finite()).map(|w| w.round().clamp(MIN_WIDTH, MAX_WIDTH))
}

/// The renders as rows: with two widths and two modes (Both widths, Light +
/// dark), one row per mode, light above dark; else one row.
pub fn rows(widths: &[Width], modes: &[Option<String>]) -> Vec<Vec<(Width, Option<String>)>> {
    let of = |mode: &Option<String>| widths.iter().map(|w| (*w, mode.clone())).collect::<Vec<_>>();
    if widths.len() > 1 && modes.len() > 1 {
        modes.iter().map(of).collect()
    } else {
        vec![widths.iter().flat_map(|w| modes.iter().map(move |m| (*w, m.clone()))).collect()]
    }
}

/// Whether a row's frames stand under each other: on a phone the two widths
/// (phone first), and under [`STACK_BELOW`] light and dark at one width.
pub fn stacked(phone: bool, widths: usize, modes: usize, stage: f32) -> bool {
    (phone && widths > 1) || (widths == 1 && modes > 1 && stage > 0.0 && stage < STACK_BELOW)
}

/// A frame's caption parts: its name, the mode (only beside its other one),
/// its width and its scale when shrunk; a frame drawn under
/// [`CAPTION_MIN_WIDTH`] says its name only.
pub fn caption_parts(name: &str, mode: Option<&str>, width: f32, scale: f32) -> Vec<String> {
    let mut parts = vec![name.to_owned()];
    if width * scale < CAPTION_MIN_WIDTH {
        return parts;
    }
    parts.extend(mode.map(str::to_owned));
    parts.push(format!("{}", width.round()));
    if scale < 0.995 {
        parts.push(format!("{}%", (scale * 100.0).round()));
    }
    parts
}

/// The kind the server gives a design file that no longer parses.
pub const UNREADABLE: &str = "unreadable";

/// The file list's groups, in their order (UI-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Apps,
    Screens,
    Components,
    Themes,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Apps, Group::Screens, Group::Components, Group::Themes];

    /// An entry's group. A file that doesn't parse is grouped by its name.
    pub fn of(entry: &Entry) -> Group {
        match entry.kind.as_str() {
            "app" => Group::Apps,
            "screen" => Group::Screens,
            "tokens" | "theme" => Group::Themes,
            UNREADABLE if entry.path.ends_with(".app.json") => Group::Apps,
            UNREADABLE if entry.path.ends_with(".screen.json") => Group::Screens,
            _ => Group::Components,
        }
    }
}

/// A design file's name without its suffix: `design/badge.component.json`
/// is `badge`. A Rust component's path ends in its name.
pub fn stem(path: &str) -> String {
    if names_rust(path) {
        return path.rsplit("::").next().unwrap_or(path).to_owned();
    }
    let file = path.rsplit('/').next().unwrap_or(path);
    for suffix in [".app.json", ".screen.json", ".component.json", ".theme.json", ".json", ".rs"] {
        if let Some(stem) = file.strip_suffix(suffix) {
            return stem.to_owned();
        }
    }
    file.to_owned()
}

/// What a row and a title call an entry: its definition's name, else its
/// file name without the suffix. A file that doesn't parse shows its file
/// name.
pub fn entry_name(entry: &Entry) -> String {
    if entry.kind == UNREADABLE || entry.unreadable {
        return entry.path.rsplit('/').next().unwrap_or(&entry.path).to_owned();
    }
    entry.name.clone().unwrap_or_else(|| stem(&entry.path))
}

/// One row of the file list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    pub name: String,
}

/// The rows of each group that has any, matching `filter` in name or path.
/// Rows sort by name, the token set first among themes; a name used twice in
/// a group is shown with its folder.
pub fn grouped(models: &[Entry], themes: &[Entry], filter: &str) -> Vec<(Group, Vec<Row>)> {
    let needle = filter.trim().to_lowercase();
    Group::ALL
        .into_iter()
        .filter_map(|group| {
            let mut entries: Vec<&Entry> = models.iter().chain(themes).filter(|e| Group::of(e) == group).collect();
            let names: Vec<String> = entries.iter().map(|e| entry_name(e)).collect();
            entries.sort_by_key(|e| (e.kind != "tokens", entry_name(e).to_lowercase(), e.path.clone()));
            let rows: Vec<Row> = entries
                .into_iter()
                .filter_map(|e| {
                    let mut name = entry_name(e);
                    if names.iter().filter(|n| **n == name).count() > 1 {
                        let folder = e.path.rsplit('/').nth(1);
                        if let Some(folder) = folder {
                            name = format!("{folder}/{name}");
                        }
                    }
                    let hit = needle.is_empty() || name.to_lowercase().contains(&needle) || e.path.to_lowercase().contains(&needle);
                    hit.then(|| Row { path: e.path.clone(), name })
                })
                .collect();
            (!rows.is_empty()).then_some((group, rows))
        })
        .collect()
}

/// What a section of the file list is headed with.
#[derive(Clone, Debug, PartialEq)]
pub enum Heading {
    Group(Group),
    /// A dependency crate, and how many components it has.
    Crate { name: String, package: String, version: String, count: usize },
}

/// One row as the list draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct ListRow {
    pub path: String,
    pub name: String,
    pub tip: String,
    pub mark: Option<Mark>,
}

/// A heading and the rows under it: none for a crate that is closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub heading: Heading,
    pub rows: Vec<ListRow>,
}

/// What [`sections`] reads.
pub struct ListInput<'a> {
    pub models: &'a [Entry],
    pub themes: &'a [Entry],
    pub crates: &'a [Crate],
    pub filter: &'a str,
    /// The crates opened, by name.
    pub open: &'a BTreeSet<String>,
    pub seen: &'a BTreeMap<String, u64>,
}

/// The whole file list (UI-2): the project's groups, with a section per
/// dependency crate between Components and Themes. While the filter has
/// text, a crate with a match is open and one with none is left out.
pub fn sections(i: &ListInput) -> Vec<Section> {
    let own = grouped(i.models, i.themes, i.filter).into_iter().map(|(group, rows)| {
        let rows = rows
            .into_iter()
            .map(|Row { path, name }| {
                let entry = i.models.iter().chain(i.themes).find(|e| e.path == path);
                ListRow { mark: entry.and_then(|e| mark(e, i.models, i.seen)), tip: path.clone(), path, name }
            })
            .collect();
        Section { heading: Heading::Group(group), rows }
    });
    let (themes, mut out): (Vec<Section>, Vec<Section>) = own.partition(|s| s.heading == Heading::Group(Group::Themes));
    let needle = i.filter.trim().to_lowercase();
    let mut crates: Vec<&Crate> = i.crates.iter().filter(|k| !k.components.is_empty()).collect();
    crates.sort_by_key(|k| k.name.to_lowercase());
    for krate in crates {
        let mut found: Vec<&CrateComponent> = krate.components.iter().filter(|c| c.path.to_lowercase().contains(&needle)).collect();
        if found.is_empty() {
            continue;
        }
        if needle.is_empty() && !i.open.contains(&krate.name) {
            found.clear();
        }
        found.sort_by_key(|c| (c.name.to_lowercase(), c.path.clone()));
        let heading = Heading::Crate {
            name: krate.name.clone(),
            package: krate.package.clone(),
            version: krate.version.clone(),
            count: krate.components.len(),
        };
        out.push(Section { heading, rows: found.into_iter().map(crate_row).collect() });
    }
    out.extend(themes);
    out
}

fn crate_row(c: &CrateComponent) -> ListRow {
    let mark = match (c.declarative, c.errors.len()) {
        (false, _) => Some(Mark::Rust),
        (true, 0) => None,
        (true, n) => Some(Mark::Errors(n)),
    };
    let tip = if c.file.is_empty() { c.path.clone() } else { format!("{} · {}:{}", c.path, c.file, c.line) };
    ListRow { path: c.path.clone(), name: c.name.clone(), tip, mark }
}

/// The mark at a row's end: one at most, the first that applies (UI-2).
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// A dependency's component with no definition to open.
    Rust,
    /// Not valid JSON or Rust; with the parser's first line when the list
    /// carries it.
    Unreadable(Option<String>),
    /// A format 1 or 2 design.
    Format(u64),
    /// Its last check has errors.
    Errors(usize),
    /// A JSON definition in a project whose components are Rust (D-53).
    Json,
    /// Saved since it was last open here.
    Changed,
}

pub fn mark(entry: &Entry, models: &[Entry], seen: &BTreeMap<String, u64>) -> Option<Mark> {
    if entry.kind == UNREADABLE || entry.unreadable {
        let why = entry.problems.first().map(|p| p.message.lines().next().unwrap_or_default().to_owned());
        return Some(Mark::Unreadable(why));
    }
    let theme = matches!(entry.kind.as_str(), "tokens" | "theme");
    if let Some(format) = entry.format.filter(|f| !theme && *f < FORMAT) {
        return Some(Mark::Format(format));
    }
    if entry.errors > 0 {
        return Some(Mark::Errors(entry.errors));
    }
    let rust = |m: &Entry| m.path.ends_with(".rs");
    if entry.kind == "component" && entry.path.ends_with(".json") && models.iter().any(rust) {
        return Some(Mark::Json);
    }
    match (entry.revision, seen.get(&entry.path)) {
        (Some(now), Some(then)) if now > *then => Some(Mark::Changed),
        _ => None,
    }
}

/// The design format the studio draws.
pub const FORMAT: u64 = 3;

/// The server's limit on listed files.
pub const MAX_LISTED: usize = 500;

/// What the studio remembers per project in the browser (5.15).
#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Kept {
    /// The width choice (a [`Mode`] id) and Custom's width.
    pub width: String,
    pub custom: f32,
    pub follow: bool,
    /// Which panes are open.
    pub files: bool,
    pub settings: bool,
    /// Each file's revision when it was last open here.
    pub seen: BTreeMap<String, u64>,
    /// The dependency crates open in the file list, by name.
    pub crates: BTreeSet<String>,
}

impl Default for Kept {
    fn default() -> Self {
        Kept { width: Mode::Both.id().into(), custom: CUSTOM_WIDTH, follow: true, files: true, settings: true, seen: BTreeMap::new(), crates: BTreeSet::new() }
    }
}

impl Kept {
    /// Read what was stored, or the defaults.
    pub fn read(stored: Option<&str>) -> Kept {
        let mut kept: Kept = stored.and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
        kept.custom = kept.custom.clamp(MIN_WIDTH, MAX_WIDTH);
        kept
    }

    pub fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// The storage key of the project at `root`.
pub fn storage_key(root: &str) -> String {
    format!("design-studio:{root}")
}

/// What the stage shows (UI-3, UI-4).
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// No file open.
    Idle,
    /// No file open and the project has no designs.
    Empty,
    /// The URL names a file that isn't listed.
    Removed,
    /// A token or theme file.
    Theme,
    /// A format 1 or 2 design.
    Old(u64),
    /// The renderer is missing or won't start, with why.
    Renderer(String),
    /// Waiting for the first revision.
    Opening,
    /// The first load has errors: nothing to stand behind the alert.
    NeverDrawn,
    /// Frames; `stale` when the last save had errors.
    Frames { stale: bool },
}

/// What [`stage`] reads.
pub struct StageInput<'a> {
    pub current: &'a str,
    pub listed: bool,
    pub models: &'a [Entry],
    pub themes: &'a [Entry],
    pub renderer: Option<&'a str>,
    pub has_source: bool,
    pub problem: bool,
}

pub fn stage(i: StageInput) -> Stage {
    if i.current.is_empty() {
        return if i.listed && i.models.is_empty() { Stage::Empty } else { Stage::Idle };
    }
    if i.themes.iter().any(|t| t.path == i.current) {
        return Stage::Theme;
    }
    match i.models.iter().find(|m| m.path == i.current) {
        Some(m) => {
            if let Some(format) = m.format.filter(|f| *f < FORMAT) {
                return Stage::Old(format);
            }
        }
        // Whether a Rust component is there is the server's to say.
        None if i.listed && !names_rust(i.current) => return Stage::Removed,
        None => {}
    }
    if let Some(why) = i.renderer {
        return Stage::Renderer(why.to_owned());
    }
    match (i.has_source, i.problem) {
        (false, true) => Stage::NeverDrawn,
        (false, false) => Stage::Opening,
        (true, stale) => Stage::Frames { stale },
    }
}

/// The text **Copy for your agent** puts on the clipboard from the settings
/// head (UI-14): the file and definition, the props set, and the theme and
/// mode when not the default. A dependency's component is the path that
/// places it.
pub fn design_reference(path: &str, name: &str, props: &BTreeMap<String, Json>, look: Option<(&str, &str)>) -> String {
    let mut out = match path.rsplit_once(".rs::") {
        Some((file, name)) => format!("{file}.rs › {name}"),
        None if names_rust(path) => path.to_owned(),
        None => format!("{path} › {name}"),
    };
    if !props.is_empty() {
        out.push_str(&format!(" with {}", serde_json::to_string(props).unwrap_or_default()));
    }
    if let Some((theme, mode)) = look {
        out.push_str(&format!(" in {theme}, {mode}"));
    }
    out
}

/// The picker's choice as a reference says it: a named mode by its name,
/// and Light + dark as both the modes it draws.
pub fn reference_mode(choice: &str) -> String {
    frame_modes(choice).join(" and ")
}

/// From an error: the reference, then each error on its own line.
pub fn error_reference(reference: &str, problems: &[Problem]) -> String {
    let mut out = reference.to_owned();
    for p in problems.iter().filter(|p| p.is_error()) {
        out.push_str(&format!("\n{}: {}", p.place(), p.message));
    }
    out
}

/// From a format 1 or 2 design.
pub fn old_reference(path: &str, format: u64) -> String {
    format!("{path} is format {format}; make it again with design_new")
}

/// The most errors the alert lists.
pub const SHOWN_ERRORS: usize = 3;

/// The request a render frame reads at load (`design_input`): the upload,
/// and the route to open first.
pub fn request(source: &str, route: Option<&str>) -> String {
    json!({"source": source, "route": route}).to_string()
}

/// A frame's `revise` answer, read.
#[derive(Clone, Debug, PartialEq)]
pub enum Revised {
    Drawn,
    Failed(String),
    Reload,
}

impl Revised {
    pub fn parse(answer: &str) -> Revised {
        let value: Json = serde_json::from_str(answer).unwrap_or(Json::Null);
        if value["reload"] == true {
            Revised::Reload
        } else if let Some(error) = value["error"].as_str() {
            Revised::Failed(error.to_owned())
        } else if value.get("notes").is_some() {
            Revised::Drawn
        } else {
            Revised::Reload
        }
    }
}

/// The file a URL hash names (`#design/x.json`), percent-decoded.
pub fn path_from_hash(hash: &str) -> Option<String> {
    let raw = hash.trim_start_matches('#');
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// One project image the server lists (`assets` events, `GET /assets?list`,
/// an upload's answer).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Asset {
    /// `/assets/<name>`: what a model's `src` takes, and where the server
    /// serves it.
    pub path: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: u64,
    pub format: String,
    /// When its file last changed, in milliseconds (an upload's answer has
    /// none until the server lists it).
    #[serde(default)]
    pub modified: Option<u64>,
    /// The design nodes that name it.
    #[serde(default)]
    pub references: Vec<Reference>,
}

/// One design node that uses an image.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Reference {
    pub file: String,
}

/// The images, newest first: by their files' time, then by path.
pub fn newest_first(mut assets: Vec<Asset>) -> Vec<Asset> {
    assets.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    assets
}

/// The designs that use `asset`, each once, as (path, name): the listed
/// design's name, else the file's.
pub fn used_by(asset: &Asset, models: &[Entry]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for r in &asset.references {
        if !out.iter().any(|(path, _)| *path == r.file) {
            let name = models.iter().find(|m| m.path == r.file).map(entry_name).unwrap_or_else(|| stem(&r.file));
            out.push((r.file.clone(), name));
        }
    }
    out
}

/// The images whose file name holds `filter`, ignoring case.
pub fn matching(assets: &[Asset], filter: &str) -> Vec<Asset> {
    let needle = filter.trim().to_lowercase();
    assets.iter().filter(|a| asset_name(a).to_lowercase().contains(&needle)).cloned().collect()
}

/// The images in an `assets` event's data, or `None` when it doesn't read.
pub fn assets(data: &str) -> Option<Vec<Asset>> {
    #[derive(Deserialize)]
    struct Event {
        assets: Vec<Asset>,
    }
    serde_json::from_str::<Event>(data).ok().map(|e| e.assets)
}

/// The largest image the server takes (design-mcp's import rules): a
/// bigger file is refused here, before it is read.
pub const MAX_UPLOAD_BYTES: u64 = 20 * 1024 * 1024;

/// An image's file name: its path after `/assets/`.
pub fn asset_name(asset: &Asset) -> &str {
    asset.path.strip_prefix("/assets/").unwrap_or(&asset.path)
}

/// An image's pixel size, when known (`1600×900`).
pub fn pixel_size(asset: &Asset) -> Option<String> {
    Some(format!("{}×{}", asset.width?, asset.height?))
}

/// A byte count in the units a person reads (`820 B`, `245 KB`, `3.2 MB`).
pub fn byte_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{} KB", (b / KB).round())
    } else {
        format!("{:.1} MB", b / (KB * KB))
    }
}

/// The text the panel copies for an agent (UI-14): the image's address,
/// which a `src` takes, and its pixel size when known.
pub fn reference(asset: &Asset) -> String {
    match pixel_size(asset) {
        Some(size) => format!("{} ({size})", asset.path),
        None => asset.path.clone(),
    }
}

/// The upload address for a file named `name`.
pub fn upload_url(name: &str) -> String {
    format!("/assets?name={}", query_escape(name))
}

/// The upload token in the studio page's HTML (`<meta name="design-token"
/// content="…">`), as a reload after a server restart finds it.
pub fn token_in_page(html: &str) -> Option<String> {
    let needle = "name=\"design-token\" content=\"";
    let start = html.find(needle)? + needle.len();
    let end = start + html[start..].find('"')?;
    Some(html[start..end].to_owned()).filter(|t| !t.is_empty())
}

/// How an upload ended, read from the server's status and body.
#[derive(Clone, Debug, PartialEq)]
pub enum Uploaded {
    Stored(Asset),
    /// 403: the token is missing or from an earlier server run. The studio
    /// reloads it and tries once more.
    StaleToken,
    /// 415: the content isn't an accepted image.
    NotImage,
    /// 413: over [`MAX_UPLOAD_BYTES`].
    TooLarge,
    /// 400: no usable file name.
    BadName,
    /// The server didn't answer.
    NoAnswer,
    /// Anything else, with the server's reason.
    Failed(String),
}

impl Uploaded {
    pub fn read(status: u16, body: &str) -> Uploaded {
        let error = || serde_json::from_str::<Json>(body).ok().and_then(|v| v["error"].as_str().map(str::to_owned)).unwrap_or_else(|| format!("HTTP {status}"));
        match status {
            200 => serde_json::from_str(body).map_or_else(|e| Uploaded::Failed(format!("unreadable answer: {e}")), Uploaded::Stored),
            0 => Uploaded::NoAnswer,
            400 => Uploaded::BadName,
            403 => Uploaded::StaleToken,
            413 => Uploaded::TooLarge,
            415 => Uploaded::NotImage,
            _ => Uploaded::Failed(error()),
        }
    }
}

/// `text` safe inside a URL query value.
pub fn query_escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// What the studio reads from a format-3 upload (design-mcp's
/// `live::source3`, `"format": 3`): the controls it offers around the
/// renders. A format-2 upload reads as `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Design3 {
    /// `component`, `screen` or `app`.
    pub kind: String,
    /// The opened definition's name and doc, for the settings head.
    pub name: String,
    pub doc: String,
    /// The opened component's props, events and slots, in the definition's
    /// order; empty for a screen or an app (they have none, §5.1).
    pub props: Vec<HarnessProp>,
    /// The themes the theme picker offers, the project's default first and
    /// the rest by name (UI-6), with each one's modes, tone groups and
    /// tokens (S-3).
    pub themes: Vec<ThemeChoice>,
    /// The default theme.
    pub theme: Option<String>,
    /// The definitions the drawing places (`app::Name`, or a screen's path).
    pub placed: Vec<String>,
    /// The project components the opened file itself places, once each, by
    /// name (UI-7's *Placed here*).
    pub places: Vec<Placed>,
    /// Whether the opened component's body calls anything (`call` or
    /// `action`), so the event log has lines to expect.
    pub calls: bool,
    /// For a component written in Rust: its props whose type the format
    /// lacks, by name.
    pub rust_props: Vec<String>,
}

/// A project component the opened file places.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub name: String,
    /// Hand-written Rust: not one of the upload's definitions.
    pub rust: bool,
}

/// One offered theme and what it offers the harness.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeChoice {
    pub name: String,
    /// `system`, or a mode's name.
    pub default_mode: String,
    /// Each mode's name and scheme (`light`, `dark` or none).
    pub modes: Vec<(String, Option<String>)>,
    /// Each tone group's members, what a `tone` prop offers.
    pub tones: BTreeMap<String, Vec<String>>,
    /// Each token's kind by runtime name, what a `token` prop offers.
    pub tokens: BTreeMap<String, String>,
}

impl Design3 {
    /// Read `source`, or `None` when it isn't a format-3 upload.
    pub fn read(source: &str) -> Option<Design3> {
        let v: Json = serde_json::from_str(source).ok()?;
        if v["format"].as_u64() != Some(FORMAT) {
            return None;
        }
        let offered: Vec<String> = v["offered"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_owned)).collect();
        let theme = v["theme"].as_str().map(str::to_owned);
        let files: Vec<&Json> = v["themes"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let chain = |name: &str| -> Vec<&Json> {
            let mut out = Vec::new();
            let mut next = Some(name.to_owned());
            while let Some(n) = next.take() {
                let Some(t) = files.iter().find(|t| t["name"] == n.as_str()) else { break };
                if out.iter().any(|o: &&Json| o["name"] == n.as_str()) {
                    break;
                }
                out.push(*t);
                next = t["extends"].as_str().map(str::to_owned);
            }
            out
        };
        let kind = v["kind"].as_str().unwrap_or_default().to_owned();
        let definitions = v["definitions"].as_object();
        let root_key = v["root"].as_str().unwrap_or_default();
        let root = v["definitions"][root_key].clone();
        let props = if kind == "component" {
            let read = root["props"].as_array().into_iter().flatten().filter_map(HarnessProp::read);
            read.map(|mut p| {
                p.ty.order_fields(&v["field_order"][p.name.as_str()]);
                p
            })
            .collect()
        } else {
            Vec::new()
        };
        let resolved: Vec<&Json> = v["resolved"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let strings = |v: &Json| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect() };
        let mut themes: Vec<ThemeChoice> = offered
            .iter()
            .map(|name| {
                let r = resolved.iter().find(|r| r["name"] == name.as_str()).filter(|r| r["modes"].is_array());
                let (modes, tones, tokens) = match r {
                    Some(r) => (
                        r["modes"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|m| Some((m["name"].as_str()?.to_owned(), m["scheme"].as_str().map(str::to_owned))))
                            .collect(),
                        r["groups"].as_object().into_iter().flatten().map(|(g, t)| (g.clone(), strings(&t["members"]))).collect(),
                        r["kinds"].as_object().into_iter().flatten().filter_map(|(t, k)| Some((t.clone(), k.as_str()?.to_owned()))).collect(),
                    ),
                    // Without S-3: the files' own modes and tone members,
                    // base first.
                    None => {
                        let mut modes: Vec<(String, Option<String>)> = Vec::new();
                        let mut tones: BTreeMap<String, Vec<String>> = BTreeMap::new();
                        for t in chain(name).iter().rev() {
                            for (mode, m) in t["modes"].as_object().into_iter().flatten() {
                                if !modes.iter().any(|(n, _)| n == mode) {
                                    modes.push((mode.clone(), m["scheme"].as_str().map(str::to_owned)));
                                }
                            }
                            for (group, g) in t["tones"].as_object().into_iter().flatten() {
                                let members = tones.entry(group.clone()).or_default();
                                for key in g["members"].as_object().into_iter().flatten().map(|(k, _)| k) {
                                    if !members.contains(key) {
                                        members.push(key.clone());
                                    }
                                }
                            }
                        }
                        (modes, tones, BTreeMap::new())
                    }
                };
                let default_mode = r.and_then(|r| r["default_mode"].as_str()).unwrap_or("system").to_owned();
                ThemeChoice { name: name.clone(), default_mode, modes, tones, tokens }
            })
            .collect();
        themes.sort_by_key(|t| (Some(&t.name) != theme.as_ref(), t.name.to_lowercase()));
        // An app is its app file, not the screen drawn for it: it has a name
        // and no doc.
        let (name, doc) = match kind.as_str() {
            "app" => (v["app"]["name"].as_str().unwrap_or_default(), ""),
            _ => (root["name"].as_str().unwrap_or_default(), root["doc"].as_str().unwrap_or_default()),
        };
        let (name, doc) = (name.to_owned(), doc.to_owned());
        let placed: Vec<String> = definitions.into_iter().flatten().map(|(k, _)| k.clone()).collect();
        // An app's own file places nothing: its screens (keyed by path) do.
        let opened: Vec<&Json> = match definitions {
            Some(all) if kind == "app" => all.iter().filter(|(k, _)| !k.starts_with(PROJECT_PREFIX)).map(|(_, d)| d).collect(),
            _ => vec![&root],
        };
        let mut used = BTreeSet::new();
        let mut calls = false;
        for def in opened {
            walk(&def["body"], &mut used, &mut calls);
        }
        let places = used
            .into_iter()
            .map(|(name, native)| Placed { rust: native || !placed.contains(&format!("{PROJECT_PREFIX}{name}")), name })
            .collect();
        let rust_props = strings(&v["rust"]["rust_props"]);
        Some(Design3 { kind, name, doc, props, themes, theme, placed, places, calls, rust_props })
    }

    /// The prop event `event` reports a new value for (its `updates`).
    pub fn updates(&self, event: &str) -> Option<&str> {
        self.props.iter().find(|p| p.name == event).and_then(|p| p.updates.as_deref())
    }

    /// The event that reports prop `name`, if one does.
    pub fn updated_by(&self, name: &str) -> Option<&str> {
        self.props.iter().find(|p| p.updates.as_deref() == Some(name)).map(|p| p.name.as_str())
    }

    /// The theme drawn: `picked` while it is offered, else the default.
    pub fn theme_for(&self, picked: &str) -> String {
        if self.themes.iter().any(|t| t.name == picked) {
            picked.to_owned()
        } else {
            self.theme.clone().unwrap_or_default()
        }
    }

    pub fn theme_choice(&self, name: &str) -> Option<&ThemeChoice> {
        self.themes.iter().find(|t| t.name == name)
    }

    /// The props the settings pane lists: everything but events and slots.
    pub fn values(&self) -> impl Iterator<Item = &HarnessProp> {
        self.props.iter().filter(|p| !matches!(p.ty, Ty::Event(_) | Ty::Slot))
    }

    pub fn events(&self) -> impl Iterator<Item = &HarnessProp> {
        self.props.iter().filter(|p| matches!(p.ty, Ty::Event(_)))
    }
}

/// The prefix a project component is named with.
const PROJECT_PREFIX: &str = "app::";

/// Every project component `body` places, with whether it is a native box,
/// and whether anything in it calls.
fn walk(node: &Json, used: &mut BTreeSet<(String, bool)>, calls: &mut bool) {
    match node {
        Json::Array(items) => items.iter().for_each(|n| walk(n, used, calls)),
        Json::Object(map) => {
            if let Some(name) = map.get("c").and_then(Json::as_str).and_then(|c| c.strip_prefix(PROJECT_PREFIX)) {
                used.insert((name.to_owned(), map.get("native").and_then(Json::as_bool).unwrap_or(false)));
            }
            if ["call", "action", "slot_fn"].iter().any(|k| map.get(*k).is_some_and(Json::is_string)) {
                *calls = true;
            }
            map.values().for_each(|n| walk(n, used, calls));
        }
        _ => {}
    }
}

/// The mode picker's ids besides a named mode's (`mode:<name>`).
pub const SYSTEM: &str = "system";
pub const LIGHT: &str = "light";
pub const DARK: &str = "dark";
/// Light and dark side by side.
pub const LIGHT_AND_DARK: &str = "both";

/// The mode picker's options for `theme`, in order (UI-6): System and Light
/// + dark only with both schemes, Light and Dark only with that scheme's
/// mode, then every other mode by its name.
pub fn mode_choices(theme: &ThemeChoice) -> Vec<String> {
    let serving = |scheme: &str| theme.modes.iter().find(|(_, s)| s.as_deref() == Some(scheme));
    let (light, dark) = (serving(LIGHT), serving(DARK));
    let mut out = Vec::new();
    if light.is_some() && dark.is_some() {
        out.push(SYSTEM.to_owned());
    }
    out.extend(light.map(|_| LIGHT.to_owned()));
    out.extend(dark.map(|_| DARK.to_owned()));
    if light.is_some() && dark.is_some() {
        out.push(LIGHT_AND_DARK.to_owned());
    }
    out.extend(theme.modes.iter().filter(|m| Some(*m) != light && Some(*m) != dark).map(|(name, _)| format!("mode:{name}")));
    out
}

/// The mode drawn for `theme`: `picked` while the theme offers it, else
/// System when offered, else the theme's default mode.
pub fn mode_for(theme: &ThemeChoice, picked: &str) -> String {
    let choices = mode_choices(theme);
    if choices.iter().any(|c| c == picked) {
        return picked.to_owned();
    }
    if choices.iter().any(|c| c == SYSTEM) {
        return SYSTEM.to_owned();
    }
    let default = &theme.default_mode;
    let scheme = theme.modes.iter().find(|(n, _)| n == default).and_then(|(_, s)| s.as_deref());
    [format!("mode:{default}"), scheme.unwrap_or_default().to_owned()]
        .into_iter()
        .find(|c| choices.contains(c))
        .or_else(|| choices.first().cloned())
        .unwrap_or_else(|| SYSTEM.to_owned())
}

/// The modes of the frames for the picker's `choice`, as a frame names them.
pub fn frame_modes(choice: &str) -> Vec<String> {
    match choice {
        LIGHT_AND_DARK => vec![LIGHT.to_owned(), DARK.to_owned()],
        other => vec![other.strip_prefix("mode:").unwrap_or(other).to_owned()],
    }
}

/// A prop's type, as §5.2 writes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Text,
    Bool,
    Number,
    /// One of these keys.
    Choice(Vec<String>),
    /// Any member of this tone group of the theme.
    Tone(String),
    /// A token of this kind.
    Token(String),
    /// A catalog icon name (`lucide::x`).
    Icon,
    /// An image path or URL.
    Image,
    List(Box<Ty>),
    Record(Vec<(String, Ty)>),
    /// An event, with its argument types.
    Event(Vec<Ty>),
    /// A slot or `children`.
    Slot,
    /// One this studio doesn't know.
    Unknown,
}

impl Ty {
    pub fn read(v: &Json) -> Ty {
        match v.as_str() {
            Some("text") => return Ty::Text,
            Some("bool") => return Ty::Bool,
            Some("number") => return Ty::Number,
            Some("icon") => return Ty::Icon,
            Some("image") => return Ty::Image,
            Some("slot" | "children") => return Ty::Slot,
            Some(_) => return Ty::Unknown,
            None => {}
        }
        let Some((kind, inner)) = v.as_object().and_then(|o| o.iter().next()) else { return Ty::Unknown };
        let types = |v: &Json| -> Vec<Ty> { v.as_array().into_iter().flatten().map(Ty::read).collect() };
        match (kind.as_str(), inner) {
            ("choice", Json::Array(keys)) => Ty::Choice(keys.iter().filter_map(|k| k.as_str().map(str::to_owned)).collect()),
            ("tone", Json::String(g)) => Ty::Tone(g.clone()),
            ("token", Json::String(k)) => Ty::Token(k.clone()),
            ("list", item) => Ty::List(Box::new(Ty::read(item))),
            ("record", Json::Object(fields)) => Ty::Record(fields.iter().map(|(k, t)| (k.clone(), Ty::read(t))).collect()),
            ("event", args) => Ty::Event(types(args)),
            _ => Ty::Unknown,
        }
    }

    /// Put each record's fields in the upload's `field_order`
    /// (`[[field, nested | null]]`, a list's being its item's): the props'
    /// own JSON has them sorted by name.
    fn order_fields(&mut self, order: &Json) {
        match self {
            Ty::List(item) => item.order_fields(order),
            Ty::Record(fields) => {
                let Some(order) = order.as_array() else { return };
                let at = |name: &str| order.iter().position(|o| o[0] == name).unwrap_or(order.len());
                fields.sort_by_key(|(name, _)| at(name));
                for (name, ty) in fields {
                    ty.order_fields(&order.get(at(name)).map_or(Json::Null, |o| o[1].clone()));
                }
            }
            _ => {}
        }
    }

    /// The type's name, as an event's argument is shown without one.
    pub fn name(&self) -> String {
        match self {
            Ty::Text => "text".into(),
            Ty::Bool => "bool".into(),
            Ty::Number => "number".into(),
            Ty::Choice(_) => "choice".into(),
            Ty::Tone(_) => "tone".into(),
            Ty::Token(_) => "token".into(),
            Ty::Icon => "icon".into(),
            Ty::Image => "image".into(),
            Ty::List(_) => "list".into(),
            Ty::Record(_) => "record".into(),
            Ty::Event(_) => "event".into(),
            Ty::Slot => "slot".into(),
            Ty::Unknown => "value".into(),
        }
    }
}

/// One prop of the opened component.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessProp {
    pub name: String,
    pub ty: Ty,
    /// The default as a model literal (`{"text": "Remove"}`), or `None`
    /// (required, optional or an event).
    pub default: Option<Json>,
    pub optional: bool,
    /// Visible or accessibility text the caller can replace.
    pub label: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub integer: bool,
    /// On an event: its arguments' names, when the definition gives them.
    pub args: Vec<String>,
    /// On an event: the prop it reports a new value for (§5.2, D-15).
    pub updates: Option<String>,
    pub doc: String,
}

impl HarnessProp {
    /// A prop of `name` and `ty` with nothing else said.
    pub fn new(name: &str, ty: Ty) -> Self {
        HarnessProp {
            name: name.to_owned(),
            ty,
            default: None,
            optional: false,
            label: false,
            min: None,
            max: None,
            integer: false,
            args: Vec::new(),
            updates: None,
            doc: String::new(),
        }
    }

    fn read(p: &Json) -> Option<HarnessProp> {
        Some(HarnessProp {
            default: p.get("default").cloned(),
            optional: p["optional"].as_bool().unwrap_or(false),
            label: p["label"].as_bool().unwrap_or(false),
            min: p["min"].as_f64(),
            max: p["max"].as_f64(),
            integer: p["integer"].as_bool().unwrap_or(false),
            args: p["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect(),
            updates: p["updates"].as_str().map(str::to_owned),
            doc: p["doc"].as_str().unwrap_or_default().to_owned(),
            ..HarnessProp::new(p["name"].as_str()?, Ty::read(&p["type"]))
        })
    }

    /// An event as its caller binds it: `on_change(text)`.
    pub fn signature(&self) -> String {
        let Ty::Event(types) = &self.ty else { return self.name.clone() };
        let args: Vec<String> = types.iter().enumerate().map(|(i, t)| self.args.get(i).cloned().unwrap_or_else(|| t.name())).collect();
        format!("{}({})", self.name, args.join(", "))
    }
}

// ---- sample values (UI-7, D-59) --------------------------------------------

/// The grey box an image sample is when the project has no image.
pub const SAMPLE_IMAGE: &str =
    "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='320'%20height='200'%3E%3Crect%20width='320'%20height='200'%20fill='%23bbbbbb'/%3E%3C/svg%3E";
/// The icon a sample shows.
pub const SAMPLE_ICON: &str = "lucide::star";
/// How many items a sampled list holds.
pub const SAMPLE_ITEMS: usize = 3;

/// What samples are made against: the drawn theme and the project's images.
#[derive(Clone, Copy)]
pub struct SampleContext<'a> {
    pub theme: Option<&'a ThemeChoice>,
    pub images: &'a [String],
}

/// A name in words: `remove_label` is `Remove label`.
pub fn words(name: &str) -> String {
    let spaced = name.replace('_', " ");
    let mut chars = spaced.trim().chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// A number sample: 1, moved within the limits.
fn sample_number(min: Option<f64>, max: Option<f64>, integer: bool) -> f64 {
    let mut n = 1.0_f64;
    if let Some(min) = min {
        n = n.max(if integer { min.ceil() } else { min });
    }
    if let Some(max) = max {
        n = n.min(if integer { max.floor() } else { max });
    }
    n
}

fn number_literal(n: f64) -> Json {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        json!({"number": n as i64})
    } else {
        json!({"number": n})
    }
}

/// A value of `ty` made from the name `name`, or `None` when there is
/// nothing to make one from (a slot, an unknown type, an empty group).
pub fn sample(ty: &Ty, name: &str, cx: SampleContext) -> Option<Json> {
    Some(match ty {
        Ty::Text => json!({"text": words(name)}),
        Ty::Bool => json!({"bool": false}),
        Ty::Number => number_literal(1.0),
        Ty::Choice(keys) => json!({"choice": keys.first()?}),
        Ty::Tone(group) => json!({"tone": cx.theme?.tones.get(group)?.first()?}),
        Ty::Token(kind) => json!({"token": cx.theme?.tokens.iter().find(|(_, k)| *k == kind)?.0}),
        Ty::Icon => json!({"icon": SAMPLE_ICON}),
        Ty::Image => json!({"image": cx.images.first().map_or(SAMPLE_IMAGE, String::as_str)}),
        Ty::Record(_) => sample_item(ty, name, 1, cx)?,
        Ty::List(item) => {
            json!({"list": (1..=SAMPLE_ITEMS).filter_map(|i| sample_item(item, name, i, cx)).collect::<Vec<_>>()})
        }
        Ty::Event(_) | Ty::Slot | Ty::Unknown => return None,
    })
}

/// Item `i` (from 1) of the list `name`: texts read `{Field name} {i}`,
/// and an `id` or `key` is `i`.
pub fn sample_item(ty: &Ty, name: &str, i: usize, cx: SampleContext) -> Option<Json> {
    match ty {
        Ty::Text => Some(json!({"text": format!("{} {i}", words(name))})),
        Ty::Record(fields) => {
            let out: serde_json::Map<String, Json> = fields
                .iter()
                .filter_map(|(field, t)| {
                    let key = field == "id" || field == "key";
                    let value = match t {
                        Ty::Text if key => json!({"text": i.to_string()}),
                        Ty::Number if key => number_literal(i as f64),
                        Ty::Text => sample_item(t, field, i, cx)?,
                        _ => sample(t, field, cx)?,
                    };
                    Some((field.clone(), value))
                })
                .collect();
            Some(json!({"record": out}))
        }
        _ => sample(ty, name, cx),
    }
}

/// The sample each prop holds: only what would otherwise draw nothing (a
/// text or list with an empty default, a label's included, or a required
/// prop with no default). Optional props and props an event `updates` are
/// never sampled.
pub fn samples(design: &Design3, cx: SampleContext) -> BTreeMap<String, Json> {
    design
        .values()
        .filter(|p| !p.optional && design.updated_by(&p.name).is_none())
        .filter(|p| match (&p.ty, &p.default) {
            (_, None) => true,
            (Ty::Text, Some(d)) => d["text"] == "",
            (Ty::List(_), Some(d)) => d["list"].as_array().is_some_and(Vec::is_empty),
            _ => false,
        })
        .filter_map(|p| {
            let value = match p.ty {
                Ty::Number => number_literal(sample_number(p.min, p.max, p.integer)),
                _ => sample(&p.ty, &p.name, cx)?,
            };
            Some((p.name.clone(), value))
        })
        .collect()
}

/// The props the frames are sent: the samples (when on) under the values
/// set.
pub fn sent_props(design: &Design3, samples_on: bool, cx: SampleContext, set: &BTreeMap<String, Json>) -> BTreeMap<String, Json> {
    let mut out = if samples_on { samples(design, cx) } else { BTreeMap::new() };
    out.extend(set.iter().map(|(k, v)| (k.clone(), v.clone())));
    out
}

/// The events the frames are told about: every optional event, bound unless
/// turned off (all start on). A required event is always bound.
pub fn bindings(design: &Design3, off: &BTreeSet<String>) -> BTreeMap<String, bool> {
    design.events().filter(|e| e.optional).map(|e| (e.name.clone(), !off.contains(&e.name))).collect()
}

// ---- editing values ----------------------------------------------------------

/// Field `key` of a record literal.
pub fn field_of(record: Option<&Json>, key: &str) -> Option<Json> {
    record?["record"].get(key).cloned()
}

/// `record` with field `key` set, or without it.
pub fn with_field(record: Option<&Json>, key: &str, value: Option<Json>) -> Json {
    let mut fields = record.and_then(|r| r["record"].as_object().cloned()).unwrap_or_default();
    match value {
        Some(v) => fields.insert(key.to_owned(), v),
        None => fields.remove(key),
    };
    json!({"record": fields})
}

/// A list literal's items.
pub fn items_of(list: Option<&Json>) -> Vec<Json> {
    list.and_then(|l| l["list"].as_array().cloned()).unwrap_or_default()
}

/// The list literal of `items`.
pub fn list_of(items: Vec<Json>) -> Json {
    json!({"list": items})
}

/// An item's first text field (the item itself when it is a text), for its
/// row's title.
pub fn item_text(ty: &Ty, item: &Json) -> String {
    match ty {
        Ty::Record(fields) => fields
            .iter()
            .filter(|(name, t)| *t == Ty::Text && name != "id" && name != "key")
            .find_map(|(name, _)| field_of(Some(item), name))
            .or_else(|| fields.iter().find(|(_, t)| *t == Ty::Text).and_then(|(name, _)| field_of(Some(item), name)))
            .map(|v| literal_text(&v))
            .unwrap_or_default(),
        _ => literal_text(item),
    }
}

/// A `record`'s or `list`'s value in one line, read only inside a list item.
pub fn one_line(value: &Json) -> String {
    match value["record"].as_object() {
        Some(fields) => fields.iter().map(|(k, v)| format!("{k}: {}", literal_shown(v))).collect::<Vec<_>>().join(", "),
        None => literal_shown(value),
    }
}

/// Why a number field's text isn't taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberError {
    NotANumber,
    Whole,
    Range,
}

/// The literal a number field's text sets, or why not.
pub fn number_value(text: &str, min: Option<f64>, max: Option<f64>, integer: bool) -> Result<Json, NumberError> {
    let n = text.trim().parse::<f64>().ok().filter(|n| n.is_finite()).ok_or(NumberError::NotANumber)?;
    if integer && n.fract() != 0.0 {
        return Err(NumberError::Whole);
    }
    if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
        return Err(NumberError::Range);
    }
    Ok(number_literal(n))
}

/// The most keys, and characters in all, that a choice shows as segments.
pub const SEGMENTS_MAX_KEYS: usize = 4;
pub const SEGMENTS_MAX_CHARS: usize = 24;

/// The control UI-7's table gives a type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Text,
    Switch,
    /// An optional bool: Unset, On, Off.
    BoolSelect,
    Number,
    Segments,
    Select,
    IconSearch,
    ImageSearch,
    Record,
    List,
    /// A `record` or `list` inside a list item.
    ReadOnly,
    Unknown,
}

/// The control for a prop of `ty` whose choices are `keys`.
pub fn control_for(ty: &Ty, optional: bool, keys: &[String], in_item: bool) -> ControlKind {
    match ty {
        Ty::Text => ControlKind::Text,
        Ty::Bool if optional => ControlKind::BoolSelect,
        Ty::Bool => ControlKind::Switch,
        Ty::Number => ControlKind::Number,
        Ty::Choice(_) | Ty::Tone(_) => {
            if keys.len() <= SEGMENTS_MAX_KEYS && keys.iter().map(|k| k.chars().count()).sum::<usize>() <= SEGMENTS_MAX_CHARS {
                ControlKind::Segments
            } else {
                ControlKind::Select
            }
        }
        Ty::Token(_) => ControlKind::Select,
        Ty::Icon => ControlKind::IconSearch,
        Ty::Image => ControlKind::ImageSearch,
        Ty::Record(_) | Ty::List(_) if in_item => ControlKind::ReadOnly,
        Ty::Record(_) => ControlKind::Record,
        Ty::List(_) => ControlKind::List,
        Ty::Event(_) | Ty::Slot | Ty::Unknown => ControlKind::Unknown,
    }
}

/// A literal's value as the harness's controls hold it: a field's text, a
/// switch's `true`/`false`, a choice key; `""` for anything else.
pub fn literal_text(value: &Json) -> String {
    let Some((_, inner)) = value.as_object().and_then(|o| o.iter().next()) else { return String::new() };
    match inner {
        Json::String(s) => s.clone(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A literal as the event log shows it: text quoted, others bare
/// (`"usage"`, `true`, `12`, `md`), lists and records as `[…]` and `{…}`.
pub fn literal_shown(value: &Json) -> String {
    let Some((kind, inner)) = value.as_object().and_then(|o| o.iter().next()) else { return "unset".into() };
    match (kind.as_str(), inner) {
        ("text", Json::String(s)) => format!("{s:?}"),
        ("list", Json::Array(items)) => format!("[{}]", items.iter().map(literal_shown).collect::<Vec<_>>().join(", ")),
        ("record", Json::Object(fields)) => {
            format!("{{{}}}", fields.iter().map(|(k, v)| format!("{k}: {}", literal_shown(v))).collect::<Vec<_>>().join(", "))
        }
        _ => literal_text(value),
    }
}

/// What a frame reports: an `emit` at its root, or a call it can't run
/// (`{"event", "args"}` or `{"call", "args"}`).
#[derive(Clone, Debug, PartialEq)]
pub struct Emitted {
    pub event: String,
    pub args: Vec<Json>,
    /// A call the preview can't make (S-7).
    pub call: bool,
}

impl Emitted {
    pub fn parse(data: &str) -> Option<Emitted> {
        let v: Json = serde_json::from_str(data).ok()?;
        let call = v["event"].is_null();
        let name = v[if call { "call" } else { "event" }].as_str()?.to_owned();
        Some(Emitted { event: name, args: v["args"].as_array().cloned().unwrap_or_default(), call })
    }

    /// The event log's line: `on_change("usage")`.
    pub fn line(&self) -> String {
        format!("{}({})", self.event, self.args.iter().map(literal_shown).collect::<Vec<_>>().join(", "))
    }
}

/// The `updates` pairing (§5.2, D-15): after `emitted`, the harness's
/// values with the reported prop set to the event's first argument.
/// `None` when the event updates no prop (or reports no value).
pub fn paired(design: &Design3, values: &BTreeMap<String, Json>, emitted: &Emitted) -> Option<(String, BTreeMap<String, Json>)> {
    let prop = design.updates(&emitted.event).filter(|_| !emitted.call)?;
    let value = emitted.args.first().filter(|a| !a.is_null())?;
    let mut next = values.clone();
    next.insert(prop.to_owned(), value.clone());
    Some((prop.to_owned(), next))
}

/// The most lines the event log keeps: the newest, enough to follow a
/// session of clicking without the sidebar growing without end.
pub const EVENT_LOG_LINES: usize = 100;

/// One line of the event log (UI-9).
#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    /// Counts up over the page's lines.
    pub n: u64,
    pub text: String,
    /// The prop the event updated.
    pub updated: Option<String>,
    /// A call the preview only records.
    pub not_run: bool,
    /// How many times in a row it came.
    pub count: u32,
}

/// The log with a line added first: a repeat of the newest counts up
/// instead, and the log keeps [`EVENT_LOG_LINES`].
pub fn logged(log: &[LogLine], text: String, updated: Option<String>, not_run: bool) -> Vec<LogLine> {
    if let Some(first) = log.first() {
        if first.text == text && first.updated == updated && first.not_run == not_run {
            let mut out = log.to_vec();
            out[0].count += 1;
            return out;
        }
    }
    let line = LogLine { n: log.first().map_or(0, |l| l.n + 1), text, updated, not_run, count: 1 };
    std::iter::once(line).chain(log.iter().take(EVENT_LOG_LINES - 1).cloned()).collect()
}

/// The renderer's address for a frame drawn in `mode` (`?mode=dark`): the
/// one thing frames of one request differ in. `build` is the project
/// renderer's, `None` for the stock one.
pub fn render_url(build: Option<&str>, mode: Option<&str>) -> String {
    let at = build.map(|id| format!("/renderer/{}", query_escape(id))).unwrap_or_default();
    let mode = mode.map(|mode| format!("?mode={}", query_escape(mode))).unwrap_or_default();
    format!("{at}/render.html{mode}")
}

/// The request a format-3 frame reads at load: the upload, the route, the
/// theme picked, the harness's props and which events are bound. The mode
/// comes from the frame's own address ([`render_url`]).
pub fn request3(source: &str, route: Option<&str>, theme: Option<&str>, props: &BTreeMap<String, Json>, events: &BTreeMap<String, bool>) -> String {
    json!({"source": source, "route": route, "theme": theme, "props": props, "events": events}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: &str) -> Entry {
        Entry { path: path.into(), kind: kind.into(), ..Entry::default() }
    }

    fn app_source() -> String {
        json!({"app":{"routes":[
            {"id":"home","label":"Home","path":"/","screen":"design/home.screen.json"},
            {"id":"setup","label":"Setup","path":"/setup","screen":"design/setup.screen.json"}]},
            "screens":{}}).to_string()
    }

    #[test]
    fn events_parse_and_others_are_ignored() {
        assert_eq!(
            DesignEvent::parse("revision", r#"{"revision":3,"path":"a.json","source":"{}","renderer":"project"}"#),
            Some(DesignEvent::Revision { revision: 3, source: "{}".into(), renderer: "project".into() })
        );
        assert_eq!(
            DesignEvent::parse("problem", r#"{"revision":4,"error":"bad"}"#),
            Some(DesignEvent::Problem { revision: 4, error: "bad".into(), problems: Vec::new() })
        );
        assert_eq!(DesignEvent::parse("other", r#"{"revision":1}"#), None);
        assert_eq!(DesignEvent::parse("revision", "not json"), None);
    }

    #[test]
    fn routes_come_from_an_app_upload_only() {
        let found = routes(&app_source());
        assert_eq!(found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["home", "setup"]);
        assert!(routes(r#"{"kind":"screen"}"#).is_empty());
        // A format-3 component that runs under an app draws itself, with no route.
        let mut component: Json = serde_json::from_str(&app_source()).unwrap();
        component["format"] = json!(3);
        component["kind"] = json!("component");
        assert!(routes(&component.to_string()).is_empty());
        component["kind"] = json!("app");
        assert_eq!(routes(&component.to_string()).len(), 2);
    }

    fn strings(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn follow_stays_shows_a_route_or_opens_the_written_file() {
        let models = [entry("design/shop.app.json", "app"), entry("design/home.screen.json", "screen"), entry("design/other.screen.json", "screen")];
        let app = routes(&app_source());
        assert_eq!(follow(Some("design/other.screen.json"), &[], &strings(&["design/other.screen.json"]), &models, &[]), Follow::Stay);
        assert_eq!(follow(Some("design/shop.app.json"), &app, &strings(&["design/setup.screen.json"]), &models, &[]), Follow::Route("setup".into()));
        assert_eq!(
            follow(Some("design/home.screen.json"), &[], &strings(&["design/other.screen.json"]), &models, &[]),
            Follow::Open("design/other.screen.json".into())
        );
        // An app first, then a screen, then a component; the first by name.
        assert_eq!(
            follow(None, &[], &strings(&["design/home.screen.json", "design/shop.app.json"]), &models, &[]),
            Follow::Open("design/shop.app.json".into())
        );
        assert_eq!(
            follow(None, &[], &strings(&["design/other.screen.json", "design/home.screen.json"]), &models, &[]),
            Follow::Open("design/home.screen.json".into())
        );
        // A JSON file that isn't a design is not followed, and neither is a
        // token or theme file (they are listed apart).
        assert_eq!(follow(None, &[], &strings(&["package.json", "design/tokens.json"]), &models, &[]), Follow::Stay);
    }

    /// Writing a component the open design places redraws it and stays.
    #[test]
    fn follow_stays_on_a_design_whose_component_was_written() {
        let mut card = entry("design/card.component.json", "component");
        card.name = Some("Card".into());
        let models = [entry("design/home.screen.json", "screen"), card];
        let placed = strings(&["app::Card", "design/home.screen.json"]);
        let written = strings(&["design/card.component.json"]);
        assert_eq!(follow(Some("design/home.screen.json"), &[], &written, &models, &placed), Follow::Stay);
        assert_eq!(follow(Some("design/home.screen.json"), &[], &written, &models, &[]), Follow::Open("design/card.component.json".into()));
    }

    #[test]
    fn rows_group_sort_and_name_themselves() {
        let named = |path: &str, kind: &str, name: &str| Entry { name: Some(name.into()), ..entry(path, kind) };
        let models = [
            named("design/settings/row.component.json", "component", "Row"),
            named("design/home/row.component.json", "component", "Row"),
            entry("design/badge.component.json", "component"),
            entry("design/broken.screen.json", UNREADABLE),
            named("design/shop.app.json", "app", "Shop"),
        ];
        let themes = [named("design/themes/brand.theme.json", "theme", "brand"), named("design/tokens.json", "tokens", "AppTokens")];
        let grouped_rows: Vec<(Group, Vec<String>)> =
            grouped(&models, &themes, "").into_iter().map(|(g, rows)| (g, rows.into_iter().map(|r| r.name).collect())).collect();
        assert_eq!(
            grouped_rows,
            [
                (Group::Apps, strings(&["Shop"])),
                (Group::Screens, strings(&["broken.screen.json"])),
                (Group::Components, strings(&["badge", "home/Row", "settings/Row"])),
                (Group::Themes, strings(&["AppTokens", "brand"])),
            ]
        );
        // The filter matches name and path, ignoring case, and hides empty groups.
        let hit = grouped(&models, &themes, "SETTINGS");
        assert_eq!(hit.iter().map(|(g, r)| (*g, r.len())).collect::<Vec<_>>(), [(Group::Components, 1)]);
        assert!(grouped(&models, &themes, "nothing").is_empty());
    }

    /// One mark at most, the first that applies.
    #[test]
    fn a_row_takes_its_first_mark_in_order() {
        let seen = BTreeMap::from([("design/a.screen.json".to_string(), 1)]);
        let base = Entry { revision: Some(2), ..entry("design/a.screen.json", "screen") };
        let all = |e: &Entry| mark(e, std::slice::from_ref(e), &seen);
        assert_eq!(all(&base), Some(Mark::Changed));
        let errors = Entry { errors: 2, ..base.clone() };
        assert_eq!(all(&errors), Some(Mark::Errors(2)));
        let old = Entry { format: Some(2), ..errors.clone() };
        assert_eq!(all(&old), Some(Mark::Format(2)), "the format mark before the errors");
        let unreadable = Entry { kind: UNREADABLE.into(), ..old };
        assert_eq!(all(&unreadable), Some(Mark::Unreadable(None)));
        // Not newer than when it was open, or never open: no dot.
        assert_eq!(all(&Entry { revision: Some(1), ..base.clone() }), None);
        assert_eq!(mark(&base, &[], &BTreeMap::new()), None);
        // A JSON component in a project whose components are Rust.
        let json = Entry { revision: Some(1), ..entry("design/b.component.json", "component") };
        let rust = entry("src/ui/c.rs", "component");
        assert_eq!(mark(&json, &[json.clone(), rust], &seen), Some(Mark::Json));
        assert_eq!(mark(&json, std::slice::from_ref(&json), &seen), None);
    }

    fn library() -> Vec<Crate> {
        let component = |path: &str, declarative: bool, errors: &[&str]| {
            json!({"path": path, "name": path.rsplit("::").next(), "declarative": declarative, "file": "/kit/src/a.rs", "line": 7, "errors": errors})
        };
        serde_json::from_value(json!([
            {"name": "ui", "package": "idea-ui", "version": "3.1.0",
                "components": [component("ui::Spacer", true, &["a.rs:7: no"]), component("ui::Button", false, &[]), component("ui::Divider", true, &[])]},
            {"name": "charts", "package": "charts", "version": "1.0.0", "components": [component("charts::Bars", false, &[])]},
            {"name": "macros_only", "package": "macros-only", "version": "1.0.0", "components": []},
        ]))
        .unwrap()
    }

    /// UI-2: a group per dependency crate, after Components and before
    /// Themes, closed until opened or matched.
    #[test]
    fn dependency_crates_list_between_components_and_themes() {
        let models = [entry("design/badge.component.json", "component")];
        let themes = [entry("design/tokens.json", "tokens")];
        let crates = library();
        let list = |filter: &str, open: &[&str]| -> Vec<(String, Vec<ListRow>)> {
            let open = open.iter().map(|s| s.to_string()).collect();
            sections(&ListInput { models: &models, themes: &themes, crates: &crates, filter, open: &open, seen: &BTreeMap::new() })
                .into_iter()
                .map(|s| {
                    let heading = match s.heading {
                        Heading::Group(g) => format!("{g:?}"),
                        Heading::Crate { name, package, version, count } => format!("{name} {package} {version} {count}"),
                    };
                    (heading, s.rows)
                })
                .collect()
        };
        let heads = |l: &[(String, Vec<ListRow>)]| l.iter().map(|(h, rows)| (h.clone(), rows.len())).collect::<Vec<_>>();
        let closed = list("", &[]);
        let expect = [("Components", 1), ("charts charts 1.0.0 1", 0), ("ui idea-ui 3.1.0 3", 0), ("Themes", 1)];
        assert_eq!(heads(&closed), expect.map(|(h, n)| (h.to_string(), n)));

        let open = list("", &["ui"]);
        let rows: Vec<(&str, Option<Mark>)> = open[2].1.iter().map(|r| (r.name.as_str(), r.mark.clone())).collect();
        assert_eq!(rows, [("Button", Some(Mark::Rust)), ("Divider", None), ("Spacer", Some(Mark::Errors(1)))]);
        assert_eq!((open[2].1[1].path.as_str(), open[2].1[1].tip.as_str()), ("ui::Divider", "ui::Divider · /kit/src/a.rs:7"));

        // A match opens its crate, whatever was opened by hand.
        assert_eq!(heads(&list("DIVID", &["charts"])), [("ui idea-ui 3.1.0 3".to_string(), 1)]);
        assert!(list("nothing", &["ui"]).is_empty());
    }

    /// A Rust component's path opens like a file's, reads as its name, and
    /// is what the agent is given.
    #[test]
    fn a_rust_path_opens_and_reads_as_its_name() {
        let at = |current: &str, has_source: bool, problem: bool| {
            stage(StageInput { current, listed: true, models: &[], themes: &[], renderer: None, has_source, problem })
        };
        assert_eq!(at("idea_ui::Divider", false, false), Stage::Opening);
        assert_eq!(at("idea_ui::Gone", false, true), Stage::NeverDrawn, "with the server's reason");
        assert_eq!(at("idea_ui::Divider", true, false), Stage::Frames { stale: false });
        assert_eq!(stem("idea_ui::Divider"), "Divider");
        assert_eq!(stem("src/ui/badge.rs::Badge"), "Badge");
        assert_eq!(path_from_hash("#idea_ui::Divider").as_deref(), Some("idea_ui::Divider"));
        let props = BTreeMap::from([("axis".to_string(), json!({"choice": "vertical"}))]);
        assert_eq!(design_reference("idea_ui::Divider", "Divider", &props, None), r#"idea_ui::Divider with {"axis":{"choice":"vertical"}}"#);
        assert_eq!(design_reference("src/ui/badge.rs::Badge", "Badge", &BTreeMap::new(), None), "src/ui/badge.rs › Badge");
        let problem = Problem { file: "src/badge.rs".into(), line: Some(3), ..Problem::default() };
        assert_eq!(problem.place(), "src/badge.rs:3", "the reader has no column");
    }

    #[test]
    fn every_stage_state() {
        let screen = entry("design/a.screen.json", "screen");
        let old = Entry { format: Some(2), ..entry("design/old.screen.json", "screen") };
        let theme = entry("design/themes/brand.theme.json", "theme");
        let tokens = entry("design/tokens.json", "tokens");
        let (models, themes) = ([screen, old], [theme, tokens]);
        let at = |current: &str, renderer: Option<&str>, has_source: bool, problem: bool| {
            stage(StageInput { current, listed: true, models: &models, themes: &themes, renderer, has_source, problem })
        };
        assert_eq!(at("", None, false, false), Stage::Idle);
        assert_eq!(stage(StageInput { current: "", listed: true, models: &[], themes: &[], renderer: None, has_source: false, problem: false }), Stage::Empty);
        assert_eq!(at("design/gone.screen.json", None, false, false), Stage::Removed);
        assert_eq!(at("design/themes/brand.theme.json", None, false, true), Stage::Theme);
        assert_eq!(at("design/tokens.json", None, false, false), Stage::Theme);
        assert_eq!(at("design/old.screen.json", None, true, false), Stage::Old(2));
        assert_eq!(at("design/a.screen.json", Some("no wasm"), true, false), Stage::Renderer("no wasm".into()));
        assert_eq!(at("design/a.screen.json", None, false, false), Stage::Opening);
        assert_eq!(at("design/a.screen.json", None, false, true), Stage::NeverDrawn);
        assert_eq!(at("design/a.screen.json", None, true, false), Stage::Frames { stale: false });
        assert_eq!(at("design/a.screen.json", None, true, true), Stage::Frames { stale: true });
        // Before the list arrives nothing is said to be removed.
        let early = stage(StageInput { current: "design/x.json", listed: false, models: &[], themes: &[], renderer: None, has_source: false, problem: false });
        assert_eq!(early, Stage::Opening);
    }

    #[test]
    fn widths_custom_limits_and_frame_rows() {
        assert_eq!(widths(Mode::Both, 768.0), [Width::Px(PHONE_WIDTH), Width::Px(DESKTOP_WIDTH)]);
        assert_eq!(widths(Mode::Fit, 768.0), [Width::Fill]);
        assert_eq!(widths(Mode::Custom, 500.0), [Width::Px(500.0)]);
        assert_eq!(custom_width("12"), Some(MIN_WIDTH));
        assert_eq!(custom_width("9000"), Some(MAX_WIDTH));
        assert_eq!(custom_width("abc"), None);
        let modes = [Some("light".to_string()), Some("dark".to_string())];
        let shape = |w: &[Width], m: &[Option<String>]| rows(w, m).iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(shape(&widths(Mode::Both, 0.0), &modes), [2, 2], "light above dark");
        assert_eq!(shape(&widths(Mode::Phone, 0.0), &modes), [2], "side by side");
        assert_eq!(shape(&widths(Mode::Both, 0.0), &[None]), [2]);
        assert!(stacked(true, 2, 1, 390.0), "a phone's Both stacks");
        assert!(stacked(false, 1, 2, 500.0), "light and dark stack under 600");
        assert!(!stacked(false, 1, 2, 700.0));
        assert!(!stacked(false, 2, 1, 500.0));
    }

    #[test]
    fn captions_name_the_width_scale_and_mode() {
        assert_eq!(caption_parts("Phone", None, 390.0, 0.5), ["Phone", "390", "50%"]);
        assert_eq!(caption_parts("Phone", Some("light"), 390.0, 0.5), ["Phone", "light", "390", "50%"]);
        assert_eq!(caption_parts("Fit", None, 812.0, 1.0), ["Fit", "812"]);
        assert_eq!(caption_parts("Phone", Some("light"), 390.0, 0.3), ["Phone"], "under 140 drawn");
    }

    fn theme(modes: &[(&str, Option<&str>)], default_mode: &str) -> ThemeChoice {
        ThemeChoice {
            name: "brand".into(),
            default_mode: default_mode.into(),
            modes: modes.iter().map(|(n, s)| (n.to_string(), s.map(str::to_owned))).collect(),
            ..ThemeChoice::default()
        }
    }

    #[test]
    fn mode_options_for_one_scheme_both_and_a_named_mode() {
        let one = theme(&[("light", Some("light"))], "light");
        assert_eq!(mode_choices(&one), ["light"]);
        let both = theme(&[("light", Some("light")), ("dark", Some("dark"))], "system");
        assert_eq!(mode_choices(&both), ["system", "light", "dark", "both"]);
        let named = theme(&[("light", Some("light")), ("dark", Some("dark")), ("high_contrast", None)], "system");
        assert_eq!(mode_choices(&named), ["system", "light", "dark", "both", "mode:high_contrast"]);
        // The pick holds while the theme has it, else System, else the default.
        assert_eq!(mode_for(&named, "mode:high_contrast"), "mode:high_contrast");
        assert_eq!(mode_for(&both, "mode:high_contrast"), "system");
        assert_eq!(mode_for(&one, "dark"), "light");
        assert_eq!(mode_for(&theme(&[("night", Some("dark")), ("dim", None)], "dim"), ""), "mode:dim");
        assert_eq!(frame_modes("both"), ["light", "dark"]);
        assert_eq!(frame_modes("mode:dim"), ["dim"]);
    }

    #[test]
    fn references_for_the_agent() {
        let props = BTreeMap::from([("label".to_string(), json!({"text": "Overdue"}))]);
        assert_eq!(design_reference("design/badge.component.json", "Badge", &BTreeMap::new(), None), "design/badge.component.json › Badge");
        assert_eq!(
            design_reference("design/badge.component.json", "Badge", &props, Some(("night_shift", "dark"))),
            r#"design/badge.component.json › Badge with {"label":{"text":"Overdue"}} in night_shift, dark"#
        );
        let problem = |severity: &str, node: Option<&str>, line: Option<u64>| Problem {
            severity: severity.into(),
            file: "design/panel.screen.json".into(),
            node: node.map(str::to_owned),
            at: node.map(|_| "on_click".into()),
            line,
            col: line,
            message: "no such token".into(),
            ..Problem::default()
        };
        assert_eq!(problem("error", Some("go"), None).place(), "panel › go.on_click");
        assert_eq!(problem("error", None, Some(4)).place(), "design/panel.screen.json:4:4");
        let text = error_reference("ref", &[problem("error", Some("go"), None), problem("warning", None, None)]);
        assert_eq!(text, "ref\npanel › go.on_click: no such token", "warnings are left out");
        assert_eq!(old_reference("design/a.screen.json", 2), "design/a.screen.json is format 2; make it again with design_new");
    }

    #[test]
    fn problems_arrive_as_records() {
        let data = r#"{"revision":4,"error":"text","problems":[
            {"severity":"warning","rule":"hard-coded-text","file":"a","message":"w"},
            {"severity":"error","rule":"unknown-token","file":"a","node":"go","message":"e"}]}"#;
        let Some(DesignEvent::Problem { problems, .. }) = DesignEvent::parse("problem", data) else { panic!("a problem") };
        assert_eq!(problems.iter().filter(|p| p.is_error()).map(|p| p.message.as_str()).collect::<Vec<_>>(), ["e"]);
    }

    #[test]
    fn what_is_kept_reads_back_and_defaults_when_unreadable() {
        let mut kept = Kept { width: "custom".into(), custom: 500.0, follow: false, files: false, ..Kept::default() };
        kept.seen.insert("design/a.json".into(), 7);
        kept.crates.insert("idea_ui".into());
        assert_eq!(Kept::read(Some(&kept.write())), kept);
        assert_eq!(Kept::read(None), Kept::default());
        assert_eq!(Kept::read(Some("not json")), Kept::default());
        assert_eq!(storage_key("/p"), "design-studio:/p");
    }

    fn asset(path: &str, size: Option<(u32, u32)>, bytes: u64) -> Asset {
        Asset { path: path.into(), width: size.map(|s| s.0), height: size.map(|s| s.1), bytes, format: "jpg".into(), modified: None, references: Vec::new() }
    }

    #[test]
    fn images_come_newest_first_with_each_design_that_uses_them_once() {
        let at = |path: &str, modified| Asset { modified, ..asset(path, None, 1) };
        let sorted = newest_first(vec![at("/assets/old.png", Some(1)), at("/assets/b.png", None), at("/assets/new.png", Some(9)), at("/assets/a.png", None)]);
        assert_eq!(sorted.iter().map(asset_name).collect::<Vec<_>>(), ["new.png", "old.png", "a.png", "b.png"]);
        let used = Asset { references: ["design/home.screen.json", "design/home.screen.json", "design/gone.screen.json"]
            .iter().map(|f| Reference { file: f.to_string() }).collect(), ..asset("/assets/x.png", None, 1) };
        let models = [Entry { name: Some("Home".into()), ..entry("design/home.screen.json", "screen") }];
        let names = used_by(&used, &models).into_iter().map(|(_, name)| name).collect::<Vec<_>>();
        assert_eq!(names, ["Home", "gone"]);
        assert_eq!(matching(&sorted, "OLD").len(), 1);
    }

    #[test]
    fn assets_events_and_how_an_image_reads() {
        let data = r#"{"assets":[{"path":"/assets/hero.jpg","width":1600,"height":900,"bytes":250880,"format":"jpg","references":[]}]}"#;
        let list = assets(data).unwrap();
        assert_eq!(list, [asset("/assets/hero.jpg", Some((1600, 900)), 250880)]);
        assert_eq!(assets("nope"), None);
        assert_eq!(asset_name(&list[0]), "hero.jpg");
        assert_eq!(pixel_size(&list[0]).as_deref(), Some("1600×900"));
        assert_eq!(pixel_size(&asset("/assets/x.svg", None, 1)), None);
        assert_eq!(byte_size(820), "820 B");
        assert_eq!(byte_size(250880), "245 KB");
        assert_eq!(byte_size(3_355_443), "3.2 MB");
        assert_eq!(reference(&list[0]), "/assets/hero.jpg (1600×900)");
        assert_eq!(reference(&asset("/assets/x.svg", None, 1)), "/assets/x.svg");
        assert_eq!(upload_url("My Photo.png"), "/assets?name=My%20Photo.png");
    }

    #[test]
    fn upload_answers_and_the_page_token() {
        let stored = r#"{"path":"/assets/a.png","width":1,"height":1,"bytes":68,"format":"png"}"#;
        assert!(matches!(Uploaded::read(200, stored), Uploaded::Stored(a) if a.path == "/assets/a.png"));
        assert_eq!(Uploaded::read(403, r#"{"error":"missing or stale upload token"}"#), Uploaded::StaleToken);
        assert_eq!(Uploaded::read(415, r#"{"error":"not an image"}"#), Uploaded::NotImage);
        assert_eq!(Uploaded::read(413, ""), Uploaded::TooLarge);
        assert_eq!(Uploaded::read(400, r#"{"error":"no usable file name"}"#), Uploaded::BadName);
        assert_eq!(Uploaded::read(500, ""), Uploaded::Failed("HTTP 500".into()));
        assert_eq!(Uploaded::read(0, ""), Uploaded::NoAnswer);
        let page = r#"<html><head><meta name="design-token" content="ab12"><title>x</title>"#;
        assert_eq!(token_in_page(page).as_deref(), Some("ab12"));
        assert_eq!(token_in_page("<html><head></head>"), None);
    }

    #[test]
    fn revise_answers_and_hash_paths() {
        assert_eq!(Revised::parse(r#"{"notes":[]}"#), Revised::Drawn);
        assert_eq!(Revised::parse(r#"{"error":"x"}"#), Revised::Failed("x".into()));
        assert_eq!(Revised::parse(r#"{"reload":true}"#), Revised::Reload);
        assert_eq!(path_from_hash("#design/my%20screen.json").as_deref(), Some("design/my screen.json"));
        assert_eq!(path_from_hash("#"), None);
        assert_eq!(query_escape("design/a b&c.json"), "design/a%20b%26c.json");
        assert_eq!(serde_json::from_str::<Json>(&request("{}", Some("home"))).unwrap(), json!({"route":"home","source":"{}"}));
    }

    fn upload3(kind: &str, props: Json) -> String {
        json!({
            "format": 3, "kind": kind, "path": "design/x.component.json", "root": "app::X",
            "definitions": {"app::X": {"props": props}},
            "themes": [
                {"name": "base", "modes": {"light": {"scheme": "light"}}, "tones": {"intent": {"members": {"primary": {}}}}},
                {"name": "brand", "extends": "base", "modes": {"dark": {"scheme": "dark"}}, "tones": {"intent": {"members": {"brand": {}}}}}
            ],
            "offered": ["brand"], "theme": "brand",
        })
        .to_string()
    }

    #[test]
    fn a_format3_upload_reads_its_props_themes_and_modes() {
        let props = json!([
            {"name": "label", "type": "text", "default": {"text": ""}},
            {"name": "size", "type": {"choice": ["sm", "md"]}, "default": {"choice": "md"}},
            {"name": "tone", "type": {"tone": "intent"}},
            {"name": "checked", "type": "bool", "default": {"bool": false}},
            {"name": "on_change", "type": {"event": ["bool"]}, "optional": true, "updates": "checked"},
            {"name": "items", "type": {"list": "text"}},
            {"name": "lead", "type": "slot"},
        ]);
        let d = Design3::read(&upload3("component", props.clone())).unwrap();
        assert_eq!(d.themes.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["brand"]);
        assert_eq!(mode_choices(&d.themes[0]), ["system", "light", "dark", "both"], "dark from brand, light from the base it extends");
        assert_eq!(d.themes[0].tones["intent"], ["primary", "brand"]);
        let types: Vec<&Ty> = d.values().map(|p| &p.ty).collect();
        assert_eq!(
            types,
            [
                &Ty::Text,
                &Ty::Choice(vec!["sm".into(), "md".into()]),
                &Ty::Tone("intent".into()),
                &Ty::Bool,
                &Ty::List(Box::new(Ty::Text)),
            ]
        );
        assert_eq!(d.events().map(|p| p.signature()).collect::<Vec<_>>(), ["on_change(bool)"]);
        assert_eq!(d.updates("on_change"), Some("checked"));
        assert_eq!(d.updated_by("checked"), Some("on_change"));
        assert!(Design3::read(&upload3("screen", props)).unwrap().props.is_empty(), "a screen has no harness");
        assert_eq!(Design3::read(r#"{"format":2}"#), None);
    }

    #[test]
    fn number_text_reads_within_limits_or_says_why() {
        assert_eq!(number_value("12.5", None, None, false), Ok(json!({"number": 12.5})));
        assert_eq!(number_value("twelve", None, None, false), Err(NumberError::NotANumber));
        assert_eq!(number_value("1.5", None, None, true), Err(NumberError::Whole));
        assert_eq!(number_value("-1", Some(0.0), None, false), Err(NumberError::Range));
        assert_eq!(literal_text(&json!({"number": 12})), "12");
        assert_eq!(literal_text(&json!({"choice": "md"})), "md");
    }

    /// The `updates` pairing: an event that reports a prop sets it in the
    /// harness; one that doesn't leaves the values alone. A call is logged,
    /// never paired.
    #[test]
    fn an_emit_updates_its_paired_prop_and_a_call_does_not() {
        let props = json!([
            {"name": "checked", "type": "bool", "default": {"bool": false}},
            {"name": "on_change", "type": {"event": ["bool"]}, "updates": "checked"},
            {"name": "on_remove", "type": {"event": []}},
        ]);
        let d = Design3::read(&upload3("component", props)).unwrap();
        let values = BTreeMap::new();
        let change = Emitted::parse(r#"{"event":"on_change","args":[{"bool":true}]}"#).unwrap();
        let (prop, next) = paired(&d, &values, &change).unwrap();
        assert_eq!(prop, "checked");
        assert_eq!(next["checked"], json!({"bool": true}));
        assert_eq!(change.line(), "on_change(true)");
        let remove = Emitted::parse(r#"{"event":"on_remove","args":[]}"#).unwrap();
        assert_eq!(paired(&d, &values, &remove), None);
        assert_eq!(remove.line(), "on_remove()");
        let call = Emitted::parse(r#"{"call":"on_change","args":[{"bool":true}]}"#).unwrap();
        assert!(call.call);
        assert_eq!(paired(&d, &values, &call), None);
        let tab = Emitted { event: "on_change".into(), args: vec![json!({"text": "usage"}), json!({"list": [{"number": 1}]})], call: false };
        assert_eq!(tab.line(), r#"on_change("usage", [1])"#);
    }

    #[test]
    fn a_frame_names_its_mode_and_the_request_its_theme() {
        assert_eq!(render_url(None, Some("dark")), "/render.html?mode=dark");
        assert_eq!(render_url(None, None), "/render.html");
        assert_eq!(render_url(Some("0a1b-17"), Some("dark")), "/renderer/0a1b-17/render.html?mode=dark");
        let props = BTreeMap::from([("checked".to_string(), json!({"bool": true}))]);
        assert_eq!(
            serde_json::from_str::<Json>(&request3("{}", None, Some("brand"), &props, &BTreeMap::from([("on_x".to_string(), true)]))).unwrap(),
            json!({"source": "{}", "route": null, "theme": "brand", "props": {"checked": {"bool": true}}, "events": {"on_x": true}})
        );
    }

}
