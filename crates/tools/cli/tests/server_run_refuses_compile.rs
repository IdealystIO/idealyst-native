//! Regression (LumiTask #87, #275): the full-stack server's `cargo run`
//! starts the binary `idealyst dev` built and never compiles one of its
//! own.
//!
//! In a shared checkout the tree moved between the session's server build
//! and its `cargo run`, and `cargo run` compiled the tree as it then stood
//! — a second build of the whole server with its port closed, and an exit
//! 101 when another agent's save was half done. Under the session's
//! runner the run gets the CLI as its rustc wrapper with
//! `IDEALYST_RUSTC_REFUSE_COMPILE` set (`cmd::rustc_refuse`): a fresh
//! server starts, a stale one stops at the first unit with the refusal,
//! and the server's own environment carries neither variable.
//!
//! Drives real cargo over a one-file crate with no dependencies.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// `cmd::rustc_refuse::REFUSED`, which the dev session matches on.
const REFUSED: &str = "idealyst: the server's sources changed since the session built it; not compiling";
const ENV: &str = "IDEALYST_RUSTC_REFUSE_COMPILE";

fn idealyst() -> &'static str {
    env!("CARGO_BIN_EXE_idealyst")
}

fn host() -> String {
    let out = Command::new("rustc").arg("-vV").output().expect("rustc -vV");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        .expect("a host line")
}

fn main_rs(version: &str) -> String {
    format!(
        r#"fn main() {{
    println!("server {version}");
    println!("refuse={{:?}}", std::env::var("{ENV}").ok());
    println!("wrapper={{:?}}", std::env::var("RUSTC_WRAPPER").ok());
}}
"#
    )
}

fn project(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"srv\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/main.rs"), main_rs("v1")).unwrap();
}

fn cargo(dir: &Path, target: &Path, verb: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.arg(verb)
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(target)
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove(ENV);
    cmd
}

/// The server's `cargo run` as `idealyst dev` starts it: its runner, and
/// (`refuse`) the refusing wrapper.
fn run(dir: &Path, target: &Path, refuse: bool) -> Output {
    let runner = format!(
        "target.{}.runner = [{}, \"run-linked\"]",
        host(),
        serde_json::to_string(idealyst()).unwrap()
    );
    let mut cmd = cargo(dir, target, "run");
    cmd.arg("--config").arg(runner);
    if refuse {
        cmd.env("RUSTC_WRAPPER", idealyst()).env(ENV, "1");
    }
    cmd.output().expect("cargo run")
}

fn text(out: &[u8]) -> String {
    String::from_utf8_lossy(out).into_owned()
}

#[test]
fn regression_server_cargo_run_starts_the_built_binary_and_refuses_to_compile() {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("server_run_refuses_compile");
    let dir = root.join("srv");
    let target = root.join("target");
    project(&dir);

    let built = cargo(&dir, &target, "build").output().expect("cargo build");
    assert!(built.status.success(), "{}", text(&built.stderr));

    // Fresh: it starts, and the server sees neither variable.
    let fresh = run(&dir, &target, true);
    let stdout = text(&fresh.stdout);
    assert!(fresh.status.success(), "{}", text(&fresh.stderr));
    assert!(stdout.contains("server v1"), "{stdout}");
    assert!(stdout.contains("refuse=None"), "the refusal reached the server: {stdout}");
    assert!(stdout.contains("wrapper=None"), "the wrapper reached the server: {stdout}");

    // The tree moves after the build: the run stops instead of compiling.
    std::fs::write(dir.join("src/main.rs"), main_rs("v2")).unwrap();
    let file = std::fs::File::options().write(true).open(dir.join("src/main.rs")).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    drop(file);
    let stale = run(&dir, &target, true);
    let stderr = text(&stale.stderr);
    assert!(!stale.status.success(), "a stale server ran: {}", text(&stale.stdout));
    assert!(stderr.contains(&format!("{REFUSED} `srv`")), "{stderr}");
    assert!(!text(&stale.stdout).contains("server v"), "no server started: {}", text(&stale.stdout));

    // The same run without the refusal is what compiled before.
    let compiled = run(&dir, &target, false);
    assert!(compiled.status.success(), "{}", text(&compiled.stderr));
    assert!(text(&compiled.stdout).contains("server v2"), "{}", text(&compiled.stdout));
}
