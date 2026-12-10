//! Replay captured rustc invocations with `--emit=obj`.
//!
//! Captures are produced by the `rustc-capture` CLI subcommand
//! during the initial fat build (see
//! [`crate::hotpatch::fat_build_env`]). On each source change the
//! host's rebuild loop hands a `<crate-name>` to
//! [`crate::hotpatch::HotPatchBuilder::build`], which calls into
//! here to:
//!
//!  1. Load the on-disk capture file
//!  2. Rewrite the argv into a patch compile — see [`replay_args`], or
//!     [`run_rustc_server_replay`] for a server patch
//!  3. Spawn rustc with the captured env + cwd
//!  4. Collect every `.o` from the replay's private out-dir
//!
//! Rustc emits one `.rcgu.o` per codegen unit, up to
//! [`REPLAY_CODEGEN_UNITS`]. The full list is what feeds the stub
//! generator and the patch link.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Mirror of `cli::cmd::rustc_capture::CapturedInvocation`. Lives
/// here too because both crates need to deserialize without
/// taking a dep on each other.
#[derive(Serialize, Deserialize, Debug)]
pub struct CapturedInvocation {
    pub rustc: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    /// The variables the crate reads at compile time (`env!`,
    /// `option_env!`), from rustc's dep-info; those that were set are in
    /// `env`. Defaulted: a capture written before they were recorded has
    /// none.
    #[serde(default)]
    pub env_deps: Vec<String>,
}

/// The first variable a crate in `captures_dir` reads at compile time
/// whose value now (`lookup`) differs from the one its captured build ran
/// with, as `NAME`. A base built with other values is not this
/// environment's program: its hot patches replay the captured values, so
/// resuming it would keep the old ones until a full build.
pub fn moved_env_dep(captures_dir: &Path, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(captures_dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for file in files {
        let Some(captured) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<CapturedInvocation>(&t).ok())
        else {
            continue;
        };
        for name in &captured.env_deps {
            let then = captured.env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
            if lookup(name) != then {
                return Some(name.clone());
            }
        }
    }
    None
}

/// Find the capture file for `crate_name`. Cargo invokes rustc
/// once per crate (multiple `--crate-type` flags share an
/// invocation), so a crate with `crate-type = ["cdylib", "rlib"]`
/// has one capture file named for whichever crate-type appears
/// first in the rustc argv. We don't try to be clever — just
/// take the first file matching `<crate_name>.*.json`.
///
/// Cargo normalizes `-` to `_` in `--crate-name`, so a Cargo.toml
/// `name = "hot-reload-test"` ends up as `hot_reload_test` in the
/// rustc argv (and therefore in the capture filename). We try the
/// caller's name first, then the underscore-normalized variant.
pub fn find_capture(
    captures_dir: &Path,
    crate_name: &str,
) -> Result<CapturedInvocation> {
    let primary = format!("{}.", crate_name);
    let normalized = format!("{}.", crate_name.replace('-', "_"));
    let mut candidates: Vec<(usize, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(captures_dir)
        .with_context(|| format!("read captures dir {}", captures_dir.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".json") {
            continue;
        }
        if name.starts_with(&primary) || name.starts_with(&normalized) {
            candidates.push((crate_type_rank(&name), entry.path()));
        }
    }
    // A project with both a library and a binary of the same name — the
    // standard idealyst shape, where `src/main.rs` is one `entry!` line —
    // writes two captures. Directory order is not defined, so picking
    // "the first" picked either, and replaying the BINARY produced a
    // patch containing an `entry!` expansion and none of the app.
    //
    // Rank, then sort: the library is where the components live.
    candidates.sort();
    let found = candidates.into_iter().next().map(|(_, path)| path);
    let path = found.ok_or_else(|| {
        anyhow::anyhow!(
            "no capture for crate `{}` in {} — was the fat build run with \
             RUSTC_WORKSPACE_WRAPPER set?",
            crate_name,
            captures_dir.display()
        )
    })?;
    let data = std::fs::read(&path)
        .with_context(|| format!("read capture {}", path.display()))?;
    serde_json::from_slice(&data)
        .with_context(|| format!("parse capture {}", path.display()))
}

/// Replay rustc, modifying `--emit=` to emit only `.o` files.
/// Returns the absolute paths of every `.o` rustc produced.
pub fn run_rustc_emit_obj(captured: &CapturedInvocation) -> Result<Vec<PathBuf>> {
    run_rustc_emit_obj_with(captured, &[])
}

/// As [`run_rustc_emit_obj`], with extra rustc flags appended.
///
/// The wasm patch build needs `-Crelocation-model=pic`, because a wasm
/// patch is a PIC side module and its data references have to go through
/// a GOT the loader can point at the base's memory. The flag is appended
/// to the REPLAYED argv rather than set in `RUSTFLAGS` on the base build
/// for one reason that is easy to get wrong: cargo folds `RUSTFLAGS` into
/// the `-Cmetadata` it passes each crate, `-Cmetadata` seeds the symbol
/// mangling hash, and a patch whose symbols hash differently from the
/// base's pairs with nothing. Appending here leaves the captured
/// `-Cmetadata` exactly as it was.
pub fn run_rustc_emit_obj_with(
    captured: &CapturedInvocation,
    extra: &[String],
) -> Result<Vec<PathBuf>> {
    run_rustc_emit_obj_cancellable(captured, extra, &|| false)
}

/// A replay abandoned because `cancel` said so. Returned (inside
/// `anyhow::Error`) by [`run_rustc_emit_obj_cancellable`]; callers tell it
/// apart from a failed compile with `err.is::<Cancelled>()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the replay was cancelled: a newer save superseded it")
    }
}

impl std::error::Error for Cancelled {}

