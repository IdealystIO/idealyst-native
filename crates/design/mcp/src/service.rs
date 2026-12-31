//! The tools (`docs/proposals/design-mcp.md` §3), on format 3
//! (docs/specs/3868-design-primitives.md): `design_new`, `design_get`,
//! `design_edit`, `design_check` and `vocabulary` read and write format-3
//! token sets, themes, definitions and apps (`design_mcp::format3`).
//! `design_generate` writes their Rust (`format3::generate`, through
//! `design_codegen::v3`). `design_preview` draws a format-3 file with the
//! interpreter: in headless Chromium through the renderer's format-3 path,
//! or natively through the project host's render op (`--project-host`),
//! from the same upload the live preview draws (`live::source3`). The
//! components a design places are read from the project's source, with no
//! build (`design_mcp::rust`). Every
//! tool refuses a format-2 file by name (D-5: no migration).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use design_model::stock;
use crate::browser::{self,Browser};
use design_model::v3::{self, AppOp, DefKind, NodeKind, ThemeOp, TokenSetOp};
use design_model::{snake_case, Vocabulary};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::*;
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler};
use serde::Deserialize;
use serde_json::{json, Value as Json};

use design_mcp::format3::{self, Catalogued, File, PROJECT_PREFIX};
use design_mcp::rust::{self, Opened};
use design_mcp::{host::Host, project};
use design_source::{Reader, Snapshot};

#[derive(Clone)]
pub struct DesignService {
    tool_router: ToolRouter<DesignService>,
    dir: PathBuf,
    project_host: bool,
    browser: Arc<Mutex<Option<Browser>>>,
    host: Arc<OnceLock<anyhow::Result<Mutex<Host>>>>,
    vocab: Arc<Mutex<Option<Vocabulary>>>,
    /// What the preview host said of its last build, until a preview's
    /// result has it: any tool's request may be the one that builds.
    host_note: Arc<Mutex<Option<String>>>,
    /// Reads the project's components, and its dependencies', from source.
    reader: Arc<OnceLock<Reader>>,
    /// This project's live preview (`live.rs`): started or found by the
    /// first result that writes or shows a model.
    preview: Arc<Mutex<Preview>>,
    /// Start the preview automatically (off: `--no-preview`,
    /// `DESIGN_MCP_PREVIEW=off`).
    auto_preview: bool,
    /// Shows the person the preview page when this session starts the
    /// server. `None` (the default, and every test that doesn't record the
    /// calls) opens nothing: `main` sets it unless `--no-open` or
    /// `DESIGN_MCP_OPEN=off`.
    opener: Option<Opener>,
    /// The page assets and port an automatic preview is started with, so a
    /// test needs no installed release and stays off the default port.
    #[cfg(test)]
    preview_at: Option<(PathBuf, u16)>,
    /// Each model file's content as this session last read or wrote it, to
    /// tell an agent that someone else changed it since.
    seen: Arc<Mutex<std::collections::HashMap<PathBuf, u64>>>,
}

/// Opens a page for the person ([`crate::browser::open_page`] outside tests).
pub type Opener = Arc<dyn Fn(&str) -> std::io::Result<()> + Send + Sync>;

