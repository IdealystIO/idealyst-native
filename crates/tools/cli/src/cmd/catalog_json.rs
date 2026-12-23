//! `idealyst catalog-json` — print the project's full catalog JSON to
//! stdout.
//!
//! The stable machine-facing entry point for editor tooling (the VS Code
//! completion extension shells out to this), CI, and anything else that
//! wants the catalog without speaking MCP. Reuses the exact pipeline
//! `idealyst mcp` uses internally: generate the ephemeral catalog
//! wrapper crate (idempotent — no rewrite when nothing changed), then
//! `cargo run -q --bin catalog`, whose stdout IS the catalog JSON
//! (`mcp_catalog::catalog_json()` — components, props schemas,
//! primitives, macros, utilities, types, guides).
//!
//! `DIR` may be a project directory or a cargo **workspace root**: the
//! root is expanded through the same [`resolve_project_roots`] the MCP
//! server uses, so every member with `[package.metadata.idealyst]` is
//! wrapped into one catalog (each component keeps its crate in
//! `module_path`). Editor tooling that only knows the workspace folder
//! can therefore hand it over verbatim — before this it failed to parse
//! the root as a project and produced nothing, which the VS Code
//! extension surfaced as "no completion at all" in monorepos.
//!
//! `--deps-only` builds the other wrapper flavour: no workspace member is
//! linked, only the non-member crates the projects depend on (see
//! [`generate_deps_only`]). That is the half editor tooling wants from
//! a compile — the members it reads from source with `catalog-scan`.
//!
//! First run compiles the wrapper (the project graph with the `catalog`
//! feature on) — minutes cold, seconds warm; cargo caches everything.
//! The wrapper and its build live under the project's cargo workspace
//! target dir (`target/idealyst/…`, `target/idealyst-mcp/`), shared by
//! every member crate, and each run trims superseded incremental caches
//! (see [`catalog_target_root`] / [`prune_incremental`]).
//! Build chatter goes to stderr; stdout stays pure JSON.
//!
//! `--scan` produces the same document without compiling the workspace:
//! the `--deps-only` extractor supplies everything outside it, and the
//! members are read from source by running the catalog macros' own
//! expansion over them (`catalog-scan`; planned by
//! [`scan_plan`](super::scan_plan)). The extractor only rebuilds when the
//! dependency graph changes, so a refresh after an edit costs a
//! `cargo metadata`, a no-op `cargo build`, and a parse — not a build of
//! the app. This is what `idealyst mcp` refreshes with. When the scan
//! cannot reproduce what the macros would register (a catalog type
//! registered by hand, a `macro_rules!` it cannot expand), it says why on
//! stderr and compiles the full catalog instead; a source file that does
//! not parse is skipped with a warning, since a build could not compile
//! it either.
//!
//! The extractor child runs under [`EXTRACTOR_TIMEOUT`]: macOS can hold a
//! freshly linked binary at exec while its security scan (syspolicyd)
//! runs, and the child then never writes a byte. Past the timeout it is
//! killed and the command fails, naming that cause, instead of waiting on
//! its stdout forever. On unix the command also stops when the process
//! that started it exits (see [`watch_parent`]), killing the extractor on
//! the way out, so an `idealyst mcp` that dies without cleaning up leaves
//! no orphan behind.
//!
//! [`generate_deps_only`]: super::catalog_wrapper::generate_deps_only
//!
//! [`resolve_project_roots`]: super::catalog_wrapper::resolve_project_roots
//! [`catalog_target_root`]: super::catalog_wrapper::catalog_target_root
//! [`prune_incremental`]: super::catalog_wrapper::prune_incremental

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Project directories (or one workspace root).
    #[arg(default_value = ".")]
    pub dirs: Vec<PathBuf>,
    /// Link only the project's dependencies (idea-ui, icon packs, SDKs),
    /// never a workspace member: the catalog of what the project USES.
    /// Pair with `catalog-scan` for what it writes. A compile error in
    /// the project can't break this build, and it only re-runs when the
    /// dependency graph changes.
    #[arg(long, conflicts_with = "scan")]
    pub deps_only: bool,
    /// Read the workspace members from source instead of compiling them;
    /// only the dependencies are compiled. Same document, without
    /// building the app.
    #[arg(long)]
    pub scan: bool,
}

