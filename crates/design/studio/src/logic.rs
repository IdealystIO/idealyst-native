//! What the studio decides, apart from the browser: the server's events
//! read into values, which file to follow after a write, an app's routes,
//! the frame widths of each viewport mode and the request a frame reads,
//! and the project's images: the server's list, what the panel shows of
//! each, and how an upload's answer reads. For a format-3 design also the
//! controls around the renders ([`Design3`]): the mode switch's frames
//! ([`Look`], [`frames`]), the theme picker's themes, the props harness's
//! controls and the `updates` pairing ([`paired`]), and the event log's
//! lines ([`Emitted`]).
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

/// The reference the panel copies for an agent, in the shape of the
/// studio's node references (`file › node (component)`): the image's place
/// and what it is, then the value to set. An agent reading it knows the
/// path, the size and that it goes in a `src`.
pub fn reference(asset: &Asset) -> String {
    let what = match pixel_size(asset) {
        Some(size) => format!("{size} {}", asset.format),
        None => asset.format.clone(),
    };
    format!("assets › {} ({what}, {}) · set an Image or image src to {{\"text\": \"{}\"}}", asset_name(asset), byte_size(asset.bytes), asset.path)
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
    /// Anything else, with the server's reason.
    Failed(String),
}

impl Uploaded {
    pub fn read(status: u16, body: &str) -> Uploaded {
        let error = || {
            serde_json::from_str::<Json>(body).ok().and_then(|v| v["error"].as_str().map(str::to_owned)).unwrap_or_else(|| match status {
                0 => "the preview server isn't answering".to_owned(),
                _ => format!("HTTP {status}"),
            })
        };
        match status {
            200 => serde_json::from_str(body).map_or_else(|e| Uploaded::Failed(format!("unreadable answer: {e}")), Uploaded::Stored),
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
    /// The opened component's props, for the harness; empty for a screen
    /// or an app (they have none, §5.1).
    pub props: Vec<HarnessProp>,
    /// The themes the theme picker offers, and the one a fresh frame
    /// starts in.
    pub themes: Vec<String>,
    pub theme: Option<String>,
    /// Whether the starting theme has a light and a dark mode, so the
    /// mode switch is worth showing.
    pub light_and_dark: bool,
}

impl Design3 {
    /// Read `source`, or `None` when it isn't a format-3 upload.
    pub fn read(source: &str) -> Option<Design3> {
        let v: Json = serde_json::from_str(source).ok()?;
        if v["format"].as_u64() != Some(3) {
            return None;
        }
        let themes: Vec<String> = v["offered"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_owned)).collect();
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
        let started = theme.as_deref().map(chain).unwrap_or_default();
        let schemes: Vec<&str> = started
            .iter()
            .flat_map(|t| t["modes"].as_object().into_iter().flatten().filter_map(|(_, m)| m["scheme"].as_str()))
            .collect();
        let light_and_dark = schemes.contains(&"light") && schemes.contains(&"dark");
        let kind = v["kind"].as_str().unwrap_or_default().to_owned();
        let root = v["definitions"][v["root"].as_str().unwrap_or_default()].clone();
        // A tone prop offers the members its group has in the starting
        // theme and the themes it extends.
        let members = |group: &str| -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for t in started.iter().rev() {
                for key in t["tones"][group]["members"].as_object().into_iter().flatten().map(|(k, _)| k) {
                    if !out.contains(key) {
                        out.push(key.clone());
                    }
                }
            }
            out
        };
        let props = if kind == "component" {
            root["props"].as_array().into_iter().flatten().filter_map(|p| HarnessProp::read(p, &members)).collect()
        } else {
            Vec::new()
        };
        Some(Design3 { kind, props, themes, theme, light_and_dark })
    }

    /// The prop event `event` reports a new value for (its `updates`).
    pub fn updates(&self, event: &str) -> Option<&str> {
        self.props.iter().find(|p| p.name == event).and_then(|p| p.updates.as_deref())
    }
}

/// One prop of the opened component, as the harness shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessProp {
    pub name: String,
    pub control: Control,
    /// The default as a model literal (`{"text": "Remove"}`), or `None`
    /// (required, optional or an event).
    pub default: Option<Json>,
    pub optional: bool,
    /// On an event: the prop it reports a new value for (§5.2, D-15).
    pub updates: Option<String>,
    pub doc: String,
}

