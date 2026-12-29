//! The fat build keeps every function, and must not give each one a DWARF
//! unwind entry.
//!
//! The bug this guards (#4072): `idealyst dev --runtime-server` on a fresh
//! app printed `ld: __eh_frame section too large (max 16MB) to encode dwarf
//! unwind offsets in compact unwind table`. `-Clink-dead-code` keeps the whole
//! dependency graph's code, and rustc's default asynchronous unwind tables
//! gave nearly every function of it an FDE (20 MB of `__eh_frame`).
//!
//! The warning needs a graph that large to appear, so this checks the cause
//! on a small crate built with the `RUSTFLAGS` of `fat_build_env`: ordinary
//! functions are described by compact unwind alone, and unwinding still works.
//!
//! macOS only: the limit is Apple's linker's.

#![cfg(target_os = "macos")]

use std::path::Path;
use std::process::Command;

use build_runtime_server::hotpatch::fat_build_env;
use object::{Object, ObjectSection};

/// Calls with a stack frame, and nothing that needs to unwind specially.
const PLAIN: &str = r#"
#[inline(never)]
pub fn leaf(x: u32) -> u32 {
    x.wrapping_mul(3)
}
pub fn caller(x: u32) -> u32 {
    leaf(leaf(x))
}
"#;

/// A panic through a frame that owns a value, caught further up.
const UNWINDS: &str = r#"
use std::sync::atomic::{AtomicBool, Ordering};
static DROPPED: AtomicBool = AtomicBool::new(false);
struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        DROPPED.store(true, Ordering::SeqCst);
    }
}
#[inline(never)]
fn deepest_frame() {
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    assert!(trace.contains("middle_frame"), "no caller in the backtrace:\n{trace}");
    panic!("thrown");
}
#[inline(never)]
fn middle_frame() {
    let _guard = Guard;
    deepest_frame();
}
fn main() {
    let caught = std::panic::catch_unwind(middle_frame).unwrap_err();
    assert_eq!(caught.downcast_ref::<&str>(), Some(&"thrown"));
    assert!(DROPPED.load(Ordering::SeqCst), "the unwind skipped a destructor");
}
"#;

fn fat_rustflags() -> Vec<String> {
    let env = fat_build_env(Path::new("idealyst"), Path::new("captures"));
    let (_, flags) = env.into_iter().find(|(k, _)| k == "RUSTFLAGS").expect("RUSTFLAGS");
    flags.split_whitespace().map(str::to_string).collect()
}

fn rustc(dir: &Path, source: &str, extra: &[&str]) {
    std::fs::write(dir.join("fixture.rs"), source).unwrap();
    let status = Command::new(std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into()))
        .args(["--edition=2021", "--crate-name", "fixture", "fixture.rs", "-Copt-level=0"])
        .args(fat_rustflags())
        .args(extra)
        .current_dir(dir)
        .status()
        .expect("run rustc");
    assert!(status.success(), "rustc failed");
}

#[test]
fn regression_fat_build_eh_frame_too_large_4072() {
    let dir = tempfile::tempdir().unwrap();
    rustc(dir.path(), PLAIN, &["--crate-type", "lib", "--emit=obj", "-o", "plain.o"]);
    let data = std::fs::read(dir.path().join("plain.o")).unwrap();
    let object = object::File::parse(&*data).unwrap();
    let size = |name: &str| object.section_by_name(name).map_or(0, |s| s.size());
    assert!(size("__compact_unwind") > 0, "the fixture lost its unwind info altogether");
    assert_eq!(size("__eh_frame"), 0, "ordinary functions got DWARF unwind entries");
}

#[test]
fn the_fat_build_still_unwinds_and_backtraces() {
    let dir = tempfile::tempdir().unwrap();
    rustc(dir.path(), UNWINDS, &["-o", "unwinds"]);
    let out = Command::new(dir.path().join("unwinds")).output().expect("run the fixture");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