pub fn run(args: Args) -> Result<()> {
    #[cfg(unix)]
    watch_parent();
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in &args.dirs {
        let dir = std::fs::canonicalize(dir).with_context(|| format!("cannot resolve project dir {}", dir.display()))?;
        for root in super::catalog_wrapper::resolve_project_roots(&dir).context("resolve the idealyst project(s) to catalog")? {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    let json = if args.scan {
        scanned_catalog(&roots)?
    } else if args.deps_only {
        compiled_catalog(&super::catalog_wrapper::generate_deps_only(&roots).context("generate the catalog wrapper crate")?)?
    } else {
        compiled_catalog(&super::catalog_wrapper::generate_for_roots(&roots).context("generate the catalog wrapper crate")?)?
    };
    println!("{json}");
    Ok(())
}

/// Build (and prune the sidecar of) the extractor in `wrapper_dir` and
/// return what it prints.
fn compiled_catalog(wrapper_dir: &std::path::Path) -> Result<String> {
    let exe = super::catalog_wrapper::build_extractor(wrapper_dir, "catalog")
        .context("build the catalog wrapper (see stderr above)")?;
    let stdout = run_extractor(Command::new(&exe), EXTRACTOR_TIMEOUT, &RUNNING_EXTRACTORS)
        .with_context(|| format!("run the catalog extractor {}", exe.display()))?;
    Ok(String::from_utf8(stdout).context("the catalog extractor printed non-UTF-8")?.trim_end().to_string())
}

/// How long the extractor child may run before it counts as stuck.
///
/// The extractor only serialises the inventory it was linked with: warm,
/// it finishes in well under a second, and its build has already happened
/// in [`build_extractor`](super::catalog_wrapper::build_extractor). What
/// this bounds is the exec itself, which macOS's security scan can hold
/// indefinitely for a newly linked binary. Two minutes leaves room for a
/// scan that does complete on a heavily loaded machine.
const EXTRACTOR_TIMEOUT: Duration = Duration::from_secs(120);

/// How often [`run_extractor`] checks whether the child has exited.
const EXTRACTOR_POLL: Duration = Duration::from_millis(50);

/// Pids of the extractor children running now, so [`watch_parent`] can
/// kill them when this process stops early. A registry, not a global
/// list hard-wired into [`run_extractor`], so tests can use their own.
#[derive(Default)]
struct ChildRegistry(Mutex<Vec<u32>>);

static RUNNING_EXTRACTORS: ChildRegistry = ChildRegistry(Mutex::new(Vec::new()));

impl ChildRegistry {
    fn add(&self, pid: u32) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
    }

    fn remove(&self, pid: u32) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != pid);
    }

    /// SIGKILL every registered child. The lock is held while killing, so
    /// a child [`run_extractor`] is reaping is either killed before it
    /// unregisters or not at all.
    #[cfg(unix)]
    fn kill_all(&self) {
        let pids = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for pid in pids.iter() {
            // SAFETY: kill(2) with a pid this process spawned and has not
            // reaped yet (run_extractor unregisters before it can be
            // reused); no memory is touched.
            unsafe {
                libc::kill(*pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

/// Run `cmd` to completion with stdout captured (stdin null, stderr
/// inherited) and return its stdout, or fail when it exits unsuccessfully
/// or is still running after `timeout`, in which case it is killed first.
///
/// stdout is drained on a thread while this one polls the exit, so a
/// child that writes more than a pipe buffer can't deadlock against the
/// wait, and a child that writes nothing can't block it either (the
/// #3835 hang: `Command::output` reads stdout to EOF with no limit).
fn run_extractor(mut cmd: Command, timeout: Duration, registry: &ChildRegistry) -> Result<Vec<u8>> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit());
    let mut child = cmd.spawn().context("start the extractor")?;
    let pid = child.id();
    registry.add(pid);
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        stdout.read_to_end(&mut buf).map(|_| buf)
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() >= deadline => break Err(None),
            Ok(None) => std::thread::sleep(EXTRACTOR_POLL),
            Err(e) => break Err(Some(e)),
        }
    };
    let status = match status {
        Ok(status) => status,
        Err(cause) => {
            let _ = child.kill();
            let _ = child.wait();
            registry.remove(pid);
            if let Some(e) = cause {
                return Err(e).context("wait for the extractor");
            }
            bail!(
                "the extractor was still running after {}s and was stopped. It most likely never started: \
                 macOS can hold a newly linked binary at exec while its security scan (syspolicyd) runs. \
                 Retry; if it keeps happening, check for a stalled syspolicyd",
                timeout.as_secs()
            );
        }
    };
    registry.remove(pid);
    let stdout = reader
        .join()
        .map_err(|_| anyhow::anyhow!("the extractor's stdout reader panicked"))?
        .context("read the extractor's stdout")?;
    if !status.success() {
        bail!("catalog extractor failed ({status}; see stderr above)");
    }
    Ok(stdout)
}