/// How the harness sets a prop.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Text,
    Bool,
    Number,
    /// One of these keys (a `choice`, or a `tone` group's members).
    Choice(Vec<String>),
    Tone(Vec<String>),
    /// A catalog icon name (`lucide::x`).
    Icon,
    /// An image path or URL.
    Image,
    /// An event: its calls show in the event log.
    Event,
    /// Not set from the harness (lists, records, slots, tokens): the
    /// default stands.
    Fixed,
}

impl HarnessProp {
    fn read(p: &Json, members: &dyn Fn(&str) -> Vec<String>) -> Option<HarnessProp> {
        let ty = &p["type"];
        let control = match ty.as_str() {
            Some("text") => Control::Text,
            Some("bool") => Control::Bool,
            Some("number") => Control::Number,
            Some("icon") => Control::Icon,
            Some("image") => Control::Image,
            Some(_) => Control::Fixed,
            None if ty.get("choice").is_some() => {
                Control::Choice(ty["choice"].as_array()?.iter().filter_map(|k| k.as_str().map(str::to_owned)).collect())
            }
            None if ty.get("tone").is_some() => Control::Tone(members(ty["tone"].as_str()?)),
            None if ty.get("event").is_some() => Control::Event,
            None => Control::Fixed,
        };
        Some(HarnessProp {
            name: p["name"].as_str()?.to_owned(),
            control,
            default: p.get("default").cloned(),
            optional: p["optional"].as_bool().unwrap_or(false),
            updates: p["updates"].as_str().map(str::to_owned),
            doc: p["doc"].as_str().unwrap_or_default().to_owned(),
        })
    }

    /// The literal the harness's text for this prop sets (a number field's
    /// text, a choice key), or `None` when it doesn't read as one: the
    /// prop then goes back to its default.
    pub fn literal(&self, text: &str) -> Option<Json> {
        match &self.control {
            Control::Text => Some(json!({"text": text})),
            Control::Bool => Some(json!({"bool": text == "true"})),
            Control::Number => text.trim().parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| json!({"number": n})),
            Control::Choice(keys) => keys.iter().any(|k| k == text).then(|| json!({"choice": text})),
            Control::Tone(keys) => keys.iter().any(|k| k == text).then(|| json!({"tone": text})),
            Control::Icon => Some(text.trim()).filter(|t| !t.is_empty()).map(|t| json!({"icon": t})),
            Control::Image => Some(text.trim()).filter(|t| !t.is_empty()).map(|t| json!({"image": t})),
            Control::Event | Control::Fixed => None,
        }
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

/// A frame's root `emit`, as the page hears it (`{"event", "args"}`).
#[derive(Clone, Debug, PartialEq)]
pub struct Emitted {
    pub event: String,
    pub args: Vec<Json>,
}

impl Emitted {
    pub fn parse(data: &str) -> Option<Emitted> {
        let v: Json = serde_json::from_str(data).ok()?;
        Some(Emitted { event: v["event"].as_str()?.to_owned(), args: v["args"].as_array().cloned().unwrap_or_default() })
    }

    /// The event log's line: `on_change("usage")`, and the prop it
    /// updated (`→ active`).
    pub fn line(&self, updated: Option<&str>) -> String {
        let args = self.args.iter().map(literal_shown).collect::<Vec<_>>().join(", ");
        match updated {
            Some(prop) => format!("{}({args}) → {prop}", self.event),
            None => format!("{}({args})", self.event),
        }
    }
}

/// The `updates` pairing (§5.2, D-15): after `emitted`, the harness's
/// values with the reported prop set to the event's first argument.
/// `None` when the event updates no prop (or reports no value).
pub fn paired(design: &Design3, values: &std::collections::BTreeMap<String, Json>, emitted: &Emitted) -> Option<(String, std::collections::BTreeMap<String, Json>)> {
    let prop = design.updates(&emitted.event)?;
    let value = emitted.args.first().filter(|a| !a.is_null())?;
    let mut next = values.clone();
    next.insert(prop.to_owned(), value.clone());
    Some((prop.to_owned(), next))
}

/// The most lines the event log keeps: the newest, enough to follow a
/// session of clicking without the sidebar growing without end.
pub const EVENT_LOG_LINES: usize = 100;

/// The log with `line` added first, trimmed to [`EVENT_LOG_LINES`].
pub fn logged<T: Clone>(log: &[T], line: T) -> Vec<T> {
    std::iter::once(line).chain(log.iter().take(EVENT_LOG_LINES - 1).cloned()).collect()
}

/// The footer's mode switch (§4.2 Preview): which of the theme's modes
/// the renders show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Light,
    Dark,
    /// Light and dark side by side: every width twice.
    Both,
    /// Whatever the OS prefers, followed live.
    System,
}

