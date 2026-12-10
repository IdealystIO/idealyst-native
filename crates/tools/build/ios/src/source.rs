//! Where wrapper Cargo.tomls source framework crates from.
//!
//! The build crates emit ephemeral wrapper Cargo.tomls for each
//! platform (`ios/wrapper`, `android/wrapper`, …). Those wrappers
//! depend on `runtime-core`, `backend-<platform>-*`, and friends.
//!
//! Three cases:
//!
//! 1. **In-tree.** The user's project lives inside the framework
//!    workspace (e.g. `examples/welcome/`). We emit
//!    `path = ".../crates/runtime/core"` deps so any local edits to
//!    the framework take effect immediately.
//!
//! 2. **Registry.** An external project resolving the framework from
//!    the idealyst cargo registry — the default for new projects.
//!
//! 3. **Git.** An external project pinning the framework by
//!    `git = "<repo>", rev = "<sha>"`.
//!
//! Resolution happens via [`FrameworkSource::detect`]. The git
//! defaults (URL + rev) are captured at CLI compile time and threaded
//! down — see `crates/tools/cli/build.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

/// The isolation key of this process's dev session, set once at its start
/// by `idealyst dev --isolated <key>` ([`set_session_isolation`]).
static SESSION_ISOLATION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Make every target dir and wrapper root this process resolves its own:
/// `<target>/isolated/<key>/` instead of `<target>/`. For a dev session
/// that runs beside the project's own (`idealyst dev --isolated <key>`):
/// two sessions building into one target dir race on its staging and
/// prune each other's units, and one staging dir serves whichever session
/// wrote last. Set once, before anything resolves a path; a second call
/// with another key is refused, since paths already handed out would
/// disagree with later ones.
pub fn set_session_isolation(key: &str) -> Result<()> {
    validate_isolation_key(key)?;
    let set = SESSION_ISOLATION.get_or_init(|| key.to_string());
    anyhow::ensure!(set == key, "session isolation is already `{set}`; it cannot become `{key}`");
    Ok(())
}

/// The key [`set_session_isolation`] set, if any.
pub fn session_isolation() -> Option<&'static str> {
    SESSION_ISOLATION.get().map(String::as_str)
}

/// A key is one path component of `[A-Za-z0-9_-]`: it names directories.
pub fn validate_isolation_key(key: &str) -> Result<()> {
    anyhow::ensure!(
        !key.is_empty() && key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "isolation key `{key}` must be 1-64 characters of A-Z, a-z, 0-9, `-` and `_`"
    );
    Ok(())
}

/// `target`, or `target/isolated/<key>` for an isolated session.
pub fn isolated_target(target: PathBuf, key: Option<&str>) -> PathBuf {
    match key {
        Some(key) => target.join("isolated").join(key),
        None => target,
    }
}

/// The framework crate whose resolution decides everything. Every
/// generated wrapper depends on it, and so does the user's app crate —
/// if those two resolve differently, nothing type-checks across the
/// boundary.
const FRAMEWORK_PKG: &str = "runtime-core";

/// Which git refspec a git-sourced framework dep should pin to.
/// Cargo lets us choose between three forms; we surface all three so
/// the CLI and the user's `Cargo.toml` can agree on a stable name.
#[derive(Clone, Debug)]
pub enum GitRef {
    /// `rev = "<sha>"` — exact commit. Maximum precision, but the
    /// hash needs bumping every time the framework changes. The CLI
    /// falls back to this when no tag covers HEAD.
    Rev(String),
    /// `tag = "<name>"` — annotated git tag (typically `v0.1.0`).
    /// Stable, human-readable, immutable in practice. Preferred for
    /// release-pinned consumers; the CLI uses this when `build.rs`
    /// detected a tag at HEAD.
    Tag(String),
    /// `branch = "<name>"` — tracks a branch. Useful for "latest on
    /// main" workflows but moves under you, so we don't scaffold
    /// with it by default.
    Branch(String),
}

impl GitRef {
    /// `(key, value)` pair for emitting into a Cargo.toml dep table.
    pub fn as_pair(&self) -> (&'static str, &str) {
        match self {
            Self::Rev(s) => ("rev", s.as_str()),
            Self::Tag(s) => ("tag", s.as_str()),
            Self::Branch(s) => ("branch", s.as_str()),
        }
    }
}

/// Where the generated wrapper Cargo.toml should source framework
/// crates from.
#[derive(Clone, Debug)]
pub enum FrameworkSource {
    /// The project lives inside the framework workspace, or
    /// `IDEALYST_FRAMEWORK_PATH` pointed us at a checkout. Wrapper
    /// deps are emitted as `path = "<root>/crates/..."`.
    Workspace { root: PathBuf },
    /// External project — wrapper deps go through git. Kept for
    /// projects scaffolded before the registry existed, and for anyone
    /// deliberately pinning a fork by rev.
    Git { url: String, refspec: GitRef },
    /// External project resolving from the idealyst cargo registry.
    /// This is the default for anything scaffolded now: a registry dep
    /// is version-keyed, so cargo reuses the compiled artifact of any
    /// crate whose version did not move between releases. A git pin
    /// cannot — its source id carries the commit, so every crate in the
    /// graph gets a new PackageId on every bump and the whole framework
    /// rebuilds.
    ///
    /// `versions` carries one requirement PER CRATE. Framework crates
    /// release independently (`backend-web` is on 2.x while
    /// `runtime-world` is on 1.8), so no single number can be written
    /// for all of them (one shared number is unsatisfiable for most).
    Registry { registry: String, versions: FrameworkVersions },
}

/// Compile-time registry defaults baked into the CLI binary, the
/// registry counterpart of [`GitDefaults`].
#[derive(Clone, Debug)]
pub struct RegistryDefaults {
    /// Name the registry is spelled as in `.cargo/config.toml`.
    pub name: String,
    /// Sparse index URL, needed to write that `.cargo/config.toml`.
    pub index: String,
    /// Every framework crate's requirement as of the CLI's build — what a
    /// fresh scaffold pins, and the fallback for any crate an existing
    /// project's graph does not already resolve.
    pub versions: FrameworkVersions,
}

/// Version requirements for the framework's registry crates, one per
/// crate, as caret requirements on major.minor (`"2.5"` admits 2.5.0 up
/// to, not including, 3.0.0).
///
/// Major.minor rather than the full version: a wrapper should not force a
/// patch release the app's lock does not have — the wrapper's lock is
/// seeded from the app's, and every requirement the seed already satisfies
/// costs no update. The one deliberate raise is to the CLI's own floor (the
/// version its generated wrapper source is written against); see
/// [`FrameworkVersions::pin`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameworkVersions {
    /// Keyed by package name.
    crates: std::collections::BTreeMap<String, CrateReq>,
}

#[derive(Clone, Debug, PartialEq)]
struct CrateReq {
    /// Directory under the framework workspace root (`crates/backend/web`),
    /// which is how wrapper generators name a crate ([`FrameworkSource::dep`]).
    /// `None` for a crate known only from a project's resolved graph.
    subpath: Option<String>,
    req: String,
    /// The exact version the app's graph resolved, when it uses this crate.
    /// `None` for a crate only the wrapper adds (a host shell, a backend).
    resolved: Option<String>,
    /// The CLI's own requirement, before any [`FrameworkVersions::pin`].
    cli_req: Option<String>,
}

impl FrameworkVersions {
    /// Build from `(subpath, package name, version)` triples — the CLI
    /// derives them from the framework's `[workspace.dependencies]`.
    pub fn new<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>) -> Self {
        let crates = entries
            .into_iter()
            .filter_map(|(subpath, name, version)| {
                let req = major_minor(version)?;
                Some((
                    name.to_string(),
                    CrateReq { subpath: Some(subpath.to_string()), cli_req: Some(req.clone()), req, resolved: None },
                ))
            })
            .collect();
        Self { crates }
    }

    /// Every framework crate's version, from a framework workspace's root
    /// `Cargo.toml` (`[workspace.dependencies]`).
    ///
    /// An entry with both `path` and `version` is a published crate — the
    /// release writes its floor there for every bump — and the path is the
    /// subpath wrapper generators name it by. Path-only entries are
    /// unpublished and stay out, so a registry-mode generator that names one
    /// fails at the call instead of in a manifest the user never wrote.
    pub fn from_workspace_manifest(manifest: &str) -> Self {
        let Ok(doc) = manifest.parse::<toml::Table>() else {
            return Self::default();
        };
        let Some(deps) = doc
            .get("workspace")
            .and_then(|w| w.get("dependencies"))
            .and_then(|d| d.as_table())
        else {
            return Self::default();
        };
        let entries: Vec<(&str, &str, &str)> = deps
            .iter()
            .filter_map(|(key, dep)| {
                let t = dep.as_table()?;
                let path = t.get("path")?.as_str()?;
                let version = t.get("version")?.as_str()?;
                let name = t.get("package").and_then(|p| p.as_str()).unwrap_or(key);
                Some((path, name, version))
            })
            .collect();
        Self::new(entries)
    }

    /// The requirement for the crate at `subpath`.
    pub fn for_subpath(&self, subpath: &str) -> Option<&str> {
        self.crates
            .values()
            .find(|c| c.subpath.as_deref() == Some(subpath))
            .map(|c| c.req.as_str())
    }

    /// The requirement for the package called `name`.
    pub fn for_package(&self, name: &str) -> Option<&str> {
        self.crates.get(name).map(|c| c.req.as_str())
    }

    /// Narrow `name`'s requirement to the version a project actually
    /// resolved, so the wrapper unifies with the app's own copy — but
    /// never BELOW the CLI's own requirement within the same semver-
    /// compatible range.
    ///
    /// # Why the floor
    ///
    /// The generated wrapper source is written against the CLI's own
    /// framework: the iOS template calls
    /// `backend_ios::newcore::deliver_inbound_link`, which exists from
    /// backend-ios-mobile 1.14. Pinning the wrapper down to an app lock at
    /// 1.13 produces a wrapper that cannot compile (E0425). Because the
    /// wrapper follows the app's lock (`wrapper_lock::seed_wrapper_lockfile`),
    /// the requirement has to carry the template's real floor.
    ///
    /// Raising cannot duplicate the crate: two caret requirements in one
    /// compatible range (`^1.13` from the app, `^1.14` from the wrapper)
    /// unify to ONE version that satisfies both, and cargo bumps only that
    /// crate in the wrapper's lock. A different major (or, below 1.0, a
    /// different minor) is a different crate to cargo, so there the app's
    /// version wins: one copy that may not fit the template beats two
    /// copies that cannot cross the wrapper boundary.
    pub fn pin(&mut self, name: &str, version: &str) {
        let Some(req) = major_minor(version) else { return };
        match self.crates.get_mut(name) {
            Some(c) => {
                c.req = at_least_within_range(&req, &c.req);
                c.resolved = Some(version.to_string());
            }
            None => {
                self.crates.insert(
                    name.to_string(),
                    CrateReq { subpath: None, req, resolved: Some(version.to_string()), cli_req: None },
                );
            }
        }
    }

    /// Package name of the crate at `subpath`, and whether the app's graph
    /// resolved it.
    fn crate_at(&self, subpath: &str) -> Option<(&str, bool)> {
        self.crates
            .iter()
            .find(|(_, c)| c.subpath.as_deref() == Some(subpath))
            .map(|(n, c)| (n.as_str(), c.resolved.is_some()))
    }

    /// Whether every crate the app resolved sits on the same major as the
    /// CLI's own requirement for it — then the CLI's table already fits the
    /// app and a wrapper-only crate needs no index lookup.
    fn app_matches_cli_majors(&self) -> bool {
        self.crates.values().all(|c| match (&c.resolved, &c.cli_req) {
            (Some(v), Some(cli)) => major_of(v) == major_of(cli),
            _ => true,
        })
    }

    /// `(name, exact version)` for every crate the app's graph resolved.
    fn app_resolved(&self) -> Vec<(&str, &str)> {
        self.crates
            .iter()
            .filter_map(|(n, c)| c.resolved.as_deref().map(|v| (n.as_str(), v)))
            .collect()
    }

    /// The requirement for a crate the WRAPPER adds but the app's graph does
    /// not contain (a host shell like `host-gtk`, a backend), aligned with
    /// the app.
    ///
    /// [`pin`](Self::pin) can only follow crates the app resolved. A crate
    /// only the wrapper names falls back to the CLI's own requirement, which
    /// is written for the CLI's framework: an app on runtime-vocabulary 3.x
    /// got `host-gtk = "3.0"`, whose runtime-vocabulary ^4 pulled a second
    /// copy into the graph (E0277 "multiple different versions of crate
    /// `runtime_vocabulary`"). So the registry index decides: the newest
    /// release whose framework dependencies all accept the app's resolved
    /// versions. `Err` names what the app would need when no release fits.
    /// `Ok(None)` when the app resolved nothing to align with.
    fn aligned_req(&self, name: &str, index: &dyn Fn(&str) -> Option<String>) -> Result<Option<String>> {
        let app = self.app_resolved();
        if app.is_empty() {
            return Ok(None);
        }
        let Some(body) = index(name) else { return Ok(None) };
        let entries = app_compat::parse_index(&body);
        match app_compat::newest_compatible(&entries, &app) {
            Some(v) => Ok(major_minor(&v.to_string())),
            None => Err(anyhow::anyhow!(
                "no published `{name}` works with this app's framework crates: {}. \
                 Upgrade the app to the framework the newest `{name}` builds on.",
                app_compat::blockers(&entries, &app),
            )),
        }
    }
}

