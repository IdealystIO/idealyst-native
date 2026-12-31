//! The project renderer (docs/specs/3868-design-primitives.md §8.7): the app
//! the studio's frames show, compiled with one project's crate linked, so the
//! project's hand-written components draw as themselves.
//!
//! [`Renderer`] writes that app's crate into the project's target directory,
//! builds it with the project's own CLI (`idealyst build --web`) and keeps the
//! finished builds. A build is of one *compiled text*
//! (`design_source::Snapshot::compiled`): while the project's digest is the
//! one a build was made from, nothing has to be compiled.
//!
//! When a build runs:
//! - [`Renderer::request`], a person's click, always builds, unless one is
//!   running: that one is the answer.
//! - [`Renderer::follow`] builds by itself when the digest moved, but never
//!   the first build: "first" is no finished build on disk, so a build that
//!   costs minutes and disk is always asked for. It tries a digest once.
//! - One runs at a time, at the lowest priority. A newer save doesn't stop
//!   it: killing cargo can leave rustc running. The next `follow` after it
//!   ends sees that the digest moved, and builds once more.
//!
//! On disk, under `<target>/idealyst/<package>/design/`:
//! - `studio/`: the generated crate.
//! - `renderers/<digest>-<ms>/`: a finished build (`index.html`, `pkg/`, and
//!   `build.json`, what it was made from). It is built beside them and renamed
//!   into place, so a directory here is always whole. The newest
//!   [`KEPT`] stay: a frame may still be loading from the one before.
//!
//! A failed build changes no file here, so the last good one keeps drawing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use design_source::{CompiledText, Snapshot};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use crate::format3::Problem;
use crate::host::{build_errors, copy_lock, write_if_changed};
use crate::project::Project;

/// The command that builds it: the project's CLI, found on `PATH`.
const COMMAND: &str = "idealyst";
/// What to run when it isn't there, and when the web target isn't.
const INSTALL_COMMAND: &str = "cargo install idealyst-cli --index sparse+https://crates.idealyst.io/index/ --locked";
const WEB_TARGET: &str = "wasm32-unknown-unknown";

/// How many finished builds stay on disk.
pub const KEPT: usize = 2;
/// A build being made is in a directory of this prefix beside the finished
/// ones. One older than [`ABANDONED`] was left by a server that stopped.
const STAGING: &str = ".building-";
const ABANDONED: Duration = Duration::from_secs(60 * 60);
/// What a finished build was made from ([`Made`]).
const RECORD: &str = "build.json";
/// How much of the digest names a build's directory.
const ID_DIGEST: usize = 16;

/// A preview's table export is `__idealyst_table_preview__<hash>__<path>`.
const PREVIEW_EXPORT: &str = "__idealyst_table_preview__";

/// The script the renderer calls into, and the head of its page: the content
/// policy and the error hooks. The stock renderer's page has the same two
/// (`preview/stage.py`).
pub const FRAME_JS: &str = include_str!("../page/frame.js");
const PAGE_HEAD: &str = include_str!("../page/render-head.html");

/// One project's renderer. Clones share it.
#[derive(Clone)]
pub struct Renderer(Arc<Shared>);

struct Shared {
    dir: PathBuf,
    command: PathBuf,
    /// The builds on disk have been read.
    opened: Once,
    state: Mutex<State>,
    revision: AtomicU64,
}

#[derive(Default)]
struct State {
    /// The finished builds, the newest last.
    builds: Vec<Build>,
    running: bool,
    /// The digest last tried: [`Renderer::follow`] doesn't try it again.
    attempted: Option<String>,
    /// Why the last build tried gave none.
    trouble: Option<Trouble>,
}

struct Build {
    id: String,
    dir: PathBuf,
    made: Made,
}

/// What a build was made from, and what it can draw.
#[derive(Serialize, Deserialize)]
struct Made {
    digest: String,
    /// The hash of each item the interpreter draws from data, and the
    /// hand-written components that hold a compiled copy of one
    /// ([`CompiledText::placed_by`]).
    data: BTreeMap<String, String>,
    placed_by: BTreeMap<String, BTreeSet<String>>,
    /// Every component the module can build, as `module::path::Name`.
    previews: Vec<String>,
}