impl Look {
    pub const ALL: [Look; 4] = [Look::Light, Look::Dark, Look::Both, Look::System];

    pub fn id(self) -> &'static str {
        match self {
            Look::Light => "light",
            Look::Dark => "dark",
            Look::Both => "both",
            Look::System => "system",
        }
    }

    pub fn from_id(id: &str) -> Look {
        Look::ALL.into_iter().find(|l| l.id() == id).unwrap_or(Look::System)
    }

    /// The modes of the frames at one width: one, or light then dark.
    pub fn modes(self) -> Vec<&'static str> {
        match self {
            Look::Both => vec![Look::Light.id(), Look::Dark.id()],
            other => vec![other.id()],
        }
    }
}

/// The renders to mount: each width of the view mode, once per mode of the
/// look (twice for **Both**), as (width, the frame's mode). A format-2
/// design has no modes: one frame per width, `None`.
pub fn frames(widths: &[Width], look: Option<Look>) -> Vec<(Width, Option<&'static str>)> {
    match look {
        None => widths.iter().map(|w| (*w, None)).collect(),
        Some(look) => widths.iter().flat_map(|w| look.modes().into_iter().map(move |m| (*w, Some(m)))).collect(),
    }
}

/// The renderer's address for a frame drawn in `mode` (`?mode=dark`): the
/// one thing frames of one request differ in.
pub fn render_url(mode: Option<&str>) -> String {
    match mode {
        Some(mode) => format!("/render.html?mode={}", query_escape(mode)),
        None => "/render.html".to_owned(),
    }
}