/// Which release of a crate fits the framework versions an app resolved —
/// [`FrameworkVersions::aligned_req`]'s pure half, over a sparse-index file.
pub(crate) mod app_compat {
    /// One sparse-index line: the fields that decide compatibility.
    #[derive(serde::Deserialize, Debug)]
    pub(crate) struct IndexEntry {
        pub vers: semver::Version,
        #[serde(default)]
        pub yanked: bool,
        #[serde(default)]
        pub deps: Vec<IndexDep>,
    }

    #[derive(serde::Deserialize, Debug)]
    pub(crate) struct IndexDep {
        pub name: String,
        pub req: String,
        /// Set only for a dependency from ANOTHER registry; framework
        /// crates depend on each other within this one.
        #[serde(default)]
        pub registry: Option<String>,
        #[serde(default)]
        pub kind: Option<String>,
        /// The real crate name when the dependency is renamed.
        #[serde(default)]
        pub package: Option<String>,
    }

    /// Lines that don't parse are skipped: a field this reader doesn't model
    /// must not make every release look incompatible.
    pub(crate) fn parse_index(body: &str) -> Vec<IndexEntry> {
        body.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// Whether `e`'s normal/build dependencies on crates the app resolved
    /// all accept the app's version.
    fn fits(e: &IndexEntry, app: &[(&str, &str)]) -> bool {
        conflicts(e, app).is_empty()
    }

    fn conflicts<'a>(e: &'a IndexEntry, app: &[(&str, &str)]) -> Vec<(&'a str, String, String)> {
        let mut out = Vec::new();
        for d in &e.deps {
            if d.registry.is_some() || d.kind.as_deref() == Some("dev") {
                continue;
            }
            let crate_name = d.package.as_deref().unwrap_or(&d.name);
            let Some((_, have)) = app.iter().find(|(n, _)| *n == crate_name) else { continue };
            let (Ok(req), Ok(have_v)) = (semver::VersionReq::parse(&d.req), semver::Version::parse(have)) else {
                continue;
            };
            if !req.matches(&have_v) {
                out.push((crate_name, d.req.clone(), have.to_string()));
            }
        }
        out
    }

    /// The newest non-yanked, non-prerelease release that fits.
    pub(crate) fn newest_compatible(entries: &[IndexEntry], app: &[(&str, &str)]) -> Option<semver::Version> {
        entries
            .iter()
            .filter(|e| !e.yanked && e.vers.pre.is_empty() && fits(e, app))
            .map(|e| e.vers.clone())
            .max()
    }

    /// What the newest release needs that the app lacks, for the error.
    pub(crate) fn blockers(entries: &[IndexEntry], app: &[(&str, &str)]) -> String {
        let Some(newest) = entries.iter().filter(|e| !e.yanked && e.vers.pre.is_empty()).max_by(|a, b| a.vers.cmp(&b.vers))
        else {
            return "it has no releases".to_string();
        };
        conflicts(newest, app)
            .into_iter()
            .map(|(n, req, have)| format!("release {} needs {n} {req}, the app has {have}", newest.vers))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// `resolved`, raised to `floor` when both are `major.minor` in the same
/// semver-compatible range and `floor` is newer. See
/// [`FrameworkVersions::pin`].
fn at_least_within_range(resolved: &str, floor: &str) -> String {
    let parse = |v: &str| -> Option<(u64, u64)> {
        let (major, minor) = v.split_once('.')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    };
    match (parse(resolved), parse(floor)) {
        (Some((rmaj, rmin)), Some((fmaj, fmin))) if rmaj == fmaj && rmaj != 0 && fmin > rmin => {
            floor.to_string()
        }
        _ => resolved.to_string(),
    }
}

fn major_of(v: &str) -> Option<&str> {
    v.trim_start_matches(['^', '~', '=']).split('.').next()
}

/// `"1.11.0"`, `"^1.11"`, `"=2.5.3"` → `"1.11"` / `"2.5"`. A bare major
/// (`"1"`) becomes `"1.0"`.
fn major_minor(version: &str) -> Option<String> {
    let mut it = version.trim().trim_start_matches(['^', '~', '=']).split('.');
    let major = it.next().filter(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_digit()))?;
    let minor = it.next().unwrap_or("0");
    Some(format!("{major}.{minor}"))
}

/// Compile-time git defaults baked into the CLI binary.
///
/// The CLI captures these in its own `build.rs` (so `cargo install`
/// users get a CLI pinned to the framework commit it was built
/// against) and passes them to the build crates at runtime. The build
/// crates can't reach those env consts directly because they're set
/// during the CLI's compile, not theirs.
///
/// Prefer the most-recent annotated tag at HEAD over the raw commit
/// — `tag = "v0.1.0"` reads better in scaffolded Cargo.tomls and is
/// what release-tracking users actually want. `build.rs` does the
/// detection; this struct just transports the result.
#[derive(Clone, Debug)]
pub struct GitDefaults {
    pub url: String,
    pub refspec: GitRef,
}

impl FrameworkSource {
    /// Resolve a `FrameworkSource` for the given project.
    ///
    /// Resolution order:
    /// 1. `IDEALYST_FRAMEWORK_PATH` env var — force path mode against
    ///    the supplied checkout. Useful for contributors who want to
    ///    test the CLI against an unrelated working directory.
    /// 2. Walk up from `project_dir`; if an idealyst framework
    ///    workspace root is found, use it.
    /// 3. **Ask cargo** (`cargo metadata`) where the project's
    ///    `runtime-core` actually resolves, and mirror that. This is
    ///    the most important branch in practice — it makes the user's
    ///    real dependency graph authoritative, so the generated
    ///    wrapper picks up the same `runtime-core` the app crate uses
    ///    and cargo can unify them. Without it, a CLI re-installed
    ///    against a different commit than the project was scaffolded
    ///    against would generate a wrapper pointing at a different rev
    ///    → cargo treats them as two `runtime-core` instances →
    ///    `Element` type mismatch at link.
    /// 3b. If cargo can't be run (or reports nothing useful), fall
    ///    back to parsing the project's `Cargo.toml` by hand —
    ///    including `{ workspace = true }` inheritance.
    /// 4. Fall back to git, using the supplied defaults (only used
    ///    for fresh `idealyst new` scaffolding where there isn't a
    ///    project `Cargo.toml` yet).
    ///
    /// # Why cargo is asked rather than the manifest read
    ///
    /// Step 3b is a partial reimplementation of cargo's resolver, and
    /// every dependency form it doesn't model is a silent fallback to
    /// step 4 — i.e. a wrapper pinned to a different framework than
    /// the app, i.e. the `Element` mismatch this whole function exists
    /// to prevent. Relative `project_dir`, relative `path` deps and
    /// `{ workspace = true }` inheritance have each broken it, and
    /// `[patch]`, `[replace]`, `paths` overrides and vendored sources are
    /// all still unmodelled. `cargo metadata`
    /// reports the *resolved* source after all of those, so step 3
    /// is correct by construction for dep forms nobody here has
    /// thought of yet.
    pub fn detect(project_dir: &Path, git: GitDefaults, reg: RegistryDefaults) -> Result<Self> {
        let resolved = Self::detect_inner(project_dir, git, reg)?;
        eprintln!("idealyst: framework source — {}", resolved.describe());
        Ok(resolved)
    }

    fn detect_inner(
        project_dir: &Path,
        git: GitDefaults,
        reg: RegistryDefaults,
    ) -> Result<Self> {
        let _ = &git;
        if let Ok(p) = std::env::var("IDEALYST_FRAMEWORK_PATH") {
            let root = PathBuf::from(&p);
            if !is_framework_root(&root) {
                anyhow::bail!(
                    "IDEALYST_FRAMEWORK_PATH={} does not look like an idealyst-native \
                     checkout (missing crates/runtime/core/Cargo.toml)",
                    root.display(),
                );
            }
            return Ok(Self::Workspace { root });
        }
        if let Some(root) = find_framework_workspace(project_dir) {
            return Ok(Self::Workspace { root });
        }
        // A duplicate-`runtime-core` graph is a hard error, not a
        // fallback — see `framework_source_from_metadata`.
        if let Some(from_cargo) = resolve_via_cargo_metadata(project_dir, &reg.versions)? {
            return Ok(from_cargo);
        }
        if let Some(from_project) = read_project_framework_dep(project_dir, &reg.versions) {
            return Ok(from_project);
        }
        // Nothing told us how this project pins the framework — this is
        // fresh `idealyst new` scaffolding, with no Cargo.toml yet. Scaffold
        // against the registry: a git pin would make every framework release
        // rebuild the consumer's entire graph.
        Ok(Self::Registry { registry: reg.name, versions: reg.versions })
    }

    /// One-line summary for the "which framework am I building
    /// against?" log line `detect` emits.
    ///
    /// Otherwise the git-defaults fallback is indistinguishable from a
    /// deliberate git pin, so a misdetected project looks identical to
    /// a correctly-detected one right up until the wasm build dies with
    /// a type error naming `Element` twice. Printing the resolved source
    /// makes that visible in one line of `idealyst dev` output.
    pub fn describe(&self) -> String {
        match self {
            Self::Workspace { root } => format!("path {}", root.display()),
            Self::Git { url, refspec } => {
                let (key, value) = refspec.as_pair();
                format!("git {url} ({key} {value})")
            }
            Self::Registry { registry, versions } => format!(
                "registry {registry} ({FRAMEWORK_PKG} {})",
                versions.for_package(FRAMEWORK_PKG).unwrap_or("unknown"),
            ),
        }
    }

    /// True if this source is an in-tree workspace.
    pub fn is_workspace(&self) -> bool {
        matches!(self, Self::Workspace { .. })
    }

    /// Workspace root, when we have one. Some commands (`build-runtime-server`,
    /// `dev`) need this because they reach into the workspace's
    /// `target/` for sidecar binaries or shared caches.
    pub fn workspace_root(&self) -> Option<&Path> {
        match self {
            Self::Workspace { root } => Some(root.as_path()),
            Self::Git { .. } | Self::Registry { .. } => None,
        }
    }

    /// Root for ephemeral wrapper crates. In-tree projects share the
    /// framework workspace's `target/idealyst/` so cargo's build
    /// cache stays warm across `examples/*` rebuilds. External
    /// projects use their own `<project>/target/idealyst/`.
    ///
    /// Under an isolated session ([`set_session_isolation`]) both this and
    /// [`cargo_target_dir`](Self::cargo_target_dir) move under
    /// `target/isolated/<key>/`, so every wrapper and build it holds is
    /// the session's own.
    pub fn wrapper_root(&self, project_dir: &Path) -> PathBuf {
        self.cargo_target_dir(project_dir).join("idealyst")
    }

