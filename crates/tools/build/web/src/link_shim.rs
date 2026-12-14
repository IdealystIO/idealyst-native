//! The wasm linker shim that keeps an app's component table from pinning
//! components its plugins may not use.
//!
//! On wasm32 each registration bundles reach (`runtime_vocabulary::remote::
//! table`) is an exported function, and rustc asks the linker to export
//! every one (`--export <name>`). An export is a root: LLD's
//! `--gc-sections` keeps it and everything it reaches, which for an app
//! component is its whole build path. Dropping the exports after the link
//! is too late: each entry's function pointers already sit in the module's
//! function table, and no pass after the link can tell those apart from
//! pointers the app calls through (measured: a table naming 3 of idea-ui's
//! 67 components and the exports dropped afterwards shrank the release
//! wasm by 1%, from 5.82 to 5.78 MB).
//!
//! So when the app names its `plugin_components`
//! ([`super::remote_table`]), cargo links through this shim: rustc runs
//! the `idealyst` binary under the name `rust-lld`
//! (`CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER`), and [`run_if_invoked`]
//! takes the registration names out of the `--export` arguments, writes
//! them to a file for the build, and runs the toolchain's real `rust-lld`
//! with the rest. Nothing exports a registration any more; the generated
//! table, which `main` calls, references the ones it names, so those are
//! linked and the rest are dropped by `--gc-sections` like any dead code.
//!
//! Only the app's own link is changed ([`OUTPUT_ENV`]): a bundle a build
//! script links for wasm32 inherits the linker setting and passes through
//! untouched.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use super::remote_table::TABLE_PREFIX;

/// The real linker the shim runs (the toolchain's `rust-lld`). Its
/// presence is what tells the `idealyst` binary it was started as the
/// linker.
pub const LLD_ENV: &str = "IDEALYST_LINK_SHIM_LLD";
/// The bin crate (as rustc names it, `my_app`) whose link the shim changes.
/// rustc writes the module as `deps/<crate>-<hash>.wasm` and cargo copies it
/// up afterwards, so the link is recognised by the output's file name, not
/// its path.
pub const OUTPUT_ENV: &str = "IDEALYST_LINK_SHIM_CRATE";
/// Where the shim writes the registration names it took out, one per line.
pub const SEEN_ENV: &str = "IDEALYST_LINK_SHIM_SEEN";
/// The variable cargo reads the wasm32 linker from.
pub const LINKER_ENV: &str = "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER";

/// The shim's file name. rustc picks the linker's flavor from its name, and
/// `rust-lld` is the one it uses for wasm32 by default, so the arguments it
/// passes are the ones the real `rust-lld` expects (`-flavor wasm …`).
fn shim_name() -> &'static str {
    if cfg!(windows) { "rust-lld.exe" } else { "rust-lld" }
}

/// Run as the linker when this process was started as one: returns the
/// exit code to exit with, or `None` for an ordinary `idealyst` run. Call it
/// first thing in `main`.
pub fn run_if_invoked() -> Option<i32> {
    let lld = std::env::var_os(LLD_ENV)?;
    let mut args = std::env::args_os();
    let argv0 = PathBuf::from(args.next()?);
    if argv0.file_name().and_then(|n| n.to_str()) != Some(shim_name()) {
        return None;
    }
    let args: Vec<OsString> = args.collect();
    Some(match link(Path::new(&lld), args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("idealyst link shim: {e:#}");
            1
        }
    })
}

fn link(lld: &Path, args: Vec<OsString>) -> Result<i32> {
    let krate = std::env::var(OUTPUT_ENV).ok();
    let seen = std::env::var_os(SEEN_ENV).map(PathBuf::from);
    let args = match (krate, seen) {
        (Some(krate), Some(seen)) if links(&args, &krate)? => {
            let (kept, names) = take_registrations(args)?;
            fs::write(&seen, names.iter().map(|n| format!("{n}\n")).collect::<String>())
                .with_context(|| format!("write {}", seen.display()))?;
            kept
        }
        _ => args,
    };
    let status = Command::new(lld).args(&args).status().with_context(|| format!("run {}", lld.display()))?;
    Ok(status.code().unwrap_or(1))
}

/// Whether this link writes bin crate `krate`'s module (`-o
/// …/<krate>-<hash>.wasm`, or `<krate>.wasm`).
fn links(args: &[OsString], krate: &str) -> Result<bool> {
    let lines = expanded(args)?;
    Ok(lines.windows(2).any(|w| w[0] == "-o" && is_module_of(Path::new(&w[1]), krate)))
}