struct Trouble {
    digest: String,
    /// It can't be built on this machine as it is, whatever the source says.
    unavailable: bool,
    error: String,
    problems: Vec<Problem>,
}

impl Trouble {
    fn failed(error: impl Into<String>, problems: Vec<Problem>) -> Trouble {
        Trouble { digest: String::new(), unavailable: false, error: error.into(), problems }
    }

    fn unavailable(error: impl Into<String>) -> Trouble {
        Trouble { digest: String::new(), unavailable: true, error: error.into(), problems: Vec::new() }
    }
}

impl From<anyhow::Error> for Trouble {
    fn from(e: anyhow::Error) -> Trouble {
        Trouble::failed(format!("{e:#}"), Vec::new())
    }
}

impl Renderer {
    /// The renderer of the project at `dir`, built with the `idealyst` on
    /// `PATH`.
    pub fn new(dir: PathBuf) -> Renderer {
        Renderer::with_command(dir, COMMAND.into())
    }

    /// The same, built with `command`: a name to find on `PATH`, or a path.
    pub fn with_command(dir: PathBuf, command: PathBuf) -> Renderer {
        Renderer(Arc::new(Shared { dir, command, opened: Once::new(), state: Mutex::default(), revision: AtomicU64::new(0) }))
    }

    /// The state, once the builds of earlier runs have been read. That asks
    /// cargo where the target directory is.
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.opened.call_once(|| {
            if let Ok(dir) = Project::find_renderers(&self.0.dir) {
                self.lock().builds = finished(&dir);
            }
        });
        self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Goes up when a build starts or ends.
    pub fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }

    /// Build the project as `read` found it, unless a build is running.
    pub fn request(&self, read: &Snapshot) {
        let mut state = self.state();
        if !state.running {
            self.start(&mut state, &read.compiled);
        }
    }

    /// Build again when the newest build is of another digest than `read`'s.
    /// The caller calls it only while something draws with this renderer.
    pub fn follow(&self, read: &Snapshot) {
        let mut state = self.state();
        let digest = &read.compiled.digest;
        let moved = state.builds.last().is_some_and(|b| b.made.digest != *digest);
        if moved && !state.running && state.attempted.as_ref() != Some(digest) {
            self.start(&mut state, &read.compiled);
        }
    }

    fn start(&self, state: &mut State, compiled: &CompiledText) {
        state.running = true;
        state.attempted = Some(compiled.digest.clone());
        let (renderer, of) = (self.clone(), compiled.clone());
        let spawned = std::thread::Builder::new().name("design-renderer".into()).spawn(move || {
            let built = build(&renderer.0.dir, &renderer.0.command, &of);
            renderer.end(&of.digest, built);
        });
        if let Err(e) = spawned {
            state.running = false;
            state.trouble = Some(Trouble { digest: compiled.digest.clone(), ..Trouble::failed(format!("start the build: {e}"), Vec::new()) });
        }
        self.0.revision.fetch_add(1, Ordering::Release);
    }

    fn end(&self, digest: &str, built: Result<Build, Trouble>) {
        let mut state = self.lock();
        state.running = false;
        match built {
            Ok(build) => {
                state.trouble = None;
                state.builds.push(build);
                let old = state.builds.len().saturating_sub(KEPT);
                for old in state.builds.drain(..old) {
                    let _ = std::fs::remove_dir_all(old.dir);
                }
            }
            Err(trouble) => {
                tracing::warn!("the project renderer wasn't built: {}", trouble.error);
                state.trouble = Some(Trouble { digest: digest.to_owned(), ..trouble });
            }
        }
        self.0.revision.fetch_add(1, Ordering::Release);
    }

    /// The `renderer` event's data (S-11), without its `natives`. `read` is
    /// the project's source now, `None` for a folder that isn't a Cargo
    /// project, which has no renderer of its own.
    pub fn status(&self, read: Option<&Snapshot>) -> Json {
        let Some(read) = read else { return describe("none", None, true, None, &[]) };
        let state = self.state();
        let now = &read.compiled;
        let newest = state.builds.last();
        let current = newest.is_some_and(|b| b.made.digest == now.digest);
        let trouble = state.trouble.as_ref().filter(|t| t.unavailable || t.digest == now.digest || !current);
        let word = match trouble {
            _ if state.running => "building",
            Some(t) if t.unavailable => "unavailable",
            Some(_) => "failed",
            None if current => "ready",
            None if newest.is_some() => "behind",
            None => "none",
        };
        let old = newest.map(|b| b.made.old_inside(now)).unwrap_or_default();
        describe(word, newest.map(|b| b.id.as_str()), newest.is_none(), trouble.filter(|_| !state.running), &old)
    }

    /// Every component the newest build can draw, as `module::path::Name`.
    pub fn previews(&self) -> Vec<String> {
        self.state().builds.last().map(|b| b.made.previews.clone()).unwrap_or_default()
    }

    /// The directory of the finished build `id`.
    pub fn directory(&self, id: &str) -> Option<PathBuf> {
        let state = self.state();
        let build = state.builds.iter().find(|b| b.id == id)?;
        build.dir.canonicalize().ok()
    }
}

