//! Carrying the app workspace's on-disk profile settings into a generated
//! wrapper.
//!
//! A platform wrapper is its own cargo workspace, and cargo reads
//! `[profile.*]` only from the manifest of the workspace it is building.
//! So everything the app's workspace root says about its profiles is
//! invisible to the wrapper build, which then compiles the app and its
//! whole dependency graph at cargo's defaults: full debug info for every
//! crate. Measured on CrewForge, whose workspace sets `debug =
//! "line-tables-only"` and `debug = false` for dependencies:
//! `libruntime_layout` was 412 MB in the iOS wrapper's target against
//! 42 MB in the workspace's own, and the wrapper's `deps/` 7.4 GB.
//!
//! [`with_app_profiles`](crate::wrapper_profile::with_app_profiles) copies the settings that decide what a build
//! WRITES ([`FORWARDED_KEYS`](crate::wrapper_profile::FORWARDED_KEYS)) and nothing that decides how the app
//! behaves. Not `opt-level`, `panic`, `lto`, `strip` or the assertion
//! switches: a workspace tunes those for the target it ships most (this
//! framework's own root sets `panic = "abort"` and `opt-level = "z"` for
//! wasm), and a native wrapper inheriting them would change what the app
//! does, not how much disk its build takes.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table};

/// The profile keys a wrapper takes from the app's workspace: the ones
/// that size the build's output and leave the program alone.
pub const FORWARDED_KEYS: &[&str] = &["debug", "split-debuginfo", "incremental"];

/// The profiles a wrapper build can select (`cargo build` with or without
/// `--release`). A custom profile is never built by a wrapper.
const FORWARDED_PROFILES: &[&str] = &["dev", "release"];

/// `wrapper_manifest` (a generated wrapper's `Cargo.toml`) with the app
/// workspace's [`FORWARDED_KEYS`] added to its `dev` and `release`
/// profiles: the profile's own keys, its `build-override`, and each
/// `package.<spec>` override.
///
/// A key the wrapper already sets is the wrapper's (the iOS wrapper's
/// `objc2` override, the premint dump's `debug = false`). A `package`
/// override naming a crate the wrapper does not build is dropped, since
/// cargo warns about every spec that matches nothing and an app's
/// workspace overrides crates of its other members (a server-only schema
/// crate). The names come from the wrapper's `Cargo.lock`, which cargo
/// has pruned to the wrapper's own graph, or the app's lock before the
/// wrapper's first build.
///
/// Returns the manifest unchanged when there is no workspace manifest to
/// read, it has nothing to forward, or either file does not parse: a
/// wrapper that builds at cargo's defaults is the state without this.
pub fn with_app_profiles(wrapper_manifest: &str, wrapper_dir: &Path, project_dir: &Path) -> String {
    let Some(app) = workspace_manifest(project_dir).and_then(|p| fs::read_to_string(p).ok()) else {
        return wrapper_manifest.to_string();
    };
    let built = locked_package_names(wrapper_dir, project_dir);
    merge_profiles(wrapper_manifest, &app, built.as_ref()).unwrap_or_else(|| wrapper_manifest.to_string())
}

/// The manifest whose `[profile.*]` cargo applies to a build of
/// `project_dir`'s package: the package's own when it is a workspace root
/// (or belongs to none), else the nearest ancestor declaring `[workspace]`.
fn workspace_manifest(project_dir: &Path) -> Option<PathBuf> {
    let own = project_dir.join("Cargo.toml");
    let declares_workspace = |path: &Path| {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| s.parse::<DocumentMut>().ok())
            .is_some_and(|doc| doc.get("workspace").is_some())
    };
    if declares_workspace(&own) {
        return Some(own);
    }
    project_dir
        .ancestors()
        .skip(1)
        .map(|dir| dir.join("Cargo.toml"))
        .find(|path| declares_workspace(path))
        .or_else(|| own.is_file().then_some(own))
}

/// The package names in the lock the wrapper builds from: its own
/// `Cargo.lock`, else the app's (the first one walking up from
/// `project_dir`, which is what seeds the wrapper's). `None` when neither
/// is readable, in which case no override is dropped.
fn locked_package_names(wrapper_dir: &Path, project_dir: &Path) -> Option<BTreeSet<String>> {
    let lock = std::iter::once(wrapper_dir.join("Cargo.lock"))
        .chain(project_dir.ancestors().map(|d| d.join("Cargo.lock")))
        .find(|p| p.is_file())?;
    let doc = fs::read_to_string(lock).ok()?.parse::<DocumentMut>().ok()?;
    let packages = doc.get("package")?.as_array_of_tables()?;
    Some(packages.iter().filter_map(|p| p.get("name")?.as_str().map(str::to_string)).collect())
}

/// Whether a `package.<spec>` override can match a package the wrapper
/// builds. `*` always can; a bare `name` or `name@version` is looked up;
/// any other spec form (a package-id URL) is kept, since dropping a live
/// override costs more than cargo's warning about a dead one.
fn spec_is_built(spec: &str, built: Option<&BTreeSet<String>>) -> bool {
    let Some(built) = built else { return true };
    if spec == "*" || spec.contains(['/', ':']) {
        return true;
    }
    built.contains(spec.split('@').next().unwrap_or(spec))
}