/// Where this session's preview stands.
#[derive(Default)]
struct Preview {
    /// The server, when this session runs it.
    owned: Option<crate::live::Live>,
    /// The studio's address, this session's server or another's.
    base: Option<String>,
    /// Why it couldn't start, said once.
    failed: Option<String>,
    /// The page has been opened (or the one attempt failed): a restarted
    /// server doesn't open another tab.
    opened: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct GuideRequest {
    /// skill, recipe, rule or search.
    pub kind: String,
    /// Exact slug. Omit to list.
    pub name: Option<String>,
    /// Required for search.
    pub query: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct VocabularyRequest {
    /// `primitive` (default), `style`, `type`, `token`, `theme`, `component`,
    /// `declarative` or `icon`; `skill`, `recipe` and `rule` read the Rust design advice.
    pub kind: Option<String>,
    /// One entry in full (`pressable`, `padding_top`, `FlexDirection`,
    /// `app::Badge`, `idea_ui::Divider`).
    pub name: Option<String>,
    /// Only entries whose name contains this.
    pub filter: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct NewRequest {
    /// `screen` (default), `component`, `app`, `tokens` or `theme`.
    pub kind: Option<String>,
    /// PascalCase for a screen, component, app or token set (`SettingsScreen`);
    /// a theme's name is what `extends` and an app's `default_theme` use (`brand`).
    pub name: String,
    /// An existing format-3 file of the same kind to copy under the new name.
    pub from: Option<String>,
    /// For an app, swap (default) or stack.
    pub navigator: Option<String>,
    /// App destinations in order, root first: each {id, path, label, screen}
    /// with screen a project-relative screen definition file.
    pub routes: Option<Vec<Json>>,
    /// Where to write it; default `design/<snake name>.<kind>.json`,
    /// `design/tokens.json` or `design/themes/<snake name>.theme.json`.
    pub path: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct GetRequest {
    /// The design file, relative to the project.
    pub path: String,
    /// One node's subtree (definitions).
    pub node: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct EditRequest {
    pub path: String,
    /// Applied in order, all or none; the file's kind picks the op set (see
    /// the tool description). An op that doesn't parse is answered with a
    /// whole example of that kind's ops.
    #[schemars(with = "Vec<serde_json::Value>")]
    pub ops: Json,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PathRequest {
    pub path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PreviewRequest {
    pub path: String,
    /// App route id or path (default first).
    pub route: Option<String>,
    /// Widths to render (default phone 390 and desktop 1280).
    pub widths: Option<Vec<f32>>,
    /// The mode: `light`, `dark` or `system` (default: the theme's own).
    pub theme: Option<String>,
    /// The opened component's props, as model literals
    /// (`{"checked": {"bool": true}}`).
    #[schemars(with = "Option<serde_json::Value>")]
    pub state: Option<Json>,
    /// Attach a PNG per width (default true).
    pub image: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct AssetRequest {
    /// `list`: the project's images under `assets/`.
    pub op: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct GenerateRequest {
    pub path: String,
    /// Write the module (and the slot stub, if there is none) into the
    /// crate. Default false: return the code only.
    pub write: Option<bool>,
    /// Run `cargo check` on the crate after writing.
    pub check: Option<bool>,
}

fn content_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// What `design_edit` says when the file changed under this session.
const CHANGED_ON_DISK: &str = "Note: the file changed on disk since this session last read or wrote it (another agent or an editor); the ops were applied to the newer file. Re-read it with design_get before more edits.\n";

/// The array-shape example every `design_edit` shape error carries.
const OPS_EXAMPLE: &str = r#""ops":[{"op":"remove","id":"s1"}]"#;

/// A whole example of each file kind's ops, for an op that doesn't parse.
fn op_example(kind: &str) -> &'static str {
    match kind {
        "tokens" => r#"{"op":"set_token","group":"color","token":"accent","kind":"color"}; also remove_token {group, token}, set_name {name}"#,
        "theme" => r##"{"op":"set_token","mode":"dark","token":"color-accent","value":{"color":"#7B93FF"}}; also unset_token, set_mode {mode, scheme}, remove_mode, set_tone_group {group, tokens}, remove_tone_group, set_tone {mode?, group, member, token, value}, unset_tone, remove_tone_member, set_derive {key, formula}, unset_derive, set_field {field: name|extends|default_mode, value?}"##,
        "app" => r#"{"op":"set_route","route":{"id":"home","path":"/","label":"Home","screen":"design/home.screen.json"}}; also remove_route {id}, move_route {id, index}, add_theme {path: a theme file or a Rust theme like app::acme}, remove_theme {path}, set_field {field: name|navigator|tokens|default_theme, value?}"#,
        _ => r#"{"op":"insert","parent":"body","node":{"id":"title","c":"text","props":{"content":{"text":"Hello"}}}}; also remove {id}, move {id, parent?, list?, index?}, wrap {ids, node}, set {id, prop, value}, unset {id, prop}, rename {id, to}, set_field {field: name|doc|uses, value}, set_prop_decl {decl}, remove_prop_decl {name}, set_sheet {name, sheet}, remove_sheet {name}, set_restyle {id, slot, restyle}"#,
    }
}

/// Parse each op of a batch as `T`, naming the first that doesn't parse.
fn parse_ops<T: serde::de::DeserializeOwned>(batch: Vec<Json>, kind: &str) -> Result<Vec<T>, String> {
    batch
        .into_iter()
        .enumerate()
        .map(|(i, raw)| serde_json::from_value(raw).map_err(|e| format!("op {i}: {e}. Example {kind} op: {}", op_example(kind))))
        .collect()
}

/// Whether a definition uses something only the catalog knows: a native
/// node, a component path that isn't this project's, a registered action, or
/// a function called by its path.
fn uses_catalogued(def: &v3::Definition) -> bool {
    !def.uses.is_empty()
        || calls_function(def)
        || def.nodes().iter().any(|n| match n.kind() {
            Some(NodeKind::Native(_)) => true,
            Some(NodeKind::Component(path)) => !path.starts_with(PROJECT_PREFIX),
            _ => false,
        })
}

/// Whether a handler calls a registered action, or a function outside the
/// definition's own functions file.
fn calls_function(def: &v3::Definition) -> bool {
    def.nodes().iter().flat_map(|n| n.props.values()).filter_map(|v| v3::Action::parse_list(v).ok()).flatten().any(|a| match a {
        v3::Action::Registered { .. } => true,
        v3::Action::Call { path, .. } => path.contains("::"),
        _ => false,
    })
}

fn ok(text: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::success(vec![Content::text(text.into())]))
}

fn fail(text: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![Content::text(text.into())]))
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail(format!("{e:#}")),
        }
    };
}

impl DesignService {
    pub fn new(dir: PathBuf, project_host: bool) -> Self {
        let mut tool_router = Self::tool_router();
        for route in tool_router.map.values_mut() {
            mcp_server::schema_minify::minify(Arc::make_mut(&mut route.attr.input_schema));
        }
        DesignService {
            tool_router,
            dir,
            project_host,
            browser: Arc::default(),
            host: Arc::new(OnceLock::new()),
            vocab: Arc::new(Mutex::new(None)),
            host_note: Arc::default(),
            reader: Arc::default(),
            preview: Arc::default(),
            auto_preview: false,
            opener: None,
            #[cfg(test)]
            preview_at: None,
            seen: Arc::default(),
        }
    }

    /// Start (or find) the project's live preview with the first result
    /// that writes or shows a model.
    pub fn with_auto_preview(mut self, on: bool) -> Self {
        self.auto_preview = on;
        self
    }

    /// Open the preview page with `opener` when this session starts the
    /// project's server.
    pub fn with_opener(mut self, opener: Opener) -> Self {
        self.opener = Some(opener);
        self
    }

    /// The line a result that writes or shows `path` ends with: where the
    /// live preview shows it. The project's server is started, or found
    /// running for this project, on the first call; a session whose server
    /// went away (its owner exited) starts its own on the same port.
    ///
    /// The first time this session *starts* a server it also opens the page
    /// (a server found running was opened by whoever started it). A browser
    /// that can't be launched adds a line to the result and nothing else.
    fn preview_line(&self, path: &str) -> String {
        if !self.auto_preview {
            return String::new();
        }
        let mut preview = self.preview.lock().unwrap();
        let stock = self.stock();
        let alive = preview.owned.is_some()
            || preview.base.as_deref().is_some_and(|base| stock.stock_root().is_ok_and(|root| crate::live::serves(base, &root)));
        let mut started_here = false;
        if !alive {
            #[cfg(not(test))]
            let started = crate::live::Live::assets().and_then(|assets| crate::live::ensure(&stock, assets, None));
            #[cfg(test)]
            let started = match &self.preview_at {
                Some((assets, port)) => crate::live::ensure(&stock, assets.clone(), Some(*port)),
                None => crate::live::Live::assets().and_then(|assets| crate::live::ensure(&stock, assets, None)),
            };
            match started {
                Ok((base, owned)) => {
                    started_here = owned.is_some();
                    preview.base = Some(base);
                    preview.owned = owned;
                }
                Err(error) => {
                    if preview.failed.is_some() {
                        return String::new();
                    }
                    let note = format!("\nPreview unavailable: {error:#}");
                    preview.failed = Some(note.clone());
                    return note;
                }
            }
        }
        let url = crate::live::page_url(preview.base.as_deref().unwrap_or_default(), Some(path));
        let mut line = format!("\nPreview: {url}");
        if let Some(opener) = self.opener.as_ref().filter(|_| started_here && !preview.opened) {
            preview.opened = true;
            if let Err(error) = opener(&url) {
                line += &format!("\nCouldn't open it in a browser: {error}");
            }
        }
        line
    }

    /// Note `file`'s content as this session's last view of it.
    fn saw(&self, file: &Path, text: &str) {
        self.seen.lock().unwrap().insert(file.to_owned(), content_hash(text));
    }

    /// Whether `file` holds something other than this session last read
    /// or wrote (another agent, or an editor, changed it since).
    fn changed_since_seen(&self, file: &Path) -> bool {
        let Some(seen) = self.seen.lock().unwrap().get(file).copied() else { return false };
        std::fs::read_to_string(file).map_or(false, |text| content_hash(&text) != seen)
    }

    fn host(&self) -> anyhow::Result<&Mutex<Host>> {
        // A project tool triggers discovery so the handshake and bundled advice
        // are available even when Cargo is unavailable or slow.
        self.host
            .get_or_init(|| project::Project::discover(&self.dir).map(Host::new).map(Mutex::new))
            .as_ref()
            .map_err(|error| anyhow::anyhow!("Project discovery failed: {error:#}"))
    }

    fn root(&self) -> anyhow::Result<PathBuf> {
        if !self.project_host {
            return Ok(self.dir.canonicalize()?);
        }
        Ok(self.host()?.lock().unwrap().project().dir.clone())
    }

    /// Ask the preview host, built from the project's source as it is in
    /// `read`.
    fn host_request(&self, request: Json, read: &Snapshot) -> anyhow::Result<(Json, Option<String>)> {
        self.host()?.lock().unwrap().request(request, &read.compiled.digest)
    }

    /// The compiled catalog, for the project's source as it is now.
    fn vocab(&self) -> anyhow::Result<Vocabulary> {
        let read = self.project_host.then(|| self.source(Reader::read)).flatten();
        self.vocab_for(read.as_deref())
    }

    /// The compiled catalog. Stock assets are immutable for this session. A
    /// native host rebuild, for a source whose compiled text moved,
    /// invalidates the project's.
    fn vocab_for(&self, read: Option<&Snapshot>) -> anyhow::Result<Vocabulary> {
        if !self.project_host {
            let mut cache = self.vocab.lock().unwrap();
            if let Some(v) = cache.as_ref() {
                return Ok(v.clone());
            }
            let path = browser::assets()?.join("vocabulary.json");
            let v = Vocabulary::parse(&std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("install {}: {e}", path.display()))?)
                .map_err(anyhow::Error::msg)?;
            anyhow::ensure!(v.crates.get("idea_ui").map(String::as_str) == Some(stock::KIT), "wrong stock vocabulary, expected {}", stock::KIT);
            *cache = Some(v.clone());
            return Ok(v);
        }
        let nothing = Snapshot::default();
        let (json, note) = self.host_request(json!({"op": "vocabulary"}), read.unwrap_or(&nothing))?;
        let mut cache = self.vocab.lock().unwrap();
        let rebuilt = note.is_some();
        if rebuilt {
            *self.host_note.lock().unwrap() = note;
        }
        if rebuilt || cache.is_none() {
            let mut vocab: Vocabulary = serde_json::from_value(json)?;
            {
                let host = self.host()?;
                let host = host.lock().unwrap();
                vocab.surface = host.project().surface.clone();
                vocab.rename_crates(&host.project().app_names());
            }
            *cache = Some(vocab);
        }
        Ok(cache.clone().expect("set"))
    }

    pub(crate) fn file(&self, path: &str) -> anyhow::Result<PathBuf> {
        anyhow::ensure!(!rust::names_rust(path), rust::read_only(path));
        let root = self.root()?;
        let file = root.join(path);
        if !self.project_host {
            anyhow::ensure!(
                path.ends_with(".json") && Path::new(path).components().all(|part| matches!(part, std::path::Component::Normal(_))),
                "expected a relative JSON path under --project"
            );
            let mut parent = file.as_path();
            while !parent.exists() {
                parent = parent.parent().ok_or_else(|| anyhow::anyhow!("missing parent"))?;
            }
            anyhow::ensure!(parent.canonicalize()?.starts_with(&root), "path leaves --project");
            if file.exists() {
                anyhow::ensure!(file.metadata()?.len() <= stock::MAX_BYTES as u64, "design exceeds 4 MiB");
            }
        }
        Ok(file)
    }

    /// The project's directory, as a stock-mode service sees it.
    pub(crate) fn stock_root(&self) -> anyhow::Result<PathBuf> {
        self.root()
    }

    /// A stock-mode service over the same directory: what the live preview
    /// watches with, whatever mode this session runs in.
    pub(crate) fn stock(&self) -> DesignService {
        let mut stock = self.clone();
        if self.project_host {
            stock.project_host = false;
            stock.vocab = Arc::default();
            stock.reader = Arc::default();
        }
        stock
    }

    /// A stock-mode service whose vocabulary is `vocab` instead of the
    /// installed release's (tests run without packaged assets).
    #[cfg(test)]
    pub(crate) fn with_vocab(dir: PathBuf, vocab: Vocabulary) -> Self {
        let service = Self::new(dir, false);
        *service.vocab.lock().unwrap() = Some(vocab);
        service
    }

    /// The project's format-3 design files, read now, with the themes its
    /// Rust has. The stock kit's are read only when a file names one.
    fn design(&self) -> anyhow::Result<format3::Project> {
        let project = format3::Project::load(&self.root()?);
        if !self.is_cargo() && !project.names_rust_theme() {
            return Ok(project);
        }
        Ok(project.with_rust(&self.catalogued().0))
    }

    /// A format-3 design file; a format-2 one is refused by name.
    fn read3(&self, path: &str) -> anyhow::Result<(PathBuf, String, File)> {
        let file = self.file(path)?;
        let text = std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("read {}: {e}", file.display()))?;
        let parsed = format3::parse(&text).map_err(|e| {
            if e == format3::FORMAT_2_RETIRED {
                anyhow::anyhow!("{path} {e}")
            } else {
                anyhow::anyhow!("{path}: {e}")
            }
        })?;
        Ok((file, text, parsed))
    }

    /// The project's source, read by `how`; `None` for a folder that isn't a
    /// Cargo project.
    fn source(&self, how: impl FnOnce(&Reader) -> Arc<Snapshot>) -> Option<Arc<Snapshot>> {
        let root = self.root().ok()?;
        let reader = self.reader.get_or_init(|| Reader::new(&root, format3::manifest().clone()));
        reader.is_cargo().then(|| how(reader))
    }

    /// What the project's source said a moment ago ([`Reader::poll`]), for the
    /// live preview.
    pub(crate) fn polled(&self) -> Option<Arc<Snapshot>> {
        self.source(Reader::poll)
    }

    /// What a definition may use from Rust: the compiled catalog's (the
    /// project's in project-host mode, the stock kit's otherwise) with the
    /// project's own source over it. The note says what is missing.
    fn catalogued(&self) -> (Catalogued, Option<String>) {
        self.catalogue(self.source(Reader::read).as_deref())
    }

    pub(crate) fn catalogue(&self, source: Option<&Snapshot>) -> (Catalogued, Option<String>) {
        let (compiled, missing) = match self.vocab_for(source) {
            Ok(v) => (Catalogued { partial: !self.project_host, ..Catalogued::of(&v) }, None),
            Err(e) => (Catalogued { partial: true, ..Catalogued::default() }, Some(format!("Components and functions written in Rust are unavailable: {e:#}"))),
        };
        let catalogued = match source {
            Some(read) => compiled.with_source(read),
            None => compiled,
        };
        // The source stands in for a catalog that can't be read.
        let mut notes: Vec<String> = missing.filter(|_| catalogued.source.is_empty()).into_iter().collect();
        notes.extend(catalogued.notes.iter().cloned());
        let note = (!notes.is_empty()).then(|| notes.join("\n"));
        (catalogued, note)
    }

    /// The native node catalog of the renderer this service previews with
    /// ([`rust::native_catalog`]); `None` when it can't be read.
    pub(crate) fn native_catalog(&self, catalogued: &Catalogued) -> Option<BTreeMap<String, String>> {
        Some(rust::native_catalog(&self.vocab().ok()?, catalogued))
    }

    /// Whether any of `natives`, as a drawing places them, is one that this
    /// service's preview draws as a box ([`rust::preview_mark`]).
    pub(crate) fn beyond_stock(&self, catalogued: &Catalogued, natives: &[String]) -> bool {
        let catalog = self.native_catalog(catalogued).filter(|_| !natives.is_empty());
        catalog.is_some_and(|catalog| natives.iter().any(|path| rust::preview_mark(&catalog, path) == rust::BOXED))
    }

    /// Whether the project's own source can be read.
    fn is_cargo(&self) -> bool {
        self.root().is_ok_and(|root| root.join("Cargo.toml").exists())
    }

    /// The check of `path` as text, and whether it has errors. With no
    /// project source to read, the catalog is read only when a definition
    /// uses something from it.
    fn report3(&self, project: &format3::Project, path: &str) -> (String, bool) {
        let needs = match project.files.get(path) {
            Some(File::Definition(d)) => uses_catalogued(d),
            Some(File::App(a)) => {
                a.routes.iter().any(|r| matches!(project.files.get(&r.screen), Some(File::Definition(d)) if uses_catalogued(d)))
            }
            _ => false,
        };
        let (catalogued, note) = if needs || self.is_cargo() { self.catalogued() } else { (Catalogued::default(), None) };
        let (mut text, errors) = format3::report(project, path, &catalogued);
        if let Some(note) = note {
            text += &format!("\n{note}");
        }
        (text, errors)
    }

    /// `design_preview`: the upload the live preview
    /// draws (`live::source3`), drawn by the renderer's format-3 path in
    /// headless Chromium at each width. `theme` picks the mode (`light`,
    /// `dark`, `system`); `state` sets the opened component's props, as
    /// model literals. `--project-host` previews send the same upload to
    /// design-host's render op, which draws it with the interpreter's still
    /// mode over SSR.
    fn preview3(&self, req: PreviewRequest) -> Result<CallToolResult, McpError> {
        let mode = match req.theme.as_deref() {
            Some(mode @ ("light" | "dark" | "system")) => Some(mode),
            Some(other) => return fail(format!("theme `{other}`: a format-3 preview takes light, dark or system")),
            None => None,
        };
        let root = tri!(self.root());
        let read = self.source(Reader::read);
        let catalogued = self.catalogue(read.as_deref()).0;
        let source = tri!(crate::live::source3(&root, &req.path, &catalogued).map_err(anyhow::Error::msg));
        let props = req.state.clone().unwrap_or(json!({}));
        let widths = req.widths.clone().unwrap_or_else(|| vec![390., 1280.]);
        let mut content = Vec::new();
        let mut text = String::new();
        if self.project_host {
            let name = std::path::Path::new(&req.path.replace("::", "_")).file_name().map(|n| n.to_string_lossy().split('.').next().unwrap_or_default().to_owned()).unwrap_or_default();
            let preview_dir = tri!(self.host()).lock().unwrap().project().preview_dir();
            let _ = std::fs::create_dir_all(&preview_dir);
            let nothing = Snapshot::default();
            for w in widths {
                let (rendered, note) = tri!(self.host_request(json!({
                    "op": "render", "source": source, "route": req.route, "mode": mode, "props": props,
                    "request": {"width": w, "height": 900.0},
                }), read.as_deref().unwrap_or(&nothing)));
                if let Some(note) = note.or_else(|| self.host_note.lock().unwrap().take()) {
                    text += &format!("{note}\n");
                }
                let showing = match (rendered["showing"]["theme"].as_str(), rendered["showing"]["mode"].as_str()) {
                    (Some(theme), Some(mode)) => format!(" · {theme} · {mode}"),
                    _ => String::new(),
                };
                let outline: Vec<design_model_outline::Entry> = serde_json::from_value(rendered["outline"].clone()).unwrap_or_default();
                text += &format!("== {w}px{showing}\n{}", design_model_outline::text(&outline));
                for n in rendered["notes"].as_array().into_iter().flatten() {
                    text += &format!("note: {}\n", n.as_str().unwrap_or_default());
                }
                if req.image.unwrap_or(true) {
                    let html = preview_dir.join(format!("{}-{w}.html", snake_case(&name)));
                    let png = html.with_extension("png");
                    let _ = std::fs::write(&html, rendered["document"].as_str().unwrap_or_default());
                    match screenshot(&html, &png, w as u32, 900) {
                        Ok(bytes) => {
                            text += &format!("image: {}\n", png.display());
                            content.push(Content::image(base64::engine::general_purpose::STANDARD.encode(bytes), "image/png"));
                        }
                        Err(e) => text += &format!("no image: {e}\n"),
                    }
                }
            }
            text += self.preview_line(&req.path).trim_start();
            content.insert(0, Content::text(text));
            return Ok(CallToolResult::success(content));
        }
        let request = json!({"source": source, "route": req.route, "mode": mode, "props": props});
        let mut browser = self.browser.lock().unwrap();
        if browser.is_none() {
            *browser = Some(tri!(Browser::launch(self.stock_root().ok())));
        }
        for w in widths {
            let (outline, image) = match browser.as_mut().unwrap().render(&request, w as u32, req.image.unwrap_or(true)) {
                Ok(data) => data,
                Err(e) => {
                    *browser = None;
                    return fail(format!("{e:#}"));
                }
            };
            text += &format!("== {w}px\n{outline}\n");
            if let Some(png) = image {
                content.push(Content::image(png, "image/png"));
            }
        }
        text += self.preview_line(&req.path).trim_start();
        content.insert(0, Content::text(text));
        Ok(CallToolResult::success(content))
    }

    /// Write `files` (each new) and note them as seen; nothing is written
    /// when any destination exists or leaves the project.
    fn write_new(&self, files: &[(String, String)]) -> anyhow::Result<()> {
        let mut targets = Vec::new();
        for (path, _) in files {
            let file = self.file(path)?;
            anyhow::ensure!(!file.exists(), "{path} already exists");
            targets.push(file);
        }
        for (file, (_, body)) in targets.iter().zip(files) {
            std::fs::create_dir_all(file.parent().expect("a file in a directory"))?;
            use std::io::Write;
            std::fs::File::create_new(file)?.write_all(body.as_bytes())?;
            self.saw(file, body);
        }
        Ok(())
    }
}

/// The named type a style value is (or holds), for `vocabulary`.
fn shape_name(s: &design_manifest::Shape) -> Option<&str> {
    use design_manifest::Shape;
    match s {
        Shape::Named { name } => Some(name),
        Shape::Tokenized { of } | Shape::Option { of } | Shape::List { of } => shape_name(of),
        _ => None,
    }
}

/// A style value's shape in a few words, for `vocabulary`.
fn shape_summary(s: &design_manifest::Shape) -> String {
    use design_manifest::Shape;
    match s {
        Shape::Unit => "true".into(),
        Shape::Bool => "bool".into(),
        Shape::Number { integer: true } => "whole number".into(),
        Shape::Number { .. } => "number".into(),
        Shape::Text => "text".into(),
        Shape::Color => "colour".into(),
        Shape::Tokenized { of } => format!("{} token or {}", v3::value::token_kind_of(of), shape_summary(of)),
        Shape::Option { of } => shape_summary(of),
        Shape::List { of } => format!("list of {}", shape_summary(of)),
        Shape::Tuple { items } => format!("({})", items.iter().map(shape_summary).collect::<Vec<_>>().join(", ")),
        Shape::Map { value, .. } => format!("map of {}", shape_summary(value)),
        Shape::Named { name } => name.clone(),
    }
}

#[tool_router]
impl DesignService {
    #[tool(description = "Read the Rust design advice: skills, recipe source (whole idea-ui app modules) and the layout kit's named rules. Use kind search with query to find all three. Advice for hand-written Rust apps; a format-3 design's vocabulary comes from the vocabulary tool.")]
    async fn design_guide(&self, Parameters(req): Parameters<GuideRequest>) -> Result<CallToolResult, McpError> {
        ok(tri!(design_mcp::guide::read(&req.kind, req.name.as_deref(), req.query.as_deref())))
    }

