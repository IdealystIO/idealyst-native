//! `idealyst rustc-capture` — internal rustc wrapper used by runtime-server
//! hot-patch mode to capture the exact rustc command cargo runs for
//! each workspace member. On subsequent file edits the host's
//! hot-patch builder replays those captured invocations with
//! `--emit=obj` (instead of `--emit=link`) to produce `.rcgu.o`
//! files for the user crate's tip without rebuilding the
//! framework crates the bin is statically linked against.
//!
//! ## Invocation shape
//!
//! Cargo invokes the wrapper as:
//!
//! ```text
//! <wrapper> <real-rustc> <rustc-args...>
//! ```
//!
//! when `RUSTC_WORKSPACE_WRAPPER` is set. The CLI binary itself is
//! the wrapper — `main.rs` sniffs `IDEALYST_RUSTC_CAPTURE_DIR` and
//! dispatches here before clap argument parsing kicks in.
//!
//! Captures land at `<dir>/<crate-name>.<crate-type>.json`. Best-
//! effort: any failure here falls through to `exec(rustc)` so the
//! user's build still runs. The hot-patch builder noticing a
//! missing capture file is the place where errors surface, not
//! here.

use std::path::PathBuf;
use std::process::Command;

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Path to the real rustc + every arg cargo passed. The first
    /// element is rustc itself; the rest are its args.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

/// On-disk capture record. JSON for easy editing during debugging.
/// Mirror this exact shape in
/// `build-runtime-server/src/hotpatch/replay.rs` — both ends are leaf
/// consumers and a shared crate would just be a two-field struct.
#[derive(Serialize, Deserialize)]
pub struct CapturedInvocation {
    pub rustc: String,
    pub args: Vec<String>,
    pub cwd: String,
    /// Subset of env vars rustc cares about. We capture everything
    /// starting with `CARGO`, `RUST`, `IDEALYST`, plus `OUT_DIR`,
    /// `PATH`, and a few well-known build-script outputs, plus every
    /// variable in `env_deps` that is set.
    pub env: Vec<(String, String)>,
    /// The variables the crate's source reads at compile time (`env!`,
    /// `option_env!`), as rustc's dep-info lists them (`# env-dep:`).
    /// The replay runs with only `env`, so one missing there would
    /// compile as unset: an app's `option_env!("API")` fell back to its
    /// default in every hot patch. Named even when unset, so a resumed
    /// session can tell one that became set since the base.
    #[serde(default)]
    pub env_deps: Vec<String>,
}

pub fn run(args: Args) -> Result<()> {
    let mut iter = args.rest.into_iter();
    let rustc = iter
        .next()
        .ok_or_else(|| anyhow::anyhow!("rustc-capture: no rustc path supplied"))?;
    let rest: Vec<String> = iter.collect();

    // The capture is written AFTER rustc runs: the variables the crate
    // reads at compile time are only known from the dep-info it writes.
    let status = Command::new(&rustc).args(&rest).status()?;

    if let Ok(dir) = std::env::var("IDEALYST_RUSTC_CAPTURE_DIR") {
        // Cargo invokes the wrapper twice per crate sometimes
        // (e.g. the metadata pre-pass for pipelined compilation
        // and the actual link pass). We only want the LINK
        // invocation — emit=metadata only is the pipelined check
        // and would replay to a metadata-only output.
        if let Some(crate_name) = extract_crate_name(&rest) {
            if !is_metadata_only(&rest) && !is_print_only(&rest) {
                let crate_type =
                    extract_crate_type(&rest).unwrap_or_else(|| "lib".to_string());
                let key = format!("{}.{}", crate_name, crate_type);
                let out_dir = PathBuf::from(&dir);
                let _ = std::fs::create_dir_all(&out_dir);

                let cwd = std::env::current_dir()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let captured = record(rustc.clone(), rest.clone(), cwd, std::env::vars());
                if let Ok(json) = serde_json::to_string_pretty(&captured) {
                    let _ = std::fs::write(out_dir.join(format!("{key}.json")), json);
                }
            }
        }
    }

    std::process::exit(status.code().unwrap_or(1));
}

/// The capture of one rustc run that has finished: its argv, and of
/// `vars` (the environment rustc ran in) the ones [`relevant_env`] keeps
/// and the ones its dep-info says the crate read.
fn record(
    rustc: String,
    args: Vec<String>,
    cwd: String,
    vars: impl Iterator<Item = (String, String)>,
) -> CapturedInvocation {
    let env_deps = dep_info_path(&args, &cwd)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|d| env_deps(&d))
        .unwrap_or_default();
    let env = vars
        .filter(|(k, _)| relevant_env(k) || env_deps.iter().any(|d| d == k))
        .collect();
    CapturedInvocation { rustc, args, cwd, env, env_deps }
}

