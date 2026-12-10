//! Build one wasm patch, from a saved source file to a module the page
//! can instantiate.
//!
//! Four steps, each a measured cost on a save:
//!
//! 1. **Replay.** Each re-emitted crate's exact rustc invocation,
//!    captured during the base build, re-run with `--emit=obj` and
//!    `-Crelocation-model=pic`. Those crates' codegen — not the graph's.
//! 2. **Link.** `wasm-ld --pie --experimental-pic` over those objects
//!    alone, with `--allow-undefined`, so every reference into a crate
//!    the patch did not recompile comes out as an import.
//! 3. **Resolve.** [`crate::hotpatch_prepare::prepare`] decides where
//!    each of those imports comes from and appends that plan to the
//!    module; the page's loader supplies them. Nothing is rewritten.
//! 4. **Pair.** [`crate::hotpatch_wasm::build_jump_table`] matches every
//!    function the patch takes the address of to the base's table slot
//!    for it.
//!
//! # Why the invocation is replayed rather than re-derived
//!
//! Cargo folds `RUSTFLAGS` into the `-Cmetadata` it gives each crate,
//! `-Cmetadata` seeds the symbol mangling hash, and the jump table pairs
//! symbols BY NAME. Running `cargo rustc` again with an extra flag would
//! therefore produce a patch whose every symbol hashes differently from
//! the base's, pairing with nothing and reporting no error. Replaying the
//! captured argv keeps `-Cmetadata` byte-identical; the one flag we add,
//! `-Crelocation-model=pic`, goes on the replayed command line where
//! cargo's fingerprint cannot see it.
//!
//! # Several crates, one patch
//!
//! A save in a library crate of the app's workspace re-emits that crate
//! AND every workspace crate depending on it (`dev_overlay::workspace`
//! says why: a dependent calls the library directly, and only a crate
//! the patch re-emits calls the new body). [`WasmPatchBuilder::build_crates`]
//! links all of their objects into ONE module rather than one patch per
//! crate applied in order, because a patch REPLACES the page's jump table
//! rather than adding to it: a second module carrying only the dependent
//! would pair the library's functions with nothing and send them back to
//! the base. One module, one table, every crate's slots in it. The same
//! reason makes the dev loop carry every crate patched since the base in
//! each later patch, even one the save did not touch.
//!
//! The replays are independent — each reads its dependencies' METADATA
//! from the base build, never from another replay, since a replay emits
//! objects only — so they run concurrently, and a save pays for the
//! slowest one rather than the sum. A crate that is in the patch only to
//! carry another's edit, and whose sources have not moved since its last
//! replay against this base, compiles to the same objects; those are
//! reused rather than replayed (see [`PatchCrate::source_key`]).
//!
//! # Why every failure here is a rebuild, not a warning
//!
//! A patch that half-applies is worse than no patch: the page keeps
//! running, dispatches through a table that points somewhere arbitrary,
//! and reports nothing. So each step returns an error naming what it
//! could not do, and the caller's answer is the rebuild-and-reload it
//! would have done anyway.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use build_runtime_server::hotpatch::replay;
/// What [`WasmPatchBuilder::build_crates_cancellable`] fails with when it
/// was cancelled rather than broken.
pub use build_runtime_server::hotpatch::replay::Cancelled;
/// Whether a compile-time variable a captured crate reads has moved since
/// its base was built; a resumed dev session refuses such a base.
pub use build_runtime_server::hotpatch::replay::moved_env_dep;

use crate::hotpatch_fndiff::{CrateFns, RedirectPlan};
use crate::hotpatch_patch::BaseIndex;
use crate::hotpatch_statics::Renames;
use crate::hotpatch_wasm::{base_slots, build_jump_table_keeping, WasmJumpTable};

/// One crate a patch re-emits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchCrate {
    /// rustc's `--crate-name`, which is what a capture is keyed by.
    pub crate_name: String,
    /// A digest of the sources this patch must reflect for the crate
    /// (`dev_overlay`'s `DescriptorSet::build_key`: every file's
    /// content). Objects from an earlier replay of the same crate under
    /// the same key, against the same base, are the objects a replay
    /// would write now, and are reused. `None` always replays.
    pub source_key: Option<String>,
    /// Whether the save edited this crate. A crate with no capture in
    /// this base was never compiled into the wasm program — a host-only
    /// crate the workspace's closure reaches through a feature the web
    /// build does not turn on (CrewForge's `crewforge-api-server`). One
    /// carried only as a dependent is skipped; an EDITED one fails the
    /// patch, and the rebuild decides whether the edit matters.
    pub edited: bool,
    /// Whether a patch of this base has ADDED items to the crate — this
    /// save, or an earlier one. Its replay is then verified against the
    /// base module before anything is linked (`hotpatch_additive`).
    pub additive: bool,
}

impl PatchCrate {
    pub fn new(crate_name: impl Into<String>, source_key: Option<String>) -> Self {
        Self { crate_name: crate_name.into(), source_key, edited: true, additive: false }
    }

    /// A crate re-emitted only to carry another's edit.
    pub fn carried(crate_name: impl Into<String>, source_key: Option<String>) -> Self {
        Self { crate_name: crate_name.into(), source_key, edited: false, additive: false }
    }

    /// This crate, with items a patch of this base added to it
    /// ([`Self::additive`]).
    pub fn with_additions(mut self, additive: bool) -> Self {
        self.additive = additive;
        self
    }
}

/// A wasm module with no sections: the patch of a save that changed
/// nothing the running program calls.
const EMPTY_MODULE: &[u8] = b"\0asm\x01\0\0\0";

/// A patch ready to be served and applied.
#[derive(Debug, Clone)]
pub struct BuiltPatch {
    /// Where the patch module was written.
    pub path: PathBuf,
    /// Base table index → patch element index, plus how far to grow the
    /// table.
    pub jump_table: WasmJumpTable,
    /// Per-step wall time in order, for the `[hotpatch]` timing line. A
    /// save that stops being subsecond should say which step grew.
    /// `seed-wait` is there only when the patch waited for a seed; a
    /// trimmed patch that could not be trusted leaves its `link`,
    /// `resolve` and `jump-table` ahead of the whole patch's, since that
    /// time was spent too.
    pub timings: Vec<(&'static str, Duration)>,
    /// Each crate the patch carries, in link order, with its replay's
    /// wall time — or `None` when its objects were reused.
    pub crates: Vec<(String, Option<Duration>)>,
    /// Crates of the plan left out because this base never compiled
    /// them (see [`PatchCrate::edited`]).
    pub skipped: Vec<String>,
}

impl BuiltPatch {
    pub fn total(&self) -> Duration {
        self.timings.iter().map(|(_, d)| *d).sum()
    }

    /// Each step's wall time, as event data.
    pub fn steps(&self) -> Vec<dev_events::Timing> {
        self.timings.iter().map(|(name, d)| dev_events::Timing::new(*name, *d)).collect()
    }

    /// Each carried crate's replay time (`None`: objects reused).
    pub fn crate_timings(&self) -> Vec<dev_events::CrateTiming> {
        self.crates
            .iter()
            .map(|(name, d)| dev_events::CrateTiming {
                name: name.clone(),
                ms: d.map(|d| d.as_millis() as u64),
            })
            .collect()
    }

    /// Bytes of the module the page fetches.
    pub fn bytes(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }

    /// The `[hotpatch]` line's timing summary. Several crates replay
    /// concurrently, so `cargo` is the slowest of them, and the per-crate
    /// list says which. Formatted by `dev_events::plain`, which renders
    /// the same summary from a `PatchBuilt` event — one formatter, so the
    /// two cannot drift.
    pub fn timing_line(&self) -> String {
        dev_events::plain::patch_timing_line(&self.steps(), &self.crate_timings(), &self.skipped)
    }
}

/// A patch's steps so far. Each is handed to `on_step` as it ends, so the
/// caller learns where a cancelled or failed patch spent its time, which
/// no [`BuiltPatch`] exists to say.
struct Steps<'a> {
    done: Vec<(&'static str, Duration)>,
    on_step: &'a dyn Fn(&'static str, Duration),
}

impl Steps<'_> {
    fn push(&mut self, name: &'static str, took: Duration) {
        (self.on_step)(name, took);
        self.done.push((name, took));
    }
}

/// Objects a replay wrote, and the source key they were compiled from.
type ObjectCache = std::collections::HashMap<String, (String, Vec<PathBuf>)>;

/// The background replays that warm the replay cache after a base build:
/// see [`WasmPatchBuilder::seed_all`].
///
/// A queue of crates replayed with no edit, a few at a time, at the
/// lowest CPU priority. A save comes first: [`Self::pause_for`] stops new
/// seeds, kills the running ones the save does not need (they go back on
/// the queue), and waits for the ones it does — killing those would only
/// make the save replay them cold. [`Self::resume`] starts them again
/// when the patch is built.
struct SeedQueue {
    shared: Arc<(Mutex<SeedState>, Condvar)>,
    workers: std::cell::RefCell<Vec<std::thread::JoinHandle<()>>>,
    captures_dir: PathBuf,
    reporter: dev_events::Reporter,
    jobs: usize,
    probe: Option<SourceProbe>,
}

/// A crate's current source key on disk, by rustc crate name — the same
/// key `PatchCrate::source_key` carries. See [`WasmPatchBuilder::with_source_probe`].
pub type SourceProbe = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// A finished seed: its crate, its replay, and — when its sources were
/// proven to be the base's — its functions' digests, the crate's baseline
/// ([`crate::hotpatch_fndiff`]).
type SeedDone = (PatchCrate, Result<(Vec<PathBuf>, Duration)>, Option<Arc<CrateFns>>);

#[derive(Default)]
struct SeedState {
    queue: std::collections::VecDeque<PatchCrate>,
    /// Each running seed and the flag that kills it.
    running: Vec<(PatchCrate, Arc<AtomicBool>)>,
    /// Finished seeds, not yet filed into the builder's object cache.
    done: Vec<SeedDone>,
    /// Every crate queued, seeded or replayed against this base: never
    /// queued again.
    known: std::collections::HashSet<String>,
    /// Crates whose running seed a save killed because the save EDITED
    /// them: the seed compiled sources that are gone, so it is not queued
    /// again (it could neither be a baseline nor be reused).
    stale: std::collections::HashSet<String>,
    paused: bool,
    stopped: bool,
    /// The current run of seeds, for the one line that reports it.
    run: Option<SeedRun>,
}

struct SeedRun {
    started: Instant,
    seeded: usize,
    slowest: Option<(String, Duration)>,
}

impl SeedQueue {
    fn new(captures_dir: &Path, reporter: dev_events::Reporter) -> Self {
        Self {
            shared: Default::default(),
            workers: Default::default(),
            captures_dir: captures_dir.to_path_buf(),
            reporter,
            jobs: seed_jobs(std::env::var("IDEALYST_HOTPATCH_SEED_JOBS").ok().as_deref(), available_cores()),
            probe: None,
        }
    }