fn describe(state: &str, id: Option<&str>, first: bool, trouble: Option<&Trouble>, old_inside: &[Json]) -> Json {
    json!({
        "state": state,
        "id": id,
        "first": first,
        "error": trouble.map(|t| &t.error),
        "problems": trouble.map(|t| t.problems.as_slice()).unwrap_or_default(),
        "old_inside": old_inside,
    })
}

impl Made {
    /// The hand-written components that hold a declarative one as it was when
    /// this was built, where it has changed since (BR-12).
    fn old_inside(&self, now: &CompiledText) -> Vec<Json> {
        let changed = |name: &&String| now.data.get(*name).is_some_and(|hash| self.data.get(*name) != Some(hash));
        let old = self.placed_by.iter().filter(|(name, _)| changed(name));
        old.flat_map(|(name, holders)| holders.iter().map(move |holder| json!({"component": holder, "holds": name}))).collect()
    }
}

/// The renderer's page for the build in `dir`: the page the CLI wrote, with
/// its files found beside it and [`PAGE_HEAD`] first in its head. Made as it
/// is served, so every build has the policy this server has.
pub fn page(dir: &Path) -> std::io::Result<String> {
    let html = std::fs::read_to_string(dir.join("index.html"))?;
    let here = html.replace("<base href=\"/\"", "<base href=\"./\"").replace("\"/pkg/", "\"./pkg/");
    Ok(here.replacen("<head>", &format!("<head>{PAGE_HEAD}"), 1))
}

/// The finished builds under `dir`, the newest last.
fn finished(dir: &Path) -> Vec<Build> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found: Vec<(u128, Build)> = entries
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok().filter(|n| !n.starts_with('.'))?;
            let at = id.rsplit_once('-')?.1.parse().ok()?;
            let made = serde_json::from_slice(&std::fs::read(entry.path().join(RECORD)).ok()?).ok()?;
            Some((at, Build { id, dir: entry.path(), made }))
        })
        .collect();
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, build)| build).collect()
}

/// Build the renderer of the project at `dir`. `compiled` was read before
/// this, so an edit cargo sees and it doesn't costs one more build, never a
/// drawing that is quietly old.
fn build(dir: &Path, command: &Path, compiled: &CompiledText) -> Result<Build, Trouble> {
    let command = on_path(command).ok_or_else(|| {
        Trouble::unavailable(format!("The `{}` command isn't on this server's PATH. Install it: {INSTALL_COMMAND}", command.display()))
    })?;
    // Read again each time: the framework it builds against can have changed.
    let project = Project::discover(dir)?;
    write_studio(&project)?;
    let builds = project.renderers_dir();
    std::fs::create_dir_all(&builds).context("make the renderers' directory")?;
    remove_abandoned(&builds);
    let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
    let staging = builds.join(format!("{STAGING}{at}"));
    let events = tempfile::NamedTempFile::new().context("a file for the build's events")?;
    let built = run(&project, &command, &staging, events.path()).and_then(|()| {
        let made = Made {
            digest: compiled.digest.clone(),
            data: compiled.data.clone(),
            placed_by: compiled.placed_by.clone(),
            previews: previews_in(&staging.join("pkg"))?,
        };
        std::fs::write(staging.join(RECORD), json!(made).to_string()).context("record the build")?;
        let id = format!("{}-{at}", compiled.digest.get(..ID_DIGEST).unwrap_or(&compiled.digest));
        let dir = builds.join(&id);
        std::fs::rename(&staging, &dir).with_context(|| format!("move the build to {}", dir.display()))?;
        Ok(Build { id, dir, made })
    });
    if built.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    built
}

