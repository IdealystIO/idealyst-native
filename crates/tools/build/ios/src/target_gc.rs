//! Housekeeping for the cargo target dirs the CLI builds into.
//!
//! Cargo never deletes a compilation unit it has stopped using, and rustc
//! only collects stale *sessions* inside the one incremental cache dir it
//! is compiling into. So every rehash of a crate (a framework release, a
//! `cargo update`, a feature change) leaves the previous unit — rlib,
//! fingerprint, build-script output, incremental cache — behind for good.
//! Measured on CrewForge: an outside GC reclaimed 4.2 GB from
//! one iOS wrapper target; `crewforge_main` had 12 dead incremental caches
//! in its web build's `incremental/` and 19 in `incremental-hotpatch/`,
//! ~10 GB each.
//!
//! One module, two ways of deciding what is superseded:
//!
//! - **Records (exact)** — wherever the CLI runs the cargo build itself.
//!   Every successful build RECORDS the units it consists of
//!   ([`build_and_prune`](crate::target_gc::build_and_prune) / [`record_and_prune`](crate::target_gc::record_and_prune)), and a prune removes
//!   exactly the units no recorded variant uses. Used by every generated
//!   platform wrapper, the web build, the dev server's build and the MCP
//!   catalog build.
//! - **Recency (keep-newest-N)** — only where no record can exist: a
//!   profile dir an older CLI built (`idealyst clean --stale`), and the
//!   hot-patch replay's `incremental-hotpatch/`, which rustc writes outside
//!   cargo, so nothing reports it ([`prune_incremental_dirs`](crate::target_gc::prune_incremental_dirs),
//!   [`prune_units_keep_newest`](crate::target_gc::prune_units_keep_newest)).
//!
//! Either way, a cache that stays is also trimmed to its newest session:
//! rustc keeps the one it copied from until the crate's next compile
//! ([`prune_superseded_sessions`](crate::target_gc::prune_superseded_sessions)).
//!
//! Both go through the same guard: a profile dir is only touched while
//! holding cargo's own exclusive build locks on it ([`CargoBuildLocks`](crate::target_gc::CargoBuildLocks)).
//! Deleting a unit that was still wanted is never a correctness problem —
//! cargo simply compiles it again.
//!
//! # Why records beat "keep the newest N"
//!
//! Several apps can share a workspace's `idealyst-web-<key>` or
//! `idealyst-dev-server`. Recency alone would let one app's repeated
//! builds evict another's units. Each record names its live units.
//! For private platform wrappers, [`crate::retention`] retires superseded
//! records before this prune runs.
//!
//! # Where the live set comes from
//!
//! `cargo build --message-format=json…` reports every unit of the build,
//! fresh or recompiled, with its output paths; each carries cargo's 16-hex
//! unit hash (`deps/libfoo-<hash>.rlib`, `build/foo-<hash>/…`), which is
//! also the hash naming the unit's `.fingerprint/` dir (checked against
//! cargo 1.97). Two things are not reported that way, and each is
//! recovered precisely:
//!
//! - **Units whose outputs carry no hash.** For a root `bin`/`staticlib`
//!   cargo reports only the UPLIFTED copy (`<triple>/debug/libapp.a`,
//!   `debug/app-macos`), and it drops the hash from EVERY output of a path
//!   package's `cdylib`/`dylib` lib target (`backend-android-mobile` →
//!   `deps/libbackend_android.rlib`). Such a unit is found from its
//!   fingerprint instead: the `.fingerprint/<package>-<hash>/*.json` whose
//!   recorded dependency fingerprints are all fingerprints of this build's
//!   units (resolved to a fixpoint, since one can depend on another).
//!   Differently-featured variants depend on differently-featured crates,
//!   so they never match each other's build. The fingerprint FILE holds
//!   the u64 as the hex of its little-endian bytes; the JSON holds it as
//!   a number.
//! - **Incremental caches.** rustc names them by the stable crate id
//!   (`<crate>-<base36>`), not cargo's hash. A cache dir is attributed to
//!   the variant whose build wrote into it (its mtime moved during that
//!   build); a crate that was fresh keeps the cache its variant last
//!   recorded. One name is shared by many units — rustc calls EVERY build
//!   script `build_script_build` — so a crate name maps to a SET of caches,
//!   and for a shared name a recompile adds to the set instead of replacing
//!   it (one build script rebuilding says nothing about the others; the
//!   first version of this deleted all but one build script's cache after
//!   every build). The cost is one superseded build-script cache, tens of
//!   KB, per rehash of a path package with a `build.rs`.
//!
//! # Layout and scope
//!
//! Records live in the profile dir the build compiled its own units into
//! — `<target>/<triple>/<profile>` with `--target`, `<target>/<profile>`
//! without — as `.idealyst-live/<variant>.json`. A prune deletes anything
//! no record keeps, so it only ever runs on a target dir the CLI owns
//! outright; pointing it at a shared `target/` would delete the app's own
//! build.
//!
//! The host dir `<target>/<profile>` (proc-macros, build scripts, and a
//! no-`--target` build's own units) is shared by every triple built with
//! that profile, so it is pruned only when every `<target>/<triple>/<profile>`
//! beside it carries a record — an older device build with no record yet
//! keeps its host units.
//!
//! A variant that has not been built since records existed has none, so
//! its units read as superseded in a dir another variant has a record in:
//! the first build after upgrading costs the OTHER variant one rebuild.
//!
//! In a dir shared by many tenants (apps, project sets) a record can
//! outlive its tenant — an app deleted, a project set never catalogued
//! again — and would pin its units forever. Such builds pass a
//! [`BuildSpec::record_ttl`](crate::target_gc::BuildSpec::record_ttl); the record carries it, and a prune ignores
//! (and removes) a record not refreshed within it. Private wrapper
//! records are retired on a successful replacement build.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// The incremental cache dirs a profile dir can hold: cargo's own, and the
/// hot-patch replay's private one (`<dir>-hotpatch`, see
/// `build_runtime_server::hotpatch::replay` — the replay compiles with
/// different tracked flags, so the two can never share a cache).
pub const INCREMENTAL_DIRS: &[&str] = &["incremental", "incremental-hotpatch"];

/// Subdir of a profile dir holding one record per built variant.
pub const RECORDS_DIR: &str = ".idealyst-live";

/// The per-unit dirs of a profile dir, entries named `<name>-<16 hex>…`.
const UNIT_DIRS: &[&str] = &["deps", ".fingerprint", "build"];

// ─────────────────────────────────────────────────────────────────────
// Locks, layout, sizes
// ─────────────────────────────────────────────────────────────────────

/// Every profile dir under `target_dir` — `<target>/<profile>` and
/// `<target>/<triple>/<profile>` — recognised by a `deps`, `.fingerprint`
/// or incremental dir, or cargo's lock file. Not by incremental alone: a
/// release profile has none, and [`CargoBuildLocks::try_acquire_all`]
/// must still see (and respect) a running release build's lock.
pub fn profile_dirs(target_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(target_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if is_profile_dir(&path) {
            out.push(path.clone());
        }
        // A host profile dir is checked one level deeper too: harmless (its
        // subdirs are `deps`, `build`, … — never profile-shaped).
        if let Ok(inner) = fs::read_dir(&path) {
            out.extend(inner.flatten().map(|e| e.path()).filter(|p| is_profile_dir(p)));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn is_profile_dir(p: &Path) -> bool {
    p.is_dir()
        && (p.join("deps").is_dir()
            || p.join(".fingerprint").is_dir()
            || p.join(".cargo-lock").is_file()
            || INCREMENTAL_DIRS.iter().any(|d| p.join(d).is_dir()))
}

/// Cargo's exclusive build locks on one profile dir, held for as long as
/// this value lives.
///
/// Cargo holds `.cargo-lock` and `.cargo-build-lock` exclusively for a
/// whole build (measured with cargo 1.97). Taking these and the artifact
/// lock when present means no build
/// is writing into the profile dir and none can start until we drop them.
pub struct CargoBuildLocks(#[allow(dead_code)] Vec<fs::File>);

impl CargoBuildLocks {
    /// `None` if any lock is held by someone else (a build is running).
    /// A lock file that doesn't exist is not held by anyone.
    pub fn try_acquire(profile: &Path) -> Option<Self> {
        let mut held = Vec::new();
        for name in [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"] {
            let file = match fs::OpenOptions::new().read(true).write(true).open(profile.join(name)) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            match file.try_lock() {
                Ok(()) => held.push(file),
                Err(_) => return None,
            }
        }
        Some(Self(held))
    }

    /// Locks on every profile dir under `target_dir`, all or nothing —
    /// what removing a whole target dir needs.
    pub fn try_acquire_all(target_dir: &Path) -> Option<Vec<Self>> {
        profile_dirs(target_dir).iter().map(|p| Self::try_acquire(p)).collect()
    }
}

/// Recursive size of `path` in bytes. A symlink counts as nothing and is
/// never followed out of the tree.
pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| dir_size(&e.path()))
        .sum()
}

/// Remove a file or dir (dry run: only measure it). Returns the bytes
/// freed, `None` if nothing was removed.
fn remove(path: &Path, dry_run: bool) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    let size = dir_size(path);
    if dry_run {
        return Some(size);
    }
    let ok = if meta.is_dir() { fs::remove_dir_all(path).is_ok() } else { fs::remove_file(path).is_ok() };
    ok.then_some(size)
}

/// What a prune removed (or, in a dry run, would remove).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GcReport {
    /// Unit entries (files / dirs under `deps`, `.fingerprint`, `build`).
    pub units_removed: usize,
    /// Incremental cache dirs.
    pub incremental_removed: usize,
    /// Superseded sessions inside incremental cache dirs that stay
    /// ([`prune_superseded_sessions`]).
    pub sessions_removed: usize,
    /// Bytes freed.
    pub bytes_freed: u64,
    /// Profile dirs skipped because a build held cargo's lock on them.
    pub skipped_locked: usize,
    /// Packages whose current unit could not be identified from its
    /// fingerprint, so every unit of theirs was kept.
    pub unidentified: Vec<String>,
}

impl GcReport {
    /// One line for the build log; `None` when nothing happened.
    pub fn summary(&self) -> Option<String> {
        if self.units_removed + self.incremental_removed + self.sessions_removed == 0 && self.unidentified.is_empty() {
            return None;
        }
        let mut s = format!(
            "pruned {} superseded unit file(s), {} incremental cache(s) and {} incremental session(s), freed {:.2} GB",
            self.units_removed,
            self.incremental_removed,
            self.sessions_removed,
            self.bytes_freed as f64 / 1e9,
        );
        if !self.unidentified.is_empty() {
            s.push_str(&format!(
                " (kept every unit of {}: current one not identified from its fingerprint)",
                self.unidentified.join(", ")
            ));
        }
        Some(s)
    }

