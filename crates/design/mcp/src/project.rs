//! The project a server designs for: its crate, the framework checkout it
//! builds against, and where its theme install lives.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

/// `cargo`, run from `dir`. Cargo reads `.cargo/config.toml` from the
/// working directory up, not from the manifest's, and an `idealyst new`
/// app defines the `idealyst` registry there: run from anywhere else,
/// every framework manifest fails to parse.
pub fn cargo_in(dir: &Path) -> Command {
    let mut cargo = Command::new("cargo");
    cargo.current_dir(dir);
    cargo
}

/// A library target's kinds in cargo metadata: `lib`, or the crate types
/// it names (`idealyst new` writes `crate-type = ["rlib"]`, listed as
/// `rlib`).
const LIB_KINDS: &[&str] = &["lib", "rlib", "dylib", "cdylib", "staticlib"];

/// A project crate that builds idealyst UI.
#[derive(Clone, Debug)]
pub struct Project {
    /// The crate's directory.
    pub dir: PathBuf,
    /// Its package name (`settings-demo`).
    pub package: String,
    /// Its library's crate name (`settings_demo`).
    pub lib: String,
    /// Its workspace's target directory.
    pub target: PathBuf,
    /// Its workspace's `Cargo.lock`, if any.
    pub lock: Option<PathBuf>,
    /// The `runtime-core` it builds against: a checkout path, or a registry
    /// version.
    pub framework: Framework,
    /// The theme install a preview runs (`settings_demo::brand::install`).
    pub install_theme: String,
    /// The crate its code imports the framework's author surface from:
    /// `idealyst` when it depends on that directly (an `idealyst new`
    /// app), else `runtime_core`. Generated code must name a crate the
    /// project actually depends on.
    pub surface: String,
    /// The crates its `Cargo.toml` names otherwise than they name
    /// themselves (`(name in the app, crate)`): `ui = { package =
    /// "idea-ui" }` is `("ui", "idea_ui")`. A design names a component by
    /// the app's name for its crate (§5.5).
    pub renames: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Framework {
    /// A framework checkout (the repo root holding `crates/`).
    Path(PathBuf),
    /// The `idealyst` registry, at this `runtime-core` version.
    Registry(String),
}

impl Project {
    /// The project at or above `start`: the nearest `Cargo.toml` with a
    /// `[package]` that depends on `runtime-core`.
    pub fn discover(start: &Path) -> Result<Project> {
        let dir = crate_dir(start)?;
        Self::from_metadata(&dir, &metadata(&dir, &[])?)
    }

    /// Where the finished renderer builds of the project at or above `start`
    /// are ([`Self::renderers_dir`]). Cargo resolves no dependency for it, so
    /// it answers at once, and while another cargo holds the package cache.
    pub fn find_renderers(start: &Path) -> Result<PathBuf> {
        let dir = crate_dir(start)?;
        let meta = metadata(&dir, &["--no-deps"])?;
        let own = own_package(&dir, &meta)?;
        Ok(renderers_in(Path::new(meta["target_directory"].as_str().unwrap_or_default()), own["name"].as_str().unwrap_or_default()))
    }

