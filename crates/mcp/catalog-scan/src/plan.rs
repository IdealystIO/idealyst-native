//! What a source scan reads, from one `cargo metadata`: a workspace's
//! catalog ([`plan`]), or every crate of a project's dependency graph
//! ([`graph`]).
//!
//! The catalog splits along the workspace boundary: every crate outside
//! the workspace comes from the CLI's compiled dependency extractor, which
//! only has to rebuild when the dependency graph changes; every workspace
//! member is read from source. [`plan`] decides, for a set of project
//! roots:
//!
//! - **which members to scan**: those the projects reach through normal
//!   dependencies and that touch the framework at all (they are, or
//!   reach, one of [`FRAMEWORK_PACKAGES`]), each with its root file and the features a
//!   catalog build compiles it with — what its `#[cfg(feature = …)]`s
//!   are evaluated against (see [`catalog_features`]);
//! - **whose `macro_rules!` the scan may expand**: the non-member crates
//!   in the same position (idea-theme's `tone!` is one an app invokes);
//! - **what to watch** for changes: the scanned members' directories.
//!
//! `--filter-platform <host>` makes the resolve match the host build the
//! compiled extractor is, so a wasm-only dependency is not in the graph.
//!
//! [`graph`] is for a reader that wants the whole graph from source
//! (design-source): one [`GraphCrate`] per crate that can use the macros,
//! wherever cargo keeps it, with the name the project gives it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::{Cfg, MacroCrate, ScanCrate};

/// The input of one workspace scan. See the module docs.
pub struct ScanPlan {
    pub crates: Vec<ScanCrate>,
    /// Each scanned member's package name, in `crates` order.
    pub packages: Vec<String>,
    pub macro_deps: Vec<MacroCrate>,
    /// Each scanned member's crate directory (its `Cargo.toml` and
    /// sources), in `crates` order.
    pub member_dirs: Vec<PathBuf>,
    /// The workspace's cargo target dir (`cargo metadata`'s
    /// `target_directory`).
    pub target_dir: PathBuf,
    /// The files the dependency catalog is a function of, when it is a
    /// function of files at all: the lockfile, every workspace manifest,
    /// and the `.cargo/config.toml`s cargo reads. `None` when some
    /// dependency outside the workspace is a path crate, whose source can
    /// change under an unchanged lockfile (a `[patch]` to a local
    /// framework checkout).
    pub deps_inputs: Option<Vec<PathBuf>>,
    /// Each crate's namespace where it isn't the crate's own name: `app`
    /// for the project (when there is one project), and the name a
    /// project's `Cargo.toml` gives a dependency it renames.
    pub namespaces: BTreeMap<String, String>,
}

/// The framework packages a crate must be, or reach, to register catalog
/// entries or define a macro that does: the catalog macros themselves,
/// the vocabulary their output targets (and where `register_style_token!`
/// lives), and the catalog crate (hand registrations name it). A crate
/// reaching none of them — a server crate, `serde` — is neither scanned
/// nor read for macros.
const FRAMEWORK_PACKAGES: &[&str] = &["runtime-macros", "runtime-vocabulary", "mcp-catalog"];

/// The proc-macro crate (named by the test fixtures).
#[cfg(test)]
const MACROS_PACKAGE: &str = "runtime-macros";

/// Plan the scan for `project_roots` (canonical project directories).
pub fn plan(project_roots: &[PathBuf]) -> Result<ScanPlan> {
    let Some(anchor) = project_roots.first() else {
        bail!("no project roots to scan");
    };
    let cfg = Cfg::host_in(anchor).context("query the host configuration (rustc --print cfg)")?;
    let host = host_triple(anchor)?;
    let meta = metadata(anchor, &host)?;
    let roots: Vec<PathBuf> = project_roots.iter().map(|r| r.join("Cargo.toml")).collect();
    plan_from_metadata(&meta, &roots, &cfg)
}

/// A `cargo metadata` document, indexed by package id.
struct Meta<'a> {
    packages: HashMap<&'a str, &'a Value>,
    nodes: HashMap<&'a str, &'a Value>,
}

impl<'a> Meta<'a> {
    fn of(meta: &'a Value) -> Result<Meta<'a>> {
        let packages = meta["packages"]
            .as_array()
            .context("cargo metadata has no packages")?
            .iter()
            .filter_map(|p| Some((p["id"].as_str()?, p)))
            .collect();
        let nodes = meta["resolve"]["nodes"]
            .as_array()
            .context("cargo metadata has no resolve graph")?
            .iter()
            .filter_map(|n| Some((n["id"].as_str()?, n)))
            .collect();
        Ok(Meta { packages, nodes })
    }

    /// The normal dependencies of `id`: code can't name a dev or build one.
    fn normal_deps(&self, id: &str) -> Vec<&'a str> {
        let deps = self.nodes.get(id).and_then(|n| n["deps"].as_array()).map(Vec::as_slice).unwrap_or_default();
        deps.iter()
            .filter(|d| d["dep_kinds"].as_array().is_some_and(|ks| ks.iter().any(|k| k["kind"].is_null())))
            .filter_map(|d| d["pkg"].as_str())
            .collect()
    }