    fn absorb(&mut self, other: GcReport) {
        self.units_removed += other.units_removed;
        self.incremental_removed += other.incremental_removed;
        self.sessions_removed += other.sessions_removed;
        self.bytes_freed += other.bytes_freed;
        self.skipped_locked += other.skipped_locked;
        self.unidentified.extend(other.unidentified);
    }
}

// ─────────────────────────────────────────────────────────────────────
// Recording a build
// ─────────────────────────────────────────────────────────────────────

/// One CLI-run cargo build to record, and prune after.
#[derive(Debug, Clone)]
pub struct BuildSpec<'a> {
    /// The target dir the build compiles into. The prune deletes whatever
    /// no record there keeps, so nothing but recorded builds may use it.
    pub target_dir: &'a Path,
    /// `--target` triple, or `None` for a host build without `--target`
    /// (its units then live in the host dir `<target>/<profile>`).
    pub triple: Option<&'a str>,
    /// `--release`?
    pub release: bool,
    /// What this build is, among the builds sharing the dir — names its
    /// record. A rebuild of the same variant replaces its record. See
    /// [`variant_key`].
    pub variant: String,
    /// Expire this record if it is not refreshed within this long. For a
    /// dir shared by tenants that can disappear; see the module docs.
    pub record_ttl: Option<Duration>,
}

impl<'a> BuildSpec<'a> {
    /// A generated wrapper's build: the variant is its `--features` set
    /// (`dev`, or none), no expiry.
    pub fn wrapper(
        target_dir: &'a Path,
        triple: Option<&'a str>,
        release: bool,
        features: &[String],
    ) -> Self {
        let parts: Vec<&str> = features.iter().map(String::as_str).collect();
        Self { target_dir, triple, release, variant: features_variant(&parts), record_ttl: None }
    }

    fn profile(&self) -> &'static str {
        if self.release { "release" } else { "debug" }
    }

    /// The profile dir this build compiles its own units into.
    pub fn build_profile_dir(&self) -> PathBuf {
        match self.triple {
            Some(t) => self.target_dir.join(t).join(self.profile()),
            None => self.target_dir.join(self.profile()),
        }
    }

    fn host_profile_dir(&self) -> PathBuf {
        self.target_dir.join(self.profile())
    }
}

/// A feature set as a variant name: sorted, deduped, `+`-joined;
/// `default` when empty.
pub fn features_variant(features: &[&str]) -> String {
    let mut f: Vec<&str> = features.to_vec();
    f.sort_unstable();
    f.dedup();
    if f.is_empty() { "default".to_string() } else { variant_key(&f.join("+")) }
}

/// A record file name from any text (an app name, a manifest path plus
/// arguments): kept readable where it is safe, with a content hash so two
/// keys that sanitize alike never share a record.
pub fn variant_key(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "+-_.".contains(c) { c } else { '_' })
        .collect();
    if clean == raw && clean.len() <= 80 && !clean.starts_with('.') {
        return clean;
    }
    let short: String = clean.chars().rev().take(48).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{}-{:016x}", short.trim_start_matches(['.', '_']), fnv1a(raw.as_bytes()))
}

pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Run `cmd` (a `cargo build` invocation, without `--message-format`) and,
/// once it succeeds, record this variant's units and prune everything no
/// recorded variant uses.
///
/// The build's own failure is the error; a pruning failure only logs —
/// a cache we fail to trim costs disk, never a build.
pub fn build_and_prune(cmd: &mut Command, spec: &BuildSpec<'_>) -> Result<(CargoUnits, GcReport)> {
    let before = IncrementalSnapshot::take(spec.target_dir);
    let units = run_cargo_tracked(cmd)?;
    let report = record_and_prune_or_log(spec, &units, &before);
    Ok((units, report))
}

/// [`record_and_prune`], logging (not returning) a failure: for callers
/// whose build succeeded and must not fail over housekeeping.
pub fn record_and_prune_or_log(
    spec: &BuildSpec<'_>,
    units: &CargoUnits,
    before: &IncrementalSnapshot,
) -> GcReport {
    record_and_prune(spec, units, before).unwrap_or_else(|e| {
        eprintln!("[target-gc] skipped pruning {}: {e:#}", spec.target_dir.display());
        GcReport::default()
    })
}

/// Every unit one cargo build consisted of.
#[derive(Debug, Default, Clone)]
pub struct CargoUnits {
    /// Cargo unit hashes reported for this build, fresh or not.
    pub hashes: BTreeSet<String>,
    /// Target (crate) names of PATH packages — the only ones cargo
    /// compiles incrementally — with `-` → `_`, as rustc names them.
    pub local_crates: BTreeSet<String>,
    /// Units cargo actually (re)compiled this build — 0 for a fully fresh
    /// one. For logs and tests.
    pub recompiled: usize,
    /// Packages of those units.
    pub recompiled_packages: BTreeSet<String>,
    /// Packages with a unit whose outputs carry NO hash, so the unit's
    /// hash has to be recovered from its fingerprint (see the module docs).
    pub unhashed_packages: BTreeSet<String>,
    /// The last executable the build reported (fresh or not) — a `--bin`
    /// build's binary.
    pub executable: Option<PathBuf>,
}

/// Run a cargo build and collect its units from cargo's JSON messages.
///
/// Inside a [`dev_events::process::in_build_scope`] (an `idealyst dev`
/// build) the output belongs to the session: it goes through the same
/// [`dev_events::process::run_cargo`] the web build uses, so rustc's
/// diagnostics become events (the session's log and its `errors` list).
///
/// Outside one, diagnostics are rendered to stderr by cargo, so the user
/// sees the normal output, and anything on stdout that is not a cargo
/// message is passed to STDERR: the caller's stdout may be a protocol
/// (the MCP server's stdio).
pub fn run_cargo_tracked(cmd: &mut Command) -> Result<CargoUnits> {
    const SPAWN: &str = "failed to spawn `cargo` — is it on your PATH?";
    let mut units = CargoUnits::default();
    let status = match dev_events::process::build_scope() {
        Some((reporter, target)) => {
            let (status, summary) =
                dev_events::process::run_cargo(cmd, &reporter, &target, None).context(SPAWN)?;
            for message in &summary.unit_messages {
                units.absorb(message);
            }
            status
        }
        None => {
            cmd.arg("--message-format=json-render-diagnostics").stdout(Stdio::piped());
            let mut child = cmd.spawn().context(SPAWN)?;
            let stdout = child.stdout.take().expect("stdout is piped");
            for line in BufReader::new(stdout).lines() {
                let line = line.context("read cargo's output")?;
                if !units.absorb(&line) {
                    eprintln!("{line}");
                }
            }
            child.wait().context("wait for cargo")?
        }
    };
    if !status.success() {
        anyhow::bail!("cargo build exited with {status}");
    }
    Ok(units)
}

impl CargoUnits {
    /// Fold one cargo JSON message in. False if it isn't one.
    pub fn absorb(&mut self, line: &str) -> bool {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(line) else {
            return false;
        };
        let Some(reason) = msg.get("reason").and_then(|r| r.as_str()) else {
            return false;
        };
        match reason {
            "compiler-artifact" => {
                let mut hashed = false;
                for f in msg["filenames"].as_array().into_iter().flatten() {
                    if let Some(f) = f.as_str() {
                        hashed |= path_hashes(Path::new(f)).next().is_some();
                        self.hashes.extend(path_hashes(Path::new(f)));
                    }
                }
                if let Some(exe) = msg["executable"].as_str() {
                    self.hashes.extend(path_hashes(Path::new(exe)));
                    self.executable = Some(PathBuf::from(exe));
                }
                if !hashed {
                    if let Some(name) = msg["package_id"].as_str().and_then(package_name) {
                        self.unhashed_packages.insert(name.to_string());
                    }
                }
                if msg["fresh"] == serde_json::Value::Bool(false) {
                    self.recompiled += 1;
                    if let Some(name) = msg["package_id"].as_str().and_then(package_name) {
                        self.recompiled_packages.insert(name.to_string());
                    }
                }
                let local = msg["package_id"].as_str().is_some_and(|id| id.starts_with("path+"));
                if local {
                    if let Some(name) = msg["target"]["name"].as_str() {
                        self.local_crates.insert(name.replace('-', "_"));
                    }
                }
            }
            "build-script-executed" => {
                if let Some(out) = msg["out_dir"].as_str() {
                    self.hashes.extend(path_hashes(Path::new(out)));
                }
            }
            _ => {}
        }
        true
    }
}

/// The package name in a cargo package id: `path+file:///a/b#name@1.0.0`
/// → `name`; `path+file:///a/name#1.0.0` (name = dir) → `name`.
fn package_name(id: &str) -> Option<&str> {
    let (url, frag) = id.rsplit_once('#')?;
    match frag.split_once('@') {
        Some((name, _)) => Some(name),
        None => url.rsplit('/').next().filter(|n| !n.is_empty()),
    }
}

/// Every cargo unit hash in a path's components.
fn path_hashes(path: &Path) -> impl Iterator<Item = String> + '_ {
    path.components()
        .filter_map(|c| c.as_os_str().to_str())
        .filter_map(unit_hash)
        .map(str::to_string)
}

/// The cargo unit hash in an entry name: the `<16 lowercase hex>` after
/// the last `-` that is followed by exactly that and then `.` or the end.
/// `libfoo-0123456789abcdef.rlib`, `foo-0123456789abcdef`,
/// `foo-0123456789abcdef.cgu.rcgu.o` all yield the hex.
pub fn unit_hash(name: &str) -> Option<&str> {
    for (i, _) in name.match_indices('-').collect::<Vec<_>>().into_iter().rev() {
        let rest = &name[i + 1..];
        if rest.len() < 16 {
            continue;
        }
        let (hex, tail) = rest.split_at(16);
        let is_hex = hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if is_hex && (tail.is_empty() || tail.starts_with('.')) && i > 0 {
            return Some(hex);
        }
    }
    None
}

/// One variant's record: the units it consists of.
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
struct Record {
    hashes: BTreeSet<String>,
    /// Profile dir (relative to the target dir) → crate name → the
    /// incremental cache dirs this variant compiles that crate into. Usually
    /// one; several for `build_script_build`, the crate name rustc gives
    /// EVERY build script.
    incremental: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    /// Seconds without a refresh after which the record no longer counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ttl_secs: Option<u64>,
}