    fn from_metadata(dir: &Path, meta: &serde_json::Value) -> Result<Project> {
        let packages = meta["packages"].as_array().context("cargo metadata has no packages")?;
        let own = own_package(dir, meta)?;
        let package = own["name"].as_str().unwrap_or_default().to_string();
        let lib = own["targets"]
            .as_array()
            .and_then(|t| t.iter().find(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| LIB_KINDS.iter().any(|l| k == *l)))))
            .and_then(|t| t["name"].as_str())
            .map(|n| n.replace('-', "_"))
            .with_context(|| format!("`{package}` has no library target: the design host links the project as a library"))?;
        let core = packages
            .iter()
            .find(|p| p["name"] == "runtime-core")
            .context("the project doesn't depend on runtime-core")?;
        let framework = match core["source"].as_str() {
            None => {
                let m = PathBuf::from(core["manifest_path"].as_str().unwrap_or_default());
                // crates/runtime/core/Cargo.toml → the checkout root.
                let root = m.ancestors().nth(4).context("runtime-core's checkout root")?.to_path_buf();
                Framework::Path(root)
            }
            Some(_) => Framework::Registry(core["version"].as_str().unwrap_or_default().to_string()),
        };
        let workspace = PathBuf::from(meta["workspace_root"].as_str().unwrap_or_default());
        let lock = Some(workspace.join("Cargo.lock")).filter(|l| l.is_file());
        let target = PathBuf::from(meta["target_directory"].as_str().unwrap_or_default());
        let brand = dir.join("src/brand.rs");
        let install_theme = if std::fs::read_to_string(&brand).is_ok_and(|t| t.contains("pub fn install()")) {
            format!("{lib}::brand::install")
        } else {
            // No `brand.rs` yet: previews show idea-ui's light theme to the
            // native components a design places.
            NO_BRAND.to_string()
        };
        let depends_on_idealyst =
            own["dependencies"].as_array().is_some_and(|deps| deps.iter().any(|d| d["name"] == "idealyst" && d["kind"].is_null()));
        let surface = if depends_on_idealyst { "idealyst" } else { "runtime_core" }.to_string();
        let renames = renames(meta, &own["id"]);
        Ok(Project { dir: dir.to_path_buf(), package, lib, target, lock, framework, install_theme, surface, renames })
    }

    /// [`Self::renames`] the other way round, for a
    /// [`design_model::Vocabulary`]: crate → the app's name.
    pub fn app_names(&self) -> std::collections::BTreeMap<String, String> {
        self.renames.iter().map(|(app, krate)| (krate.clone(), app.clone())).collect()
    }

    /// Where this project's preview host crate is generated.
    pub fn host_dir(&self) -> PathBuf {
        self.target.join("idealyst").join(&self.package).join("design").join("host")
    }

    /// Where this project's renderer crate is generated, and where its
    /// finished builds are kept ([`crate::renderer`]).
    pub fn studio_dir(&self) -> PathBuf {
        self.target.join("idealyst").join(&self.package).join("design").join("studio")
    }

    pub fn renderers_dir(&self) -> PathBuf {
        renderers_in(&self.target, &self.package)
    }

    /// Where previews are written.
    pub fn preview_dir(&self) -> PathBuf {
        self.target.join("idealyst").join(&self.package).join("design").join("previews")
    }

    /// A framework crate as a dependency line value.
    fn dep(&self, crate_dir: &str, name: &str, features: &[&str]) -> String {
        let features = if features.is_empty() {
            String::new()
        } else {
            format!(", features = [{}]", features.iter().map(|f| format!("{f:?}")).collect::<Vec<_>>().join(", "))
        };
        match &self.framework {
            Framework::Path(root) => format!("{{ path = {:?}{features} }}", root.join(crate_dir).display().to_string()),
            Framework::Registry(_) => format!("{{ version = \"*\", registry = \"idealyst\", package = {name:?}{features} }}"),
        }
    }

    /// The host crate's `Cargo.toml`.
    pub fn host_manifest(&self) -> String {
        format!(
            "# Generated by design-mcp: the preview host for `{package}`. Rewritten on each build.\n\
             [package]\nname = \"{package}-design-host\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n\
             # Its own workspace: it is built inside the project's target directory.\n[workspace]\n\n\
             [dependencies]\n{lib} = {{ path = {project:?}, package = {package:?} }}\n\
             design-host = {host}\nruntime-core = {core}\nidea-ui = {ui}\nidea-ui-layout = {layout}\n",
            package = self.package,
            lib = self.lib,
            project = self.dir.display().to_string(),
            host = self.dep("crates/design/host", "design-host", &[]),
            core = self.dep("crates/runtime/core", "runtime-core", &["previews"]),
            ui = self.dep("crates/ui/idea-ui", "idea-ui", &[]),
            layout = self.dep("crates/ui/idea-ui-layout", "idea-ui-layout", &["previews"]),
        )
    }

    /// The host's `main.rs`: link the project and the kit (a crate nothing
    /// references would drop its registrations), then serve.
    pub fn host_main(&self) -> String {
        let install = self.install();
        let renames = if self.renames.is_empty() {
            String::new()
        } else {
            let pairs: Vec<String> = self.renames.iter().map(|(app, krate)| format!("({app:?}, {krate:?})")).collect();
            format!("design_host::rename_crates(&[{}]);\n    ", pairs.join(", "))
        };
        format!(
            "// Generated by design-mcp. Rewritten on each build.\n\
             use idea_ui as _;\nuse idea_ui_layout as _;\nuse {lib} as _;\n\n\
             fn main() {{\n    {renames}design_host::serve(design_host::HostConfig {{\n        project: {lib:?},\n        \
             install_theme: {install},\n        root: {root:?},\n    }});\n}}\n",
            lib = self.lib,
            root = self.dir.display().to_string(),
        )
    }

    /// The renderer crate's `Cargo.toml`: an app for the web alone.
    pub fn studio_manifest(&self) -> String {
        let ident: String = self.package.chars().filter(char::is_ascii_alphanumeric).collect();
        let ui = match self.has_brand() {
            true => String::new(),
            false => format!("idea-ui = {}\n", self.dep("crates/ui/idea-ui", "idea-ui", &[])),
        };
        format!(
            "# Generated by design-mcp: the design studio's renderer with `{package}` linked. Rewritten on each build.\n\
             [package]\nname = \"{package}-design-studio\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n\
             # Its own workspace: it is built inside the project's target directory.\n[workspace]\n\n\
             [lib]\ncrate-type = [\"rlib\"]\n\n\
             [package.metadata.idealyst.app]\nname = \"{package} design\"\nbundle_id = \"io.idealyst.designstudio.{ident}\"\ntargets = [\"web\"]\n\n\
             [dependencies]\n{lib} = {{ path = {project:?}, package = {package:?} }}\n\
             design-preview = {preview}\nidealyst = {idealyst}\n{ui}",
            package = self.package,
            lib = self.lib,
            project = self.dir.display().to_string(),
            preview = self.dep("crates/design/preview", "design-preview", &[]),
            idealyst = self.dep("crates/idealyst", "idealyst", &[]),
        )
    }

    /// The renderer crate's `lib.rs`: link the project (a crate nothing
    /// references would drop its registrations), install its theme and draw.
    /// A project that is an app hands on its scene extensions, so its custom
    /// primitives draw.
    pub fn studio_lib(&self) -> String {
        let install = self.install();
        let (registry, extensions) = match self.is_app() {
            true => ("registry", format!("\n    {}::register_scene_extensions(registry);\n", self.lib)),
            false => ("_", String::new()),
        };
        format!(
            "// Generated by design-mcp. Rewritten on each build.\n\
             use {lib} as _;\n\n\
             pub fn app() -> idealyst::Element {{\n    design_preview::app_with({install})\n}}\n\n\
             pub fn register_scene_extensions<H: idealyst::AllCaps + 'static>({registry}: &mut idealyst::Registry<H>) {{{extensions}}}\n",
            lib = self.lib,
        )
    }

    pub fn studio_main(&self) -> String {
        format!("// Generated by design-mcp. Rewritten on each build.\nidealyst::entry!({}_design_studio);\n", self.package.replace('-', "_"))
    }

    fn has_brand(&self) -> bool {
        self.install_theme != NO_BRAND
    }

    /// The theme install as an expression of the generated crate.
    fn install(&self) -> String {
        match self.has_brand() {
            true => self.install_theme.clone(),
            false => "|| idea_ui::install_idea_theme(idea_ui::light_theme())".to_string(),
        }
    }

    /// Whether the project's own binary is an app's, `idealyst::entry!`, whose
    /// library has a `register_scene_extensions`.
    fn is_app(&self) -> bool {
        let main = std::fs::read_to_string(self.dir.join("src/main.rs")).ok().and_then(|text| syn::parse_file(&text).ok());
        let entry = |item: &syn::Item| matches!(item, syn::Item::Macro(m) if m.mac.path.segments.last().is_some_and(|s| s.ident == "entry"));
        main.is_some_and(|file| file.items.iter().any(entry))
    }
}