    /// Everything `roots` reach through normal dependencies, themselves
    /// included.
    fn closure(&self, roots: &[&'a str]) -> BTreeSet<&'a str> {
        let mut closure = BTreeSet::new();
        let mut stack = roots.to_vec();
        while let Some(id) = stack.pop() {
            if closure.insert(id) {
                stack.extend(self.normal_deps(id));
            }
        }
        closure
    }

    /// Whether `id` is, or reaches, one of [`FRAMEWORK_PACKAGES`].
    fn reaches_framework(&self, id: &'a str, memo: &mut HashMap<&'a str, bool>) -> bool {
        if let Some(&r) = memo.get(id) {
            return r;
        }
        memo.insert(id, false); // cycle guard (dev-dep cycles are filtered, but be safe)
        let r = self.packages.get(id).is_some_and(|p| FRAMEWORK_PACKAGES.iter().any(|f| p["name"] == *f))
            || self.normal_deps(id).into_iter().any(|d| self.reaches_framework(d, memo));
        memo.insert(id, r);
        r
    }

    /// The packages whose manifests are `manifests`.
    fn at(&self, manifests: &[PathBuf]) -> Vec<&'a str> {
        self.packages
            .iter()
            .filter(|(_, p)| p["manifest_path"].as_str().is_some_and(|mp| manifests.iter().any(|r| same_file(Path::new(mp), r))))
            .map(|(id, _)| *id)
            .collect()
    }

    fn dir(&self, id: &str) -> PathBuf {
        Path::new(self.packages[id]["manifest_path"].as_str().unwrap_or_default()).parent().map(Path::to_path_buf).unwrap_or_default()
    }
}

/// The pure half of [`plan`], over a `cargo metadata` document.
pub fn plan_from_metadata(meta: &Value, root_manifests: &[PathBuf], cfg: &Cfg) -> Result<ScanPlan> {
    let graph = Meta::of(meta)?;
    let Meta { packages, nodes } = &graph;
    let members: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let root_ids = graph.at(root_manifests);
    if root_ids.is_empty() {
        bail!("none of the project roots is a package in its cargo workspace");
    }
    let closure = graph.closure(&root_ids);

    let workspace_root = PathBuf::from(meta["workspace_root"].as_str().unwrap_or_default());
    let deps_immutable = closure.iter().all(|id| members.contains(id) || !packages[id]["source"].is_null());
    let deps_inputs = deps_immutable.then(|| cargo_inputs(&workspace_root, members.iter().map(|id| graph.dir(id).join("Cargo.toml"))));
    let mut plan = ScanPlan {
        crates: Vec::new(),
        packages: Vec::new(),
        macro_deps: Vec::new(),
        member_dirs: Vec::new(),
        target_dir: PathBuf::from(meta["target_directory"].as_str().unwrap_or_default()),
        deps_inputs,
        namespaces: BTreeMap::new(),
    };
    // Keyed by crate name: a stable scan order.
    let mut scanned: BTreeMap<String, (&str, PathBuf)> = BTreeMap::new();
    let mut reaches = HashMap::new();
    for &id in &closure {
        if !graph.reaches_framework(id, &mut reaches) {
            continue;
        }
        let pkg = packages[id];
        let Some((lib_name, src_path)) = lib_target(pkg) else { continue };
        if members.contains(id) {
            scanned.insert(lib_name, (id, src_path));
        } else if let Some(src_dir) = src_path.parent() {
            plan.macro_deps.push(MacroCrate { name: lib_name, src_dir: src_dir.to_path_buf() });
        }
    }
    let scanned_ids: Vec<&str> = scanned.values().map(|(id, _)| *id).collect();
    let features = catalog_features(&scanned_ids, packages, nodes);
    for (lib_name, (id, src_path)) in scanned {
        let pkg = packages[id];
        let renames = renames(nodes.get(id).copied(), packages);
        plan.crates.push(ScanCrate { name: lib_name, root: src_path, cfg: cfg.with_features(features[id].iter().cloned()), renames });
        plan.packages.push(pkg["name"].as_str().unwrap_or_default().to_string());
        plan.member_dirs.push(graph.dir(id));
    }
    plan.macro_deps.sort_by(|a, b| a.name.cmp(&b.name));
    for id in &root_ids {
        plan.namespaces.extend(renames(nodes.get(id).copied(), packages).into_iter().map(|(name, krate)| (krate, name)));
    }
    if let [root] = root_ids[..] {
        if let Some((lib, _)) = lib_target(packages[root]) {
            plan.namespaces.insert(lib, "app".into());
        }
    }
    Ok(plan)
}

/// The files `cargo metadata`'s answer is a function of: the lockfile, the
/// manifests, and the `.cargo/config.toml`s cargo reads from the workspace
/// up.
fn cargo_inputs(workspace_root: &Path, manifests: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut files = vec![workspace_root.join("Cargo.lock"), workspace_root.join("Cargo.toml")];
    files.extend(manifests);
    for dir in workspace_root.ancestors() {
        files.push(dir.join(".cargo/config.toml"));
        files.push(dir.join(".cargo/config"));
    }
    files
}

/// Every crate of a project's dependency graph that can use the component
/// macros, whatever its source.
#[derive(Debug, Clone, Default)]
pub struct Graph {
    /// By crate name, then version.
    pub crates: Vec<GraphCrate>,
    /// The project's own crate in [`crates`](Self::crates). `None` for a
    /// virtual workspace: its members are then the direct dependencies.
    pub root: Option<usize>,
    /// The files the graph is a function of: plan again when one changes.
    pub inputs: Vec<PathBuf>,
    /// Every crate the project is built from whose source can change,
    /// whether or not it can use the component macros: a workspace member or
    /// a path dependency, a proc-macro crate and one that only another
    /// platform's build uses included. By directory.
    pub local: Vec<LocalCrate>,
    /// The workspace's manifest and its lockfile.
    pub workspace: [PathBuf; 2],
}

/// One crate of [`Graph::local`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalCrate {
    /// Its directory, `Cargo.toml` included.
    pub dir: PathBuf,
    /// Its package name.
    pub package: String,
    /// The root file of its library, or of the project's only binary when
    /// it has no library.
    pub root: PathBuf,
}