    /// Queue `crates`, in order, skipping any already known.
    fn push(&self, crates: Vec<PatchCrate>) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        for krate in crates {
            if st.known.insert(krate.crate_name.clone()) {
                st.queue.push_back(krate);
            }
        }
        if st.queue.is_empty() {
            return;
        }
        st.run.get_or_insert_with(|| SeedRun { started: Instant::now(), seeded: 0, slowest: None });
        drop(st);
        let mut workers = self.workers.borrow_mut();
        while workers.len() < self.jobs {
            let shared = self.shared.clone();
            let captures = self.captures_dir.clone();
            let reporter = self.reporter.clone();
            let probe = self.probe.clone();
            workers.push(std::thread::spawn(move || seed_worker(&shared, &captures, &reporter, probe.as_ref())));
        }
        cv.notify_all();
    }

    /// Make way for a patch of `plan`: see the type docs. Returns with no
    /// seed running.
    fn pause_for(&self, plan: &[PatchCrate]) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.paused = true;
        let needed = |name: &str| plan.iter().any(|k| k.crate_name == name);
        // Waited for only when the save compiles the sources the seed is
        // compiling: a crate the save carries unchanged. One the save
        // EDITED is killed — its seed's sources are gone, so its objects
        // could not be reused nor its digests be a baseline, and waiting
        // for it only delayed the save (up to a whole replay of the crate).
        let same_sources =
            |seed: &PatchCrate| plan.iter().any(|k| k.crate_name == seed.crate_name && k.source_key == seed.source_key);
        let mut stale = Vec::new();
        for (krate, kill) in &st.running {
            if !same_sources(krate) {
                kill.store(true, Ordering::SeqCst);
                if needed(&krate.crate_name) {
                    stale.push(krate.crate_name.clone());
                }
            }
        }
        st.stale.extend(stale);
        // The save replays these itself, which warms them.
        st.queue.retain(|k| !needed(&k.crate_name));
        for k in plan {
            st.known.insert(k.crate_name.clone());
        }
        while !st.running.is_empty() {
            st = cv.wait(st).unwrap();
        }
    }

    fn resume(&self) {
        let (lock, cv) = &*self.shared;
        lock.lock().unwrap().paused = false;
        cv.notify_all();
    }

    /// File every finished seed's objects under its source key, so a patch
    /// that carries the crate unchanged reuses them, and its digests as the
    /// crate's baseline.
    fn file_into(&self, objects: &std::cell::RefCell<ObjectCache>, baselines: &std::cell::RefCell<Baselines>) {
        let done = std::mem::take(&mut self.shared.0.lock().unwrap().done);
        let mut cache = objects.borrow_mut();
        for (krate, result, fns) in done {
            match (result, krate.source_key) {
                (Ok((objs, _)), Some(key)) => {
                    if let Some(fns) = fns {
                        baselines.borrow_mut().insert(krate.crate_name.clone(), (key.clone(), fns));
                    }
                    cache.insert(krate.crate_name, (key, objs));
                }
                // Reported by the worker; a failed seed's dir is empty.
                _ => {
                    cache.remove(&krate.crate_name);
                }
            }
        }
    }

    /// Kill every seed and wait for the workers: the base is going away,
    /// and the next builder must not replay a crate a seed still is.
    fn stop(&self) {
        {
            let (lock, cv) = &*self.shared;
            let mut st = lock.lock().unwrap();
            st.stopped = true;
            for (_, kill) in &st.running {
                kill.store(true, Ordering::SeqCst);
            }
            cv.notify_all();
        }
        for w in self.workers.borrow_mut().drain(..) {
            let _ = w.join();
        }
    }
}

fn seed_worker(
    shared: &(Mutex<SeedState>, Condvar),
    captures: &Path,
    reporter: &dev_events::Reporter,
    probe: Option<&SourceProbe>,
) {
    let (lock, cv) = shared;
    let mut st = lock.lock().unwrap();
    loop {
        if st.stopped {
            return;
        }
        let next = if st.paused { None } else { st.queue.pop_front() };
        let Some(krate) = next else {
            st = cv.wait(st).unwrap();
            continue;
        };
        let kill = Arc::new(AtomicBool::new(false));
        st.running.push((krate.clone(), kill.clone()));
        drop(st);
        // A crate this base never compiled into the wasm program has nothing
        // to seed; said nowhere, as a patch that carries it says nothing
        // either.
        let mut baseline = None;
        // Only a crate compiled INTO the wasm program: a capture from a host
        // build (a proc-macro's dependency, a build script's — no
        // `--target wasm32`) emits host objects, which no patch links and no
        // digest reads. Seeding one only cost time (two of CrewForge's
        // workspace crates are host-only).
        let in_wasm = replay::find_capture(captures, &krate.crate_name)
            .is_ok_and(|c| c.args.windows(2).any(|w| w[0] == "--target" && w[1].starts_with("wasm32")));
        let result = if in_wasm {
            // A baseline only when the sources this replay compiled are
            // provably the base's: on disk, equal to the key the base was
            // scanned with, both before rustc read them and after it
            // finished. A save that landed meanwhile would otherwise make
            // the edited code the baseline, and the edit would look
            // unchanged — a patch that silently drops it.
            let on_disk = || probe.and_then(|p| p(&krate.crate_name));
            let before = on_disk();
            let result = replay_crate_at(captures, &krate.crate_name, &|| kill.load(Ordering::SeqCst), true);
            if let Ok((objs, _)) = &result {
                if krate.source_key.is_some() && before == krate.source_key && on_disk() == krate.source_key {
                    match CrateFns::of_objects(objs) {
                        Ok(fns) => baseline = Some(Arc::new(fns)),
                        // Not fatal: patches that carry the crate redirect
                        // every function, as they did before digests.
                        Err(e) => reporter.warn(
                            "hotpatch",
                            format!("no function digests for `{}` ({e:#}); its patches redirect everything", krate.crate_name),
                        ),
                    }
                }
            }
            Some(result)
        } else {
            None
        };
        st = lock.lock().unwrap();
        st.running.retain(|(k, _)| k.crate_name != krate.crate_name);
        match result {
            None => {}
            // Killed to make way for a save: seeded after it.
            Some(Err(e)) if e.is::<replay::Cancelled>() => {
                if !st.stopped && !st.stale.remove(&krate.crate_name) {
                    st.queue.push_front(krate);
                }
            }
            Some(result) => {
                match &result {
                    Ok((_, took)) => {
                        if let Some(run) = st.run.as_mut() {
                            run.seeded += 1;
                            if run.slowest.as_ref().is_none_or(|(_, d)| took > d) {
                                run.slowest = Some((krate.crate_name.clone(), *took));
                            }
                        }
                    }
                    // Not fatal: the first save that needs the crate
                    // replays it cold, and says why if it fails too.
                    Err(e) => reporter.warn(
                        "hotpatch",
                        format!("seeding the replay cache for `{}` failed: {e:#}", krate.crate_name),
                    ),
                }
                st.done.push((krate, result, baseline));
            }
        }
        if st.queue.is_empty() && st.running.is_empty() {
            if let Some(run) = st.run.take().filter(|r| r.seeded > 0) {
                let slowest = run
                    .slowest
                    .map(|(n, d)| format!(", slowest `{n}` {} ms", d.as_millis()))
                    .unwrap_or_default();
                // The session log is how anyone knows the next save is warm.
                reporter.log(
                    "hotpatch",
                    format!(
                        "replay cache seeded for {} crate(s) in {} ms{slowest}",
                        run.seeded,
                        run.started.elapsed().as_millis()
                    ),
                );
            }
        }
        cv.notify_all();
    }
}

/// How many seeds run at once: `IDEALYST_HOTPATCH_SEED_JOBS` when it is a
/// positive number, else a quarter of the cores (at least one, at most
/// four). Each replay is itself parallel (256 codegen units), so a few
/// fill the machine; more only add memory.
fn seed_jobs(env: Option<&str>, cores: usize) -> usize {
    env.and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or_else(|| (cores / 4).clamp(1, 4))
}

fn available_cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Everything that does not change between patches, resolved once so a
/// save only pays for the four steps.
///
/// The base index in particular is the expensive part — a pass over a
/// debug-profile wasm module with every function in its table — and it
/// is valid for the life of one base build.
pub struct WasmPatchBuilder {
    captures_dir: PathBuf,
    aliases: crate::hotpatch_aliases::AliasMap,
    /// The app crate, for [`Self::build`].
    crate_name: String,
    out_dir: PathBuf,
    wasm_ld: PathBuf,
    base: BaseIndex,
    /// The base's table by name, for pairing. Computed once, like
    /// `base`: both describe the base, which does not change between
    /// patches.
    base_slots: std::collections::BTreeMap<String, u32>,
    serial: std::cell::Cell<u64>,
    /// Per crate, the objects its last replay against THIS base wrote.
    /// Valid for the builder's life, which is one base's: a rebuild
    /// drops the builder and with it every entry.
    objects: std::cell::RefCell<ObjectCache>,
    seeds: SeedQueue,
    /// Per crate, the source key and function digests of a replay of its
    /// BASE sources (from a seed): what a patch's functions are compared
    /// against to decide which differ ([`crate::hotpatch_fndiff`]).
    baselines: std::cell::RefCell<Baselines>,
    /// Per crate, the source key and digests of its last analyzed
    /// objects, so a crate carried unchanged is not digested again.
    analyzed: std::cell::RefCell<Baselines>,
    /// Per crate, its items in the base, for verifying an additive patch
    /// ([`crate::hotpatch_additive::BaseItems`]): demangling the base's
    /// every function name is the expensive half of that check, and the
    /// base does not change between patches.
    base_items: std::cell::RefCell<std::collections::HashMap<String, Arc<crate::hotpatch_additive::BaseItems>>>,
    /// The base's function names as a hash set, for the same check: it
    /// asks of every function a patch defines, hundreds of thousands on
    /// CrewForge, whether the base has it.
    base_names: std::cell::OnceCell<std::collections::HashSet<String>>,
    /// Per crate, the source key of the sources this base was built from
    /// — what each crate was seeded with ([`Self::seed_all`]). A patch that
    /// replays a crate still at this key compiled the base's sources, so
    /// its digests can stand in for a baseline the seed never delivered.
    base_keys: std::cell::RefCell<std::collections::HashMap<String, String>>,
    /// Crates already named in a "this patch redirects every function"
    /// line, so a session says it once per crate per base.
    untrimmed_said: std::cell::RefCell<std::collections::HashSet<String>>,
    /// Per crate, the objects whose renumbered functions were paired with
    /// the base's ([`crate::hotpatch_additive`]).
    renamed: std::cell::RefCell<std::collections::HashMap<String, RenamedObjects>>,
    reporter: dev_events::Reporter,
}

/// One crate's replay with its pairs applied.
struct RenamedObjects {
    source_key: Option<String>,
    /// The files the replay wrote.
    replayed: Vec<PathBuf>,
    /// The files a patch links instead.
    renamed: Vec<PathBuf>,
    /// The names the pairs gave functions, each of which the base has.
    base_names: BTreeSet<String>,
}

type Baselines = std::collections::HashMap<String, (String, Arc<CrateFns>)>;

impl Drop for WasmPatchBuilder {
    /// Seeds still running when the base is replaced are killed and waited
    /// for before the next builder can seed or replay the same crate: both
    /// would run in one incremental session and one object dir.
    fn drop(&mut self) {
        self.seeds.stop();
    }
}

impl WasmPatchBuilder {
    /// `served_wasm` must be the module the BROWSER actually runs — in
    /// hybrid mode after wasm-bindgen and after the command-export
    /// neutralize pass, which both rewrite the module (a table index read
    /// before either one names a different function than the one the page
    /// will call); in own mode the prepared base `pkg/` holds as written.
    /// `symbol_aliases` is the file the base build wrote from the LINKED
    /// module (see [`crate::hotpatch_aliases`]). A base built without one
    /// still patches; it just cannot resolve a symbol the linker knew by
    /// a second name. `data_symbols` is its sibling, the base's static
    /// addresses (see [`crate::hotpatch_aliases::read_data_symbols_from_linked`]);
    /// without it every `GOT.mem` import is unresolved and a patch that
    /// touches a static falls back to a rebuild.
    pub fn new(
        served_wasm: &Path,
        symbol_aliases: Option<&Path>,
        data_symbols: Option<&Path>,
        captures_dir: impl Into<PathBuf>,
        crate_name: impl Into<String>,
        out_dir: impl Into<PathBuf>,
    ) -> Result<Self> {
        let base_wasm = std::fs::read(served_wasm)
            .with_context(|| format!("read the served base module {}", served_wasm.display()))?;
        let aliases = match symbol_aliases {
            Some(path) => crate::hotpatch_aliases::read(path)?,
            None => Default::default(),
        };
        let data = match data_symbols {
            Some(path) => crate::hotpatch_aliases::read_data_symbols(path)?,
            None => Default::default(),
        };
        let base = BaseIndex::of(&base_wasm, &aliases, &data).with_context(|| {
            format!("indexing the served base module {}", served_wasm.display())
        })?;
        let base_slots = base_slots(&base_wasm)?;
        let captures_dir = captures_dir.into();
        let reporter = dev_events::Reporter::default();
        Ok(Self {
            seeds: SeedQueue::new(&captures_dir, reporter.clone()),
            captures_dir,
            aliases,
            crate_name: crate_name.into(),
            out_dir: out_dir.into(),
            wasm_ld: locate_wasm_ld()?,
            base,
            base_slots,
            serial: std::cell::Cell::new(0),
            objects: Default::default(),
            baselines: Default::default(),
            analyzed: Default::default(),
            base_items: Default::default(),
            base_names: Default::default(),
            base_keys: Default::default(),
            untrimmed_said: Default::default(),
            renamed: Default::default(),
            reporter,
        })
    }