    #[tool(description = "What a format-3 design can use, read from the framework and the project. kind primitive (default): the builtin primitives a node's c names; with name, one primitive's props (each with its value kind), events and what isn't data. style: every style property a sheet's rules set, the states and breakpoints; with name, one property's value shape. type: an enum's variants or a struct's fields (name required). token: the project's token set (design/tokens.json) and tone groups, as the {\"token\": name} a value takes. theme: the themes an app starts in or a theme extends, with their modes: the theme files by name, and those written in Rust (#[theme] fns, the project's or any crate's) by path (app::acme, idea_theme::idea), read only here. component: every component a design can place, by namespace: the project's (app::<Name>) and each crate's it depends on (idea_ui::Divider), read from source with no build; a declarative one is placed by its path, one in Rust with \"native\": true, marked draws or box (whether design_preview draws it, or the native node box; the live preview also draws the project's own once the person builds them there); with name, its props and where it is. declarative: every declarative component of the project and of any crate it depends on, directly or not, with its file:line and doc. icon: icon names. skill, recipe, rule: the Rust design advice.")]
    async fn vocabulary(&self, Parameters(req): Parameters<VocabularyRequest>) -> Result<CallToolResult, McpError> {
        let kind = req.kind.as_deref().unwrap_or("primitive");
        if let "recipe" | "skill" | "rule" = kind {
            return ok(tri!(design_mcp::guide::read(kind, req.name.as_deref(), req.filter.as_deref())));
        }
        let m = format3::manifest();
        let filter = req.filter.unwrap_or_default().to_lowercase();
        let keep = |name: &str| name.to_lowercase().contains(&filter);
        match kind {
            "primitive" => {
                if let Some(name) = &req.name {
                    let Some(p) = m.primitive(name) else {
                        let names: Vec<&str> = m.primitives.iter().filter(|p| p.allowed()).map(|p| p.name.as_str()).collect();
                        return fail(format!("no primitive `{name}`: {}", names.join(", ")));
                    };
                    let prop = |p: &design_manifest::Prop| json!({"name": p.name, "value": p.kind, "doc": p.doc.lines().next().unwrap_or("")});
                    let (events, props): (Vec<_>, Vec<_>) = p
                        .props
                        .iter()
                        .filter(|p| p.data.is_yes() && p.kind != design_manifest::PropKind::Accessibility)
                        .partition(|p| matches!(p.kind, design_manifest::PropKind::Event { .. }));
                    let out = json!({
                        "primitive": p.name,
                        "placeable": p.refused.clone().map_or(json!(true), |why| json!(format!("no: {why}"))),
                        "doc": p.doc.lines().take(4).collect::<Vec<_>>().join("\n"),
                        "props": props.into_iter().map(prop).collect::<Vec<_>>(),
                        "events": events.into_iter().map(prop).collect::<Vec<_>>(),
                        "common_props": m.common_props.iter().filter(|p| p.data.is_yes()).map(|p| &p.name).collect::<Vec<_>>(),
                        "not_data": p.props.iter().chain(&m.common_props).filter_map(|p| match &p.data {
                            design_manifest::Data::Yes => None,
                            design_manifest::Data::Generated { message } | design_manifest::Data::No { message, .. } => Some(json!({"name": p.name, "why": message})),
                        }).collect::<Vec<_>>(),
                        "style": "{\"sheet\": name, \"axes\": {axis: expression}} names a sheet of the definition",
                    });
                    return ok(serde_json::to_string_pretty(&out).unwrap());
                }
                let mut lines: Vec<String> = m
                    .primitives
                    .iter()
                    .filter(|p| p.allowed() && keep(&p.name))
                    .map(|p| {
                        let (events, props): (Vec<_>, Vec<_>) = p
                            .props
                            .iter()
                            // The accessibility bag is spelled as the common props.
                            .filter(|p| p.data.is_yes() && p.kind != design_manifest::PropKind::Accessibility)
                            .partition(|p| matches!(p.kind, design_manifest::PropKind::Event { .. }));
                        let names = |list: Vec<&design_manifest::Prop>| list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
                        let events = if events.is_empty() { String::new() } else { format!("; events {}", names(events)) };
                        format!("{}: {}{events}", p.name, names(props))
                    })
                    .collect();
                let refused: Vec<String> =
                    m.primitives.iter().filter(|p| !p.allowed() && keep(&p.name)).map(|p| format!("{} ({})", p.name, p.refused.as_deref().unwrap_or(""))).collect();
                if !refused.is_empty() {
                    lines.push(format!("Not placeable: {}", refused.join("; ")));
                }
                lines.push(format!(
                    "Every primitive also takes {}. Give a name for one primitive's value kinds.",
                    m.common_props.iter().filter(|p| p.data.is_yes()).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
                ));
                ok(lines.join("\n"))
            }
            "style" => {
                if let Some(name) = &req.name {
                    let Some(p) = m.style_property(name) else { return fail(format!("no style property `{name}`")) };
                    let mut out = json!({"property": p.name, "value": p.value});
                    if let design_manifest::Shape::Tokenized { of } = &p.value {
                        out["token_kind"] = json!(v3::value::token_kind_of(of));
                    }
                    if let Some(named) = shape_name(&p.value) {
                        out["type"] = json!(m.types.get(named));
                    }
                    return ok(serde_json::to_string_pretty(&out).unwrap());
                }
                let mut lines: Vec<String> = m.style.properties.iter().filter(|p| keep(&p.name)).map(|p| format!("{}: {}", p.name, shape_summary(&p.value))).collect();
                lines.push(format!(
                    "A sheet: {{\"base\": rules, \"breakpoints\": {{{}: rules}}, \"axes\": {{axis: {{\"default\", \"arms\": {{key: rules}}}}}}, \"states\": {{{}: rules}}, \"compounds\": [{{\"when\", \"rules\"}}], \"containers\": {{min_width: rules}}}}. Values: {{\"token\": name}}, {{\"color\": \"#RRGGBB\"}}, {{\"px\": n}}, {{\"percent\": n}}, {{\"number\": n}}, {{\"choice\": Variant}}. padding, margin, border_radius, border_width and border_color expand per side.",
                    m.style.breakpoints.join("|"),
                    m.style.states.join("|")
                ));
                ok(lines.join("\n"))
            }
            "type" => {
                let Some(name) = &req.name else {
                    return ok(m.types.keys().filter(|k| keep(k)).cloned().collect::<Vec<_>>().join("\n"));
                };
                match m.types.get(name) {
                    Some(t) => ok(serde_json::to_string_pretty(&json!({"type": name, "schema": t})).unwrap()),
                    None => fail(format!("no type `{name}`; kind type with no name lists them")),
                }
            }
            "token" => {
                let project = tri!(self.design());
                let (path, view, tokens) = match project.token_set() {
                    Some((path, set)) => (path, project.theme_view(path), set.tokens()),
                    // A theme written in Rust brings its own.
                    None => {
                        let view = project.theme_view("");
                        let tokens = view.kinds.iter().filter(|(name, _)| !view.is_tone(name)).map(|(name, kind)| (name.clone(), kind.clone())).collect();
                        ("", view, tokens)
                    }
                };
                if path.is_empty() && view.kinds.is_empty() {
                    return ok("No token set yet. design_new with kind tokens writes a starter design/tokens.json (design_new for a screen or component writes one too).");
                }
                let mut lines: Vec<String> = tokens
                    .into_iter()
                    .filter(|(n, _)| keep(n) && req.name.as_ref().is_none_or(|want| want == n))
                    .map(|(n, k)| format!("{n} ({k})"))
                    .collect();
                for (group, g) in &view.groups {
                    if keep(group) {
                        lines.push(format!(
                            "tone group {group}: members {}; each defines {} (token `{group}-<member>-<token>`, or a template `{group}-{{tone}}-<token>` over a tone prop)",
                            g.members.join(", "),
                            g.tokens.join(", ")
                        ));
                    }
                }
                lines.push(match path {
                    "" => format!("From {}.", view.note),
                    path => format!("From {path}; tone groups from {}.", view.note),
                });
                ok(lines.join("\n"))
            }
            "theme" => {
                let mut project = tri!(self.design());
                if project.rust.is_empty() {
                    project = project.with_rust(&self.catalogued().0);
                }
                let modes = |t: &v3::Theme| match (t.modes.is_empty(), &t.extends) {
                    (true, Some(base)) => format!("the modes of `{base}`"),
                    _ => t.modes.keys().collect::<Vec<_>>().join(", "),
                };
                let wanted = |name: &str| keep(name) && req.name.as_ref().is_none_or(|want| want == name);
                let mut lines: Vec<String> =
                    project.themes().filter(|(_, t)| wanted(&t.name)).map(|(path, t)| format!("{} ({path}): {}", t.name, modes(t))).collect();
                lines.extend(project.rust.themes.iter().filter(|t| wanted(t.path())).map(|t| format!("{} (Rust, {}:{}): {}", t.path(), t.file, t.line, modes(&t.theme))));
                ok(if lines.is_empty() { "No theme. design_new with kind theme writes a starter.".to_string() } else { lines.join("\n") })
            }
            "component" | "declarative" => {
                let project = tri!(self.design());
                if let Some(name) = &req.name {
                    // A bare name is the project's own component (§5.5).
                    let own = name.strip_prefix(PROJECT_PREFIX).or_else(|| Some(name.as_str()).filter(|n| !n.contains("::")));
                    if let Some(def) = own.and_then(|n| project.definitions().find(|(_, d)| d.name == n)) {
                        let out = json!({
                            "component": name,
                            "declarative": true,
                            "file": def.0,
                            "doc": def.1.doc,
                            "props": def.1.props,
                            "restyle_slots": def.1.sheets.keys().collect::<Vec<_>>(),
                        });
                        return ok(serde_json::to_string_pretty(&out).unwrap());
                    }
                    let (catalogued, note) = self.catalogued();
                    if let Some(why) = catalogued.own_path_refusal(name) {
                        return fail(why);
                    }
                    // A bare name is the project's own here too.
                    let name = &if name.contains("::") { name.clone() } else { format!("{PROJECT_PREFIX}{name}") };
                    if let Some(c) = catalogued.source.component(name) {
                        let mut out = rust::describe(c, &catalogued);
                        if let Some(catalog) = self.native_catalog(&catalogued).filter(|_| !c.declarative) {
                            out["preview"] = json!(rust::preview_mark(&catalog, name));
                        }
                        return ok(serde_json::to_string_pretty(&out).unwrap());
                    }
                    return match catalogued.natives.get(name) {
                        Some(props) => {
                            let mut out = json!({"component": name, "declarative": false, "placement": "native: {\"c\": path, \"native\": true, \"props\": …}", "props": props});
                            if let Some(catalog) = self.native_catalog(&catalogued) {
                                out["preview"] = json!(rust::preview_mark(&catalog, name));
                            }
                            ok(serde_json::to_string_pretty(&out).unwrap())
                        }
                        None => {
                            let could = v3::could_mean(name, catalogued.natives.keys().map(String::as_str));
                            if !could.is_empty() {
                                return fail(format!("`{name}` could be {}; name one by its full path", could.join(" or ")));
                            }
                            fail(format!("no component `{name}`{}", note.map(|n| format!(" ({n})")).unwrap_or_default()))
                        }
                    };
                }
                let declarative: Vec<String> = format3::component_list(&project).into_iter().filter(|l| keep(l)).collect();
                let (catalogued, note) = self.catalogued();
                let mut lines = match kind {
                    "declarative" => rust::declarative(&project, declarative, &catalogued, &keep),
                    _ => rust::by_namespace(&project, declarative, &catalogued, self.native_catalog(&catalogued).as_ref(), &keep),
                };
                if let Some(note) = note {
                    lines.push(note);
                }
                if lines.is_empty() {
                    lines.push(if filter.is_empty() { "No components yet. design_new with kind component starts one.".into() } else { format!("No component matches `{filter}`.") });
                }
                ok(lines.join("\n"))
            }
            "icon" => {
                let vocab = tri!(self.vocab());
                let list: Vec<&str> = vocab.icons.iter().map(|i| i.path.as_str()).filter(|p| p.contains(&filter)).take(200).collect();
                ok(if list.is_empty() { "No icon sets in this project's catalog.".to_string() } else { list.join("\n") })
            }
            other => fail(format!("unknown kind `{other}`: primitive, style, type, token, theme, component, declarative, icon, skill, recipe or rule")),
        }
    }

