//! An app built from an Xcode project of its own, with plain cargo.
//!
//! The CLI's iOS paths assemble the `.app` themselves. This module is for
//! an author who builds in Xcode (or with `xcodebuild`) instead: it writes
//! what an Xcode target needs to link the Rust app, read from the app's
//! `Cargo.toml` and its dependency graph, into one output directory:
//!
//! ```text
//! <out>/
//!   idealyst.xcconfig      LIBRARY_SEARCH_PATHS, OTHER_LDFLAGS (the staticlib,
//!                          base and SDK frameworks, UIKit/Foundation weak),
//!                          INFOPLIST_FILE, PRODUCT_BUNDLE_IDENTIFIER,
//!                          CODE_SIGN_ENTITLEMENTS, DEVELOPMENT_TEAM
//!   Info.plist             the manifest's name, version, links, NFC, splash,
//!                          and the usage strings the capabilities need
//!   App.entitlements       only when a link or capability needs one
//!   Assets.xcassets        app icon (a placeholder without one) and splash
//!   assets/                the app's `assets/`, for `asset!`
//!   sdk/*.swift            SDK Swift files (`runtime_swift`)
//!   lib/<platform>/libidealyst_app.a
//! ```
//!
//! The staticlib comes from a shim crate [`build`] generates under the
//! app's target dir (`<target>/idealyst-pack/ios/<app>/`, see
//! [`build_ios::shim`]): a `staticlib` whose `src/lib.rs` is
//! `idealyst::ios_entry!(<app>);`. So the app stays one crate.
//!
//! [`new_project`] writes a ready Xcode project around that directory:
//! the Swift host (`host/`, the author's to edit) and a target whose first
//! build phase runs `idealyst-pack xcode build` and whose configurations
//! are based on the generated `idealyst.xcconfig`. Xcode reads build
//! settings before any phase runs, so a change that moves them (an SDK's
//! new framework, a new bundle id) takes effect on the build after the
//! one that wrote it; a new SDK Swift file needs the project rewritten
//! (`idealyst-pack xcode project`), since the project lists its sources.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use build_ios::shim::{self, ShimSpec};
use build_ios::Manifest;

use crate::frameworks::{collect_ios_frameworks, Framework};
use crate::{swift_sources, title_case_for_executable};

/// The staticlib's name in the output (`lib<LIB_NAME>.a`), so the
/// xcconfig's `-l` never changes with the app's name.
pub const LIB_NAME: &str = "idealyst_app";

/// The xcconfig's file name in the output directory.
pub const XCCONFIG: &str = "idealyst.xcconfig";

/// The deployment floor, as in the CLI's builds (Info.plist's
/// `MinimumOSVersion`, the swiftc target triples).
const DEPLOYMENT_TARGET: &str = "16.0";

const PBXPROJ_TMPL: &str = include_str!("../templates/project.pbxproj.xcode.tmpl");

/// The iOS shim: a staticlib whose one line is `idealyst::ios_entry!`.
fn shim_spec(gpu: bool) -> ShimSpec<'static> {
    ShimSpec {
        platform: "ios",
        crate_type: "staticlib",
        entry_macro: "ios_entry",
        features: if gpu { &["gpu"] } else { &[] },
        generated_by: "idealyst-pack xcode",
    }
}

/// Which SDK the staticlib is built for, by Xcode's `PLATFORM_NAME`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// `iphonesimulator`
    Simulator,
    /// `iphoneos`
    Device,
}

impl Platform {
    /// From Xcode's `PLATFORM_NAME`.
    pub fn from_xcode(name: &str) -> Result<Self> {
        match name {
            "iphonesimulator" => Ok(Self::Simulator),
            "iphoneos" => Ok(Self::Device),
            other => bail!("unsupported platform {other:?}: expected iphonesimulator or iphoneos"),
        }
    }

    /// Xcode's `PLATFORM_NAME`, which names the staticlib's directory.
    pub fn xcode_name(self) -> &'static str {
        match self {
            Self::Simulator => "iphonesimulator",
            Self::Device => "iphoneos",
        }
    }

    /// The rustc triple for one of Xcode's `ARCHS`.
    pub fn triple(self, arch: &str) -> Result<&'static str> {
        match (self, arch) {
            (Self::Simulator, "arm64") => Ok("aarch64-apple-ios-sim"),
            (Self::Simulator, "x86_64") => Ok("x86_64-apple-ios"),
            (Self::Device, "arm64") => Ok("aarch64-apple-ios"),
            (p, a) => bail!("no Rust target for arch {a:?} on {}", p.xcode_name()),
        }
    }
}