    /// Report through `reporter` instead of plain stderr.
    /// How to read a crate's current source key from disk (rustc crate
    /// name → `PatchCrate::source_key`). Without one no seed can prove it
    /// compiled the base's sources, so no crate gets a baseline and every
    /// patch redirects every function, as before digests existed.
    pub fn with_source_probe(mut self, probe: SourceProbe) -> Self {
        // Before any seed is queued, so every worker sees it.
        self.seeds.probe = Some(probe);
        self
    }

    pub fn reporting_to(mut self, reporter: dev_events::Reporter) -> Self {
        // Before any seed is queued, so no worker holds the old one.
        self.seeds.reporter = reporter.clone();
        self.reporter = reporter;
        self
    }

    /// Number this builder's patches after `serial`: the first one it
    /// writes is `patch-<serial + 1>.wasm`.
    ///
    /// For a dev session resuming the previous one's base, whose patches
    /// a page may still hold under their URLs: a builder counting from 1
    /// again would serve NEW code at a URL the browser has seen.
    pub fn numbered_after(self, serial: u64) -> Self {
        self.serial.set(serial);
        self
    }

    /// Every crate's replayed objects this builder would reuse, with the
    /// source key they were compiled from: `(crate, key, objects)`.
    ///
    /// For a dev session resuming this base: the objects stay on disk in
    /// each crate's replay dir until that crate is replayed again, and a
    /// resumed builder given them ([`Self::reusing_objects`]) skips the
    /// replay of every carried crate whose sources have not moved — where
    /// a fresh one replayed them all on its first patch (8 s for the 12
    /// crates a CrewForge session had patched).
    ///
    /// A seed still running is not waited for: its objects are filed by
    /// the next patch, or the next call.
    pub fn reusable_objects(&self) -> Vec<(String, String, Vec<PathBuf>)> {
        self.seeds.file_into(&self.objects, &self.baselines);
        let mut out: Vec<_> = self
            .objects
            .borrow()
            .iter()
            .map(|(name, (key, objs))| (name.clone(), key.clone(), objs.clone()))
            .collect();
        out.sort();
        out
    }

    /// Reuse objects an earlier builder over the SAME base replayed (see
    /// [`Self::reusable_objects`]). Each is reused only under its source
    /// key, and only while every one of its files is still there.
    pub fn reusing_objects(
        self,
        entries: impl IntoIterator<Item = (String, String, Vec<PathBuf>)>,
    ) -> Self {
        self.objects
            .borrow_mut()
            .extend(entries.into_iter().map(|(name, key, objs)| (name, (key, objs))));
        self
    }

    /// The number of the last patch this builder wrote (or was numbered
    /// after).
    pub fn serial(&self) -> u64 {
        self.serial.get()
    }

    /// How many functions the base left reachable through its table.
    /// Near-zero means `hotpatch_base` did not run, and every patch is
    /// about to fail on its first `env` import.
    pub fn base_table_size(&self) -> usize {
        self.base.ifunc.len()
    }

    /// How many of those names are a second spelling of another
    /// function. Zero on a base linked without `--emit-relocs`, which is
    /// the shape that refuses ordinary patches over `<usize as
    /// Display>::fmt`.
    pub fn alias_count(&self) -> usize {
        self.aliases.len()
    }

    /// Replay each of `crates` once, in the background, with no edit, in
    /// the order given.
    ///
    /// A replay has its own incremental directory (see
    /// [`replay::replay_args`]), which the base build never fills; so the
    /// first patch of a session compiled each crate it re-emits cold —
    /// 45.7 s of a 49.4 s first save on CrewForge when only the app crate
    /// was seeded, and 30.5–35.0 s for a library crate's first patch, whose
    /// ~30 dependents all replayed cold (32.6 s for the slowest). Seeding
    /// every patchable crate right after each base build, while the page
    /// loads, moves that off the first save. A seed's objects are the
    /// unedited crate's, filed under its `source_key`, so a patch that
    /// only CARRIES a crate (every dependent of an edited library) reuses
    /// them outright instead of replaying at all.
    ///
    /// Seeds run a few at a time ([`seed_jobs`]) at the lowest CPU
    /// priority ([`replay::run_rustc_emit_obj_background`]), and a save
    /// always comes first (see [`SeedQueue`]): nobody typing waits on one.
    /// A crate already queued, seeded or replayed against this base is not
    /// queued again.
    pub fn seed_all(&self, crates: Vec<PatchCrate>) {
        let mut keys = self.base_keys.borrow_mut();
        for k in &crates {
            if let Some(key) = &k.source_key {
                keys.entry(k.crate_name.clone()).or_insert_with(|| key.clone());
            }
        }
        drop(keys);
        self.seeds.push(crates);
    }

    /// Wait until no seed is queued or running, and file what they
    /// produced. For a caller that must know the baselines are in — a test,
    /// or a diagnostic — never on a save's path.
    pub fn wait_for_seeds(&self) {
        {
            let (lock, cv) = &*self.seeds.shared;
            let mut st = lock.lock().unwrap();
            while !(st.queue.is_empty() && st.running.is_empty()) {
                st = cv.wait(st).unwrap();
            }
        }
        self.seeds.file_into(&self.objects, &self.baselines);
    }

    /// Stop every running seed (it goes back on the queue) and start no
    /// more until [`Self::resume_seeds`]: a rebuild is about to rewrite
    /// the rlibs and objects they read. Left running, a seed competes
    /// with that rebuild's cargo for the whole build, and one reading an
    /// rlib cargo is rewriting fails (`E0463: can't find crate`), leaving
    /// the crate unseeded until the next base.
    pub fn pause_seeds(&self) {
        self.seeds.pause_for(&[]);
    }

    /// Undo [`Self::pause_seeds`]: the rebuild failed, so this base is
    /// still the one the page runs.
    pub fn resume_seeds(&self) {
        self.seeds.resume();
    }

    /// [`Self::seed_all`] of one crate.
    pub fn seed(&self, krate: PatchCrate) {
        self.seed_all(vec![krate]);
    }

    /// A patch of the app crate alone — [`Self::build_crates`] over the
    /// crate this builder was made for.
    pub fn build(&self) -> Result<BuiltPatch> {
        self.build_crates(&[PatchCrate::new(self.crate_name.clone(), None)])
    }

    /// A patch re-emitting every crate in `crates`, linked into one
    /// module. See the module docs for why one module, and why the
    /// replays run concurrently.
    pub fn build_crates(&self, crates: &[PatchCrate]) -> Result<BuiltPatch> {
        self.build_crates_cancellable(crates, &|| false)
    }