/// The merge behind [`with_app_profiles`], on manifest text. `None` when
/// a manifest does not parse or nothing was added.
fn merge_profiles(wrapper_manifest: &str, app_manifest: &str, built: Option<&BTreeSet<String>>) -> Option<String> {
    let app = app_manifest.parse::<DocumentMut>().ok()?;
    let app_profiles = app.get("profile")?.as_table_like()?;
    let mut wrapper = wrapper_manifest.parse::<DocumentMut>().ok()?;
    let mut added = false;

    for name in FORWARDED_PROFILES {
        let Some(from) = app_profiles.get(name).and_then(Item::as_table_like) else {
            continue;
        };
        // (path below `profile.<name>`, the app's table there)
        let mut sections: Vec<(Vec<String>, &dyn toml_edit::TableLike)> = vec![(Vec::new(), from)];
        if let Some(t) = from.get("build-override").and_then(Item::as_table_like) {
            sections.push((vec!["build-override".to_string()], t));
        }
        if let Some(packages) = from.get("package").and_then(Item::as_table_like) {
            for (spec, overrides) in packages.iter() {
                if let (true, Some(t)) = (spec_is_built(spec, built), overrides.as_table_like()) {
                    sections.push((vec!["package".to_string(), spec.to_string()], t));
                }
            }
        }
        for (path, from) in sections {
            for key in FORWARDED_KEYS {
                let Some(value) = from.get(key).and_then(Item::as_value) else {
                    continue;
                };
                let into = profile_section(&mut wrapper, name, &path);
                if !into.contains_key(key) {
                    let mut value = value.clone();
                    value.decor_mut().clear();
                    into.insert(key, Item::Value(value));
                    added = true;
                }
            }
        }
    }
    added.then(|| wrapper.to_string())
}

