//! One list of every target dir the CLI builds into on this machine, and
//! the eviction that bounds what they hold together.
//!
//! Each CLI build gets a target dir of its own: a web dir per build
//! configuration, a private one per generated wrapper, the dev server's,
//! the catalog's, and all of them again under `target/isolated/<key>/`
//! for an isolated session, per project, per checkout. [`target_gc`]
//! trims the inside of a dir a build is using; nothing there can remove a
//! dir no build comes back to, because the only code that knows the dir
//! exists is the build that stopped running. Measured on CrewForge: 30 GB
//! under `target/isolated/robot-web` and 20 GB in a second checkout's
//! target, out of 98 GB of build output.
//!
//! So every recorded build ([`target_gc::record_and_prune`]) also notes
//! its target dir here ([`note_build`](crate::build_dirs::note_build)): one small file per dir under
//! `~/.idealyst/build-dirs/`, holding the path, when a build last used it
//! and how big it was when last measured. [`evict`](crate::build_dirs::evict) reads that list and
//! removes whole dirs, least recently used first, by two rules:
//!
//! - **Age** ([`Policy::max_age`](crate::build_dirs::Policy::max_age)): a dir no build has used for that long.
//! - **Budget** ([`Policy::budget_bytes`](crate::build_dirs::Policy::budget_bytes)): while the listed dirs total
//!   more than the budget, the least recently used one that has been idle
//!   for at least [`Policy::min_idle`](crate::build_dirs::Policy::min_idle).
//!
//! A removed dir costs its next build a cold compile and nothing else.
//! A dir is only ever removed while holding every cargo build lock in it
//! ([`target_gc::CargoBuildLocks`]), and only if it still looks like a
//! cargo target dir ([`is_target_dir`](crate::build_dirs::is_target_dir)): the list is a set of files in
//! the home directory, and a path in one is not proof of what is there.
//!
//! Off unless the process turns it on ([`enable`](crate::build_dirs::enable)): the `idealyst` binary
//! does at startup, a test never does, so tests leave no entries behind.
//!
//! [`target_gc`]: crate::target_gc
//! [`target_gc::record_and_prune`]: crate::target_gc::record_and_prune
//! [`target_gc::CargoBuildLocks`]: crate::target_gc::CargoBuildLocks

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::target_gc::{self, CargoBuildLocks};

/// The entry format's version. A reader skips an entry of another one.
pub const ENTRY_VERSION: u32 = 1;

/// How long a measured size is trusted before the dir is walked again. A
/// build dir is tens of thousands of files, and a dev session records a
/// build on every rebuild.
pub const MEASURE_INTERVAL: Duration = Duration::from_secs(3600);

/// The automatic [`Policy::max_age`] when [`TTL_DAYS_ENV`] is unset:
/// the same month a web target dir keeps an app's units without a rebuild
/// (`build_web::WEB_RECORD_TTL`).
pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(30 * 86_400);

/// [`Policy::min_idle`] for the automatic eviction: a dir a build used
/// today is very likely a running dev session's, which holds no cargo
/// lock between rebuilds.
pub const DEFAULT_MIN_IDLE: Duration = Duration::from_secs(24 * 3600);

/// Days a dir may go unused before the automatic eviction removes it.
/// `0` turns the age rule off. Unset: [`DEFAULT_MAX_AGE`].
pub const TTL_DAYS_ENV: &str = "IDEALYST_BUILD_DIR_TTL_DAYS";

/// The automatic budget, in GB (a decimal is accepted), for every listed
/// dir together. Unset or `0`: no budget.
pub const BUDGET_GB_ENV: &str = "IDEALYST_BUILD_BUDGET_GB";

/// One target dir the CLI has built into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub version: u32,
    /// The target dir, as the build named it.
    pub path: PathBuf,
    /// What built into it last: the build's record variant (an app name,
    /// a feature set).
    pub built: String,
    /// Unix seconds of the last recorded build.
    pub last_used: u64,
    /// Its size when last measured, and when that was (unix seconds).
    #[serde(default)]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub measured_at: Option<u64>,
}

static REGISTRY: OnceLock<PathBuf> = OnceLock::new();

/// Turn the list on for this process, kept in `registry`. The first call
/// decides; see the module docs for why it is not on by default.
pub fn enable(registry: PathBuf) {
    let _ = REGISTRY.set(registry);
}