    /// Cargo target dir to redirect the wrapper crate's build output
    /// to via its `.cargo/config.toml`. Same in-tree-vs-external
    /// distinction as `wrapper_root`.
    pub fn cargo_target_dir(&self, project_dir: &Path) -> PathBuf {
        let target = match self {
            Self::Workspace { root } => root.join("target"),
            Self::Git { .. } | Self::Registry { .. } => project_dir.join("target"),
        };
        isolated_target(target, session_isolation())
    }

    /// Render a `[patch."<git-url>"]` block redirecting every
    /// framework crate to its local path. Required in the generated
    /// wrapper crates so the user's git-pinned `runtime-core`
    /// (and transitive deps) resolves to the **same physical crate**
    /// the wrapper itself uses — without it, cargo treats the
    /// wrapper's path-dep and the user's git-dep as two separate
    /// `runtime_core` instances, producing inscrutable "expected
    /// `Element` but found `Element`" type errors at the
    /// wrapper-→-user-crate boundary.
    ///
    /// Returns an empty string in `Git` mode (wrapper and user
    /// already use the same git rev — no redirect needed).
    pub fn patch_block(&self) -> String {
        let Self::Workspace { root } = self else {
            return String::new();
        };
        // Default git URL the scaffold uses. Anyone running with a
        // forked / mirrored URL via `IDEALYST_FRAMEWORK_GIT_URL`
        // would need a custom patch block; we'll wire that through
        // when someone actually hits the case.
        let url = "https://github.com/IdealystIO/idealyst-native";
        let mut out = format!("\n[patch.\"{}\"]\n", url);
        // Patch EVERY consumable framework crate (workspace members under
        // `crates/`), not a hand-picked subset. The wrapper is its own
        // workspace, so the user's git-pinned deps resolve inside it —
        // any framework crate MISSING from this block resolves from git
        // while its siblings resolve from the local checkout, and the
        // graph ends up with two `runtime_scene`/`runtime_shared`/…
        // instances ("expected `Element`, found `Element`"), which is
        // why the list is discovered rather than hardcoded. Unused
        // entries only cost a cargo warning.
        let crates = Self::workspace_framework_crates(root);
        for (name, dir) in &crates {
            out.push_str(&format!("{name} = {{ path = \"{}\" }}\n", dir.display()));
        }
        // Registry-sourced projects pin the framework by version rather
        // than by git, so the redirect has to cover that source
        // too. Both sections are emitted because one wrapper may be built for
        // either kind of project; an unused `[patch]` costs a cargo warning,
        // whereas a MISSING one costs two `runtime_scene` instances and
        // "expected `Element`, found `Element`".
        let registry = std::env::var("IDEALYST_REGISTRY_NAME")
            .unwrap_or_else(|_| REGISTRY_NAME.to_string());
        out.push_str(&format!("\n[patch.{registry}]\n"));
        for (name, dir) in &crates {
            out.push_str(&format!("{name} = {{ path = \"{}\" }}\n", dir.display()));
        }
        out
    }

    /// Enumerate the framework workspace's consumable crates —
    /// `(package name, manifest dir)` for every workspace member whose
    /// directory sits under `<root>/crates/`. Examples, websites and
    /// benchmarks are members too but are never git-dep'd by consumers,
    /// so they're skipped to keep the generated patch block readable.
    ///
    /// Uses `cargo metadata --no-deps` (fast; no network, no resolve of
    /// the full graph). If cargo can't be run — a broken member manifest
    /// mid-edit, say — fall back to a minimal static list so wrapper
    /// generation still works for the common crates.
    fn workspace_framework_crates(root: &Path) -> Vec<(String, PathBuf)> {
        let run = || -> Result<Vec<(String, PathBuf)>> {
            let out = Command::new("cargo")
                .arg("metadata")
                .arg("--no-deps")
                .arg("--format-version")
                .arg("1")
                .arg("--manifest-path")
                .arg(root.join("Cargo.toml"))
                .output()
                .context("running `cargo metadata` on the framework workspace")?;
            anyhow::ensure!(out.status.success(), "cargo metadata failed");
            let meta: serde_json::Value = serde_json::from_slice(&out.stdout)
                .context("parsing `cargo metadata` output")?;
            let crates_root = root.join("crates");
            let mut crates: Vec<(String, PathBuf)> = meta["packages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|pkg| {
                    let name = pkg["name"].as_str()?;
                    let manifest = Path::new(pkg["manifest_path"].as_str()?);
                    let dir = manifest.parent()?;
                    dir.starts_with(&crates_root)
                        .then(|| (name.to_string(), dir.to_path_buf()))
                })
                .collect();
            crates.sort();
            Ok(crates)
        };
        match run() {
            Ok(crates) if !crates.is_empty() => crates,
            _ => [
                ("runtime-core", "crates/runtime/core"),
                ("runtime-shared", "crates/runtime/shared"),
                ("runtime-scene", "crates/runtime/scene"),
                ("runtime-vocabulary", "crates/runtime/vocabulary"),
                ("runtime-world", "crates/runtime/world"),
                ("runtime-layout", "crates/runtime/layout"),
                ("runtime-macros", "crates/runtime/macros"),
                ("dev-hot", "crates/dev/hot"),
                ("mcp-catalog", "crates/mcp/catalog"),
                ("wire", "crates/dev/wire"),
                ("dev-client", "crates/dev/client"),
                ("dev-server", "crates/dev/server"),
                ("backend-web", "crates/backend/web"),
                ("backend-ssr", "crates/backend/ssr"),
                ("css", "crates/css"),
                ("idea-ui", "crates/ui/idea-ui"),
                ("idea-theme", "crates/ui/idea-theme"),
            ]
            .into_iter()
            .map(|(n, s)| (n.to_string(), root.join(s)))
            .collect(),
        }
    }

    /// Render a single dependency line for a framework crate.
    ///
    /// `subpath` is the directory under the workspace root (e.g.
    /// `crates/runtime/core`) used in workspace mode. In git mode
    /// the package name is taken from the TOML key the caller uses —
    /// cargo accepts `runtime-core = { git = "...", rev = "..." }`
    /// and resolves the matching package in the monorepo.
    pub fn dep(&self, subpath: &str, features: &[&str]) -> String {
        let features_clause = if features.is_empty() {
            String::new()
        } else {
            let list = features
                .iter()
                .map(|f| format!("\"{}\"", f))
                .collect::<Vec<_>>()
                .join(", ");
            format!(", features = [{}]", list)
        };
        match self {
            Self::Workspace { root } => format!(
                "{{ path = \"{}\"{} }}",
                root.join(subpath).display(),
                features_clause,
            ),
            Self::Git { url, refspec } => {
                let (key, value) = refspec.as_pair();
                format!(
                    "{{ git = \"{}\", {} = \"{}\"{} }}",
                    url, key, value, features_clause,
                )
            }
            // `registry` is not optional. Most framework crates have short
            // names that belong to unrelated packages on crates.io — `css`,
            // `wire`, `net`, `table`, `menu`, `video`, `canvas` — so a bare
            // version requirement resolves to a stranger's crate.
            Self::Registry { registry, versions } => {
                // Every crate a generator names must be published. One that
                // is not (`publish = false`) has no requirement to write,
                // and a guessed one would fail later as an unresolvable
                // dependency in a generated manifest the user never wrote.
                let cli_version = versions.for_subpath(subpath).unwrap_or_else(|| {
                    panic!(
                        "{subpath} is not a published framework crate, so a registry-sourced \
                         project cannot depend on it"
                    )
                });
                let aligned = registry_req_for(versions, subpath, &fetch_index_file);
                let version = aligned.as_deref().unwrap_or(cli_version);
                format!(
                    "{{ version = \"{}\", registry = \"{}\"{} }}",
                    version, registry, features_clause,
                )
            }
        }
    }

    /// [`dep`](Self::dep) for a registry source, with the index reader
    /// supplied — the seam the alignment tests drive without a network.
    #[cfg(test)]
    fn registry_dep_with_index(&self, subpath: &str, index: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        match self {
            Self::Registry { versions, .. } => {
                registry_req_for(versions, subpath, index).or_else(|| versions.for_subpath(subpath).map(str::to_string))
            }
            _ => None,
        }
    }

    /// The registry this source resolves from, when it is a registry.
    pub fn registry_name(&self) -> Option<&str> {
        match self {
            Self::Registry { registry, .. } => Some(registry.as_str()),
            _ => None,
        }
    }
}

/// The requirement to write for `subpath` when it is a crate the WRAPPER adds
/// and the app's graph does not contain (see
/// [`FrameworkVersions::aligned_req`]); `None` keeps the CLI's own.
///
/// No index read when the app's framework already shares the CLI's majors
/// (the common case, and the one that keeps an offline build offline). When
/// no release fits, the reason is printed as an error and the CLI's
/// requirement is kept, so cargo's own failure follows a line that says why.
fn registry_req_for(
    versions: &FrameworkVersions,
    subpath: &str,
    index: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let (name, in_app) = versions.crate_at(subpath)?;
    if in_app || versions.app_matches_cli_majors() {
        return None;
    }
    match versions.aligned_req(name, index) {
        Ok(req) => req,
        Err(e) => {
            eprintln!("idealyst: error: {e}");
            None
        }
    }
}

/// One crate's sparse-index file from the framework registry, read with
/// `curl` and cached for the process. `None` when it can't be read (offline,
/// unpublished): the caller keeps the CLI's requirement.
///
/// `curl` rather than an HTTP client for the reason `idealyst update` gives:
/// the CLI links no TLS stack, and curl ships on every host it supports.
fn fetch_index_file(name: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    let mut cache = CACHE.lock().ok()?;
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(hit) = cache.get(name) {
        return hit.clone();
    }
    let index = std::env::var("IDEALYST_REGISTRY_INDEX").ok().filter(|v| !v.is_empty());
    let url = sparse_index_url(index.as_deref().unwrap_or(REGISTRY_INDEX), name);
    let body = std::process::Command::new("curl")
        .args(["-sSLf", "--retry", "2", &url])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    cache.insert(name.to_string(), body.clone());
    body
}

/// `<index>/<prefix>/<name>`, the file a sparse registry serves for one
/// crate (cargo's prefix rules: `1/`, `2/`, `3/<c>/`, `ab/cd/`).
fn sparse_index_url(index: &str, name: &str) -> String {
    let base = index.strip_prefix("sparse+").unwrap_or(index).trim_end_matches('/');
    let lower = name.to_ascii_lowercase();
    let prefix = match lower.len() {
        1 => "1".to_string(),
        2 => "2".to_string(),
        3 => format!("3/{}", &lower[..1]),
        _ => format!("{}/{}", &lower[..2], &lower[2..4]),
    };
    format!("{base}/{prefix}/{lower}")
}