    #[tool(
        description = "Start a format-3 design file. kind screen (default) or component: the primitives scaffold, a view with one sheet (a component's places its children), at design/<name>.screen.json or .component.json. kind app: routes [{id, path, label, screen}] and navigator swap or stack, naming the project's token set and themes. kind tokens: the token set design/tokens.json. kind theme: a theme extending the project's theme (the first theme is the starter, light and dark). A project with no token set and no theme gets the starter design/tokens.json and design/themes/default.theme.json too. from copies an existing format-3 file of the same kind under the new name."
    )]
    async fn design_new(&self, Parameters(req): Parameters<NewRequest>) -> Result<CallToolResult, McpError> {
        let kind = req.kind.as_deref().unwrap_or("screen");
        if !matches!(kind, "screen" | "component" | "app" | "tokens" | "theme") {
            return fail(format!("unknown kind `{kind}`: screen, component, app, tokens or theme"));
        }
        let path = req.path.clone().unwrap_or_else(|| format3::default_path(kind, &req.name));
        let file = tri!(self.file(&path));
        if file.exists() {
            return fail(format!("{path} already exists"));
        }
        let mut project = tri!(self.design());
        let mut writes: Vec<(String, String)> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let bare = project.token_set().is_none() && project.theme_names().is_empty();
        if bare && req.from.is_none() && kind != "tokens" {
            let tokens = format3::starter_tokens();
            writes.push((format3::TOKENS_FILE.into(), tokens.save()));
            project = project.with(format3::TOKENS_FILE, File::Tokens(tokens));
            if kind != "theme" {
                let theme = format3::starter_theme();
                let theme_path = format3::default_path("theme", &theme.name);
                writes.push((theme_path.clone(), theme.save()));
                project = project.with(&theme_path, File::Theme(theme));
                notes.push(format!("The project had no token set or theme: wrote the starter {} and {theme_path} (light and dark, following the OS).", format3::TOKENS_FILE));
            } else {
                notes.push(format!("The project had no token set: wrote the starter {}.", format3::TOKENS_FILE));
            }
        }
        let created: File = if let Some(from) = &req.from {
            let (_, _, source) = tri!(self.read3(from));
            if source.kind() != kind {
                return fail(format!("{from} is a {} file; from copies a file of the kind being made ({kind})", source.kind()));
            }
            match source {
                File::Definition(mut d) => {
                    d.name = req.name.clone();
                    File::Definition(d)
                }
                File::App(mut a) => {
                    a.name = req.name.clone();
                    File::App(a)
                }
                File::Theme(mut t) => {
                    t.name = req.name.clone();
                    File::Theme(t)
                }
                File::Tokens(_) => return fail("a project has one token set; edit it with design_edit"),
            }
        } else {
            match kind {
                "screen" | "component" => {
                    let def_kind = if kind == "screen" { DefKind::Screen } else { DefKind::Component };
                    File::Definition(tri!(format3::scaffold(def_kind, &req.name, &project.theme_view(&path).kinds).map_err(anyhow::Error::msg)))
                }
                "app" => {
                    let routes: Vec<v3::Route> = tri!(serde_json::from_value(json!(req.routes.clone().unwrap_or_default()))
                        .map_err(|e| anyhow::anyhow!("routes: {e}; each is {{id, path, label, screen}}")));
                    let navigator = tri!(serde_json::from_value(json!(req.navigator.as_deref().unwrap_or("swap")))
                        .map_err(|_| anyhow::anyhow!("navigator is swap or stack")));
                    let mut app = v3::App::new(&req.name, navigator, routes);
                    app.tokens = project.token_set().map(|(p, _)| p.to_owned());
                    app.themes = project.themes().map(|(p, _)| p.to_owned()).collect();
                    if app.themes.is_empty() {
                        app.themes = project.theme_names();
                    }
                    File::App(app)
                }
                "tokens" => {
                    if let Some((existing, _)) = project.token_set() {
                        return fail(format!("the project's token set is {existing} (one per project); edit it with design_edit"));
                    }
                    let mut set = format3::starter_tokens();
                    set.name = req.name.clone();
                    File::Tokens(set)
                }
                _ => {
                    let base = project.apps().next().and_then(|(_, a)| a.starting_theme(&project)).or_else(|| project.theme_names().into_iter().next());
                    match base {
                        Some(base) => {
                            notes.push(format!("{} extends `{base}`: set the values that differ with design_edit.", req.name));
                            File::Theme(tri!(v3::Theme::load(&json!({"format": 3, "kind": "theme", "name": req.name, "extends": base}).to_string()).map_err(anyhow::Error::msg)))
                        }
                        None => {
                            let mut t = format3::starter_theme();
                            t.name = req.name.clone();
                            File::Theme(t)
                        }
                    }
                }
            }
        };
        if let File::Definition(d) = &created {
            if let Some((other, _)) = project.definitions().find(|(_, o)| o.name == d.name) {
                return fail(format!("{other} already defines {}{}; choose another name", PROJECT_PREFIX, d.name));
            }
        }
        if let File::Theme(t) = &created {
            if let Some((other, _)) = project.themes().find(|(_, o)| o.name == t.name) {
                return fail(format!("{other} is already theme `{}`; choose another name", t.name));
            }
        }
        let body = created.save();
        writes.push((path.clone(), body.clone()));
        project = project.with(&path, created);
        tri!(self.write_new(&writes));
        let (report, _) = self.report3(&project, &path);
        let wrote: Vec<&str> = writes.iter().map(|(p, _)| p.as_str()).collect();
        let notes = if notes.is_empty() { String::new() } else { format!("\n{}", notes.join("\n")) };
        ok(format!("Wrote {}.{notes}\n{body}\nCheck: {report}{}", wrote.join(", "), self.preview_line(&path)))
    }

    #[tool(description = "The project's images. op list: every image under assets/ (uploaded in the live preview's Images panel, or copied in) with its path (/assets/<name>, what an Image's or image primitive's src takes), pixel size, bytes, format and the nodes that already use it. A src may also be any https:// address.")]
    async fn design_asset(&self, Parameters(req): Parameters<AssetRequest>) -> Result<CallToolResult, McpError> {
        if req.op != "list" {
            return fail(format!("unknown op {:?}: design_asset takes op list", req.op));
        }
        let root = tri!(self.root());
        let assets = design_mcp::assets::list(&root, &crate::live::design_files(&root));
        let hint = if assets.is_empty() {
            "No images under assets/ yet. The person can drop one on the live preview's Images panel; any https:// address works as a src too."
        } else {
            "Set an image primitive's src to a path, as {\"text\": \"/assets/<name>\"}."
        };
        ok(format!("{}\n{hint}", serde_json::to_string_pretty(&json!({"assets": assets})).unwrap()))
    }

    #[tool(description = "Read a format-3 design file (token set, theme, definition or app), or one node's subtree of a definition, with its ids.")]
    async fn design_get(&self, Parameters(req): Parameters<GetRequest>) -> Result<CallToolResult, McpError> {
        let (file, text, parsed) = tri!(self.read3(&req.path));
        self.saw(&file, &text);
        let preview = self.preview_line(&req.path);
        match (req.node, parsed) {
            (None, parsed) => ok(parsed.save() + &preview),
            (Some(id), File::Definition(def)) => match def.find(&id) {
                Some(n) => ok(serde_json::to_string_pretty(n).unwrap() + &preview),
                None => fail(format!("no node `{id}`")),
            },
            (Some(_), other) => fail(format!("{} is a {} file; node reads a definition's subtree", req.path, other.kind())),
        }
    }

    #[tool(
        description = "Edit a format-3 file with ops (all or none), save it and return its check. Definitions (screen, component): insert {parent?, list?, index?, node} (list: children, then, else, body, arm:<key>, slot:<name>), remove {id}, move {id, parent?, list?, index?}, wrap {ids, node}, set {id, prop, value}, unset {id, prop}, rename {id, to}, set_field {field: name|doc|uses, value}, set_prop_decl {decl}, remove_prop_decl {name}, set_sheet {name, sheet}, remove_sheet {name}, set_restyle {id, slot, restyle}. Nodes: {\"id\", \"c\": primitive, app::<Name> or a crate's declarative component (idea_ui::Divider), \"props\", \"children\"}, {\"id\", \"c\": path, \"native\": true}, {\"id\", \"slot\": name}, {\"id\", \"if\": expr, \"then\", \"else\"}, {\"id\", \"match\": expr, \"arms\"}, {\"id\", \"for\": expr, \"as\", \"key\", \"body\"}. Values: {\"text\"}, {\"number\"}, {\"bool\"}, {\"choice\"}, {\"icon\"}, {\"token\"}, {\"prop\": name}, {\"item\": as, \"field\"}, {\"template\": [...]}, {\"not\"}, {\"and\"}, {\"or\"}, {\"eq\"}, {\"ne\"}, {\"is_set\"}, {\"is_empty\"}, {\"select\": [c, a, b]}; style {\"sheet\", \"axes\"}; events {\"emit\", \"args\"}, {\"navigate\": route_id|back}, {\"open_url\"}. Token set: set_token {group, token, kind}, remove_token, set_name. Theme: set_token {mode?, token, value}, unset_token, set_mode {mode, scheme}, remove_mode, set_tone_group, remove_tone_group, set_tone {mode?, group, member, token, value}, unset_tone, remove_tone_member, set_derive {key, formula}, unset_derive, set_field {field: name|extends|default_mode, value?}. App: set_route {route, index?}, remove_route, move_route {id, index}, add_theme {path}, remove_theme, set_field {field: name|navigator|tokens|default_theme, value?}."
    )]
    async fn design_edit(&self, Parameters(req): Parameters<EditRequest>) -> Result<CallToolResult, McpError> {
        let Json::Array(batch) = req.ops else {
            return fail(format!("ops must be an array of objects. Remove quotes around the array. Example: {OPS_EXAMPLE}"));
        };
        if let Some(i) = batch.iter().position(|o| !o.is_object()) {
            return fail(format!("ops[{i}] must be an object. Remove quotes around the entry. Example: {OPS_EXAMPLE}"));
        }
        let changed = if self.changed_since_seen(&tri!(self.file(&req.path))) { CHANGED_ON_DISK } else { "" };
        let (file, _, parsed) = tri!(self.read3(&req.path));
        let count = batch.len();
        let next = match parsed {
            File::Definition(def) => {
                let ops: Vec<v3::Op> = tri!(parse_ops(batch, "definition").map_err(anyhow::Error::msg));
                let mut next = match v3::apply(&def, &ops) {
                    Ok(d) => d,
                    Err((i, e)) => return fail(format!("op {i} failed, nothing applied: {e}")),
                };
                // The check verifies `uses`; the edit keeps it filled.
                next.uses = v3::used_actions(&next);
                File::Definition(next)
            }
            File::Tokens(mut set) => {
                let ops: Vec<TokenSetOp> = tri!(parse_ops(batch, "tokens").map_err(anyhow::Error::msg));
                tri!(v3::apply_token_set(&mut set, &ops).map_err(|e| anyhow::anyhow!("{e}; nothing applied")));
                File::Tokens(set)
            }
            File::Theme(mut theme) => {
                let ops: Vec<ThemeOp> = tri!(parse_ops(batch, "theme").map_err(anyhow::Error::msg));
                tri!(v3::apply_theme(&mut theme, &ops).map_err(|e| anyhow::anyhow!("{e}; nothing applied")));
                File::Theme(theme)
            }
            File::App(mut app) => {
                let ops: Vec<AppOp> = tri!(parse_ops(batch, "app").map_err(anyhow::Error::msg));
                tri!(v3::apply_app(&mut app, &ops).map_err(|e| anyhow::anyhow!("{e}; nothing applied")));
                File::App(app)
            }
        };
        let body = next.save();
        tri!(std::fs::write(&file, &body));
        self.saw(&file, &body);
        let project = tri!(self.design()).with(&req.path, next);
        let (report, _) = self.report3(&project, &req.path);
        ok(format!("{changed}Applied {count} op(s).\n{report}{}", self.preview_line(&req.path)))
    }

    #[tool(description = "Check a format-3 file against the framework manifest and the project. A definition: every primitive, prop, value, expression, token, sheet, slot, action and route; pass-1 limits (no state); theme-only and hard-coded-text warnings. A token set: names and kinds, and every theme that fills it. A theme: values for every token in every mode, extends, tone groups, derive formulas. An app: routes, screens, token set, themes, and each screen's check. A component written in Rust is checked and drawn from its source, read with no build; path also takes one by itself, as a design names it (idea_ui::Divider) or by its file (src/ui/badge.rs::Badge), read only. Errors block generation; warnings don't.")]
    async fn design_check(&self, Parameters(req): Parameters<PathRequest>) -> Result<CallToolResult, McpError> {
        let mut path = req.path.clone();
        if rust::names_rust(&path) {
            let project = tri!(self.design());
            let (catalogued, _) = self.catalogued();
            path = match tri!(rust::open(&project, &catalogued, &path).map_err(anyhow::Error::msg)) {
                Opened::File(file) => file,
                Opened::Rust(c) => return ok(rust::check(&project, c, &catalogued).text + &self.preview_line(&req.path)),
            };
        }
        let (_, _, parsed) = tri!(self.read3(&path));
        let project = tri!(self.design()).with(&path, parsed);
        let (report, _) = self.report3(&project, &path);
        ok(report + &self.preview_line(&path))
    }

    #[tool(description = "Preview a format-3 screen, component or app at phone and desktop width, drawn by the interpreter: in headless Chromium with the stock kit, or natively with the project's own components with --project-host. Returns an outline of which nodes' text rendered, notes on what only runs in the app, and a PNG per width, for you to read. theme=light|dark|system picks the mode; state sets a component's props as model literals. path is a design file, or a component written in Rust by itself: idea_ui::Divider, or src/ui/badge.rs::Badge. The person watches the live preview URL instead.")]
    async fn design_preview(&self, Parameters(req): Parameters<PreviewRequest>) -> Result<CallToolResult, McpError> {
        // A missing, unreadable or format-2 file is named here.
        if !rust::names_rust(&req.path) {
            tri!(self.read3(&req.path));
        }
        self.preview3(req)
    }

    #[tool(description = "Generate Rust from a format-3 design file. A definition gives its #[component(declarative)] + component_styles! module and the modules of the project components it places; every generate also writes the token module (#[derive(Tokens)] and a #[theme] fn per theme mode, a formula as derived!). A definition that calls navigate or hand-written fns gets, the first time, a slot stub (the functions, yours from then on). A token set or theme file generates the token module alone; an app generates its screens. write=true writes them under src/design/; check=true then runs cargo check and returns its errors.")]
    async fn design_generate(&self, Parameters(req): Parameters<GenerateRequest>) -> Result<CallToolResult, McpError> {
        // Format 2 is refused by name here.
        tri!(self.read3(&req.path));
        let design = tri!(self.design());
        let (report, errors) = self.report3(&design, &req.path);
        if errors {
            return fail(format!("{}: {report}", req.path));
        }
        let mut options = design_codegen::v3::Options::default();
        // What the number literals in a handler's call are written as.
        if self.is_cargo() || design.definitions().any(|(_, d)| uses_catalogued(d)) {
            let catalogued = self.catalogued().0;
            options.rust = rust::imports(&design, &catalogued);
            options.numbers = catalogued.numbers;
            // The stock catalog lists none of the app's functions.
            if catalogued.partial {
                options.numbers.extend(crate::signatures::numbers(&tri!(self.root())));
            }
            options.native_events = catalogued.native_events;
            // The project's own components are imported through `crate::`.
            if let Ok(vocab) = self.vocab() {
                options.natives = own_imports(&vocab);
            }
        }
        let mut text = String::new();
        match self.host() {
            Ok(host) => {
                let host = host.lock().unwrap();
                options.surface = host.project().surface.clone();
                // Generated code names a renamed crate as the app does.
                let names = host.project().app_names();
                for path in [&mut options.tone_module, &mut options.tone_ref] {
                    if let Some(new) = path.split_once("::").and_then(|(krate, rest)| names.get(krate).map(|n| format!("{n}::{rest}"))) {
                        *path = new;
                    }
                }
            }
            Err(e) => text += &format!("Generated against runtime_core (the project couldn't be read: {e:#}).\n"),
        }
        let (files, notes) = match format3::generate(&design, &req.path, &options) {
            Ok(out) => out,
            Err(e) => return fail(e),
        };
        for note in notes {
            text += &format!("{note}\n");
        }
        if !req.write.unwrap_or(false) {
            for f in &files {
                let once = if f.once { " (written once, then yours)" } else { "" };
                text += &format!("// {}{once}\n{}\n", f.path, f.text);
            }
            return ok(text);
        }
        let root = tri!(self.root());
        for f in &files {
            let file = root.join(&f.path);
            tri!(std::fs::create_dir_all(file.parent().expect("a file in a directory")));
            if f.once {
                if let Ok(existing) = std::fs::read_to_string(&file) {
                    let missing: Vec<&str> = f
                        .text
                        .lines()
                        .filter(|l| l.starts_with("pub fn "))
                        .filter(|l| {
                            let name = l["pub fn ".len()..].split('(').next().unwrap_or_default();
                            !existing.contains(&format!("fn {name}("))
                        })
                        .collect();
                    if !missing.is_empty() {
                        text += &format!("{} is missing these functions; add them:\n{}\n", f.path, missing.join("\n"));
                    }
                    continue;
                }
                text += &format!("Wrote the slot stub {}: fill in each todo!() (it is yours from now on).\n", f.path);
            } else {
                text += &format!("Wrote {}.\n", f.path);
            }
            tri!(std::fs::write(&file, &f.text));
            text += &register_modules(&root, &file, None);
        }
        if req.check.unwrap_or(false) {
            let package = tri!(self.host()).lock().unwrap().project().package.clone();
            let out = tri!(project::cargo_in(&root).args(["check", "--message-format", "short", "-p", &package]).output());
            let stderr = String::from_utf8_lossy(&out.stderr);
            let errors: Vec<&str> = stderr.lines().filter(|l| l.contains("error")).take(40).collect();
            text += &if out.status.success() { "cargo check: ok.\n".to_string() } else { format!("cargo check failed:\n{}\n", errors.join("\n")) };
        }
        ok(text)
    }
}