/// A server patch abandoned because its replays passed their time budget
/// ([`super::detour::ServerPatchBuilder::with_replay_budget`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverBudget {
    pub budget: std::time::Duration,
}

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the replay passed its {:?} budget and was killed", self.budget)
    }
}

impl std::error::Error for OverBudget {}

/// How often a running replay asks `cancel`. Short against a replay
/// (hundreds of ms on a small crate, seconds on a big one), long enough
/// that the polling costs nothing.
const CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// As [`run_rustc_emit_obj_with`], killing rustc as soon as `cancel`
/// returns true.
///
/// Killing a replay mid-compile is safe for everything it touches:
///
/// - **Its incremental session.** rustc works in a `s-…-working`
///   directory under a lock file and only renames it to a finalized
///   session on success. The next compile loads the newest FINALIZED
///   session and never reads a working one; it garbage-collects a dead
///   working directory (its lock is released with the process) once that
///   is 10 s old. `regression_a_killed_replay_leaves_the_next_one_working`
///   kills one mid-session and checks the next replay compiles and
///   finalizes its own session beside the dead one.
/// - **Its object dir.** Emptied at the start of every replay (above),
///   so a killed replay's partial objects are never linked.
/// - **Nothing else.** `--emit=obj` never links, so rustc has no child
///   process to orphan, and the base build's artifacts are only read.
pub fn run_rustc_emit_obj_cancellable(
    captured: &CapturedInvocation,
    extra: &[String],
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<PathBuf>> {
    run_rustc_emit_obj_at(captured, extra, cancel, 0)
}

/// The lowest scheduling priority unix offers.
const BACKGROUND_NICE: i32 = 19;

/// [`run_rustc_emit_obj_cancellable`], at the lowest scheduling priority
/// (`nice` 19): for work nobody is waiting on, such as warming a crate's
/// incremental session ahead of the first save, which must not slow the
/// editor, the page or a cargo build the developer started.
///
/// Set in the child before `exec`, not on the spawned pid afterwards: on
/// Linux a nice value belongs to a THREAD, and the threads rustc starts
/// (one per codegen worker) inherit it only from the thread that is
/// already niced when they are created.
pub fn run_rustc_emit_obj_background(
    captured: &CapturedInvocation,
    extra: &[String],
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<PathBuf>> {
    run_rustc_emit_obj_at(captured, extra, cancel, BACKGROUND_NICE)
}

/// [`run_rustc_emit_obj_cancellable`] at niceness increment `nice` (`0`:
/// this process's own priority), set the way
/// [`run_rustc_emit_obj_background`] sets it: for a replay someone is
/// waiting on that must still yield the cores to one they are waiting on
/// more. Only unix can lower it; elsewhere the replay runs at this process's
/// priority.
pub fn run_rustc_emit_obj_niced(
    captured: &CapturedInvocation,
    extra: &[String],
    cancel: &(dyn Fn() -> bool + Sync),
    nice: i32,
) -> Result<Vec<PathBuf>> {
    run_rustc_emit_obj_at(captured, extra, cancel, nice)
}

fn run_rustc_emit_obj_at(
    captured: &CapturedInvocation,
    extra: &[String],
    cancel: &(dyn Fn() -> bool + Sync),
    nice: i32,
) -> Result<Vec<PathBuf>> {
    let out_dir = replay_out_dir(&captured.args)?;
    let args = replay_args(&captured.args, extra, &out_dir);
    run_args(captured, &args, &out_dir, cancel, nice)?;
    collect_objects(&args, &out_dir)
}

/// A replay for a server patch: the base build's own rustc invocation, with
/// only its output directory moved.
///
/// So it continues the base's incremental session, instead of keeping one of
/// its own. rustc discards a session whose tracked options differ, and `--emit`
/// is tracked, so an `--emit=obj` replay needs its own directory ([`replay_args`]),
/// and the first one after a session starts compiles the whole crate from cold:
/// 61.8 s on CrewForge's `api-server` against 8–24 s continuing a session (arm64
/// Linux, six cores). The web's replays have to pay that (a wasm patch adds
/// `-Crelocation-model=pic`) and warm theirs ahead of time; a server patch adds
/// no flag, so it can use the session a build already left. And a refused patch
/// then leaves its work in that session, so the rebuild after it reuses the
/// replay's codegen.
///
/// `-Cmetadata` stays with the rest, so symbols are named as in the binary, and
/// nothing cargo fingerprints moves: the session is not in cargo's fingerprint,
/// so the next build's units stay fresh.
///
/// A binary (whose `--emit=link` would link a whole program) and a compile with
/// no incremental session take [`run_rustc_emit_obj_niced`]'s path.
///
/// Killing one mid-compile is safe as [`run_rustc_emit_obj_cancellable`] says,
/// for the base's session too: it finalizes only on success, and the next
/// compile starts from the newest finalized one.
pub fn run_rustc_server_replay(
    captured: &CapturedInvocation,
    cancel: &(dyn Fn() -> bool + Sync),
    nice: i32,
) -> Result<Vec<PathBuf>> {
    let out_dir = replay_out_dir(&captured.args)?;
    let Some(args) = shared_session_args(&captured.args, &out_dir) else {
        return run_rustc_emit_obj_at(captured, &[], cancel, nice);
    };
    run_args(captured, &args, &out_dir, cancel, nice)?;
    let rlib = out_dir.join(format!(
        "lib{}{}.rlib",
        arg_value(&args, "--crate-name").unwrap_or_default(),
        codegen_value(&args, "extra-filename").unwrap_or_default()
    ));
    // rustc keeps a unit's object beside the rlib only when split debuginfo
    // needs it there; a crate without debuginfo has them only in the rlib.
    let listed = collect_objects(&args, &out_dir)?;
    let objects = if listed.is_empty() { extract_objects(&rlib, &out_dir)? } else { listed };
    // Hundreds of MB on a large crate, and nothing reads it now.
    let _ = std::fs::remove_file(&rlib);
    Ok(objects)
}

/// The captured invocation with only its output directory moved, if it can
/// continue the base's session: a library, compiled incrementally.
fn shared_session_args(captured: &[String], out_dir: &Path) -> Option<Vec<String>> {
    let is_library = captured
        .windows(2)
        .filter(|w| w[0] == "--crate-type")
        .map(|w| w[1].as_str())
        .chain(captured.iter().filter_map(|a| a.strip_prefix("--crate-type=")))
        .all(|t| matches!(t, "lib" | "rlib"));
    codegen_value(captured, "incremental")?;
    if !is_library {
        return None;
    }
    let mut args = Vec::with_capacity(captured.len());
    let mut iter = captured.iter();
    while let Some(a) = iter.next() {
        if a == "--out-dir" {
            let _ = iter.next();
            args.push("--out-dir".to_string());
            args.push(out_dir.display().to_string());
        } else if a.starts_with("--out-dir=") {
            args.push(format!("--out-dir={}", out_dir.display()));
        } else {
            args.push(a.clone());
        }
    }
    Some(args)
}

/// The codegen units of an rlib, written to `out_dir`.
fn extract_objects(rlib: &Path, out_dir: &Path) -> Result<Vec<PathBuf>> {
    use object::read::archive::ArchiveFile;
    let file = std::fs::File::open(rlib).with_context(|| format!("open {}", rlib.display()))?;
    let cache = object::ReadCache::new(file);
    let archive = ArchiveFile::parse(&cache).with_context(|| format!("parse {}", rlib.display()))?;
    let mut out = Vec::new();
    for member in archive.members() {
        let member = member?;
        let name = String::from_utf8_lossy(member.name()).into_owned();
        if !name.ends_with(".rcgu.o") {
            continue;
        }
        let path = out_dir.join(&name);
        std::fs::write(&path, member.data(&cache)?).with_context(|| format!("write {}", path.display()))?;
        out.push(path);
    }
    out.sort();
    Ok(out)
}

/// Run the compile `args`, in a fresh `out_dir`, until it ends or `cancel` says.
fn run_args(
    captured: &CapturedInvocation,
    args: &[String],
    out_dir: &Path,
    cancel: &(dyn Fn() -> bool + Sync),
    nice: i32,
) -> Result<()> {
    if cancel() {
        return Err(Cancelled.into());
    }
    // A fresh directory per replay. With many codegen units rustc writes
    // one object per unit under a HASHED name, so a previous replay's
    // objects never get overwritten, and linking whatever is lying in
    // the directory would link stale code next to the new.
    let _ = std::fs::remove_dir_all(out_dir);
    std::fs::create_dir_all(out_dir)
        .with_context(|| format!("create {}", out_dir.display()))?;

    let mut cmd = Command::new(&captured.rustc);
    cmd.args(args).current_dir(&captured.cwd);
    cmd.env_clear();
    for (k, v) in &captured.env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    if nice > 0 {
        use std::os::unix::process::CommandExt as _;
        // SAFETY: runs in the forked child before `exec`; `nice` is a
        // single async-signal-safe syscall and touches no parent state.
        // A failure (it cannot fail to LOWER priority) is ignored: the
        // replay is still correct at normal priority.
        unsafe {
            cmd.pre_exec(move || {
                let _ = libc::nice(nice);
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = nice;

    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("spawn rustc")?;
    use std::io::Read as _;
    // Drained on their own threads, as `Command::output` does: a rustc
    // that fills a pipe nobody reads would block for ever.
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let status = loop {
        if let Some(status) = child.try_wait().context("wait for rustc")? {
            break status;
        }
        if cancel() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout.join();
            let _ = stderr.join();
            return Err(Cancelled.into());
        }
        std::thread::sleep(CANCEL_POLL);
    };
    let output = std::process::Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    };
    if !output.status.success() {
        // The captured invocation carries cargo's `--error-format=json`, so
        // rustc wrote JSON. Report each diagnostic as the text rustc would
        // have printed, not as raw JSON; the rebuild this failure falls back
        // to reports the same errors as structured diagnostics.
        let reporter = dev_events::global();
        for stream in [&output.stderr, &output.stdout] {
            for line in String::from_utf8_lossy(stream).lines() {
                match dev_events::cargo::rustc_diagnostic(line) {
                    Some(d) => {
                        for l in d.ansi.as_deref().unwrap_or(&d.rendered).lines() {
                            reporter.output("hotpatch", l);
                        }
                    }
                    None => reporter.output("hotpatch", line),
                }
            }
        }
        // Name any `--extern` input that is not on disk right now. A
        // replay runs against artifacts a concurrent cargo may be
        // rewriting, and "can't find crate" alone does not say whether
        // the file was missing, replaced, or never there.
        let missing: Vec<&str> = extern_paths(args)
            .filter(|p| !std::path::Path::new(p).exists())
            .collect();
        if missing.is_empty() {
            anyhow::bail!("rustc --emit=obj exited with {}", output.status);
        }
        anyhow::bail!(
            "rustc --emit=obj exited with {} — {} `--extern` input(s) missing at replay time: {}",
            output.status,
            missing.len(),
            missing.join(", ")
        );
    }

    // The session this compile was copied from is dead now, and rustc
    // would keep it until the crate's next compile: on a large crate,
    // hundreds of MB of dependency graph per patched crate, in a dev
    // session whose replays run for hours between cargo builds.
    if let Some(incremental) = codegen_value(args, "incremental") {
        build_ios::target_gc::prune_superseded_sessions_in(Path::new(&incremental), false);
    }
    Ok(())
}

/// Every object in a replay's private out-dir is the replay's: the dir was
/// emptied first. Artifact notifications are not enough on their own — with
/// several codegen units rustc reports the objects it wrote, but a unit reused
/// from the incremental cache is copied in without one.
fn collect_objects(args: &[String], out_dir: &Path) -> Result<Vec<PathBuf>> {
    let listed: Vec<PathBuf> = std::fs::read_dir(out_dir)
        .with_context(|| format!("read {}", out_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .collect();
    Ok(replay_objects(listed, args))
}

/// The objects a replay's out-dir holds, minus rustc's single-unit copy.
///
/// With exactly ONE codegen unit, rustc copies that unit's
/// `<crate><extra>.<cgu>.rcgu.o` to `<crate><extra>.o` AND keeps the
/// numbered file (`produce_final_output_artifacts`: `copy_if_one_unit(
/// Object, keep_numbered = true)`). Linking both defines every symbol
/// twice and the patch link fails with `duplicate symbol` — which a small
/// library crate of the workspace hits, since it can partition into a
/// single unit where the app crate never does. So the copy is dropped
/// whenever a numbered unit is present.
pub fn replay_objects(listed: Vec<PathBuf>, args: &[String]) -> Vec<PathBuf> {
    let mut objects: Vec<PathBuf> = listed
        .into_iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("o"))
        .collect();
    let has_units = objects.iter().any(|p| is_codegen_unit(p));
    if has_units {
        let crate_name = arg_value(args, "--crate-name").unwrap_or_default();
        let extra = codegen_value(args, "extra-filename").unwrap_or_default();
        let single_copy = format!("{crate_name}{extra}.o");
        objects.retain(|p| p.file_name().and_then(|f| f.to_str()) != Some(single_copy.as_str()));
    }
    objects.sort();
    objects
}

fn is_codegen_unit(path: &Path) -> bool {
    path.file_name()
        .and_then(|f| f.to_str())
        .is_some_and(|f| f.ends_with(".rcgu.o"))
}

/// The value of a `-C <key>=<value>` / `-C<key>=<value>` flag.
fn codegen_value(args: &[String], key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        let flag = if a == "-C" {
            iter.next().map(String::as_str)
        } else {
            a.strip_prefix("-C")
        };
        if let Some(v) = flag.and_then(|f| f.strip_prefix(&prefix)) {
            return Some(v.to_string());
        }
    }
    None
}

/// Preference order among several captures for one crate name: lower is
/// better. The library targets come first because that is where an app's
/// components are defined; a `bin` of the same name is the entry point
/// and holds nothing worth patching.
fn crate_type_rank(file_name: &str) -> usize {
    let stem = file_name.trim_end_matches(".json");
    match stem.rsplit('.').next().unwrap_or("") {
        "rlib" => 0,
        "lib" => 1,
        "cdylib" => 2,
        "staticlib" => 3,
        "bin" => 4,
        _ => 5,
    }
}

/// The codegen-unit count a replay asks for when the capture names none:
/// rustc's own default for an incremental build, which is what the base
/// build (`--emit=link`) got.
pub const REPLAY_CODEGEN_UNITS: usize = 256;

/// Where a replay writes its objects: beside the captured `--out-dir`,
/// never in it (see the call site).
fn replay_out_dir(captured: &[String]) -> Result<PathBuf> {
    let deps = arg_value(captured, "--out-dir")
        .context("the captured rustc invocation has no --out-dir")?;
    let crate_name = arg_value(captured, "--crate-name").unwrap_or_else(|| "crate".into());
    let deps = PathBuf::from(deps);
    let parent = deps.parent().map(Path::to_path_buf).unwrap_or(deps);
    Ok(parent.join("idealyst-hotpatch-obj").join(crate_name))
}

/// The captured argv, rewritten into a patch compile.
///
/// Four rewrites, each a measured cost when missing:
///
/// 1. `--emit=obj` instead of cargo's `--emit=dep-info,metadata,link`:
///    rustc stops at object files.
/// 2. **An explicit `-C codegen-units`**, unless the capture sets one.
///    rustc forces codegen-units to 1 when the emit set contains an
///    object-like output and no count was given, so the replay compiled
///    the whole crate as ONE unit and any edit re-codegened all of it.
///    On CrewForge (146,942 mono items) a one-token edit took 40–46 s;
///    with 256 units it takes 7.4 s, and a line-shifting edit 6.4 s
///    instead of 63 s.
/// 3. **A separate incremental dir** (`<dir>-hotpatch`). The base build
///    and a replay have different tracked options (emit, codegen units,
///    relocation model), and rustc discards a session whose options
///    differ, so sharing one directory made each side throw away the
///    other's cache: the first patch after a rebuild, and the first
///    rebuild after a patch, both compiled cold.
/// 4. `--out-dir` pointed at a private directory.
///
/// `-Cmetadata` and everything else stays byte-identical: it seeds the
/// symbol hashes the jump table pairs on.
pub fn replay_args(captured: &[String], extra: &[String], out_dir: &Path) -> Vec<String> {
    let mut args: Vec<String> = Vec::with_capacity(captured.len() + 4);
    let mut emit_set = false;
    let mut has_cgus = false;
    let mut iter = captured.iter().peekable();
    while let Some(a) = iter.next() {
        if a == "--emit" {
            let _ = iter.next();
            args.push("--emit=obj".to_string());
            emit_set = true;
            continue;
        }
        if a.starts_with("--emit=") {
            args.push("--emit=obj".to_string());
            emit_set = true;
            continue;
        }
        if a == "--out-dir" {
            let _ = iter.next();
            args.push("--out-dir".to_string());
            args.push(out_dir.display().to_string());
            continue;
        }
        if let Some(v) = a.strip_prefix("--out-dir=") {
            let _ = v;
            args.push(format!("--out-dir={}", out_dir.display()));
            continue;
        }
        // `-C incremental=<dir>` (cargo's spelling) or `-Cincremental=<dir>`.
        if a == "-C" {
            if let Some(next) = iter.peek() {
                if let Some(dir) = next.strip_prefix("incremental=") {
                    args.push("-C".to_string());
                    args.push(format!("incremental={dir}-hotpatch"));
                    let _ = iter.next();
                    continue;
                }
                if next.starts_with("codegen-units=") {
                    has_cgus = true;
                }
            }
        }
        if let Some(dir) = a.strip_prefix("-Cincremental=") {
            args.push(format!("-Cincremental={dir}-hotpatch"));
            continue;
        }
        if a.starts_with("-Ccodegen-units=") {
            has_cgus = true;
        }
        args.push(a.clone());
    }
    if !emit_set {
        args.push("--emit=obj".to_string());
    }
    if !has_cgus {
        args.push(format!("-Ccodegen-units={REPLAY_CODEGEN_UNITS}"));
    }
    args.extend(extra.iter().cloned());
    args
}

fn arg_value(args: &[String], key: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if a == key {
            return iter.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(&format!("{key}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (#997): a session restarted with another `ADE_API`
    /// resumed the base built with the old one. A base whose captured
    /// compile-time variables differ from the environment now must not be
    /// resumed; one whose match, or whose crate read none, may.
    #[test]
    fn regression_a_changed_compile_time_variable_moves_the_base() {
        let tmp = tempfile::tempdir().unwrap();
        let write = |name: &str, env: &[(&str, &str)], deps: &[&str]| {
            let c = CapturedInvocation {
                rustc: "rustc".into(),
                args: vec![],
                cwd: "/w".into(),
                env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                env_deps: deps.iter().map(|d| d.to_string()).collect(),
            };
            std::fs::write(tmp.path().join(name), serde_json::to_string(&c).unwrap()).unwrap();
        };
        write("app.lib.json", &[("ADE_API", "http://127.0.0.1:4047")], &["ADE_API", "ADE_TOKEN"]);
        write("kit.lib.json", &[], &[]);
        // An old capture, with no `env_deps`, reads as none.
        std::fs::write(tmp.path().join("old.lib.json"), r#"{"rustc":"r","args":[],"cwd":"/","env":[]}"#).unwrap();

        let env = |api: Option<&str>, token: Option<&str>| {
            let (api, token) = (api.map(str::to_string), token.map(str::to_string));
            move |k: &str| match k {
                "ADE_API" => api.clone(),
                "ADE_TOKEN" => token.clone(),
                _ => None,
            }
        };
        assert_eq!(moved_env_dep(tmp.path(), env(Some("http://127.0.0.1:4047"), None)), None);
        assert_eq!(moved_env_dep(tmp.path(), env(Some("http://127.0.0.1:4010"), None)).as_deref(), Some("ADE_API"));
        assert_eq!(moved_env_dep(tmp.path(), env(None, None)).as_deref(), Some("ADE_API"), "unset since");
        assert_eq!(
            moved_env_dep(tmp.path(), env(Some("http://127.0.0.1:4047"), Some("t"))).as_deref(),
            Some("ADE_TOKEN"),
            "set since: it was unset when the base was built"
        );
    }

    /// A seed replays at the lowest priority, set before exec so every
    /// thread rustc starts inherits it; a save's replay runs at normal
    /// priority, or at the increment its caller asks for.
    #[cfg(unix)]
    #[test]
    fn a_replay_runs_at_the_niceness_it_asks_for() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let rustc = tmp.path().join("fake-rustc.sh");
        let report = tmp.path().join("nice.txt");
        std::fs::write(
            &rustc,
            format!("#!/bin/sh\nps -o nice= -p $$ | tr -d ' ' > {}\n", report.display()),
        )
        .unwrap();
        std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
        let captured = CapturedInvocation {
            rustc: rustc.display().to_string(),
            args: vec!["--crate-name".into(), "app".into(), "--out-dir".into(), tmp.path().join("deps").display().to_string()],
            cwd: tmp.path().display().to_string(),
            env: vec![("PATH".into(), std::env::var("PATH").unwrap_or_default())],
            env_deps: Vec::new(),
        };
        let read = || std::fs::read_to_string(&report).unwrap().trim().parse::<i32>().unwrap();
        let cancellable = || {
            let _ = run_rustc_emit_obj_cancellable(&captured, &[], &|| false);
            read()
        };
        let base = cancellable();
        let _ = run_rustc_emit_obj_background(&captured, &[], &|| false);
        assert_eq!(read(), BACKGROUND_NICE.max(base));
        let _ = run_rustc_emit_obj_niced(&captured, &[], &|| false, 7);
        assert_eq!(read(), (base + 7).min(BACKGROUND_NICE));
        let _ = run_rustc_emit_obj_niced(&captured, &[], &|| false, 0);
        assert_eq!(read(), base);
        assert_eq!(cancellable(), base);
    }

    fn cargo_argv() -> Vec<String> {
        [
            "--crate-name", "app", "--edition=2021", "src/lib.rs",
            "--emit=dep-info,metadata,link", "-C", "debuginfo=2",
            "-C", "metadata=abc", "--out-dir", "/t/debug/deps",
            "-C", "incremental=/t/debug/incremental",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    /// Regression: rustc forces codegen-units=1 when the emit set has an
    /// object-like output and no count is given, so every patch compiled
    /// the whole crate as one unit — 40–46 s for a one-token edit on
    /// CrewForge, against 7.4 s with 256 units.
    #[test]
    fn regression_a_replay_asks_for_many_codegen_units() {
        let args = replay_args(&cargo_argv(), &[], Path::new("/t/obj"));
        assert!(args.contains(&"-Ccodegen-units=256".to_string()), "{args:?}");
        assert!(args.contains(&"--emit=obj".to_string()));
    }

    /// An explicit count in the capture is the author's, and kept.
    #[test]
    fn an_explicit_codegen_unit_count_is_kept() {
        let mut argv = cargo_argv();
        argv.extend(["-C".to_string(), "codegen-units=4".to_string()]);
        let args = replay_args(&argv, &[], Path::new("/t/obj"));
        assert!(!args.iter().any(|a| a == "-Ccodegen-units=256"), "{args:?}");
    }

    /// Regression: the base build and the replay have different tracked
    /// options, and a shared incremental dir made each discard the
    /// other's cache.
    #[test]
    fn regression_a_replay_uses_its_own_incremental_dir() {
        let args = replay_args(&cargo_argv(), &[], Path::new("/t/obj"));
        assert!(args.contains(&"incremental=/t/debug/incremental-hotpatch".to_string()), "{args:?}");
        assert!(!args.contains(&"incremental=/t/debug/incremental".to_string()));
    }

    /// Objects go to a private directory; `-Cmetadata`, which seeds the
    /// symbol hashes the jump table pairs on, is untouched.
    #[test]
    fn a_replay_writes_elsewhere_and_keeps_its_symbol_seed() {
        let args = replay_args(&cargo_argv(), &["-Crelocation-model=pic".into()], Path::new("/t/obj"));
        let at = args.iter().position(|a| a == "--out-dir").unwrap();
        assert_eq!(args[at + 1], "/t/obj");
        assert!(args.contains(&"metadata=abc".to_string()));
        assert_eq!(args.last().unwrap(), "-Crelocation-model=pic");
        assert_eq!(
            replay_out_dir(&cargo_argv()).unwrap(),
            PathBuf::from("/t/debug/idealyst-hotpatch-obj/app")
        );
    }

    /// Regression: a crate that partitions into ONE codegen unit gets its
    /// unit copied to `<crate><extra>.o` while the numbered file is kept,
    /// and linking both failed every patch of a small workspace library
    /// with `duplicate symbol` (found by the two-crate roundtrip).
    #[test]
    fn regression_a_single_unit_crates_copy_is_not_linked_twice() {
        let args: Vec<String> = ["--crate-name", "rt_shared", "-C", "extra-filename=-cc4a", "--out-dir", "/o"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let listed = vec![
            PathBuf::from("/o/rt_shared-cc4a.o"),
            PathBuf::from("/o/rt_shared-cc4a.9y8q.rcgu.o"),
            PathBuf::from("/o/rt_shared-cc4a.d"),
        ];
        assert_eq!(
            replay_objects(listed, &args),
            vec![PathBuf::from("/o/rt_shared-cc4a.9y8q.rcgu.o")]
        );
    }

    /// Many units: rustc makes no copy, and every unit is kept. An object
    /// with no numbered sibling (a non-incremental single-object compile)
    /// is the only object, and kept too.
    #[test]
    fn every_numbered_unit_is_kept_and_a_lone_object_is_not_dropped() {
        let args: Vec<String> =
            ["--crate-name", "app", "-Cextra-filename=-ab"].iter().map(|s| s.to_string()).collect();
        let many = vec![PathBuf::from("/o/app-ab.b.rcgu.o"), PathBuf::from("/o/app-ab.a.rcgu.o")];
        assert_eq!(
            replay_objects(many, &args),
            vec![PathBuf::from("/o/app-ab.a.rcgu.o"), PathBuf::from("/o/app-ab.b.rcgu.o")]
        );
        assert_eq!(
            replay_objects(vec![PathBuf::from("/o/app-ab.o")], &args),
            vec![PathBuf::from("/o/app-ab.o")]
        );
    }

    /// A real rustc and a crate big enough that its compile takes seconds,
    /// captured the way cargo would have invoked it.
    fn slow_crate(root: &Path) -> CapturedInvocation {
        let sysroot = Command::new("rustc").args(["--print", "sysroot"]).output().unwrap();
        let rustc = PathBuf::from(String::from_utf8(sysroot.stdout).unwrap().trim())
            .join("bin")
            .join("rustc");
        let src = root.join("lib.rs");
        let mut text = String::new();
        for i in 0..6000 {
            text.push_str(&format!(
                "pub fn f{i}(x: u64) -> u64 {{ let mut v = vec![x; 8]; \
                 for (j, e) in v.iter_mut().enumerate() {{ *e = e.wrapping_mul(j as u64 + {i}); }} \
                 v.iter().fold({i}, |a, b| a ^ b) }}\n"
            ));
        }
        std::fs::write(&src, text).unwrap();
        let args = [
            "--crate-name", "killtest", "--edition=2021", src.to_str().unwrap(),
            "--crate-type", "lib", "--emit=dep-info,metadata,link",
            "-C", &format!("incremental={}", root.join("incremental").display()),
            "--out-dir", root.join("deps").to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        CapturedInvocation {
            rustc: rustc.display().to_string(),
            args,
            cwd: root.display().to_string(),
            env: Vec::new(),
            env_deps: Vec::new(),
        }
    }

    /// Every incremental session directory rustc left unfinished.
    fn working_sessions(incremental: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for krate in std::fs::read_dir(incremental).into_iter().flatten().flatten() {
            for session in std::fs::read_dir(krate.path()).into_iter().flatten().flatten() {
                let p = session.path();
                if p.is_dir() && p.to_string_lossy().ends_with("-working") {
                    out.push(p);
                }
            }
        }
        out
    }

    /// The dev loop kills a replay when a newer save supersedes it, so a
    /// killed replay must not poison the next: its incremental session is
    /// left `-working`, and its object dir half-written. Killed here
    /// mid-session (the moment rustc's working directory exists), then
    /// replayed to completion: the second replay must compile, produce
    /// objects, and garbage-collect the dead session.
    #[test]
    fn regression_a_killed_replay_leaves_the_next_one_working() {
        let root = std::env::temp_dir().join(format!("idealyst-replay-kill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let captured = slow_crate(&root);
        let incremental = root.join("incremental-hotpatch");

        let started = std::time::Instant::now();
        let killed = run_rustc_emit_obj_cancellable(&captured, &[], &|| {
            !working_sessions(&incremental).is_empty()
        });
        let err = killed.expect_err("the replay should have been cancelled mid-session");
        assert!(err.is::<Cancelled>(), "{err:#}");
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        let dead = working_sessions(&incremental);
        assert_eq!(dead.len(), 1, "the kill should leave exactly its own session behind");

        let objects = run_rustc_emit_obj_cancellable(&captured, &[], &|| false)
            .expect("the replay after a killed one must compile");
        assert!(!objects.is_empty());
        assert!(objects.iter().all(|o| o.is_file()));
        // The replay finalized a session of its own beside the dead one, and
        // started none it left unfinished. rustc collects the dead one on a
        // later compile once it is 10 s old (its GC skips younger working
        // dirs, which may belong to a live process), so it is still there.
        assert_eq!(working_sessions(&incremental), dead, "a second working session appeared");
        let finalized = std::fs::read_dir(dead[0].parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                e.path().is_dir() && name.starts_with("s-") && !name.ends_with("-working")
            })
            .count();
        assert_eq!(finalized, 1, "the replay after the kill should have finalized its session");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A rustc invocation as cargo gives it for a library.
    fn base_compile(root: &Path, debuginfo: &str) -> CapturedInvocation {
        let mut captured = slow_crate(root);
        captured.args.extend(["-C".to_string(), format!("debuginfo={debuginfo}")]);
        captured.args.extend(["-C".to_string(), "metadata=sharedsession".to_string()]);
        captured.args.extend(["-C".to_string(), "extra-filename=-shared".to_string()]);
        captured
    }

    /// rustc's own compile of `captured`, as cargo would run it.
    fn run_base(captured: &CapturedInvocation, root: &Path) {
        std::fs::create_dir_all(root.join("deps")).unwrap();
        let out = Command::new(&captured.rustc).args(&captured.args).current_dir(root).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn finalized_sessions(incremental: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for krate in std::fs::read_dir(incremental).into_iter().flatten().flatten() {
            for session in std::fs::read_dir(krate.path()).into_iter().flatten().flatten() {
                let p = session.path();
                let name = session.file_name().to_string_lossy().to_string();
                if p.is_dir() && name.starts_with("s-") && !name.ends_with("-working") {
                    out.push(p);
                }
            }
        }
        out
    }

    /// CrewForge A19: a server replay kept a session of its own, so the first
    /// replay of a crate compiled it from cold, past the rebuild that would
    /// have cost a third of that. A replay right after the base build, of the
    /// same source, must reuse every unit the base compiled.
    #[cfg(unix)]
    #[test]
    fn regression_a_server_replay_continues_the_base_builds_session() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        // CrewForge's profile: rustc keeps these units beside the rlib, so the
        // reused ones can be told from the rebuilt ones.
        let mut captured = base_compile(tmp.path(), "line-tables-only");
        captured.args.extend(["-C".to_string(), "split-debuginfo=unpacked".to_string()]);
        run_base(&captured, tmp.path());
        let incremental = tmp.path().join("incremental");
        assert_eq!(finalized_sessions(&incremental).len(), 1);

        let objects = run_rustc_server_replay(&captured, &|| false, 0).expect("the replay compiles");
        assert!(!objects.is_empty());
        assert!(objects.iter().all(|o| o.is_file() && o.to_string_lossy().ends_with(".rcgu.o")));
        // rustc hard-links a unit it reuses from the session into the out-dir.
        let reused = objects.iter().filter(|o| std::fs::metadata(o).unwrap().nlink() > 1).count();
        assert_eq!(reused, objects.len(), "{reused} of {} units were reused", objects.len());
        assert!(!tmp.path().join("incremental-hotpatch").exists(), "the replay kept a session of its own");
        // rustc would keep the base's session, now dead, beside the replay's
        // until the crate's next compile; the replay drops it.
        assert_eq!(finalized_sessions(&incremental).len(), 1, "the session the replay superseded stays on disk");
        assert!(tmp.path().join("deps").join("libkilltest-shared.rlib").is_file(), "the base's rlib stays");
        let out_dir = replay_out_dir(&captured.args).unwrap();
        assert!(!out_dir.join("libkilltest-shared.rlib").exists(), "the replay's rlib is removed");
    }

    /// Without debuginfo rustc deletes the units after archiving them, which an
    /// `--emit=obj` replay never saw: a crate of `debug = 0` must still replay.
    #[test]
    fn regression_a_server_replay_of_a_crate_without_debuginfo_has_objects() {
        let tmp = tempfile::tempdir().unwrap();
        let captured = base_compile(tmp.path(), "0");
        run_base(&captured, tmp.path());
        let objects = run_rustc_server_replay(&captured, &|| false, 0).expect("the replay compiles");
        assert!(objects.len() > 1, "{objects:?}");
        for o in &objects {
            object::File::parse(&*std::fs::read(o).unwrap()).expect("a real object");
        }
    }

    /// The budget and a superseding save kill a replay the same way, and now it
    /// runs in the base's own session. The base's artifacts stay as they were,
    /// and the next compile, replay or cargo's, starts from what it finalized.
    #[test]
    fn regression_a_killed_server_replay_leaves_the_base_intact() {
        let tmp = tempfile::tempdir().unwrap();
        let captured = base_compile(tmp.path(), "0");
        run_base(&captured, tmp.path());
        let rlib = tmp.path().join("deps").join("libkilltest-shared.rlib");
        let stamp = |p: &Path| (std::fs::metadata(p).unwrap().len(), std::fs::metadata(p).unwrap().modified().unwrap());
        let before = stamp(&rlib);
        let incremental = tmp.path().join("incremental");
        let finalized = finalized_sessions(&incremental);
        // A body edit, so the replay has work to be killed in.
        let src = tmp.path().join("lib.rs");
        let edited = std::fs::read_to_string(&src).unwrap().replace("fold(5,", "fold(5 + 1,");
        std::fs::write(&src, &edited).unwrap();

        let killed = run_rustc_server_replay(&captured, &|| !working_sessions(&incremental).is_empty(), 0);
        assert!(killed.expect_err("the kill").is::<Cancelled>());
        assert_eq!(stamp(&rlib), before, "the kill touched the base's rlib");
        assert_eq!(finalized_sessions(&incremental), finalized, "the kill replaced a finalized session");

        let objects = run_rustc_server_replay(&captured, &|| false, 0).expect("the replay after a kill compiles");
        assert!(objects.len() > 1);
        // And cargo's own next compile: fresh enough to finish, on its session.
        run_base(&captured, tmp.path());
        assert!(stamp(&rlib).1 > before.1);
    }

    /// A binary's `--emit=link` would link a program, and a compile with no
    /// session has none to continue: both keep the `--emit=obj` replay.
    #[test]
    fn only_an_incremental_library_shares_the_base_session() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let lib = args(&["--crate-type", "lib", "--emit=dep-info,metadata,link", "-C", "incremental=/i", "--out-dir", "/d"]);
        let shared = shared_session_args(&lib, Path::new("/o")).unwrap();
        assert_eq!(shared, args(&["--crate-type", "lib", "--emit=dep-info,metadata,link", "-C", "incremental=/i", "--out-dir", "/o"]));
        let bin = args(&["--crate-type", "bin", "--emit=link", "-C", "incremental=/i", "--out-dir", "/d"]);
        assert!(shared_session_args(&bin, Path::new("/o")).is_none());
        let cold = args(&["--crate-type", "lib", "--out-dir", "/d"]);
        assert!(shared_session_args(&cold, Path::new("/o")).is_none());
    }

    /// Asked before anything is spawned, too: a replay that is already
    /// stale does not start.
    #[test]
    fn a_replay_cancelled_before_it_starts_spawns_nothing() {
        let captured = CapturedInvocation {
            rustc: "/nonexistent/rustc".into(),
            args: vec!["--out-dir".into(), "/nonexistent/deps".into()],
            cwd: "/".into(),
            env: Vec::new(),
            env_deps: Vec::new(),
        };
        let err = run_rustc_emit_obj_cancellable(&captured, &[], &|| true).unwrap_err();
        assert!(err.is::<Cancelled>(), "{err:#}");
    }

    fn write(dir: &Path, name: &str) {
        let capture = CapturedInvocation {
            rustc: format!("/usr/bin/rustc-{name}"),
            args: vec!["--crate-name".into(), "app".into()],
            cwd: "/tmp".into(),
            env: Vec::new(),
            env_deps: Vec::new(),
        };
        std::fs::write(
            dir.join(name),
            serde_json::to_string(&capture).unwrap(),
        )
        .unwrap();
    }

    /// Regression: the standard idealyst shape is a library plus a
    /// binary of the SAME name, whose `src/main.rs` is one `entry!`
    /// line. Both get a capture, directory order is undefined, and
    /// taking "the first" replayed the binary about half the time —
    /// producing a patch that contained an `entry!` expansion and none
    /// of the app.
    #[test]
    fn regression_a_lib_and_a_bin_of_one_name_resolve_to_the_lib() {
        let dir = std::env::temp_dir().join(format!(
            "idealyst-capture-rank-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, "my_app.bin.json");
        write(&dir, "my_app.rlib.json");

        let found = find_capture(&dir, "my-app").unwrap();
        assert_eq!(
            found.rustc, "/usr/bin/rustc-my_app.rlib.json",
            "the library capture is the one with the components in it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crate with only a binary still resolves — an app whose whole
    /// source is in `main.rs` is unusual but legal.
    #[test]
    fn a_bin_only_crate_still_resolves() {
        let dir = std::env::temp_dir().join(format!(
            "idealyst-capture-binonly-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, "solo.bin.json");
        assert!(find_capture(&dir, "solo").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The file paths named by `--extern name=path` arguments.
fn extern_paths(args: &[String]) -> impl Iterator<Item = &str> {
    args.windows(2)
        .filter(|w| w[0] == "--extern")
        .filter_map(|w| w[1].split_once('=').map(|(_, p)| p))
}

#[cfg(test)]
mod extern_path_tests {
    #[test]
    fn extern_paths_reads_name_equals_path_pairs() {
        let args: Vec<String> = ["--extern", "a=/x/liba.rmeta", "-L", "y", "--extern", "noprelude:b"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(super::extern_paths(&args).collect::<Vec<_>>(), vec!["/x/liba.rmeta"]);
    }
}