/// `--remap-path-prefix` flags that keep build-machine absolute paths out
/// of a shipped binary.
///
/// **Why this is needed at all.** Every `panic!` / `unwrap` / `expect` /
/// bounds check emits a `&'static core::panic::Location` holding
/// `file!()`, and the panic handler reads it to build its message. That
/// makes the path *live `.rodata`*, not debug info — `wasm-opt
/// --strip-debug` and `strip = "..."` provably cannot remove it (a
/// release web bundle keeps them while retaining only ~157 bytes of
/// custom sections). Without remapping, a bundle built on a laptop ships
/// the developer's home directory, username, toolchain version, and full
/// dependency inventory to every client that loads it.
///
/// **Why the framework paths are absolute in the first place.** The
/// generated wrappers live under `target/idealyst/<app>/<platform>/wrapper`
/// with their own `[workspace]`, and [`FrameworkSource::dep`] spells each
/// framework dep as an absolute `path = "…"`. Cargo hands rustc those
/// absolute paths, so `file!()` expands absolute in every framework crate.
/// Building the same crates as ordinary workspace members (e.g. the
/// `benchmark/` wasm) yields repo-relative paths instead — the wrapper
/// design is what promotes them, so the wrapper build is where this is
/// fixed.
///
/// Four prefixes are covered:
///
/// 1. the framework workspace root (`Workspace` mode only — `Git`-mode
///    checkouts land under `CARGO_HOME` and are caught by 3),
/// 2. the app being built,
/// 3. `CARGO_HOME` — crates.io registry sources *and* git checkouts,
/// 4. the rustc sysroot — `std`/`core`/`alloc` sources.
///
/// **Order is load-bearing.** rustc's `map_prefix` scans the mapping list
/// in reverse and takes the first hit, so the LAST matching entry wins.
/// The app root is pushed after the framework root precisely so an in-tree
/// app (`examples/baseline`, which sits *inside* the framework workspace)
/// maps to `/app` rather than `/idealyst` — the more specific prefix has
/// to be able to win.
///
/// Release builds only. Dev builds keep real paths so a panic in the
/// terminal or devtools stays clickable.
///
/// **Diagnostics are remapped too.** On stable rustc `--remap-path-prefix`
/// is all-or-nothing — it rewrites compiler diagnostics as well as the
/// embedded strings (scoping it to object code needs the unstable
/// `-Zremap-path-scope`). So a *failing* release build reports
/// `/app/src/lib.rs:19` rather than a clickable absolute path. Dev builds
/// are unaffected, which is where iteration happens; set
/// `IDEALYST_NO_PATH_REMAP=1` to opt out for a one-off release build you
/// need to debug.
pub fn remap_path_flags(source: &FrameworkSource, project_root: &Path) -> Vec<String> {
    if remap_disabled(std::env::var("IDEALYST_NO_PATH_REMAP").ok().as_deref()) {
        return Vec::new();
    }
    let mut prefixes: Vec<(PathBuf, &str)> = Vec::new();
    if let FrameworkSource::Workspace { root } = source {
        prefixes.push((root.clone(), "/idealyst"));
    }
    prefixes.push((project_root.to_path_buf(), "/app"));
    if let Some(cargo_home) = cargo_home() {
        prefixes.push((cargo_home, "/cargo"));
    }
    if let Some(sysroot) = rustc_sysroot() {
        prefixes.push((sysroot, "/rust"));
    }
    prefixes
        .into_iter()
        .map(|(from, to)| format!("--remap-path-prefix={}={}", from.display(), to))
        .collect()
}

/// Whether `IDEALYST_NO_PATH_REMAP` asks for path remapping to be skipped.
///
/// Taken as a parameter rather than read here so it can be tested without
/// mutating process-global env state (Rust runs tests in parallel, so an
/// env-var-setting test corrupts its neighbours).
///
/// Set-but-empty counts as unset — that is what `FOO= cmd` produces, and it
/// reads as "no opinion" rather than "opt out". `0` / `false` / `no` are
/// honored as explicit negatives so `IDEALYST_NO_PATH_REMAP=0` doesn't
/// silently do the opposite of what it says.
fn remap_disabled(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        None | Some("") => false,
        Some(v) => !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no"),
    }
}