/// `profile.<profile>.<path…>` in `doc`, created if absent. A created
/// `[profile.<profile>]` says where its keys came from; the tables above
/// and between stay implicit so no empty header is written.
fn profile_section<'a>(doc: &'a mut DocumentMut, profile: &str, path: &[String]) -> &'a mut Table {
    let implicit = || {
        let mut t = Table::new();
        t.set_implicit(true);
        Item::Table(t)
    };
    let profiles = doc.entry("profile").or_insert_with(implicit).as_table_mut().expect("`profile` is a table");
    let mut at = profiles
        .entry(profile)
        .or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            t.decor_mut().set_prefix(format!(
                "\n# From the app workspace's `[profile.{profile}]`: the settings that size the\n\
                 # build's output (`build_ios::wrapper_profile`). A wrapper is its own\n\
                 # workspace, so cargo would not read them from the app's manifest.\n"
            ));
            Item::Table(t)
        })
        .as_table_mut()
        .expect("a profile is a table");
    for part in path {
        at = at.entry(part).or_insert_with(implicit).as_table_mut().expect("a profile section is a table");
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRAPPER: &str = "[workspace]\n\n[package]\nname = \"demo-ios-wrapper\"\nversion = \"0.0.1\"\n\n\
        # objc2's checks dominate a dev build.\n[profile.dev.package.objc2]\ndebug-assertions = false\n";

    fn profiles(manifest: &str) -> toml::Value {
        manifest.parse::<toml::Table>().expect("merged manifest parses")["profile"].clone()
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Regression (CrewForge): the iOS wrapper built every dependency
    /// with full debug info because the workspace's `debug = false` for
    /// dependencies never reached it: a 10x larger `deps/`.
    #[test]
    fn regression_wrapper_ignored_the_app_workspace_debug_settings() {
        let app = "[workspace]\nmembers = []\n\n[profile.dev]\ndebug = \"line-tables-only\"\n\
            split-debuginfo = \"unpacked\"\n\n[profile.dev.package.\"*\"]\ndebug = false\n";
        let merged = merge_profiles(WRAPPER, app, None).expect("something to forward");
        let p = profiles(&merged);
        assert_eq!(p["dev"]["debug"].as_str(), Some("line-tables-only"));
        assert_eq!(p["dev"]["split-debuginfo"].as_str(), Some("unpacked"));
        assert_eq!(p["dev"]["package"]["*"]["debug"].as_bool(), Some(false));
        // The wrapper's own override is still there, comment included.
        assert_eq!(p["dev"]["package"]["objc2"]["debug-assertions"].as_bool(), Some(false));
        assert!(merged.contains("# objc2's checks dominate a dev build."), "{merged}");
    }

    /// Settings that change the program stay with the workspace: this
    /// framework's own root sets `panic = "abort"` and `opt-level = "z"`
    /// for wasm.
    #[test]
    fn behaviour_changing_keys_are_not_forwarded() {
        let app = "[profile.release]\nopt-level = \"z\"\nlto = true\npanic = \"abort\"\nstrip = \"symbols\"\n\
            debug = 1\n\n[profile.dev]\nopt-level = \"z\"\noverflow-checks = false\n";
        let merged = merge_profiles(WRAPPER, app, None).expect("release.debug forwards");
        let p = profiles(&merged);
        let release = p["release"].as_table().unwrap();
        assert_eq!(release.keys().collect::<Vec<_>>(), ["debug"]);
        let dev = p["dev"].as_table().unwrap();
        assert_eq!(dev.keys().collect::<Vec<_>>(), ["package"], "only the wrapper's own objc2 override");
    }

    /// The wrapper's own value for a key wins over the app's.
    #[test]
    fn a_key_the_wrapper_sets_is_kept() {
        let wrapper = "[package]\nname = \"dump\"\n\n[profile.dev]\ndebug = false\n";
        let app = "[profile.dev]\ndebug = true\nincremental = false\n";
        let merged = merge_profiles(wrapper, app, None).unwrap();
        let p = profiles(&merged);
        assert_eq!(p["dev"]["debug"].as_bool(), Some(false));
        assert_eq!(p["dev"]["incremental"].as_bool(), Some(false));
    }

    /// An override for a crate outside the wrapper's graph is dropped
    /// (cargo warns about a spec matching no package); `*`, a versioned
    /// spec and `build-override` go through.
    #[test]
    fn overrides_for_crates_the_wrapper_does_not_build_are_dropped() {
        let app = "[profile.dev.package.server-schema]\nincremental = false\n\n\
            [profile.dev.package.\"fakedep@1.0.0\"]\ndebug = true\n\n\
            [profile.dev.package.\"*\"]\ndebug = false\n\n[profile.dev.build-override]\ndebug = false\n";
        let built = names(&["fakedep", "demo"]);
        let merged = merge_profiles(WRAPPER, app, Some(&built)).unwrap();
        let p = profiles(&merged);
        let packages = p["dev"]["package"].as_table().unwrap();
        assert!(!packages.contains_key("server-schema"), "{merged}");
        assert_eq!(packages["fakedep@1.0.0"]["debug"].as_bool(), Some(true));
        assert_eq!(packages["*"]["debug"].as_bool(), Some(false));
        assert_eq!(p["dev"]["build-override"]["debug"].as_bool(), Some(false));
    }

    /// Nothing to forward, a custom profile only, or an unparseable
    /// manifest: no merge.
    #[test]
    fn nothing_to_forward_is_no_merge() {
        assert!(merge_profiles(WRAPPER, "[package]\nname = \"a\"\n", None).is_none());
        assert!(merge_profiles(WRAPPER, "[profile.release-debug]\ninherits = \"release\"\ndebug = 1\n", None).is_none());
        assert!(merge_profiles(WRAPPER, "[profile.dev]\nopt-level = 1\n", None).is_none());
        assert!(merge_profiles(WRAPPER, "[profile", None).is_none());
    }

    /// The manifest read is the workspace root's for a member, and the
    /// override filter reads the wrapper's lock before the app's.
    #[test]
    fn reads_the_workspace_root_and_the_wrappers_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let app = root.join("crates/app");
        let wrapper = app.join("target/idealyst/app/ios/wrapper");
        fs::create_dir_all(&wrapper).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/app\"]\n\n[profile.dev.package.\"*\"]\ndebug = false\n\n\
             [profile.dev.package.server-schema]\nincremental = false\n",
        )
        .unwrap();
        fs::write(app.join("Cargo.toml"), "[package]\nname = \"app\"\n\n[profile.dev]\ndebug = true\n").unwrap();
        let lock = |names: &[&str]| -> String {
            names.iter().map(|n| format!("[[package]]\nname = \"{n}\"\nversion = \"1.0.0\"\n\n")).collect()
        };
        fs::write(root.join("Cargo.lock"), lock(&["app", "server-schema"])).unwrap();

        // Before the wrapper has a lock, the app's decides: the override stays.
        let first = with_app_profiles(WRAPPER, &wrapper, &app);
        let p = profiles(&first);
        assert_eq!(p["dev"]["package"]["*"]["debug"].as_bool(), Some(false));
        assert!(p["dev"].get("debug").is_none(), "a member's own [profile] is not what cargo applies");
        assert!(p["dev"]["package"].get("server-schema").is_some());

        // Once cargo has pruned the wrapper's lock to its own graph, it goes.
        fs::write(wrapper.join("Cargo.lock"), lock(&["app"])).unwrap();
        let second = with_app_profiles(WRAPPER, &wrapper, &app);
        assert!(profiles(&second)["dev"]["package"].get("server-schema").is_none(), "{second}");
    }

    /// A project that is its own workspace (or in none) reads its own manifest.
    #[test]
    fn a_standalone_project_reads_its_own_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("Cargo.toml"), "[package]\nname = \"app\"\n\n[profile.dev]\ndebug = 1\n").unwrap();
        let merged = with_app_profiles(WRAPPER, &app.join("wrapper"), &app);
        assert_eq!(profiles(&merged)["dev"]["debug"].as_integer(), Some(1));
    }
}