/// One crate of a [`Graph`].
#[derive(Debug, Clone)]
pub struct GraphCrate {
    pub scan: ScanCrate,
    /// Its package name (`idea-ui`).
    pub package: String,
    pub version: String,
    /// Its directory, `Cargo.toml` included.
    pub dir: PathBuf,
    /// Its source can change: a workspace member or a path dependency.
    pub local: bool,
    /// The name the project's code gives it: `app` for the project itself,
    /// the name in its `Cargo.toml` for a direct dependency. `None` for a
    /// crate only another dependency reaches, which the project can't name.
    pub namespace: Option<String>,
    /// Its own direct dependencies among the graph's crates.
    pub deps: Vec<usize>,
}

/// The graph of the crate or workspace at `dir` (a directory with a
/// `Cargo.toml`).
pub fn graph(dir: &Path) -> Result<Graph> {
    let cfg = Cfg::host_in(dir).context("query the host configuration (rustc --print cfg)")?;
    let host = host_triple(dir)?;
    graph_from_metadata(&metadata(dir, &host)?, &dir.join("Cargo.toml"), &cfg)
}

/// The pure half of [`graph`], over a `cargo metadata` document.
pub fn graph_from_metadata(meta: &Value, manifest: &Path, cfg: &Cfg) -> Result<Graph> {
    let graph = Meta::of(meta)?;
    let members: Vec<&str> = meta["workspace_members"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let root = graph.at(&[manifest.to_path_buf()]).first().copied();
    let roots: Vec<&str> = match root {
        Some(id) => vec![id],
        None => members.iter().copied().filter(|id| graph.packages.contains_key(id)).collect(),
    };
    if roots.is_empty() {
        bail!("{} is no package or workspace", manifest.display());
    }
    // The names the project's code gives its direct dependencies.
    let mut names: HashMap<&str, String> = HashMap::new();
    for id in &roots {
        if root.is_none() {
            if let Some((lib, _)) = lib_target(graph.packages[id]) {
                names.insert(id, lib);
            }
        }
        for d in graph.nodes.get(id).and_then(|n| n["deps"].as_array()).into_iter().flatten() {
            let normal = d["dep_kinds"].as_array().is_some_and(|ks| ks.iter().any(|k| k["kind"].is_null()));
            if let (true, Some(pkg), Some(name)) = (normal, d["pkg"].as_str(), d["name"].as_str()) {
                names.entry(pkg).or_insert_with(|| name.to_string());
            }
        }
    }
    if let Some(id) = root {
        names.insert(id, "app".into());
    }
    let mut memo = HashMap::new();
    let mut found: Vec<(&str, String, PathBuf)> = Vec::new();
    for id in graph.closure(&roots) {
        if !graph.reaches_framework(id, &mut memo) {
            continue;
        }
        let pkg = graph.packages[id];
        // An app may have a binary and no library.
        let target = lib_target(pkg).or_else(|| (Some(id) == root).then(|| bin_target(pkg)).flatten());
        if let Some((name, src)) = target {
            found.push((id, name, src));
        }
    }
    let version = |id: &str| graph.packages[id]["version"].as_str().unwrap_or_default().to_string();
    found.sort_by_cached_key(|(id, name, _)| (name.clone(), version(id)));
    let index: HashMap<&str, usize> = found.iter().enumerate().map(|(i, (id, ..))| (*id, i)).collect();
    let crates = found
        .iter()
        .map(|(id, name, src)| {
            let pkg = graph.packages[id];
            let features = graph.nodes.get(id).and_then(|n| n["features"].as_array()).into_iter().flatten().filter_map(Value::as_str);
            GraphCrate {
                scan: ScanCrate {
                    name: name.clone(),
                    root: src.clone(),
                    cfg: cfg.with_features(features),
                    renames: renames(graph.nodes.get(id).copied(), &graph.packages),
                },
                package: pkg["name"].as_str().unwrap_or_default().to_string(),
                version: version(id),
                dir: graph.dir(id),
                local: pkg["source"].is_null(),
                namespace: names.get(id).cloned(),
                deps: graph.normal_deps(id).into_iter().filter_map(|d| index.get(d).copied()).collect(),
            }
        })
        .collect();
    let local_crates = local_crates(&graph, &roots, root);
    let workspace_root = PathBuf::from(meta["workspace_root"].as_str().unwrap_or_default());
    // Every path crate's manifest, not only the members': each can change
    // the graph.
    let local = graph.packages.iter().filter(|(_, p)| p["source"].is_null()).map(|(id, _)| graph.dir(id).join("Cargo.toml"));
    Ok(Graph {
        crates,
        root: root.and_then(|id| index.get(id).copied()),
        inputs: cargo_inputs(&workspace_root, local),
        local: local_crates,
        workspace: [workspace_root.join("Cargo.toml"), workspace_root.join("Cargo.lock")],
    })
}

/// [`Graph::local`], for the project's `roots`.
fn local_crates<'a>(graph: &Meta<'a>, roots: &[&'a str], project: Option<&str>) -> Vec<LocalCrate> {
    let mut out: BTreeSet<LocalCrate> = BTreeSet::new();
    let closure = graph.closure(roots);
    for id in closure.iter().copied().filter(|id| graph.packages[id]["source"].is_null()) {
        let pkg = graph.packages[id];
        let root = lib_root(pkg).or_else(|| (Some(id) == project).then(|| bin_target(pkg)).flatten().map(|(_, src)| src));
        let package = pkg["name"].as_str().unwrap_or_default().to_string();
        out.extend(root.map(|root| LocalCrate { dir: graph.dir(id), package, root }));
        // The graph is resolved for the host, so a path dependency of
        // another platform alone is in no node: its line is all there is.
        for dep in pkg["dependencies"].as_array().into_iter().flatten().filter(|d| !d["target"].is_null() && d["kind"].is_null()) {
            let (Some(dir), Some(name)) = (dep["path"].as_str().map(PathBuf::from), dep["name"].as_str()) else { continue };
            let resolved = closure.iter().any(|id| graph.dir(id) == dir);
            let root = dir.join("src/lib.rs");
            if !resolved {
                out.insert(LocalCrate { dir, package: name.to_string(), root });
            }
        }
    }
    out.into_iter().collect()
}

/// The features each of `ids` is compiled with in a catalog build.
///
/// The compiled extractor is not the app's own build: it turns on
/// `runtime-core/catalog` and every linked library's own `catalog`
/// feature (the wrapper's force-link), and those switch on more —
/// `runtime-core/catalog` enables `runtime-vocabulary/catalog`, idea-ui's
/// enables idea-theme's. Gates like `#[cfg(feature = "catalog")] mod
/// recipes;` read exactly that set, so the scan evaluates against it: the
/// crate's resolved features, plus `catalog` on every scanned crate that
/// declares one, closed over the `feature = [..]` lists — a crate's own
/// features, and `dep/feature` / `dep?/feature` into another scanned
/// crate.
///
/// Every scanned crate gets its `catalog`, not only those the full
/// extractor happens to force-link directly: what a crate registers
/// under its catalog feature is part of its catalog wherever it sits in
/// the graph.
fn catalog_features<'a>(
    ids: &[&'a str],
    packages: &HashMap<&'a str, &'a Value>,
    nodes: &HashMap<&'a str, &'a Value>,
) -> HashMap<&'a str, BTreeSet<String>> {
    let mut on: HashMap<&str, BTreeSet<String>> = ids
        .iter()
        .map(|&id| {
            let mut set: BTreeSet<String> = nodes
                .get(id)
                .and_then(|n| n["features"].as_array())
                .map(|fs| fs.iter().filter_map(|f| f.as_str().map(String::from)).collect())
                .unwrap_or_default();
            if packages[id]["features"].get("catalog").is_some() {
                set.insert("catalog".to_string());
            }
            (id, set)
        })
        .collect();
    // A dependency key (as written in `features`, renames included) →
    // the scanned package it names, per scanned package.
    let dep_targets = |id: &str| -> HashMap<String, &str> {
        let mut out = HashMap::new();
        for dep in packages[id]["dependencies"].as_array().into_iter().flatten() {
            let (Some(name), key) = (dep["name"].as_str(), dep["rename"].as_str().or(dep["name"].as_str())) else { continue };
            if let Some(&target) = ids.iter().find(|&&t| packages[t]["name"] == name) {
                out.insert(key.unwrap_or(name).to_string(), target);
            }
        }
        out
    };
    loop {
        let mut added: Vec<(&str, String)> = Vec::new();
        for &id in ids {
            let declared = &packages[id]["features"];
            let targets = dep_targets(id);
            for feature in &on[id] {
                for implied in declared[feature.as_str()].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if let Some((dep, feat)) = implied.split_once('/') {
                        if let Some(&target) = targets.get(dep.trim_end_matches('?')) {
                            added.push((target, feat.to_string()));
                        }
                    } else if !implied.starts_with("dep:") && declared.get(implied).is_some() {
                        added.push((id, implied.to_string()));
                    }
                }
            }
        }
        let mut changed = false;
        for (id, feature) in added {
            changed |= on.get_mut(id).expect("a scanned id").insert(feature);
        }
        if !changed {
            return on;
        }
    }
}