/// `~/.idealyst/build-dirs`. `None` without a home directory.
pub fn default_registry() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".idealyst").join("build-dirs"))
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A build just used `target_dir`: list it, and apply the automatic
/// policy ([`Policy::from_env`]) when its size was re-measured, which is
/// at most once per [`MEASURE_INTERVAL`] per dir. Does nothing unless
/// [`enable`]d. Never fails a build: a problem is one log line.
pub fn note_build(target_dir: &Path, built: &str) {
    let Some(registry) = REGISTRY.get() else {
        return;
    };
    let now = unix_now();
    match touch(registry, target_dir, built, now) {
        Ok(entry) if entry.measured_at == Some(now) => {
            let policy = Policy::from_env();
            if policy.is_bounded() {
                let report = evict(registry, &policy, &[target_dir], now, false);
                for gone in &report.removed {
                    eprintln!(
                        "[build-dirs] removed {} ({:.1} GB, unused for {} day(s)); set {TTL_DAYS_ENV} / {BUDGET_GB_ENV} to change when",
                        gone.path.display(),
                        gone.bytes as f64 / 1e9,
                        now.saturating_sub(gone.last_used) / 86_400,
                    );
                }
            }
        }
        Ok(_) => {}
        Err(e) => eprintln!("[build-dirs] could not list {}: {e}", target_dir.display()),
    }
}

/// Where `target_dir`'s entry lives in `registry`: named by a hash of the
/// path, so one dir has one entry and two builds never write one file
/// for different dirs.
pub fn entry_path(registry: &Path, target_dir: &Path) -> PathBuf {
    registry.join(format!("{:016x}.json", target_gc::fnv1a(target_dir.to_string_lossy().as_bytes())))
}

/// Record a build of `target_dir` at `now`, measuring the dir if it has
/// no size yet or its size is older than [`MEASURE_INTERVAL`]. Returns
/// the entry as written.
pub fn touch(registry: &Path, target_dir: &Path, built: &str, now: u64) -> std::io::Result<Entry> {
    fs::create_dir_all(registry)?;
    let path = entry_path(registry, target_dir);
    let previous = read_entry(&path).filter(|e| e.path == target_dir);
    let fresh = previous
        .as_ref()
        .and_then(|e| Some((e.bytes?, e.measured_at?)))
        .filter(|(_, at)| now.saturating_sub(*at) < MEASURE_INTERVAL.as_secs());
    let (bytes, measured_at) = fresh.unwrap_or_else(|| (target_gc::dir_size(target_dir), now));
    let entry = Entry {
        version: ENTRY_VERSION,
        path: target_dir.to_path_buf(),
        built: built.to_string(),
        last_used: now,
        bytes: Some(bytes),
        measured_at: Some(measured_at),
    };
    write_entry(&path, &entry)?;
    Ok(entry)
}

fn read_entry(path: &Path) -> Option<Entry> {
    let entry: Entry = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (entry.version == ENTRY_VERSION).then_some(entry)
}

/// Written beside and renamed over, so a reader never sees half a file.
fn write_entry(path: &Path, entry: &Entry) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec_pretty(entry).map_err(std::io::Error::other)?)?;
    fs::rename(&tmp, path)
}