/// Run the CLI in the generated crate, its output in `staging`.
fn run(project: &Project, command: &Path, staging: &Path, events: &Path) -> Result<(), Trouble> {
    // The person is working on this machine while it runs.
    let mut cli = if cfg!(unix) {
        let mut nice = Command::new("nice");
        nice.args(["-n", "19"]).arg(command);
        nice
    } else {
        Command::new(command)
    };
    let out = cli
        // One module, since every frame loads all of it, with no debug info:
        // nobody steps through it, and it is most of the size.
        .args(["build", "--web", "--no-split", "--debuginfo", "none", "--events-file"])
        .arg(events)
        .arg("--out-dir")
        .arg(staging)
        .arg(".")
        .current_dir(project.studio_dir())
        // This process's own streams carry the MCP protocol.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("run {}", command.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let events = std::fs::read_to_string(events).unwrap_or_default();
    let no_target = |text: &str| text.contains(WEB_TARGET) && text.contains("may not be installed");
    if no_target(&stderr) || no_target(&events) {
        return Err(Trouble::unavailable(format!("Rust's web target isn't installed. Install it: rustup target add {WEB_TARGET}")));
    }
    let problems = problems(&events, &project.dir);
    Err(match problems.is_empty() {
        true => Trouble::failed(build_errors(&stderr), problems),
        false => Trouble::failed("The project doesn't compile for the web.", problems),
    })
}

/// The compiler's errors in a build's `events` (a JSON object a line), as the
/// check's findings are (S-4), each once. A file under `dir` is named from it.
fn problems(events: &str, dir: &Path) -> Vec<Problem> {
    let mut found: Vec<Problem> = Vec::new();
    for event in events.lines().filter_map(|l| serde_json::from_str::<Json>(l).ok()) {
        let d = &event["diagnostic"];
        if event["type"] != "diagnostic" || d["level"] != "error" {
            continue;
        }
        let file = d["file"].as_str().unwrap_or_default();
        let at = |key: &str| d[key].as_u64().map(|n| n as usize);
        let problem = Problem {
            line: at("line"),
            col: at("column"),
            ..Problem::file_error(
                d["code"].as_str().unwrap_or("rustc"),
                &Path::new(file).strip_prefix(dir).map_or(file.to_owned(), |f| f.display().to_string()),
                d["message"].as_str().unwrap_or_default(),
            )
        };
        if !found.contains(&problem) {
            found.push(problem);
        }
    }
    found
}

/// Write the generated crate, with the project's lockfile and cargo config.
fn write_studio(project: &Project) -> Result<()> {
    let dir = project.studio_dir();
    std::fs::create_dir_all(dir.join("src"))?;
    write_if_changed(&dir.join("Cargo.toml"), &project.studio_manifest())?;
    write_if_changed(&dir.join("src/lib.rs"), &project.studio_lib())?;
    write_if_changed(&dir.join("src/main.rs"), &project.studio_main())?;
    let own = dir.join(".cargo/config.toml");
    match cargo_config(&project.dir, &dir) {
        Some(config) => {
            std::fs::create_dir_all(dir.join(".cargo"))?;
            write_if_changed(&own, &std::fs::read_to_string(&config).with_context(|| format!("read {}", config.display()))?)?;
        }
        None if own.exists() => std::fs::remove_file(own)?,
        None => {}
    }
    copy_lock(project, &dir)
}

/// The cargo config a build in `project` reads and one in `generated` would
/// not: cargo looks in the working directory and up. It is where an
/// `idealyst new` app names the `idealyst` registry.
fn cargo_config(project: &Path, generated: &Path) -> Option<PathBuf> {
    let mut above = project.ancestors().filter(|dir| !generated.starts_with(dir));
    above.find_map(|dir| ["config.toml", "config"].map(|f| dir.join(".cargo").join(f)).into_iter().find(|f| f.is_file()))
}