/// The normal dependencies the resolve `node` renames, as `(name the code
/// writes, the library's own name)`. The library code a catalog reads can't
/// name a dev or build dependency.
fn renames(node: Option<&Value>, packages: &HashMap<&str, &Value>) -> Vec<(String, String)> {
    node.and_then(|n| n["deps"].as_array())
        .into_iter()
        .flatten()
        .filter(|d| d["dep_kinds"].as_array().is_some_and(|ks| ks.iter().any(|k| k["kind"].is_null())))
        .filter_map(|d| {
            let name = d["name"].as_str()?;
            let (krate, _) = lib_target(packages.get(d["pkg"].as_str()?)?)?;
            (name != krate).then(|| (name.to_string(), krate))
        })
        .collect()
}

/// A package's library target: its crate name (`-` as `_`) and root file.
/// Proc-macro crates register nothing and are skipped.
fn lib_target(pkg: &Value) -> Option<(String, PathBuf)> {
    pkg["targets"].as_array()?.iter().find_map(|t| {
        let kinds: Vec<&str> = t["kind"].as_array()?.iter().filter_map(Value::as_str).collect();
        let is_lib = kinds.iter().any(|k| matches!(*k, "lib" | "rlib" | "dylib" | "cdylib" | "staticlib"));
        if !is_lib || kinds.contains(&"proc-macro") {
            return None;
        }
        Some((t["name"].as_str()?.replace('-', "_"), PathBuf::from(t["src_path"].as_str()?)))
    })
}

