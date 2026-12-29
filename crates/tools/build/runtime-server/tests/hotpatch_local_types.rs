//! A native hot patch that changes the layout of a type declared inside a
//! function body does not write into storage made for the old layout.
//!
//! The bug this guards (#3990): `runtime_world` keeps prop values in a slab
//! per type, found by `TypeId`, and the page's rebuild keeps the world and
//! its slabs. rustc builds a struct's `TypeId` from its path and its field
//! names, not from the fields' types, so a patch that changed `v: u8` to
//! `v: [u8; 64]` found the old slab and wrote past the end of its buffer.
//! `hot_state` carried a `signal()` of such a type across by the same id.
//!
//! The dev loop's gate now rebuilds on an edit to a type written in a body
//! (`runtime_macros_parse::shape_of`; its tests show that, and that other
//! edits of the same body still patch). This test hands the builder such an
//! edit directly, as one the gate can't see would arrive (a type a macro
//! expands to), and checks the kernel's own guard in a real process: a base
//! binary, a patch built by `HotPatchBuilder::build`, `dlopen`.
//!
//! It also pins the premise, that the two layouts share a `TypeId`. Context
//! lookup (`provide` / `inject`) goes by `TypeId` alone and has no guard of
//! its own; it is safe because of the gate, for the same reason.
//!
//! macOS on Apple silicon only: that is the one target the native patch
//! builder links for (`hotpatch::link`).

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use build_runtime_server::hotpatch::{fat_build_rustflags, CapturedInvocation, HotPatchBuilder};

const BASE: &str = r#"
use std::alloc::{GlobalAlloc, Layout, System};
use std::any::TypeId;
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::BufRead;
use std::sync::atomic::{AtomicUsize, Ordering};

use runtime_world::{collect_owned, hot_state, signal, stored, World};

// Every heap block is followed by RED bytes of 0xA5, checked when it is
// freed or grown, so a write past a block's end is counted instead of
// landing in a neighbour that may or may not notice.
const RED: usize = 1024;
struct Guarded;
static OVERRUN: AtomicUsize = AtomicUsize::new(0);
fn padded(l: Layout) -> Layout {
    Layout::from_size_align(l.size() + RED, l.align()).unwrap()
}
unsafe impl GlobalAlloc for Guarded {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(padded(l));
        if !p.is_null() {
            p.add(l.size()).write_bytes(0xA5, RED);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let hit = (0..RED).filter(|i| *p.add(l.size() + i) != 0xA5).count();
        OVERRUN.fetch_add(hit, Ordering::SeqCst);
        System.dealloc(p, padded(l))
    }
}
#[global_allocator]
static ALLOC: Guarded = Guarded;

// The page's world, which a rebuild keeps.
thread_local! {
    static WORLD: RefCell<Option<World>> = RefCell::new(Some(World::new()));
}
fn in_world<R>(f: impl FnOnce() -> R) -> R {
    WORLD.with(|w| w.borrow().as_ref().unwrap().enter(f))
}

/// One build of a component that makes four prop values of a local type,
/// reads them back and frees them with its scope. How many read back right.
#[no_mangle]
#[inline(never)]
pub extern "C" fn build_rows() -> usize {
    struct Row { v: u8 }
    in_world(|| {
        let (rows, owned) = collect_owned(|| (0..4u8).map(|i| stored(Row { v: i })).collect::<Vec<_>>());
        let good = rows.iter().enumerate().filter(|(i, r)| r.read(|r| r.v == *i as u8)).count();
        drop(owned);
        good
    })
}

/// A component's `signal(Form { .. })`: the value it starts from, and the
/// low half of `Form`'s `TypeId`.
#[no_mangle]
#[inline(never)]
pub extern "C" fn build_form(id: &mut u64) -> u64 {
    #[derive(PartialEq)]
    struct Form { width: u32 }
    *id = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        TypeId::of::<Form>().hash(&mut h);
        h.finish()
    };
    in_world(|| signal(Form { width: 320 }).with(|f| f.width as u64))
}

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

fn main() {
    println!("base-rows={}", build_rows());
    let mut base_id = 0;
    hot_state::arm();
    println!("base-form={}", build_form(&mut base_id));
    // RTLD_DEFAULT is (void*)-2 on Darwin.
    let main_addr = unsafe { dlsym(-2isize as *mut c_void, c"main".as_ptr()) } as usize;
    println!("main={main_addr:x}");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).unwrap();
    let path = CString::new(line.trim()).unwrap();
    unsafe {
        // RTLD_NOW | RTLD_LOCAL
        let handle = dlopen(path.as_ptr(), 0x2 | 0x4);
        if handle.is_null() {
            println!("dlopen failed: {}", CStr::from_ptr(dlerror()).to_string_lossy());
            return;
        }
        let rows: extern "C" fn() -> usize = std::mem::transmute(dlsym(handle, c"build_rows".as_ptr()));
        let form: extern "C" fn(&mut u64) -> u64 = std::mem::transmute(dlsym(handle, c"build_form".as_ptr()));

        // The rebuild: carry the signals, run the patched bodies.
        let carried = hot_state::harvest();
        hot_state::seed(carried);
        hot_state::arm();
        let mut patched_id = 0;
        println!("patched-form={}", form(&mut patched_id));
        hot_state::disarm();
        println!("same-type-id={}", base_id == patched_id);
        println!("patched-rows={}", rows());
        // Frees the slabs, which checks what follows their buffers.
        WORLD.with(|w| drop(w.borrow_mut().take()));
        println!("overrun={}", OVERRUN.load(Ordering::SeqCst));
    }
}
"#;

