//! Subsecond-driven hot-patch builder for the runtime-server sidecar.
//!
//! Lives next to the sidecar build code because every step is
//! orchestrated by the same host binary that owns the file watcher
//! and the sidecar pipe. The runtime side — `subsecond::apply_patch`
//! and `dev_hot::call` — already lives in `dev-hot`
//! and is exercised by the `#[component]` macro's split form.
//!
//! # Pipeline
//!
//! On initial fat build:
//!  1. Cargo builds the sidecar with [`crate::hotpatch::fat_build_env`]
//!     wired in. This sets `RUSTC_WORKSPACE_WRAPPER` to the running
//!     `idealyst` binary and `IDEALYST_RUSTC_CAPTURE_DIR` so each
//!     workspace member's rustc invocation is captured to disk.
//!  2. `RUSTFLAGS` is augmented with [`fat_build_rustflags`]:
//!     `-Csave-temps=true -Clink-dead-code` so the .rcgu.o files
//!     survive past link and every symbol stays in the bin's text
//!     section, plus on macOS a flag that keeps the unwind tables of
//!     that much code within what Apple's linker can index.
//!  3. After link succeeds, [`HostBinCache::load`] parses the
//!     sidecar bin once and stashes its symbol map and the names of its
//!     statics for the per-patch loop.
//!
//! On every source change:
//!  4. [`HostBinCache`] + a runtime `_main` address (the sidecar
//!     reports its `dlsym("main")` on its `Hello` frame) feed
//!     [`HotPatchBuilder::build`].
//!  5. [`replay::run_rustc_emit_obj`] replays the captured rustc
//!     invocation for the sidecar bin with `--emit=obj`. Output:
//!     one or more `.rcgu.o` files containing the tip's fresh code.
//!  6. [`bind::bind`] points the objects' references to statics and
//!     thread-locals the running binary already has at ITS storage
//!     (the patch's own copies go unused; see [`statics`]), then
//!     [`stub::synthesize`] walks the .rcgu.o for undefined refs,
//!     resolves each against the cache, and writes a Mach-O object
//!     containing aarch64 trampolines for functions and absolute
//!     symbols for data.
//!  7. [`link::link_dylib`] invokes `cc -dynamiclib -Wl,-dylib` over
//!     `tip.rcgu.o + stub.o → patch.dylib`. No rlib inputs, no
//!     framework-crate dylib deps; the stub satisfies everything
//!     that isn't a libSystem lazy bind.
//!  8. [`jumptable::build`] reads the patch's symbol table, pairs
//!     every `__*_hot_impl` symbol (the macro's split inner fns) +
//!     `main` between cache and patch, and produces a
//!     `subsecond_types::JumpTable`. The host then ships it to the
//!     sidecar over the existing host↔sidecar pipe; the sidecar
//!     calls `dev_hot::apply_patch`.
//!
//! Any step failing returns an `anyhow::Error`; the host's
//! generated main translates that into the existing sidecar
//! respawn (the production-stable fallback that always works).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

mod bind;
mod cache;
mod elf;
/// Server hot patches: functions redirected in place in a running
/// native binary (see the module docs).
pub mod detour;
mod jumptable;
mod link;
/// Public because the wasm hot-patch pipeline in `build-web` replays the
/// same captures. Cargo folds `RUSTFLAGS` into `-Cmetadata`, `-Cmetadata`
/// seeds the symbol mangling, and both pipelines pair symbols by name —
/// so replaying one capture is the only way either of them gets a patch
/// whose symbols match the base's. One mechanism, two consumers.
pub mod replay;
pub mod statics;
mod stub;
mod upstream;

pub use cache::HostBinCache;
pub use replay::CapturedInvocation;
pub use subsecond_types::JumpTable;

/// Per-rebuild patch builder. Created once after the initial fat
/// build; reused for the lifetime of the dev session.
pub struct HotPatchBuilder {
    /// Where `<crate>.<crate-type>.json` capture files live.
    captures_dir: PathBuf,
    /// The sidecar bin's symbol cache.
    ///
    /// Re-parsed, not parsed once: a respawn relinks the sidecar and
    /// every link-time address in here moves. Patching against a stale
    /// cache writes jump-table targets that point into whatever now
    /// occupies those offsets — the `stub` trampolines and the table
    /// entries BOTH go wrong, and the sidecar SIGSEGVs inside a
    /// component body on the next render. `RwLock` because the host
    /// calls `build` from the watch thread and `sidecar_rebuilt` from
    /// the same thread, but the adapter is `Send + Sync` by trait.
    host_cache: std::sync::RwLock<HostBinCache>,
    /// Where to drop the per-edit patch dylib. Each apply uses a
    /// unique filename to defeat dyld's path-keyed dlopen cache.
    target_dir: PathBuf,
    /// Sequence counter that suffixes `libpatch-N.dylib` per apply.
    seq: std::sync::atomic::AtomicU64,
    /// Absolute path to the `idealyst` CLI binary — the rustc wrapper
    /// a respawn's cargo build has to run through. Baked in by the
    /// generated host wrapper because the HOST cannot discover it:
    /// `current_exe()` there is `<project>-runtime-server-host`, which
    /// has no `rustc-capture` dispatch, and pointing `RUSTC_WRAPPER` at
    /// it would break every respawn.
    idealyst_bin: PathBuf,
}