/// The request a format-3 frame reads at load: the upload, the route, the
/// theme picked and the harness's props. The mode comes from the frame's
/// own address ([`render_url`]).
pub fn request3(source: &str, route: Option<&str>, theme: Option<&str>, props: &std::collections::BTreeMap<String, Json>) -> String {
    json!({"source": source, "route": route, "theme": theme, "props": props}).to_string()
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
        // A format-3 component that runs under an app draws itself, with no route.
        let mut component: Json = serde_json::from_str(&app_source()).unwrap();
        component["format"] = json!(3);
        component["kind"] = json!("component");
        assert!(routes(&component.to_string()).is_empty());
        component["kind"] = json!("app");
        assert_eq!(routes(&component.to_string()).len(), 2);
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

    fn asset(path: &str, size: Option<(u32, u32)>, bytes: u64) -> Asset {
        Asset { path: path.into(), width: size.map(|s| s.0), height: size.map(|s| s.1), bytes, format: "jpg".into() }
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
        assert_eq!(reference(&list[0]), r#"assets › hero.jpg (1600×900 jpg, 245 KB) · set an Image or image src to {"text": "/assets/hero.jpg"}"#);
        assert_eq!(upload_url("My Photo.png"), "/assets?name=My%20Photo.png");
    }

    #[test]
    fn upload_answers_and_the_page_token() {
        let stored = r#"{"path":"/assets/a.png","width":1,"height":1,"bytes":68,"format":"png"}"#;
        assert!(matches!(Uploaded::read(200, stored), Uploaded::Stored(a) if a.path == "/assets/a.png"));
        assert_eq!(Uploaded::read(403, r#"{"error":"missing or stale upload token"}"#), Uploaded::StaleToken);
        assert_eq!(Uploaded::read(415, r#"{"error":"not an image"}"#), Uploaded::NotImage);
        assert_eq!(Uploaded::read(413, ""), Uploaded::TooLarge);
        assert_eq!(Uploaded::read(400, r#"{"error":"no usable file name"}"#), Uploaded::Failed("no usable file name".into()));
        assert_eq!(Uploaded::read(500, ""), Uploaded::Failed("HTTP 500".into()));
        assert_eq!(Uploaded::read(0, ""), Uploaded::Failed("the preview server isn't answering".into()));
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
        ]);
        let d = Design3::read(&upload3("component", props.clone())).unwrap();
        assert_eq!(d.themes, ["brand"]);
        assert!(d.light_and_dark, "dark from brand, light from the base it extends");
        let controls: Vec<&Control> = d.props.iter().map(|p| &p.control).collect();
        assert_eq!(
            controls,
            [
                &Control::Text,
                &Control::Choice(vec!["sm".into(), "md".into()]),
                &Control::Tone(vec!["primary".into(), "brand".into()]),
                &Control::Bool,
                &Control::Event,
                &Control::Fixed
            ]
        );
        assert_eq!(d.updates("on_change"), Some("checked"));
        assert!(Design3::read(&upload3("screen", props)).unwrap().props.is_empty(), "a screen has no harness");
        assert_eq!(Design3::read(r#"{"format":2}"#), None);
    }

    #[test]
    fn harness_text_reads_as_the_props_literal() {
        let prop = |control| HarnessProp { name: "p".into(), control, default: None, optional: false, updates: None, doc: String::new() };
        assert_eq!(prop(Control::Number).literal("12.5"), Some(json!({"number": 12.5})));
        assert_eq!(prop(Control::Number).literal("twelve"), None);
        assert_eq!(prop(Control::Choice(vec!["sm".into()])).literal("sm"), Some(json!({"choice": "sm"})));
        assert_eq!(prop(Control::Choice(vec!["sm".into()])).literal("xl"), None);
        assert_eq!(prop(Control::Bool).literal("true"), Some(json!({"bool": true})));
        assert_eq!(prop(Control::Image).literal(" /assets/a.png "), Some(json!({"image": "/assets/a.png"})));
        assert_eq!(literal_text(&json!({"number": 12})), "12");
        assert_eq!(literal_text(&json!({"choice": "md"})), "md");
    }

    /// The `updates` pairing: an event that reports a prop sets it in the
    /// harness; one that doesn't leaves the values alone. Each call is a
    /// log line, newest first.
    #[test]
    fn an_emit_updates_its_paired_prop_and_is_logged() {
        let props = json!([
            {"name": "checked", "type": "bool", "default": {"bool": false}},
            {"name": "on_change", "type": {"event": ["bool"]}, "updates": "checked"},
            {"name": "on_remove", "type": {"event": []}},
        ]);
        let d = Design3::read(&upload3("component", props)).unwrap();
        let values = std::collections::BTreeMap::new();
        let change = Emitted::parse(r#"{"event":"on_change","args":[{"bool":true}]}"#).unwrap();
        let (prop, next) = paired(&d, &values, &change).unwrap();
        assert_eq!(prop, "checked");
        assert_eq!(next["checked"], json!({"bool": true}));
        assert_eq!(change.line(Some(&prop)), "on_change(true) → checked");
        let remove = Emitted::parse(r#"{"event":"on_remove","args":[]}"#).unwrap();
        assert_eq!(paired(&d, &values, &remove), None);
        assert_eq!(remove.line(None), "on_remove()");
        let tab = Emitted { event: "on_change".into(), args: vec![json!({"text": "usage"}), json!({"list": [{"number": 1}]})] };
        assert_eq!(tab.line(None), r#"on_change("usage", [1])"#);
        let log = logged(&["older".to_string()], "newer".to_string());
        assert_eq!(log, ["newer", "older"]);
        let full: Vec<String> = (0..EVENT_LOG_LINES).map(|i| i.to_string()).collect();
        assert_eq!(logged(&full, "x".to_string()).len(), EVENT_LOG_LINES);
    }

    #[test]
    fn both_doubles_the_frames_and_each_frame_names_its_mode() {
        let widths = widths(Mode::Both, "");
        assert_eq!(frames(&widths, None).len(), 2);
        let both = frames(&widths, Some(Look::Both));
        assert_eq!(
            both,
            [
                (Width::Px(PHONE_WIDTH), Some("light")),
                (Width::Px(PHONE_WIDTH), Some("dark")),
                (Width::Px(DESKTOP_WIDTH), Some("light")),
                (Width::Px(DESKTOP_WIDTH), Some("dark"))
            ]
        );
        assert_eq!(frames(&[Width::Fill], Some(Look::Dark)), [(Width::Fill, Some("dark"))]);
        assert_eq!(render_url(Some("dark")), "/render.html?mode=dark");
        assert_eq!(render_url(None), "/render.html");
        assert_eq!(Look::from_id("nope"), Look::System);
        let props = std::collections::BTreeMap::from([("checked".to_string(), json!({"bool": true}))]);
        assert_eq!(
            serde_json::from_str::<Json>(&request3("{}", None, Some("brand"), &props)).unwrap(),
            json!({"source": "{}", "route": null, "theme": "brand", "props": {"checked": {"bool": true}}})
        );
    }
}
