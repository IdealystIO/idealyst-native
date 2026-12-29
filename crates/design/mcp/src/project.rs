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
        let start = start.canonicalize().with_context(|| format!("no directory {}", start.display()))?;
        let dir = start
            .ancestors()
            .find(|d| std::fs::read_to_string(d.join("Cargo.toml")).is_ok_and(|t| t.contains("[package]")))
            .with_context(|| format!("no crate at or above {}", start.display()))?
            .to_path_buf();
        const MCP_ENV_HINT: &str =
            "Set CARGO_HOME and RUSTUP_HOME to your toolchain directories in the client's MCP server environment, and make sure PATH includes cargo.";
        let out = cargo_in(&dir)
            .args(["metadata", "--format-version", "1", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .output()
            .with_context(|| format!("could not run cargo metadata. {MCP_ENV_HINT}"))?;
        if !out.status.success() {
            bail!("cargo metadata failed ({}):\n{}\n{MCP_ENV_HINT}", out.status, String::from_utf8_lossy(&out.stderr).trim_end());
        }
        let meta: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        Self::from_metadata(&dir, &meta)
    }

    fn from_metadata(dir: &Path, meta: &serde_json::Value) -> Result<Project> {
        let manifest = dir.join("Cargo.toml");
        let packages = meta["packages"].as_array().context("cargo metadata has no packages")?;
        let own = packages
            .iter()
            .find(|p| p["manifest_path"].as_str().is_some_and(|m| Path::new(m) == manifest))
            .context("the crate isn't in its own cargo metadata")?;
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
            // No `brand.rs` yet: previews show idea-ui's light theme. The
            // app has none until it installs one ([`theme_install_gap`]).
            "design_host_default_theme".to_string()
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
        let install = if self.install_theme == "design_host_default_theme" {
            "|| idea_ui::install_idea_theme(idea_ui::light_theme())".to_string()
        } else {
            self.install_theme.clone()
        };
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

/// What the app at `dir` is missing to look like its previews, if
/// anything: previews install `brand::install` (or idea-ui's light theme
/// when there is no `src/brand.rs`), but the app draws only what its own
/// code installs. Without an install, idea-ui components draw their token
/// fallbacks, follow no colour scheme, and an `Icon` with a `tone` panics
/// reading the theme. Read from the source each time: the app changes
/// between checks.
pub fn theme_install_gap(dir: &Path) -> Option<String> {
    const INSTALLS: &[&str] = &["install_idea_theme", "install_theme(", "install_themes(", "set_idea_theme(", "brand::install("];
    let src = dir.join("src");
    let brand = src.join("brand.rs");
    let mut files = Vec::new();
    let mut stack = vec![src.clone()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") && path != brand {
                files.push(path);
            }
        }
    }
    let installs = files.iter().any(|f| {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        text.lines().map(|l| l.split("//").next().unwrap_or("")).any(|code| INSTALLS.iter().any(|i| code.contains(i)))
    });
    if installs {
        return None;
    }
    let has_brand = std::fs::read_to_string(&brand).is_ok_and(|t| t.contains("pub fn install()"));
    Some(if has_brand {
        "src/brand.rs defines `install()`, but nothing calls it, so the app runs with no theme while previews use it. \
         Call `crate::brand::install();` first in `app()`, before any idea-ui component renders."
            .to_string()
    } else {
        "The app never installs a theme. Previews use idea-ui's light theme, but the app draws the kit's token \
         fallbacks, follows no colour scheme, and a toned `Icon` panics. Put the theme in src/brand.rs \
         (`pub fn install() { idea_ui::install_idea_theme(idea_ui::light_theme()); }`, with the brand's tokens there), \
         declare `mod brand;` in src/lib.rs, and call `crate::brand::install();` first in `app()`."
            .to_string()
    })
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

    /// The design arena's app rendered the generated screen with no theme
    /// installed: previews showed idea-ui's light theme, and nothing said
    /// the app had none.
    #[test]
    fn regression_an_app_that_never_installs_a_theme_is_told() {
        let root = std::env::temp_dir().join(format!("design-mcp-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("src/lib.rs", "mod app;\npub mod design;\n");
        write("src/app.rs", "// install_idea_theme(light_theme()) is in a comment only\npub fn app() -> Element { ui! { SettingsScreen() } }\n");
        write("src/design/mod.rs", "pub mod settings_screen;\n");
        let gap = theme_install_gap(&root).expect("no install anywhere");
        assert!(gap.contains("never installs a theme"), "{gap}");

        write("src/brand.rs", "pub fn install() {\n    idea_ui::install_idea_theme(idea_ui::light_theme());\n}\n");
        let gap = theme_install_gap(&root).expect("brand.rs alone installs nothing");
        assert!(gap.contains("nothing calls it"), "{gap}");

        write("src/app.rs", "pub fn app() -> Element {\n    crate::brand::install();\n    ui! { SettingsScreen() }\n}\n");
        assert_eq!(theme_install_gap(&root), None);

        write("src/app.rs", "pub fn app() -> Element {\n    install_idea_theme(light_theme());\n    ui! { SettingsScreen() }\n}\n");
        assert_eq!(theme_install_gap(&root), None, "an install without brand.rs counts too");
        std::fs::remove_dir_all(&root).ok();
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
    fn a_registry_project_takes_the_host_from_the_registry() {
        let p = Project::from_metadata(Path::new("/w/app"), &meta(serde_json::json!("sparse+https://crates.idealyst.io/"))).unwrap();
        assert_eq!(p.framework, Framework::Registry("13.1.0".into()));
        assert!(p.host_manifest().contains("registry = \"idealyst\", package = \"design-host\""));
    }
}
