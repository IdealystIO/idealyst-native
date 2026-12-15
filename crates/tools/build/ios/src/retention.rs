//! Lifetime of CLI-owned builds. Cargo unlocks before packaging and launch,
//! so hold a shared lease through the command (including idle dev sessions).
use crate::target_gc::{BuildSpec, CargoBuildLocks, RECORDS_DIR};
use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FAMILIES: &[&[&str]] = &[
    &["ios/wrapper", "ios-gpu/wrapper"],
    &[
        "android/wrapper",
        "android-gpu/wrapper",
        "android-runtime-server/wrapper",
    ],
    &["macos", "macos-gpu", "macos-runtime-server"],
    &["sim", "sim-runtime-server"],
    &["terminal", "terminal-runtime-server"],
    &["windows"],
    &["linux"],
    &["ssr/wrapper"],
    &["gpu-test"],
];
const LEASE: &str = ".idealyst-use";
const OWNER: &str = ".idealyst-test-owner";
static ACTIVE: Mutex<Option<State>> = Mutex::new(None);

struct State {
    keep: bool,
    leases: HashMap<PathBuf, (File, bool)>,
}

/// The CLI and standalone smoke launchers own one session per process.
pub struct Session;

impl Session {
    pub fn start(keep: bool) -> Self {
        *ACTIVE.lock().unwrap() = Some(State {
            keep,
            leases: HashMap::new(),
        });
        Self
    }

    pub fn finish() {
        if let Some(state) = ACTIVE.lock().unwrap().take() {
            for (dir, (lease, temporary)) in state.leases {
                // A concurrent fork inherits the open description until
                // exec. Explicitly unlock before reacquiring exclusively.
                let _ = lease.unlock();
                drop(lease);
                if temporary {
                    retire(&dir);
                }
            }
        }
    }

    pub fn keep_build() -> bool {
        ACTIVE.lock().unwrap().as_ref().is_some_and(|s| s.keep)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        Self::finish();
    }
}

fn lease(dir: &Path) -> std::io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LEASE))
}

/// Acquire before using a generated directory. Web hashes are shared even
/// for smoke apps and have a separate recency limit.
pub fn protect(dir: &Path, temporary: bool) -> std::io::Result<()> {
    let mut active = ACTIVE.lock().unwrap();
    if let Some(state) = active.as_mut() {
        if !state.leases.contains_key(dir) {
            fs::create_dir_all(dir)?;
            let file = lease(dir)?;
            file.lock_shared()?;
            state
                .leases
                .insert(dir.to_owned(), (file, temporary && !state.keep));
        }
    }
    Ok(())
}

/// A remover needs both exclusive use of the directory and all Cargo locks.
pub fn exclusive(dir: &Path) -> Option<File> {
    if !dir.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let file = lease(dir).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

fn retire(dir: &Path) {
    let Some(_lease) = exclusive(dir) else { return };
    let Some(_locks) = CargoBuildLocks::try_acquire_all(dir) else {
        return;
    };
    let Some(_target) = CargoBuildLocks::try_acquire_all(&dir.join("target")) else {
        return;
    };
    let Some(_premint) = CargoBuildLocks::try_acquire_all(&dir.join("target-premint")) else {
        return;
    };
    if let Err(e) = fs::remove_dir_all(dir) {
        eprintln!("[target-gc] cannot remove {}: {e}", dir.display());
    } else if dir.ends_with("wrapper") {
        // Mobile wrappers live one level below their platform. Drop an
        // empty parent, leaving separately packaged outputs alone.
        if let Some(parent) = dir.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

fn temporary(app: &Path) -> bool {
    app.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.split(['-', '_'])
            .any(|part| matches!(part, "smoke" | "probe" | "test"))
    })
}

fn layout(wrapper: &Path) -> Option<(&Path, &'static [&'static str])> {
    for &family in FAMILIES {
        for &suffix in family {
            if wrapper.ends_with(suffix) {
                let app = wrapper
                    .ancestors()
                    .nth(Path::new(suffix).components().count())?;
                if app.parent()?.file_name()? == "idealyst" {
                    return Some((app, family));
                }
            }
        }
    }
    None
}

pub fn prepare(wrapper: &Path) -> std::io::Result<()> {
    if let Some((app, _)) = layout(wrapper) {
        protect(wrapper, temporary(app))?;
        // A test kills its dev child, so cleanup belongs to the parent.
        // A subsequent non-test build invalidates the marker.
        if std::env::var_os("IDEALYST_TEST_DRIVER").is_some() && !Session::keep_build() {
            fs::write(wrapper.join(OWNER), std::process::id().to_string())?;
        } else {
            let _ = fs::remove_file(wrapper.join(OWNER));
        }
    }
    Ok(())
}

/// Only paths this test's dev children actually used, even on build failure.
pub fn reap_test(app: &Path, children: &[u32]) {
    for suffix in FAMILIES.iter().flat_map(|f| f.iter()) {
        let wrapper = app.join(suffix);
        let pid = fs::read_to_string(wrapper.join(OWNER))
            .ok()
            .and_then(|s| s.parse().ok());
        if pid.is_some_and(|p| children.contains(&p)) {
            retire(&wrapper);
        }
    }
}