/// The active toolchain's `rustc`, by absolute path: a replay runs with the
/// captured environment only, which here is empty.
fn rustc() -> String {
    let out = Command::new("rustc").args(["--print", "sysroot"]).output().expect("run rustc");
    let sysroot = String::from_utf8(out.stdout).unwrap();
    Path::new(sysroot.trim()).join("bin/rustc").display().to_string()
}

/// `runtime-world` with `hot-reload`, built into `dir`: the directory of its
/// rlibs, and its own. A build of its own rather than a dev-dependency,
/// which would turn the feature on for every crate tested with this one.
fn build_world(dir: &Path, rustc: &str) -> (PathBuf, PathBuf) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..").canonicalize().unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"world-deps\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n\
             [dependencies]\nruntime-world = {{ path = {:?}, features = [\"hot-reload\"] }}\n",
            repo.join("crates/runtime/world")
        ),
    )
    .unwrap();
    // From the repo, whose cargo config names the registry its manifests use.
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--quiet", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(dir.join("target"))
        .env("RUSTC", rustc)
        .current_dir(&repo)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building runtime-world failed");
    let deps = dir.join("target/debug/deps");
    let rlib = std::fs::read_dir(&deps)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("libruntime_world-") && name.ends_with(".rlib")
        })
        .expect("runtime-world's rlib");
    (deps, rlib)
}

/// Build the base, start it, patch it with `edits` applied, and return
/// everything it printed.
fn patch_with(dir: &Path, rustc: &str, (deps, world): &(PathBuf, PathBuf), edits: &[(&str, &str)]) -> String {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), BASE).unwrap();
    // The dev profile's opt-level, and the fat build's flags.
    let args: Vec<String> = [
        "--crate-name", "probe", "--edition=2021", "src/main.rs", "--crate-type", "bin", "--emit=link",
        "-C", "opt-level=z", "-C", "debuginfo=0", "-C", "metadata=hotpatchlocaltypes",
    ]
    .iter()
    .chain(fat_build_rustflags())
    .map(|s| s.to_string())
    .chain([
        "-L".into(),
        format!("dependency={}", deps.display()),
        "--extern".into(),
        format!("runtime_world={}", world.display()),
        "--out-dir".into(),
        dir.join("deps").display().to_string(),
    ])
    .collect();
    let status = Command::new(rustc).args(&args).current_dir(dir).status().expect("run rustc");
    assert!(status.success(), "the base build failed");
    let host_bin = dir.join("deps/probe");

    let captures = dir.join("captures");
    std::fs::create_dir_all(&captures).unwrap();
    let capture = CapturedInvocation {
        rustc: rustc.to_string(),
        args,
        cwd: dir.display().to_string(),
        env: Vec::new(),
        env_deps: Vec::new(),
    };
    std::fs::write(captures.join("probe.bin.json"), serde_json::to_vec(&capture).unwrap()).unwrap();

    let mut child =
        Command::new(&host_bin).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("spawn the base binary");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut log = String::new();
    let main_addr = loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0, "the base stopped early:\n{log}");
        log.push_str(&line);
        if let Some(addr) = line.trim().strip_prefix("main=") {
            break u64::from_str_radix(addr, 16).unwrap();
        }
    };

    let mut edited = BASE.to_string();
    for (from, to) in edits {
        assert!(edited.contains(from), "the fixture does not contain {from}");
        edited = edited.replace(from, to);
    }
    std::fs::write(dir.join("src/main.rs"), edited).unwrap();
    let patch = HotPatchBuilder::new(captures, &host_bin, dir.join("patches"), PathBuf::from("idealyst"))
        .expect("parse the base binary")
        .build("probe", main_addr, 0);
    let patch = match patch {
        Ok(p) => p,
        Err(e) => {
            let _ = child.kill();
            panic!("building the patch failed: {e:#}");
        }
    };
    writeln!(child.stdin.take().unwrap(), "{}", patch.dylib.display()).unwrap();
    for line in out.lines() {
        log.push_str(&line.unwrap());
        log.push('\n');
    }
    let status = child.wait().unwrap();
    assert!(status.success(), "the patched process ended with {status}:\n{log}");
    log
}

#[test]
fn regression_hot_patch_of_a_local_types_layout_leaves_old_storage_alone_3990() {
    let dir = tempfile::tempdir().unwrap();
    let rustc = rustc();
    let world = build_world(&dir.path().join("world"), &rustc);

    // A body edit that moves no layout: the signal's value is carried.
    let log = patch_with(&dir.path().join("body"), &rustc, &world, &[("Form { width: 320 }", "Form { width: 7 }")]);
    for line in ["base-form=320", "same-type-id=true", "patched-form=320", "patched-rows=4", "overrun=0"] {
        assert!(log.lines().any(|l| l == line), "a body edit: expected {line} in\n{log}");
    }

    // Both local types change layout under an unchanged `TypeId`.
    let log = patch_with(
        &dir.path().join("layout"),
        &rustc,
        &world,
        &[
            ("struct Row { v: u8 }", "struct Row { v: [u8; 64] }"),
            ("Row { v: i }", "Row { v: [i; 64] }"),
            ("r.v == *i as u8", "r.v == [*i as u8; 64]"),
            ("struct Form { width: u32 }", "struct Form { width: u64 }"),
            ("Form { width: 320 }", "Form { width: 7 }"),
        ],
    );
    assert!(log.contains("same-type-id=true\n"), "rustc now tells the two layouts apart, so this proves nothing:\n{log}");
    assert!(log.contains("overrun=0\n"), "the patch wrote past the old layout's slab:\n{log}");
    assert!(log.contains("patched-rows=4\n"), "the patched rows read back wrong:\n{log}");
    assert!(log.contains("patched-form=7\n"), "a signal of the old layout was carried into the new one:\n{log}");
}
