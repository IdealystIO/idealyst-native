//! `idealyst init` against folders that already hold files. Runs the built
//! binary in temp directories.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn init(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_idealyst"))
        .args(["init", "--name", "my-app"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run idealyst init")
}

fn put(dir: &Path, rel: &str, body: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Every file under `dir`, by relative path, so a test can assert that a
/// refused run changed and created nothing.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                out.insert(rel, Vec::new());
                walk(root, &path, out);
            } else {
                out.insert(rel, fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Returns the refusal's message.
fn assert_refused(dir: &Path, args: &[&str], listed: &[&str]) -> String {
    let before = snapshot(dir);
    let out = init(dir, args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "init {args:?} must refuse:\n{stderr}");
    for rel in listed {
        assert!(
            stderr.lines().any(|l| l.trim().starts_with(rel)),
            "`{rel}` must be listed:\n{stderr}"
        );
    }
    assert_eq!(before, snapshot(dir), "a refused init must write nothing");
    stderr.into_owned()
}

/// The overwrite check listed a hand-kept subset of what the scaffold
/// writes, so `src/main.rs` and most of the other files were replaced
/// without `--force`.
#[test]
fn regression_init_does_not_overwrite_existing_files_4073() {
    // Each file alone, so one listed file can't hide an unchecked one.
    for rel in [
        "src/main.rs",
        "src/app.rs",
        "src/components/page.rs",
        "dev.toml",
        ".mcp.json",
        ".cargo/config.toml",
        "fonts/Inter-Regular.ttf",
        "Cargo.toml",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), rel, "mine");
        let stderr = assert_refused(dir.path(), &[], &[rel]);
        assert!(stderr.contains("--force"), "must say how to proceed:\n{stderr}");
    }

    // All of them at once: every one is named.
    let dir = tempfile::tempdir().unwrap();
    let all = ["Cargo.toml", "src/main.rs", "src/brand.rs", ".mcp.json"];
    for rel in all {
        put(dir.path(), rel, "mine");
    }
    assert_refused(dir.path(), &[], &all);
}

#[test]
fn regression_init_lib_does_not_overwrite_existing_files_4073() {
    for rel in ["src/android.rs", ".cargo/config.toml"] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), rel, "mine");
        assert_refused(dir.path(), &["--lib"], &[rel]);
    }
}

#[test]
fn init_force_overwrites_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "src/main.rs", "mine");
    put(dir.path(), "notes.txt", "keep");
    let out = init(dir.path(), &["--force"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let main_rs = fs::read_to_string(dir.path().join("src/main.rs")).unwrap();
    assert!(main_rs.contains("idealyst::entry!(my_app);"), "{main_rs}");
    assert_eq!(fs::read_to_string(dir.path().join("notes.txt")).unwrap(), "keep");
}

#[test]
fn init_allows_unrelated_files_and_leaves_them_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mine = ["README.md", "src/mine.rs", ".cargo/audit.toml", "fonts/Mine.ttf"];
    for rel in mine {
        put(dir.path(), rel, "keep");
    }
    let out = init(dir.path(), &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    for rel in mine {
        assert_eq!(fs::read_to_string(dir.path().join(rel)).unwrap(), "keep", "{rel}");
    }
    assert!(dir.path().join("src/main.rs").is_file());
}

/// A path the scaffold can't write fails partway through unless it is
/// found before the first write. `--force` does not replace directories.
#[test]
fn regression_init_blocked_paths_write_nothing_4073() {
    for args in [&[][..], &["--force"]] {
        // A file where a directory has to be.
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "fonts", "mine");
        assert_refused(dir.path(), args, &["fonts"]);

        // A directory where a file has to be.
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src/main.rs")).unwrap();
        assert_refused(dir.path(), args, &["src/main.rs"]);
    }

    // A read-only file, which `--force` would reach after writing others.
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "dev.toml", "mine");
    let path = dir.path().join("dev.toml");
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&path, perms).unwrap();
    assert_refused(dir.path(), &["--force"], &["dev.toml"]);
}

/// `Path::exists` is false for a dangling symlink, and writing through one
/// creates its target, which may be outside the folder.
#[cfg(unix)]
#[test]
fn regression_init_does_not_write_through_a_dangling_symlink_4073() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("elsewhere.toml");
    std::os::unix::fs::symlink(&target, dir.path().join("dev.toml")).unwrap();
    let out = init(dir.path(), &[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("dev.toml"), "{stderr}");
    assert!(!target.exists(), "wrote through the symlink");
}