/// Make sure the crate declares the generated modules: `src/design/mod.rs`
/// lists each, and `src/lib.rs` needs `pub mod design;` (said, not edited:
/// the crate root is the developer's).
fn register_modules(root: &Path, module: &Path, slots: Option<&Path>) -> String {
    let Some(dir) = module.parent() else { return String::new() };
    let mod_rs = dir.join("mod.rs");
    let mut text = std::fs::read_to_string(&mod_rs).unwrap_or_else(|_| {
        "//! Screens designed as models (`design/*.json`). Each module is generated\n//! by design-mcp; each `*_slots` module is the hand-written half.\n\n".to_string()
    });
    let mut added = Vec::new();
    for file in std::iter::once(module).chain(slots) {
        let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else { continue };
        let line = format!("pub mod {stem};");
        if !text.contains(&line) {
            text += &format!("{line}\n");
            added.push(stem.to_string());
        }
    }
    let mut out = String::new();
    if !added.is_empty() && std::fs::write(&mod_rs, &text).is_ok() {
        out += &format!("Declared {} in {}.\n", added.join(", "), mod_rs.strip_prefix(root).unwrap_or(&mod_rs).display());
    }
    let lib = std::fs::read_to_string(root.join("src/lib.rs")).unwrap_or_default();
    if !lib.contains("mod design") {
        out += "Add `pub mod design;` to src/lib.rs so the crate compiles the generated module.\n";
    }
    out
}

