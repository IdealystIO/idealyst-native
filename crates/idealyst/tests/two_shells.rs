//! Two shells selected for one target must fail the build, naming the
//! cause.
//!
//! Cargo features unify across a workspace, so two apps asking for
//! different shells (`terminal` and `appkit`) both get both. The facade's
//! manifest said `boot` rejected that with `compile_error!` while no such
//! arm existed; the build then failed with "`run` is defined multiple
//! times" on some pairs and silently booted one shell on others.
//!
//! A compile-fail test of a FEATURE combination cannot be a trybuild case
//! (trybuild compiles against the features this test run already has), so
//! it runs `cargo check` on the facade with the pair turned on, in the
//! same target directory as the test run so the dependency graph is
//! already checked.

use std::path::Path;
use std::process::Command;

/// Two shells that are both active on the host OS.
fn host_pair() -> &'static str {
    if cfg!(target_os = "macos") {
        "terminal,appkit"
    } else if cfg!(target_os = "linux") {
        "terminal,gtk"
    } else {
        "terminal,win32"
    }
}

fn check_with(features: &str) -> (bool, String) {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap().to_path_buf();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let out = Command::new(cargo)
        .args(["check", "--quiet", "--lib", "--manifest-path"])
        .arg(&manifest)
        .args(["--features", features])
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("spawn cargo");
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn regression_two_shells_fail_the_build_with_one_named_error() {
    let (ok, stderr) = check_with(host_pair());
    assert!(!ok, "two shells must not compile:\n{stderr}");
    assert!(
        stderr.contains("more than one idealyst shell is selected for this target"),
        "the failure must name the cause:\n{stderr}"
    );
    assert!(
        !stderr.contains("defined multiple times"),
        "the compile_error! must be the only error, not a duplicate `run` on top of it:\n{stderr}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn regression_appkit_and_gpu_together_fail_the_build() {
    let (ok, stderr) = check_with("appkit,gpu");
    assert!(!ok, "appkit + gpu must not compile:\n{stderr}");
    assert!(stderr.contains("more than one idealyst shell"), "{stderr}");
}

/// The control: one shell compiles, so the failures above are the guard
/// and not a broken build.
#[test]
fn one_shell_compiles() {
    let (ok, stderr) = check_with("terminal");
    assert!(ok, "one shell must compile:\n{stderr}");
}