    /// [`Self::build_crates`], abandoned as soon as `cancel` returns true:
    /// the dev loop's answer to a newer save arriving mid-patch (the
    /// patch would describe sources that are already stale).
    ///
    /// A running replay is killed ([`replay::run_rustc_emit_obj_cancellable`]
    /// says why that is safe); between steps `cancel` is asked again, so
    /// a patch is never written once it is known to be stale. The error is
    /// [`replay::Cancelled`] (`err.is::<replay::Cancelled>()`). What a
    /// cancelled build leaves behind is consistent: a killed crate's cache
    /// entry is dropped with its object dir (the next replay empties the
    /// dir), a crate that finished is cached as usual, and no patch file
    /// is written.
    pub fn build_crates_cancellable(
        &self,
        crates: &[PatchCrate],
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<BuiltPatch> {
        self.build_crates_reporting(crates, cancel, &|_, _| {})
    }

    /// [`Self::build_crates_cancellable`], handing each step to `on_step`
    /// as it ends ([`BuiltPatch::timings`] names them). A patch that is
    /// cancelled or fails has reported every step it finished.
    pub fn build_crates_reporting(
        &self,
        crates: &[PatchCrate],
        cancel: &(dyn Fn() -> bool + Sync),
        on_step: &dyn Fn(&'static str, Duration),
    ) -> Result<BuiltPatch> {
        if crates.is_empty() {
            bail!("a patch of no crates");
        }
        let checkpoint = || -> Result<()> {
            if cancel() {
                return Err(replay::Cancelled.into());
            }
            Ok(())
        };
        let mut timings = Steps { done: Vec::new(), on_step };

        // Seeds make way: the ones this patch needs are waited for (their
        // wait is part of this save), the rest are killed and run again
        // once the patch is built, whatever becomes of it.
        let started = Instant::now();
        self.seeds.pause_for(crates);
        struct Resume<'a>(&'a SeedQueue);
        impl Drop for Resume<'_> {
            fn drop(&mut self) {
                self.0.resume();
            }
        }
        let _resume = Resume(&self.seeds);
        self.seeds.file_into(&self.objects, &self.baselines);
        // Its own step: a seed of a crate the save carries can take as
        // long as a replay, and inside `cargo` it read as a slow compile.
        let waited = started.elapsed();
        if waited >= Duration::from_millis(1) {
            timings.push("seed-wait", waited);
        }
        let started = Instant::now();
        let (in_build, skipped) = in_this_build(&self.captures_dir, crates)?;
        checkpoint()?;
        let replayed = collect_objects(&self.captures_dir, &self.objects, &in_build, cancel)?;
        let mut carried = Vec::with_capacity(in_build.len());
        let mut per_crate = Vec::with_capacity(in_build.len());
        for (krate, (objs, took)) in in_build.iter().zip(replayed) {
            let objs = self.with_renames_applied(krate, objs, took.is_none());
            carried.push((krate.crate_name.clone(), took));
            per_crate.push((krate, objs));
        }
        timings.push("cargo", started.elapsed());
        checkpoint()?;

        // Which functions differ from the base, when every crate of the
        // patch has a baseline to tell (see `hotpatch_fndiff`).
        let started = Instant::now();
        let mut plan = self.redirect_plan(&per_crate);
        timings.push("diff", started.elapsed());
        checkpoint()?;

        // A crate a patch added items to must still compile its existing
        // items to the base's symbols, or to ones that pair with them, and
        // declare no new state. After the plan, whose digests already list
        // every function the patch defines; a pairing renames functions in
        // the crate's objects, so the plan is made again over the new ones.
        if in_build.iter().any(|k| k.additive) {
            let started = Instant::now();
            let renames = self.verify_additive(&per_crate, plan.as_ref())?;
            if !renames.is_empty() {
                for (i, pairs) in renames {
                    let (krate, objs) = &mut per_crate[i];
                    *objs = self.rename_objects(krate, objs, &pairs)?;
                }
                plan = self.redirect_plan(&per_crate);
            }
            timings.push("verify-additive", started.elapsed());
            checkpoint()?;
        }
        let objects: Vec<PathBuf> = per_crate.iter().flat_map(|(_, objs)| objs.iter().cloned()).collect();
        let paired: BTreeSet<String> = per_crate
            .iter()
            .filter_map(|(k, _)| self.renamed.borrow().get(&k.crate_name).map(|r| r.base_names.clone()))
            .flatten()
            .collect();

        let serial = self.serial.get() + 1;
        self.serial.set(serial);
        std::fs::create_dir_all(&self.out_dir)
            .with_context(|| format!("create {}", self.out_dir.display()))?;

        // Every function that differs is new to the base: the save only
        // ADDED code, and nothing the running program calls changed. There
        // is nothing to link or redirect; the page acks an empty table as
        // applied without fetching the module, which is written anyway (an
        // empty one) so the URL the event names exists.
        if plan.as_ref().is_some_and(|t| t.plan.redirect.iter().all(|f| !self.has_base_slot(f))) {
            let path = self.out_dir.join(format!("patch-{serial}.wasm"));
            std::fs::write(&path, EMPTY_MODULE).with_context(|| format!("write the patch {}", path.display()))?;
            return Ok(BuiltPatch {
                path,
                jump_table: WasmJumpTable { map: Default::default(), ifunc_count: 0 },
                timings: timings.done,
                crates: carried,
                skipped,
            });
        }

        // A changed function some path of the page reaches only through
        // plain calls from outside the patch (the app root, when the boot
        // path does not call it through `dev_hot`) would keep running its
        // base body there, with the patch reported as applied. Rebuild.
        if let Some((changed, top)) = plan.as_ref().and_then(|t| t.plan.escapes.first()) {
            let readable = |s: &str| {
                rustc_demangle::try_demangle(s).map(|d| format!("{d:#}")).unwrap_or_else(|_| s.to_string())
            };
            bail!(
                "`{}` changed, and it runs on a path from `{}`, which nothing re-runs through the hot \
                 patch table (not a `#[component]`, not the app root's hot entry): a patch would leave \
                 the page running its old body there",
                readable(changed),
                readable(top),
            );
        }

        // The trimmed patch first; the whole one whenever the trimmed one
        // cannot be shown to redirect everything it must. Either way the
        // plan's hot entries are exported and slotted.
        let entries: Vec<String> = match &plan {
            Some(t) => t.entries.clone(),
            // Untrimmed: every function the patch takes the address of is
            // redirected, and the root (whose address it does not take)
            // has to be too, or this patch's table, which replaces the
            // page's, drops the root an earlier patch redirected.
            None => {
                let app = self.crate_name.replace('-', "_");
                let has_app = per_crate.iter().any(|(k, _)| k.crate_name.replace('-', "_") == app);
                self.root_symbol().filter(|_| has_app).into_iter().collect()
            }
        };
        let trimmed = match &plan {
            Some(plan) => match self.assemble(&objects, serial, Some(plan), &entries, &paired, &checkpoint, &mut timings) {
                Ok(Some(done)) => Some(done),
                Ok(None) => None,
                Err(e) if e.is::<replay::Cancelled>() => return Err(e),
                Err(e) => {
                    self.reporter.warn(
                        "hotpatch",
                        format!("the trimmed patch failed ({e:#}); linking every function instead"),
                    );
                    None
                }
            },
            None => None,
        };
        let (resolved, jump_table) = match trimmed {
            Some(done) => done,
            None => self
                .assemble(&objects, serial, None, &entries, &paired, &checkpoint, &mut timings)?
                .expect("an untrimmed patch always pairs or fails"),
        };

        // Then serve it without them. The `name` section is more than half
        // of a real patch (33 of 60 MB on CrewForge) and nothing at run
        // time reads it: pairing is done, and the page loads by table
        // index and import order. What it costs is function names in a stack trace through
        // the patch, so the named module is kept on disk beside the build
        // (`last-patch.named.wasm`), and `IDEALYST_HOTPATCH_KEEP_NAMES=1`
        // serves it instead when a trace has to be read in the browser.
        let started = Instant::now();
        let path = self.out_dir.join(format!("patch-{serial}.wasm"));
        let keep_names = std::env::var_os("IDEALYST_HOTPATCH_KEEP_NAMES").is_some();
        let served = if keep_names {
            resolved.clone()
        } else {
            crate::hotpatch_patch::strip_debug_sections(&resolved)?
        };
        std::fs::write(&path, &served)
            .with_context(|| format!("write the patch {}", path.display()))?;
        if let Some(debug_dir) = self.captures_dir.parent() {
            let _ = std::fs::write(debug_dir.join("last-patch.named.wasm"), &resolved);
        }
        // Only the newest patch is ever fetched again; the one before it
        // is kept in case a page is still fetching it. Every older one is
        // tens of megabytes of staging dir for nothing (228 MB after four
        // CrewForge saves).
        if serial > 2 {
            for old in 1..serial - 1 {
                let _ = std::fs::remove_file(self.out_dir.join(format!("patch-{old}.wasm")));
            }
        }
        timings.push("strip+write", started.elapsed());

        Ok(BuiltPatch {
            path,
            jump_table,
            timings: timings.done,
            crates: carried,
            skipped,
        })
    }

    /// Whether the base's table has a slot for `name`, under that name or
    /// the one its alias map gives it.
    fn has_base_slot(&self, name: &str) -> bool {
        self.base_slots.contains_key(name) || self.aliases.get(name).is_some_and(|c| self.base_slots.contains_key(c))
    }

    /// [`crate::hotpatch_additive`]'s checks over every crate of the patch
    /// a patch of this base added items to. An `Err` refuses the patch,
    /// and the dev loop rebuilds. The rest is each crate's pairs, by its
    /// index in `per_crate`: functions to rename before the patch is
    /// planned and linked.
    ///
    /// The functions the patch defines come from `plan`'s digests when
    /// there is one (they cover every object), and from the objects'
    /// symbol tables otherwise.
    fn verify_additive(
        &self,
        per_crate: &[(&PatchCrate, Vec<PathBuf>)],
        plan: Option<&Trim>,
    ) -> Result<Vec<(usize, Renames)>> {
        let read;
        let defined: Vec<&str> = match plan {
            Some(trim) => trim.crates.iter().flat_map(|c| c.fns.keys().map(String::as_str)).collect(),
            None => {
                let all: Vec<&PathBuf> = per_crate.iter().flat_map(|(_, objs)| objs.iter()).collect();
                read = crate::hotpatch_additive::defined_functions(&all)
                    .context("reading the patch's functions to verify an additive edit")?;
                read.iter().map(String::as_str).collect()
            }
        };
        let mut renames = Vec::new();
        for (i, (krate, objs)) in per_crate.iter().enumerate().filter(|(_, (k, _))| k.additive) {
            let refuse = |why: String| {
                anyhow::anyhow!("the items added to `{}` cannot be patched in: {why}; rebuilding", krate.crate_name)
            };
            let base = self
                .base_items
                .borrow_mut()
                .entry(krate.crate_name.clone())
                .or_insert_with(|| {
                    Arc::new(crate::hotpatch_additive::BaseItems::of(&krate.crate_name, self.base_slots.keys()))
                })
                .clone();
            let names = self.base_names.get_or_init(|| self.base_slots.keys().cloned().collect());
            let in_base = |name: &str| names.contains(name);
            let pairs = crate::hotpatch_additive::verify(&krate.crate_name, &base, &in_base, &self.aliases, defined.iter().copied())
                .map_err(|r| refuse(r.to_string()))?;
            if !pairs.is_empty() {
                renames.push((i, pairs));
            }
            // Only an object defining a data symbol the running program has
            // nothing under can declare new state; the plan's digests name
            // every object's symbols, so the rest are never parsed.
            let suspects: Vec<PathBuf> = match plan {
                Some(trim) => trim.crates[i]
                    .objects
                    .iter()
                    .filter(|o| {
                        o.defines.iter().any(|d| {
                            !self.base.statics.has_name(d) && {
                                let key = build_runtime_server::hotpatch::statics::static_key(d);
                                key != *d && !self.base.statics.has_key(&key)
                            }
                        })
                    })
                    .map(|o| o.path.clone())
                    .collect(),
                None => objs.clone(),
            };
            let state = crate::hotpatch_statics::new_state_statics(&suspects, &self.base.statics)?;
            if !state.is_empty() {
                return Err(refuse(crate::hotpatch_additive::Refusal::NewState { statics: state }.to_string()));
            }
        }
        Ok(renames)
    }

    /// `krate`'s objects with this replay's pairs applied, the original
    /// files untouched: the object cache reuses those, and a later patch
    /// may pair them differently.
    fn rename_objects(&self, krate: &PatchCrate, objs: &[PathBuf], pairs: &Renames) -> Result<Vec<PathBuf>> {
        let dir = self.out_dir.join("renamed").join(&krate.crate_name);
        let _ = std::fs::remove_dir_all(&dir);
        let renamed = crate::hotpatch_statics::rename_functions(objs, pairs, &dir)
            .context("renaming the patch's renumbered functions to the base's names")?;
        self.reporter.log(
            "hotpatch",
            format!("`{}`: {} renumbered function(s) paired with the base by path", krate.crate_name, pairs.len()),
        );
        self.renamed.borrow_mut().insert(
            krate.crate_name.clone(),
            RenamedObjects {
                source_key: krate.source_key.clone(),
                replayed: objs.to_vec(),
                renamed: renamed.clone(),
                base_names: pairs.values().cloned().collect(),
            },
        );
        Ok(renamed)
    }

    /// `objs`, or their renamed copies when this crate's objects are the
    /// very files an earlier patch renamed: its digests are then reused
    /// instead of being taken twice per save. A replay wrote new files, so
    /// its pairs are found afresh, and whatever this crate was paired with
    /// no longer applies.
    fn with_renames_applied(&self, krate: &PatchCrate, objs: Vec<PathBuf>, reused: bool) -> Vec<PathBuf> {
        let mut renamed = self.renamed.borrow_mut();
        match renamed.get(&krate.crate_name) {
            Some(r)
                if reused
                    && krate.source_key.is_some()
                    && r.source_key == krate.source_key
                    && r.replayed == objs
                    && r.renamed.iter().all(|o| o.is_file()) =>
            {
                r.renamed.clone()
            }
            _ => {
                renamed.remove(&krate.crate_name);
                objs
            }
        }
    }