/// What [`build`] builds.
#[derive(Clone, Debug)]
pub struct XcodeOptions {
    pub platform: Platform,
    /// Xcode's `ARCHS` (`arm64`, `x86_64`). More than one is built per
    /// triple and joined with `lipo`. Empty means this Mac's arch.
    pub archs: Vec<String>,
    /// Build the Rust side with `--release`.
    pub release: bool,
    /// Draw with the GPU renderer (`idealyst`'s `gpu` feature) instead of
    /// UIKit widgets.
    pub gpu: bool,
}

/// What [`build`] wrote.
#[derive(Debug)]
pub struct XcodeReport {
    /// `<out>/lib/<platform>/libidealyst_app.a`.
    pub staticlib: PathBuf,
    pub metadata: Metadata,
}

/// The files [`write_metadata`] wrote: everything but the staticlib.
#[derive(Debug)]
pub struct Metadata {
    pub xcconfig: PathBuf,
    pub info_plist: PathBuf,
    pub entitlements: Option<PathBuf>,
    /// The staged SDK Swift files, under `<out>/sdk/`.
    pub sdk_swift: Vec<PathBuf>,
    /// The frameworks the xcconfig links.
    pub frameworks: Vec<Framework>,
}

/// Generate the shim, build it for `opts`, and write every output into
/// `out_dir`. What an Xcode Run Script phase calls.
pub fn build(project_dir: &Path, out_dir: &Path, opts: &XcodeOptions) -> Result<XcodeReport> {
    let project_dir = canonical(project_dir)?;
    let manifest = build_ios::parse_manifest(&project_dir)?;
    let spec = shim_spec(opts.gpu);
    let shim = shim::write_shim(&project_dir, &manifest, &spec)?;
    let metadata = write_metadata(&project_dir, &manifest, &shim, out_dir)?;

    let archs: Vec<String> = if opts.archs.is_empty() {
        vec![if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" }.to_string()]
    } else {
        opts.archs.clone()
    };
    let mut built = Vec::new();
    for arch in &archs {
        let triple = opts.platform.triple(arch)?;
        shim::require_rust_target(
            triple,
            &format!("leave {arch} out of the build: pick a run destination, or set EXCLUDED_ARCHS"),
        )?;
        built.push(shim::build(&project_dir, &shim, &manifest, &spec, triple, opts.release, &[])?);
    }
    let lib_dir = out_dir.join("lib").join(opts.platform.xcode_name());
    fs::create_dir_all(&lib_dir).with_context(|| format!("create {}", lib_dir.display()))?;
    let staticlib = lib_dir.join(format!("lib{LIB_NAME}.a"));
    join_archs(&built, &staticlib)?;
    Ok(XcodeReport { staticlib, metadata })
}

/// Write the outputs that come from the manifest and the dependency graph
/// (no compiling): the xcconfig, Info.plist, entitlements, asset catalog,
/// `assets/` and the SDK Swift files. `shim_dir` is the generated shim
/// ([`build_ios::shim::write_shim`]), whose `cargo metadata` is the app's
/// iOS closure.
pub fn write_metadata(project_dir: &Path, manifest: &Manifest, shim_dir: &Path, out_dir: &Path) -> Result<Metadata> {
    fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;
    let out_dir = canonical(out_dir)?;
    let shim_manifest = shim_dir.join("Cargo.toml");

    let frameworks = collect_ios_frameworks(&shim_manifest)?;
    let sdk_swift = swift_sources::stage(&swift_sources::collect_runtime_swift(&shim_manifest)?, &out_dir)?;
    let capabilities = crate::ios_capability_artifacts(&shim_manifest, &manifest.app.permissions);

    let info_plist = out_dir.join("Info.plist");
    let plist = crate::device::render_device_info_plist(
        manifest,
        "$(EXECUTABLE_NAME)",
        crate::device::CFBUNDLE_ICON_NAME_ENTRY,
        &capabilities.plist,
    )?;
    build_ios::write_if_changed(&info_plist, &plist)?;

    let entitlements_path = out_dir.join("App.entitlements");
    let entitlement_arrays: Vec<(String, Vec<String>)> =
        manifest.app.links.entitlement().into_iter().chain(capabilities.entitlements).collect();
    let entitlements =
        match build_ios::capabilities::entitlements_plist(&entitlement_arrays, &capabilities.string_entitlements) {
            Some(plist) => {
                build_ios::write_if_changed(&entitlements_path, &plist)?;
                Some(entitlements_path)
            }
            None => {
                let _ = fs::remove_file(&entitlements_path);
                None
            }
        };

    // Icon (a placeholder without an icon block, so the catalog the
    // project references always exists) and splash.
    crate::sync_ios_asset_catalog_into_project(project_dir, &out_dir)?;
    if let Some(splash) = &manifest.app.splash {
        crate::sync_ios_splash_catalog(splash, &out_dir.join("Assets.xcassets"))?;
    }
    // The project references `assets/` as a folder whether or not the app
    // has one; an empty folder copies nothing.
    let assets = out_dir.join(build_ios::app_assets::ASSETS_DIR);
    build_ios::app_assets::stage_app_assets(project_dir, &assets)?;
    fs::create_dir_all(&assets).with_context(|| format!("create {}", assets.display()))?;

    let xcconfig = out_dir.join(XCCONFIG);
    let text = render_xcconfig(&XcconfigInputs {
        manifest_path: &project_dir.join("Cargo.toml"),
        out_dir: &out_dir,
        bundle_id: manifest.app.require_bundle_id()?,
        team: manifest.app.links.apple_team_id.as_deref(),
        frameworks: &frameworks,
        entitlements: entitlements.is_some(),
    });
    build_ios::write_if_changed(&xcconfig, &text)?;

    Ok(Metadata { xcconfig, info_plist, entitlements, sdk_swift, frameworks })
}

/// What [`render_xcconfig`] reads.
pub struct XcconfigInputs<'a> {
    pub manifest_path: &'a Path,
    pub out_dir: &'a Path,
    pub bundle_id: &'a str,
    pub team: Option<&'a str>,
    pub frameworks: &'a [Framework],
    pub entitlements: bool,
}