/// How often [`watch_parent`] checks that its parent is still there.
#[cfg(unix)]
const PARENT_POLL: Duration = Duration::from_secs(1);

/// Stop this process when the one that started it exits.
///
/// `idealyst mcp` runs `catalog-json --scan` with stdin null, so stdin
/// EOF says nothing; the parent pid does. When the parent exits, unix
/// reparents this process (to launchd/init or a subreaper) and
/// `getppid` changes. The watcher then kills the running extractor, and
/// when this process leads its own process group (as `idealyst mcp`
/// starts it), the whole group, which also ends a cargo build of the
/// extractor in flight. A process already parented by pid 1 has nothing
/// to watch.
///
/// Windows does not reparent and has no equivalent check here; there the
/// MCP's own kill of its extractor (`kill_on_drop`) is what ends it.
#[cfg(unix)]
fn watch_parent() {
    let start = std::os::unix::process::parent_id();
    if start == 1 {
        return;
    }
    let _ = std::thread::Builder::new().name("catalog-json parent watch".into()).spawn(move || loop {
        std::thread::sleep(PARENT_POLL);
        if std::os::unix::process::parent_id() != start {
            eprintln!("[idealyst] catalog-json: the process that started it exited; stopping");
            RUNNING_EXTRACTORS.kill_all();
            // SAFETY: getpgrp/getpid/killpg take no pointers. The group is
            // only signalled when this process leads it, so a shell
            // pipeline this process merely joined is never hit.
            unsafe {
                if libc::getpgrp() == libc::getpid() {
                    libc::killpg(libc::getpgrp(), libc::SIGKILL);
                }
            }
            std::process::exit(1);
        }
    });
}

/// The catalog for `roots` with the workspace members read from source —
/// `--scan` (see the module docs).
pub fn scanned_catalog(roots: &[PathBuf]) -> Result<String> {
    let plan = super::scan_plan::plan(roots).context("plan the source scan")?;
    let scanned = catalog_scan::scan(&plan.crates, &plan.macro_deps);
    for skipped in &scanned.skipped {
        eprintln!("[idealyst] catalog scan: {skipped}");
    }
    // A refused member is compiled with the dependencies instead.
    let mut refused: Vec<String> = Vec::new();
    for r in &scanned.refused {
        eprintln!("[idealyst] catalog scan: compiling `{}` instead of reading it ({})", plan.packages[r.krate], r.error);
        refused.push(plan.packages[r.krate].clone());
    }
    let deps = dependency_catalog(roots, &plan, &refused)?;
    let deps: serde_json::Value = serde_json::from_str(&deps).context("parse the dependency catalog")?;
    let mut parts = mcp_catalog::CatalogParts::from_json(&deps).context("read the dependency catalog")?;
    // A member the scan read may also sit in the extractor, compiled as a
    // refused member's dependency; the scan's copy wins.
    parts.extend_replacing(scanned.parts);
    Ok(serde_json::to_string_pretty(&parts.to_json())?)
}