    /// The plan for a patch of these crates and their objects: `None`
    /// (redirect everything) unless every crate has a baseline and every
    /// object could be digested.
    fn redirect_plan(&self, per_crate: &[(&PatchCrate, Vec<PathBuf>)]) -> Option<Trim> {
        for (krate, objs) in per_crate {
            if !self.baselines.borrow().contains_key(&krate.crate_name) && !self.heal_baseline(krate, objs) {
                if self.untrimmed_said.borrow_mut().insert(krate.crate_name.clone()) {
                    self.reporter.log(
                        "hotpatch",
                        format!(
                            "no baseline for `{}` against this base (edited before its background seed \
                             ran), so its patches redirect every function until the next rebuild",
                            krate.crate_name
                        ),
                    );
                }
                return None;
            }
        }
        let baselines = self.baselines.borrow();
        let mut nows: Vec<Arc<CrateFns>> = Vec::with_capacity(per_crate.len());
        for (krate, objs) in per_crate {
            let (base_key, baseline) = baselines.get(&krate.crate_name)?;
            // Facts digested earlier are reused only for the very files the
            // patch links: a crate replayed since (an edit, then its revert)
            // has the same source key but new object files — the replay
            // empties its object dir — and the trimmed link names files.
            let same_files = |f: &CrateFns| digested_from(f, objs);
            let now = match &krate.source_key {
                // Its base sources, in the seed's own objects: the baseline.
                Some(key) if key == base_key && same_files(baseline) => baseline.clone(),
                Some(key) => {
                    let cached = self
                        .analyzed
                        .borrow()
                        .get(&krate.crate_name)
                        .filter(|(k, f)| k == key && same_files(f))
                        .map(|(_, f)| f.clone());
                    match cached {
                        Some(f) => f,
                        None => {
                            let f = Arc::new(self.digest(&krate.crate_name, objs)?);
                            self.analyzed.borrow_mut().insert(krate.crate_name.clone(), (key.clone(), f.clone()));
                            f
                        }
                    }
                }
                None => Arc::new(self.digest(&krate.crate_name, objs)?),
            };
            nows.push(now);
        }
        let pairs: Vec<(&CrateFns, Option<&CrateFns>)> = per_crate
            .iter()
            .zip(&nows)
            .map(|((krate, _), now)| (now.as_ref(), baselines.get(&krate.crate_name).map(|(_, b)| b.as_ref())))
            .collect();
        // The app root is a hot entry when the base boots through
        // `glue::__hot_root`: the page then calls it through `dev_hot`,
        // like a component's hot impl.
        let root = self.root_symbol();
        // `scene_app` is the runtime-server / native seam (what a sidecar
        // calls); the web boot never calls it, so a path that tops out there
        // does not run on the page and is no escape.
        let scene = self.app_fn(per_crate, &nows, "scene_app");
        // Escapes are looked for from functions the patched crates' own
        // source defines (`my_app::…`, `<my_app::T as Trait>::…`, a framework
        // generic over one of their closures). A framework generic over
        // framework types (`runtime_world::typed::<String>`) instantiated
        // here can digest differently from its baseline without any edit
        // (anonymous literals renumber); it is not code the save changed.
        let own: Vec<String> = per_crate.iter().map(|(k, _)| format!("{}::", k.crate_name.replace('-', "_"))).collect();
        let is_own = |f: &str| {
            rustc_demangle::try_demangle(f)
                .map(|d| {
                    let d = format!("{d:#}");
                    own.iter().any(|c| d.contains(c.as_str()))
                })
                .unwrap_or(true)
        };
        // A path counts as an escape only when it tops out at a plain
        // function (`my_app::app`, a boot fn), not at a method the framework
        // dispatches to (`<T as Trait>::…`, `<T>::…`): see `plan_with`.
        let plain_fn = |f: &str| {
            rustc_demangle::try_demangle(f).map(|d| !format!("{d:#}").starts_with('<')).unwrap_or(false)
        };
        let mut plan = crate::hotpatch_fndiff::plan_with(
            &pairs,
            &|f| root.as_deref() == Some(f) || scene.as_deref() == Some(f),
            &is_own,
            &plain_fn,
        )?;
        drop(pairs);
        // Nothing in the patch takes the root's address, so the link gives
        // it no table slot of its own: export it, and the page installs it
        // in one (`Plan::entries`).
        let mut entries = Vec::new();
        if let Some(root) = root {
            if plan.redirect.contains(&root) && !plan.slotted.contains(&root) && self.has_base_slot(&root) {
                plan.roots.insert(root.clone());
                entries.push(root);
            }
        }
        Some(Trim { plan, crates: nows, entries })
    }

    /// The app root's symbol, when the base boots it through
    /// `glue::__hot_root` (what `idealyst::entry!` emits): that function's
    /// instantiation in the base is named after the root
    /// (`__hot_root::<my_app::app>`, re-exports resolved), and the root's
    /// own symbol is the base function of that path. The patch defines it
    /// under the same name. An app booted another way has no hot root: a
    /// change only it reaches escapes, and the patch rebuilds.
    fn root_symbol(&self) -> Option<String> {
        let demangled = |k: &str| rustc_demangle::try_demangle(k).ok().map(|d| format!("{d:#}"));
        let path = self.base_slots.keys().filter(|k| k.contains("__hot_root")).find_map(|k| {
            let d = demangled(k)?;
            let (_, args) = d.split_once("__hot_root::<")?;
            Some(args.strip_suffix('>')?.to_string())
        })?;
        self.base_slots.keys().find(|k| demangled(k).as_deref() == Some(path.as_str())).cloned()
    }

    /// The app crate's function named `name`, wherever in the crate it is
    /// defined (a re-export moves its path), by mangled symbol.
    fn app_fn(&self, per_crate: &[(&PatchCrate, Vec<PathBuf>)], nows: &[Arc<CrateFns>], name: &str) -> Option<String> {
        // `crate_name` is the package's name, which may have hyphens; the
        // crate (and every symbol path in it) has underscores.
        let krate = self.crate_name.replace('-', "_");
        let (prefix, suffix) = (format!("{krate}::"), format!("::{name}"));
        let (_, now) = per_crate.iter().zip(nows).find(|((k, _), _)| k.crate_name.replace('-', "_") == krate)?;
        now.fns
            .keys()
            .find(|k| {
                rustc_demangle::try_demangle(k).is_ok_and(|d| {
                    let d = format!("{d:#}");
                    d.starts_with(&prefix) && d.ends_with(&suffix) && !d.contains('<') && !d.contains('{')
                })
            })
            .cloned()
    }

    /// Give `krate` a baseline from this patch's own replay of it, when
    /// that replay compiled exactly the base's sources: its source key is
    /// the one the base was seeded with, and the sources on disk still say
    /// so (the probe the seeds check). That is what a seed would have
    /// produced. The case it rescues: a save that needs a crate whose seed
    /// was still queued takes the seed off the queue (`SeedQueue::pause_for`),
    /// and a crate a patch only CARRIES — a dependent of the edited one —
    /// would otherwise have no baseline until the next rebuild, leaving
    /// every patch of the base untrimmed.
    fn heal_baseline(&self, krate: &PatchCrate, objs: &[PathBuf]) -> bool {
        let Some(key) = &krate.source_key else { return false };
        if self.base_keys.borrow().get(&krate.crate_name) != Some(key) {
            return false;
        }
        if let Some(probe) = &self.seeds.probe {
            if probe(&krate.crate_name).as_ref() != Some(key) {
                return false;
            }
        }
        let Some(fns) = self.digest(&krate.crate_name, objs) else { return false };
        self.baselines.borrow_mut().insert(krate.crate_name.clone(), (key.clone(), Arc::new(fns)));
        true
    }

    fn digest(&self, crate_name: &str, objs: &[PathBuf]) -> Option<CrateFns> {
        CrateFns::of_objects(objs)
            .map_err(|e| {
                self.reporter.warn(
                    "hotpatch",
                    format!("no function digests for `{crate_name}` ({e:#}); this patch redirects everything"),
                )
            })
            .ok()
    }

    /// Link, resolve and pair one patch. With a plan, only the objects the
    /// plan needs are linked ([`crate::hotpatch_fndiff::keep_objects`]) and
    /// only its redirect set is paired —
    /// and `Ok(None)` when that result cannot be trusted: a function the
    /// plan must redirect, and whose address the patch's objects take, has
    /// a slot in the base but none in the patch (its address-taker was not
    /// kept), or nothing pairs at all. Without a
    /// plan, everything, as before digests. Each step goes to `steps` as
    /// it ends, an untrusted result's included.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        &self,
        objects: &[PathBuf],
        serial: u64,
        plan: Option<&Trim>,
        entries: &[String],
        paired: &BTreeSet<String>,
        checkpoint: &dyn Fn() -> Result<()>,
        steps: &mut Steps<'_>,
    ) -> Result<Option<(Vec<u8>, WasmJumpTable)>> {
        let linked = self.out_dir.join(format!("patch-{serial}.linked.wasm"));
        let started = Instant::now();
        // A trimmed patch links only the objects its plan needs.
        let kept;
        let objects = match plan {
            Some(plan) => {
                kept = crate::hotpatch_fndiff::keep_objects(&plan.plan, &plan.crates.iter().map(|c| c.as_ref()).collect::<Vec<_>>());
                &kept[..]
            }
            None => objects,
        };
        // The statics the base already has: the patch's references go to
        // the base's storage, never to copies of its own.
        let bound_dir = self.out_dir.join(format!("patch-{serial}.bound"));
        let _ = std::fs::remove_dir_all(&bound_dir);
        let objects = &crate::hotpatch_statics::bind(objects, &self.base.statics, &bound_dir)
            .context("binding the patch's statics to the running module's")?[..];
        self.link(objects, &linked, entries)?;
        let _ = std::fs::remove_dir_all(&bound_dir);
        steps.push("link", started.elapsed());
        if let Err(e) = checkpoint() {
            let _ = std::fs::remove_file(&linked);
            return Err(e);
        }

        let started = Instant::now();
        let raw = std::fs::read(&linked)
            .with_context(|| format!("read the linked patch {}", linked.display()))?;
        // The pre-resolve module is only useful when a patch misbehaves,
        // and it is larger than the one we serve. Keeping every one of
        // them fills a dev session's staging dir.
        let _ = std::fs::remove_file(&linked);
        // Read, not rewritten: the page supplies each import as the plan
        // appended here says (see `hotpatch_prepare`).
        // Each hot entry by its base slot: the page puts the export in a
        // fresh slot and redirects that one to it.
        let slotted_entries: Vec<(u32, String)> = entries
            .iter()
            .filter_map(|name| {
                let slot = self.base_slots.get(name).or_else(|| self.aliases.get(name).and_then(|c| self.base_slots.get(c)))?;
                Some((*slot, name.clone()))
            })
            .collect();
        let resolved = crate::hotpatch_prepare::prepare_with_entries(&raw, &self.base, slotted_entries.clone())?.wasm;
        self.check_paired_signatures(&resolved, paired)?;
        steps.push("resolve", started.elapsed());
        checkpoint()?;

        // Pair while the names are still there: the jump table matches
        // functions BY NAME, from the `name` section.
        let started = Instant::now();
        let (mut jump_table, patch_slots) =
            build_jump_table_keeping(&self.base_slots, &resolved, &self.aliases, plan.map(|p| &p.plan.redirect))
                .context("pairing the patch's functions to the base's table slots")?;
        // A hot entry has no patch slot until the page makes one: marked so
        // the table is not empty (a page skips an empty one unloaded) and
        // so the page knows which values to take from the plan.
        for (slot, _) in &slotted_entries {
            jump_table.map.insert(*slot as u64, crate::hotpatch_prepare::ENTRY_SLOT);
        }
        steps.push("jump-table", started.elapsed());
        if let Some(plan) = plan {
            let has_base_slot = |name: &String| self.has_base_slot(name);
            let missing: Vec<&String> =
                plan.plan.slotted.iter().filter(|r| has_base_slot(r) && !patch_slots.contains_key(*r)).collect();
            if !missing.is_empty() || jump_table.is_empty() {
                self.reporter.log(
                    "hotpatch",
                    format!(
                        "the trimmed patch would leave {} function(s) unredirected (first: {}); \
                         linking every function instead",
                        missing.len(),
                        missing.first().map(|s| s.as_str()).unwrap_or("none paired"),
                    ),
                );
                return Ok(None);
            }
            return Ok(Some((resolved, jump_table)));
        }
        if jump_table.is_empty() {
            bail!(
                "the patch redirects nothing: not one of the functions it takes the address of \
                 matched a slot in the base's table. Usually the base was built without \
                 `runtime-core/hot-reload`, so `#[component]` never split any body and there is \
                 nothing pointing a `fn` pointer at one."
            );
        }
        Ok(Some((resolved, jump_table)))
    }

    /// A pair of two names promises nothing about the signature, as one
    /// shared name would. A pair the base's slot disagrees with is refused:
    /// the same save cannot have changed an existing item's signature, so
    /// the two are not one function.
    fn check_paired_signatures(&self, patch: &[u8], paired: &BTreeSet<String>) -> Result<()> {
        if paired.is_empty() {
            return Ok(());
        }
        for (name, sig) in crate::hotpatch_prepare::defined_signatures(patch, paired)? {
            let have = self.base_slots.get(&name).and_then(|slot| self.base.slot_sigs.get(slot));
            if have.is_some_and(|have| *have != sig) {
                bail!(
                    "the function paired with `{name}` has the signature ({sig}), the base's ({}): \
                     they are not one function; rebuilding",
                    have.map(String::as_str).unwrap_or_default()
                );
            }
        }
        Ok(())
    }

    /// Link the patch's objects — and ONLY those — into a PIC side
    /// module.
    ///
    /// Everything the objects reference but do not define is left
    /// undefined on purpose: `--allow-undefined` turns each into an
    /// import, which is exactly the set `hotpatch_prepare` then plans
    /// against the running module. Linking the rlibs instead
    /// would produce a self-contained module that duplicates the whole
    /// program in the page's memory.
    ///
    fn link(&self, objects: &[PathBuf], out: &Path, exports: &[String]) -> Result<()> {
        link_patch_exporting(&self.wasm_ld, objects, out, exports)
    }
}