/// mtimes of every incremental cache dir under a target dir.
#[derive(Debug, Default)]
pub struct IncrementalSnapshot(HashMap<PathBuf, SystemTime>);

impl IncrementalSnapshot {
    /// Take one BEFORE the build whose writes are to be attributed.
    pub fn take(target_dir: &Path) -> Self {
        let mut map = HashMap::new();
        for profile in profile_dirs(target_dir) {
            for (path, mtime) in incremental_caches(&profile.join("incremental")) {
                map.insert(path, mtime);
            }
        }
        Self(map)
    }

    fn touched(&self, path: &Path, mtime: SystemTime) -> bool {
        self.0.get(path) != Some(&mtime)
    }
}

/// `(<dir>/<crate>-<id>, mtime)` for each cache dir in one incremental dir.
fn incremental_caches(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .collect()
}

/// `<crate>` of a rustc incremental cache dir `<crate>-<base36 id>`.
fn incremental_crate(name: &str) -> Option<&str> {
    let (krate, id) = name.rsplit_once('-')?;
    let ok = !krate.is_empty()
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
    ok.then_some(krate)
}

fn rel(target_dir: &Path, dir: &Path) -> String {
    dir.strip_prefix(target_dir).unwrap_or(dir).to_string_lossy().replace('\\', "/")
}

/// Record this build's units for its variant, then prune its profile dir
/// (and the host dir, when every triple beside it is recorded).
pub fn record_and_prune(
    spec: &BuildSpec<'_>,
    units: &CargoUnits,
    before: &IncrementalSnapshot,
) -> Result<GcReport> {
    let target = spec.target_dir;
    let build_profile = spec.build_profile_dir();
    let host_profile = spec.host_profile_dir();
    let mut profiles = vec![build_profile.clone()];
    if host_profile != build_profile {
        profiles.push(host_profile.clone());
    }
    let mut report = GcReport::default();

    // ── Units reported without a hash, from their fingerprints ──────
    //
    // A unit is current when every dependency fingerprint its own
    // fingerprint JSON records is the fingerprint of a unit of THIS build.
    // Resolved to a fixpoint, since one hash-less unit can depend on
    // another (the Android root cdylib on `backend-android-mobile`, itself
    // a path cdylib).
    let mut hashes = units.hashes.clone();
    let mut fingerprints = unit_fingerprints(&profiles, &hashes);
    let mut pending = units.unhashed_packages.clone();
    loop {
        let mut progressed = false;
        for pkg in pending.clone() {
            let matched: BTreeSet<String> = fingerprint_candidates(&profiles, &pkg)
                .into_iter()
                .filter(|(_, deps)| deps.as_ref().is_some_and(|d| d.iter().all(|f| fingerprints.contains(f))))
                .map(|(h, _)| h)
                .collect();
            if !matched.is_empty() {
                fingerprints.extend(unit_fingerprints(&profiles, &matched));
                hashes.extend(matched);
                pending.remove(&pkg);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    for pkg in &pending {
        // Format drift or a fingerprint we could not read: keep every unit
        // of the package rather than guess.
        let candidates = fingerprint_candidates(&profiles, pkg);
        if !candidates.is_empty() {
            report.unidentified.push(pkg.clone());
            hashes.extend(candidates.into_keys());
        }
    }

    // ── Incremental caches: written by this build, or carried forward ──
    let records_dir = build_profile.join(RECORDS_DIR);
    let record_path = records_dir.join(format!("{}.json", spec.variant));
    let previous: Record = fs::read(&record_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let local = &units.local_crates;
    let mut incremental = BTreeMap::new();
    for profile in &profiles {
        let key = rel(target, profile);
        let inc_dir = profile.join("incremental");
        // What this build wrote into, per crate.
        let mut touched: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (path, mtime) in incremental_caches(&inc_dir) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(krate) = incremental_crate(name) else {
                continue;
            };
            if local.contains(krate) && before.touched(&path, mtime) {
                touched.entry(krate.to_string()).or_default().insert(name.to_string());
            }
        }
        // What this variant used before, still on disk.
        let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (krate, dirs) in previous.incremental.get(&key).into_iter().flatten() {
            if local.contains(krate) {
                let live: BTreeSet<String> = dirs.iter().filter(|d| inc_dir.join(d).is_dir()).cloned().collect();
                if !live.is_empty() {
                    map.insert(krate.clone(), live);
                }
            }
        }
        // A crate this build compiled replaces its cache — unless its name
        // is shared by several units (every build script is
        // `build_script_build`): then one recompiled build script says
        // nothing about the others, which keep theirs.
        for (krate, dirs) in touched {
            let entry = map.entry(krate).or_default();
            if dirs.len() == 1 && entry.len() <= 1 {
                *entry = dirs;
            } else {
                entry.extend(dirs);
            }
        }
        if !map.is_empty() {
            incremental.insert(key, map);
        }
    }

    let record = Record { hashes, incremental, ttl_secs: spec.record_ttl.map(|d| d.as_secs()) };
    fs::create_dir_all(&records_dir).with_context(|| format!("create {}", records_dir.display()))?;
    // Always written, even when unchanged: the file's mtime is the
    // record's "last refreshed" for `ttl_secs`.
    fs::write(&record_path, serde_json::to_vec_pretty(&record)?)
        .with_context(|| format!("write {}", record_path.display()))?;

    // ── Prune ────────────────────────────────────────────────────────
    for profile in &profiles {
        report.absorb(prune_profile_by_records(target, profile, false));
    }
    // After the prune, so the size on record is what the build left.
    crate::build_dirs::note_build(target, &spec.variant);
    Ok(report)
}

/// Is `profile` the host dir `<target>/<profile>` (vs `<target>/<triple>/<profile>`)?
fn is_host_dir(target: &Path, profile: &Path) -> bool {
    profile.parent() == Some(target)
}

/// The record files in one profile dir, with their mtimes.
fn record_files(profile: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(profile.join(RECORDS_DIR)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| (e.path(), e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH)))
        .collect()
}

/// Every unexpired record in one profile dir, plus the paths of the
/// expired ones.
fn records_in(profile: &Path) -> (Vec<Record>, Vec<PathBuf>) {
    let now = SystemTime::now();
    let mut live = Vec::new();
    let mut expired = Vec::new();
    for (path, mtime) in record_files(profile) {
        let Some(record) = fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Record>(&b).ok())
        else {
            continue;
        };
        let age = now.duration_since(mtime).unwrap_or_default();
        match record.ttl_secs {
            Some(ttl) if age > Duration::from_secs(ttl) => expired.push(path),
            _ => live.push(record),
        }
    }
    (live, expired)
}

/// The records governing `profile`: its own, and for a host dir also
/// those of every `<target>/<triple>/<profile>` beside it. `None` when
/// the dir must not be pruned by records: it has none at all, or (host
/// dir) some triple dir beside it has never been recorded — its host
/// units are unknown.
fn governing_records(target: &Path, profile: &Path) -> Option<(Vec<Record>, Vec<PathBuf>)> {
    let (mut all, expired) = records_in(profile);
    let mut any_file = !record_files(profile).is_empty();
    if is_host_dir(target, profile) {
        let name = profile.file_name()?;
        for e in fs::read_dir(target).ok()?.flatten() {
            let triple_profile = e.path().join(name);
            if e.path() == profile || !triple_profile.join("deps").is_dir() {
                continue;
            }
            if record_files(&triple_profile).is_empty() {
                return None;
            }
            any_file = true;
            all.extend(records_in(&triple_profile).0);
        }
    }
    any_file.then_some((all, expired))
}

/// Does `profile` hold records governing it (see [`governing_records`])?
pub fn is_recorded(target: &Path, profile: &Path) -> bool {
    governing_records(target, profile).is_some()
}

/// Remove every unit entry and incremental cache in `profile` that no
/// governing record keeps (and expired records). Holds cargo's build locks
/// on the dir throughout. A dir without governing records is left alone.
fn prune_profile_by_records(target: &Path, profile: &Path, dry_run: bool) -> GcReport {
    let mut report = GcReport::default();
    let Some((records, expired)) = governing_records(target, profile) else {
        return report;
    };
    let Some(_locks) = CargoBuildLocks::try_acquire(profile) else {
        report.skipped_locked += 1;
        return report;
    };
    if !dry_run {
        for path in &expired {
            let _ = fs::remove_file(path);
        }
    }
    let live: BTreeSet<&str> = records.iter().flat_map(|r| r.hashes.iter().map(String::as_str)).collect();
    let key = rel(target, profile);
    let live_incremental: BTreeSet<&str> = records
        .iter()
        .filter_map(|r| r.incremental.get(&key))
        .flat_map(|m| m.values().flatten().map(String::as_str))
        .collect();

    for dir in UNIT_DIRS {
        let Ok(entries) = fs::read_dir(profile.join(dir)) else {
            continue;
        };
        for e in entries.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Some(hash) = unit_hash(&name) else {
                continue;
            };
            if live.contains(hash) {
                continue;
            }
            if let Some(bytes) = remove(&e.path(), dry_run) {
                report.units_removed += 1;
                report.bytes_freed += bytes;
            }
        }
    }
    // `incremental/` only: `incremental-hotpatch/` is written outside
    // cargo, so no record names its caches — recency trims it
    // ([`prune_incremental_dirs`]).
    for (path, _) in incremental_caches(&profile.join("incremental")) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if incremental_crate(name).is_none() || live_incremental.contains(name) {
            continue;
        }
        if let Some(bytes) = remove(&path, dry_run) {
            report.incremental_removed += 1;
            report.bytes_freed += bytes;
        }
    }
    report.absorb(prune_superseded_sessions(profile, dry_run));
    report
}

/// Prune every recorded profile dir under `target_dir` against its
/// records — what `idealyst clean --stale` runs, so it removes exactly
/// what the builds' own prunes would. Returns the report and the profile
/// dirs that have no governing records (for a recency fallback).
pub fn prune_recorded(target_dir: &Path, dry_run: bool) -> (GcReport, Vec<PathBuf>) {
    let mut report = GcReport::default();
    let mut unrecorded = Vec::new();
    for profile in profile_dirs(target_dir) {
        if is_recorded(target_dir, &profile) {
            report.absorb(prune_profile_by_records(target_dir, &profile, dry_run));
        } else {
            unrecorded.push(profile);
        }
    }
    (report, unrecorded)
}

/// Forget `variant`'s records in every profile dir under `target_dir`, so
/// the next prune there stops keeping its units — for a tenant that moved
/// to another dir (a web build slot whose config key changed).
pub fn forget_variant(target_dir: &Path, variant: &str) {
    for profile in profile_dirs(target_dir) {
        let _ = fs::remove_file(profile.join(RECORDS_DIR).join(format!("{variant}.json")));
    }
}

