//! What the studio decides, apart from the browser: the server's events
//! read into values, which file to follow after a write, an app's routes,
//! the frame widths of each viewport mode and the request a frame reads.
//! Plain functions, so they are tested natively.

use serde::Deserialize;
use serde_json::{json, Value as Json};

/// One design file the server lists (`/live/project`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Entry {
    /// Relative to the project, `/`-separated.
    pub path: String,
    /// `screen`, `component` or `app`.
    pub kind: String,
}

/// A `models` event: the project's design files, and the ones written
/// since the last event (empty on the first).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Models {
    pub models: Vec<Entry>,
    #[serde(default)]
    pub written: Vec<String>,
}

/// A design stream's event.
#[derive(Clone, Debug, PartialEq)]
pub enum DesignEvent {
    /// The upload to draw (what design_preview draws), at a revision.
    Revision { revision: u64, source: String },
    /// Why the files can't be drawn now.
    Problem { revision: u64, error: String },
}

impl DesignEvent {
    /// Read event `name` with `data` (JSON), or `None` for anything else.
    pub fn parse(name: &str, data: &str) -> Option<DesignEvent> {
        let value: Json = serde_json::from_str(data).ok()?;
        let revision = value["revision"].as_u64()?;
        match name {
            "revision" => Some(DesignEvent::Revision { revision, source: value["source"].as_str()?.to_owned() }),
            "problem" => Some(DesignEvent::Problem { revision, error: value["error"].as_str()?.to_owned() }),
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

/// The routes of an app upload (`{"app": …, "screens": …}`); empty for a
/// screen or component.
pub fn routes(source: &str) -> Vec<Route> {
    let Ok(value) = serde_json::from_str::<Json>(source) else { return Vec::new() };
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

/// After `written` changed on disk: stay on the open design when it is one
/// of them, show the open app's route whose screen changed, or open the
/// written file, an app first (writing an app's files writes the app and
/// its screens together).
pub fn follow(current: Option<&str>, routes: &[Route], written: &[String], models: &[Entry]) -> Follow {
    if current.is_some_and(|c| written.iter().any(|w| w == c)) {
        return Follow::Stay;
    }
    if let Some(route) = routes.iter().find(|r| written.contains(&r.screen)) {
        return Follow::Route(route.id.clone());
    }
    let listed = |w: &&String| models.iter().any(|m| &m.path == *w);
    let app = written.iter().filter(listed).find(|w| models.iter().any(|m| &m.path == *w && m.kind == "app"));
    match app.or_else(|| written.iter().find(listed)) {
        Some(path) => Follow::Open(path.clone()),
        None => Follow::Stay,
    }
}

/// The viewport modes of the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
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
/// The narrowest and widest custom width, as design_preview accepts.
pub const MIN_WIDTH: f32 = 200.0;
pub const MAX_WIDTH: f32 = 4096.0;

/// One render's width: a number of CSS pixels, or the stage's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    Px(f32),
    Fill,
}

/// The renders `mode` shows; `custom` is the custom width field's text.
pub fn widths(mode: Mode, custom: &str) -> Vec<Width> {
    match mode {
        Mode::Both => vec![Width::Px(PHONE_WIDTH), Width::Px(DESKTOP_WIDTH)],
        Mode::Phone => vec![Width::Px(PHONE_WIDTH)],
        Mode::Desktop => vec![Width::Px(DESKTOP_WIDTH)],
        Mode::Fit => vec![Width::Fill],
        Mode::Custom => vec![Width::Px(custom_width(custom))],
    }
}

/// The custom width field's value, clamped; the desktop width while the
/// field holds no number.
pub fn custom_width(text: &str) -> f32 {
    text.trim().parse::<f32>().ok().filter(|w| w.is_finite()).map_or(DESKTOP_WIDTH, |w| w.clamp(MIN_WIDTH, MAX_WIDTH))
}

/// The kind the server gives a design file that no longer parses.
pub const UNREADABLE: &str = "unreadable";

/// What to open when the open file goes away: the first app, else the first
/// design that parses.
pub fn replacement(models: &[Entry]) -> Option<String> {
    let readable = || models.iter().filter(|m| m.kind != UNREADABLE);
    readable().find(|m| m.kind == "app").or_else(|| readable().next()).map(|m| m.path.clone())
}

/// A sidebar row's text: the path without the conventional `design/`
/// folder, marked when the file doesn't parse.
pub fn row_label(entry: &Entry) -> String {
    let name = entry.path.strip_prefix("design/").unwrap_or(&entry.path);
    if entry.kind == UNREADABLE {
        format!("{name} · can't read")
    } else {
        name.to_owned()
    }
}

/// The sidebar label of `path` as the latest list has it. The rows are keyed
/// by path, so an existing row is not rebuilt when its file's kind changes
/// (a save that breaks it, the next that fixes it); each row reads its label
/// from the list instead of from the entry it was mounted with.
pub fn label_in(models: &[Entry], path: &str) -> String {
    match models.iter().find(|m| m.path == path) {
        Some(entry) => row_label(entry),
        None => row_label(&Entry { path: path.to_owned(), kind: String::new() }),
    }
}

/// A render's caption: its name and width, and its scale when shrunk.
pub fn caption(name: &str, width: f32, scale: f32) -> String {
    if scale < 0.995 {
        format!("{name} · {width} · {}%", (scale * 100.0).round())
    } else {
        format!("{name} · {width}")
    }
}

/// How much side-by-side renders shrink to share `room` CSS pixels with
/// `gap` between them; never above 1.
pub fn scale(widths: &[Width], room: f32, gap: f32) -> f32 {
    let total: f32 = widths.iter().map(|w| if let Width::Px(px) = w { *px } else { 0.0 }).sum();
    let room = room - gap * widths.len().saturating_sub(1) as f32;
    if total <= 0.0 || room <= 0.0 {
        return 1.0;
    }
    (room / total).min(1.0)
}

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

/// `text` safe inside a URL query value.
pub fn query_escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: &str) -> Entry {
        Entry { path: path.into(), kind: kind.into() }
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
            DesignEvent::parse("revision", r#"{"revision":3,"path":"a.json","source":"{}"}"#),
            Some(DesignEvent::Revision { revision: 3, source: "{}".into() })
        );
        assert_eq!(
            DesignEvent::parse("problem", r#"{"revision":4,"error":"bad"}"#),
            Some(DesignEvent::Problem { revision: 4, error: "bad".into() })
        );
        assert_eq!(DesignEvent::parse("other", r#"{"revision":1}"#), None);
        assert_eq!(DesignEvent::parse("revision", "not json"), None);
    }

    #[test]
    fn routes_come_from_an_app_upload_only() {
        let found = routes(&app_source());
        assert_eq!(found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["home", "setup"]);
        assert!(routes(r#"{"kind":"screen"}"#).is_empty());
    }

    #[test]
    fn follow_stays_shows_a_route_or_opens_the_written_file() {
        let models = [entry("design/shop.app.json", "app"), entry("design/home.screen.json", "screen"), entry("design/other.screen.json", "screen")];
        let app = routes(&app_source());
        let written = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(follow(Some("design/other.screen.json"), &[], &written(&["design/other.screen.json"]), &models), Follow::Stay);
        assert_eq!(follow(Some("design/shop.app.json"), &app, &written(&["design/setup.screen.json"]), &models), Follow::Route("setup".into()));
        assert_eq!(follow(Some("design/home.screen.json"), &[], &written(&["design/other.screen.json"]), &models), Follow::Open("design/other.screen.json".into()));
        // An app and its screens written together open the app.
        assert_eq!(
            follow(None, &[], &written(&["design/home.screen.json", "design/shop.app.json"]), &models),
            Follow::Open("design/shop.app.json".into())
        );
        // A JSON file that isn't a design is not followed.
        assert_eq!(follow(None, &[], &written(&["package.json"]), &models), Follow::Stay);
    }

    #[test]
    fn a_deleted_file_falls_back_to_an_app_then_a_readable_design() {
        let models = [entry("design/a.screen.json", "screen"), entry("design/b.app.json", "app"), entry("design/c.json", UNREADABLE)];
        assert_eq!(replacement(&models).as_deref(), Some("design/b.app.json"));
        assert_eq!(replacement(&models[..1]).as_deref(), Some("design/a.screen.json"));
        assert_eq!(replacement(&models[2..]), None);
        assert_eq!(row_label(&models[0]), "a.screen.json");
        assert_eq!(row_label(&models[2]), "c.json · can't read");
        // A row follows its file's kind as the list changes.
        assert_eq!(label_in(&models, "design/c.json"), "c.json · can't read");
        assert_eq!(label_in(&[entry("design/c.json", "screen")], "design/c.json"), "c.json");
        assert_eq!(label_in(&[], "design/gone.json"), "gone.json");
        assert_eq!(caption("Phone", 390.0, 1.0), "Phone · 390");
        assert_eq!(caption("Desktop", 1280.0, 0.42), "Desktop · 1280 · 42%");
    }

    #[test]
    fn widths_per_mode_and_side_by_side_scale() {
        assert_eq!(widths(Mode::Both, ""), [Width::Px(PHONE_WIDTH), Width::Px(DESKTOP_WIDTH)]);
        assert_eq!(widths(Mode::Fit, ""), [Width::Fill]);
        assert_eq!(widths(Mode::Custom, "768"), [Width::Px(768.0)]);
        assert_eq!(custom_width("12"), MIN_WIDTH);
        assert_eq!(custom_width("abc"), DESKTOP_WIDTH);
        assert_eq!(scale(&widths(Mode::Both, ""), 4000.0, 24.0), 1.0);
        let s = scale(&widths(Mode::Both, ""), 1000.0, 24.0);
        assert!((s * (PHONE_WIDTH + DESKTOP_WIDTH) + 24.0 - 1000.0).abs() < 0.01, "{s}");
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
}