/// [`WasmPatchBuilder::link`]'s link, with the linker named.
///
/// The objects go in a response file, not on the command line: an
/// untrimmed patch of a crate thirty others depend on is ~9,000 object
/// paths, past macOS's ARG_MAX (`Argument list too long`, os error 7 —
/// CrewForge's `crewforge-core`).
pub fn link_patch(wasm_ld: &Path, objects: &[PathBuf], out: &Path) -> Result<()> {
    link_patch_exporting(wasm_ld, objects, out, &[])
}

/// [`link_patch`], exporting `exports` by symbol name (a hot entry's,
/// which `Plan::entries` names).
pub fn link_patch_exporting(wasm_ld: &Path, objects: &[PathBuf], out: &Path, exports: &[String]) -> Result<()> {
    let mut cmd = Command::new(wasm_ld);
    cmd.args(PATCH_LINK_ARGS);
    for name in exports {
        cmd.arg(format!("--export={name}"));
    }
    cmd.arg("-o").arg(out);
    let rsp = out.with_extension("objects.rsp");
    std::fs::write(&rsp, response_file(objects))
        .with_context(|| format!("write the patch link's response file {}", rsp.display()))?;
    cmd.arg(format!("@{}", rsp.display()));

    let output = cmd.output().with_context(|| format!("exec {} — the patch link", wasm_ld.display()));
    let _ = std::fs::remove_file(&rsp);
    let output = output?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "linking the patch failed ({}).\n{}\n\
             An undefined symbol here usually means the edit calls something rustc never \
             codegened into the base — a rebuild picks it up.",
            output.status,
            stderr.trim(),
        );
    }
    Ok(())
}

/// A response file naming `objects`, one per line, as lld reads one
/// (`@file`): each path double-quoted, with `\` and `"` escaped, so a
/// space in a path is not a separator.
fn response_file(objects: &[PathBuf]) -> String {
    let mut out = String::new();
    for o in objects {
        out.push('"');
        for c in o.display().to_string().chars() {
            if matches!(c, '"' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push_str("\"\n");
    }
    out
}

/// Whether `facts` were digested from exactly `objects` — the files a
/// patch is about to link. See `WasmPatchBuilder::redirect_plan`.
fn digested_from(facts: &CrateFns, objects: &[PathBuf]) -> bool {
    let mut had: Vec<&Path> = facts.objects.iter().map(|o| o.path.as_path()).collect();
    let mut now: Vec<&Path> = objects.iter().map(PathBuf::as_path).collect();
    had.sort();
    now.sort();
    had == now
}

/// A patch's redirect plan, with the facts of each crate it was made
/// from (which objects the trimmed link keeps comes from those).
struct Trim {
    plan: RedirectPlan,
    crates: Vec<Arc<CrateFns>>,
    /// Hot entries the patch exports for the page to slot (the app root).
    entries: Vec<String>,
}

/// The patch link's flags, in one place so the roundtrip test links
/// with exactly what ships.
pub const PATCH_LINK_ARGS: &[&str] = &[
    // The patch is a library, not a program.
    "--no-entry",
    // Resolve against the page, not against ourselves.
    "--allow-undefined",
    "--import-memory",
    "--import-table",
    // `apply_patch` grows the table before instantiating; a
    // fixed-size import would make that throw.
    "--growable-table",
    // Position-independent, which is what makes `__memory_base`
    // and `__table_base` the offsets everything is written
    // relative to.
    "--pie",
    "--experimental-pic",
    // The jump table pairs symbols by name against a base linked
    // `--no-demangle`. Demangling one side pairs nothing.
    "--no-demangle",
    // Without this the linker strips every function in the
    // patch: nothing is exported and nothing is an entry point,
    // so from its point of view the whole module is dead. The
    // functions we want are precisely the ones only the jump
    // table will ever reach.
    "--no-gc-sections",
    // No DWARF in the linked patch. The served copy strips it
    // anyway (`hotpatch_patch::strip_debug_sections`), so
    // linking it only costs time. Measured on CrewForge:
    // link 0.73 -> 0.34 s, linked file 92 -> 63 MB (less for
    // resolve to read). The `name` section is not debug info
    // and survives, which is what the jump table pairs on. The
    // BASE link is untouched.
    "--strip-debug",
];

/// Each crate's objects, in `crates`' order: reused where the cache
/// holds a replay of the same sources, replayed — all at once —
/// otherwise. The `Duration` is the replay's, `None` for a reuse.
fn collect_objects(
    captures_dir: &Path,
    objects: &std::cell::RefCell<ObjectCache>,
    crates: &[PatchCrate],
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<(Vec<PathBuf>, Option<Duration>)>> {
    let mut out: Vec<Option<(Vec<PathBuf>, Option<Duration>)>> = vec![None; crates.len()];
    let mut to_replay = Vec::new();
    {
        let cache = objects.borrow();
        for (i, krate) in crates.iter().enumerate() {
            let cached = krate.source_key.as_ref().and_then(|key| {
                cache
                    .get(&krate.crate_name)
                    .filter(|(k, objs)| k == key && objs.iter().all(|o| o.is_file()))
            });
            match cached {
                Some((_, objs)) => out[i] = Some((objs.clone(), None)),
                None => to_replay.push(i),
            }
        }
    }

    // Concurrently: no replay reads another's output (each reads its
    // dependencies' metadata from the base build), each writes into a
    // private per-crate object dir, and each crate has its own
    // session under the shared incremental dir.
    let results: Vec<(usize, Result<(Vec<PathBuf>, Duration)>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = to_replay
            .iter()
            .map(|&i| {
                let name = crates[i].crate_name.clone();
                let captures = captures_dir.to_path_buf();
                (i, scope.spawn(move || replay_crate(&captures, &name, cancel)))
            })
            .collect();
        handles
            .into_iter()
            .map(|(i, h)| {
                let r = h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("the replay thread panicked")));
                (i, r)
            })
            .collect()
    });

    let mut cache = objects.borrow_mut();
    let mut first_error = None;
    for (i, result) in results {
        let krate = &crates[i];
        match result {
            Ok((objs, took)) => {
                match &krate.source_key {
                    Some(key) => {
                        cache.insert(krate.crate_name.clone(), (key.clone(), objs.clone()));
                    }
                    None => {
                        cache.remove(&krate.crate_name);
                    }
                }
                out[i] = Some((objs, Some(took)));
            }
            Err(e) => {
                // A failed (or killed) replay emptied that crate's object
                // dir, so whatever the cache said about it is gone too.
                cache.remove(&krate.crate_name);
                // A cancellation outranks a failure: when a newer save
                // killed the replays, one that failed on the way down is
                // not what the caller should report.
                if e.is::<replay::Cancelled>() {
                    first_error = Some(e);
                } else if !first_error.as_ref().is_some_and(|f| f.is::<replay::Cancelled>()) {
                    first_error.get_or_insert(e);
                }
            }
        }
    }
    if let Some(e) = first_error {
        return Err(e);
    }
    Ok(out.into_iter().map(|o| o.expect("every crate reused or replayed")).collect())
}

/// Split a plan's crates into those this base compiled (a capture
/// exists) and those it did not; see [`PatchCrate::edited`].
fn in_this_build(captures_dir: &Path, crates: &[PatchCrate]) -> Result<(Vec<PatchCrate>, Vec<String>)> {
    let mut in_build = Vec::with_capacity(crates.len());
    let mut skipped = Vec::new();
    for krate in crates {
        if replay::find_capture(captures_dir, &krate.crate_name).is_ok() {
            in_build.push(krate.clone());
        } else if krate.edited {
            bail!(
                "no capture for `{}` in this base build: the crate is not compiled into the \
                 wasm program, so there is nothing to patch",
                krate.crate_name
            );
        } else {
            skipped.push(krate.crate_name.clone());
        }
    }
    Ok((in_build, skipped))
}