/// Every listed dir that still exists, least recently used first. An
/// entry whose dir is gone (removed by hand, by `idealyst clean`, by a
/// retired web key) is deleted on the way.
pub fn entries(registry: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    for file in fs::read_dir(registry).into_iter().flatten().flatten() {
        let path = file.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(entry) = read_entry(&path) else {
            continue;
        };
        if entry.path.is_dir() {
            out.push(entry);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    out.sort_by(|a, b| (a.last_used, &a.path).cmp(&(b.last_used, &b.path)));
    out
}

/// [`entries`] with every size measured now. Slow on a large list: for
/// a command a person runs, not for a build.
pub fn measured_entries(registry: &Path, now: u64) -> Vec<Entry> {
    let mut all = entries(registry);
    for entry in &mut all {
        entry.bytes = Some(target_gc::dir_size(&entry.path));
        entry.measured_at = Some(now);
        let _ = write_entry(&entry_path(registry, &entry.path), entry);
    }
    all
}

/// What [`evict`] may remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    /// Remove a dir no build has used for this long.
    pub max_age: Option<Duration>,
    /// Remove least-recently-used dirs while the list totals more than this.
    pub budget_bytes: Option<u64>,
    /// The budget never takes a dir used more recently than this. A dev
    /// session holds no cargo lock between rebuilds, so "idle since this
    /// morning" is not "unused"; the age rule needs no such guard.
    pub min_idle: Duration,
}

impl Policy {
    /// The automatic policy: [`TTL_DAYS_ENV`] (default
    /// [`DEFAULT_MAX_AGE`]), [`BUDGET_GB_ENV`] (default none),
    /// [`DEFAULT_MIN_IDLE`].
    pub fn from_env() -> Self {
        Self::from_settings(std::env::var(TTL_DAYS_ENV).ok().as_deref(), std::env::var(BUDGET_GB_ENV).ok().as_deref())
    }

    /// [`from_env`](Self::from_env) on the two variables' values. A value
    /// that does not parse counts as unset, so a typo cannot delete more
    /// than the default would.
    pub fn from_settings(ttl_days: Option<&str>, budget_gb: Option<&str>) -> Self {
        let max_age = match ttl_days.and_then(|v| v.trim().parse::<u64>().ok()) {
            Some(0) => None,
            Some(days) => Some(Duration::from_secs(days * 86_400)),
            None => Some(DEFAULT_MAX_AGE),
        };
        let budget_bytes = budget_gb
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|gb| gb.is_finite() && *gb > 0.0)
            .map(gb_to_bytes);
        Self { max_age, budget_bytes, min_idle: DEFAULT_MIN_IDLE }
    }

    /// Whether either rule is set.
    pub fn is_bounded(&self) -> bool {
        self.max_age.is_some() || self.budget_bytes.is_some()
    }
}

/// Decimal GB, as disk sizes are quoted.
pub fn gb_to_bytes(gb: f64) -> u64 {
    (gb * 1e9) as u64
}

/// One dir [`evict`] removed (a dry run: would remove).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evicted {
    pub path: PathBuf,
    pub bytes: u64,
    pub last_used: u64,
    /// `true`: unused past [`Policy::max_age`]. `false`: over budget.
    pub by_age: bool,
}

/// What [`evict`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvictReport {
    pub removed: Vec<Evicted>,
    /// Dirs a rule chose that a running build holds.
    pub skipped_locked: Vec<PathBuf>,
    /// Bytes still listed afterwards, by the sizes on record.
    pub remaining_bytes: u64,
}

impl EvictReport {
    pub fn bytes_freed(&self) -> u64 {
        self.removed.iter().map(|e| e.bytes).sum()
    }
}

/// Apply `policy` to the dirs listed in `registry`, at time `now`, using
/// the sizes on record (measure first with [`measured_entries`] where
/// they must be current). `protect` names dirs never removed: the one a
/// build is using right now. See the module docs for the rules and the
/// two guards on every removal.
pub fn evict(registry: &Path, policy: &Policy, protect: &[&Path], now: u64, dry_run: bool) -> EvictReport {
    let mut report = EvictReport::default();
    let mut kept: Vec<Entry> = Vec::new();
    for entry in entries(registry) {
        let idle = now.saturating_sub(entry.last_used);
        let aged = policy.max_age.is_some_and(|max| idle > max.as_secs());
        if aged && !protect.contains(&entry.path.as_path()) {
            if !remove_listed(registry, &entry, true, dry_run, &mut report) {
                kept.push(entry);
            }
        } else {
            kept.push(entry);
        }
    }
    let size = |e: &Entry| e.bytes.unwrap_or(0);
    let mut total: u64 = kept.iter().map(size).sum();
    if let Some(budget) = policy.budget_bytes {
        // `kept` is still least-recently-used first.
        for entry in &kept {
            if total <= budget {
                break;
            }
            let idle = now.saturating_sub(entry.last_used);
            if idle < policy.min_idle.as_secs() || protect.contains(&entry.path.as_path()) {
                continue;
            }
            if remove_listed(registry, entry, false, dry_run, &mut report) {
                total -= size(entry);
            }
        }
    }
    report.remaining_bytes = total;
    report
}