/// The fingerprint values of this build's units: the hex in each
/// `.fingerprint/<name>-<hash>/<kind>-<target>` file of a live hash.
fn unit_fingerprints(profiles: &[PathBuf], hashes: &BTreeSet<String>) -> BTreeSet<u64> {
    let mut out = BTreeSet::new();
    for profile in profiles {
        let Ok(entries) = fs::read_dir(profile.join(".fingerprint")) else {
            continue;
        };
        for e in entries.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !unit_hash(&name).is_some_and(|h| hashes.contains(h)) {
                continue;
            }
            let Ok(files) = fs::read_dir(e.path()) else {
                continue;
            };
            for f in files.flatten() {
                let fname = f.file_name();
                let Some(fname) = fname.to_str() else {
                    continue;
                };
                // `lib-foo`, `bin-foo`, `build-script-build-script-build`,
                // `run-build-script-build-script-build`: the bare hex
                // fingerprint. Skip `*.json`, `dep-*`, `invoked.timestamp`.
                if fname.contains('.') || fname.starts_with("dep-") {
                    continue;
                }
                // Cargo writes the u64 as the hex of its LITTLE-endian
                // bytes (`09b59f…` on disk is `0x…9fb509` in the JSON).
                if let Some(v) = fs::read_to_string(f.path())
                    .ok()
                    .filter(|s| s.trim().len() == 16)
                    .and_then(|s| u64::from_str_radix(s.trim(), 16).ok())
                {
                    out.insert(v.swap_bytes());
                }
            }
        }
    }
    out
}

/// Every `.fingerprint/<package>-<hash>` in the profile dirs, with the
/// dependency fingerprints its JSON records (`None` if unreadable).
fn fingerprint_candidates(profiles: &[PathBuf], package: &str) -> BTreeMap<String, Option<Vec<u64>>> {
    let mut out = BTreeMap::new();
    for profile in profiles {
        let Ok(entries) = fs::read_dir(profile.join(".fingerprint")) else {
            continue;
        };
        for e in entries.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Some(hash) = unit_hash(&name) else {
                continue;
            };
            if name.len() != package.len() + 1 + 16 || !name.starts_with(package) {
                continue;
            }
            out.insert(hash.to_string(), fingerprint_deps(&e.path()));
        }
    }
    out
}

/// The `deps` of a unit's fingerprint JSON: `[[pkg id, name, public,
/// fingerprint], …]` → the fingerprints.
fn fingerprint_deps(dir: &Path) -> Option<Vec<u64>> {
    let json = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))?;
    let v: serde_json::Value = serde_json::from_slice(&fs::read(json).ok()?).ok()?;
    let deps = v.get("deps")?.as_array()?;
    let fps: Option<Vec<u64>> = deps.iter().map(|d| d.as_array()?.get(3)?.as_u64()).collect();
    fps.filter(|f| !f.is_empty())
}

// ─────────────────────────────────────────────────────────────────────
// Recency fallback — only where no record can exist
// ─────────────────────────────────────────────────────────────────────

/// Trim superseded incremental caches from every profile dir under
/// `target_dir`, keeping the `keep` most recently written caches per crate
/// name in each incremental dir. Returns how many cache dirs were removed.
///
/// Each profile dir is pruned only while holding cargo's exclusive build
/// locks on it; a profile whose build is running is skipped.
///
/// "Newest" is the cache dir's own mtime, which moves when rustc
/// finalises a session into it (it renames the new session dir into
/// place), i.e. whenever that unit was last compiled.
pub fn prune_incremental(target_dir: &Path, keep: usize) -> usize {
    let per_dir: Vec<(&str, usize)> = INCREMENTAL_DIRS.iter().map(|d| (*d, keep)).collect();
    prune_incremental_dirs(target_dir, &per_dir)
}

/// [`prune_incremental`] with a keep count per incremental dir name
/// (`("incremental", 2)`, `("incremental-hotpatch", 1)`).
pub fn prune_incremental_dirs(target_dir: &Path, per_dir: &[(&str, usize)]) -> usize {
    profile_dirs(target_dir)
        .iter()
        .map(|p| prune_incremental_in_profile(p, per_dir, false).incremental_removed)
        .sum()
}

/// The keep-N incremental trim for one profile dir, under its locks.
pub fn prune_incremental_in_profile(profile: &Path, per_dir: &[(&str, usize)], dry_run: bool) -> GcReport {
    let mut report = GcReport::default();
    let Some(_locks) = CargoBuildLocks::try_acquire(profile) else {
        report.skipped_locked += 1;
        return report;
    };
    for (dir, keep) in per_dir {
        let (n, bytes) = prune_incremental_dir_with(&profile.join(dir), *keep, dry_run);
        report.incremental_removed += n;
        report.bytes_freed += bytes;
    }
    report.absorb(prune_superseded_sessions(profile, dry_run));
    report
}

/// Remove, from every incremental cache dir of `profile` (both
/// [`INCREMENTAL_DIRS`]), each finalized session that is not the cache's
/// newest.
///
/// rustc collects a cache's old sessions when a compile STARTS, before
/// the session that compile will finalize exists. So from a crate's
/// second compile on, its cache holds two finalized sessions: the one
/// just written and the one it was copied from. The older is never read
/// again (a compile loads only the newest finalized session) and rustc
/// deletes it at the start of that crate's next compile, whenever that
/// is. Reproduced with rustc 1.97.1 on a two-function crate: one session
/// after the first compile, two after every later one, changed or not.
/// Object files are hard-linked between the two, but each session has its
/// own `dep-graph.bin` and `query-cache.bin`, which are most of a cache:
/// measured on CrewForge's web build, 2.1 GB of the 4.7 GB in
/// `incremental/` was the dead session, and the same again in
/// `incremental-hotpatch/`.
///
/// This removes what rustc would, the way rustc does: a session is
/// deleted only while holding its `s-<timestamp>-<random>.lock`
/// exclusively (a compile holds it shared while copying the session), the
/// directory first and the lock file after. A `-working` session belongs
/// to a running or killed compile and is rustc's to collect. So it is safe
/// beside a hot-patch replay, which runs rustc outside cargo's build
/// locks; no cargo lock is taken here.
pub fn prune_superseded_sessions(profile: &Path, dry_run: bool) -> GcReport {
    let mut report = GcReport::default();
    for dir in INCREMENTAL_DIRS {
        let (n, bytes) = prune_superseded_sessions_in(&profile.join(dir), dry_run);
        report.sessions_removed += n;
        report.bytes_freed += bytes;
    }
    report
}

/// [`prune_superseded_sessions`] for one incremental dir (the value of a
/// `-C incremental=`). Returns `(sessions removed, bytes freed)`.
pub fn prune_superseded_sessions_in(incremental: &Path, dry_run: bool) -> (usize, u64) {
    let (mut removed, mut bytes) = (0, 0);
    for (cache, _) in incremental_caches(incremental) {
        let mut finalized: Vec<(u64, PathBuf)> = fs::read_dir(&cache)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| Some((finalized_session_timestamp(e.file_name().to_str()?)?, e.path())))
            .collect();
        finalized.sort();
        // The newest stays: it is the one the next compile loads.
        finalized.pop();
        for (_, session) in finalized {
            let Some(lock_path) = session_lock_path(&session) else {
                continue;
            };
            // Held by a compile that is still copying this session, or not
            // there at all (not a layout this knows): leave it to rustc.
            let Ok(lock) = fs::OpenOptions::new().read(true).write(true).open(&lock_path) else {
                continue;
            };
            if lock.try_lock().is_err() {
                continue;
            }
            if let Some(b) = remove(&session, dry_run) {
                removed += 1;
                bytes += b;
                if !dry_run {
                    let _ = fs::remove_file(&lock_path);
                }
            }
        }
    }
    (removed, bytes)
}

/// The timestamp of a FINALIZED rustc incremental session dir,
/// `s-<base36 timestamp>-<base36 random>-<base36 crate hash>`. `None` for
/// anything else, including a session still `…-working`.
fn finalized_session_timestamp(name: &str) -> Option<u64> {
    let mut parts = name.split('-');
    let (Some("s"), Some(timestamp), Some(_random), Some(hash), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if hash == "working" {
        return None;
    }
    u64::from_str_radix(timestamp, 36).ok()
}

/// The lock file rustc pairs with a session dir: `s-<timestamp>-<random>.lock`
/// beside it.
fn session_lock_path(session: &Path) -> Option<PathBuf> {
    let name = session.file_name()?.to_str()?;
    let (stem, _hash) = name.rsplit_once('-')?;
    Some(session.with_file_name(format!("{stem}.lock")))
}

/// Pure core for one incremental dir: group the `<crate>-<hash>` cache
/// dirs by crate and remove all but the `keep` most recently written of
/// each. Entries that aren't a cache dir are left alone. Takes no lock —
/// the caller holds the profile's.
pub fn prune_incremental_dir(incremental: &Path, keep: usize) -> usize {
    prune_incremental_dir_with(incremental, keep, false).0
}

fn prune_incremental_dir_with(incremental: &Path, keep: usize, dry_run: bool) -> (usize, u64) {
    let mut by_crate: HashMap<String, Vec<(SystemTime, PathBuf)>> = HashMap::new();
    for (path, mtime) in incremental_caches(incremental) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(krate) = incremental_crate(name) {
            by_crate.entry(krate.to_string()).or_default().push((mtime, path));
        }
    }
    let (mut removed, mut bytes) = (0, 0);
    for (_, mut caches) in by_crate {
        if caches.len() <= keep {
            continue;
        }
        caches.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, stale) in caches.into_iter().skip(keep) {
            if let Some(b) = remove(&stale, dry_run) {
                removed += 1;
                bytes += b;
            }
        }
    }
    (removed, bytes)
}