/// Whether `path` is a module rustc links for bin crate `krate`.
pub fn is_module_of(path: &Path, krate: &str) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { return false };
    path.extension().is_some_and(|e| e == "wasm")
        && stem.strip_prefix(krate).is_some_and(|rest| rest.is_empty() || (rest.starts_with('-') && rest[1..].chars().all(|c| c.is_ascii_hexdigit())))
}

/// The arguments as rustc passed them, with each `@file` response file's
/// lines in its place (rustc writes one when the command line is too long,
/// one argument per line). Only read to find `-o`; names here never need
/// unescaping.
fn expanded(args: &[OsString]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for a in args {
        let a = a.to_string_lossy();
        match a.strip_prefix('@') {
            Some(file) => out.extend(response_lines(Path::new(file))?),
            None => out.push(a.into_owned()),
        }
    }
    Ok(out)
}

fn response_lines(file: &Path) -> Result<Vec<String>> {
    Ok(fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?.lines().map(str::to_string).collect())
}

/// `args` without each `--export <registration>` (or `--export=<…>`), and
/// the registration names taken out. A response file is rewritten beside
/// itself without them.
fn take_registrations(args: Vec<OsString>) -> Result<(Vec<OsString>, Vec<String>)> {
    let mut names = Vec::new();
    let mut plain = Vec::with_capacity(args.len());
    for a in args {
        let s = a.to_string_lossy().into_owned();
        match s.strip_prefix('@') {
            Some(file) => {
                let rest = filter(response_lines(Path::new(file))?, &mut names);
                let rewritten = format!("{file}.idealyst");
                fs::write(&rewritten, rest.iter().map(|l| format!("{l}\n")).collect::<String>())
                    .with_context(|| format!("write {rewritten}"))?;
                plain.push(format!("@{rewritten}"));
            }
            None => plain.push(s),
        }
    }
    let kept = filter(plain, &mut names).into_iter().map(OsString::from).collect();
    Ok((kept, names))
}

/// `args` without the registration exports, which go to `names`.
fn filter(args: Vec<String>, names: &mut Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--export" && args.get(i + 1).is_some_and(|n| n.starts_with(TABLE_PREFIX)) {
            names.push(args[i + 1].clone());
            i += 2;
            continue;
        }
        if let Some(n) = a.strip_prefix("--export=").filter(|n| n.starts_with(TABLE_PREFIX)) {
            names.push(n.to_string());
            i += 1;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    out
}

/// The variables a cargo build sets to link through the shim: the linker
/// (the shim, made in `dir`), the real `rust-lld` of `toolchain` (`None`:
/// the project's default), which bin crate's link to change and where its
/// registration names go.
pub fn env(dir: &Path, project_dir: &Path, toolchain: Option<&str>, krate: &str, seen: &Path) -> Result<Vec<(&'static str, OsString)>> {
    if let Some(user) = std::env::var_os(LINKER_ENV) {
        bail!(
            "{LINKER_ENV} is set ({}), and `plugin_components` links the app's wasm through \
             idealyst's own linker shim: unset it, or remove `plugin_components`",
            PathBuf::from(user).display()
        );
    }
    let shim = make_shim(dir)?;
    let lld = toolchain_lld(project_dir, toolchain)?;
    Ok(vec![
        (LINKER_ENV, shim.into_os_string()),
        (LLD_ENV, lld.into_os_string()),
        (OUTPUT_ENV, OsString::from(krate)),
        (SEEN_ENV, seen.as_os_str().to_owned()),
    ])
}