/// Remove what a server that stopped during a build left.
fn remove_abandoned(builds: &Path) {
    for entry in std::fs::read_dir(builds).into_iter().flatten().flatten() {
        let old = || entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > ABANDONED);
        if entry.file_name().to_string_lossy().starts_with(STAGING) && old() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// `command` as a file to run: itself when it names a directory, else the
/// first of that name on `PATH`.
fn on_path(command: &Path) -> Option<PathBuf> {
    let name = command.with_extension(std::env::consts::EXE_EXTENSION);
    if command.components().count() > 1 {
        return [command.to_owned(), name].into_iter().find(|c| c.is_file());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(&name)).find(|c| c.is_file())
}

/// The components whose previews the modules in `pkg` export: what the
/// renderer can draw, whatever the source says it could.
fn previews_in(pkg: &Path) -> Result<Vec<String>> {
    let mut found = BTreeSet::new();
    for entry in std::fs::read_dir(pkg).context("the build has no pkg directory")?.flatten() {
        if entry.path().extension().is_some_and(|e| e == "wasm") {
            let names = exports(&std::fs::read(entry.path())?).with_context(|| format!("{} isn't a wasm module", entry.path().display()))?;
            let tables = names.iter().filter_map(|n| n.strip_prefix(PREVIEW_EXPORT)?.split_once("__"));
            found.extend(tables.map(|(_, path)| path.to_owned()));
        }
    }
    Ok(found.into_iter().collect())
}

/// The names in a wasm module's export section; `None` when it isn't one.
fn exports(wasm: &[u8]) -> Option<Vec<String>> {
    const HEADER: usize = 8;
    const EXPORTS: u8 = 7;
    /// An unsigned LEB128 number at `at`, which moves past it.
    fn number(bytes: &[u8], at: &mut usize) -> Option<usize> {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = *bytes.get(*at)?;
            *at += 1;
            value |= u64::from(byte & 127).checked_shl(shift)?;
            if byte < 128 {
                return usize::try_from(value).ok();
            }
            shift += 7;
        }
    }
    let mut names = Vec::new();
    let mut at = wasm.starts_with(b"\0asm").then_some(HEADER)?;
    while let Some(&section) = wasm.get(at) {
        at += 1;
        let size = number(wasm, &mut at)?;
        let end = at.checked_add(size)?;
        if section == EXPORTS {
            for _ in 0..number(wasm, &mut at)? {
                let length = number(wasm, &mut at)?;
                let after = at.checked_add(length)?;
                names.push(String::from_utf8(wasm.get(at..after)?.to_vec()).ok()?);
                // Past the export's kind.
                at = after + 1;
                number(wasm, &mut at)?;
            }
        }
        at = end;
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module whose export section has `names`.
    fn module(names: &[&str]) -> Vec<u8> {
        let mut body = vec![names.len() as u8];
        for name in names {
            // Two bytes of LEB128, which a real path's length often takes.
            body.extend([(name.len() & 127) as u8 | 128, (name.len() >> 7) as u8]);
            body.extend(name.as_bytes());
            body.extend([0, 1]);
        }
        // A type section to skip, then the exports.
        let mut wasm = b"\0asm\x01\0\0\0\x01\x01\0\x07".to_vec();
        wasm.extend([(body.len() & 127) as u8 | 128, (body.len() >> 7) as u8]);
        wasm.extend(body);
        wasm
    }

    #[test]
    fn the_catalog_is_read_from_the_modules_exports() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["memory", "__idealyst_table_preview__0a1b__my_app::charts::Sales__Chart", "__idealyst_table_asset__0a1b__x"];
        std::fs::write(dir.path().join("app_bg.wasm"), module(&names)).unwrap();
        std::fs::write(dir.path().join("app.js"), "init()").unwrap();
        assert_eq!(previews_in(dir.path()).unwrap(), ["my_app::charts::Sales__Chart"]);
        assert_eq!(exports(b"not a module"), None);
        let cut = module(&names);
        assert_eq!(exports(&cut[..cut.len() - 4]), None, "a module cut short has no catalog, and doesn't panic");
    }

    /// The compiler's record names the file by its full path, and repeats an
    /// error it finds in two passes.
    #[test]
    fn a_builds_errors_are_records_with_their_places() {
        let error = |file: &str, message: &str| {
            json!({"type": "diagnostic", "diagnostic": {"level": "error", "code": "E0308", "message": message, "file": file, "line": 18, "column": 22}}).to_string()
        };
        let warning = json!({"type": "diagnostic", "diagnostic": {"level": "warning", "message": "unused", "file": "/w/app/src/lib.rs"}}).to_string();
        let linker = json!({"type": "diagnostic", "diagnostic": {"level": "error", "message": "linking failed", "file": null}}).to_string();
        let own = error("/w/app/src/lib.rs", "mismatched types");
        let events = [r#"{"type":"log","line":"x"}"#, &warning, &own, &own, &error("/w/kit/src/lib.rs", "no"), &linker, "cut sh"].join("\n");
        let found = problems(&events, Path::new("/w/app"));
        let brief: Vec<_> = found.iter().map(|p| (p.rule.as_str(), p.file.as_str(), p.line, p.col, p.message.as_str())).collect();
        assert_eq!(
            brief,
            [
                ("E0308", "src/lib.rs", Some(18), Some(22), "mismatched types"),
                ("E0308", "/w/kit/src/lib.rs", Some(18), Some(22), "no"),
                ("rustc", "", None, None, "linking failed"),
            ]
        );
    }

    /// The generated crate sits in the target directory, where cargo doesn't
    /// see a config beside the project: a framework from the registry then
    /// had no registry to come from.
    #[test]
    fn the_projects_cargo_config_is_copied_when_the_generated_crate_cannot_see_it() {
        let dir = tempfile::tempdir().unwrap();
        let (workspace, app) = (dir.path().join("w"), dir.path().join("w/app"));
        let generated = workspace.join("target/idealyst/app/design/studio");
        let config = |at: &Path| {
            std::fs::create_dir_all(at.join(".cargo")).unwrap();
            std::fs::write(at.join(".cargo/config.toml"), "").unwrap();
            at.join(".cargo/config.toml")
        };
        std::fs::create_dir_all(&app).unwrap();
        config(&workspace);
        assert_eq!(cargo_config(&app, &generated), None, "cargo finds the workspace's by itself");
        let own = config(&app);
        assert_eq!(cargo_config(&app, &generated), Some(own));
    }

    /// The copy a build holds is old once the declarative one's own hash
    /// moved, whatever the digest does (BR-12).
    #[test]
    fn a_component_with_an_older_copy_inside_is_named() {
        let text = |badge: &str| CompiledText {
            data: BTreeMap::from([("Badge".into(), badge.into()), ("Panel".into(), "1".into())]),
            placed_by: BTreeMap::from([("Badge".into(), BTreeSet::from(["Chart".into(), "Meter".into()]))]),
            ..CompiledText::default()
        };
        let built = text("1");
        let made = Made { digest: String::new(), data: built.data.clone(), placed_by: built.placed_by.clone(), previews: Vec::new() };
        assert_eq!(made.old_inside(&built), Vec::<Json>::new());
        assert_eq!(made.old_inside(&text("2")), [json!({"component": "Chart", "holds": "Badge"}), json!({"component": "Meter", "holds": "Badge"})]);
    }

    #[test]
    fn the_page_is_the_builds_own_with_the_stock_pages_head() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            "<html><head><base href=\"/\" /></head><script type=\"module\">import init from \"/pkg/app.js\"</script></html>",
        )
        .unwrap();
        let page = page(dir.path()).unwrap();
        assert!(page.starts_with(&format!("<html><head>{PAGE_HEAD}")), "the policy comes before anything it governs: {page}");
        assert!(page.contains("<base href=\"./\"") && page.contains("\"./pkg/app.js\""), "{page}");
        assert!(PAGE_HEAD.contains("Content-Security-Policy") && PAGE_HEAD.contains("./frame.js"));
    }
}