/// Drop every compilation unit of `profile` except the most recently
/// built one per crate name — the fallback for a profile dir with no
/// records (built by a CLI from before them), where a single live build
/// per crate is the safe assumption (a web dir: one config, one app).
///
/// Cargo names a unit's fingerprint dir and its `deps/` / `build/` entries
/// with the same `<name>-<hash>` stem, so the fingerprint dir's mtime is a
/// reliable "when was this unit last built" and the hash links it to the
/// rest. Held under the profile's cargo locks.
pub fn prune_units_keep_newest(profile: &Path, dry_run: bool) -> GcReport {
    let mut report = GcReport::default();
    let Some(_locks) = CargoBuildLocks::try_acquire(profile) else {
        report.skipped_locked += 1;
        return report;
    };
    // crate name → (mtime, hash)
    let mut units: HashMap<String, Vec<(SystemTime, String)>> = HashMap::new();
    for e in fs::read_dir(profile.join(".fingerprint")).into_iter().flatten().flatten() {
        if !e.path().is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(hash) = unit_hash(&name) else {
            continue;
        };
        let krate = name[..name.len() - hash.len() - 1].to_string();
        let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
        units.entry(krate).or_default().push((mtime, hash.to_string()));
    }
    let mut stale = BTreeSet::new();
    for (_, mut versions) in units {
        versions.sort_by(|a, b| b.0.cmp(&a.0));
        stale.extend(versions.into_iter().skip(1).map(|(_, h)| h));
    }
    for dir in UNIT_DIRS {
        for e in fs::read_dir(profile.join(dir)).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if unit_hash(&name).is_some_and(|h| stale.contains(h)) {
                if let Some(bytes) = remove(&e.path(), dry_run) {
                    report.units_removed += 1;
                    report.bytes_freed += bytes;
                }
            }
        }
    }
    report
}

// ─────────────────────────────────────────────────────────────────────
// Filesystems that round a SET file time
// ─────────────────────────────────────────────────────────────────────

/// The fractional second the probe asks for. Anything non-zero works;
/// an odd value cannot be produced by a filesystem's own rounding.
const PROBE_NANOS: u32 = 512_151_383;

/// Whether files in `dir` keep the sub-second part of the mtime a WRITE
/// gives them, but lose it from an mtime that is SET.
///
/// Cargo sets each unit's dep-info file to the moment rustc started and
/// counts an input with a strictly later mtime as changed. Where a set
/// time is rounded down to the second, an input written earlier in that
/// same second — a build script's `out/` file, written just before
/// rustc starts — is always later, so the unit (`serde_core` is the
/// usual one) and everything above it compile again on every cargo
/// invocation, however fresh. Docker Desktop's bind mount of a macOS
/// folder behaves this way: in a devcontainer, a written mtime read back
/// `.284294824` and a set one `.000000000`.
///
/// A filesystem that rounds BOTH (HFS+, FAT) is harmless — the two times
/// then compare equal, and equal is fresh — so it answers `false`, as
/// does a write that happened to land on a whole second, where the probe
/// cannot tell.
pub fn set_mtime_loses_subsecond(dir: &Path) -> std::io::Result<bool> {
    let (written, set) = set_mtime_probe(dir)?;
    Ok(rounds_set_time(written, set))
}

/// The fractional seconds a written file's mtime and a set mtime read back
/// with in `dir` — what [`set_mtime_loses_subsecond`] judges, and what the
/// warning reports.
pub fn set_mtime_probe(dir: &Path) -> std::io::Result<(u32, u32)> {
    use std::io::Write;
    fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".idealyst-mtime-probe-{}", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&probe)?;
        file.write_all(b"probe")?;
        drop(file);
        let written = fs::metadata(&probe)?.modified()?;
        let second = written.duration_since(UNIX_EPOCH).map_err(std::io::Error::other)?.as_secs();
        // Set through a FRESH handle, as cargo sets a dep-info file rustc
        // already closed. Not the handle that wrote it: the bind mount
        // keeps the fraction for a file still open from its write (a
        // set there read back `.512151383`, the same set after a reopen
        // `.000000000`), so that probe answered `false` on the very
        // mount that rebuilds.
        fs::OpenOptions::new().write(true).open(&probe)?.set_modified(UNIX_EPOCH + Duration::new(second, PROBE_NANOS))?;
        let set = fs::metadata(&probe)?.modified()?;
        Ok((subsec_nanos(written), subsec_nanos(set)))
    })();
    let _ = fs::remove_file(&probe);
    result
}

fn subsec_nanos(t: SystemTime) -> u32 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos())
}

/// The asymmetry [`set_mtime_loses_subsecond`] looks for: a written time
/// with a fractional second beside a set one without.
fn rounds_set_time(written_nanos: u32, set_nanos: u32) -> bool {
    written_nanos != 0 && set_nanos == 0
}

/// [`set_mtime_loses_subsecond`] for `dir`, probed once per process (a
/// failed probe counts as `false`: it never blocks a build).
pub fn rounds_set_mtimes(dir: &Path) -> bool {
    static PROBED: std::sync::Mutex<BTreeMap<PathBuf, bool>> = std::sync::Mutex::new(BTreeMap::new());
    let mut probed = PROBED.lock().unwrap_or_else(|e| e.into_inner());
    *probed
        .entry(dir.to_path_buf())
        .or_insert_with(|| set_mtime_loses_subsecond(dir).unwrap_or(false))
}

/// Why cargo keeps recompiling into `dir`, when it is on a filesystem
/// that rounds set file times ([`rounds_set_mtimes`]); `None` otherwise.
///
/// It names what was measured and the mount `dir` is on: a target dir a
/// compose file mounts a volume over can still be on the shared folder —
/// when the volume's mount point was deleted from the host side, the
/// container keeps the volume mounted at a path that no longer exists and
/// a new `target/` is an ordinary host directory — so "put it on a
/// volume" alone sent people to check a setting that was already right.
pub fn rounded_mtime_cause(dir: &Path) -> Option<String> {
    if !rounds_set_mtimes(dir) {
        return None;
    }
    let measured = match set_mtime_probe(dir) {
        Ok((written, set)) => {
            format!("a file time written here read back .{written:09} and one set as cargo sets it .{set:09}")
        }
        Err(_) => "a set file time lost its fraction of a second".to_string(),
    };
    let mount = mount_of(dir)
        .map(|(point, fstype)| format!(" It is on `{fstype}` mounted at {point}."))
        .unwrap_or_default();
    Some(format!(
        "{} is on a filesystem that drops the fraction of a second from a file time cargo sets \
         ({measured}), so cargo sees build-script output as newer than the build and recompiles \
         most of the dependency graph on every build — a Docker Desktop bind mount of a macOS \
         folder does this.{mount} Put the target dir on a container-local volume; if one is \
         already configured here it is not mounted at this path (its mount point was likely \
         removed from the host side; recreate the container).",
        dir.display()
    ))
}

/// The mount `dir` is on, as `(mount point, filesystem type)`: the longest
/// mount point in `/proc/self/mounts` that `dir` is under. Linux only —
/// where a devcontainer runs — and best effort.
#[cfg(target_os = "linux")]
fn mount_of(dir: &Path) -> Option<(String, String)> {
    let mounts = fs::read_to_string("/proc/self/mounts").ok()?;
    let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    longest_mount(&mounts, &dir)
}

#[cfg(not(target_os = "linux"))]
fn mount_of(_dir: &Path) -> Option<(String, String)> {
    None
}