/// `dir/rust-lld`, the running `idealyst` binary under the linker's name: a
/// symlink on unix, a hard link (or a copy) on Windows. Its path is stable,
/// so cargo, which fingerprints the linker's path, rebuilds only the first
/// time an app turns `plugin_components` on.
fn make_shim(dir: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe().context("find the running idealyst binary")?;
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let shim = dir.join(shim_name());
    #[cfg(unix)]
    {
        if fs::read_link(&shim).ok().as_deref() != Some(exe.as_path()) {
            let _ = fs::remove_file(&shim);
            std::os::unix::fs::symlink(&exe, &shim).with_context(|| format!("link {}", shim.display()))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = fs::remove_file(&shim);
        if fs::hard_link(&exe, &shim).is_err() {
            fs::copy(&exe, &shim).with_context(|| format!("copy {} to {}", exe.display(), shim.display()))?;
        }
    }
    Ok(shim)
}

/// The `rust-lld` of the toolchain cargo builds with, from `project_dir`
/// (where a `rust-toolchain.toml` applies).
fn toolchain_lld(project_dir: &Path, toolchain: Option<&str>) -> Result<PathBuf> {
    let rustc = |args: &[&str]| -> Result<String> {
        let mut cmd = Command::new("rustc");
        if let Some(t) = toolchain {
            cmd.arg(format!("+{t}"));
        }
        let out = cmd.args(args).current_dir(project_dir).output().context("run rustc to find its rust-lld")?;
        if !out.status.success() {
            bail!("`rustc {}` exited with {}", args.join(" "), out.status);
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let sysroot = PathBuf::from(rustc(&["--print", "sysroot"])?.trim());
    let host = rustc(&["-vV"])?
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        .context("`rustc -vV` printed no host triple")?;
    let lld = sysroot.join("lib/rustlib").join(host).join("bin").join(shim_name());
    if !lld.is_file() {
        bail!("no rust-lld at {}: the toolchain links wasm32 with it", lld.display());
    }
    Ok(lld)
}

/// The registration names the shim wrote for the last link, `None` when it
/// wrote none (the module was linked before the shim was in use).
pub fn read_seen(seen: &Path) -> Option<Vec<String>> {
    Some(fs::read_to_string(seen).ok()?.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn registration_exports_are_taken_out_and_every_other_argument_stays() {
        let card = "__idealyst_table_component__00112233aabbccdd__idea_ui::components::card::Card";
        let key = "__idealyst_table_keyed__00112233aabbccdd__idea_ui::key";
        let args = strings(&["-flavor", "wasm", "--export", "main", "--export", card, &format!("--export={key}"), "-o", "app.wasm"]);
        let mut names = Vec::new();
        let kept = filter(args, &mut names);
        assert_eq!(kept, strings(&["-flavor", "wasm", "--export", "main", "-o", "app.wasm"]));
        assert_eq!(names, [card, key]);
    }

    #[test]
    fn a_response_file_is_rewritten_without_them() {
        let dir = tempfile::tempdir().unwrap();
        let rsp = dir.path().join("linker-arguments");
        let card = "__idealyst_table_component__00112233aabbccdd__app::Card";
        fs::write(&rsp, format!("-flavor\nwasm\n--export\n{card}\n--export\nmain\n-o\n/t/deps/app-0a1b.wasm\n")).unwrap();
        let args = vec![OsString::from(format!("@{}", rsp.display()))];
        assert!(links(&args, "app").unwrap(), "-o is read from the response file");
        assert!(!links(&args, "bundle").unwrap());
        let (kept, names) = take_registrations(args).unwrap();
        assert_eq!(names, [card]);
        let rewritten = kept[0].to_string_lossy().strip_prefix('@').unwrap().to_string();
        assert_eq!(fs::read_to_string(rewritten).unwrap(), "-flavor\nwasm\n--export\nmain\n-o\n/t/deps/app-0a1b.wasm\n");
    }

    /// rustc writes the bin's module as `deps/<crate>-<hash>.wasm` (cargo
    /// copies it up afterwards): the shim first matched the copied-up path
    /// and so never changed the app's link.
    #[test]
    fn regression_the_apps_link_is_recognised_by_rustcs_own_output_name() {
        let args: Vec<OsString> =
            ["-o", "/t/wasm32-unknown-unknown/release/deps/plugin_host-397f8dd700af4740.wasm"].iter().map(OsString::from).collect();
        assert!(links(&args, "plugin_host").unwrap());
        assert!(is_module_of(Path::new("/t/plugin_host.wasm"), "plugin_host"));
        assert!(!is_module_of(Path::new("/t/deps/plugin_host_limited-397f.wasm"), "plugin_host"), "another crate");
        assert!(!is_module_of(Path::new("/t/deps/libplugin_host-397f.rlib"), "plugin_host"));
        let guest: Vec<OsString> = ["--export", "kg_bump", "-o", "/t/out/spike_kernelguest.wasm"].iter().map(OsString::from).collect();
        assert!(!links(&guest, "plugin_host").unwrap(), "a build script's bundle passes through");
    }

    #[test]
    fn seen_names_are_read_back_line_by_line() {
        let dir = tempfile::tempdir().unwrap();
        let seen = dir.path().join("app.registrations");
        assert_eq!(read_seen(&seen), None, "no file: the shim never ran");
        fs::write(&seen, "a\nb\n").unwrap();
        assert_eq!(read_seen(&seen).unwrap(), ["a", "b"]);
    }
}