/// The xcconfig text. UIKit and Foundation link weak: objc2 references
/// symbols newer than the deployment floor and has no `@available`, so a
/// weak link resolves them to NULL on an older OS instead of failing to
/// launch (see [`crate::frameworks`]).
pub fn render_xcconfig(i: &XcconfigInputs<'_>) -> String {
    let mut ldflags = format!("$(inherited) -l{LIB_NAME}");
    for fw in i.frameworks {
        let flag = if fw.weak { "-weak_framework" } else { "-framework" };
        ldflags.push_str(&format!(" {flag} {}", fw.name));
    }
    let mut out = format!(
        "// GENERATED by `idealyst-pack xcode build` from {manifest} and its\n\
         // dependency graph, on every build. Change the manifest, not this file;\n\
         // a target setting of the same name overrides it.\n\
         \n\
         IDEALYST_OUT = {out}\n\
         LIBRARY_SEARCH_PATHS = $(inherited) \"$(IDEALYST_OUT)/lib/$(PLATFORM_NAME)\"\n\
         OTHER_LDFLAGS = {ldflags}\n\
         INFOPLIST_FILE = $(IDEALYST_OUT)/Info.plist\n\
         PRODUCT_BUNDLE_IDENTIFIER = {bundle_id}\n\
         IPHONEOS_DEPLOYMENT_TARGET = {DEPLOYMENT_TARGET}\n\
         TARGETED_DEVICE_FAMILY = {family}\n",
        manifest = i.manifest_path.display(),
        out = i.out_dir.display(),
        bundle_id = i.bundle_id,
        family = crate::targeted_device_family(),
    );
    if i.entitlements {
        out.push_str("CODE_SIGN_ENTITLEMENTS = $(IDEALYST_OUT)/App.entitlements\n");
    }
    if let Some(team) = i.team {
        out.push_str(&format!("DEVELOPMENT_TEAM = {team}\n"));
    }
    out
}