/// The compiled half of `--scan`: the `--deps-only` extractor's catalog
/// (plus the refused members), from a cache when that cannot have
/// changed.
///
/// Even with nothing to rebuild, producing it costs a handful of
/// `cargo metadata` calls and a no-op `cargo build` — seconds on a large
/// workspace, on every refresh. When every dependency outside the
/// workspace comes from a registry or git (so its source is fixed by the
/// lockfile) and no member is compiled with it, the document is a
/// function of the files [`ScanPlan::deps_inputs`] lists, so it is kept
/// at `<target>/idealyst-mcp/catalog-deps-cache.json` keyed by their
/// contents (and this CLI's version) and reused while they match.
///
/// [`ScanPlan::deps_inputs`]: super::scan_plan::ScanPlan::deps_inputs
fn dependency_catalog(roots: &[PathBuf], plan: &super::scan_plan::ScanPlan, refused: &[String]) -> Result<String> {
    let build = || -> Result<String> {
        compiled_catalog(
            &super::catalog_wrapper::generate_deps_and(roots, refused).context("generate the dependency catalog wrapper")?,
        )
    };
    let (Some(inputs), true) = (&plan.deps_inputs, refused.is_empty()) else {
        return build();
    };
    let key = deps_cache_key(inputs, roots);
    let cache = plan.target_dir.join(super::catalog_wrapper::SIDECAR_TARGET_DIR).join("catalog-deps-cache.json");
    if let Ok(text) = std::fs::read_to_string(&cache) {
        if let Some(rest) = text.strip_prefix(&format!("{key}\n")) {
            return Ok(rest.to_string());
        }
    }
    let json = build()?;
    // Best effort: a cache that cannot be written costs the next refresh
    // a rebuild, nothing else. Written whole, then renamed into place, so
    // a concurrent reader never sees half a document.
    if let Some(dir) = cache.parent() {
        let tmp = dir.join(format!("catalog-deps-cache.{}.tmp", std::process::id()));
        if std::fs::create_dir_all(dir).is_ok() && std::fs::write(&tmp, format!("{key}\n{json}")).is_ok() {
            let _ = std::fs::rename(&tmp, &cache);
        }
    }
    Ok(json)
}

/// The cache key over `inputs`' contents (absent files count as absent),
/// the projects, and this CLI's version.
fn deps_cache_key(inputs: &[PathBuf], roots: &[PathBuf]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut h);
    roots.hash(&mut h);
    for f in inputs {
        f.hash(&mut h);
        std::fs::read(f).ok().hash(&mut h);
    }
    format!("catalog-deps {:016x}", h.finish())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A stub extractor that records its pid in `pid_file`, then sleeps
    /// without writing anything: the stalled-at-exec child of #3835.
    fn silent_stub(pid_file: &std::path::Path) -> Command {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(format!("echo $$ > '{}'; exec sleep 600", pid_file.display()));
        cmd
    }

    fn alive(pid_file: &std::path::Path) -> bool {
        let pid: libc::pid_t = std::fs::read_to_string(pid_file).unwrap().trim().parse().unwrap();
        // SAFETY: signal 0 only checks that the pid exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[test]
    fn catalog_json_scan_hangs_forever_on_stuck_extractor_3835() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let registry = ChildRegistry::default();
        let started = Instant::now();
        let err = run_extractor(silent_stub(&pid_file), Duration::from_secs(2), &registry).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(30), "the timeout did not stop the wait");
        let msg = format!("{err:#}");
        assert!(msg.contains("syspolicyd"), "the error should name the likely cause: {msg}");
        assert!(!alive(&pid_file), "the stuck extractor should have been killed");
        assert!(registry.0.lock().unwrap().is_empty());
    }

    #[test]
    fn catalog_json_kills_its_extractor_when_its_parent_exits_3835() {
        // The parent-exit path ends in `ChildRegistry::kill_all`; the
        // reparenting itself can't be staged inside the test harness.
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let registry = std::sync::Arc::new(ChildRegistry::default());
        let run = {
            let registry = registry.clone();
            let cmd = silent_stub(&pid_file);
            std::thread::spawn(move || run_extractor(cmd, Duration::from_secs(600), &registry))
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        let written = |p: &std::path::Path| std::fs::read_to_string(p).is_ok_and(|t| t.ends_with('\n'));
        while registry.0.lock().unwrap().is_empty() || !written(&pid_file) {
            assert!(Instant::now() < deadline, "the stub never started");
            std::thread::sleep(Duration::from_millis(20));
        }
        registry.kill_all();
        let err = run.join().unwrap().unwrap_err();
        assert!(format!("{err:#}").contains("catalog extractor failed"), "{err:#}");
        assert!(!alive(&pid_file));
    }

    #[test]
    fn run_extractor_returns_large_output() {
        // More than a pipe buffer, so draining stdout off-thread matters.
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("head -c 1000000 /dev/zero | tr '\\0' 'a'");
        let out = run_extractor(cmd, Duration::from_secs(60), &ChildRegistry::default()).unwrap();
        assert_eq!(out.len(), 1_000_000);
    }
}