/// Remove one listed dir and its entry. `false` when it stays: a build
/// holds it, or the removal failed. A path that is not a target dir any
/// more loses its entry and keeps its contents.
fn remove_listed(registry: &Path, entry: &Entry, by_age: bool, dry_run: bool, report: &mut EvictReport) -> bool {
    let entry_file = entry_path(registry, &entry.path);
    if !is_target_dir(&entry.path) {
        if !dry_run {
            let _ = fs::remove_file(entry_file);
        }
        return false;
    }
    let Some(locks) = CargoBuildLocks::try_acquire_all(&entry.path) else {
        report.skipped_locked.push(entry.path.clone());
        return false;
    };
    if !dry_run {
        if fs::remove_dir_all(&entry.path).is_err() {
            return false;
        }
        let _ = fs::remove_file(entry_file);
    }
    drop(locks);
    report.removed.push(Evicted {
        path: entry.path.clone(),
        bytes: entry.bytes.unwrap_or(0),
        last_used: entry.last_used,
        by_age,
    });
    true
}

/// Whether `dir` is a cargo target dir: it carries the `CACHEDIR.TAG`
/// cargo writes into every one, or holds a profile dir
/// ([`target_gc::profile_dirs`]). The check before removing a path that
/// came out of a file.
pub fn is_target_dir(dir: &Path) -> bool {
    dir.join("CACHEDIR.TAG").is_file() || !target_gc::profile_dirs(dir).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    const NOW: u64 = 1_000 * DAY;

    /// A target dir of `bytes` bytes under `root`, listed as last used
    /// `idle_days` ago.
    fn listed(registry: &Path, root: &Path, name: &str, bytes: usize, idle_days: u64) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(dir.join("debug/deps")).unwrap();
        fs::write(dir.join("debug/deps/libapp.rlib"), vec![0u8; bytes]).unwrap();
        touch(registry, &dir, "app", NOW - idle_days * DAY).unwrap();
        dir
    }

    fn policy(max_age_days: Option<u64>, budget: Option<u64>) -> Policy {
        Policy {
            max_age: max_age_days.map(|d| Duration::from_secs(d * DAY)),
            budget_bytes: budget,
            min_idle: Duration::from_secs(DAY),
        }
    }

    /// Regression (CrewForge): `target/isolated/robot-web` held 30 GB for
    /// a session nobody had built in for ten days, and nothing knew the
    /// dir existed. A listed dir unused past the age goes; one in use
    /// stays.
    #[test]
    fn regression_a_build_dir_nothing_returns_to_is_never_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join("registry");
        let abandoned = listed(&registry, tmp.path(), "isolated/robot-web/idealyst-web-ab29e66a", 100, 40);
        let current = listed(&registry, tmp.path(), "idealyst-web-718b7010", 100, 2);

        let dry = evict(&registry, &policy(Some(30), None), &[], NOW, true);
        assert_eq!(dry.removed.len(), 1);
        assert!(abandoned.is_dir(), "a dry run removes nothing");

        let report = evict(&registry, &policy(Some(30), None), &[], NOW, false);
        assert_eq!(report.removed.len(), 1);
        assert!(report.removed[0].by_age);
        assert_eq!(report.bytes_freed(), 100);
        assert!(!abandoned.exists());
        assert!(current.is_dir());
        let left: Vec<PathBuf> = entries(&registry).into_iter().map(|e| e.path).collect();
        assert_eq!(left, [current], "the removed dir's entry goes with it");
    }

    /// Over budget, the least recently used dirs go first and only until
    /// the total fits; a dir used within `min_idle` and a protected one
    /// are passed over.
    #[test]
    fn the_budget_evicts_least_recently_used_first() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join("registry");
        let oldest = listed(&registry, tmp.path(), "a", 400, 9);
        let building = listed(&registry, tmp.path(), "b", 400, 7);
        let middle = listed(&registry, tmp.path(), "c", 400, 5);
        let newer = listed(&registry, tmp.path(), "d", 400, 3);
        let today = listed(&registry, tmp.path(), "e", 400, 0);

        let report = evict(&registry, &policy(None, Some(1_200)), &[&building], NOW, false);
        let removed: Vec<&Path> = report.removed.iter().map(|e| e.path.as_path()).collect();
        assert_eq!(removed, [oldest.as_path(), middle.as_path()]);
        assert!(report.removed.iter().all(|e| !e.by_age));
        assert_eq!(report.remaining_bytes, 1_200);
        assert!(building.is_dir() && newer.is_dir() && today.is_dir());

        // Everything left over budget is too recent or protected: the
        // budget does not force it.
        let report = evict(&registry, &policy(None, Some(100)), &[&building], NOW, false);
        assert_eq!(report.removed.len(), 1, "only `d` is idle and unprotected");
        assert!(today.is_dir(), "a dir a build used today may be a live dev session's");
        assert!(building.is_dir());
    }

    /// A dir whose cargo build lock is held is a running build's.
    #[test]
    fn a_dir_a_build_holds_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join("registry");
        let dir = listed(&registry, tmp.path(), "busy", 100, 40);
        let lock = fs::File::create(dir.join("debug/.cargo-lock")).unwrap();
        lock.lock().unwrap();

        let report = evict(&registry, &policy(Some(30), None), &[], NOW, false);
        assert!(report.removed.is_empty());
        assert_eq!(report.skipped_locked, [dir.clone()]);
        assert!(dir.is_dir());
        assert_eq!(entries(&registry).len(), 1, "its entry stays for the next pass");

        drop(lock);
        assert_eq!(evict(&registry, &policy(Some(30), None), &[], NOW, false).removed.len(), 1);
    }

    /// The list is files in the home directory: a path in one that is not
    /// a cargo target dir is never deleted, whatever its age.
    #[test]
    fn a_listed_path_that_is_not_a_target_dir_is_not_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join("registry");
        let documents = tmp.path().join("documents");
        fs::create_dir_all(&documents).unwrap();
        fs::write(documents.join("thesis.txt"), "years of work").unwrap();
        touch(&registry, &documents, "app", NOW - 400 * DAY).unwrap();

        let report = evict(&registry, &policy(Some(30), Some(1)), &[], NOW, false);
        assert!(report.removed.is_empty());
        assert!(documents.join("thesis.txt").is_file());
        assert!(entries(&registry).is_empty(), "the bogus entry is dropped");
    }

    /// A rebuild moves `last_used` every time and re-measures only once
    /// the size on record is older than the interval.
    #[test]
    fn touch_updates_last_used_and_measures_on_an_interval() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join("registry");
        let dir = tmp.path().join("target");
        fs::create_dir_all(dir.join("debug")).unwrap();
        fs::write(dir.join("debug/a"), [0u8; 10]).unwrap();

        let first = touch(&registry, &dir, "app", NOW).unwrap();
        assert_eq!((first.bytes, first.measured_at), (Some(10), Some(NOW)));

        fs::write(dir.join("debug/b"), [0u8; 30]).unwrap();
        let soon = touch(&registry, &dir, "app+dev", NOW + 60).unwrap();
        assert_eq!(soon.last_used, NOW + 60);
        assert_eq!(soon.built, "app+dev");
        assert_eq!((soon.bytes, soon.measured_at), (Some(10), Some(NOW)), "measured within the interval");

        let later = touch(&registry, &dir, "app", NOW + MEASURE_INTERVAL.as_secs()).unwrap();
        assert_eq!(later.bytes, Some(40));
        assert_eq!(entries(&registry), [later]);
    }

    /// An entry whose dir was removed some other way is dropped on read.
    #[test]
    fn an_entry_for_a_missing_dir_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join("registry");
        let dir = listed(&registry, tmp.path(), "gone", 10, 1);
        fs::remove_dir_all(&dir).unwrap();
        assert!(entries(&registry).is_empty());
        assert!(!entry_path(&registry, &dir).exists());
    }

    /// The age rule is on at a month by default and `0` turns it off; the
    /// budget is off until set; a value that does not parse is unset.
    #[test]
    fn the_automatic_policy_reads_its_two_settings() {
        let default = Policy::from_settings(None, None);
        assert_eq!(default.max_age, Some(DEFAULT_MAX_AGE));
        assert_eq!(default.budget_bytes, None);
        assert_eq!(default.min_idle, DEFAULT_MIN_IDLE);

        let set = Policy::from_settings(Some("7"), Some("40"));
        assert_eq!(set.max_age, Some(Duration::from_secs(7 * DAY)));
        assert_eq!(set.budget_bytes, Some(40_000_000_000));
        assert_eq!(Policy::from_settings(None, Some("2.5")).budget_bytes, Some(2_500_000_000));

        let off = Policy::from_settings(Some("0"), Some("0"));
        assert!(!off.is_bounded());
        let typo = Policy::from_settings(Some("3O"), Some("forty"));
        assert_eq!(typo, default);
    }

    /// Without `enable`, a recorded build lists nothing.
    #[test]
    fn note_build_is_off_until_enabled() {
        assert!(REGISTRY.get().is_none(), "no test may enable the list for the process");
        note_build(Path::new("/nonexistent/target"), "app");
    }
}