/// Put the per-arch staticlibs at `dest`: one is copied (skipped when
/// unchanged, since a debug staticlib runs to hundreds of MB), more are
/// joined with `lipo`.
fn join_archs(built: &[PathBuf], dest: &Path) -> Result<()> {
    if let [one] = built {
        let fresh = match (fs::metadata(one), fs::metadata(dest)) {
            (Ok(src), Ok(dst)) => {
                src.len() == dst.len() && src.modified().ok() <= dst.modified().ok()
            }
            _ => false,
        };
        if !fresh {
            fs::copy(one, dest).with_context(|| format!("copy {} → {}", one.display(), dest.display()))?;
        }
        return Ok(());
    }
    let status = Command::new("xcrun")
        .arg("lipo")
        .arg("-create")
        .args(built)
        .arg("-output")
        .arg(dest)
        .status()
        .context("spawn lipo")?;
    if !status.success() {
        bail!("lipo -create into {} failed ({status})", dest.display());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The Xcode project
// ---------------------------------------------------------------------------

/// What [`new_project`] writes.
#[derive(Debug)]
pub struct NewProject {
    pub xcodeproj: PathBuf,
    /// The target (and scheme) name.
    pub target: String,
}

/// Write an Xcode project for the app at `project_dir` into `ios_dir`
/// (`<ios_dir>/<Name>.xcodeproj`, `host/`, `idealyst/`). The Swift host
/// in `host/` is written only where a file is missing, so edits survive a
/// rerun; the project file is rewritten (it lists the SDK Swift files, so
/// rerun after adding an SDK that ships Swift).
pub fn new_project(project_dir: &Path, ios_dir: &Path, gpu: bool) -> Result<NewProject> {
    let project_dir = canonical(project_dir)?;
    let manifest = build_ios::parse_manifest(&project_dir)?;
    fs::create_dir_all(ios_dir).with_context(|| format!("create {}", ios_dir.display()))?;
    let ios_dir = canonical(ios_dir)?;

    let host = ios_dir.join("host");
    fs::create_dir_all(&host).with_context(|| format!("create {}", host.display()))?;
    for (file, text) in [
        ("AppDelegate.swift", crate::APP_DELEGATE_SWIFT),
        ("ViewController.swift", crate::view_controller_swift(&crate::RunMode::Local)),
        ("BridgingHeader.h", crate::BRIDGING_HEADER_LOCAL_H),
    ] {
        let path = host.join(file);
        if !path.exists() {
            fs::write(&path, host_source(text)).with_context(|| format!("write {}", path.display()))?;
        }
    }

    let shim = shim::write_shim(&project_dir, &manifest, &shim_spec(gpu))?;
    let metadata = write_metadata(&project_dir, &manifest, &shim, &ios_dir.join("idealyst"))?;
    let sdk_swift: Vec<String> = metadata
        .sdk_swift
        .iter()
        .filter_map(|p| p.file_name().and_then(|f| f.to_str()).map(str::to_string))
        .collect();

    let target = title_case_for_executable(&manifest.name);
    let xcodeproj = ios_dir.join(format!("{target}.xcodeproj"));
    fs::create_dir_all(&xcodeproj).with_context(|| format!("create {}", xcodeproj.display()))?;
    let script = run_script(&relative_to(&project_dir, &ios_dir), gpu);
    build_ios::write_if_changed(&xcodeproj.join("project.pbxproj"), &render_pbxproj(&target, &script, &sdk_swift))?;
    Ok(NewProject { xcodeproj, target })
}

/// A run-ios host template as the author's own file: its "GENERATED"
/// header would tell them not to edit it.
fn host_source(template: &str) -> String {
    template.replacen("GENERATED by `idealyst run ios`.", "Written by `idealyst-pack xcode project`; yours to edit.", 1)
}

/// The Run Script phase's shell text. `project` is the app's directory,
/// relative to `$SRCROOT` (the directory holding the `.xcodeproj`) when
/// it is inside it.
pub fn run_script(project: &str, gpu: bool) -> String {
    format!(
        "# Builds the Rust app and writes idealyst/ (the staticlib, idealyst.xcconfig,\n\
         # Info.plist, entitlements, asset catalog, SDK Swift files).\n\
         # IDEALYST_PACK overrides which idealyst-pack runs (a build setting or env var).\n\
         set -e\n\
         export PATH=\"$HOME/.cargo/bin:$PATH\"\n\
         \"${{IDEALYST_PACK:-idealyst-pack}}\" xcode build --project \"{project}\" --out \"$SRCROOT/idealyst\" \
         --platform \"$PLATFORM_NAME\" --archs \"$ARCHS\" --configuration \"$CONFIGURATION\"{gpu}\n",
        gpu = if gpu { " --gpu" } else { "" },
    )
}

/// `$SRCROOT/<relative path>` when `project_dir` contains `ios_dir`,
/// otherwise the absolute path.
fn relative_to(project_dir: &Path, ios_dir: &Path) -> String {
    match ios_dir.strip_prefix(project_dir) {
        Ok(inner) => {
            let ups = inner.components().filter(|c| matches!(c, Component::Normal(_))).count();
            let rel = vec![".."; ups].join("/");
            if rel.is_empty() { "$SRCROOT".to_string() } else { format!("$SRCROOT/{rel}") }
        }
        Err(_) => project_dir.display().to_string(),
    }
}

/// The project file: one app target whose configurations are based on
/// `idealyst/idealyst.xcconfig`, whose first phase is the Run Script, and
/// whose sources are the host's Swift plus `idealyst/sdk/*.swift`.
pub fn render_pbxproj(target: &str, script: &str, sdk_swift: &[String]) -> String {
    let (build_files, file_refs, phase_files, group_children) = crate::device::render_sdk_swift_sections(sdk_swift);
    PBXPROJ_TMPL
        .replace("{{APP_NAME}}", target)
        .replace("{{RUN_SCRIPT}}", &pbx_string(script))
        .replace("{{SDK_SWIFT_BUILD_FILES}}", &build_files)
        .replace("{{SDK_SWIFT_FILE_REFS}}", &file_refs)
        .replace("{{SDK_SWIFT_PHASE_FILES}}", &phase_files)
        .replace("{{SDK_SWIFT_GROUP_CHILDREN}}", &group_children)
}

/// Escape `s` for a quoted pbxproj string.
fn pbx_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn canonical(p: &Path) -> Result<PathBuf> {
    fs::canonicalize(p).with_context(|| format!("resolve {}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fw(name: &str, weak: bool) -> Framework {
        Framework { name: name.to_string(), weak }
    }

    /// The slice's own check: an SDK's frameworks reach the link line,
    /// strong, beside the weak UIKit/Foundation.
    #[test]
    fn xcconfig_links_the_staticlib_and_every_framework() {
        let frameworks = crate::frameworks::collect_ios_frameworks_for_test(&["ReplayKit".to_string()]);
        let text = render_xcconfig(&XcconfigInputs {
            manifest_path: Path::new("/app/Cargo.toml"),
            out_dir: Path::new("/app/ios/idealyst"),
            bundle_id: "com.example.app",
            team: Some("ABCDE12345"),
            frameworks: &frameworks,
            entitlements: true,
        });
        let ld = text.lines().find(|l| l.starts_with("OTHER_LDFLAGS = ")).expect("OTHER_LDFLAGS");
        assert!(ld.starts_with("OTHER_LDFLAGS = $(inherited) -lidealyst_app "), "{ld}");
        assert!(ld.contains(" -framework ReplayKit"), "the SDK's framework is linked: {ld}");
        assert!(ld.contains(" -weak_framework UIKit") && ld.contains(" -weak_framework Foundation"), "{ld}");
        assert!(ld.contains(" -framework CoreGraphics"), "{ld}");
        assert!(text.contains("IDEALYST_OUT = /app/ios/idealyst\n"), "{text}");
        assert!(text.contains("LIBRARY_SEARCH_PATHS = $(inherited) \"$(IDEALYST_OUT)/lib/$(PLATFORM_NAME)\""), "{text}");
        assert!(text.contains("PRODUCT_BUNDLE_IDENTIFIER = com.example.app\n"), "{text}");
        assert!(text.contains("CODE_SIGN_ENTITLEMENTS = $(IDEALYST_OUT)/App.entitlements\n"), "{text}");
        assert!(text.contains("DEVELOPMENT_TEAM = ABCDE12345\n"), "{text}");
    }

    #[test]
    fn xcconfig_without_entitlements_or_team_names_neither() {
        let text = render_xcconfig(&XcconfigInputs {
            manifest_path: Path::new("/app/Cargo.toml"),
            out_dir: Path::new("/out"),
            bundle_id: "com.example.app",
            team: None,
            frameworks: &[fw("UIKit", true)],
            entitlements: false,
        });
        assert!(!text.contains("CODE_SIGN_ENTITLEMENTS"), "{text}");
        assert!(!text.contains("DEVELOPMENT_TEAM"), "{text}");
    }

    #[test]
    fn triples_follow_xcode_platform_and_arch() {
        let sim = Platform::from_xcode("iphonesimulator").unwrap();
        assert_eq!(sim.triple("arm64").unwrap(), "aarch64-apple-ios-sim");
        assert_eq!(sim.triple("x86_64").unwrap(), "x86_64-apple-ios");
        assert_eq!(Platform::from_xcode("iphoneos").unwrap().triple("arm64").unwrap(), "aarch64-apple-ios");
        assert!(Platform::Device.triple("x86_64").is_err());
        assert!(Platform::from_xcode("macosx").is_err());
    }

    #[test]
    fn run_script_builds_through_idealyst_pack_for_xcodes_platform() {
        let script = run_script("$SRCROOT/..", true);
        assert!(script.contains("\"${IDEALYST_PACK:-idealyst-pack}\" xcode build --project \"$SRCROOT/..\""), "{script}");
        assert!(script.contains("--platform \"$PLATFORM_NAME\" --archs \"$ARCHS\" --configuration \"$CONFIGURATION\" --gpu"), "{script}");
        assert_eq!(relative_to(Path::new("/app"), Path::new("/app/ios")), "$SRCROOT/..");
        assert_eq!(relative_to(Path::new("/app"), Path::new("/app/build/ios")), "$SRCROOT/../..");
        assert_eq!(relative_to(Path::new("/app"), Path::new("/elsewhere")), "/app");
    }

    #[test]
    fn pbxproj_runs_the_script_first_and_compiles_sdk_swift() {
        let text = render_pbxproj("Demo", "echo \"hi\"\nexit 0\n", &["StoreBridge.swift".to_string()]);
        assert!(!text.contains("{{"), "every placeholder is filled");
        assert!(text.contains(r#"shellScript = "echo \"hi\"\nexit 0\n";"#), "script is escaped");
        let phases = text.find("buildPhases = (").unwrap();
        let script = text[phases..].find("Build Rust (idealyst-pack)").unwrap();
        let sources = text[phases..].find("/* Sources */").unwrap();
        assert!(script < sources, "the Rust build runs before Swift compiles");
        assert!(text.contains("path = \"sdk/StoreBridge.swift\""), "SDK Swift is a source");
        assert_eq!(text.matches("baseConfigurationReference = A5E700000000000000000006").count(), 2);
        assert!(text.contains("ENABLE_USER_SCRIPT_SANDBOXING = NO;"));
    }

    /// Regression: the template once closed each target configuration
    /// twice, and Xcode refused the whole project as "damaged". Outside
    /// comments and strings, every bracket must pair up.
    #[test]
    fn regression_pbxproj_brackets_balance() {
        let text = render_pbxproj("Demo", "echo \"{(\"\n", &["A.swift".to_string()]);
        let mut depth: Vec<char> = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '/' if chars.peek() == Some(&'*') => {
                    chars.next();
                    let mut prev = ' ';
                    for c in chars.by_ref() {
                        if prev == '*' && c == '/' {
                            break;
                        }
                        prev = c;
                    }
                }
                '/' if chars.peek() == Some(&'/') => {
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                '"' => {
                    while let Some(c) = chars.next() {
                        match c {
                            '\\' => {
                                chars.next();
                            }
                            '"' => break,
                            _ => {}
                        }
                    }
                }
                '{' | '(' => depth.push(c),
                '}' => assert_eq!(depth.pop(), Some('{'), "unbalanced }}"),
                ')' => assert_eq!(depth.pop(), Some('('), "unbalanced )"),
                _ => {}
            }
        }
        assert!(depth.is_empty(), "unclosed: {depth:?}");
    }
}