/// [`Project::install_theme`] of a project with no `brand.rs`.
const NO_BRAND: &str = "design_host_default_theme";

fn renderers_in(target: &Path, package: &str) -> PathBuf {
    target.join("idealyst").join(package).join("design").join("renderers")
}

/// The directory of the crate at or above `start`.
fn crate_dir(start: &Path) -> Result<PathBuf> {
    let start = start.canonicalize().with_context(|| format!("no directory {}", start.display()))?;
    let own = start.ancestors().find(|d| std::fs::read_to_string(d.join("Cargo.toml")).is_ok_and(|t| t.contains("[package]")));
    Ok(own.with_context(|| format!("no crate at or above {}", start.display()))?.to_path_buf())
}

/// `cargo metadata` of the crate in `dir`.
fn metadata(dir: &Path, args: &[&str]) -> Result<serde_json::Value> {
    const MCP_ENV_HINT: &str =
        "Set CARGO_HOME and RUSTUP_HOME to your toolchain directories in the client's MCP server environment, and make sure PATH includes cargo.";
    let out = cargo_in(dir)
        .args(["metadata", "--format-version", "1"])
        .args(args)
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .output()
        .with_context(|| format!("could not run cargo metadata. {MCP_ENV_HINT}"))?;
    if !out.status.success() {
        bail!("cargo metadata failed ({}):\n{}\n{MCP_ENV_HINT}", out.status, String::from_utf8_lossy(&out.stderr).trim_end());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

/// The package of the crate in `dir`, from its metadata.
fn own_package<'a>(dir: &Path, meta: &'a serde_json::Value) -> Result<&'a serde_json::Value> {
    let manifest = dir.join("Cargo.toml");
    let packages = meta["packages"].as_array().context("cargo metadata has no packages")?;
    let own = packages.iter().find(|p| p["manifest_path"].as_str().is_some_and(|m| Path::new(m) == manifest));
    own.context("the crate isn't in its own cargo metadata")
}