/// `CARGO_HOME`, or the conventional `~/.cargo` when unset.
fn cargo_home() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("CARGO_HOME") {
        if !explicit.is_empty() {
            return Some(PathBuf::from(explicit));
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo"))
}

/// The active toolchain's sysroot, under which `lib/rustlib/src/rust/library`
/// holds the `std`/`core`/`alloc` sources whose paths reach panic `Location`s.
///
/// Asked of `rustc` rather than assumed to be `~/.rustup/...` so distro and
/// non-rustup toolchains are covered too. Returns `None` if `rustc` can't be
/// run — the caller simply emits one fewer remap.
fn rustc_sysroot() -> Option<PathBuf> {
    let out = std::process::Command::new("rustc")
        .arg("--print")
        .arg("sysroot")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8(out.stdout).ok()?;
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

/// Walk up from `start` looking for the idealyst framework workspace
/// root.
///
/// We require both `[workspace]` AND `crates/runtime/core/Cargo.toml`
/// to exist at the same directory before we'll claim it as the
/// framework workspace. A consumer's project that happens to live
/// inside its *own* unrelated Cargo workspace would otherwise be
/// mistaken for an in-tree idealyst checkout.
fn find_framework_workspace(start: &Path) -> Option<PathBuf> {
    // A relative `start` (e.g. `.`) has no real ancestors to walk —
    // `Path::ancestors()` yields only the literal components, never the
    // actual filesystem parents — so a caller that forgot to canonicalize
    // would silently fail detection and the build would fall through to
    // git-mode. That produces TWO `runtime_core` crate instances (one from
    // the git rev, one from the local path) and every wrapper→user-crate
    // bridge fails with "expected `Element`, found `Element`" at the `mount`
    // bound. Anchor a relative path to CWD first so the walk reaches the
    // real root regardless of caller hygiene.
    let anchored;
    let start = if start.is_absolute() {
        start
    } else {
        anchored = std::env::current_dir().ok()?.join(start);
        anchored.as_path()
    };
    for ancestor in start.ancestors() {
        if is_framework_root(ancestor) {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

fn is_framework_root(root: &Path) -> bool {
    let cargo = root.join("Cargo.toml");
    if !cargo.is_file() {
        return false;
    }
    // The probe path must track where the runtime crate actually
    // lives — a stale one makes examples like `examples/welcome` fall through
    // to git-mode and produce two distinct `runtime_core` crate
    // instances (one from the git rev, one from the local path),
    // failing every wrapper→user-crate type bridge.
    if !root.join("crates/runtime/core/Cargo.toml").is_file() {
        return false;
    }
    let content = fs::read_to_string(&cargo).unwrap_or_default();
    content.contains("[workspace]")
}

/// Ask cargo to resolve the project's graph and report where
/// `runtime-core` actually comes from.
///
/// `cargo metadata` runs the real resolver, so its answer already
/// accounts for workspace inheritance, `[patch]`, `[replace]`,
/// `.cargo/config.toml` `paths` overrides, vendored sources and
/// whatever cargo adds next — none of which the hand-rolled manifest
/// parser below models.
///
/// Returns `Ok(None)` (→ caller falls through) when cargo can't run or
/// reports nothing usable, which covers the `idealyst new` case where
/// there is no manifest yet. Returns `Err` only for a graph that is
/// *provably* broken, i.e. more than one `runtime-core`.
fn resolve_via_cargo_metadata(
    project_dir: &Path,
    defaults: &FrameworkVersions,
) -> Result<Option<FrameworkSource>> {
    let manifest = project_dir.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(None);
    }
    // `CARGO` is set when we're invoked from a cargo subcommand, and
    // points at the exact toolchain's binary — preferable to whatever
    // `cargo` resolves to on PATH under rustup shims.
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let out = Command::new(cargo)
        .arg("metadata")
        .arg("--format-version")
        .arg("1")
        .arg("--manifest-path")
        .arg(&manifest)
        .current_dir(project_dir)
        .output();
    let out = match out {
        Ok(out) => out,
        Err(e) => {
            eprintln!("idealyst: could not run `cargo metadata` ({e}); falling back to reading Cargo.toml");
            return Ok(None);
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        eprintln!("idealyst: `cargo metadata` failed ({first}); falling back to reading Cargo.toml");
        return Ok(None);
    }
    let meta: serde_json::Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("idealyst: could not parse `cargo metadata` output ({e}); falling back to reading Cargo.toml");
            return Ok(None);
        }
    };
    framework_source_from_metadata(&meta, defaults)
}

/// Pull the framework source out of a parsed `cargo metadata` document.
///
/// Split from [`resolve_via_cargo_metadata`] so the interesting logic is
/// testable without shelling out to cargo.
fn framework_source_from_metadata(
    meta: &serde_json::Value,
    defaults: &FrameworkVersions,
) -> Result<Option<FrameworkSource>> {
    let Some(packages) = meta.get("packages").and_then(|p| p.as_array()) else {
        return Ok(None);
    };
    let hits: Vec<&serde_json::Value> = packages
        .iter()
        .filter(|p| p.get("name").and_then(|n| n.as_str()) == Some(FRAMEWORK_PKG))
        .collect();

    match hits.as_slice() {
        [] => Ok(None),
        [only] => Ok(package_to_source(only, packages, defaults)),
        many => {
            // Two `runtime-core`s in one graph can never work: cargo
            // compiles both, their types are nominally distinct, and
            // the app↔wrapper boundary fails to unify. Today that
            // surfaces as "expected `Element`, found `Element`" from
            // deep inside generated code. Say it here instead, while
            // we still know the two sources by name.
            let mut listed: Vec<String> = many.iter().map(|p| describe_metadata_pkg(p)).collect();
            listed.sort();
            listed.dedup();
            anyhow::bail!(
                "this project resolves {} different `{FRAMEWORK_PKG}` crates:\n  {}\n\n\
                 cargo treats those as unrelated crates, so every type crossing the \
                 generated wrapper → app boundary will fail to unify (the classic \
                 \"expected `Element`, found `Element`\"). Point every crate in the \
                 workspace at ONE framework source, or add a `[patch]` unifying them.",
                many.len(),
                listed.join("\n  "),
            )
        }
    }
}

/// `"<source> (<manifest path>)"` for the duplicate-crate error.
fn describe_metadata_pkg(pkg: &serde_json::Value) -> String {
    let source = pkg
        .get("source")
        .and_then(|s| s.as_str())
        .unwrap_or("local path");
    let manifest = pkg
        .get("manifest_path")
        .and_then(|s| s.as_str())
        .unwrap_or("<unknown manifest>");
    format!("{source} ({manifest})")
}

/// Map one resolved `cargo metadata` package to a `FrameworkSource`.
///
/// `None` means "cargo resolved it to something a wrapper dep can't
/// spell" (a registry release, say) — the caller falls through to the
/// git defaults exactly as it did before this branch existed.
fn package_to_source(
    pkg: &serde_json::Value,
    packages: &[serde_json::Value],
    defaults: &FrameworkVersions,
) -> Option<FrameworkSource> {
    match pkg.get("source").and_then(|s| s.as_str()) {
        // `source: null` is cargo's encoding for a path dependency —
        // either a workspace member or a `path = "..."` dep. The
        // manifest path is absolute and already normalized, which is
        // what the deeper wrapper Cargo.toml needs.
        None => {
            let manifest = pkg.get("manifest_path").and_then(|s| s.as_str())?;
            let core_dir = Path::new(manifest).parent()?;
            // Strip `crates/runtime/core` to recover the workspace
            // root. `is_framework_root` is the authoritative check —
            // if the strip lands somewhere that isn't the framework
            // workspace, fall through rather than emit a bad path.
            let root = core_dir.ancestors().nth(3)?;
            is_framework_root(root).then(|| FrameworkSource::Workspace {
                root: root.to_path_buf(),
            })
        }
        Some(s) if s.starts_with("git+") => parse_git_source(s),
        // `registry+sparse+https://…` — a published `runtime-core`. Mirror
        // the app's own graph so the wrapper resolves the identical crates:
        // every framework crate the app resolved is pinned to ITS resolved
        // version (narrowed to major.minor so a patch release does not split
        // the graph), and anything the app does not use yet falls back to
        // the CLI's table. Only packages from the SAME source as
        // `runtime-core` count — several framework crates share a name with
        // an unrelated crates.io package (`css`, `wire`, `net`), and the
        // app may use one of those too.
        Some(s) if s.contains("sparse+") || s.starts_with("registry+") => {
            pkg.get("version").and_then(|v| v.as_str())?;
            let mut versions = defaults.clone();
            for p in packages {
                if p.get("source").and_then(|v| v.as_str()) != Some(s) {
                    continue;
                }
                if let (Some(name), Some(version)) = (
                    p.get("name").and_then(|v| v.as_str()),
                    p.get("version").and_then(|v| v.as_str()),
                ) {
                    versions.pin(name, version);
                }
            }
            Some(FrameworkSource::Registry { registry: REGISTRY_NAME.to_string(), versions })
        }
        Some(_) => None,
    }
}

/// The registry name a generated Cargo.toml should spell.
///
/// Cargo's metadata reports the index URL, never the local alias, and offers
/// no reverse mapping — the alias lives only in the consumer's
/// `.cargo/config.toml`. The framework's registry is the sole alternative
/// registry these projects use, and the CLI writes that config itself, so the
/// name is ours to fix.
pub const REGISTRY_NAME: &str = "idealyst";

/// Sparse index the framework registry is served from.
const REGISTRY_INDEX: &str = "sparse+https://crates.idealyst.io/index/";

/// The `[registries.…]` stanza a generated wrapper needs in its own
/// `.cargo/config.toml`.
///
/// Cargo merges config files up the directory tree, so a wrapper under a
/// project that already defines the registry would inherit it — but a wrapper
/// generated for a project that pins the framework by git would not, and
/// [`FrameworkSource::patch_block`] emits a `[patch.idealyst]` section
/// unconditionally. An undefined registry name there is a hard error
/// ("registry index was not found"), so every wrapper defines it itself
/// rather than hoping an ancestor did.
pub fn registry_config_block() -> String {
    let index = std::env::var("IDEALYST_REGISTRY_INDEX")
        .unwrap_or_else(|_| REGISTRY_INDEX.to_string());
    let name = std::env::var("IDEALYST_REGISTRY_NAME")
        .unwrap_or_else(|_| REGISTRY_NAME.to_string());
    format!("\n[registries.{name}]\nindex = \"{index}\"\n")
}

/// Parse a cargo git source id: `git+<url>[?<ref>]#<sha>`.
///
/// The refspec **form** matters as much as its value: cargo keys crate
/// identity on the whole source id, so a wrapper pinning `rev = <sha>`
/// against an app pinning `tag = v1.2.5` yields two crates even though
/// both name the same commit. The user's form is preserved verbatim.
///
/// A ref-less `git+<url>#<sha>` (the app wrote a bare `git = "..."`,
/// tracking the default branch) returns `None`: [`GitRef`] has no way
/// to spell "no refspec", and guessing one would produce exactly the
/// mismatch this function exists to avoid. Falling through to the git
/// defaults is the pre-existing behavior for that case.
fn parse_git_source(source: &str) -> Option<FrameworkSource> {
    let rest = source.strip_prefix("git+")?;
    let base = rest.split_once('#').map(|(b, _sha)| b).unwrap_or(rest);
    let (url, query) = base.split_once('?')?;
    // Query is `key=value[&key=value...]`; cargo emits one ref key,
    // but scan them all rather than assume position.
    let refspec = query.split('&').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        let value = percent_decode(value);
        match key {
            "tag" => Some(GitRef::Tag(value)),
            "branch" => Some(GitRef::Branch(value)),
            "rev" => Some(GitRef::Rev(value)),
            _ => None,
        }
    })?;
    Some(FrameworkSource::Git { url: url.to_string(), refspec })
}

/// Minimal `%XX` decoding for git source query values.
///
/// Branch names legitimately contain `/` (`release/1.2`), which cargo
/// percent-encodes into the source id. Emitting the encoded form back
/// into a Cargo.toml would fail to check out. Malformed escapes are
/// passed through untouched rather than dropped.
fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Parse `<project>/Cargo.toml` and extract the `runtime-core` dep
/// as a `FrameworkSource`. Fallback for when `cargo metadata` can't
/// run; supports the common forms:
///
/// - `runtime-core = { git = "<url>", rev = "<sha>" }` → `Git`.
/// - `runtime-core = { git = "<url>", branch = "<b>" }` → `Git`
///   with rev set to the branch name (cargo accepts branches).
/// - `runtime-core = { path = "/p/to/crates/runtime/core" }` → strip
///   `/crates/runtime/core` to get the workspace root and emit
///   `Workspace`. (Falls through to git defaults if the path
///   doesn't end with the expected suffix.)
/// - `runtime-core = { workspace = true }` → re-read the real spec
///   from the workspace root's `[workspace.dependencies]`.
///
/// Returns `None` if the project has no `runtime-core` dep, or
/// the dep is in a form we can't interpret (e.g. plain version
/// string, custom registries). Callers fall back to the git
/// defaults in those cases.
fn read_project_framework_dep(
    project_dir: &Path,
    defaults: &FrameworkVersions,
) -> Option<FrameworkSource> {
    let raw = fs::read_to_string(project_dir.join("Cargo.toml")).ok()?;
    let parsed: toml::Value = toml::from_str(&raw).ok()?;
    let table = parsed
        .get("dependencies")?
        .get(FRAMEWORK_PKG)?
        .as_table()?;

    // `{ workspace = true }` carries no spec of its own — the real one
    // lives in the workspace root's `[workspace.dependencies]`, and any
    // relative `path` in it is relative to THAT manifest, not this one.
    if table.get("workspace").and_then(|v| v.as_bool()) == Some(true) {
        let root_dir = find_cargo_workspace_root(project_dir)?;
        let root_raw = fs::read_to_string(root_dir.join("Cargo.toml")).ok()?;
        let root_parsed: toml::Value = toml::from_str(&root_raw).ok()?;
        let inherited = root_parsed
            .get("workspace")?
            .get("dependencies")?
            .get(FRAMEWORK_PKG)?
            .as_table()?;
        return framework_dep_from_table(inherited, &root_dir, defaults);
    }

    framework_dep_from_table(table, project_dir, defaults)
}

/// Interpret one `runtime-core` dep table. `base_dir` is the directory
/// holding the manifest the table was written in — a relative `path`
/// resolves against it, per cargo's rules.
fn registry_dep_from_table(dep: &toml::Table, defaults: &FrameworkVersions) -> Option<FrameworkSource> {
    let registry = dep.get("registry")?.as_str()?;
    let version = dep.get("version")?.as_str()?;
    // The manifest names only `runtime-core`'s requirement; every other
    // crate falls back to the CLI's table. (`pin` narrows to major.minor:
    // the wrapper must not pin a patch the app has not.)
    let mut versions = defaults.clone();
    versions.pin(FRAMEWORK_PKG, version);
    Some(FrameworkSource::Registry { registry: registry.to_string(), versions })
}

fn framework_dep_from_table(
    table: &toml::Table,
    base_dir: &Path,
    defaults: &FrameworkVersions,
) -> Option<FrameworkSource> {
    if let Some(path_str) = table.get("path").and_then(|v| v.as_str()) {
        // Resolve against `base_dir` and canonicalize so the recovered
        // workspace root is ABSOLUTE. This matters because the
        // generated wrapper Cargo.toml lives deeper
        // (`<root>/target/idealyst/<proj>/<platform>/wrapper`) and cargo
        // resolves a wrapper `path = ...` dep relative to the wrapper
        // file — a relative root copied verbatim (e.g. `../idealyst-native`)
        // would resolve to the wrong place and the build fails with
        // "failed to load manifest for dependency `backend-web`".
        let raw_core = PathBuf::from(path_str);
        let core_path = if raw_core.is_absolute() {
            raw_core
        } else {
            base_dir.join(&raw_core)
        };
        // canonicalize() also collapses `..` segments; fall back to the
        // un-canonicalized join if the path doesn't exist yet.
        let core_path = core_path.canonicalize().unwrap_or(core_path);
        // Strip `crates/runtime/core` (3 ancestors up) to recover
        // the workspace root. `is_framework_root` is the
        // authoritative check — if the strip lands somewhere that
        // doesn't look like the framework workspace, fall through.
        let trimmed = core_path
            .ancestors()
            .nth(3)
            .map(|p| p.to_path_buf());
        if let Some(root) = trimmed {
            if is_framework_root(&root) {
                return Some(FrameworkSource::Workspace { root });
            }
        }
        return None;
    }

    // A registry dep before a git one: `{ version, registry }` carries no
    // `git` key, so this only fires when the project pins the registry.
    if let Some(reg) = registry_dep_from_table(table, defaults) {
        return Some(reg);
    }

    let url = table.get("git").and_then(|v| v.as_str())?.to_string();
    // Preserve the user's choice of refspec — emitting `rev = "v0.1.0"`
    // when the project specifies `tag = "v0.1.0"` would round-trip as
    // an invalid commit hash. Order matches cargo's: rev > tag > branch.
    let refspec = if let Some(s) = table.get("rev").and_then(|v| v.as_str()) {
        GitRef::Rev(s.to_string())
    } else if let Some(s) = table.get("tag").and_then(|v| v.as_str()) {
        GitRef::Tag(s.to_string())
    } else if let Some(s) = table.get("branch").and_then(|v| v.as_str()) {
        GitRef::Branch(s.to_string())
    } else {
        return None;
    };
    Some(FrameworkSource::Git { url, refspec })
}

/// Nearest ancestor manifest declaring `[workspace]` — the root a
/// `{ workspace = true }` dep inherits from.
///
/// Unlike [`find_framework_workspace`] this does NOT require the
/// directory to be a framework checkout; it's looking for the *user's*
/// workspace. Starts at `start` itself, since a workspace root can also
/// be a package (the `[workspace]` + `[package]` combo).
fn find_cargo_workspace_root(start: &Path) -> Option<PathBuf> {
    let anchored;
    let start = if start.is_absolute() {
        start
    } else {
        anchored = std::env::current_dir().ok()?.join(start);
        anchored.as_path()
    };
    for ancestor in start.ancestors() {
        let manifest = ancestor.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&manifest) else {
            continue;
        };
        let Ok(parsed) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        if parsed.get("workspace").is_some() {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

/// The framework workspace root, or a clear error — for call sites
/// that genuinely need an in-tree workspace (runtime-server mode, `dev`
/// server) and must fail clearly when run outside the framework checkout.
pub fn require_workspace_root(start: &Path) -> Result<PathBuf> {
    find_framework_workspace(start).with_context(|| {
        format!(
            "could not find the idealyst framework workspace walking up from {}. \
             This command requires an in-tree checkout — install the framework \
             alongside your project or run it from inside `idealyst-native/`.",
            start.display(),
        )
    })
}

#[cfg(test)]
mod tests {
    //! Regression coverage for the out-of-tree runtime-server / build path:
    //! an installed CLI run against a project nowhere near an
    //! `idealyst-native/` checkout must not bail with "could not find the
    //! idealyst framework workspace…". `FrameworkSource::detect` falls
    //! back to the project's own `runtime-core` dep, and finally to
    //! compile-time defaults — never to a workspace requirement.
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Tempdir under `std::env::temp_dir()` that cleans itself up on
    /// drop.
    struct TempProject {
        path: PathBuf,
    }

    impl TempProject {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("idealyst-source-test-{label}-{nanos}-{seq}"));
            fs::create_dir_all(&path).expect("create tempdir");
            // Canonicalize so the path returned matches what `detect`
            // sees after its own canonicalize calls — macOS routes
            // `/var/folders/...` through `/private/var/folders/...`.
            let canon = fs::canonicalize(&path).expect("canonicalize tempdir");
            Self { path: canon }
        }

        fn write_cargo(&self, body: &str) {
            fs::write(self.path.join("Cargo.toml"), body).expect("write Cargo.toml");
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    /// A table shaped like the real one: crates on different majors and
    /// minors, which is the whole reason the table is per-crate.
    fn table() -> FrameworkVersions {
        FrameworkVersions::new([
            ("crates/runtime/core", "runtime-core", "1.11.0"),
            ("crates/runtime/world", "runtime-world", "1.8.0"),
            ("crates/backend/web", "backend-web", "2.5.0"),
            ("crates/css", "css", "1.5.4"),
        ])
    }

    fn registry_defaults() -> RegistryDefaults {
        RegistryDefaults {
            name: "idealyst".into(),
            index: "sparse+https://crates.idealyst.io/index/".into(),
            versions: table(),
        }
    }

    fn git_defaults() -> GitDefaults {
        GitDefaults {
            url: "https://example.invalid/framework.git".to_string(),
            refspec: GitRef::Tag("v0.0.1".to_string()),
        }
    }

    /// Out-of-tree project pinning the framework with `git = ".." rev = ".."`
    /// must resolve to `Git`, NOT bail with the workspace error.
    #[test]
    fn detect_out_of_tree_git_rev_yields_git_source() {
        let proj = TempProject::new("git-rev");
        proj.write_cargo(
            r#"
[package]
name = "demo"
version = "0.0.1"
edition = "2021"

[dependencies]
runtime-core = { git = "https://github.com/IdealystIO/idealyst-native", rev = "deadbeef" }
"#,
        );

        let src = FrameworkSource::detect(&proj.path, git_defaults(), registry_defaults())
            .expect("detect must succeed on out-of-tree projects");

        match &src {
            FrameworkSource::Git { url, refspec } => {
                assert_eq!(url, "https://github.com/IdealystIO/idealyst-native");
                assert!(matches!(refspec, GitRef::Rev(s) if s == "deadbeef"));
            }
            FrameworkSource::Registry { registry, .. } => panic!(
                "expected the project's git pin to win, got registry {registry}"
            ),
            FrameworkSource::Workspace { root } => panic!(
                "expected Git source, got Workspace {{ root: {} }} — \
                 the out-of-tree path is regressing back to workspace-required",
                root.display()
            ),
        }
        assert!(src.workspace_root().is_none());
    }

    /// Tag-pinned scaffolds (what `idealyst new` emits when HEAD has a
    /// release tag) must round-trip as `Tag`, not be re-emitted as `rev`.
    #[test]
    fn detect_out_of_tree_git_tag_preserves_tag_refspec() {
        let proj = TempProject::new("git-tag");
        proj.write_cargo(
            r#"
[package]
name = "demo"
version = "0.0.1"
edition = "2021"

[dependencies]
runtime-core = { git = "https://github.com/IdealystIO/idealyst-native", tag = "v0.1.0" }
"#,
        );

        let src = FrameworkSource::detect(&proj.path, git_defaults(), registry_defaults()).expect("detect");
        match src {
            FrameworkSource::Git { refspec: GitRef::Tag(t), .. } => assert_eq!(t, "v0.1.0"),
            other => panic!("expected Git/Tag, got {other:?}"),
        }
    }

    /// Project with no `runtime-core` dep at all → fall back to the
    /// CLI's compile-time git defaults. Covers the very-first
    /// `idealyst new` step before the scaffold's Cargo.toml is written.
    #[test]
    fn detect_falls_back_to_the_registry_when_project_has_no_framework_dep() {
        let proj = TempProject::new("nodep");
        proj.write_cargo(
            r#"
[package]
name = "demo"
version = "0.0.1"
edition = "2021"

[dependencies]
"#,
        );

        let src = FrameworkSource::detect(&proj.path, git_defaults(), registry_defaults())
            .expect("detect");
        match src {
            FrameworkSource::Registry { registry, versions } => {
                assert_eq!(registry, "idealyst");
                assert_eq!(versions, table(), "a fresh scaffold pins the CLI's table as-is");
            }
            other => panic!("expected the registry fallback, got {other:?}"),
        }
    }

    /// A project that already pins the framework by version + registry keeps
    /// that pin, so the generated wrapper resolves the identical crate. The
    /// version is narrowed to major.minor — pinning a patch the app has not
    /// would give cargo two `runtime-core`s and nothing would type-check
    /// across the wrapper boundary.
    #[test]
    fn detect_preserves_a_projects_registry_pin() {
        let proj = TempProject::new("regdep");
        proj.write_cargo(
            r#"
[package]
name = "demo"
version = "0.0.1"
edition = "2021"

[dependencies]
runtime-core = { version = "1.5.2", registry = "idealyst" }
"#,
        );

        let src = FrameworkSource::detect(&proj.path, git_defaults(), registry_defaults())
            .expect("detect");
        match src {
            FrameworkSource::Registry { registry, versions } => {
                assert_eq!(registry, "idealyst");
                // `^1.5.2` and the CLI's `^1.11` unify to one copy, and the
                // generated wrapper source needs 1.11 — so the CLI's floor
                // wins inside the range (see `FrameworkVersions::pin`).
                assert_eq!(
                    versions.for_package("runtime-core"),
                    Some("1.11"),
                    "never below the template's floor within one major"
                );
                assert_eq!(
                    versions.for_subpath("crates/backend/web"),
                    Some("2.5"),
                    "crates the manifest doesn't name keep their own table entry"
                );
            }
            other => panic!("expected the project's registry pin, got {other:?}"),
        }
    }

    /// The emitted dep table must always name the registry. Most framework
    /// crates share a name with an unrelated crates.io package, so a bare
    /// version requirement silently resolves to a stranger's crate.
    #[test]
    fn registry_dep_names_the_registry_and_carries_features() {
        let src = FrameworkSource::Registry { registry: "idealyst".into(), versions: table() };
        assert_eq!(
            src.dep("crates/runtime/core", &["async-driver"]),
            r#"{ version = "1.11", registry = "idealyst", features = ["async-driver"] }"#
        );
        assert_eq!(
            src.dep("crates/css", &[]),
            r#"{ version = "1.5", registry = "idealyst" }"#
        );
    }

    /// Regression: `Registry` carried ONE version for every framework crate.
    /// A fresh scaffold wrote the CLI's `"1.5"` for `backend-web`, which is
    /// on 2.x, and an existing project copied runtime-core's `"1.11"` onto
    /// `runtime-world`, which is at 1.8 — both unsatisfiable, so
    /// `idealyst new --lib` and registry-mode wrappers failed to resolve.
    /// Each crate now gets its own requirement.
    #[test]
    fn regression_each_registry_crate_gets_its_own_version() {
        let src = FrameworkSource::Registry { registry: "idealyst".into(), versions: table() };
        assert_eq!(src.dep("crates/backend/web", &[]), r#"{ version = "2.5", registry = "idealyst" }"#);
        assert_eq!(src.dep("crates/runtime/world", &[]), r#"{ version = "1.8", registry = "idealyst" }"#);
        assert_eq!(src.dep("crates/runtime/core", &[]), r#"{ version = "1.11", registry = "idealyst" }"#);
    }

    /// An existing registry project: every framework crate its graph
    /// resolved is pinned to the version it resolved, so the wrapper
    /// unifies with the app's copies; a crate the app doesn't use keeps the
    /// table's requirement. A crates.io package sharing a framework crate's
    /// name (`css`) must not pin ours.
    #[test]
    fn metadata_pins_each_resolved_framework_crate() {
        let reg = "registry+sparse+https://crates.idealyst.io/index/";
        let meta = metadata_with(serde_json::json!([
            { "name": "runtime-core", "version": "1.12.3", "source": reg, "manifest_path": "/r/core/Cargo.toml" },
            { "name": "runtime-world", "version": "1.7.0", "source": reg, "manifest_path": "/r/world/Cargo.toml" },
            { "name": "css", "version": "0.4.1",
              "source": "registry+https://github.com/rust-lang/crates.io-index", "manifest_path": "/c/css/Cargo.toml" },
        ]));
        match framework_source_from_metadata(&meta, &table()).expect("single hit") {
            Some(FrameworkSource::Registry { versions, .. }) => {
                assert_eq!(versions.for_subpath("crates/runtime/core"), Some("1.12"), "app ahead of the CLI: the app's");
                assert_eq!(versions.for_subpath("crates/runtime/world"), Some("1.8"), "app behind the CLI: the CLI's floor");
                assert_eq!(versions.for_subpath("crates/backend/web"), Some("2.5"), "not in the graph: table");
                assert_eq!(versions.for_subpath("crates/css"), Some("1.5"), "crates.io `css` is not ours");
            }
            other => panic!("expected Registry, got {other:?}"),
        }
    }

    /// The published-or-not rule: `path` + `version` is a published crate
    /// keyed by its subpath; a path-only entry (an unpublished crate, which
    /// `premint-dump` was until LumiTask #2864) stays out of the table.
    #[test]
    fn workspace_manifest_table_holds_only_published_crates() {
        let v = FrameworkVersions::from_workspace_manifest(
            r#"
[workspace.dependencies]
runtime-core = { path = "crates/runtime/core", version = "12.1.0", registry = "idealyst" }
wasm-split = { path = "crates/tools/wasm-split/wasm-split", package = "wasm-splitter", version = "1.5.2", registry = "idealyst" }
lint = { path = "crates/tools/lint" }
serde = { version = "1" }
"#,
        );
        assert_eq!(v.for_subpath("crates/runtime/core"), Some("12.1"));
        assert_eq!(v.for_package("wasm-splitter"), Some("1.5"));
        assert_eq!(v.for_subpath("crates/tools/lint"), None);
        assert_eq!(v.for_package("serde"), None);
        assert_eq!(FrameworkVersions::from_workspace_manifest("not toml ["), FrameworkVersions::default());
    }

    /// Regression: a wrapper pinned BELOW the CLI's own requirement could
    /// not compile its own generated source. The app's lock held
    /// backend-ios-mobile 1.13.0, the pin narrowed the wrapper's
    /// requirement to `1.13`, and the iOS template's call to
    /// `deliver_inbound_link` (new in 1.14) failed with E0425. Within one
    /// compatible range the CLI's floor wins; across ranges the app's
    /// version does (a raise there would mean two copies of the crate).
    #[test]
    fn regression_pin_never_drops_below_the_templates_floor() {
        let mut v = FrameworkVersions::new([
            ("crates/backend/ios/mobile", "backend-ios-mobile", "1.14.0"),
            ("crates/backend/web", "backend-web", "2.5.0"),
            ("crates/x", "zero", "0.3.0"),
        ]);
        v.pin("backend-ios-mobile", "1.13.0");
        assert_eq!(v.for_package("backend-ios-mobile"), Some("1.14"), "raised to the template's floor");
        v.pin("backend-web", "1.9.0");
        assert_eq!(v.for_package("backend-web"), Some("1.9"), "another major: the app's, never a second copy");
        v.pin("zero", "0.2.0");
        assert_eq!(v.for_package("zero"), Some("0.2"), "0.x minors are separate ranges");
        v.pin("backend-ios-mobile", "1.15.2");
        assert_eq!(v.for_package("backend-ios-mobile"), Some("1.15"), "an app ahead of the CLI keeps its version");
    }

    /// The Linux framework the CLI's own table describes, and the
    /// host-gtk index the registry serves: 2.0.0 builds on
    /// runtime-vocabulary 3.x, 3.0.0 on 4.x.
    fn gtk_table() -> FrameworkVersions {
        FrameworkVersions::new([
            ("crates/runtime/core", "runtime-core", "3.2.0"),
            ("crates/runtime/vocabulary", "runtime-vocabulary", "4.1.0"),
            ("crates/host/gtk", "host-gtk", "3.0.0"),
        ])
    }
    const HOST_GTK_INDEX: &str = concat!(
        r#"{"name":"host-gtk","vers":"2.0.0","deps":[{"name":"runtime-vocabulary","req":"^3.6.0","kind":"normal"},{"name":"runtime-core","req":"^2.2.0","kind":"normal"}],"yanked":false}"#,
        "\n",
        r#"{"name":"host-gtk","vers":"3.0.0","deps":[{"name":"runtime-vocabulary","req":"^4.1.0","kind":"normal"},{"name":"runtime-core","req":"^3.2.0","kind":"normal"},{"name":"gtk4","req":"^0.9","registry":"https://github.com/rust-lang/crates.io-index"}],"yanked":false}"#,
        "\n",
    );

    /// Regression (Idea Chat): a wrapper-only crate kept the CLI's own
    /// requirement whatever the app ran on. An app on runtime-core 2.2 /
    /// runtime-vocabulary 3.6 got `host-gtk = "3.0"`, which needs
    /// runtime-vocabulary 4 — two vocabulary copies, 28 × E0277. It now
    /// takes the newest host-gtk whose framework deps accept the app's.
    #[test]
    fn regression_a_wrapper_only_crate_follows_the_apps_framework() {
        let mut v = gtk_table();
        v.pin("runtime-core", "2.2.0");
        v.pin("runtime-vocabulary", "3.6.0");
        let src = FrameworkSource::Registry { registry: "idealyst".into(), versions: v };
        let index = |name: &str| (name == "host-gtk").then(|| HOST_GTK_INDEX.to_string());
        assert_eq!(src.registry_dep_with_index("crates/host/gtk", &index).as_deref(), Some("2.0"));
    }

    /// An app on the CLI's own majors needs no lookup — the CLI's table
    /// already fits, and an offline build must stay offline.
    #[test]
    fn an_app_on_the_clis_majors_reads_no_index() {
        let mut v = gtk_table();
        v.pin("runtime-core", "3.2.1");
        v.pin("runtime-vocabulary", "4.1.0");
        let src = FrameworkSource::Registry { registry: "idealyst".into(), versions: v };
        let index = |_: &str| -> Option<String> { panic!("no index read expected") };
        assert_eq!(src.registry_dep_with_index("crates/host/gtk", &index).as_deref(), Some("3.0"));
    }

    /// No release fits: keep the CLI's requirement, and say what the newest
    /// release needs that the app lacks.
    #[test]
    fn no_compatible_release_names_what_the_app_lacks() {
        let mut v = gtk_table();
        v.pin("runtime-vocabulary", "2.9.0");
        let entries = app_compat::parse_index(HOST_GTK_INDEX);
        let app = v.app_resolved();
        assert!(app_compat::newest_compatible(&entries, &app).is_none());
        let why = app_compat::blockers(&entries, &app);
        assert!(why.contains("release 3.0.0 needs runtime-vocabulary ^4.1.0, the app has 2.9.0"), "{why}");
        let index = |_: &str| Some(HOST_GTK_INDEX.to_string());
        assert!(v.aligned_req("host-gtk", &index).is_err());
        let src = FrameworkSource::Registry { registry: "idealyst".into(), versions: v };
        assert_eq!(src.registry_dep_with_index("crates/host/gtk", &index).as_deref(), Some("3.0"));
    }

    #[test]
    fn sparse_index_urls_follow_cargos_prefix_rules() {
        let i = "sparse+https://crates.idealyst.io/index/";
        assert_eq!(sparse_index_url(i, "host-gtk"), "https://crates.idealyst.io/index/ho/st/host-gtk");
        assert_eq!(sparse_index_url(i, "css"), "https://crates.idealyst.io/index/3/c/css");
        assert_eq!(sparse_index_url(i, "qr"), "https://crates.idealyst.io/index/2/qr");
    }

    #[test]
    fn requirements_narrow_to_major_minor() {
        assert_eq!(major_minor("1.11.0").as_deref(), Some("1.11"));
        assert_eq!(major_minor("^2.5").as_deref(), Some("2.5"));
        assert_eq!(major_minor("=0.2.1").as_deref(), Some("0.2"));
        assert_eq!(major_minor("1").as_deref(), Some("1.0"));
        assert_eq!(major_minor("*"), None);
    }

    /// A generator naming an UNPUBLISHED crate in registry mode would write
    /// a dependency nothing can resolve. Fail at the call, naming the crate.
    #[test]
    #[should_panic(expected = "crates/tools/premint-dump is not a published framework crate")]
    fn an_unpublished_crate_has_no_registry_dep() {
        let src = FrameworkSource::Registry { registry: "idealyst".into(), versions: table() };
        src.dep("crates/tools/premint-dump", &[]);
    }

    /// `--isolated <key>` moves a session's target dir and wrapper root
    /// under `target/isolated/<key>/`; the key must be one plain path
    /// component. (The process-wide setter is exercised by the CLI's dev
    /// session, not here: a test that set it would move every other test's
    /// paths in this binary.)
    #[test]
    fn an_isolated_target_is_a_subdir_of_the_shared_one() {
        let t = PathBuf::from("/w/target");
        assert_eq!(isolated_target(t.clone(), None), t);
        assert_eq!(isolated_target(t.clone(), Some("test")), PathBuf::from("/w/target/isolated/test"));
        for ok in ["test", "e2e-2", "a_b", "X9"] {
            validate_isolation_key(ok).unwrap();
        }
        for bad in ["", "../x", "a/b", "a b", ".", &"k".repeat(65)] {
            assert!(validate_isolation_key(bad).is_err(), "{bad:?} accepted");
        }
    }

    /// In Git mode the wrapper and target dirs must be project-local —
    /// runtime-server wrappers under `<project>/target/idealyst/...` is what makes
    /// the out-of-tree CLI work; any path leaking back to a workspace
    /// root re-introduces the in-tree requirement.
    #[test]
    fn git_mode_wrapper_and_target_dirs_are_project_local() {
        let proj = TempProject::new("paths");
        let src = FrameworkSource::Git {
            url: "https://example.invalid/framework.git".into(),
            refspec: GitRef::Rev("abc".into()),
        };
        assert_eq!(src.wrapper_root(&proj.path), proj.path.join("target/idealyst"));
        assert_eq!(src.cargo_target_dir(&proj.path), proj.path.join("target"));
        assert!(src.workspace_root().is_none());
    }

    /// `FrameworkSource::dep` for Git mode must emit a usable cargo
    /// dep table. The wrappers paste this directly into the generated
    /// `Cargo.toml`, so a malformed string would surface as a cargo
    /// parse error at first build.
    #[test]
    fn git_mode_dep_emits_cargo_table_with_refspec_and_features() {
        let src = FrameworkSource::Git {
            url: "https://example.invalid/framework.git".into(),
            refspec: GitRef::Rev("c77425a".into()),
        };
        let line = src.dep("crates/framework/core", &["hot-reload"]);
        assert!(line.contains("git = \"https://example.invalid/framework.git\""));
        assert!(line.contains("rev = \"c77425a\""));
        assert!(line.contains("features = [\"hot-reload\"]"));
        assert!(!line.contains("path ="));
    }

    /// A project that path-deps the framework with a RELATIVE path must
    /// resolve to a `Workspace` whose root is ABSOLUTE. The generated
    /// wrapper Cargo.toml lives deeper than the project, and cargo
    /// resolves its `path = ...` deps relative to the wrapper file — a
    /// relative root copied verbatim resolved to a non-existent
    /// directory and failed the web/ios wrapper build with "failed to
    /// load manifest for dependency `backend-web`".
    #[test]
    fn relative_path_dep_resolves_to_absolute_workspace_root() {
        // Lay out a fake framework checkout and a sibling project under a
        // shared temp parent, so the project's dep can be `../fw/...`.
        let parent = TempProject::new("relpath-parent");
        let fw = parent.path.join("fw");
        fs::create_dir_all(fw.join("crates/runtime/core")).expect("mk fw tree");
        fs::write(fw.join("Cargo.toml"), "[workspace]\n").expect("fw root Cargo.toml");
        fs::write(
            fw.join("crates/runtime/core/Cargo.toml"),
            "[package]\nname = \"runtime-core\"\nversion = \"0.0.1\"\n",
        )
        .expect("fw core Cargo.toml");

        let proj = parent.path.join("proj");
        fs::create_dir_all(&proj).expect("mk proj");
        fs::write(
            proj.join("Cargo.toml"),
            r#"
[package]
name = "demo"
version = "0.0.1"
edition = "2021"

[dependencies]
runtime-core = { path = "../fw/crates/runtime/core" }
"#,
        )
        .expect("write proj Cargo.toml");

        let src = FrameworkSource::detect(&proj, git_defaults(), registry_defaults()).expect("detect");
        match src {
            FrameworkSource::Workspace { root } => {
                assert!(
                    root.is_absolute(),
                    "workspace root must be absolute so the deeper wrapper \
                     Cargo.toml resolves it correctly; got {}",
                    root.display()
                );
                assert_eq!(
                    root,
                    fs::canonicalize(&fw).expect("canon fw"),
                    "root should be the framework checkout, canonicalized"
                );
            }
            FrameworkSource::Git { .. } => {
                panic!("relative path dep must resolve to Workspace, not Git")
            }
            FrameworkSource::Registry { registry, .. } => panic!(
                "expected a workspace path, got registry {registry}"
            ),
        }
    }

    // ---------------------------------------------------------------
    // Workspace-inherited framework deps (`{ workspace = true }`).
    //
    // The regression: a multi-crate app writes `runtime-core =
    // { workspace = true }` in the member and the real spec in the root's
    // `[workspace.dependencies]`. The manifest parser only looked at the
    // member, found neither `path` nor `git`, and silently fell through to
    // the CLI's compile-time git default — so the wrapper built against a
    // released tag while the app built against the local checkout. Two
    // `runtime_core` instances, and `mount` fails with "expected
    // `Element`, found `Element`".
    // ---------------------------------------------------------------

    /// Lay out a directory that `is_framework_root` will accept.
    fn fake_framework(at: &Path) -> PathBuf {
        fs::create_dir_all(at.join("crates/runtime/core")).expect("mk fw tree");
        fs::write(at.join("Cargo.toml"), "[workspace]\n").expect("fw root Cargo.toml");
        fs::write(
            at.join("crates/runtime/core/Cargo.toml"),
            "[package]\nname = \"runtime-core\"\nversion = \"0.0.1\"\n",
        )
        .expect("fw core Cargo.toml");
        fs::canonicalize(at).expect("canon fw")
    }

    /// A workspace MEMBER inheriting `runtime-core` from the root must
    /// resolve the root's spec — and resolve its relative `path`
    /// against the ROOT's directory, not the member's.
    ///
    /// Resolving against the member would land at
    /// `<root>/crates/idealyst-native/...`, fail `is_framework_root`,
    /// and fall through to git defaults — the same silent mismatch with
    /// a fix nominally in place.
    #[test]
    fn workspace_member_inherits_framework_path_dep_from_root() {
        let parent = TempProject::new("ws-inherit");
        let fw = fake_framework(&parent.path.join("fw"));

        let root = parent.path.join("app");
        let member = root.join("crates/app-main");
        fs::create_dir_all(&member).expect("mk member");
        fs::write(
            root.join("Cargo.toml"),
            r#"
[workspace]
members = ["crates/app-main"]

[workspace.dependencies]
runtime-core = { path = "../fw/crates/runtime/core" }
"#,
        )
        .expect("write root Cargo.toml");
        fs::write(
            member.join("Cargo.toml"),
            r#"
[package]
name = "app-main"
version = "0.0.1"
edition = "2021"

[dependencies]
runtime-core = { workspace = true }
"#,
        )
        .expect("write member Cargo.toml");

        match read_project_framework_dep(&member, &table()) {
            Some(FrameworkSource::Workspace { root: found }) => assert_eq!(
                found, fw,
                "the member's relative path must resolve against the workspace root",
            ),
            other => panic!(
                "workspace-inherited path dep must resolve to the framework \
                 checkout, got {other:?} — this is the silent git-default \
                 fallback that produces two `runtime_core` instances",
            ),
        }
    }

    /// Same inheritance path, git flavour: the root's refspec form must
    /// survive so the wrapper and the app land on one source id.
    #[test]
    fn workspace_member_inherits_framework_git_dep_from_root() {
        let parent = TempProject::new("ws-inherit-git");
        let root = parent.path.join("app");
        let member = root.join("crates/app-main");
        fs::create_dir_all(&member).expect("mk member");
        fs::write(
            root.join("Cargo.toml"),
            r#"
[workspace]
members = ["crates/app-main"]

[workspace.dependencies]
runtime-core = { git = "https://github.com/IdealystIO/idealyst-native", tag = "1.2.5" }
"#,
        )
        .expect("write root Cargo.toml");
        fs::write(
            member.join("Cargo.toml"),
            "[package]\nname = \"app-main\"\nversion = \"0.0.1\"\n\n\
             [dependencies]\nruntime-core = { workspace = true }\n",
        )
        .expect("write member Cargo.toml");

        match read_project_framework_dep(&member, &table()) {
            Some(FrameworkSource::Git { url, refspec: GitRef::Tag(t) }) => {
                assert_eq!(url, "https://github.com/IdealystIO/idealyst-native");
                assert_eq!(t, "1.2.5");
            }
            other => panic!("expected the root's Git/Tag spec, got {other:?}"),
        }
    }

    // ---------------------------------------------------------------
    // `cargo metadata` — the authoritative branch. Exercised against
    // synthetic documents so the tests don't shell out or need network.
    // ---------------------------------------------------------------

    fn metadata_with(packages: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "packages": packages })
    }

    /// A path-resolved `runtime-core` (`source: null`) becomes a
    /// `Workspace` rooted three levels above `crates/runtime/core`.
    #[test]
    fn metadata_path_package_yields_workspace_root() {
        let parent = TempProject::new("meta-path");
        let fw = fake_framework(&parent.path.join("fw"));
        let meta = metadata_with(serde_json::json!([
            { "name": "some-other-crate", "source": serde_json::Value::Null,
              "manifest_path": "/elsewhere/Cargo.toml" },
            { "name": "runtime-core", "source": serde_json::Value::Null,
              "manifest_path": fw.join("crates/runtime/core/Cargo.toml").to_str().unwrap() },
        ]));

        match framework_source_from_metadata(&meta, &table()).expect("single hit is not an error") {
            Some(FrameworkSource::Workspace { root }) => assert_eq!(root, fw),
            other => panic!("expected Workspace, got {other:?}"),
        }
    }

    /// Two `runtime-core`s in one graph is the failure this whole
    /// module exists to prevent. Report it here — naming both sources —
    /// rather than letting it surface as a type error inside generated
    /// code that names `Element` twice.
    #[test]
    fn metadata_duplicate_framework_crates_is_a_hard_error() {
        let meta = metadata_with(serde_json::json!([
            { "name": "runtime-core", "source": serde_json::Value::Null,
              "manifest_path": "/local/fw/crates/runtime/core/Cargo.toml" },
            { "name": "runtime-core",
              "source": "git+https://github.com/IdealystIO/idealyst-native?tag=1.2.5#abc123",
              "manifest_path": "/cargo/git/checkouts/idealyst/abc123/crates/runtime/core/Cargo.toml" },
        ]));

        let err = framework_source_from_metadata(&meta, &table())
            .expect_err("a two-instance graph must not resolve silently");
        let msg = format!("{err:#}");
        assert!(msg.contains("/local/fw"), "names the path source: {msg}");
        assert!(msg.contains("tag=1.2.5"), "names the git source: {msg}");
        assert!(msg.contains("Element"), "explains the symptom: {msg}");
    }

    /// No `runtime-core` at all → fall through, don't error. Covers
    /// `idealyst new` scaffolding and non-idealyst projects.
    #[test]
    fn metadata_without_framework_package_falls_through() {
        let meta = metadata_with(serde_json::json!([
            { "name": "serde", "source": "registry+https://github.com/rust-lang/crates.io-index",
              "manifest_path": "/cargo/registry/serde/Cargo.toml" },
        ]));
        assert!(framework_source_from_metadata(&meta, &table()).expect("no hit is not an error").is_none());
    }

    /// Cargo keys crate identity on the whole source id, so the refspec
    /// FORM has to round-trip: a wrapper pinning `rev = <sha>` against
    /// an app pinning `tag = 1.2.5` is two crates even though both name
    /// the same commit.
    #[test]
    fn git_source_ids_round_trip_their_refspec_form() {
        let cases = [
            ("git+https://example.invalid/fw?tag=1.2.5#deadbeef", ("tag", "1.2.5")),
            ("git+https://example.invalid/fw?branch=main#deadbeef", ("branch", "main")),
            ("git+https://example.invalid/fw?rev=deadbeef#deadbeef", ("rev", "deadbeef")),
            // Branch names contain `/`, which cargo percent-encodes.
            ("git+https://example.invalid/fw?branch=release%2F1.2#deadbeef", ("branch", "release/1.2")),
        ];
        for (source, (want_key, want_value)) in cases {
            match parse_git_source(source) {
                Some(FrameworkSource::Git { url, refspec }) => {
                    assert_eq!(url, "https://example.invalid/fw", "url from {source}");
                    assert_eq!(refspec.as_pair(), (want_key, want_value), "refspec from {source}");
                }
                other => panic!("expected Git from {source}, got {other:?}"),
            }
        }
    }

    /// A bare `git = "..."` (default branch) has no refspec `GitRef`
    /// can spell. Inventing one would produce a source id that differs
    /// from the app's — the exact mismatch being avoided — so fall
    /// through to the git defaults instead.
    #[test]
    fn git_source_without_refspec_falls_through() {
        assert!(parse_git_source("git+https://example.invalid/fw#deadbeef").is_none());
    }

    /// A published `runtime-core` isn't spellable as a wrapper dep
    /// (wrappers know path and git only), so leave it to the fallback.
    #[test]
    fn metadata_registry_package_falls_through() {
        let meta = metadata_with(serde_json::json!([
            { "name": "runtime-core", "source": "registry+https://github.com/rust-lang/crates.io-index",
              "manifest_path": "/cargo/registry/runtime-core-1.2.5/Cargo.toml" },
        ]));
        assert!(framework_source_from_metadata(&meta, &table()).expect("registry is not an error").is_none());
    }

    /// A path-resolved package whose manifest ISN'T inside a framework
    /// checkout must fall through rather than emit a bogus root — an
    /// unrelated crate that happens to be named `runtime-core`.
    #[test]
    fn metadata_path_package_outside_a_checkout_falls_through() {
        let meta = metadata_with(serde_json::json!([
            { "name": "runtime-core", "source": serde_json::Value::Null,
              "manifest_path": "/nowhere/near/a/checkout/Cargo.toml" },
        ]));
        assert!(framework_source_from_metadata(&meta, &table()).expect("not an error").is_none());
    }

    /// `require_workspace_root` is the fail-clear helper. The
    /// CLI's only caller wraps it in `unwrap_or_else`; if a
    /// new caller adds it back as a hard requirement we want them to
    /// have to acknowledge this test's existence.
    #[test]
    fn require_workspace_root_errors_with_actionable_message_when_out_of_tree() {
        let proj = TempProject::new("require");
        let err = require_workspace_root(&proj.path)
            .expect_err("out-of-tree project must not resolve a framework workspace");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("idealyst framework workspace"),
            "error message should explain what was missing: {msg}"
        );
    }

    /// Regression: a RELATIVE `project_dir` (e.g. `.`) must still resolve the
    /// in-tree framework workspace. A caller that passed `.` without
    /// canonicalizing fell through to git-mode, producing two
    /// `runtime_core` instances and a `mount` "expected `Element`, found
    /// `Element`" failure (hit via `idealyst publish ios` run from a project
    /// dir). `cargo test` runs with CWD inside this crate — which lives under
    /// the framework workspace — so a relative `.` here must find the root.
    #[test]
    fn relative_project_dir_still_finds_in_tree_workspace() {
        let from_relative = find_framework_workspace(Path::new("."))
            .expect("a relative `.` inside the framework tree must resolve the workspace root");
        let from_absolute = find_framework_workspace(
            &std::env::current_dir().expect("cwd"),
        )
        .expect("absolute CWD must also resolve");
        assert_eq!(
            from_relative, from_absolute,
            "relative and absolute project dirs must resolve the same workspace root",
        );
        assert!(
            is_framework_root(&from_relative),
            "resolved root must actually be a framework workspace",
        );
    }

    // ---------------------------------------------------------------
    // remap_path_flags — keeping build-machine paths out of shipped
    // binaries (panic `Location` strings live in `.rodata`, so no
    // strip pass can remove them after the fact).
    // ---------------------------------------------------------------

    fn remap_targets(flags: &[String]) -> Vec<&str> {
        flags
            .iter()
            .filter_map(|f| f.strip_prefix("--remap-path-prefix="))
            .filter_map(|kv| kv.rsplit_once('=').map(|(_, to)| to))
            .collect()
    }

    #[test]
    fn remap_flags_cover_framework_app_cargo_and_sysroot() {
        let source = FrameworkSource::Workspace {
            root: PathBuf::from("/some/idealyst-native"),
        };
        let flags = remap_path_flags(&source, Path::new("/elsewhere/my-app"));
        let targets = remap_targets(&flags);

        assert!(targets.contains(&"/idealyst"), "framework root: {flags:?}");
        assert!(targets.contains(&"/app"), "project root: {flags:?}");
        // `cargo_home` falls back to `$HOME/.cargo` and `rustc_sysroot`
        // shells out; both are present in any environment that can build
        // this crate at all.
        assert!(targets.contains(&"/cargo"), "cargo home: {flags:?}");
        assert!(targets.contains(&"/rust"), "sysroot: {flags:?}");

        assert!(
            flags
                .iter()
                .all(|f| f.starts_with("--remap-path-prefix=")),
            "every emitted flag must be a remap: {flags:?}",
        );
    }

    /// rustc's `map_prefix` scans the mapping list in REVERSE and takes the
    /// first hit, so the last matching entry wins. An in-tree app (e.g.
    /// `examples/baseline`) sits *inside* the framework workspace, so both
    /// prefixes match its files — the app root must be emitted afterwards or
    /// the more specific mapping could never win.
    ///
    /// Verified against real rustc behavior: compiling one file with
    /// `--remap-path-prefix=<outer>=/OUTER --remap-path-prefix=<inner>=/INNER`
    /// yields `/INNER/main.rs`, and swapping the order yields
    /// `/OUTER/inner/main.rs`.
    #[test]
    fn in_tree_app_root_is_emitted_after_framework_root() {
        let root = PathBuf::from("/some/idealyst-native");
        let source = FrameworkSource::Workspace { root: root.clone() };
        let flags = remap_path_flags(&source, &root.join("examples/baseline"));

        let framework_at = flags
            .iter()
            .position(|f| f.ends_with("=/idealyst"))
            .expect("framework remap present");
        let app_at = flags
            .iter()
            .position(|f| f.ends_with("=/app"))
            .expect("app remap present");
        assert!(
            app_at > framework_at,
            "app root must come after framework root so it wins: {flags:?}",
        );
    }

    /// Git-mode framework sources are fetched into `CARGO_HOME`, so there is
    /// no separate workspace root to remap — the cargo-home entry covers them.
    #[test]
    fn git_mode_emits_no_framework_root_remap() {
        let source = FrameworkSource::Git {
            url: "https://github.com/IdealystIO/idealyst-native".into(),
            refspec: GitRef::Tag("v1.0.0".into()),
        };
        let flags = remap_path_flags(&source, Path::new("/elsewhere/my-app"));
        let targets = remap_targets(&flags);

        assert!(!targets.contains(&"/idealyst"), "{flags:?}");
        assert!(targets.contains(&"/app"), "{flags:?}");
        assert!(targets.contains(&"/cargo"), "{flags:?}");
    }

    /// `IDEALYST_NO_PATH_REMAP` is the escape hatch for the one real cost of
    /// remapping: on stable rustc it rewrites compiler *diagnostics* too, so
    /// a failing release build loses clickable paths.
    #[test]
    fn remap_opt_out_reads_only_explicit_values() {
        // Unset, or set-but-empty (`FOO= cmd`), means "no opinion".
        assert!(!remap_disabled(None));
        assert!(!remap_disabled(Some("")));
        assert!(!remap_disabled(Some("   ")));
        // Explicit negatives must not silently opt OUT.
        for no in ["0", "false", "no", "FALSE", "No"] {
            assert!(!remap_disabled(Some(no)), "{no:?} must not disable");
        }
        // Anything else is an opt-out.
        for yes in ["1", "true", "yes", "on"] {
            assert!(remap_disabled(Some(yes)), "{yes:?} must disable");
        }
    }

    /// The flags are joined with `\x1f` into `CARGO_ENCODED_RUSTFLAGS`
    /// precisely so a space in a path can't split one flag into two. Pin
    /// that a spacey path survives as a single argument.
    #[test]
    fn path_with_spaces_stays_one_flag() {
        let source = FrameworkSource::Workspace {
            root: PathBuf::from("/Users/Jane Smith/idealyst-native"),
        };
        let flags = remap_path_flags(&source, Path::new("/Users/Jane Smith/my app"));

        let encoded = flags.join("\x1f");
        assert_eq!(
            encoded.split('\x1f').count(),
            flags.len(),
            "encoding must preserve one field per flag: {flags:?}",
        );
        assert!(
            flags
                .iter()
                .any(|f| f == "--remap-path-prefix=/Users/Jane Smith/my app=/app"),
            "spacey project root must survive intact: {flags:?}",
        );
    }
}