impl HotPatchBuilder {
    pub fn new(
        captures_dir: PathBuf,
        host_bin: &Path,
        target_dir: PathBuf,
        idealyst_bin: PathBuf,
    ) -> Result<Self> {
        let host_cache = HostBinCache::load(host_bin)
            .with_context(|| format!("parsing host bin {}", host_bin.display()))?;
        std::fs::create_dir_all(&target_dir)
            .with_context(|| format!("create target dir {}", target_dir.display()))?;
        Ok(Self {
            captures_dir,
            host_cache: std::sync::RwLock::new(host_cache),
            target_dir,
            seq: std::sync::atomic::AtomicU64::new(0),
            idealyst_bin,
        })
    }

    /// Re-read `host_bin`'s symbol table after the host respawned the
    /// sidecar.
    ///
    /// A respawn relinks the binary; every link-time address the cache
    /// holds is then meaningless, and the next patch built against it
    /// resolves its stub trampolines and its jump-table entries to the
    /// wrong offsets. The failure is not a bad render — it is a jump
    /// into unrelated text, i.e. a SIGSEGV inside a component body,
    /// which is exactly the crash class `dev-server`'s crash handler
    /// exists to make legible. Re-parsing is the fix; failing to
    /// re-parse must therefore DISABLE patching rather than carry on,
    /// so this returns `Err` and the host treats it as fatal for the
    /// fast path.
    pub fn sidecar_rebuilt(&self, host_bin: &Path) -> Result<()> {
        let fresh = HostBinCache::load(host_bin)
            .with_context(|| format!("re-parsing respawned sidecar {}", host_bin.display()))?;
        let mut guard = self
            .host_cache
            .write()
            .map_err(|_| anyhow::anyhow!("host-bin cache lock poisoned"))?;
        *guard = fresh;
        Ok(())
    }

    /// The env a respawn's `cargo build` has to run with.
    ///
    /// Not cosmetic: the fat build adds [`fat_build_rustflags`] to
    /// `RUSTFLAGS` and sets a `RUSTC_WRAPPER` that captures each
    /// crate's rustc invocation. A respawn that builds WITHOUT them
    /// (a) keys a different fingerprint, so cargo recompiles the entire
    /// graph from scratch on every fallback — the cold rebuild that
    /// made respawn cost minutes rather than seconds; (b) leaves the
    /// captures stale, so the next replay re-emits the PREVIOUS
    /// source; and (c) relinks the sidecar without `-Clink-dead-code`,
    /// dropping the very symbols the next patch's stub needs to
    /// resolve. Same env, same fingerprint, same artifact shape.
    pub fn rebuild_env(&self) -> Vec<(String, String)> {
        fat_build_env(&self.idealyst_bin, &self.captures_dir)
    }