/// The renamed normal dependencies of the package `own`, as cargo resolved
/// them: each dependency's name in the app's code against its library's own
/// crate name, where the two differ.
fn renames(meta: &serde_json::Value, own: &serde_json::Value) -> std::collections::BTreeMap<String, String> {
    let lib_of = |id: &serde_json::Value| {
        meta["packages"].as_array()?.iter().find(|p| &p["id"] == id)?["targets"]
            .as_array()?
            .iter()
            .find(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| LIB_KINDS.iter().any(|l| k == *l) || k == "proc-macro")))?["name"]
            .as_str()
            .map(|n| n.replace('-', "_"))
    };
    let Some(node) = meta["resolve"]["nodes"].as_array().and_then(|n| n.iter().find(|n| &n["id"] == own)) else {
        return Default::default();
    };
    node["deps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["dep_kinds"].as_array().is_none_or(|k| k.iter().any(|k| k["kind"].is_null())))
        .filter_map(|d| {
            let name = d["name"].as_str()?.to_string();
            let krate = lib_of(&d["pkg"])?;
            (name != krate).then_some((name, krate))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(core_source: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "workspace_root": "/w",
            "target_directory": "/w/target",
            "packages": [
                {"name": "settings-demo", "manifest_path": "/w/app/Cargo.toml", "source": null,
                 "targets": [{"kind": ["lib"], "name": "settings-demo"}],
                 "dependencies": [{"name": "runtime-core", "kind": null}]},
                {"name": "made-by-new", "manifest_path": "/w/new/Cargo.toml", "source": null,
                 "targets": [{"kind": ["rlib"], "name": "made_by_new"}, {"kind": ["bin"], "name": "made-by-new"}],
                 "dependencies": [{"name": "idealyst", "kind": null}]},
                {"name": "runtime-core", "version": "13.1.0", "manifest_path": "/fw/crates/runtime/core/Cargo.toml", "source": core_source}
            ]
        })
    }

    #[test]
    fn a_checkout_project_builds_its_host_against_the_same_checkout() {
        let p = Project::from_metadata(Path::new("/w/app"), &meta(serde_json::Value::Null)).unwrap();
        assert_eq!(p.lib, "settings_demo");
        assert_eq!(p.framework, Framework::Path(PathBuf::from("/fw")));
        assert_eq!(p.host_dir(), PathBuf::from("/w/target/idealyst/settings-demo/design/host"));
        let manifest = p.host_manifest();
        assert!(manifest.contains("design-host = { path = \"/fw/crates/design/host\" }"), "{manifest}");
        assert!(manifest.contains("runtime-core = { path = \"/fw/crates/runtime/core\", features = [\"previews\"] }"));
        assert!(manifest.contains("[workspace]"));
        let main = p.host_main();
        assert!(main.contains("use settings_demo as _;") && main.contains("idea_ui::light_theme()"), "{main}");
    }

    /// An `idealyst new` app depends only on `idealyst`, so generated code
    /// that imported `runtime_core` didn't compile there; and its library
    /// wasn't found at all.
    #[test]
    fn regression_an_idealyst_new_app_imports_the_author_surface_from_idealyst() {
        let new_app = Project::from_metadata(Path::new("/w/new"), &meta(serde_json::Value::Null)).unwrap();
        assert_eq!(new_app.surface, "idealyst");
        // Its `crate-type = ["rlib"]` library is listed as kind `rlib`, which
        // read as "no library target".
        assert_eq!(new_app.lib, "made_by_new");
        let direct = Project::from_metadata(Path::new("/w/app"), &meta(serde_json::Value::Null)).unwrap();
        assert_eq!(direct.surface, "runtime_core");
    }

    /// A server started away from the project (`--project <dir>`) ran
    /// cargo where the project's `.cargo/config.toml` isn't seen, so a
    /// framework manifest naming the `idealyst` registry didn't parse.
    #[test]
    fn regression_discover_reads_the_projects_own_cargo_config() {
        let root = std::env::temp_dir().join(format!("design-mcp-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("app/.cargo/config.toml", "[registries.only-here]\nindex = \"sparse+https://example.invalid/index/\"\n");
        write(
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n\
             [dependencies]\ndep = { path = \"../dep\", version = \"0.1.0\", registry = \"only-here\" }\n",
        );
        write("app/src/lib.rs", "");
        write("dep/Cargo.toml", "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        write("dep/src/lib.rs", "");
        // The test runs from this crate's directory, where `only-here`
        // isn't defined; it gets past metadata and stops at the missing
        // runtime-core.
        let err = Project::discover(&root.join("app")).unwrap_err().to_string();
        std::fs::remove_dir_all(&root).ok();
        assert!(err.contains("runtime-core"), "cargo metadata ran outside the project: {err}");
    }

    #[test]
    fn a_renamed_dependency_is_known_by_the_name_the_app_gives_it() {
        let mut m = meta(serde_json::Value::Null);
        m["packages"][0]["id"] = "app".into();
        let packages = m["packages"].as_array_mut().unwrap();
        packages.push(serde_json::json!({"id": "idea-ui", "name": "idea-ui", "targets": [{"kind": ["lib"], "name": "idea_ui"}]}));
        packages.push(serde_json::json!({"id": "plain", "name": "plain", "targets": [{"kind": ["lib"], "name": "plain"}]}));
        m["resolve"] = serde_json::json!({"nodes": [{"id": "app", "deps": [
            {"name": "ui", "pkg": "idea-ui", "dep_kinds": [{"kind": null}]},
            {"name": "plain", "pkg": "plain", "dep_kinds": [{"kind": null}]},
        ]}]});
        let p = Project::from_metadata(Path::new("/w/app"), &m).unwrap();
        assert_eq!(p.renames, std::collections::BTreeMap::from([("ui".to_string(), "idea_ui".to_string())]));
        let main = p.host_main();
        assert!(main.contains("design_host::rename_crates(&[(\"ui\", \"idea_ui\")]);"), "{main}");
    }

    #[test]
    fn the_renderer_crate_links_the_project_and_the_renderer() {
        let dir = tempfile::tempdir().unwrap();
        let p = Project::from_metadata(Path::new("/w/app"), &meta(serde_json::Value::Null)).unwrap();
        let p = Project { dir: dir.path().to_owned(), ..p };
        assert_eq!(p.studio_dir(), PathBuf::from("/w/target/idealyst/settings-demo/design/studio"));
        let manifest = p.studio_manifest();
        assert!(manifest.contains("name = \"settings-demo-design-studio\"") && manifest.contains("[workspace]"), "{manifest}");
        assert!(manifest.contains("design-preview = { path = \"/fw/crates/design/preview\" }"), "{manifest}");
        assert!(manifest.contains("idea-ui = "), "a project with no brand installs the kit's theme: {manifest}");
        assert_eq!(p.studio_main().lines().last(), Some("idealyst::entry!(settings_demo_design_studio);"));
        let lib = p.studio_lib();
        assert!(lib.contains("use settings_demo as _;") && lib.contains("app_with(|| idea_ui::install_idea_theme(idea_ui::light_theme()))"), "{lib}");
        assert!(!lib.contains("settings_demo::register_scene_extensions"), "a library has none: {lib}");

        // An app with a brand hands on its theme and its extensions.
        std::fs::create_dir(dir.path().join("src")).unwrap();
        let p = Project { install_theme: "settings_demo::brand::install".into(), ..p };
        std::fs::write(dir.path().join("src/main.rs"), "// entry!(settings_demo);\nfn main() {}\n").unwrap();
        assert!(!p.studio_lib().contains("settings_demo::register_scene_extensions"), "only a comment names it");
        std::fs::write(dir.path().join("src/main.rs"), "idealyst::entry!(settings_demo);\n").unwrap();
        let lib = p.studio_lib();
        assert!(lib.contains("app_with(settings_demo::brand::install)") && lib.contains("settings_demo::register_scene_extensions(registry);"), "{lib}");
        assert!(!p.studio_manifest().contains("idea-ui"));
    }

    #[test]
    fn a_registry_project_takes_the_host_from_the_registry() {
        let p = Project::from_metadata(Path::new("/w/app"), &meta(serde_json::json!("sparse+https://crates.idealyst.io/"))).unwrap();
        assert_eq!(p.framework, Framework::Registry("13.1.0".into()));
        assert!(p.host_manifest().contains("registry = \"idealyst\", package = \"design-host\""));
        assert!(p.studio_manifest().contains("registry = \"idealyst\", package = \"design-preview\""));
    }
}