/// The narrowest window headless Chrome lays a page out at; anything
/// narrower is laid out at this width and cropped.
const MIN_WINDOW_WIDTH: u32 = 600;

/// A PNG of `html` at `width`×`height`, by a headless Chrome. The page is
/// loaded in a frame exactly `width` wide (so its media queries and
/// viewport units see the real width) inside a window at least
/// [`MIN_WINDOW_WIDTH`] wide, and the shot is cropped to the frame.
fn screenshot(html: &Path, png: &Path, width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    let browser = std::env::var("IDEALYST_BROWSER").ok().map(PathBuf::from).into_iter().chain(
        ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/google-chrome"]
            .into_iter()
            .map(PathBuf::from),
    );
    let browser = browser.into_iter().find(|b| b.is_file()).ok_or_else(|| anyhow::anyhow!("no headless browser (set IDEALYST_BROWSER)"))?;
    let frame = html.with_extension("frame.html");
    let src = html.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    std::fs::write(
        &frame,
        format!("<!DOCTYPE html><html><body style=\"margin:0\"><iframe src=\"{src}\" style=\"border:0;display:block;width:{width}px;height:{height}px\"></iframe></body></html>"),
    )?;
    let _ = std::fs::remove_file(png);
    let status = std::process::Command::new(browser)
        .args(["--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--no-sandbox", "--allow-file-access-from-files"])
        .arg(format!("--window-size={},{height}", width.max(MIN_WINDOW_WIDTH)))
        .arg(format!("--screenshot={}", png.display()))
        .arg(format!("file://{}", frame.display()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !status.success() || !png.is_file() {
        anyhow::bail!("the browser made no screenshot");
    }
    let bytes = crop(&std::fs::read(png)?, width, height)?;
    std::fs::write(png, &bytes)?;
    Ok(bytes)
}

/// The top-left `width`×`height` of a PNG.
fn crop(bytes: &[u8], width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!("PNG too large"))?];
    let info = reader.next_frame(&mut buf)?;
    let channels = info.color_type.samples();
    let (w, h) = (width.min(info.width), height.min(info.height));
    let mut out = Vec::with_capacity((w * h) as usize * channels);
    for row in 0..h as usize {
        let start = row * info.line_size;
        out.extend_from_slice(&buf[start..start + w as usize * channels]);
    }
    let mut png_out = Vec::new();
    let mut encoder = png::Encoder::new(&mut png_out, w, h);
    encoder.set_color(info.color_type);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&out)?;
    Ok(png_out)
}

/// The host's outline, read back for display (the host owns the type; the
/// server only prints it).
mod design_model_outline {
    #[derive(serde::Deserialize, Default)]
    pub struct Entry {
        pub depth: usize,
        pub id: String,
        pub what: String,
        pub texts: Vec<String>,
        pub shown: Option<bool>,
    }

    pub fn text(outline: &[Entry]) -> String {
        let mut s = String::new();
        for e in outline {
            let texts = if e.texts.is_empty() { String::new() } else { format!(" {:?}", e.texts) };
            let mark = if e.shown == Some(false) { "  (not shown)" } else { "" };
            s += &format!("{}{} {}{texts}{mark}\n", "  ".repeat(e.depth), e.id, e.what);
        }
        s
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for DesignService {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::from_build_env())
            .with_instructions(INSTRUCTIONS.to_string())
    }
}

const INSTRUCTIONS: &str = "design-mcp: design idealyst components, screens and apps as format-3 data, primitives first \
(docs/specs/3868-design-primitives.md).\n\
A project's design files live under design/: one token set (design/tokens.json: groups of color, length and number \
tokens, read as {\"token\": \"<group>-<token>\"}), themes (design/themes/*.theme.json: values per mode, light and dark \
sharing the theme's tokens, extends, tone groups, derive formulas; or a theme written in Rust, by path: app::acme, idea_theme::idea), definitions (*.component.json and *.screen.json: \
typed props, sheets in the framework's own style properties, and a body of primitives, app::<Name> components, a \
dependency's components (idea_ui::Divider), slots, if, match and for) and apps (*.app.json: routes to screens, navigator, token set, themes). Everything is the framework's \
own vocabulary: vocabulary lists primitives, style properties, types, tokens, themes and components, those written in Rust \
read from source with no build. Raw lengths and colours \
are allowed; the check warns on them (theme-only), as it does for hand-written Rust. Pass 1 has no local state: a \
component is a pure function of its props, and an event emits to the caller ({\"emit\": \"on_change\"}). Workflow: \
design_new (a screen or component scaffold; the first one also writes a starter token set and theme) -> vocabulary -> \
design_edit (ops, all or none) -> design_check -> design_generate (write=true: the Rust under src/design/). \
design_preview draws a format-3 file (theme=light|dark|system picks the mode; state sets a component's props). Format-2 files (with a kit or a tree) are retired with no migration. \
design_guide reads the Rust design advice (skills, recipes, layout rules) for hand-written apps. Results that write \
or show a file end with `Preview: <url>`: the project's live preview. The preview page opens in the person's browser \
on the first result (unless turned off, or another session already serves the project); still give the person that URL \
once. The project's components written in Rust draw as a box there until the person presses Build; later edits to them \
build by themselves. Images: an \
image primitive's src is a project image, /assets/<name> (design_asset list shows them with their sizes), or any \
https:// address.";