/// Only after success. A sibling mode of the same platform is superseded,
/// while another platform and packaged outputs remain independent.
pub(crate) fn built(wrapper: &Path, spec: &BuildSpec<'_>) {
    let Some((app, family)) = layout(wrapper) else {
        return;
    };
    for suffix in family {
        let other = app.join(suffix);
        if other != wrapper
            && !other.parent().unwrap().is_symlink()
            && other.join("Cargo.toml").is_file()
            && other.join("target").is_dir()
        {
            retire(&other);
        }
    }
    let target = spec.target_dir;
    if target.is_symlink() || target.parent() != Some(wrapper) {
        return;
    }
    let build = spec.build_profile_dir();
    let host = target.join(build.file_name().unwrap());
    let Some(_locks) = CargoBuildLocks::try_acquire_all(target) else {
        return;
    };
    for profile in crate::target_gc::profile_dirs(target) {
        if profile.is_symlink() || profile.parent().unwrap().is_symlink() {
            continue;
        }
        if profile != host && profile != build {
            let _ = fs::remove_dir_all(profile);
            continue;
        }
        let records = profile.join(RECORDS_DIR);
        if records.is_symlink() {
            continue;
        }
        for entry in fs::read_dir(records).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".json")
                && !name.starts_with("sdk-product+")
                && (profile != build || name != format!("{}.json", spec.variant))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_modes_profiles_and_feature_records_yield_only_to_the_same_platform() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("idealyst/gallery");
        let make = |suffix: &str| {
            let wrapper = app.join(suffix);
            fs::create_dir_all(wrapper.join("target/debug/deps")).unwrap();
            fs::write(wrapper.join("Cargo.toml"), "").unwrap();
            wrapper
        };
        let current = make("android-gpu/wrapper");
        let old = make("android/wrapper");
        let busy = make("android-runtime-server/wrapper");
        let other = make("ios/wrapper");
        let lock = File::create(busy.join("target/debug/.cargo-lock")).unwrap();
        lock.lock().unwrap();
        let target = current.join("target");
        fs::create_dir_all(target.join("release/deps")).unwrap();
        let records = target.join("debug").join(RECORDS_DIR);
        fs::create_dir_all(&records).unwrap();
        for rec in ["default.json", "dev.json", "sdk-product+helper.json"] {
            fs::write(records.join(rec), "{}").unwrap();
        }
        let previous = target.join("debug/deps/libwidget-aaaaaaaaaaaaaaaa.rlib");
        let latest = target.join("debug/deps/libwidget-bbbbbbbbbbbbbbbb.rlib");
        fs::write(&previous, b"old").unwrap();
        fs::write(&latest, b"new").unwrap();
        fs::write(
            records.join("dev.json"),
            r#"{"hashes":["aaaaaaaaaaaaaaaa"],"incremental":{}}"#,
        )
        .unwrap();
        let spec = BuildSpec::wrapper(&target, None, false, &[]);
        built(&current, &spec);
        let mut units = crate::target_gc::CargoUnits::default();
        units.hashes.insert("bbbbbbbbbbbbbbbb".into());
        crate::target_gc::record_and_prune(&spec, &units, &Default::default()).unwrap();
        assert!(latest.exists() && !previous.exists());
        assert!(!old.exists() && !target.join("release").exists());
        assert!(other.exists() && busy.exists() && current.exists());
        assert!(!records.join("dev.json").exists());
        assert!(
            records.join("default.json").exists()
                && records.join("sdk-product+helper.json").exists()
        );
    }

    #[test]
    fn smoke_probe_and_gpu_builds_clean_up_even_on_error_unless_kept() {
        let tmp = tempfile::tempdir().unwrap();
        for keep in [false, true] {
            let run = || -> std::io::Result<()> {
                let _session = Session::start(keep);
                for name in ["newcore-android-smoke", "probe-app", "test", "contest"] {
                    prepare(
                        &tmp.path()
                            .join("idealyst")
                            .join(name)
                            .join("android/wrapper"),
                    )?;
                }
                protect(&tmp.path().join("idealyst-gpu-test"), true)?;
                Err(std::io::Error::other("build failed"))
            };
            assert!(run().is_err());
            for name in ["newcore-android-smoke", "probe-app", "test", "contest"] {
                assert_eq!(
                    tmp.path()
                        .join("idealyst")
                        .join(name)
                        .join("android/wrapper")
                        .exists(),
                    keep || name == "contest",
                    "{name}, keep={keep}"
                );
            }
            assert_eq!(tmp.path().join("idealyst-gpu-test").exists(), keep);
        }
    }

    #[test]
    fn killed_test_child_leaves_only_its_own_wrapper_for_parent_to_reap() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("idealyst/example");
        let dir = app.join("macos");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(OWNER), "123").unwrap();
        reap_test(&app, &[456]);
        assert!(dir.exists());
        reap_test(&app, &[123]);
        assert!(!dir.exists());
    }
}