/// The root file of a package's library, a proc-macro one too.
fn lib_root(pkg: &Value) -> Option<PathBuf> {
    let macros = || {
        let mut targets = pkg["targets"].as_array()?.iter();
        let found = targets.find(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "proc-macro")))?;
        Some(PathBuf::from(found["src_path"].as_str()?))
    };
    lib_target(pkg).map(|(_, src)| src).or_else(macros)
}

/// A package's one binary target, as [`lib_target`] gives a library.
fn bin_target(pkg: &Value) -> Option<(String, PathBuf)> {
    let mut bins = pkg["targets"].as_array()?.iter().filter(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "bin")));
    let only = bins.next().filter(|_| bins.next().is_none())?;
    Some((only["name"].as_str()?.replace('-', "_"), PathBuf::from(only["src_path"].as_str()?)))
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// The host target triple of the toolchain `dir` builds with.
pub fn host_triple(dir: &Path) -> Result<String> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let out = std::process::Command::new(rustc).arg("-vV").current_dir(dir).output().context("run rustc -vV")?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(|h| h.trim().to_string()))
        .context("rustc -vV reported no host triple")
}

/// `cargo metadata` of the workspace `dir` is in, resolved for `host`. Run
/// from `dir`: cargo reads `.cargo/config.toml`, which may define the
/// registry the framework comes from, from the working directory up.
fn metadata(dir: &Path, host: &str) -> Result<Value> {
    let manifest = dir.join("Cargo.toml");
    let out = std::process::Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--filter-platform", host, "--manifest-path"])
        .arg(&manifest)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("run cargo metadata for {}", manifest.display()))?;
    if !out.status.success() {
        bail!("cargo metadata failed for {}: {}", manifest.display(), String::from_utf8_lossy(&out.stderr).trim());
    }
    serde_json::from_slice(&out.stdout).with_context(|| format!("parse cargo metadata for {}", manifest.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pkg(name: &str, dir: &str) -> Value {
        // The macros crate is what it is in reality: a proc-macro crate,
        // which registers nothing itself.
        let kind = if name == MACROS_PACKAGE { json!(["proc-macro"]) } else { json!(["cdylib", "rlib"]) };
        json!({
            "id": format!("{name} 0.1.0"),
            "name": name,
            "manifest_path": format!("{dir}/Cargo.toml"),
            "targets": [{ "kind": kind, "name": name, "src_path": format!("{dir}/src/lib.rs") }],
        })
    }

    fn node(name: &str, deps: &[&str], features: &[&str]) -> Value {
        json!({
            "id": format!("{name} 0.1.0"),
            "features": features,
            "deps": deps.iter().map(|d| json!({ "pkg": format!("{d} 0.1.0"), "dep_kinds": [{ "kind": null }] })).collect::<Vec<_>>(),
        })
    }

    /// The split the catalog relies on: members that can use the macros
    /// are scanned (with their features); non-members that can are macro
    /// sources only; crates that can't reach the macros (a server crate,
    /// `serde`) are neither; a member outside the projects' closure is
    /// not scanned.
    #[test]
    fn scans_reachable_members_and_reads_macros_from_dependencies() {
        let meta = json!({
            "packages": [
                pkg("app", "/w/app"), pkg("ui-shared", "/w/ui-shared"), pkg("api", "/w/api"),
                pkg("other-app", "/w/other"), pkg("idea-theme", "/reg/idea-theme"),
                pkg("runtime-macros", "/reg/runtime-macros"), pkg("serde", "/reg/serde"),
            ],
            "resolve": { "nodes": [
                node("app", &["ui-shared", "api", "idea-theme"], &["default", "web"]),
                node("ui-shared", &["idea-theme"], &[]),
                node("api", &["serde"], &[]),
                node("other-app", &["idea-theme"], &[]),
                node("idea-theme", &["runtime-macros"], &[]),
                node("runtime-macros", &[], &[]),
                node("serde", &[], &[]),
            ]},
            "workspace_members": ["app 0.1.0", "ui-shared 0.1.0", "api 0.1.0", "other-app 0.1.0"],
        });
        let plan = plan_from_metadata(&meta, &[PathBuf::from("/w/app/Cargo.toml")], &Cfg::default()).unwrap();
        let names: Vec<&str> = plan.crates.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["app", "ui_shared"]);
        // `idea-theme` here is a path crate outside the workspace: its
        // source can change under the same lockfile, so the dependency
        // catalog cannot be cached.
        assert!(plan.deps_inputs.is_none());
        assert_eq!(plan.packages, ["app", "ui-shared"]);
        assert_eq!(plan.crates[0].root, PathBuf::from("/w/app/src/lib.rs"));
        assert_eq!(plan.member_dirs, [PathBuf::from("/w/app"), PathBuf::from("/w/ui-shared")]);
        let deps: Vec<&str> = plan.macro_deps.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(deps, ["idea_theme"]);
        assert_eq!(plan.macro_deps[0].src_dir, PathBuf::from("/reg/idea-theme/src"));
        // `app`'s `web` feature is what its cfgs see.
        let gated: syn::Meta = syn::parse_quote!(feature = "web");
        assert!(plan.crates[0].cfg.eval(&gated));
        assert!(!plan.crates[1].cfg.eval(&gated));
    }

    /// With every dependency outside the workspace from a registry, the
    /// dependency catalog is a function of the lockfile, the workspace
    /// manifests and cargo's config — the inputs the cache keys on.
    #[test]
    fn a_renamed_dependency_and_the_project_get_their_namespaces() {
        let mut app = node("app", &[], &[]);
        app["deps"] = json!([{ "name": "ui", "pkg": "idea-ui 0.1.0", "dep_kinds": [{ "kind": null }] },
            { "name": "runtime_macros", "pkg": "runtime-macros 0.1.0", "dep_kinds": [{ "kind": null }] }]);
        let meta = json!({
            "packages": [pkg("app", "/w/app"), pkg("idea-ui", "/w/idea-ui"), pkg("runtime-macros", "/reg/runtime-macros")],
            "workspace_members": ["app 0.1.0", "idea-ui 0.1.0"],
            "workspace_root": "/w",
            "target_directory": "/w/target",
            "resolve": { "nodes": [app, node("idea-ui", &["runtime-macros"], &[]), node("runtime-macros", &[], &[])] },
        });
        let plan = plan_from_metadata(&meta, &[PathBuf::from("/w/app/Cargo.toml")], &Cfg::default()).unwrap();
        assert_eq!(plan.namespaces, BTreeMap::from([("app".into(), "app".into()), ("idea_ui".into(), "ui".into())]));
        let renames = &plan.crates.iter().find(|c| c.name == "app").unwrap().renames;
        assert_eq!(renames, &vec![("ui".to_string(), "idea_ui".to_string())]);
    }

    /// The code a catalog reads can't name a dev or build dependency, so a
    /// rename of one is no namespace.
    #[test]
    fn regression_a_renamed_dev_or_build_dependency_is_no_namespace() {
        let mut app = node("app", &[], &[]);
        app["deps"] = json!([
            { "name": "mock", "pkg": "idea-ui 0.1.0", "dep_kinds": [{ "kind": "dev" }] },
            { "name": "codegen", "pkg": "idea-theme 0.1.0", "dep_kinds": [{ "kind": "build" }] },
            { "name": "macros", "pkg": "runtime-vocabulary 0.1.0", "dep_kinds": [{ "kind": null }] }
        ]);
        let meta = json!({
            "packages": [pkg("app", "/w/app"), pkg("idea-ui", "/w/idea-ui"), pkg("idea-theme", "/w/idea-theme"), pkg("runtime-vocabulary", "/reg/runtime-vocabulary")],
            "workspace_members": ["app 0.1.0"],
            "workspace_root": "/w",
            "target_directory": "/w/target",
            "resolve": { "nodes": [app, node("idea-ui", &[], &[]), node("idea-theme", &[], &[]), node("runtime-vocabulary", &[], &[])] },
        });
        let plan = plan_from_metadata(&meta, &[PathBuf::from("/w/app/Cargo.toml")], &Cfg::default()).unwrap();
        assert_eq!(
            plan.namespaces,
            BTreeMap::from([("app".into(), "app".into()), ("runtime_vocabulary".into(), "macros".into())])
        );
    }

    #[test]
    fn registry_dependencies_make_the_dependency_catalog_cacheable() {
        let mut theme = pkg("idea-theme", "/reg/idea-theme");
        theme["source"] = json!("sparse+https://crates.idealyst.io/index/");
        let mut macros = pkg("runtime-macros", "/reg/runtime-macros");
        macros["source"] = json!("sparse+https://crates.idealyst.io/index/");
        let meta = json!({
            "packages": [pkg("app", "/w/app"), theme, macros],
            "resolve": { "nodes": [
                node("app", &["idea-theme"], &[]),
                node("idea-theme", &["runtime-macros"], &[]),
                node("runtime-macros", &[], &[]),
            ]},
            "workspace_members": ["app 0.1.0"],
            "workspace_root": "/w",
            "target_directory": "/w/target",
        });
        let plan = plan_from_metadata(&meta, &[PathBuf::from("/w/app/Cargo.toml")], &Cfg::default()).unwrap();
        let inputs = plan.deps_inputs.expect("cacheable");
        for f in ["/w/Cargo.lock", "/w/Cargo.toml", "/w/app/Cargo.toml", "/w/.cargo/config.toml", "/.cargo/config.toml"] {
            assert!(inputs.contains(&PathBuf::from(f)), "{f} missing from {inputs:?}");
        }
        assert_eq!(plan.target_dir, PathBuf::from("/w/target"));
    }

    /// The whole graph, for a reader of every crate: registry and path
    /// crates alike, direct dependencies under the project's name for them,
    /// a transitive one with none, and nothing that can't use the macros.
    #[test]
    fn a_graph_has_every_crate_that_reaches_the_macros() {
        let mut app = node("app", &["serde"], &["web"]);
        app["deps"].as_array_mut().unwrap().push(json!({ "name": "ui", "pkg": "idea-ui 0.1.0", "dep_kinds": [{ "kind": null }] }));
        let mut ui = pkg("idea-ui", "/reg/idea-ui");
        ui["source"] = json!("registry");
        ui["version"] = json!("3.1.0");
        let meta = json!({
            "packages": [pkg("app", "/w/app"), ui, pkg("idea-theme", "/w/theme"), pkg("runtime-macros", "/reg/m"), pkg("serde", "/reg/serde")],
            "resolve": { "nodes": [
                app, node("idea-ui", &["idea-theme"], &[]), node("idea-theme", &["runtime-macros"], &[]),
                node("runtime-macros", &[], &[]), node("serde", &[], &[]),
            ]},
            "workspace_members": ["app 0.1.0"],
            "workspace_root": "/w",
        });
        let g = graph_from_metadata(&meta, Path::new("/w/app/Cargo.toml"), &Cfg::default()).unwrap();
        let got: Vec<_> = g.crates.iter().map(|c| (c.scan.name.as_str(), c.namespace.as_deref(), c.local)).collect();
        assert_eq!(got, [("app", Some("app"), true), ("idea_theme", None, true), ("idea_ui", Some("ui"), false)]);
        assert_eq!(g.root, Some(0));
        assert_eq!(g.crates[2].version, "3.1.0");
        assert_eq!(g.crates[2].deps, [1]);
        assert_eq!(g.crates[0].scan.renames, [("ui".to_string(), "idea_ui".to_string())]);
        assert!(g.crates[0].scan.cfg.eval(&syn::parse_quote!(feature = "web")));
        for f in ["/w/Cargo.lock", "/w/app/Cargo.toml", "/w/theme/Cargo.toml"] {
            assert!(g.inputs.contains(&PathBuf::from(f)), "{f}");
        }
    }

    /// What a build of the project compiles and an edit can change: crates
    /// that never reach the macros, a proc-macro crate, and one only the web
    /// build uses, but nothing from a registry and no member the project
    /// doesn't use.
    #[test]
    fn a_graph_lists_every_local_crate_of_the_build() {
        let mut app = pkg("app", "/w/app");
        app["dependencies"] = json!([
            { "name": "web-only", "path": "/w/web-only", "target": "cfg(target_arch = \"wasm32\")", "kind": null },
            { "name": "plain", "path": "/w/plain", "target": "cfg(unix)", "kind": null },
            { "name": "test-only", "path": "/w/test-only", "target": "cfg(unix)", "kind": "dev" },
        ]);
        let mut serde = pkg("serde", "/reg/serde");
        serde["source"] = json!("registry");
        let meta = json!({
            "packages": [app, pkg("plain", "/w/plain"), pkg("runtime-macros", "/w/macros"), serde, pkg("other", "/w/other")],
            "resolve": { "nodes": [
                node("app", &["plain", "runtime-macros", "serde"], &[]), node("plain", &[], &[]),
                node("runtime-macros", &[], &[]), node("serde", &[], &[]), node("other", &[], &[]),
            ]},
            "workspace_members": ["app 0.1.0", "other 0.1.0"],
            "workspace_root": "/w",
        });
        let g = graph_from_metadata(&meta, Path::new("/w/app/Cargo.toml"), &Cfg::default()).unwrap();
        let got: Vec<_> = g.local.iter().map(|c| (c.package.as_str(), c.root.to_str().unwrap())).collect();
        let want = ["app", "macros", "plain", "web-only"].map(|d| format!("/w/{d}/src/lib.rs"));
        assert_eq!(got, [("app", &*want[0]), ("runtime-macros", &*want[1]), ("plain", &*want[2]), ("web-only", &*want[3])]);
        assert_eq!(g.workspace, [PathBuf::from("/w/Cargo.toml"), PathBuf::from("/w/Cargo.lock")]);
    }

    /// A virtual workspace is its members: no crate is the project's own.
    #[test]
    fn a_virtual_workspaces_members_are_named_as_dependencies() {
        let meta = json!({
            "packages": [pkg("a", "/w/a"), pkg("b", "/w/b"), pkg("runtime-macros", "/reg/m")],
            "resolve": { "nodes": [node("a", &["runtime-macros"], &[]), node("b", &["a"], &[]), node("runtime-macros", &[], &[])] },
            "workspace_members": ["a 0.1.0", "b 0.1.0"],
            "workspace_root": "/w",
        });
        let g = graph_from_metadata(&meta, Path::new("/w/Cargo.toml"), &Cfg::default()).unwrap();
        assert_eq!(g.root, None);
        assert_eq!(g.crates.iter().map(|c| c.namespace.as_deref()).collect::<Vec<_>>(), [Some("a"), Some("b")]);
    }

    /// A catalog build turns on each scanned crate's `catalog` and what
    /// it implies, own features and other scanned crates' alike — the
    /// set the compiled extractor builds them with.
    #[test]
    fn scanned_crates_see_the_catalog_builds_features() {
        let mut ui = pkg("idea-ui", "/w/idea-ui");
        ui["features"] = json!({ "default": ["table"], "table": [], "catalog": ["theme/catalog", "extras"], "extras": [] });
        ui["dependencies"] = json!([{ "name": "idea-theme", "rename": "theme" }]);
        let mut theme = pkg("idea-theme", "/w/idea-theme");
        theme["features"] = json!({ "catalog": ["recipes"], "recipes": [] });
        let meta = json!({
            "packages": [ui, theme, pkg("runtime-macros", "/reg/runtime-macros")],
            "resolve": { "nodes": [
                node("idea-ui", &["idea-theme"], &["default", "table"]),
                node("idea-theme", &["runtime-macros"], &[]),
                node("runtime-macros", &[], &[]),
            ]},
            "workspace_members": ["idea-ui 0.1.0", "idea-theme 0.1.0"],
        });
        let plan = plan_from_metadata(&meta, &[PathBuf::from("/w/idea-ui/Cargo.toml")], &Cfg::default()).unwrap();
        let on = |krate: usize, f: &str| plan.crates[krate].cfg.eval(&syn::parse_str(&format!("feature = {f:?}")).unwrap());
        let (theme, ui) = (0, 1); // sorted by crate name
        assert_eq!(plan.crates[ui].name, "idea_ui");
        assert!(on(ui, "table") && on(ui, "catalog") && on(ui, "extras"));
        assert!(on(theme, "catalog") && on(theme, "recipes"), "reached through the renamed dep");
    }
}
