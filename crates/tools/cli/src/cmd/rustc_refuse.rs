//! The rustc wrapper `idealyst dev` gives the full-stack server's `cargo
//! run`, so that run starts the binary the session's watcher built and
//! never compiles one of its own.
//!
//! ## Why
//!
//! The session builds the server with `cargo build` (its watcher), then
//! starts it with `cargo run` for the environment cargo gives a run (see
//! `cmd::run_linked`). Between the two the tree can move: in a shared
//! checkout another agent saves at any moment. `cargo run` then compiles
//! the tree as it stands — a second, slow build of the server with its
//! port closed, racing the watcher's own build of the same save in the
//! same target dir, and failing outright when the save is half done
//! (`could not compile`, exit 101). The server it should have started was
//! already built.
//!
//! With this wrapper as `RUSTC_WRAPPER`, a `cargo run` that finds the
//! server fresh never invokes rustc to compile (cargo's probes of rustc
//! still pass through), and one that would compile stops at the first
//! unit with [`REFUSED`] instead. The session then rebuilds the server
//! through its watcher and starts it again. A wrapper is not part of
//! cargo's fingerprint, so setting it on the run and not the build does
//! not itself make cargo recompile.
//!
//! ## Invocation shape
//!
//! `<idealyst> <rustc> <args…>`, as for any `RUSTC_WRAPPER`. `main.rs`
//! routes here on [`ENV`] before clap sees argv.

use std::process::Command;

use anyhow::{Context, Result};

/// Set on the server's `cargo run` (with `RUSTC_WRAPPER` naming this
/// binary): the run may not compile.
pub const ENV: &str = "IDEALYST_RUSTC_REFUSE_COMPILE";

/// What a refused compile prints, ahead of the crate it would have
/// compiled. The dev session reads it back from the server's output to
/// tell a refusal from a server that exited.
pub const REFUSED: &str = "idealyst: the server's sources changed since the session built it; not compiling";

pub fn run(argv: Vec<String>) -> Result<()> {
    let mut argv = argv.into_iter();
    let rustc = argv.next().context("rustc wrapper: no rustc given")?;
    let args: Vec<String> = argv.collect();
    if compiles(&args) {
        eprintln!("{REFUSED} `{}`", crate_name(&args).unwrap_or("?"));
        std::process::exit(1);
    }
    let mut cmd = Command::new(&rustc);
    cmd.args(&args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        Err(err).with_context(|| format!("exec {rustc}"))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().with_context(|| format!("run {rustc}"))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// Whether a rustc invocation compiles a unit: every compile cargo runs
/// names its outputs with `--emit`; its probes of the compiler (`-vV`,
/// `--print …` on `-`) do not.
pub fn compiles(args: &[String]) -> bool {
    args.iter().any(|a| a == "--emit" || a.starts_with("--emit="))
}

fn crate_name(args: &[String]) -> Option<&str> {
    let at = args.iter().position(|a| a == "--crate-name")?;
    args.get(at + 1).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn cargos_probes_of_rustc_pass_through() {
        assert!(!compiles(&v(&["-vV"])));
        assert!(!compiles(&v(&[
            "-", "--crate-name", "___", "--print=file-names", "--crate-type", "bin", "--crate-type", "lib",
        ])));
        assert!(!compiles(&v(&["-", "--print=cfg", "--print=sysroot"])));
    }

    #[test]
    fn a_unit_compile_is_refused() {
        let lib = v(&[
            "--crate-name", "server_kit", "--edition=2021", "src/lib.rs", "--crate-type", "lib",
            "--emit=dep-info,metadata,link",
        ]);
        assert!(compiles(&lib));
        assert_eq!(crate_name(&lib), Some("server_kit"));
        assert!(compiles(&v(&["--crate-name", "build_script_build", "build.rs", "--emit", "link"])));
    }
}