    /// Re-run the captured rustc invocation for `user_crate` with
    /// `--emit=obj`, synthesize the stub, link the dylib, and
    /// return the result + JumpTable.
    ///
    /// `user_crate` is the name of the rlib whose source has
    /// changed — typically the project's library crate
    /// (`docs`, `hello-world`, etc.). The patch dylib contains
    /// only that crate's freshly-emitted code; calls into the
    /// framework + libc are routed through the stub trampolines
    /// back to the running sidecar bin's text.
    ///
    /// `runtime_main_addr` is the running sidecar's `dlsym
    /// ("main")` value (cached by the host from the sidecar's
    /// `Hello` frame).
    pub fn build(
        &self,
        user_crate: &str,
        runtime_main_addr: u64,
        app_runtime_addr: u64,
    ) -> Result<HotPatchArtifact> {
        let t_total = std::time::Instant::now();

        let t_replay = std::time::Instant::now();
        let capture = replay::find_capture(&self.captures_dir, user_crate)
            .with_context(|| format!("loading capture for {}", user_crate))?;
        let objs = replay::run_rustc_emit_obj(&capture)
            .context("replaying rustc with --emit=obj")?;
        let replay_ms = t_replay.elapsed().as_millis();
        if objs.is_empty() {
            anyhow::bail!("rustc --emit=obj produced no object files");
        }

        let host_cache = self
            .host_cache
            .read()
            .map_err(|_| anyhow::anyhow!("host-bin cache lock poisoned"))?;

        let t_stub = std::time::Instant::now();
        // The objects as linked: references to the statics the running
        // binary already has, pointed at its storage (see `bind`).
        let (objs, bindings) = bind::bind(&objs, &host_cache, &self.target_dir.join("bound"))
            .context("binding the patch's statics to the running binary's")?;
        let stub_obj = self.target_dir.join("patch.stub.o");
        let stub_s = self.target_dir.join("patch.stub.s");
        stub::synthesize(
            &objs,
            &host_cache,
            &bindings,
            runtime_main_addr,
            stub::MissingRust::Refuse,
            &stub_s,
            &stub_obj,
        )
        .context("synthesizing stub object")?;
        let stub_ms = t_stub.elapsed().as_millis();

        let t_link = std::time::Instant::now();
        let seq = self
            .seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let out_dylib = self.target_dir.join(format!("libpatch-{}.dylib", seq));
        link::link_dylib(&objs, &stub_obj, &out_dylib)
            .context("linking patch dylib")?;
        let link_ms = t_link.elapsed().as_millis();

        let t_jt = std::time::Instant::now();
        let table =
            jumptable::build(&out_dylib, &host_cache, runtime_main_addr, app_runtime_addr)
                .context("building jump table")?;
        let jt_ms = t_jt.elapsed().as_millis();

        dev_events::global().log(
            "hotpatch",
            format!(
                "timing: rustc {}ms stub {}ms link {}ms jt {}ms (total {}ms)",
                replay_ms,
                stub_ms,
                link_ms,
                jt_ms,
                t_total.elapsed().as_millis(),
            ),
        );

        Ok(HotPatchArtifact {
            dylib: out_dylib,
            table,
        })
    }
}

pub struct HotPatchArtifact {
    pub dylib: PathBuf,
    pub table: JumpTable,
}

/// The codegen flags the fat build adds to `RUSTFLAGS`.
///
/// `-Csave-temps` keeps the `.rcgu.o` files past the link.
/// `-Clink-dead-code` stops the linker from dropping code the base
/// never calls, which a later patch may call ([`stub::MissingRust::Refuse`]).
///
/// `-Cforce-unwind-tables=no` (macOS) is there because keeping all that
/// code overflows Apple's unwind index. By default rustc asks for
/// asynchronous unwind tables, whose epilogue CFI compact unwind cannot
/// express, so nearly every function also gets a DWARF FDE in
/// `__eh_frame`. A compact unwind entry addresses that section with 24
/// bits; a fresh app's sidecar had 20 MB of it, and ld warned
/// `__eh_frame section too large (max 16MB)`. Without those tables LLVM
/// still emits unwind info for every function that can unwind, in the
/// compact form, so panics, `catch_unwind` and backtraces at call sites
/// work as before. What is given up is unwinding from an arbitrary
/// instruction, such as inside an epilogue.
///
/// macOS only: that is where the limit is, and elsewhere `.eh_frame` is
/// the only unwind information there is.
pub fn fat_build_rustflags() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["-Csave-temps=true", "-Clink-dead-code", "-Cforce-unwind-tables=no"]
    } else {
        &["-Csave-temps=true", "-Clink-dead-code"]
    }
}

/// Compute the env vars cargo needs for the initial fat build.
/// Caller adds these to the cargo invocation. `idealyst_bin` is
/// the running CLI binary's absolute path — set as
/// `RUSTC_WRAPPER` so cargo runs every per-crate rustc through
/// our capture handler.
///
/// Note we use `RUSTC_WRAPPER` rather than
/// `RUSTC_WORKSPACE_WRAPPER`: the user crate lives outside the
/// sidecar's generated workspace as a path dep, so the
/// workspace-only variant skips it. Wrapping all rustc
/// invocations is cheap (one extra fork per crate) and gives us
/// captures for every dep, which is what the per-edit replay
/// needs.
pub fn fat_build_env(idealyst_bin: &Path, captures_dir: &Path) -> Vec<(String, String)> {
    let extra_rustflags = fat_build_rustflags().join(" ");
    let existing = std::env::var("RUSTFLAGS").unwrap_or_default();
    let combined = if existing.is_empty() {
        extra_rustflags
    } else {
        format!("{} {}", existing, extra_rustflags)
    };
    vec![
        (
            "RUSTC_WRAPPER".into(),
            idealyst_bin.display().to_string(),
        ),
        (
            "IDEALYST_RUSTC_CAPTURE_DIR".into(),
            captures_dir.display().to_string(),
        ),
        // Discriminator the CLI's main() looks for to enter the
        // wrapper-mode dispatch instead of clap-parsing argv.
        ("IDEALYST_RUSTC_WRAPPER_ACTIVE".into(), "1".into()),
        ("RUSTFLAGS".into(), combined),
    ]
}