/// Where generated code imports each of the project's own components, by
/// the path a design gives it (`app::Card`): a crate can't `use` itself by
/// name.
fn own_imports(vocab: &Vocabulary) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for c in &vocab.components {
        let Some(own) = c.path.strip_prefix(&format!("{}::", vocab.project)).filter(|_| !vocab.project.is_empty()) else { continue };
        let Some(module) = c.module_path.strip_prefix(&vocab.project) else { continue };
        let import = format!("crate{module}::{}", c.name);
        out.insert(format!("{PROJECT_PREFIX}{own}"), import);
    }
    out
}

#[cfg(test)]
mod namespace_tests {
    use design_mcp::rust::{by_namespace, declarative};

    #[test]
    fn a_projects_own_component_is_imported_through_crate() {
        let spec = |path: &str, module_path: &str| design_model::vocab::ComponentSpec {
            path: path.into(),
            name: "Chart".into(),
            module_path: module_path.into(),
            file: String::new(),
            tier: design_model::vocab::Tier::Project,
            doc: String::new(),
            fields: Vec::new(),
        };
        let vocab = design_model::Vocabulary {
            project: "my_app".into(),
            components: vec![spec("my_app::Chart", "my_app::charts"), spec("idea_ui::Chart", "idea_ui::chart")],
            ..Default::default()
        };
        let imports = super::own_imports(&vocab);
        assert_eq!(imports.len(), 1);
        assert_eq!(imports["app::Chart"], "crate::charts::Chart");
        let catalogued = design_mcp::format3::Catalogued::of(&vocab);
        assert!(catalogued.natives.contains_key("app::Chart") && !catalogued.natives.contains_key("app::idea_ui::Chart"));
    }

    /// D-63: the list showed the project's Rust components under `app` and
    /// again under its crate's name.
    #[test]
    fn regression_vocabulary_lists_the_project_once() {
        let vocab = design_model::Vocabulary {
            project: "my_app".into(),
            components: vec![design_model::vocab::ComponentSpec {
                path: "my_app::Chart".into(),
                name: "Chart".into(),
                module_path: "my_app::charts".into(),
                file: String::new(),
                tier: design_model::vocab::Tier::Project,
                doc: String::new(),
                fields: Vec::new(),
            }],
            ..Default::default()
        };
        let catalogued = design_mcp::format3::Catalogued::of(&vocab);
        let lines = by_namespace(&Default::default(), vec!["app::Card (declarative): a".into()], &catalogued, None, |_| true);
        assert_eq!(lines, ["app (this project):", "  app::Card (declarative): a", "  native (Rust, placed with \"native\": true): app::Chart"]);
    }