/// Replay one crate's captured invocation as a PIC object compile.
fn replay_crate(
    captures_dir: &Path,
    crate_name: &str,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<(Vec<PathBuf>, Duration)> {
    replay_crate_at(captures_dir, crate_name, cancel, false)
}

/// [`replay_crate`], at background priority when `background` (a seed).
fn replay_crate_at(
    captures_dir: &Path,
    crate_name: &str,
    cancel: &(dyn Fn() -> bool + Sync),
    background: bool,
) -> Result<(Vec<PathBuf>, Duration)> {
    let started = Instant::now();
    let captured = replay::find_capture(captures_dir, crate_name)?;
    // See the module docs: this rides the replayed command line so
    // cargo's `-Cmetadata` — and therefore the symbol hashes the jump
    // table pairs on — stay exactly as the base's.
    let extra = ["-Crelocation-model=pic".to_string()];
    let run = if background {
        replay::run_rustc_emit_obj_background
    } else {
        replay::run_rustc_emit_obj_cancellable
    };
    let objects = match run(&captured, &extra, cancel) {
        Ok(objects) => objects,
        // Not wrapped: the caller tests for it by type.
        Err(e) if e.is::<replay::Cancelled>() => return Err(e),
        Err(e) => return Err(e.context(format!("recompiling `{crate_name}` as a PIC object"))),
    };
    if objects.is_empty() {
        bail!("rustc produced no object files for `{crate_name}` — nothing to link a patch from");
    }
    Ok((objects, started.elapsed()))
}

/// Find the `wasm-ld` that ships with the active toolchain.
///
/// The bundled one, not one on `PATH`: it is the same LLD rustc links
/// with, so it understands the object files rustc just wrote. A system
/// `wasm-ld` from a different LLVM can be a major version apart and
/// reject the relocation records in them.
fn locate_wasm_ld() -> Result<PathBuf> {
    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .context("exec `rustc --print sysroot` to find the bundled wasm-ld")?;
    if !sysroot.status.success() {
        bail!("`rustc --print sysroot` exited with {}", sysroot.status);
    }
    let sysroot = PathBuf::from(String::from_utf8_lossy(&sysroot.stdout).trim().to_string());

    let host = Command::new("rustc")
        .arg("-vV")
        .output()
        .context("exec `rustc -vV` to find the host triple")?;
    let host = String::from_utf8_lossy(&host.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        .context("`rustc -vV` printed no host triple")?;

    let candidate = sysroot
        .join("lib/rustlib")
        .join(&host)
        .join("bin/gcc-ld/wasm-ld");
    if candidate.is_file() {
        return Ok(candidate);
    }
    // Some toolchain layouts put it one level up.
    let flat = sysroot.join("lib/rustlib").join(&host).join("bin/wasm-ld");
    if flat.is_file() {
        return Ok(flat);
    }
    bail!(
        "no bundled wasm-ld under {} — hot patching needs the linker that ships with the \
         active toolchain, because it is the one that wrote the object files",
        sysroot.join("lib/rustlib").join(&host).display()
    )
}

/// The env a wasm base build needs so its rustc invocations are
/// captured for replay.
///
/// Deliberately NOT `build_runtime_server::hotpatch::fat_build_env`,
/// which is the native pipeline's: that one adds
/// `-Csave-temps=true -Clink-dead-code`, and `-Clink-dead-code` panics
/// wasm-bindgen 0.2.128 in its descriptor interpreter. `save-temps` is
/// also pointless here, since the replay emits its own objects rather
/// than reusing the base link's.
pub fn capture_env(idealyst_bin: &Path, captures_dir: &Path) -> Vec<(String, String)> {
    vec![
        ("RUSTC_WRAPPER".into(), idealyst_bin.display().to_string()),
        (
            "IDEALYST_RUSTC_CAPTURE_DIR".into(),
            captures_dir.display().to_string(),
        ),
        ("IDEALYST_RUSTC_WRAPPER_ACTIVE".into(), "1".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The native pipeline's env is not reusable here, and the reason is
    /// not cosmetic: `-Clink-dead-code` panics wasm-bindgen 0.2.128 at
    /// descriptor.rs:324. A base build that inherited it would fail
    /// outright, so this stays a separate function rather than a call
    /// into the native one.
    #[test]
    fn regression_the_wasm_capture_env_carries_no_link_dead_code() {
        let env = capture_env(Path::new("/usr/local/bin/idealyst"), Path::new("/tmp/caps"));
        assert!(
            !env.iter().any(|(_, v)| v.contains("link-dead-code")),
            "{env:?}"
        );
        assert!(
            !env.iter().any(|(k, _)| k == "RUSTFLAGS"),
            "the wasm base build sets its flags through CARGO_ENCODED_RUSTFLAGS; \
             a plain RUSTFLAGS here would be ignored and mislead whoever reads it: {env:?}"
        );
    }

    /// Cargo runs every crate's rustc through the wrapper, and the
    /// wrapper needs both the discriminator that puts the CLI into
    /// capture mode and somewhere to write.
    #[test]
    fn the_capture_env_points_the_wrapper_at_a_directory() {
        let env = capture_env(Path::new("/bin/idealyst"), Path::new("/tmp/caps"));
        let get = |k: &str| {
            env.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("RUSTC_WRAPPER"), "/bin/idealyst");
        assert_eq!(get("IDEALYST_RUSTC_CAPTURE_DIR"), "/tmp/caps");
        assert_eq!(get("IDEALYST_RUSTC_WRAPPER_ACTIVE"), "1");
    }

    /// The timing line is what a person reads when a save stops feeling
    /// subsecond, so it has to attribute the time rather than total it.
    #[test]
    fn the_timing_line_names_every_step() {
        let patch = BuiltPatch {
            path: PathBuf::from("/tmp/patch-1.wasm"),
            jump_table: WasmJumpTable::default(),
            timings: vec![
                ("cargo", Duration::from_millis(410)),
                ("link", Duration::from_millis(38)),
                ("resolve", Duration::from_millis(91)),
                ("jump-table", Duration::from_millis(12)),
            ],
            crates: vec![("app".into(), Some(Duration::from_millis(410)))],
            skipped: Vec::new(),
        };
        let line = patch.timing_line();
        for step in ["cargo", "link", "resolve", "jump-table"] {
            assert!(line.contains(step), "{line}");
        }
        assert!(line.contains("total 551ms"), "{line}");
        assert!(!line.contains('['), "one crate needs no per-crate breakdown: {line}");
    }

    /// With several crates replaying at once, `cargo` is the slowest of
    /// them; the line has to say which, and which were reused.
    #[test]
    fn the_timing_line_names_each_crate_of_a_multi_crate_patch() {
        let patch = BuiltPatch {
            path: PathBuf::from("/tmp/patch-1.wasm"),
            jump_table: WasmJumpTable::default(),
            timings: vec![("cargo", Duration::from_millis(900))],
            crates: vec![
                ("ui_shared".into(), Some(Duration::from_millis(900))),
                ("app".into(), None),
            ],
            skipped: vec!["api_server".into()],
        };
        let line = patch.timing_line();
        assert!(line.contains("[ui_shared 900ms, app reused]"), "{line}");
        assert!(line.contains("(not in the wasm build: api_server)"), "{line}");
    }

    // --- object collection, against a stand-in rustc ------------------

    /// A captures dir whose "rustc" is a shell script: it writes one
    /// `<crate>.o` into whatever `--out-dir` the replay passes, appends
    /// the crate's name to `calls.log` (so a test can count replays), and
    /// fails for any crate whose name starts with `broken`.
    struct FakeCaptures {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        log: PathBuf,
        /// `start <crate>` / `end <crate>` per replay, in order.
        trace: PathBuf,
    }

    impl FakeCaptures {
        fn new(crates: &[&str]) -> Self {
            Self::with_delay(crates, "0")
        }

        fn with_delay(crates: &[&str], delay: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().to_path_buf();
            let log = root.join("calls.log");
            let trace = root.join("trace.log");
            let rustc = root.join("fake-rustc.sh");
            std::fs::write(
                &rustc,
                format!(
                    "#!/bin/sh\n\
                     out=''; name=''; prev=''\n\
                     for a in \"$@\"; do\n\
                       [ \"$prev\" = --out-dir ] && out=\"$a\"\n\
                       [ \"$prev\" = --crate-name ] && name=\"$a\"\n\
                       prev=\"$a\"\n\
                     done\n\
                     echo \"start $name\" >> {trace}\n\
                     /bin/sleep {delay}\n\
                     echo \"$name\" >> {log}\n\
                     case \"$name\" in broken*) exit 3;; esac\n\
                     printf '\\000asm\\001\\000\\000\\000' > \"$out/$name.o\"\n\
                     echo \"end $name\" >> {trace}\n",
                    log = log.display(),
                    trace = trace.display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
            let dir = root.join("captures");
            std::fs::create_dir_all(&dir).unwrap();
            for name in crates {
                // By hand: this crate has no JSON dependency, and the
                // shape is `replay::CapturedInvocation`'s four fields.
                let json = format!(
                    r#"{{"rustc":"{rustc}","args":["--crate-name","{name}","--target","wasm32-unknown-unknown","--out-dir","{deps}"],"cwd":"{cwd}","env":[]}}"#,
                    rustc = rustc.display(),
                    deps = root.join("deps").display(),
                    cwd = root.display(),
                );
                std::fs::write(dir.join(format!("{name}.lib.json")), json).unwrap();
            }
            Self { _tmp: tmp, dir, log, trace }
        }

        fn calls(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_to_string(&self.log)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect();
            v.sort();
            v
        }
    }

    fn names(objs: &[(Vec<PathBuf>, Option<Duration>)]) -> Vec<Vec<String>> {
        objs.iter()
            .map(|(o, _)| o.iter().map(|p| p.file_name().unwrap().to_string_lossy().into()).collect())
            .collect()
    }

    /// Every crate of a multi-crate patch contributes its own objects, in
    /// the order asked for (dependencies first), however the concurrent
    /// replays happened to finish.
    #[test]
    fn a_multi_crate_patch_collects_every_crates_objects_in_order() {
        let caps = FakeCaptures::new(&["lab_shared", "app"]);
        let cache = Default::default();
        let crates = [PatchCrate::new("lab_shared", None), PatchCrate::new("app", None)];
        let got = collect_objects(&caps.dir, &cache, &crates, &|| false).unwrap();
        assert_eq!(names(&got), vec![vec!["lab_shared.o"], vec!["app.o"]]);
        assert!(got.iter().all(|(_, took)| took.is_some()), "both were replayed");
        assert_eq!(caps.calls(), vec!["app", "lab_shared"]);
    }

    /// A crate carried only for a dependency's sake, with the same
    /// sources as its last replay against this base, is not replayed
    /// again; a moved key, or none, replays it.
    #[test]
    fn a_carried_crate_with_unmoved_sources_reuses_its_objects() {
        let caps = FakeCaptures::new(&["lab_shared", "app"]);
        let cache = Default::default();
        let key = |k: &str| Some(k.to_string());

        collect_objects(&caps.dir, &cache, &[PatchCrate::new("lab_shared", key("s1")), PatchCrate::new("app", key("a1"))], &|| false).unwrap();
        assert_eq!(caps.calls().len(), 2);

        // The next save edits lab-shared again: app's sources did not move.
        let got = collect_objects(&caps.dir, &cache, &[PatchCrate::new("lab_shared", key("s2")), PatchCrate::new("app", key("a1"))], &|| false).unwrap();
        assert_eq!(caps.calls(), vec!["app", "lab_shared", "lab_shared"], "app was reused");
        assert!(got[1].1.is_none(), "the reuse reports no replay time");
        assert_eq!(names(&got)[1], vec!["app.o"]);

        // app moved (an overlay edit advanced its key): replayed.
        collect_objects(&caps.dir, &cache, &[PatchCrate::new("app", key("a2"))], &|| false).unwrap();
        assert_eq!(caps.calls().iter().filter(|c| *c == "app").count(), 2);

        // No key: never trusted.
        collect_objects(&caps.dir, &cache, &[PatchCrate::new("app", None)], &|| false).unwrap();
        collect_objects(&caps.dir, &cache, &[PatchCrate::new("app", None)], &|| false).unwrap();
        assert_eq!(caps.calls().iter().filter(|c| *c == "app").count(), 4);
    }

    /// A queue running `jobs` seeds at once, over `caps`.
    fn queue(caps: &FakeCaptures, jobs: usize) -> SeedQueue {
        let mut q = SeedQueue::new(&caps.dir, dev_events::Reporter::new());
        q.jobs = jobs;
        q
    }

    /// Wait until no seed is queued or running.
    fn wait_idle(q: &SeedQueue) {
        let (lock, cv) = &*q.shared;
        let mut st = lock.lock().unwrap();
        while !(st.queue.is_empty() && st.running.is_empty()) {
            st = cv.wait(st).unwrap();
        }
    }

    fn trace(caps: &FakeCaptures) -> Vec<String> {
        std::fs::read_to_string(&caps.trace).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// Regression (CrewForge): only the app crate was seeded, so a
    /// library crate's first patch replayed its ~30 dependents cold
    /// (30.5–35.0 s, then 3.6 s once warm). Every crate seeded is filed
    /// under its source key, and a patch carrying them unchanged replays
    /// only the edited one; a crate this base never compiled is skipped.
    #[test]
    fn regression_seeding_every_crate_leaves_a_library_patch_one_replay() {
        let caps = FakeCaptures::new(&["lib", "screen_a", "screen_b", "app"]);
        let cache = Default::default();
        let q = queue(&caps, 2);
        let key = |k: &str| Some(k.to_string());
        // A crate built only for the host (a proc-macro's dependency): its
        // capture has no `--target wasm32`, so it is not in the program.
        let host = std::fs::read_to_string(caps.dir.join("lib.lib.json"))
            .unwrap()
            .replace("\"lib\"", "\"macro_dep\"")
            .replace("\"--target\",\"wasm32-unknown-unknown\",", "");
        std::fs::write(caps.dir.join("macro_dep.lib.json"), host).unwrap();
        q.push(vec![
            PatchCrate::carried("app", key("a")),
            PatchCrate::carried("screen_a", key("sa")),
            PatchCrate::carried("screen_b", key("sb")),
            PatchCrate::carried("lib", key("l")),
            PatchCrate::carried("host_only", key("h")),
            PatchCrate::carried("macro_dep", key("m")),
        ]);
        wait_idle(&q);
        q.file_into(&cache, &Default::default());
        assert_eq!(
            caps.calls(),
            vec!["app", "lib", "screen_a", "screen_b"],
            "host_only has no capture, and macro_dep is a host build"
        );

        // The library's first patch: only it replays.
        let plan = [
            PatchCrate::new("lib", key("l2")),
            PatchCrate::carried("screen_a", key("sa")),
            PatchCrate::carried("screen_b", key("sb")),
            PatchCrate::carried("app", key("a")),
        ];
        q.pause_for(&plan);
        let got = collect_objects(&caps.dir, &cache, &plan, &|| false).unwrap();
        q.resume();
        assert!(got[1..].iter().all(|(_, took)| took.is_none()), "every dependent came from its seed");
        assert_eq!(caps.calls().iter().filter(|c| *c == "lib").count(), 2);
        assert_eq!(caps.calls().len(), 5);
        q.stop();
    }

    /// A save comes first. A running seed of a crate the save needs is
    /// waited for, never killed (that would only make the save replay it
    /// cold); one it does not need is killed, so the save has the cores,
    /// and seeded again after it. Two replays of one crate never overlap:
    /// they would share an incremental session and an object dir.
    #[test]
    fn a_save_waits_for_the_seeds_it_needs_and_kills_the_rest() {
        let caps = FakeCaptures::with_delay(&["app", "other"], "0.6");
        let cache = Default::default();
        let q = queue(&caps, 2);
        q.push(vec![PatchCrate::carried("app", Some("a".into())), PatchCrate::carried("other", Some("o".into()))]);
        // Both running.
        let deadline = Instant::now() + Duration::from_secs(10);
        while trace(&caps).iter().filter(|l| l.starts_with("start")).count() < 2 {
            assert!(Instant::now() < deadline, "the seeds never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        let plan = [PatchCrate::carried("app", Some("a".into()))];
        q.pause_for(&plan);
        let t = trace(&caps);
        assert!(t.contains(&"end app".to_string()), "the needed seed finished: {t:?}");
        assert!(!t.contains(&"end other".to_string()), "the other seed was killed: {t:?}");
        q.file_into(&cache, &Default::default());
        let got = collect_objects(&caps.dir, &cache, &plan, &|| false).unwrap();
        assert!(got[0].1.is_none(), "the save reused the seed's objects");
        assert!(!trace(&caps).iter().skip(t.len()).any(|l| l.starts_with("start")), "nothing ran during the save");

        q.resume();
        wait_idle(&q);
        let t = trace(&caps);
        assert_eq!(t.last().map(String::as_str), Some("end other"), "the killed seed ran again: {t:?}");
        // `other` started, was killed by the save (no `end`), and ran
        // again only after it; `app` ran once.
        let mut sorted = t.clone();
        sorted.sort();
        assert_eq!(sorted, vec!["end app", "end other", "start app", "start other", "start other"], "{t:?}");
        assert_eq!(&t[2..], ["end app", "start other", "end other"], "{t:?}");
        q.stop();
    }

    /// A save that EDITED a crate whose seed is running kills that seed
    /// rather than waiting for it: the seed compiled the sources the save
    /// just replaced, so it could be neither a baseline nor reused. Waiting
    /// cost CrewForge's app-kit saves up to 18 s; nor is it queued again.
    #[test]
    fn a_save_kills_the_running_seed_of_a_crate_it_edited() {
        let caps = FakeCaptures::with_delay(&["app"], "2");
        let q = queue(&caps, 1);
        q.push(vec![PatchCrate::carried("app", Some("base".into()))]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while trace(&caps).is_empty() {
            assert!(Instant::now() < deadline, "the seed never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Killed, not waited for: it never reached its end. (Not timed: the
        // stand-in rustc is a shell script whose `sleep` keeps the pipes open
        // past the kill — see `stopping_kills_running_seeds_and_drops_the_queue`.)
        q.pause_for(&[PatchCrate::new("app", Some("edited".into()))]);
        assert!(caps.calls().is_empty(), "the save waited for a stale seed to finish");
        q.resume();
        std::thread::sleep(Duration::from_millis(300));
        wait_idle(&q);
        assert_eq!(trace(&caps), vec!["start app"], "the stale seed ran to its end or again");
        q.stop();
    }

    /// A rebuild pauses every seed (`WasmPatchBuilder::pause_seeds`): the
    /// running ones are killed and requeued, none starts while it builds,
    /// and a failed rebuild resumes them where they were. Left running,
    /// they competed with the rebuild's cargo and read rlibs it was
    /// rewriting (`E0463`), costing those crates their baseline.
    #[test]
    fn a_rebuild_pauses_every_seed_and_a_failed_one_resumes_them() {
        let caps = FakeCaptures::with_delay(&["a", "b", "c"], "0.6");
        let q = queue(&caps, 2);
        q.push(vec![PatchCrate::carried("a", None), PatchCrate::carried("b", None), PatchCrate::carried("c", None)]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while trace(&caps).iter().filter(|l| l.starts_with("start")).count() < 2 {
            assert!(Instant::now() < deadline, "the seeds never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        q.pause_for(&[]);
        let paused = trace(&caps);
        assert!(!paused.iter().any(|l| l.starts_with("end")), "a seed ran on through the rebuild: {paused:?}");
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(trace(&caps), paused, "a seed started while paused");

        q.resume();
        wait_idle(&q);
        let mut ended: Vec<String> = trace(&caps).into_iter().filter(|l| l.starts_with("end")).collect();
        ended.sort();
        assert_eq!(ended, vec!["end a", "end b", "end c"], "every seed ran once resumed");
        q.stop();
    }

    /// The base going away stops every seed, and nothing runs after.
    #[test]
    fn stopping_kills_running_seeds_and_drops_the_queue() {
        let caps = FakeCaptures::with_delay(&["a", "b", "c"], "2");
        let q = queue(&caps, 1);
        q.push(vec![PatchCrate::carried("a", None), PatchCrate::carried("b", None), PatchCrate::carried("c", None)]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while trace(&caps).is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        q.stop();
        // Killed rather than waited for: it never wrote its object. (Not
        // timed: the stand-in rustc is a shell script whose `sleep` keeps
        // the pipes open past the kill; rustc --emit=obj has no children.)
        assert!(caps.calls().is_empty(), "the running seed ran to the end");
        assert_eq!(trace(&caps), vec!["start a"]);
    }

    /// A seed's digests become a crate's baseline only when its sources on
    /// disk were the base's — the key the seed was queued with — both
    /// before the replay and after it. A save landing in between would
    /// otherwise make the EDITED code the baseline, and the edit would
    /// compare as unchanged: a patch that silently drops it.
    #[test]
    fn a_seed_is_a_baseline_only_when_the_disk_held_the_base_sources_throughout() {
        let caps = FakeCaptures::new(&["steady", "edited_before", "edited_during", "unprobed"]);
        let calls = Arc::new(Mutex::new(std::collections::HashMap::<String, u32>::new()));
        let seen = calls.clone();
        let probe: SourceProbe = Arc::new(move |name: &str| {
            let mut c = seen.lock().unwrap();
            let n = c.entry(name.to_string()).or_insert(0);
            *n += 1;
            match (name, *n) {
                ("steady", _) => Some("base".into()),
                ("edited_before", _) => Some("edited".into()),
                ("edited_during", 1) => Some("base".into()),
                ("edited_during", _) => Some("edited".into()),
                _ => None,
            }
        });
        let mut q = queue(&caps, 1);
        q.probe = Some(probe);
        q.push(
            ["steady", "edited_before", "edited_during", "unprobed"]
                .iter()
                .map(|n| PatchCrate::carried(*n, Some("base".into())))
                .collect(),
        );
        wait_idle(&q);
        let objects = Default::default();
        let baselines: std::cell::RefCell<Baselines> = Default::default();
        q.file_into(&objects, &baselines);
        let mut have: Vec<String> = baselines.borrow().keys().cloned().collect();
        have.sort();
        assert_eq!(have, vec!["steady"]);
        assert_eq!(objects.borrow().len(), 4, "every seed's objects are still reused by key");
        q.stop();
    }

    /// Regression (welcome, live): edit A, edit B, back to A. The third
    /// patch reused A's digests, whose object paths B's replay had emptied
    /// out of the crate's dir (incremental replays name objects anew), and
    /// the trimmed link named missing files. Cached facts count only for
    /// the very files being linked.
    #[test]
    fn regression_cached_digests_count_only_for_the_files_being_linked() {
        let facts = |paths: &[&str]| CrateFns {
            objects: paths
                .iter()
                .map(|p| crate::hotpatch_fndiff::ObjectFacts { path: p.into(), ..Default::default() })
                .collect(),
            ..CrateFns::default()
        };
        let objs = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert!(digested_from(&facts(&["b.o", "a.o"]), &objs(&["a.o", "b.o"])));
        assert!(!digested_from(&facts(&["app.1abc.o", "app.2def.o"]), &objs(&["app.9xyz.o", "app.2def.o"])));
        assert!(!digested_from(&facts(&["a.o"]), &objs(&["a.o", "b.o"])));
    }

    #[test]
    fn seed_jobs_default_to_a_quarter_of_the_cores() {
        assert_eq!(seed_jobs(None, 8), 2);
        assert_eq!(seed_jobs(None, 2), 1);
        assert_eq!(seed_jobs(None, 64), 4);
        assert_eq!(seed_jobs(Some("6"), 8), 6);
        assert_eq!(seed_jobs(Some("0"), 8), 2);
        assert_eq!(seed_jobs(Some("x"), 8), 2);
    }

    /// Regression (CrewForge): the workspace closure reaches host-only
    /// crates (`crewforge-api-server`, through a feature the web build
    /// never enables), so a save in `crewforge-core` planned a replay of
    /// one with no capture and every such patch failed. A dependent the
    /// base never compiled is skipped; an EDITED one still refuses.
    #[test]
    fn regression_a_dependent_outside_the_wasm_build_is_skipped() {
        let caps = FakeCaptures::new(&["core", "app"]);
        let plan = [
            PatchCrate::new("core", None),
            PatchCrate::carried("api_server", None),
            PatchCrate::carried("app", None),
        ];
        let (in_build, skipped) = in_this_build(&caps.dir, &plan).unwrap();
        assert_eq!(in_build.iter().map(|c| c.crate_name.as_str()).collect::<Vec<_>>(), vec!["core", "app"]);
        assert_eq!(skipped, vec!["api_server"]);

        let err = in_this_build(&caps.dir, &[PatchCrate::new("api_server", None)]).unwrap_err();
        assert!(format!("{err:#}").contains("not compiled into the wasm program"), "{err:#}");
    }

    /// A replay that fails fails the patch (the caller rebuilds), and
    /// forgets anything cached for that crate.
    #[test]
    fn a_failed_replay_fails_the_patch_and_forgets_the_crate() {
        let caps = FakeCaptures::new(&["broken_lib", "app"]);
        let cache: std::cell::RefCell<ObjectCache> = Default::default();
        cache.borrow_mut().insert("broken_lib".into(), ("k".into(), vec![PathBuf::from("/nope.o")]));
        let err = collect_objects(&caps.dir, &cache, &[PatchCrate::new("broken_lib", Some("k2".into())), PatchCrate::new("app", None)], &|| false)
        .unwrap_err();
        assert!(format!("{err:#}").contains("broken_lib"), "{err:#}");
        assert!(!cache.borrow().contains_key("broken_lib"));
    }

    /// A newer save cancels the patch mid-replay: the replay is killed
    /// (well before it would have finished), the error says CANCELLED
    /// rather than failed — the loop restarts instead of rebuilding — and
    /// the killed crate is forgotten, so the next patch replays it afresh.
    #[test]
    fn a_cancelled_replay_is_killed_reported_as_cancelled_and_forgotten() {
        // A replay that takes 2 s unless it is killed.
        let caps = FakeCaptures::with_delay(&["app"], "2");
        let cache: std::cell::RefCell<ObjectCache> = Default::default();
        cache.borrow_mut().insert("app".into(), ("old".into(), vec![PathBuf::from("/nope.o")]));
        let started = Instant::now();
        let cancel_at = Duration::from_millis(50);
        let err = collect_objects(&caps.dir, &cache, &[PatchCrate::new("app", Some("k".into()))], &|| {
            started.elapsed() >= cancel_at
        })
        .unwrap_err();
        assert!(err.is::<replay::Cancelled>(), "{err:#}");
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "the replay ran to the end instead of being killed"
        );
        assert!(!cache.borrow().contains_key("app"), "a killed replay's objects must not be reused");
        assert!(caps.calls().is_empty(), "the fake rustc was killed before it finished");

        let got = collect_objects(&caps.dir, &cache, &[PatchCrate::new("app", Some("k".into()))], &|| false)
            .unwrap();
        assert_eq!(names(&got), vec![vec!["app.o"]]);
    }

    /// The bundled linker has to exist for any of this to work, and a
    /// missing one is a clear message rather than a failed link later.
    #[test]
    fn the_bundled_wasm_ld_is_findable() {
        let found = locate_wasm_ld().expect("the active toolchain ships wasm-ld");
        assert!(found.is_file(), "{}", found.display());
    }
}