/// Where rustc writes the dep-info for `args`: `--emit=dep-info=<path>`,
/// or with a bare `dep-info` emit `<out-dir>/<crate-name><extra-filename>.d`
/// (cargo's form). Relative paths are from `cwd`, as rustc reads them.
fn dep_info_path(args: &[String], cwd: &str) -> Option<PathBuf> {
    let mut emits_dep_info = false;
    let mut out_dir = None;
    let mut extra = String::new();
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        let emit = if a == "--emit" { iter.next().map(String::as_str) } else { a.strip_prefix("--emit=") };
        if let Some(emit) = emit {
            for kind in emit.split(',') {
                if let Some(path) = kind.strip_prefix("dep-info=") {
                    return Some(PathBuf::from(cwd).join(path));
                }
                emits_dep_info |= kind == "dep-info";
            }
            continue;
        }
        if a == "--out-dir" {
            out_dir = iter.next().cloned();
        } else if let Some(d) = a.strip_prefix("--out-dir=") {
            out_dir = Some(d.to_string());
        }
        let codegen = if a == "-C" { iter.next().map(String::as_str) } else { a.strip_prefix("-C") };
        if let Some(e) = codegen.and_then(|c| c.strip_prefix("extra-filename=")) {
            extra = e.to_string();
        }
    }
    if !emits_dep_info {
        return None;
    }
    let name = extract_crate_name(args)?;
    Some(PathBuf::from(cwd).join(out_dir?).join(format!("{name}{extra}.d")))
}

/// The variable names of a dep-info file's `# env-dep:NAME[=value]` lines.
fn env_deps(dep_info: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in dep_info.lines() {
        let Some(dep) = line.strip_prefix("# env-dep:") else { continue };
        let name = dep.split_once('=').map_or(dep, |(n, _)| n);
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

fn extract_crate_name(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if a == "--crate-name" {
            return iter.next().cloned();
        }
        if let Some(rest) = a.strip_prefix("--crate-name=") {
            return Some(rest.to_string());
        }
    }
    None
}

fn extract_crate_type(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(a) = iter.next() {
        if a == "--crate-type" {
            return iter.next().cloned();
        }
        if let Some(rest) = a.strip_prefix("--crate-type=") {
            return Some(rest.to_string());
        }
    }
    None
}

fn is_metadata_only(args: &[String]) -> bool {
    for a in args {
        if let Some(emits) = a.strip_prefix("--emit=") {
            return emits == "metadata";
        }
    }
    false
}

fn is_print_only(args: &[String]) -> bool {
    args.iter().any(|a| a.starts_with("--print"))
}

fn relevant_env(key: &str) -> bool {
    key.starts_with("CARGO")
        || key.starts_with("RUST")
        || key.starts_with("IDEALYST")
        || matches!(
            key,
            "OUT_DIR" | "PATH" | "DYLD_LIBRARY_PATH" | "LD_LIBRARY_PATH" | "HOME"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dep_info_is_found_where_cargo_and_rustc_put_it() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let cargo = a(&[
            "--crate-name", "app", "--emit=dep-info,metadata,link", "-C", "extra-filename=-0f3a",
            "--out-dir", "/t/deps",
        ]);
        assert_eq!(dep_info_path(&cargo, "/w"), Some(PathBuf::from("/t/deps/app-0f3a.d")));
        let explicit = a(&["--crate-name", "app", "--emit=link,dep-info=out/x.d"]);
        assert_eq!(dep_info_path(&explicit, "/w"), Some(PathBuf::from("/w/out/x.d")));
        assert_eq!(dep_info_path(&a(&["--crate-name", "app", "--emit=link"]), "/w"), None);
    }

    /// Regression (#997, ade's web view): an app read its API address with
    /// `option_env!("ADE_API")`. The capture kept only `CARGO*`/`RUST*`/…
    /// variables and the replay clears the rest, so every hot patch
    /// compiled the default address. Runs the real rustc, so the dep-info
    /// it reads is rustc's own.
    #[test]
    fn regression_a_capture_keeps_the_variables_the_crate_reads() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("rustc-capture-997-{}-{n}", std::process::id()));
        std::fs::create_dir_all(dir.join("out")).unwrap();
        std::fs::write(
            dir.join("lib.rs"),
            "pub const API: Option<&str> = option_env!(\"PROBE_997_API\");\n\
             pub const NONE: Option<&str> = option_env!(\"PROBE_997_UNSET\");\n",
        )
        .unwrap();
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
        let args: Vec<String> = [
            "--crate-name", "probe", "--crate-type", "lib", "--edition", "2021", "lib.rs",
            "--emit=dep-info,metadata", "-C", "extra-filename=-997", "--out-dir", "out",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let status = Command::new(&rustc)
            .args(&args)
            .current_dir(&dir)
            .env("PROBE_997_API", "http://127.0.0.1:4047")
            .env_remove("PROBE_997_UNSET")
            .status()
            .unwrap();
        assert!(status.success());

        let vars = [
            ("PROBE_997_API".to_string(), "http://127.0.0.1:4047".to_string()),
            ("UNRELATED_SECRET".to_string(), "x".to_string()),
            ("CARGO_PKG_NAME".to_string(), "probe".to_string()),
        ];
        let got = record(rustc, args, dir.display().to_string(), vars.into_iter());
        assert_eq!(got.env_deps, vec!["PROBE_997_API".to_string(), "PROBE_997_UNSET".to_string()]);
        assert!(got.env.contains(&("PROBE_997_API".into(), "http://127.0.0.1:4047".into())));
        assert!(got.env.iter().all(|(k, _)| k != "UNRELATED_SECRET"), "only what the crate reads");
        assert!(got.env.iter().any(|(k, _)| k == "CARGO_PKG_NAME"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