    /// Kind `theme` lists the theme files by name and the Rust themes by
    /// path, each with its modes.
    #[tokio::test]
    async fn vocabulary_lists_the_themes_a_design_can_name() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("design/themes")).unwrap();
        std::fs::write(dir.path().join("design/themes/default.theme.json"), format3::starter_theme().save()).unwrap();
        let theme = v3::Theme::load(r#"{"format":3,"kind":"theme","name":"idea_theme::idea","tokens":{},"modes":{"light":{"scheme":"light"},"dark":{"scheme":"dark"}}}"#).unwrap();
        let rust = design_model::vocab::SourceTheme { krate: "idea_theme".into(), file: "src/theme.rs".into(), line: 9, theme, tokens: format3::starter_tokens(), fns: Default::default() };
        let vocab = Vocabulary { source: design_model::vocab::SourceCatalog { themes: vec![rust], ..Default::default() }, ..Default::default() };
        let service = DesignService::with_vocab(dir.path().to_owned(), vocab);
        let list = |filter: &str| Parameters(serde_json::from_value(json!({"kind": "theme", "filter": filter})).unwrap());
        let text = |r: CallToolResult| r.content[0].as_text().unwrap().text.clone();
        let all = text(service.vocabulary(list("")).await.unwrap());
        assert_eq!(all.lines().collect::<Vec<_>>(), ["default (design/themes/default.theme.json): light, dark", "idea_theme::idea (Rust, src/theme.rs:9): light, dark"]);
        assert_eq!(text(service.vocabulary(list("idea")).await.unwrap()).lines().count(), 1);
    }

    /// T-31, API-6: a native component is marked with what the preview's
    /// renderer does with it. The stock one links the kit, not the project.
    #[tokio::test]
    async fn vocabulary_says_which_native_components_the_preview_draws() {
        use super::*;
        use design_model::vocab::{ComponentSpec, SourceCatalog, SourceComponent, SourceCrate, Tier};
        let source = |krate: &str, name: &str| SourceComponent { path: format!("{krate}::{name}"), name: name.into(), krate: krate.into(), ..Default::default() };
        let krate = |name: &str| SourceCrate { name: name.into(), package: name.replace('_', "-"), direct: true, ..Default::default() };
        let button = ComponentSpec {
            path: "idea_ui::Button".into(),
            name: "Button".into(),
            module_path: "idea_ui::components::button".into(),
            file: String::new(),
            tier: Tier::Kit,
            doc: String::new(),
            fields: Vec::new(),
        };
        let vocab = Vocabulary {
            components: vec![button],
            source: SourceCatalog {
                crates: vec![krate("app"), krate("idea_ui")],
                components: vec![source("app", "Chart"), source("idea_ui", "Button")],
                ..Default::default()
            },
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let service = DesignService::with_vocab(dir.path().to_owned(), vocab);
        let ask = |request: Json| Parameters(serde_json::from_value(request).unwrap());
        let text = |r: CallToolResult| r.content[0].as_text().unwrap().text.clone();
        let list = text(service.vocabulary(ask(json!({"kind": "component"}))).await.unwrap());
        assert!(list.contains("app::Chart (box)") && list.contains("idea_ui::Button (draws)"), "{list}");
        for (name, mark) in [("app::Chart", "box"), ("idea_ui::Button", "draws")] {
            let one = text(service.vocabulary(ask(json!({"kind": "component", "name": name}))).await.unwrap());
            assert_eq!(serde_json::from_str::<Json>(&one).unwrap()["preview"], mark, "{one}");
        }
    }

    #[test]
    fn vocabulary_lists_components_grouped_by_namespace() {
        let component = |krate: &str, name: &str, declarative: bool| design_model::vocab::SourceComponent {
            path: format!("{krate}::{name}"),
            name: name.into(),
            krate: krate.into(),
            file: "src/lib.rs".into(),
            line: 7,
            doc: "What it is.\nMore.".into(),
            declarative,
            definition: declarative.then(|| design_model::v3::Definition::load(r#"{"format":3,"kind":"component","name":"X","body":[]}"#).unwrap()),
            ..Default::default()
        };
        let krate = |name: &str, direct: bool| design_model::vocab::SourceCrate { name: name.into(), package: name.replace('_', "-"), version: "1.0.0".into(), direct, ..Default::default() };
        let vocab = design_model::Vocabulary {
            source: design_model::vocab::SourceCatalog {
                crates: vec![krate("app", true), krate("base", false), krate("idea_ui", true)],
                components: vec![component("app", "Row", true), component("base", "Rule", true), component("idea_ui", "Button", false), component("idea_ui", "Divider", true)],
                ..Default::default()
            },
            ..Default::default()
        };
        let catalogued = design_mcp::format3::Catalogued::of(&vocab);
        let own = || vec!["app::Card (declarative): a".to_string()];
        assert_eq!(
            by_namespace(&Default::default(), own(), &catalogued, None, |_| true),
            [
                "app (this project):",
                "  app::Card (declarative): a",
                "  declarative: app::Row",
                "idea_ui:",
                "  declarative: idea_ui::Divider",
                "  native (Rust, placed with \"native\": true): idea_ui::Button",
            ]
        );
        assert_eq!(
            declarative(&Default::default(), own(), &catalogued, |_| true),
            [
                "app (this project):",
                "  app::Card (declarative): a",
                "  app::Row (src/lib.rs:7): What it is.",
                "base (base 1.0.0, add `base` to Cargo.toml to place it):",
                "  base::Rule (src/lib.rs:7): What it is.",
                "idea_ui (idea-ui 1.0.0):",
                "  idea_ui::Divider (src/lib.rs:7): What it is.",
            ]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project in a workspace: an app with a declarative wrapper around a
    /// hand-written component, a crate it uses, and a stand-in for the macros
    /// crate, by whose name design-source knows a project.
    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let package = |name: &str, deps: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{deps}");
        let macros = "runtime-macros = { path = \"../macros\" }\n";
        let files = [
            ("Cargo.toml", "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"kit\", \"macros\"]\n".to_string()),
            ("app/Cargo.toml", package("app", &format!("kit = {{ path = \"../kit\" }}\n{macros}"))),
            ("app/src/lib.rs", "mod chart;\nmod panel;\n".into()),
            ("app/src/chart.rs", "#[component]\npub fn Chart(title: String) -> Element { kit::draw(title) }\n".into()),
            ("app/src/panel.rs", "use crate::chart::Chart;\n#[component(declarative)]\npub fn Panel(title: String) -> Element { ui! { view { Chart(title = title) } } }\n".into()),
            ("kit/Cargo.toml", package("kit", macros)),
            ("kit/src/lib.rs", "pub fn draw(s: String) -> Element { todo!() }\n".into()),
            ("macros/Cargo.toml", package("runtime-macros", "")),
            ("macros/src/lib.rs", String::new()),
        ];
        for (path, text) in files {
            write(dir.path(), path, &text);
        }
        dir
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// A `--project-host` session on [`workspace`]'s app. Its host's builds
    /// are counted, and the host is a script that writes each request to
    /// `requests` and answers with nothing in it.
    fn host_session(workspace: &Path) -> (DesignService, Arc<std::sync::atomic::AtomicUsize>) {
        let workspace = workspace.canonicalize().unwrap();
        let project = project::Project {
            dir: workspace.join("app"),
            package: "app".into(),
            lib: "app".into(),
            target: workspace.join("target"),
            lock: None,
            framework: project::Framework::Registry("1.0.0".into()),
            install_theme: String::new(),
            surface: "runtime_core".into(),
            renames: BTreeMap::new(),
        };
        let vocabulary = json!({"ok": serde_json::to_value(Vocabulary::default()).unwrap()}).to_string();
        let script = format!(
            "while read -r line; do printf '%s\\n' \"$line\" >> requests; case \"$line\" in *'\"op\":\"vocabulary\"'*) echo '{vocabulary}';; *) echo '{{\"ok\":{{}}}}';; esac; done"
        );
        let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = builds.clone();
        let build = move |project: &project::Project| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut host = std::process::Command::new("/bin/sh");
            host.arg("-c").arg(&script).current_dir(&project.dir);
            Ok((host, "Built.".to_string()))
        };
        let service = DesignService::new(workspace.join("app"), true);
        assert!(service.host.set(Ok(Mutex::new(Host::built_by(project, Box::new(build))))).is_ok());
        (service, builds)
    }

    /// The host is asked for `path` as `design_preview` asks: the result's
    /// text, and the upload the host was given.
    fn drawn(service: &DesignService, path: &str) -> (String, Json) {
        let req = PreviewRequest { path: path.into(), route: None, widths: Some(vec![390.]), theme: None, state: None, image: Some(false) };
        let out = service.preview3(req).unwrap();
        let text: String = out.content.iter().filter_map(|c| c.as_text().map(|t| t.text.as_str())).collect();
        assert_ne!(out.is_error, Some(true), "{text}");
        let requests = std::fs::read_to_string(service.dir.join("requests")).unwrap();
        let last: Json = serde_json::from_str(requests.lines().last().unwrap()).unwrap();
        (text, serde_json::from_str(last["source"].as_str().unwrap()).unwrap())
    }

    /// Every edit under the project's `src/` rebuilt the preview host, a
    /// wrapper's included, which the host draws from data (UC-7).
    #[test]
    fn regression_4364_a_wrapper_edit_does_not_rebuild_the_host() {
        let dir = workspace();
        let (service, builds) = host_session(dir.path());
        let count = || builds.load(std::sync::atomic::Ordering::SeqCst);
        let (text, _) = drawn(&service, "app::Panel");
        assert!(text.contains("Built.") && count() == 1, "{text}");

        // A wrapper's new prop, passed on to a second chart: checked and in
        // the upload, with the host that was running.
        write(
            dir.path(),
            "app/src/panel.rs",
            "use crate::chart::Chart;\n/// Two.\n#[component(declarative)]\npub fn Panel(title: String, more: String) -> Element { ui! { view { Chart(title = title) Chart(title = more) } } }\n",
        );
        let (text, source) = drawn(&service, "app::Panel");
        assert_eq!((text.as_str(), count()), ("== 390px\n", 1));
        assert!(source.to_string().contains("\"more\""), "{source}");
        write(dir.path(), "app/design/home.screen.json", r#"{"format": 3, "kind": "screen", "name": "Home", "body": [{"id": "p", "c": "app::Panel", "props": {"title": {"text": "a"}, "more": {"text": "b"}}}]}"#);
        let project = service.design().unwrap();
        let (report, errors) = service.report3(&project, "design/home.screen.json");
        assert!(!errors && !report.contains("unknown"), "{report}");
        write(dir.path(), "app/design/wrong.screen.json", r#"{"format": 3, "kind": "screen", "name": "Wrong", "body": [{"id": "p", "c": "app::Panel", "props": {"other": {"text": "a"}}}]}"#);
        let (report, errors) = service.report3(&service.design().unwrap(), "design/wrong.screen.json");
        assert!(errors && report.contains("other"), "{report}");
        assert_eq!(count(), 1);
    }

    /// Hand-written Rust in any crate of the workspace rebuilds the host,
    /// once, and the answer says so.
    #[test]
    fn an_edit_in_a_workspace_crate_rebuilds_the_host() {
        let dir = workspace();
        let (service, builds) = host_session(dir.path());
        let count = || builds.load(std::sync::atomic::Ordering::SeqCst);
        drawn(&service, "app::Panel");
        write(dir.path(), "kit/src/lib.rs", "pub fn draw(s: String) -> Element { drawn(s) }\n");
        let (text, _) = drawn(&service, "app::Panel");
        assert!(text.contains("The project's Rust changed, so the preview host was rebuilt.") && count() == 2, "{text}");
        let (text, _) = drawn(&service, "app::Panel");
        assert_eq!((text.as_str(), count()), ("== 390px\n", 2));
        write(dir.path(), "app/Cargo.toml", &(std::fs::read_to_string(dir.path().join("app/Cargo.toml")).unwrap() + "[features]\nmore = []\n"));
        drawn(&service, "app::Panel");
        assert_eq!(count(), 3);
    }

    /// A session whose opener records instead of launching, serving
    /// `assets` on a free port.
    fn opening_session(project: &Path, assets: &Path, calls: &Arc<Mutex<Vec<String>>>) -> DesignService {
        let calls = calls.clone();
        let mut service = DesignService::new(project.to_owned(), false).with_auto_preview(true).with_opener(Arc::new(move |url: &str| {
            calls.lock().unwrap().push(url.to_owned());
            Ok(())
        }));
        service.preview_at = Some((assets.to_owned(), 0));
        service
    }

    /// Stop the servers: each holds a clone of its service, which holds it.
    fn stop(services: &[&DesignService]) {
        for service in services {
            let owned = service.preview.lock().unwrap().owned.take();
            drop(owned);
        }
    }

    #[test]
    fn preview_opens_once_when_the_session_starts_the_server() {
        let (project, assets) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let calls = Arc::default();
        let service = opening_session(project.path(), assets.path(), &calls);
        let line = service.preview_line("design/a.screen.json");
        service.preview_line("design/b.screen.json");
        let opened = calls.lock().unwrap().clone();
        assert_eq!(opened.len(), 1, "{opened:?}");
        assert_eq!(line, format!("\nPreview: {}", opened[0]), "the page opened is the one the result names");
        stop(&[&service]);
    }

    #[test]
    fn preview_does_not_open_for_a_server_found_running() {
        let (project, assets) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (first_calls, second_calls) = (Arc::default(), Arc::default());
        let first = opening_session(project.path(), assets.path(), &first_calls);
        let second = opening_session(project.path(), assets.path(), &second_calls);
        first.preview_line("design/a.screen.json");
        assert!(second.preview_line("design/a.screen.json").starts_with("\nPreview: http://127.0.0.1:"));
        assert!(second.preview.lock().unwrap().owned.is_none());
        assert!(second_calls.lock().unwrap().is_empty());
        stop(&[&first]);
    }

    #[test]
    fn preview_opens_once_per_session_across_a_restart() {
        let (project, assets) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let calls = Arc::default();
        let service = opening_session(project.path(), assets.path(), &calls);
        service.preview_line("design/a.screen.json");
        stop(&[&service]);
        // A dropped server answers for up to one poll more.
        let base = service.preview.lock().unwrap().base.take().unwrap();
        let root = project.path().canonicalize().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while crate::live::serves(&base, &root) {
            assert!(std::time::Instant::now() < deadline, "the dropped server still answers");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        service.preview_line("design/a.screen.json");
        assert!(service.preview.lock().unwrap().owned.is_some(), "a second server was started");
        assert_eq!(calls.lock().unwrap().len(), 1);
        stop(&[&service]);
    }

    #[test]
    fn a_browser_that_cannot_open_adds_a_note_to_the_result() {
        let (project, assets) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut service = DesignService::new(project.path().to_owned(), false)
            .with_auto_preview(true)
            .with_opener(Arc::new(|_: &str| Err(std::io::Error::other("no browser here"))));
        service.preview_at = Some((assets.path().to_owned(), 0));
        let line = service.preview_line("design/a.screen.json");
        assert!(line.starts_with("\nPreview: http://127.0.0.1:") && line.ends_with("\nCouldn't open it in a browser: no browser here"), "{line}");
        assert!(!service.preview_line("design/a.screen.json").contains("Couldn't"), "said once");
        stop(&[&service]);
    }

    #[test]
    fn edit_notes_a_file_changed_on_disk_since_this_session_saw_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.screen.json");
        let service = DesignService::new(dir.path().to_owned(), false);
        std::fs::write(&file, "one").unwrap();
        assert!(!service.changed_since_seen(&file), "a file never read is not flagged");
        service.saw(&file, "one");
        assert!(!service.changed_since_seen(&file));
        std::fs::write(&file, "two").unwrap();
        assert!(service.changed_since_seen(&file), "another writer changed it");
        service.saw(&file, "two");
        assert!(!service.changed_since_seen(&file));
    }

    /// The service's own ops parsing: an op of the wrong shape names its
    /// index and carries a whole example of the file kind's ops.
    #[test]
    fn a_bad_op_names_its_index_and_shows_the_kinds_ops() {
        for (kind, op, want) in [
            ("definition", json!({"op": "set", "id": "x"}), "\"op\":\"insert\""),
            ("tokens", json!({"op": "set_token", "group": "color"}), "set_token"),
            ("theme", json!({"op": "set_mode"}), "set_tone"),
            ("app", json!({"op": "set_route"}), "set_route"),
        ] {
            let e = match kind {
                "definition" => parse_ops::<v3::Op>(vec![json!({"op": "remove", "id": "a"}), op], kind).unwrap_err(),
                "tokens" => parse_ops::<TokenSetOp>(vec![json!({"op": "set_name", "name": "T"}), op], kind).unwrap_err(),
                "theme" => parse_ops::<ThemeOp>(vec![json!({"op": "remove_mode", "mode": "dark"}), op], kind).unwrap_err(),
                _ => parse_ops::<AppOp>(vec![json!({"op": "remove_route", "id": "a"}), op], kind).unwrap_err(),
            };
            assert!(e.starts_with("op 1:") && e.contains(want), "{kind}: {e}");
        }
    }

    #[test]
    fn only_what_the_catalog_knows_reads_the_catalog() {
        let def = |c: &str, native: bool| {
            v3::Definition::load(&json!({"format": 3, "kind": "screen", "name": "S",
                "body": [{"id": "a", "c": c, "native": native}]}).to_string()).unwrap()
        };
        assert!(!uses_catalogued(&def("view", false)));
        assert!(!uses_catalogued(&def("app::Badge", false)));
        assert!(uses_catalogued(&def("idea_ui::Tooltip", true)));
        assert!(uses_catalogued(&def("idea_ui::Tooltip", false)));
        let calls = |handler: Json| {
            v3::Definition::load(&json!({"format": 3, "kind": "screen", "name": "S",
                "body": [{"id": "a", "c": "pressable", "props": {"on_click": handler}}]}).to_string()).unwrap()
        };
        assert!(!uses_catalogued(&calls(json!({"call": "save"}))), "a function of the definition's own file");
        assert!(!uses_catalogued(&calls(json!({"navigate": "home"}))));
        assert!(uses_catalogued(&calls(json!([{"navigate": "home"}, {"call": "app::actions::save"}]))));
        assert!(uses_catalogued(&calls(json!({"action": "toast.show"}))));
    }
}