/// The entry of `mounts` (`/proc/self/mounts` text) whose mount point is
/// the longest prefix of `dir`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn longest_mount(mounts: &str, dir: &Path) -> Option<(String, String)> {
    mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (_src, point, fstype) = (f.next()?, f.next()?, f.next()?);
            // `/proc/self/mounts` escapes a space in a path as `\040`.
            let point = point.replace("\\040", " ");
            dir.starts_with(&point).then(|| (point, fstype.to_string()))
        })
        .max_by_key(|(point, _)| point.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn rounding_only_the_set_time_is_the_asymmetry_that_rebuilds() {
        // Docker Desktop's macOS bind mount: written keeps it, set drops it.
        assert!(rounds_set_time(284_294_824, 0));
        // A local filesystem keeps both.
        assert!(!rounds_set_time(284_294_824, PROBE_NANOS));
        // HFS+/FAT round both: equal times, and equal is fresh to cargo.
        assert!(!rounds_set_time(0, 0));
    }

    /// The probe on the test machine's own temp dir — a local filesystem
    /// that keeps nanoseconds both ways — answers `false` and leaves no
    /// file behind. The `true` case needs a bind mount that rounds set
    /// times, which no test machine can create; it was checked by hand in
    /// a Docker Desktop devcontainer.
    #[test]
    fn a_local_target_dir_keeps_set_mtimes() {
        let dir = std::env::temp_dir().join(format!("idealyst-mtime-probe-test-{}", std::process::id()));
        assert!(!set_mtime_loses_subsecond(&dir).expect("probe"));
        assert_eq!(fs::read_dir(&dir).expect("dir").count(), 0, "the probe file is removed");
        assert_eq!(rounded_mtime_cause(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }

    /// LumiTask #76: the warning said only "put the target dir on a
    /// volume", for a target dir whose compose file already mounted one —
    /// but the volume's mount point had been removed from the host side,
    /// and the path was an ordinary folder on the bind mount. It names the
    /// mount `dir` is really on.
    #[test]
    fn regression_the_mount_a_dir_is_on_is_named() {
        let mounts = "/run/host_mark/Users/nicho /workspaces/crewforge-rs fakeowner rw 0 0\n\
                      /dev/vda1 /workspaces/crewforge-rs/crates/app-main/target ext4 rw 0 0\n\
                      overlay / overlay rw 0 0\n";
        let at = |p: &str| longest_mount(mounts, Path::new(p));
        assert_eq!(
            at("/workspaces/crewforge-rs/target/idealyst-dev-server"),
            Some(("/workspaces/crewforge-rs".into(), "fakeowner".into())),
            "a shadowed volume: the dir is on the host bind mount"
        );
        assert_eq!(
            at("/workspaces/crewforge-rs/crates/app-main/target/x"),
            Some(("/workspaces/crewforge-rs/crates/app-main/target".into(), "ext4".into()))
        );
        assert_eq!(at("/tmp"), Some(("/".into(), "overlay".into())));
    }

    /// Retry `f` until it returns `Some`, for up to ~1 s. A test that drops
    /// a flock and immediately re-acquires it can lose to a sibling test's
    /// `fork`: the child shares the lock's open file description until its
    /// `exec` closes it (O_CLOEXEC), so the lock outlives the drop for that
    /// window. Never needed outside tests — the CLI spawns nothing while it
    /// holds these locks.
    pub(crate) fn eventually<T>(mut f: impl FnMut() -> Option<T>) -> T {
        for _ in 0..100 {
            if let Some(v) = f() {
                return v;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        f().expect("still locked after 1 s")
    }

    fn cache(dir: &Path, name: &str, age_secs: u64) -> PathBuf {
        let p = dir.join(name);
        fs::create_dir_all(p.join("s-abc-def")).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_secs);
        fs::File::open(&p).unwrap().set_modified(t).unwrap();
        p
    }

    fn touch(path: &Path) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(path, b"x").unwrap();
    }

    fn age(path: &Path, secs: u64) {
        let t = SystemTime::now() - Duration::from_secs(secs);
        fs::File::open(path).unwrap().set_modified(t).unwrap();
    }

    // ── Superseded incremental sessions ──────────────────────────────

    /// Compile a two-function lib incrementally into `<root>/incremental`.
    fn rustc_incremental(root: &Path, source: &str) {
        fs::create_dir_all(root.join("out")).unwrap();
        fs::write(root.join("a.rs"), source).unwrap();
        let out = Command::new("rustc")
            .args(["a.rs", "--crate-type", "lib", "--crate-name", "a", "--edition", "2021", "-C", "metadata=a"])
            .arg("-C")
            .arg(format!("incremental={}", root.join("incremental").display()))
            .arg("--out-dir")
            .arg(root.join("out"))
            .current_dir(root)
            .output()
            .expect("run rustc");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// The session dirs (not lock files) in every cache of `incremental`.
    fn sessions(incremental: &Path) -> Vec<String> {
        let mut out: Vec<String> = incremental_caches(incremental)
            .into_iter()
            .flat_map(|(cache, _)| fs::read_dir(cache).unwrap().flatten())
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    /// Regression (CrewForge): every crate's incremental cache held two
    /// sessions, the second a dead copy rustc only collects at the crate's
    /// NEXT compile: 2.1 GB of a 4.7 GB `incremental/`. Against real
    /// rustc: the second compile leaves two, the prune leaves the newest
    /// and takes the dead one's lock file, and the next compile still
    /// reuses the surviving session.
    #[test]
    fn regression_rustc_keeps_a_dead_incremental_session_until_the_next_compile() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let profile = root.to_path_buf();
        let incremental = root.join("incremental");
        rustc_incremental(root, "pub fn f() -> u32 { 1 }\n");
        assert_eq!(sessions(&incremental).len(), 1);
        rustc_incremental(root, "pub fn f() -> u32 { 1 }\npub fn g() -> u32 { 2 }\n");
        let two = sessions(&incremental);
        assert_eq!(two.len(), 2, "rustc's own steady state: {two:?}");

        let dry = prune_superseded_sessions(&profile, true);
        assert_eq!(dry.sessions_removed, 1);
        assert!(dry.bytes_freed > 0);
        assert_eq!(sessions(&incremental), two, "a dry run removes nothing");

        let report = prune_superseded_sessions(&profile, false);
        assert_eq!(report.sessions_removed, 1);
        assert_eq!(sessions(&incremental), vec![two[1].clone()], "the newest session stays");
        let cache = incremental_caches(&incremental).remove(0).0;
        let locks = fs::read_dir(&cache).unwrap().flatten().filter(|e| e.path().is_file()).count();
        assert_eq!(locks, 1, "the dead session's lock file goes with it");
        assert_eq!(prune_superseded_sessions(&profile, false).sessions_removed, 0);

        // The survivor is a session rustc accepts: the next compile starts
        // from it (two again: the survivor and its successor).
        rustc_incremental(root, "pub fn f() -> u32 { 1 }\npub fn g() -> u32 { 3 }\n");
        let after = sessions(&incremental);
        assert_eq!(after.len(), 2, "{after:?}");
        assert!(after.contains(&two[1]), "the next compile must have loaded the kept session: {after:?}");
    }

    /// A session a compile is still copying (it holds the lock) and a
    /// `-working` session are rustc's; only an unlocked, finalized,
    /// non-newest session goes.
    #[test]
    fn a_locked_or_working_session_is_left_to_rustc() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("incremental-hotpatch/app-1abc");
        let session = |stem: &str, suffix: &str| {
            fs::create_dir_all(cache.join(format!("{stem}-{suffix}"))).unwrap();
            fs::write(cache.join(format!("{stem}-{suffix}/dep-graph.bin")), [0u8; 64]).unwrap();
            fs::write(cache.join(format!("{stem}.lock")), "").unwrap();
        };
        session("s-aaa1-r1", "hash");
        session("s-aaa2-r2", "hash");
        session("s-aaa3-r3", "hash");
        session("s-aaa4-r4", "working");
        let held = fs::File::open(cache.join("s-aaa1-r1.lock")).unwrap();
        held.lock_shared().unwrap();

        let report = prune_superseded_sessions(tmp.path(), false);
        assert_eq!(report.sessions_removed, 1);
        assert_eq!(report.bytes_freed, 64);
        assert_eq!(
            sessions(&tmp.path().join("incremental-hotpatch")),
            ["s-aaa1-r1-hash", "s-aaa3-r3-hash", "s-aaa4-r4-working"]
        );
        assert!(!cache.join("s-aaa2-r2.lock").exists());

        // Once the compile lets go, the session goes. Through `eventually`:
        // a sibling test spawning `rustc` or `cargo` at the moment of the
        // drop gives its child a copy of `held`, and the lock lasts until
        // that child's exec closes it (#2988).
        drop(held);
        eventually(|| (prune_superseded_sessions(tmp.path(), false).sessions_removed == 1).then_some(()));
        assert_eq!(sessions(&tmp.path().join("incremental-hotpatch")), ["s-aaa3-r3-hash", "s-aaa4-r4-working"]);
    }

    /// Timestamps compare as numbers: rustc writes them in base 36, and a
    /// longer one is later whatever its first digit.
    #[test]
    fn session_names_parse() {
        assert_eq!(finalized_session_timestamp("s-10-r-hash"), Some(36));
        assert!(finalized_session_timestamp("s-zz-r-hash") < finalized_session_timestamp("s-100-r-hash"));
        assert_eq!(finalized_session_timestamp("s-10-r-working"), None);
        assert_eq!(finalized_session_timestamp("s-10-r"), None);
        assert_eq!(finalized_session_timestamp("query-cache.bin"), None);
        assert_eq!(
            session_lock_path(Path::new("/c/s-10-r-hash")),
            Some(PathBuf::from("/c/s-10-r.lock"))
        );
    }

    // ── Recency fallback ─────────────────────────────────────────────

    /// Regression: the hot-patch replay's
    /// `incremental-hotpatch/` piled up 19 dead caches for one crate,
    /// because only `incremental/` was ever trimmed and rustc never
    /// collects another hash's dir. Both are trimmed now.
    #[test]
    fn regression_incremental_hotpatch_caches_never_pruned() {
        let target = tempfile::tempdir().unwrap();
        let profile = target.path().join("wasm32-unknown-unknown/debug");
        for dir in INCREMENTAL_DIRS {
            let inc = profile.join(dir);
            cache(&inc, "crewforge_main-1a2b", 300);
            cache(&inc, "crewforge_main-3c4d", 200);
            cache(&inc, "crewforge_main-5e6f", 100);
            cache(&inc, "ui_shared-77", 50);
        }
        assert_eq!(prune_incremental(target.path(), 1), 4, "two dead caches per incremental dir");
        for dir in INCREMENTAL_DIRS {
            let inc = profile.join(dir);
            assert!(inc.join("crewforge_main-5e6f").is_dir(), "{dir}: newest kept");
            assert!(!inc.join("crewforge_main-1a2b").exists(), "{dir}: oldest removed");
            assert!(!inc.join("crewforge_main-3c4d").exists(), "{dir}");
            assert!(inc.join("ui_shared-77").is_dir(), "{dir}: a lone cache is untouched");
        }
    }

    #[test]
    fn per_dir_keep_counts_apply_to_their_own_dir() {
        let target = tempfile::tempdir().unwrap();
        let profile = target.path().join("debug");
        for dir in INCREMENTAL_DIRS {
            for (i, age) in [300, 200, 100].iter().enumerate() {
                cache(&profile.join(dir), &format!("app-{i}"), *age);
            }
        }
        let removed = prune_incremental_dirs(target.path(), &[("incremental", 2), ("incremental-hotpatch", 1)]);
        assert_eq!(removed, 1 + 2);
        assert!(profile.join("incremental/app-1").is_dir() && profile.join("incremental/app-2").is_dir());
        assert!(!profile.join("incremental/app-0").exists());
        assert!(profile.join("incremental-hotpatch/app-2").is_dir());
        assert!(!profile.join("incremental-hotpatch/app-1").exists());
    }

    #[test]
    fn a_profile_whose_build_is_running_is_skipped() {
        let target = tempfile::tempdir().unwrap();
        let profile = target.path().join("debug");
        let inc = profile.join("incremental");
        cache(&inc, "app-1", 300);
        cache(&inc, "app-2", 100);
        let lock = fs::File::create(profile.join(".cargo-lock")).unwrap();
        lock.lock().unwrap();
        // A second handle can't take the lock while `lock` holds it.
        assert_eq!(prune_incremental(target.path(), 1), 0);
        drop(lock);
        assert_eq!(eventually(|| Some(prune_incremental(target.path(), 1)).filter(|n| *n > 0)), 1);
    }

    /// A running RELEASE build (no `incremental/`) must still block
    /// removing its target dir.
    #[test]
    fn a_running_release_build_blocks_try_acquire_all() {
        let target = tempfile::tempdir().unwrap();
        let release = target.path().join("wasm32-unknown-unknown/release");
        fs::create_dir_all(release.join(".fingerprint")).unwrap();
        let lock = fs::File::create(release.join(".cargo-lock")).unwrap();
        lock.lock().unwrap();
        assert!(CargoBuildLocks::try_acquire_all(target.path()).is_none());
        drop(lock);
        eventually(|| CargoBuildLocks::try_acquire_all(target.path()));
    }

    #[test]
    fn non_cache_entries_are_left_alone() {
        let target = tempfile::tempdir().unwrap();
        let inc = target.path().join("debug/incremental");
        cache(&inc, "app-1", 300);
        cache(&inc, "app-2", 100);
        fs::create_dir_all(inc.join("NotACache")).unwrap();
        fs::create_dir_all(inc.join("weird-HASH")).unwrap();
        fs::write(inc.join("file-1"), b"").unwrap();
        assert_eq!(prune_incremental_dir(&inc, 1), 1);
        assert!(inc.join("NotACache").is_dir() && inc.join("weird-HASH").is_dir());
        assert!(inc.join("file-1").is_file());
    }

    #[test]
    fn keep_newest_units_drops_superseded_hashes_in_every_unit_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("wasm32-unknown-unknown/debug");
        let (old, new) = ("1111111111111111", "2222222222222222");
        for h in [old, new] {
            touch(&p.join(format!(".fingerprint/web-sys-{h}/lib-web_sys")));
            touch(&p.join(format!("deps/libweb_sys-{h}.rlib")));
            touch(&p.join(format!("build/web-sys-{h}/output")));
        }
        age(&p.join(format!(".fingerprint/web-sys-{old}")), 3600);
        let dry = prune_units_keep_newest(&p, true);
        assert_eq!(dry.units_removed, 3);
        assert!(p.join(format!("deps/libweb_sys-{old}.rlib")).is_file(), "dry run deletes nothing");
        let real = prune_units_keep_newest(&p, false);
        assert_eq!(real, dry, "a dry run reports exactly what a real one does");
        assert!(!p.join(format!("deps/libweb_sys-{old}.rlib")).exists());
        assert!(!p.join(format!("build/web-sys-{old}")).exists());
        assert!(p.join(format!("deps/libweb_sys-{new}.rlib")).is_file());
    }

    // ── Records ──────────────────────────────────────────────────────

    #[test]
    fn unit_hash_reads_every_cargo_entry_shape() {
        let h = "0123456789abcdef";
        for name in [
            format!("libfoo-{h}.rlib"),
            format!("libfoo_bar-{h}.a"),
            format!("foo-bar-{h}"),
            format!("foo-{h}.d"),
            format!("foo-{h}.akm9p2g7f21dtliex8jt56m6l.03ls564.rcgu.o"),
            format!("web-sys-{h}"),
        ] {
            assert_eq!(unit_hash(&name), Some(h), "{name}");
        }
        for name in [
            "libfoo.a",
            "foo-3bzbwlg4uzxox",
            "foo-0123456789ABCDEF",
            "-0123456789abcdef",
            "foo-0123456789abcdef0",
            "build-script-build",
            "libruntime_layout-0123456789abcdefab.rlib",
            "crate-zzzzzzzzzzzzzzzz",
        ] {
            assert_eq!(unit_hash(name), None, "{name}");
        }
    }

    #[test]
    fn json_messages_yield_unit_hashes_and_local_crates() {
        let mut u = CargoUnits::default();
        assert!(u.absorb(r#"{"reason":"compiler-artifact","package_id":"registry+https://x#serde@1.0.0","target":{"name":"serde","kind":["lib"]},"filenames":["/t/a/debug/deps/libserde-1111111111111111.rlib"],"executable":null,"fresh":true}"#));
        assert!(u.absorb(r#"{"reason":"compiler-artifact","package_id":"path+file:///app#my-app@0.1.0","target":{"name":"my-app","kind":["lib"]},"filenames":["/t/a/debug/deps/libmy_app-2222222222222222.rlib"],"executable":null,"fresh":false}"#));
        assert!(u.absorb(r#"{"reason":"compiler-artifact","package_id":"registry+https://x#libc@0.2.0","target":{"name":"build-script-build","kind":["custom-build"]},"filenames":["/t/debug/build/libc-3333333333333333/build-script-build"],"executable":null,"fresh":true}"#));
        assert!(u.absorb(r#"{"reason":"build-script-executed","package_id":"x","out_dir":"/t/a/debug/build/libc-4444444444444444/out"}"#));
        assert!(u.absorb(r#"{"reason":"compiler-artifact","package_id":"path+file:///app#my-app@0.1.0","target":{"name":"srv","kind":["bin"]},"filenames":["/t/debug/srv"],"executable":"/t/debug/srv","fresh":true}"#));
        assert!(u.absorb(r#"{"reason":"build-finished","success":true}"#));
        assert!(!u.absorb("hello from a build script"));
        let want: BTreeSet<String> = ["1111111111111111", "2222222222222222", "3333333333333333", "4444444444444444"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(u.hashes, want);
        assert_eq!(u.local_crates, BTreeSet::from(["my_app".to_string(), "srv".to_string()]));
        assert_eq!(u.unhashed_packages, BTreeSet::from(["my-app".to_string()]), "the uplifted bin carries no hash");
        assert_eq!(u.executable.as_deref(), Some(Path::new("/t/debug/srv")));
    }

    #[test]
    fn variant_keys_are_file_safe_and_distinct() {
        assert_eq!(features_variant(&[]), "default");
        assert_eq!(features_variant(&["dev", "aas", "dev"]), "aas+dev");
        assert_eq!(variant_key("app-main"), "app-main");
        let a = variant_key("/ws/crates/server/Cargo.toml --bin srv");
        let b = variant_key("/ws/crates/server/Cargo.toml --bin srv2");
        assert_ne!(a, b);
        for k in [&a, &b] {
            assert!(!k.contains('/') && !k.contains(' ') && !k.starts_with('.'), "{k}");
        }
        assert_ne!(variant_key("a/b"), variant_key("a_b"), "sanitizing alike must not collide");
    }

    fn write_record(profile: &Path, variant: &str, hashes: &[&str], inc: &[(&str, &str, &str)]) {
        let mut r = Record { hashes: hashes.iter().map(|h| h.to_string()).collect(), ..Default::default() };
        for (key, krate, dir) in inc {
            r.incremental
                .entry(key.to_string())
                .or_default()
                .entry(krate.to_string())
                .or_default()
                .insert(dir.to_string());
        }
        fs::create_dir_all(profile.join(RECORDS_DIR)).unwrap();
        fs::write(profile.join(RECORDS_DIR).join(format!("{variant}.json")), serde_json::to_vec(&r).unwrap())
            .unwrap();
    }

    /// The prune keeps the union of every recorded variant and removes
    /// the rest; a host dir is left alone while any triple built with that
    /// profile has no record.
    #[test]
    fn prune_keeps_every_recorded_variant_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let sim = t.join("aarch64-apple-ios-sim/debug");
        let host = t.join("debug");
        let (dev, plain, old) = ("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc");
        for h in [dev, plain, old] {
            touch(&sim.join(format!("deps/libapp-{h}.a")));
            touch(&sim.join(format!(".fingerprint/app-{h}/lib-app")));
            touch(&host.join(format!("deps/libmacros-{h}.dylib")));
        }
        for d in ["app-1dev", "app-2plain", "app-3old"] {
            fs::create_dir_all(sim.join("incremental").join(d)).unwrap();
        }
        write_record(&sim, "dev", &[dev], &[("aarch64-apple-ios-sim/debug", "app", "app-1dev")]);
        write_record(&sim, "default", &[plain], &[("aarch64-apple-ios-sim/debug", "app", "app-2plain")]);

        // A device dir with no record yet: the host dir must survive.
        touch(&t.join("aarch64-apple-ios/debug/deps/libapp-dddddddddddddddd.a"));
        let report = prune_profile_by_records(t, &sim, false);
        assert!(!is_recorded(t, &host), "device dir has no record");
        assert_eq!(prune_profile_by_records(t, &host, false), GcReport::default());

        for h in [dev, plain] {
            assert!(sim.join(format!("deps/libapp-{h}.a")).is_file(), "{h} is recorded");
            assert!(sim.join(format!(".fingerprint/app-{h}")).is_dir());
        }
        assert!(!sim.join(format!("deps/libapp-{old}.a")).exists(), "superseded unit removed");
        assert!(!sim.join(format!(".fingerprint/app-{old}")).exists());
        assert!(sim.join("incremental/app-1dev").is_dir() && sim.join("incremental/app-2plain").is_dir());
        assert!(!sim.join("incremental/app-3old").exists());
        assert_eq!((report.units_removed, report.incremental_removed), (2, 1));

        // Once the device dir has a record, the host dir is pruned against
        // the union of both triples' records.
        write_record(&t.join("aarch64-apple-ios/debug"), "default", &[plain], &[]);
        prune_profile_by_records(t, &host, false);
        assert!(host.join(format!("deps/libmacros-{dev}.dylib")).is_file());
        assert!(host.join(format!("deps/libmacros-{plain}.dylib")).is_file());
        assert!(!host.join(format!("deps/libmacros-{old}.dylib")).exists());
    }

    /// A no-`--target` build records in the host dir itself, and its own
    /// units there count alongside the host units of triple builds (the
    /// macOS wrapper: a host-arch dev build beside a universal publish).
    #[test]
    fn a_host_build_records_in_the_host_dir_and_keeps_triple_host_units() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let host = t.join("debug");
        let (mine, universal, old) = ("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc");
        for h in [mine, universal, old] {
            touch(&host.join(format!("deps/libx-{h}.rlib")));
        }
        touch(&t.join(format!("x86_64-apple-darwin/debug/deps/liby-{universal}.rlib")));
        write_record(&t.join("x86_64-apple-darwin/debug"), "default", &[universal], &[]);
        write_record(&host, "dev", &[mine], &[]);
        let report = prune_profile_by_records(t, &host, false);
        assert_eq!(report.units_removed, 1);
        assert!(host.join(format!("deps/libx-{mine}.rlib")).is_file());
        assert!(host.join(format!("deps/libx-{universal}.rlib")).is_file(), "a triple build's host unit");
        assert!(!host.join(format!("deps/libx-{old}.rlib")).exists());
    }

    /// A record with a TTL that was not refreshed in time no longer keeps
    /// anything, and is removed; one without a TTL never expires.
    #[test]
    fn expired_records_stop_keeping_units() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let p = t.join("debug");
        let (gone, kept, wrapper) = ("aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc");
        for h in [gone, kept, wrapper] {
            touch(&p.join(format!("deps/libx-{h}.rlib")));
        }
        let rec = |variant: &str, hash: &str, ttl: Option<u64>| {
            let r = Record { hashes: [hash.to_string()].into(), ttl_secs: ttl, ..Default::default() };
            let path = p.join(RECORDS_DIR).join(format!("{variant}.json"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, serde_json::to_vec(&r).unwrap()).unwrap();
            path
        };
        let old_app = rec("old-app", gone, Some(60));
        age(&old_app, 3600);
        rec("live-app", kept, Some(60));
        let ancient = rec("dev", wrapper, None);
        age(&ancient, 400 * 86_400);
        prune_profile_by_records(t, &p, false);
        assert!(!p.join(format!("deps/libx-{gone}.rlib")).exists(), "expired record keeps nothing");
        assert!(!old_app.exists(), "expired record removed");
        assert!(p.join(format!("deps/libx-{kept}.rlib")).is_file());
        assert!(p.join(format!("deps/libx-{wrapper}.rlib")).is_file(), "no TTL, no expiry");
    }

    #[test]
    fn a_locked_profile_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let sim = tmp.path().join("x/debug");
        touch(&sim.join("deps/libapp-cccccccccccccccc.a"));
        write_record(&sim, "dev", &["aaaaaaaaaaaaaaaa"], &[]);
        let lock = fs::File::create(sim.join(".cargo-lock")).unwrap();
        lock.lock().unwrap();
        let report = prune_profile_by_records(tmp.path(), &sim, false);
        assert_eq!(report.skipped_locked, 1);
        assert!(sim.join("deps/libapp-cccccccccccccccc.a").is_file());
    }

    /// `prune_recorded` (what `clean --stale` runs) removes exactly what a
    /// build's own prune would, reports the unrecorded profile dirs for
    /// the fallback, and a dry run deletes nothing.
    #[test]
    fn prune_recorded_matches_the_build_prune_and_lists_unrecorded_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let rec = t.join("wasm32-unknown-unknown/debug");
        let legacy = t.join("aarch64-apple-ios/debug");
        for h in ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"] {
            touch(&rec.join(format!("deps/libx-{h}.rlib")));
            touch(&legacy.join(format!("deps/libx-{h}.rlib")));
        }
        write_record(&rec, "app", &["aaaaaaaaaaaaaaaa"], &[]);
        let (dry, unrecorded) = prune_recorded(t, true);
        assert_eq!(dry.units_removed, 1);
        assert!(rec.join("deps/libx-bbbbbbbbbbbbbbbb.rlib").is_file(), "dry run");
        assert_eq!(unrecorded, vec![legacy.clone()], "the host dir has no deps, so it is not a profile dir");
        let (real, _) = prune_recorded(t, false);
        assert_eq!(real, dry);
        assert!(!rec.join("deps/libx-bbbbbbbbbbbbbbbb.rlib").exists());
        assert!(legacy.join("deps/libx-bbbbbbbbbbbbbbbb.rlib").is_file(), "unrecorded: left to the fallback");
    }

    fn host_triple() -> String {
        let out = Command::new("rustc").arg("-vV").output().expect("rustc -vV");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
            .expect("host triple")
    }

    struct Probe {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        target: PathBuf,
        triple: Option<String>,
    }

    impl Probe {
        /// A wrapper-shaped crate: a root (`staticlib`, or `bin`) over a
        /// path dep whose `dev` feature the root's `dev` turns on — the
        /// wrapper shape in miniature.
        fn new(root_kind: &str, triple: bool) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let dir = fs::canonicalize(tmp.path()).unwrap();
            let w = |p: &str, s: &str| {
                let p = dir.join(p);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, s).unwrap();
            };
            let (target_section, src) = match root_kind {
                "staticlib" => (
                    "[lib]\ncrate-type = [\"staticlib\"]\n",
                    ("wrapper/src/lib.rs", "#[no_mangle] pub extern \"C\" fn probe() -> u32 { native::v() }\n"),
                ),
                _ => ("", ("wrapper/src/main.rs", "fn main() { println!(\"{}\", native::v()); }\n")),
            };
            w(
                "wrapper/Cargo.toml",
                &format!("[workspace]\n[package]\nname = \"probe-wrapper\"\nversion = \"0.0.1\"\nedition = \"2021\"\n{target_section}[dependencies]\nnative = {{ path = \"../native\" }}\n[features]\ndev = [\"native/dev\"]\n"),
            );
            w(src.0, src.1);
            // A PATH package with a `cdylib` lib target, like
            // `backend-android-mobile`: cargo drops the hash from all its
            // outputs, so only its fingerprint dir carries one.
            w("native/Cargo.toml", "[package]\nname = \"native\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n[dependencies]\nleaf = { path = \"../leaf\" }\n[features]\ndev = [\"leaf/dev\"]\n");
            w("native/src/lib.rs", "pub fn v() -> u32 { leaf::v() }\n");
            // Build scripts on two path packages: rustc names every build
            // script's incremental cache `build_script_build-<id>`, so one
            // crate name maps to several live caches.
            w("native/build.rs", "fn main() {}\n");
            w("leaf/build.rs", "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); }\n");
            w("leaf/src/lib.rs", "pub fn v() -> u32 { if cfg!(feature = \"dev\") { 2 } else { 1 } }\n");
            let p = Self {
                target: dir.join("wrapper/target"),
                dir,
                _tmp: tmp,
                triple: triple.then(host_triple),
            };
            p.release_leaf("0.1.0");
            p
        }

        /// Publish a new leaf version: every unit above it rehashes, as a
        /// framework release does to everything above the bumped crate.
        fn release_leaf(&self, version: &str) {
            fs::write(
                self.dir.join("leaf/Cargo.toml"),
                format!("[package]\nname = \"leaf\"\nversion = \"{version}\"\nedition = \"2021\"\n[features]\ndev = []\n"),
            )
            .unwrap();
        }

        fn build(&self, features: &[String]) -> (CargoUnits, GcReport) {
            let mut cmd = Command::new("cargo");
            cmd.args(["build", "--offline", "--quiet"])
                .current_dir(self.dir.join("wrapper"))
                .env("CARGO_TARGET_DIR", &self.target);
            if let Some(t) = &self.triple {
                cmd.args(["--target", t]);
            }
            if !features.is_empty() {
                cmd.arg("--features").arg(features.join(","));
            }
            let spec = BuildSpec::wrapper(&self.target, self.triple.as_deref(), false, features);
            build_and_prune(&mut cmd, &spec).expect("cargo build")
        }

        fn profile(&self) -> PathBuf {
            match &self.triple {
                Some(t) => self.target.join(t).join("debug"),
                None => self.target.join("debug"),
            }
        }

        /// Root units in `deps/` — one per live generation.
        fn root_units(&self) -> usize {
            self.count("deps", |n| {
                (n.starts_with("libprobe_wrapper-") && n.ends_with(".a"))
                    || (n.starts_with("probe_wrapper-") && !n.contains('.'))
            })
        }

        /// [`Self::count`] over the build's profile dir and the host dir
        /// (once, when they are the same dir).
        fn count_host_and_build(&self, sub: &str, f: impl Fn(&str) -> bool) -> usize {
            let host = self.target.join("debug");
            let mut dirs = vec![self.profile()];
            if host != self.profile() {
                dirs.push(host);
            }
            dirs.iter()
                .map(|d| {
                    fs::read_dir(d.join(sub))
                        .map(|r| r.flatten().filter(|e| e.file_name().to_str().is_some_and(&f)).count())
                        .unwrap_or(0)
                })
                .sum()
        }

        fn count(&self, sub: &str, f: impl Fn(&str) -> bool) -> usize {
            fs::read_dir(self.profile().join(sub))
                .map(|d| d.flatten().filter(|e| e.file_name().to_str().is_some_and(&f)).count())
                .unwrap_or(0)
        }
    }

    /// Also a regression for the prune itself: a path `cdylib` dependency
    /// (`native`, like `backend-android-mobile`) reports outputs with no
    /// hash, so its fingerprint dir read as superseded and was deleted after
    /// EVERY build — and cargo recompiled it on every run.
    ///
    /// Regression: every framework release left a
    /// whole superseded generation in the iOS wrapper's target — root
    /// staticlib included, ~1.1 GB each, times two for dev on/off — and
    /// nothing ever removed one. After a build exactly the units the
    /// recorded variants use survive: the current dev AND non-dev builds,
    /// nothing older, and neither variant has to recompile because of it.
    fn superseded_generations_are_pruned(p: Probe) {
        let dev = vec!["dev".to_string()];

        let (_, first) = p.build(&[]);
        assert_eq!(first.incremental_removed, 0, "a first build removed its own caches: {first:?}");
        let (_, first_dev) = p.build(&dev);
        assert_eq!(first_dev.units_removed + first_dev.incremental_removed, 0, "{first_dev:?}");
        assert_eq!(p.root_units(), 2, "dev and non-dev roots coexist");
        assert_eq!(
            p.count_host_and_build("incremental", |n| n.starts_with("build_script_build-")),
            4,
            "both build scripts keep their incremental cache, per variant (cargo compiles a \
             build script with its package's features)"
        );

        // A release: dev rebuilds against the new leaf. The old dev
        // generation goes; the current non-dev build stays.
        p.release_leaf("0.2.0");
        let (units, report) = p.build(&dev);
        assert!(units.recompiled > 0);
        assert!(report.unidentified.is_empty(), "every hash-less unit found from its fingerprint: {report:?}");
        assert_eq!(p.root_units(), 2, "old dev root pruned, non-dev root kept: {report:?}");
        assert!(report.units_removed > 0);

        // Non-dev catches up; its old generation goes too.
        p.build(&[]);
        assert_eq!(p.root_units(), 2);
        assert_eq!(p.count("deps", |n| n.starts_with("libleaf-") && n.ends_with(".rlib")), 2);
        for krate in ["probe_wrapper-", "leaf-"] {
            let n = p.count("incremental", |n| n.starts_with(krate));
            assert!(n <= 2, "{krate}: {n} incremental caches for two variants");
        }

        // A prune never deletes what the build it follows used: the same
        // variant again is fully fresh.
        let (plain_again, _) = p.build(&[]);
        assert_eq!(plain_again.recompiled_packages, BTreeSet::new(), "the non-dev build lost live units to its own prune");

        // Nor what the OTHER variant uses. `native` is the exception cargo
        // makes itself: a path cdylib writes the same hash-less outputs for
        // both variants, so cargo rebuilds it, and the root above it, on
        // every switch — prune or no prune. Everything hashed must survive.
        let (switched, _) = p.build(&dev);
        let collides: BTreeSet<String> = ["native", "probe-wrapper"].map(String::from).into();
        assert!(
            switched.recompiled_packages.is_subset(&collides),
            "switching to dev recompiled {:?}: the non-dev prune deleted dev units",
            switched.recompiled_packages
        );
        let (dev_again, _) = p.build(&dev);
        assert_eq!(dev_again.recompiled_packages, BTreeSet::new(), "the dev build lost live units to its own prune");
    }

    #[test]
    fn regression_superseded_wrapper_generations_pile_up() {
        superseded_generations_are_pruned(Probe::new("staticlib", true));
    }

    /// The desktop wrappers build a `bin` for the host WITHOUT `--target`,
    /// so units, build scripts and records all share `<target>/debug`, and
    /// the root's only reported output is the uplifted, hash-less binary.
    #[test]
    fn regression_superseded_host_bin_wrapper_generations_pile_up() {
        superseded_generations_are_pruned(Probe::new("bin", false));
    }

    #[test]
    fn incremental_snapshot_sees_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let inc = tmp.path().join("debug/incremental/app-1x");
        fs::create_dir_all(&inc).unwrap();
        fs::create_dir_all(tmp.path().join("debug/deps")).unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        fs::File::open(&inc).unwrap().set_modified(old).unwrap();
        let snap = IncrementalSnapshot::take(tmp.path());
        assert!(!snap.touched(&inc, old));
        assert!(snap.touched(&inc, SystemTime::now()));
        assert!(snap.touched(&tmp.path().join("debug/incremental/app-2y"), old), "new dir");
    }
}
