//! Direct iOS-Simulator app builder + launcher for `idealyst run ios`.
//!
//! No Xcode project. We invoke the same command-line tools Xcode does:
//!
//! ```text
//!   build-ios::build   → Rust staticlib (lib<project>_ios_wrapper.a)
//!   swiftc             → compiles AppDelegate.swift + ViewController.swift
//!                        AND links them against the staticlib + iOS frameworks
//!                        into a Mach-O executable
//!   assemble bundle    → Mach-O + Info.plist + PkgInfo + the app's assets/
//!                        into a .app directory
//!   simctl boot        → bring up an iOS simulator
//!   simctl install     → copy the .app to the booted simulator
//!   simctl launch      → start it
//! ```
//!
//! Two run modes:
//!
//! - **Local** — the default. The Rust staticlib mounts the user's
//!   `app()` locally; the iOS process is self-contained.
//! - **runtime-server**   — the iOS process is a thin client. The staticlib is
//!   the framework's `runtime-server-ios` crate (a generic runtime-server-client
//!   shell that imports `dev-client + backend-ios-mobile` but **not** the
//!   user's project — see `templates/runtime-server-ios/`). It connects
//!   to a running runtime-server dev-host's WebSocket and replays wire commands
//!   against IosBackend.
//!
//! runtime-server mode shares everything except the staticlib + Swift glue.
//! Bundle ID, app name, launch screen, simulator orchestration are all
//! identical to Local mode — same project metadata, same flow.
//!
//! This module is the **simulator** path. The **physical-device** path
//! lives in [`device`]: it can't reuse the raw-swiftc step because
//! code-signing requires an Xcode project + `xcodebuild` auto-provisioning
//! (provisioning profile + signing identity + entitlements). The device
//! path generates a `.xcodeproj` directly (no `xcodegen` dependency),
//! builds + signs with `xcodebuild`, installs with `ios-deploy`, and
//! launches without a debugger (`devicectl`, iOS 17+ only). See
//! `device.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use build_ios::{capabilities, BuildOptions, FrameworkSource, Manifest};

/// Physical-device build/sign/install/launch path. The simulator path
/// (the rest of this crate) compiles Swift with raw `swiftc`; the device
/// path needs an Xcode project + `xcodebuild` for code-signing. See
/// [`device::run`].
pub mod device;
pub mod frameworks;
pub mod simulator;
pub mod swift_sources;
/// App Store Connect distribution path for `idealyst publish ios`:
/// distribution-signed archive → exported `.ipa` → optional upload. Reuses
/// the device path's [`device::prepare_xcode_project`] layout machinery; the
/// only divergence is the signing identity and the archive/export commands.
pub mod publish;
/// An app built from its own Xcode project with plain cargo: the shim
/// staticlib, `idealyst.xcconfig`, Info.plist and the rest an Xcode target
/// needs, and a ready project around them. What `idealyst-pack xcode` runs.
pub mod xcode;

/// Embedded Swift sources + plist template. Tiny and identical for
/// every project, so we ship them as
/// `include_str!` rather than generating from scratch.
///
/// `pub(crate)` so the [`device`] submodule reuses the exact same Swift
/// glue + plist template as the simulator path — the device build is the
/// same app, just signed and assembled via xcodebuild instead of swiftc.
pub(crate) const APP_DELEGATE_SWIFT: &str = include_str!("../templates/AppDelegate.swift");
/// Runtime-server mode's delegate: no link forwarding (the shell links
/// none of the `ios_*_url` symbols the local delegate calls).
pub(crate) const APP_DELEGATE_AAS_SWIFT: &str =
    include_str!("../templates/AppDelegateRuntimeServer.swift");
const VIEW_CONTROLLER_LOCAL_SWIFT: &str = include_str!("../templates/ViewController.swift");
const VIEW_CONTROLLER_AAS_SWIFT: &str = include_str!("../templates/ViewControllerRuntimeServer.swift");
pub(crate) const BRIDGING_HEADER_LOCAL_H: &str = include_str!("../templates/BridgingHeader.h");
const BRIDGING_HEADER_AAS_H: &str = include_str!("../templates/BridgingHeaderRuntimeServer.h");
pub(crate) const INFO_PLIST_TMPL: &str = include_str!("../templates/Info.plist.tmpl");

/// The device families every iOS build targets: 1 = iPhone, 2 = iPad.
///
/// The one source for both build paths. The simulator bundle is assembled by
/// hand, so its Info.plist gets `UIDeviceFamily` from
/// [`ui_device_family_plist_entry`]; the device/archive path renders the
/// same entry into its Info.plist and `TARGETED_DEVICE_FAMILY` into the
/// pbxproj from [`targeted_device_family`] (xcodebuild writes
/// `UIDeviceFamily` from that setting). Without `UIDeviceFamily` iOS treats
/// the app as iPhone-only, so on an iPad simulator it ran in iPhone
/// compatibility mode while the device build ran natively.
pub(crate) const DEVICE_FAMILIES: &[u8] = &[1, 2];

/// `UIDeviceFamily` as an Info.plist entry, from [`DEVICE_FAMILIES`].
pub(crate) fn ui_device_family_plist_entry() -> String {
    let items: String = DEVICE_FAMILIES
        .iter()
        .map(|f| format!("\n        <integer>{f}</integer>"))
        .collect();
    format!("<key>UIDeviceFamily</key>\n    <array>{items}\n    </array>")
}

/// The pbxproj `TARGETED_DEVICE_FAMILY` value (`"1,2"`), from [`DEVICE_FAMILIES`].
pub(crate) fn targeted_device_family() -> String {
    DEVICE_FAMILIES
        .iter()
        .map(|f| f.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// The runtime-server shell crate built + linked for `--ios` (default
/// runtime-server mode). This is `backend-ios-rs-shell`, NOT
/// `backend-ios-mobile`: the shell sits ABOVE the backend so it can
/// depend on first-party SDK crates that themselves depend on
/// `backend-ios-mobile`. The shell re-exports the
/// same `ios_main` / `ios_teardown` C symbols and keeps `[lib] name =
/// "backend_ios"`, so the Swift glue + `-l` flag are unchanged.
const IOS_AAS_SHELL_PACKAGE: &str = "backend-ios-rs-shell";
/// Minimum iOS for `actool`. Matches Info.plist's `MinimumOSVersion` and
/// the `ios16.0` in the swiftc target triples.
const IOS_DEPLOYMENT_TARGET: &str = "16.0";
const IOS_AAS_SHELL_LIB: &str = "backend_ios";

/// Whether the iOS process runs the user's app locally or acts as a
/// thin client connected to an runtime-server dev-host.
///
/// runtime-server carries the dev-server URL (`ws://host:port`) which
/// the CLI bakes into `Info.plist` as `IdealystDevEndpoint`. The
/// Swift glue reads that key and passes it to `ios_main`; if the
/// dev-server later restarts on a different port the wrapper has to
/// be rebuilt via `idealyst dev`.
#[derive(Clone, Debug)]
pub enum RunMode {
    Local,
    /// `endpoint`: full `ws://host:port` URL. Empty string means
    /// "no endpoint baked" — useful for one-shot installs of an
    /// AAS binary that will be wired up out-of-band. The wrapper
    /// won't connect to anything in that case.
    RuntimeServer { endpoint: String },
}

impl RunMode {
    fn is_runtime_server(&self) -> bool {
        matches!(self, RunMode::RuntimeServer { .. })
    }

    fn endpoint(&self) -> &str {
        match self {
            RunMode::Local => "",
            RunMode::RuntimeServer { endpoint } => endpoint.as_str(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunOptions {
    /// Build the Rust staticlib in release mode. Swift always
    /// compiles with `-O` regardless — Swift's debug build is
    /// painfully slow on iOS and these sources are trivial.
    pub release: bool,
    /// Selects between the local-mount path (default) and the runtime-server
    /// client path. Both produce a working `.app` for the simulator;
    /// runtime-server just swaps the staticlib + the Swift glue that mounts it.
    pub mode: RunMode,
    /// Where the wrapper Cargo.toml sources framework crates from.
    /// runtime-server mode requires this to be `Workspace` because the runtime-server shell
    /// crate is built directly out of the framework workspace.
    pub source: FrameworkSource,
    /// Cargo features to enable on the build. `idealyst dev` passes the
    /// wrapper's `dev` feature (→ `runtime-core/dev`) here so the Robot
    /// bridge auto-starts.
    pub user_features: Vec<String>,
    /// Force a clean reinstall: `simctl uninstall` the app before the
    /// fresh `install`, so even SpringBoard's executable cache is dropped.
    /// Wipes the app's persisted data (UserDefaults / Keychain / sandbox).
    /// The default flow already `terminate`s the running process before
    /// installing, which fixes the common "stale running binary" case
    /// without losing data; `clean` is the bigger hammer for when an
    /// install-over still resurfaces the old build.
    pub clean: bool,
    /// The simulator to run on, by name (`"iPad Pro 13-inch (M4)"`) or
    /// UDID. `None` reuses the first booted iOS simulator, or boots the
    /// first iPhone on the newest runtime. See [`simulator::select_simulator`].
    pub simulator: Option<String>,
    /// Environment the launched app gets, as `(name, value)`: `idealyst
    /// dev` passes everything it advertises to its apps
    /// (`IDEALYST_SERVER_URL`, `IDEALYST_TEST_DRIVER`, the robot relay URL,
    /// …). A simulator app does not inherit the launcher's environment;
    /// [`simctl_launch_env`] turns these into the `SIMCTL_CHILD_*`
    /// variables `simctl launch` delivers.
    pub env_vars: Vec<(String, String)>,
    /// Draw the app with the GPU renderer instead of UIKit widgets
    /// (`--ios --gpu`, [`build_ios::BuildOptions::gpu`]). Local mode only:
    /// the runtime-server shell is a UIKit renderer. The Swift host is the
    /// same; the bundle is assembled in its own directory.
    pub gpu: bool,
}

#[derive(Debug)]
pub struct RunArtifact {
    /// The `.app` bundle that was launched.
    pub app_bundle: PathBuf,
    /// UDID of the simulator the app is running on.
    pub simulator_udid: String,
    /// Mode the app was built in. runtime-server .app bundles only do something
    /// useful if a dev-host is also running on the configured URL.
    pub mode: RunMode,
}

pub fn run(project_dir: &Path, opts: RunOptions) -> Result<RunArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = build_ios::parse_manifest(&project_dir)?;
    if opts.gpu && opts.mode.is_runtime_server() {
        anyhow::bail!(
            "the GPU renderer runs the app in-process; runtime-server mode renders \
             with UIKit. Drop --gpu or the runtime-server flag"
        );
    }

    // ── 0. Resolve the target simulator UP FRONT ─────────────────
    // Before the (slow) build, so the person sees which simulator the app
    // is going to while it compiles — with an iPhone and an iPad both
    // booted, the implicit pick is otherwise a surprise at install time —
    // and so a mistyped `--simulator` fails without costing a build.
    let sim_choice = simulator::find_simulator(opts.simulator.as_deref())?;
    for line in sim_choice.report() {
        eprintln!("[run-ios] {line}");
    }

    // ── 1. Produce the staticlib for the chosen mode ─────────────
    let target_triple = build_ios::pick_target(false);
    // Capability-derived Info.plist permission keys. Only the local mode
    // has a wrapper to walk (and only local mode runs the app's own code
    // on-device — runtime-server mode runs it on the dev host, so the
    // device process needs no app permissions).
    let mut permission_plist = String::new();
    // Entitlements the capabilities need (local mode only, as above),
    // signed into the simulator bundle ad hoc in step 6.
    let mut capability_entitlements: (Vec<(String, Vec<String>)>, Vec<(String, String)>) = Default::default();
    // The wrapper manifest (local mode only) is what `cargo metadata` walks to
    // derive the linked frameworks from the dep graph. runtime-server mode
    // walks the shell crate's closure instead (step 4).
    let mut wrapper_manifest: Option<PathBuf> = None;
    let (lib_dir, lib_name) = match &opts.mode {
        RunMode::Local => {
            let artifact = build_ios::build(
                &project_dir,
                BuildOptions {
                    release: opts.release,
                    device: false,
                    source: opts.source.clone(),
                    user_features: opts.user_features.clone(),
                    gpu: opts.gpu,
                },
            )?;
            let manifest_path = artifact.wrapper_dir.join("Cargo.toml");
            let artifacts = ios_capability_artifacts(&manifest_path, &manifest.app.permissions);
            permission_plist = artifacts.plist;
            capability_entitlements = (artifacts.entitlements, artifacts.string_entitlements);
            wrapper_manifest = Some(manifest_path);
            let dir = artifact
                .staticlib
                .parent()
                .expect("staticlib has parent")
                .to_path_buf();
            let name = format!("{}_ios_wrapper", manifest.lib_name);
            (dir, name)
        }
        RunMode::RuntimeServer { .. } => {
            // runtime-server mode statically links the runtime-server shell crate out of
            // the framework workspace — there's no path through git.
            let workspace_root = opts.source.workspace_root().ok_or_else(|| anyhow::anyhow!(
                "runtime-server mode requires the idealyst framework workspace on disk \
                 (we build `backend-ios-mobile` with the `runtime-server` feature here); \
                 either run from inside a checkout or set IDEALYST_FRAMEWORK_PATH."
            ))?;
            build_runtime_server_shell(workspace_root, target_triple, opts.release)?;
            let profile = if opts.release { "release" } else { "debug" };
            let dir = workspace_root
                .join("target")
                .join(target_triple)
                .join(profile);
            (dir, IOS_AAS_SHELL_LIB.to_string())
        }
    };

    // ── 2. Lay out the bundle dir ────────────────────────────────
    let ios_subdir = if opts.mode.is_runtime_server() {
        "ios-runtime-server"
    } else if opts.gpu {
        "ios-gpu"
    } else {
        "ios"
    };
    let bundle_root = opts
        .source
        .wrapper_root(&project_dir)
        .join(&manifest.name)
        .join(ios_subdir);
    let swift_dir = bundle_root.join("swift");
    let executable_name = title_case_for_executable(&manifest.name);
    let app_bundle = bundle_root.join(format!("{executable_name}.app"));

    if app_bundle.exists() {
        fs::remove_dir_all(&app_bundle)
            .with_context(|| format!("clear stale {} before rebuild", app_bundle.display()))?;
    }
    fs::create_dir_all(&app_bundle).with_context(|| format!("create {}", app_bundle.display()))?;
    fs::create_dir_all(&swift_dir).with_context(|| format!("create {}", swift_dir.display()))?;

    // ── 3. Write Swift sources + bridging header ─────────────────
    // Per mode, like the bridging header below: the local delegate calls
    // the wrapper's link entry points, which the runtime-server shell
    // does not export.
    fs::write(
        swift_dir.join("AppDelegate.swift"),
        match &opts.mode {
            RunMode::Local => APP_DELEGATE_SWIFT,
            RunMode::RuntimeServer { .. } => APP_DELEGATE_AAS_SWIFT,
        },
    )?;
    fs::write(swift_dir.join("ViewController.swift"), view_controller_swift(&opts.mode))?;
    fs::write(
        swift_dir.join("BridgingHeader.h"),
        match &opts.mode {
            RunMode::Local => BRIDGING_HEADER_LOCAL_H,
            RunMode::RuntimeServer { .. } => BRIDGING_HEADER_AAS_H,
        },
    )?;

    // ── 4. swiftc: compile Swift + link executable ───────────────
    // Frameworks are DERIVED from the dep graph (base set + each SDK's
    // `[package.metadata.idealyst.ios].frameworks`), not hardcoded — a
    // screen-capture sim build must link ReplayKit or its class fails to load.
    // runtime-server mode has no wrapper: it links what the shell crate's own
    // dependency closure declares (backend-ios-mobile's GameController).
    let frameworks = match (&wrapper_manifest, &opts.mode) {
        (Some(m), _) => frameworks::collect_ios_frameworks(m)?,
        (None, RunMode::RuntimeServer { .. }) => {
            let workspace_root = opts.source.workspace_root().expect("checked when the shell was built");
            frameworks::collect_ios_frameworks_for_package(&workspace_root.join("Cargo.toml"), IOS_AAS_SHELL_PACKAGE)?
        }
        (None, RunMode::Local) => frameworks::collect_ios_frameworks(Path::new("/nonexistent"))?,
    };
    // SDK Swift files (`[package.metadata.idealyst.ios].runtime_swift`),
    // compiled beside the delegate. runtime-server mode has no wrapper and
    // so no SDKs.
    let sdk_swift = match &wrapper_manifest {
        Some(m) => swift_sources::collect_runtime_swift(m)?,
        None => Vec::new(),
    };
    let sdk_swift = swift_sources::stage(&sdk_swift, &swift_dir)?;
    let exe_path = app_bundle.join(&executable_name);
    compile_and_link(&swift_dir, &sdk_swift, &lib_dir, &lib_name, &exe_path, &frameworks)?;

    // ── 5. App-icon PNGs (optional) ──────────────────────────────
    // Generated directly into the .app bundle root because iOS
    // resolves `CFBundleIcons.CFBundleIconFiles` stems against
    // exactly that location, picking the matching `@1x` / `@2x` /
    // `@3x` PNG based on the runtime device density.
    let icon_plist_entries = sync_ios_icons_into_bundle(&project_dir, &app_bundle)?;

    // ── 5b. The app's `assets/` → `<App>.app/assets/`, where the UIKit
    // backend resolves `asset!` paths (`NSBundle.mainBundle.resourcePath`).
    ship_sim_bundle_assets(&project_dir, &app_bundle)?;

    // ── 5c. Launch screen → `Assets.car`. `UILaunchScreen` names a color
    // and image in a COMPILED asset catalog, so the hand-assembled bundle
    // runs `actool` itself (xcodebuild does it on the device path).
    if let Some(splash) = &manifest.app.splash {
        let xcassets = bundle_root.join("splash").join("Assets.xcassets");
        let _ = fs::remove_dir_all(&xcassets);
        sync_ios_splash_catalog(splash, &xcassets)?;
        compile_sim_asset_catalog(&xcassets, &app_bundle, &bundle_root.join("splash"))?;
    }

    // ── 6. Info.plist + PkgInfo ──────────────────────────────────
    fs::write(
        app_bundle.join("Info.plist"),
        render_info_plist(
            &manifest,
            &executable_name,
            &opts.mode,
            &icon_plist_entries,
            &permission_plist,
            &dev_env_plist_entry(
                &app_environment(&opts.env_vars, |k| std::env::var(k).ok()),
                opts.release,
            ),
        )?,
    )?;
    fs::write(app_bundle.join("PkgInfo"), b"APPL????")?;
    sign_simulator_entitlements(&manifest, &bundle_root, &app_bundle, capability_entitlements)?;

    // ── 6. Simulator: boot, then run the (re)install plan ─────────
    let udid = ensure_simulator_booted(&sim_choice.sim)?;
    let bundle_id = manifest.app.require_bundle_id()?;
    for step in reinstall_plan(opts.clean) {
        match step {
            SimStep::Terminate => terminate_app(&udid, bundle_id),
            SimStep::Uninstall => uninstall_app(&udid, bundle_id),
            SimStep::Install => install_app(&udid, &app_bundle)?,
            SimStep::Launch => launch_app(&udid, bundle_id, &opts.env_vars)?,
        }
    }

    Ok(RunArtifact {
        app_bundle,
        simulator_udid: udid,
        mode: opts.mode,
    })
}

/// Sign the simulator bundle ad hoc with the entitlements the app needs,
/// as Xcode's "Sign to Run Locally" does. The simulator runs unsigned apps,
/// but an entitlement check still reads the signature: without
/// `aps-environment` in it, `registerForRemoteNotifications` fails. No
/// entitlements, no signing — the bundle stays as it was built.
fn sign_simulator_entitlements(
    manifest: &Manifest,
    bundle_root: &Path,
    app_bundle: &Path,
    (arrays, strings): (Vec<(String, Vec<String>)>, Vec<(String, String)>),
) -> Result<()> {
    let arrays: Vec<(String, Vec<String>)> = manifest.app.links.entitlement().into_iter().chain(arrays).collect();
    let Some(plist) = capabilities::entitlements_plist(&arrays, &strings) else {
        return Ok(());
    };
    let path = bundle_root.join("App.entitlements");
    fs::write(&path, plist).with_context(|| format!("write {}", path.display()))?;
    let status = Command::new("codesign")
        .args(["--force", "--sign", "-", "--entitlements"])
        .arg(&path)
        .arg(app_bundle)
        .status()
        .context("run codesign")?;
    if !status.success() {
        anyhow::bail!("codesign of {} with its entitlements failed", app_bundle.display());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// runtime-server shell build
// ---------------------------------------------------------------------------

/// Cargo-build the workspace's iOS runtime-server shell crate for the chosen
/// target. The shell is a fixed, framework-side crate — no wrapper
/// generation here, because the runtime-server client doesn't depend on user
/// code (the user's `app()` runs on the dev-host, not in the iOS
/// process). One staticlib services every project; the per-project
/// metadata flows in through the .app bundle (Info.plist, launch screen,
/// runtime-server URL) and through the Swift glue.
fn build_runtime_server_shell(workspace_root: &Path, target: &str, release: bool) -> Result<()> {
    let manifest = workspace_root.join("Cargo.toml");
    let mut cmd = Command::new("cargo");
    // The shell crate enables `backend-ios-mobile/runtime-server`
    // unconditionally via its dep declaration, so there's no
    // `--features runtime-server` to pass here (the old
    // `backend-ios-mobile` package had its own such feature).
    cmd.args(["build", "--manifest-path"])
        .arg(&manifest)
        .args(["-p", IOS_AAS_SHELL_PACKAGE, "--target", target]);
    if release {
        cmd.arg("--release");
    }
    eprintln!(
        "[run-ios] cargo build -p {IOS_AAS_SHELL_PACKAGE} --target {target}{}",
        if release { " --release" } else { "" },
    );
    let status = cmd
        .status()
        .with_context(|| "spawn cargo to build the runtime-server shell")?;
    if !status.success() {
        anyhow::bail!("cargo build of {IOS_AAS_SHELL_PACKAGE} exited with {status}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Swift compile + link
// ---------------------------------------------------------------------------

fn compile_and_link(
    swift_dir: &Path,
    sdk_swift: &[PathBuf],
    lib_dir: &Path,
    lib_name: &str,
    output: &Path,
    frameworks: &[frameworks::Framework],
) -> Result<()> {
    // Target triple matches the rustc one. `build-ios::pick_target`
    // returned `aarch64-apple-ios-sim`; Swift's equivalent is
    // `arm64-apple-ios16.0-simulator`. We keep the deployment target
    // (16.0) in sync with Info.plist's `MinimumOSVersion`.
    let target = if cfg!(target_arch = "aarch64") {
        "arm64-apple-ios16.0-simulator"
    } else {
        "x86_64-apple-ios16.0-simulator"
    };
    let sdk_path = xcrun_sdk_path("iphonesimulator")?;
    let bridging = swift_dir.join("BridgingHeader.h");

    eprintln!("[run-ios] swiftc -target {target} → {}", output.display());

    let mut cmd = Command::new("xcrun");
    cmd.args(["-sdk", "iphonesimulator", "swiftc"])
        .args(["-target", target])
        .args(["-sdk"])
        .arg(&sdk_path)
        .args(["-import-objc-header"])
        .arg(&bridging)
        .arg("-emit-executable")
        .arg("-O")
        .args(["-o"])
        .arg(output)
        .arg(swift_dir.join("AppDelegate.swift"))
        .arg(swift_dir.join("ViewController.swift"))
        .args(sdk_swift)
        .arg("-L")
        .arg(lib_dir)
        .arg(format!("-l{lib_name}"));

    // Frameworks the Rust staticlib needs at link time, DERIVED from the dep
    // graph (base set + each SDK's declared frameworks) rather than hardcoded.
    // UIKit/Foundation must weak-link (objc2 back-deploy fix — see
    // `frameworks`); the other base frameworks (CoreGraphics/QuartzCore/
    // CoreText/CoreFoundation) and the SDK frameworks
    // (CoreMedia/CoreVideo C-symbol path, ReplayKit/AVFoundation classes)
    // strong-link. `-weak_framework` is the swiftc/ld spelling of the pbxproj
    // `ATTRIBUTES = (Weak, )`.
    for fw in frameworks {
        if fw.weak {
            cmd.args(["-Xlinker", "-weak_framework", "-Xlinker", &fw.name]);
        } else {
            cmd.args(["-framework", &fw.name]);
        }
    }

    let status = cmd.status().with_context(|| "spawn xcrun swiftc")?;

    if !status.success() {
        anyhow::bail!("swiftc exited with {status}");
    }
    Ok(())
}

fn xcrun_sdk_path(sdk: &str) -> Result<PathBuf> {
    let out = Command::new("xcrun")
        .args(["--sdk", sdk, "--show-sdk-path"])
        .output()
        .with_context(|| "spawn xcrun --show-sdk-path")?;
    if !out.status.success() {
        anyhow::bail!(
            "xcrun --sdk {sdk} --show-sdk-path failed: {}",
            String::from_utf8_lossy(&out.stderr),
        );
    }
    let path = String::from_utf8(out.stdout).context("xcrun output not utf-8")?;
    Ok(PathBuf::from(path.trim()))
}

// ---------------------------------------------------------------------------
// Info.plist render
// ---------------------------------------------------------------------------

/// Generate the iOS icon set into `app_bundle` and return the
/// CFBundleIcons XML snippet to splice into Info.plist. No-op when
/// the project has no `[package.metadata.idealyst.app.icon]` block
/// — returns an empty string and writes nothing.
pub(crate) fn sync_ios_icons_into_bundle(project_dir: &Path, app_bundle: &Path) -> Result<String> {
    let Some(config) = icon_gen::load_config_from_manifest(project_dir)? else {
        return Ok(String::new());
    };
    let block = config.resolved_for(icon_gen::Target::Ios);
    let Some(outs) = icon_gen::sync_ios_icons(Some(&block), app_bundle)? else {
        return Ok(String::new());
    };

    // CFBundleIconFiles is a stem list — iOS auto-resolves the
    // matching `@2x` / `@3x` file based on device density. Dedupe
    // here so we don't list `AppIcon60x60` twice for its 2x and 3x
    // entries.
    let mut stems: Vec<&str> = outs.entries.iter().map(|e| e.plist_stem.as_str()).collect();
    stems.sort();
    stems.dedup();
    let stem_xml: String = stems
        .iter()
        .map(|s| format!("            <string>{}</string>", xml_escape(s)))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(format!(
        "<key>CFBundleIcons</key>\n    <dict>\n        \
         <key>CFBundlePrimaryIcon</key>\n        <dict>\n            \
         <key>CFBundleIconFiles</key>\n            <array>\n{stem_xml}\n            \
         </array>\n        </dict>\n    </dict>"
    ))
}

/// Mirror the app crate's `assets/` into a hand-assembled simulator `.app`
/// at `<App>.app/assets/` (iOS bundles are flat: resources sit at the
/// bundle root). See [`build_ios::app_assets`].
pub(crate) fn ship_sim_bundle_assets(project_dir: &Path, app_bundle: &Path) -> Result<bool> {
    build_ios::app_assets::stage_app_assets(
        project_dir,
        &app_bundle.join(build_ios::app_assets::ASSETS_DIR),
    )
}

/// Generate an `Assets.xcassets/AppIcon` asset catalog under `dest_dir` (the
/// xcodebuild project root). Unlike [`sync_ios_icons_into_bundle`] (loose
/// PNGs for the hand-assembled simulator bundle), the catalog is what App
/// Store ingestion requires — `actool` compiles it and sets
/// `CFBundleIconName`. ALWAYS writes a catalog: if the project declares no
/// `[package.metadata.idealyst.app.icon]` block, every slot gets a generated
/// placeholder, so a valid icon ships by default. Used by the device-install
/// and App Store archive paths via [`device::prepare_xcode_project`].
pub(crate) fn sync_ios_asset_catalog_into_project(
    project_dir: &Path,
    dest_dir: &Path,
) -> Result<()> {
    let config = icon_gen::load_config_from_manifest(project_dir)?;
    let block = config.map(|c| c.resolved_for(icon_gen::Target::Ios));
    icon_gen::sync_ios_asset_catalog(block.as_ref(), dest_dir)?;
    Ok(())
}

/// What the app's capabilities add to an iOS build: Info.plist
/// usage-description entries and entitlements.
#[derive(Debug, Default)]
pub(crate) struct IosCapabilityArtifacts {
    /// Rendered `<key>…</key><string>…</string>` Info.plist entries.
    pub plist: String,
    /// `(key, values)` entitlements to sign into the app.
    pub entitlements: Vec<(String, Vec<String>)>,
    /// `(key, value)` entitlements to sign into the app.
    pub string_entitlements: Vec<(String, String)>,
}

/// Discover the capabilities the app's dependency graph declares, resolve
/// them against the app's reason strings, and render the iOS Info.plist
/// usage-description entries plus the entitlements they need. Warnings
/// (generic-reason fallback, unknown capability) and a one-line-per-permission
/// report are printed so an auto-added permission is never invisible. A
/// discovery error degrades to no entries with a warning rather than failing
/// the run — a permission gap shouldn't block `idealyst dev`.
pub(crate) fn ios_capability_artifacts(
    wrapper_manifest: &Path,
    app_reasons: &std::collections::BTreeMap<String, String>,
) -> IosCapabilityArtifacts {
    let discovered = match capabilities::discover(wrapper_manifest) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("warning: could not discover app capabilities: {e}");
            return IosCapabilityArtifacts::default();
        }
    };
    if discovered.is_empty() {
        return IosCapabilityArtifacts::default();
    }
    let resolved = capabilities::resolve(&discovered, app_reasons);
    for w in &resolved.warnings {
        eprintln!("warning: {w}");
    }
    for r in &resolved.report {
        println!("  iOS permission: {r}");
    }
    let plist = resolved
        .ios_plist
        .iter()
        .map(|(k, v)| {
            format!(
                "<key>{}</key>\n    <string>{}</string>",
                xml_escape(k),
                xml_escape(v)
            )
        })
        .collect::<Vec<_>>()
        .join("\n    ");
    IosCapabilityArtifacts {
        plist,
        entitlements: resolved.ios_entitlements,
        string_entitlements: resolved.ios_string_entitlements,
    }
}

fn render_info_plist(
    manifest: &Manifest,
    executable_name: &str,
    mode: &RunMode,
    icon_entries: &str,
    permission_entries: &str,
    dev_env_entry: &str,
) -> Result<String> {
    // No network-discovery advertisement (so no `NSBonjourServices` /
    // `NSLocalNetworkUsageDescription`): the Robot bridge writes a
    // per-process `~/.idealyst/apps/<name>-<pid>.json` registration file
    // the MCP server scans, and the dev-server URL is baked into
    // `IdealystDevEndpoint` for the runtime-server client.

    let endpoint_entry = match mode {
        RunMode::Local => String::new(),
        RunMode::RuntimeServer { .. } => format!(
            "<key>IdealystDevEndpoint</key>\n    <string>{endpoint}</string>",
            endpoint = xml_escape(mode.endpoint()),
        ),
    };
    // ATS local-networking exception. App Transport Security otherwise blocks
    // cleartext HTTP, which stops a dev build from reaching a server function /
    // `#[sse]` host running over plain `http://` on the host machine (the iOS
    // simulator shares the host's loopback, so `http://127.0.0.1:<port>` is the
    // usual dev target). `NSAllowsLocalNetworking` relaxes ATS for loopback and
    // `.local` hosts ONLY — it does not permit arbitrary-internet cleartext.
    //
    // This is dev-scoped by construction: `render_info_plist` only runs in the
    // `idealyst run`/`dev` path (keyed off `RunMode`), never release/distribution
    // packaging, so production builds keep full ATS.
    let dev_ats_entry = "<key>NSAppTransportSecurity</key>\n    <dict>\n        \
        <key>NSAllowsLocalNetworking</key>\n        <true/>\n    </dict>";
    // The Info.plist template has one `{{EXTRA_PLIST_ENTRIES}}`
    // splice point, so multiple plist additions (icon block,
    // runtime-server endpoint, dev ATS exception) get concatenated here.
    // Newline + 4-space indent keeps the rendered plist consistent with the
    // template's existing entries.
    // Custom URL schemes (`[package.metadata.idealyst.app.links]`). Local
    // mode only: the runtime-server delegate forwards no links, so a
    // declared scheme would open the shell and go nowhere.
    let url_types = match mode {
        RunMode::Local => manifest.app.links.plist_url_types(manifest.app.require_bundle_id()?),
        RunMode::RuntimeServer { .. } => String::new(),
    };
    // Core NFC tag lists (`[package.metadata.idealyst.app.nfc]`).
    let nfc_entries = manifest.app.nfc.plist_entries();
    let extra_entries = [
        icon_entries,
        endpoint_entry.as_str(),
        permission_entries,
        nfc_entries.as_str(),
        url_types.as_str(),
        dev_env_entry,
        dev_ats_entry,
    ]
    .iter()
    .filter(|s| !s.is_empty())
    .copied()
    .collect::<Vec<_>>()
    .join("\n    ");
    // Resolve bundle id eagerly so misconfigured manifests fail before
    // we render the plist (used to gate-keep IdealystAppId; now just
    // a sanity check).
    let _ = manifest.app.require_bundle_id()?;
    Ok(INFO_PLIST_TMPL
        .replace("{{APP_NAME}}", &xml_escape(&manifest.app.name))
        .replace("{{BUNDLE_ID}}", &xml_escape(manifest.app.require_bundle_id()?))
        .replace("{{EXECUTABLE}}", &xml_escape(executable_name))
        .replace("{{VERSION}}", &xml_escape(&manifest.app.version))
        .replace("{{BUILD_NUMBER}}", &xml_escape(&manifest.app.build_number))
        .replace("{{UI_DEVICE_FAMILY}}", &ui_device_family_plist_entry())
        .replace("{{LAUNCH_SCREEN}}", &launch_screen_plist_entry(manifest.app.splash.as_ref()))
        .replace("{{EXTRA_PLIST_ENTRIES}}", &extra_entries))
}

/// The ViewController source for `mode`. Identical for every project: the
/// launch screen lives in Info.plist + the asset catalog, not in Swift.
pub(crate) fn view_controller_swift(mode: &RunMode) -> &'static str {
    match mode {
        RunMode::Local => VIEW_CONTROLLER_LOCAL_SWIFT,
        RunMode::RuntimeServer { .. } => VIEW_CONTROLLER_AAS_SWIFT,
    }
}

/// The `UILaunchScreen` Info.plist entry. With a splash block it names the
/// colorset (and imageset) [`sync_ios_splash_catalog`] writes; without one
/// it is the empty dict, which iOS requires to launch full-screen and
/// draws as `systemBackground`.
pub(crate) fn launch_screen_plist_entry(splash: Option<&build_ios::SplashConfig>) -> String {
    let Some(splash) = splash else {
        return "<key>UILaunchScreen</key>\n    <dict/>".to_string();
    };
    let mut entries = format!(
        "\n        <key>UIColorName</key>\n        <string>{}</string>",
        icon_gen::IOS_SPLASH_COLOR_NAME,
    );
    if splash.light.logo.is_some() || splash.dark.logo.is_some() {
        entries.push_str(&format!(
            "\n        <key>UIImageName</key>\n        <string>{}</string>\n        \
             <key>UIImageRespectsSafeAreaInsets</key>\n        <true/>",
            icon_gen::IOS_SPLASH_IMAGE_NAME,
        ));
    }
    format!("<key>UILaunchScreen</key>\n    <dict>{entries}\n    </dict>")
}

/// Write the launch-screen colorset/imageset into `xcassets`.
pub(crate) fn sync_ios_splash_catalog(
    splash: &build_ios::SplashConfig,
    xcassets: &Path,
) -> Result<icon_gen::IosSplashAssets> {
    icon_gen::sync_ios_splash_catalog(&splash_spec(splash), xcassets)
}

/// Borrow a resolved [`build_ios::SplashConfig`] as `icon-gen`'s input.
fn splash_spec(splash: &build_ios::SplashConfig) -> icon_gen::SplashSpec<'_> {
    fn look(l: &build_ios::SplashLook) -> icon_gen::SplashLook<'_> {
        icon_gen::SplashLook { background: &l.background, logo: l.logo.as_deref() }
    }
    icon_gen::SplashSpec { light: look(&splash.light), dark: look(&splash.dark) }
}

/// Compile `xcassets` into `<app_bundle>/Assets.car` with `actool`, as
/// xcodebuild's CompileAssetCatalog step would. `scratch` receives the
/// partial Info.plist actool insists on writing; the launch-screen keys are
/// rendered by [`launch_screen_plist_entry`] instead.
fn compile_sim_asset_catalog(xcassets: &Path, app_bundle: &Path, scratch: &Path) -> Result<()> {
    let partial_plist = scratch.join("actool-partial.plist");
    let mut cmd = Command::new("xcrun");
    cmd.arg("actool")
        .arg(xcassets)
        .arg("--compile")
        .arg(app_bundle)
        .args(["--platform", "iphonesimulator"])
        .args(["--minimum-deployment-target", IOS_DEPLOYMENT_TARGET])
        .args(["--target-device", "iphone", "--target-device", "ipad"])
        .arg("--output-partial-info-plist")
        .arg(&partial_plist)
        .args(["--errors", "--warnings", "--output-format", "human-readable-text"]);
    let out = cmd.output().context("spawn `xcrun actool` (is Xcode installed?)")?;
    if !out.status.success() {
        anyhow::bail!(
            "actool failed compiling the launch screen catalog {}:\n{}{}",
            xcassets.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }
    Ok(())
}

pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// ---------------------------------------------------------------------------
// Simulator orchestration
// ---------------------------------------------------------------------------

/// Boot the simulator resolved before the build (see
/// [`simulator::find_simulator`]) if it isn't running. Returns its UDID. Also
/// opens Simulator.app so the window surfaces; on a fresh machine the boot
/// can take a few seconds. A simulator that was booted when the run started
/// is not re-checked: if it was shut down during the build, `simctl install`
/// fails loudly naming it.
fn ensure_simulator_booted(sim: &simulator::Simulator) -> Result<String> {
    if sim.booted {
        eprintln!("[run-ios] reusing booted simulator {} ({})", sim.name, sim.udid);
        // Make sure Simulator.app is visible.
        let _ = Command::new("open").args(["-a", "Simulator"]).status();
        return Ok(sim.udid.clone());
    }

    eprintln!("[run-ios] booting simulator {} ({})", sim.name, sim.udid);
    let status = Command::new("xcrun")
        .args(["simctl", "boot", &sim.udid])
        .status()
        .with_context(|| "spawn xcrun simctl boot")?;
    if !status.success() {
        anyhow::bail!("xcrun simctl boot exited with {status}");
    }
    // Surface the Simulator window.
    let _ = Command::new("open").args(["-a", "Simulator"]).status();

    wait_for_boot(&sim.udid)?;
    Ok(sim.udid.clone())
}

fn wait_for_boot(udid: &str) -> Result<()> {
    // `simctl bootstatus` blocks until the device has finished
    // booting. The `-b` flag means "wait for boot to complete".
    let status = Command::new("xcrun")
        .args(["simctl", "bootstatus", udid, "-b"])
        .status()
        .with_context(|| "spawn xcrun simctl bootstatus")?;
    if !status.success() {
        anyhow::bail!("xcrun simctl bootstatus exited with {status}");
    }
    // Belt-and-braces: bootstatus returns once Springboard is up,
    // but installs still occasionally race the first second. A short
    // pause here saves an obscure error from simctl install.
    thread::sleep(Duration::from_millis(500));
    let _ = Instant::now();
    Ok(())
}

/// One step in the simulator (re)install sequence run before the app comes
/// up. Modeled as data so [`reinstall_plan`] is a pure, testable function.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum SimStep {
    Terminate,
    Uninstall,
    Install,
    Launch,
}

/// Ordered simulator operations for a (re)install.
///
/// We ALWAYS `Terminate` first: `simctl install` does replace the on-disk
/// binary, but if the previous instance is still running, `launch` just
/// re-foregrounds the OLD process — the exact "I killed it by hand and it
/// still didn't update" trap (killing from the UI doesn't help; SpringBoard
/// keeps the process). `clean` additionally `Uninstall`s so SpringBoard
/// can't serve a cached executable at all, at the cost of the app's data.
fn reinstall_plan(clean: bool) -> Vec<SimStep> {
    let mut steps = vec![SimStep::Terminate];
    if clean {
        steps.push(SimStep::Uninstall);
    }
    steps.push(SimStep::Install);
    steps.push(SimStep::Launch);
    steps
}

/// Terminate any running instance of `bundle_id` on the simulator. Best
/// effort: `simctl terminate` exits non-zero when the app isn't running
/// ("found nothing to terminate"), which is the common case and not an
/// error for us — so we don't propagate the status.
fn terminate_app(udid: &str, bundle_id: &str) {
    eprintln!("[run-ios] simctl terminate {bundle_id} on {udid}");
    let _ = Command::new("xcrun")
        .args(["simctl", "terminate", udid, bundle_id])
        .output();
}

/// Uninstall `bundle_id` from the simulator so the next install is fully
/// fresh (clears SpringBoard's executable cache AND the app sandbox). Best
/// effort: a non-zero exit when the app isn't installed is expected, so we
/// log but don't fail the run.
fn uninstall_app(udid: &str, bundle_id: &str) {
    eprintln!("[run-ios] simctl uninstall {bundle_id} on {udid} (--clean)");
    let _ = Command::new("xcrun")
        .args(["simctl", "uninstall", udid, bundle_id])
        .output();
}

fn install_app(udid: &str, app: &Path) -> Result<()> {
    eprintln!("[run-ios] simctl install {} → {udid}", app.display());
    let status = Command::new("xcrun")
        .args(["simctl", "install", udid])
        .arg(app)
        .status()
        .with_context(|| "spawn xcrun simctl install")?;
    if !status.success() {
        anyhow::bail!("xcrun simctl install exited with {status}");
    }
    Ok(())
}

fn launch_app(udid: &str, bundle_id: &str, env_vars: &[(String, String)]) -> Result<()> {
    eprintln!("[run-ios] simctl launch {bundle_id} on {udid}");
    let mut cmd = Command::new("xcrun");
    cmd.args(["simctl", "launch", udid, bundle_id]);
    for (k, v) in simctl_launch_env(env_vars, |k| std::env::var(k).ok()) {
        cmd.env(k, v);
    }
    let status = cmd.status().with_context(|| "spawn xcrun simctl launch")?;
    if !status.success() {
        anyhow::bail!("xcrun simctl launch exited with {status}");
    }
    Ok(())
}

/// Dev-tooling variables a simulator app gets from the launcher's own
/// environment when the caller did not pass them: the robot relay URL
/// (`idealyst dev --local` exports it) and `IDEALYST_TEST_DRIVER`
/// (`idealyst test` sets it so an in-app self-test stands down).
const INHERITED_ENV: &[&str] = &["IDEALYST_ROBOT_RELAY_URL", "IDEALYST_TEST_DRIVER"];

/// The environment a dev app is handed: every explicit `env_vars` entry
/// (the last one of a name wins), then each [`INHERITED_ENV`] variable `get`
/// finds that the explicit list did not name (explicit wins).
///
/// Delivered twice: to `simctl launch` ([`simctl_launch_env`]) and into the
/// bundle's Info.plist ([`dev_env_plist_entry`]), for the launches that
/// carry no environment.
fn app_environment(
    env_vars: &[(String, String)],
    get: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, v) in env_vars {
        if let Some(slot) = out.iter_mut().find(|(name, _)| *name == k.as_str()) {
            slot.1 = v.clone();
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    for k in INHERITED_ENV {
        if !out.iter().any(|(name, _)| name == k) {
            if let Some(v) = get(k) {
                out.push(((*k).to_string(), v));
            }
        }
    }
    out
}

/// The `SIMCTL_CHILD_*` environment for `simctl launch`: [`app_environment`]
/// with the prefix.
///
/// `simctl launch` does NOT pass its own environment to the app; it
/// forwards only variables prefixed `SIMCTL_CHILD_`, with the prefix
/// stripped. A variable set on the `xcrun` process unprefixed never
/// reaches the app — which is how `IDEALYST_SERVER_URL` went missing and
/// every `#[server]` call of a `--port`-moved dev server dialled the app's
/// compiled-in fallback port. The simulator shares the host's network
/// stack, so loopback URLs are reachable as-is.
pub fn simctl_launch_env(
    env_vars: &[(String, String)],
    get: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    app_environment(env_vars, get)
        .into_iter()
        .map(|(k, v)| (format!("SIMCTL_CHILD_{k}"), v))
        .collect()
}

/// The Info.plist key the app delegate restores the environment from.
const DEV_ENV_PLIST_KEY: &str = "IdealystDevEnv";

/// `env` as the [`DEV_ENV_PLIST_KEY`] dictionary, or nothing for a release
/// build (which carries no dev addresses) and for an empty environment.
///
/// Only `simctl launch` gives the app an environment: reopened from the
/// home screen it starts with none, so it lost its dev server, the robot
/// relay and the bridge port file. The delegate's `main` sets these before
/// anything else runs.
fn dev_env_plist_entry(env: &[(String, String)], release: bool) -> String {
    if release || env.is_empty() {
        return String::new();
    }
    let entries: String = env
        .iter()
        .map(|(k, v)| {
            format!(
                "\n        <key>{}</key>\n        <string>{}</string>",
                xml_escape(k),
                xml_escape(v),
            )
        })
        .collect();
    format!("<key>{DEV_ENV_PLIST_KEY}</key>\n    <dict>{entries}\n    </dict>")
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Title-case a cargo package name for use as the .app executable
/// name (e.g., `docs` → `Docs`, `my-app` → `MyApp`). Stripped of
/// anything Xcode would dislike inside a bundle.
pub(crate) fn title_case_for_executable(s: &str) -> String {
    let mut out = String::new();
    for word in s.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()) {
        let mut chars = word.chars();
        if let Some(c) = chars.next() {
            for u in c.to_uppercase() {
                out.push(u);
            }
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        // Fallback for pathological names; should never hit.
        "App".to_string()
    } else {
        out
    }
}

/// Shared test fixtures for this crate, reused by the [`device`] submodule's
/// unit tests. Only compiled under `#[cfg(test)]`.
#[cfg(test)]
pub(crate) mod tests_support {
    use build_ios::{AppMetadata, Manifest, WebMetadata};

    /// A minimal manifest with a bundle id and no splash block —
    /// enough to exercise plist / project rendering without touching disk.
    pub(crate) fn fake_manifest() -> Manifest {
        Manifest {
            name: "demo".to_string(),
            lib_name: "demo".to_string(),
            app: AppMetadata {
                name: "Demo".to_string(),
                bundle_id: Some("ai.example.demo".to_string()),
                version: "0.0.1".to_string(),
                build_number: "1".to_string(),
                splash: None,
                targets: Vec::new(),
                server_bin: None,
                server_manifest: None,
                server_port: 3000,
                worker_bin: None,
                worker_manifest: None,
                web: WebMetadata::default(),
                macos: Default::default(),
                permissions: Default::default(),
                links: Default::default(),
                android: Default::default(),
                nfc: Default::default(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_ios::{AppMetadata, Manifest};

    fn kv(k: &str, v: &str) -> (String, String) {
        (k.to_string(), v.to_string())
    }

    /// Regression (#4284): a dev app reopened from the simulator's home
    /// screen had no `IDEALYST_SERVER_URL`, `IDEALYST_ROBOT_RELAY_URL` or
    /// `IDEALYST_BRIDGE_PORT_FILE`, which only `simctl launch` passed. The
    /// bundle carries the launch's environment, and each delegate restores
    /// it before UIKit (and so anything that could start a thread) runs,
    /// without overwriting what a launch did pass.
    #[test]
    fn regression_4284_a_home_screen_relaunch_keeps_the_dev_environment() {
        let explicit = [
            kv("IDEALYST_SERVER_URL", "http://127.0.0.1:3595"),
            kv("IDEALYST_BRIDGE_PORT_FILE", "/p/a & b/.idealyst/bridge.port"),
        ];
        let relay = |k: &str| (k == "IDEALYST_ROBOT_RELAY_URL").then(|| "ws://127.0.0.1:9".to_string());
        let env = app_environment(&explicit, relay);
        let launched: Vec<_> = simctl_launch_env(&explicit, relay)
            .into_iter()
            .map(|(k, v)| (k.trim_start_matches("SIMCTL_CHILD_").to_string(), v))
            .collect();
        assert_eq!(env, launched, "the bundle and the launch carry one environment");

        let entry = dev_env_plist_entry(&env, false);
        let plist =
            render_info_plist(&fake_manifest(), "demo", &RunMode::Local, "", "", &entry).unwrap();
        let dict = plist.split("<key>IdealystDevEnv</key>").nth(1).expect("the dictionary");
        let dict = &dict[..dict.find("</dict>").unwrap()];
        for (k, v) in [
            ("IDEALYST_SERVER_URL", "http://127.0.0.1:3595"),
            ("IDEALYST_BRIDGE_PORT_FILE", "/p/a &amp; b/.idealyst/bridge.port"),
            ("IDEALYST_ROBOT_RELAY_URL", "ws://127.0.0.1:9"),
        ] {
            assert!(dict.contains(&format!("<key>{k}</key>\n        <string>{v}</string>")), "{dict}");
        }
        assert_eq!(dev_env_plist_entry(&env, true), "", "a release build carries none");

        for delegate in [APP_DELEGATE_SWIFT, APP_DELEGATE_AAS_SWIFT] {
            let main = &delegate[delegate.find("static func main()").expect("its own main")..];
            let restore = main.find("restoreDevEnvironment()").expect("restores");
            assert!(restore < main.find("UIApplicationMain(").unwrap(), "before UIKit starts");
            assert!(delegate.contains("forInfoDictionaryKey: \"IdealystDevEnv\""));
            assert!(delegate.contains("setenv(name, value, 0)"), "a launch variable wins");
        }
    }

    /// Regression: `idealyst dev --ios --local --port 3620` advertised
    /// `IDEALYST_SERVER_URL=http://127.0.0.1:3620` to its apps, but the
    /// simulator launch forwarded only the relay URL and the test-driver
    /// flag, so `server::dev_base_url()` read `None` and every server call
    /// went to the app's compiled-in port. Every variable the caller
    /// passes must reach the app as `SIMCTL_CHILD_<name>`.
    #[test]
    fn regression_simctl_launch_forwards_every_session_variable() {
        let session = vec![
            kv("IDEALYST_SERVER_URL", "http://127.0.0.1:3620"),
            kv("IDEALYST_TEST_DRIVER", "1"),
            kv("IDEALYST_ROBOT_RELAY_URL", "ws://127.0.0.1:65345"),
            kv("IDEALYST_BRIDGE_PORT_FILE", "/p/.idealyst/bridge.port"),
        ];
        let env = simctl_launch_env(&session, |_| None);
        for (k, v) in &session {
            let want = (format!("SIMCTL_CHILD_{k}"), v.clone());
            assert!(env.contains(&want), "{want:?} missing from {env:?}");
        }
        assert_eq!(env.len(), session.len(), "{env:?}");
        assert!(env.iter().all(|(k, _)| k.starts_with("SIMCTL_CHILD_")), "unprefixed never reaches the app: {env:?}");
    }

    /// `idealyst run ios` passes no list: the relay URL and the
    /// test-driver flag still come from the launcher's environment, and an
    /// explicit value beats an inherited one.
    #[test]
    fn simctl_launch_env_inherits_dev_tooling_variables_explicit_wins() {
        let inherited = |k: &str| match k {
            "IDEALYST_ROBOT_RELAY_URL" => Some("ws://127.0.0.1:1".to_string()),
            "IDEALYST_TEST_DRIVER" => Some("1".to_string()),
            "IDEALYST_SERVER_URL" => Some("http://127.0.0.1:9".to_string()),
            _ => None,
        };
        let env = simctl_launch_env(&[], inherited);
        assert!(env.contains(&kv("SIMCTL_CHILD_IDEALYST_ROBOT_RELAY_URL", "ws://127.0.0.1:1")));
        assert!(env.contains(&kv("SIMCTL_CHILD_IDEALYST_TEST_DRIVER", "1")));
        assert!(!env.iter().any(|(k, _)| k == "SIMCTL_CHILD_IDEALYST_SERVER_URL"), "only the listed variables are inherited");

        let env = simctl_launch_env(&[kv("IDEALYST_ROBOT_RELAY_URL", "ws://127.0.0.1:2")], inherited);
        let relay: Vec<_> = env.iter().filter(|(k, _)| k == "SIMCTL_CHILD_IDEALYST_ROBOT_RELAY_URL").collect();
        assert_eq!(relay, vec![&kv("SIMCTL_CHILD_IDEALYST_ROBOT_RELAY_URL", "ws://127.0.0.1:2")]);
    }

    fn fake_manifest() -> Manifest {
        Manifest {
            name: "demo".to_string(),
            lib_name: "demo".to_string(),
            app: AppMetadata {
                name: "Demo".to_string(),
                bundle_id: Some("ai.example.demo".to_string()),
                version: "0.0.1".to_string(),
                build_number: "1".to_string(),
                splash: None,
                targets: Vec::new(),
                server_bin: None,
                server_manifest: None,
                server_port: 3000,
                worker_bin: None,
                worker_manifest: None,
                web: Default::default(),
                macos: Default::default(),
                permissions: Default::default(),
                links: Default::default(),
                android: Default::default(),
                nfc: Default::default(),
            },
        }
    }

    /// The dev/run Info.plist must carry the `NSAllowsLocalNetworking` ATS
    /// exception so a dev build can reach a cleartext `http://127.0.0.1` server
    /// function / `#[sse]` host (the iOS simulator shares the host loopback).
    /// It must NOT blanket-allow arbitrary cleartext loads — that would relax
    /// ATS for the whole internet, not just local dev.
    /// The sim plist declares the app's custom schemes in local mode; the
    /// runtime-server shell forwards no links, so it declares none.
    #[test]
    fn sim_plist_declares_url_schemes_in_local_mode_only() {
        let mut m = fake_manifest();
        m.app.links.schemes = vec!["demo".into()];
        let local = render_info_plist(&m, "demo", &RunMode::Local, "", "", "").unwrap();
        assert!(local.contains("<key>CFBundleURLTypes</key>"), "{local}");
        let aas = RunMode::RuntimeServer { endpoint: "ws://127.0.0.1:4000".to_string() };
        let shell = render_info_plist(&m, "demo", &aas, "", "", "").unwrap();
        assert!(!shell.contains("CFBundleURLTypes"));
    }

    /// REGRESSION: runtime-server mode compiled the LOCAL `AppDelegate.swift`
    /// (which called `ios_set_launch_path`) against a bridging header that
    /// never declared it — a Swift compile error. Each mode's delegate may
    /// only call the Rust symbols its own header declares.
    #[test]
    fn regression_each_delegate_calls_only_symbols_its_header_declares() {
        fn calls(swift: &str) -> Vec<String> {
            swift
                .match_indices("ios_")
                .filter_map(|(i, _)| {
                    let rest = &swift[i..];
                    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
                    rest[end..].starts_with('(').then(|| rest[..end].to_string())
                })
                .collect()
        }
        let pairs = [
            (APP_DELEGATE_SWIFT, BRIDGING_HEADER_LOCAL_H),
            (APP_DELEGATE_AAS_SWIFT, BRIDGING_HEADER_AAS_H),
        ];
        for (delegate, header) in pairs {
            for symbol in calls(delegate) {
                assert!(
                    header.contains(&format!("{symbol}(")),
                    "delegate calls `{symbol}` but its bridging header doesn't declare it"
                );
            }
        }
        // The local delegate forwards both link moments.
        let local = calls(APP_DELEGATE_SWIFT);
        assert!(local.contains(&"ios_launch_url".to_string()));
        assert!(local.contains(&"ios_open_url".to_string()));
    }

    #[test]
    fn dev_plist_allows_local_networking_but_not_arbitrary_loads() {
        for mode in [
            RunMode::Local,
            RunMode::RuntimeServer {
                endpoint: "ws://127.0.0.1:4000".to_string(),
            },
        ] {
            let plist = render_info_plist(&fake_manifest(), "demo", &mode, "", "", "")
                .expect("render plist");
            assert!(
                plist.contains("<key>NSAppTransportSecurity</key>"),
                "ATS dict missing for {mode:?}"
            );
            assert!(
                plist.contains("<key>NSAllowsLocalNetworking</key>"),
                "local-networking exception missing for {mode:?}"
            );
            assert!(
                !plist.contains("NSAllowsArbitraryLoads"),
                "must not blanket-allow arbitrary cleartext for {mode:?}"
            );
            // Exactly one ATS dict — no accidental duplication across the
            // concatenated extra-entry list.
            assert_eq!(plist.matches("NSAppTransportSecurity").count(), 1);
        }
    }

    /// Default (`--clean` off) must still terminate the running instance
    /// before installing, or `launch` re-foregrounds the stale process and
    /// the app appears not to update even after a manual kill. Order matters:
    /// Terminate strictly precedes Install, which precedes Launch.
    #[test]
    fn reinstall_plan_default_terminates_before_install() {
        assert_eq!(
            reinstall_plan(false),
            vec![SimStep::Terminate, SimStep::Install, SimStep::Launch],
        );
    }

    /// `--clean` inserts an Uninstall between Terminate and Install so
    /// SpringBoard's cached executable is dropped, guaranteeing a fresh binary.
    #[test]
    fn reinstall_plan_clean_uninstalls_between_terminate_and_install() {
        assert_eq!(
            reinstall_plan(true),
            vec![
                SimStep::Terminate,
                SimStep::Uninstall,
                SimStep::Install,
                SimStep::Launch,
            ],
        );
    }

    /// Regression: the simulator Info.plist had no `UIDeviceFamily`, so on
    /// an iPad simulator the app ran in iPhone compatibility mode. It must
    /// declare iPhone + iPad, in both run modes.
    #[test]
    fn regression_sim_plist_declares_iphone_and_ipad_device_family() {
        for mode in [
            RunMode::Local,
            RunMode::RuntimeServer { endpoint: String::new() },
        ] {
            let plist = render_info_plist(&fake_manifest(), "demo", &mode, "", "", "")
                .expect("render plist");
            assert!(
                plist.contains(
                    "<key>UIDeviceFamily</key>\n    <array>\n        <integer>1</integer>\n        \
                     <integer>2</integer>\n    </array>"
                ),
                "UIDeviceFamily [1, 2] missing for {mode:?}:\n{plist}"
            );
            assert!(!plist.contains("{{"), "unsubstituted placeholder:\n{plist}");
        }
    }

    /// The plist entry and the pbxproj setting come from one list.
    #[test]
    fn device_family_renders_from_one_source() {
        assert_eq!(DEVICE_FAMILIES, &[1, 2]);
        assert_eq!(targeted_device_family(), "1,2");
        let entry = ui_device_family_plist_entry();
        for f in DEVICE_FAMILIES {
            assert!(entry.contains(&format!("<integer>{f}</integer>")), "{entry}");
        }
    }

    /// `asset!("images/logo.png")` on the simulator reads
    /// `<App>.app/assets/images/logo.png` (`NSBundle.mainBundle.resourcePath`).
    #[test]
    fn ios_bundle_ships_assets_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("app");
        std::fs::create_dir_all(project.join("assets/images")).unwrap();
        std::fs::write(project.join("assets/images/logo.png"), b"png").unwrap();
        let app_bundle = tmp.path().join("ios/Demo.app");
        std::fs::create_dir_all(&app_bundle).unwrap();
        assert!(ship_sim_bundle_assets(&project, &app_bundle).unwrap());
        assert!(app_bundle.join("assets/images/logo.png").is_file());
    }

    fn splash(logo: Option<&str>) -> build_ios::SplashConfig {
        let look = |bg: &str| build_ios::SplashLook {
            background: bg.to_string(),
            logo: logo.map(std::path::PathBuf::from),
        };
        build_ios::SplashConfig { light: look("#1A1A2E"), dark: look("#000000") }
    }

    /// Regression: the launch screen was an empty `UILaunchScreen` dict on
    /// every build, so a configured splash never reached the OS launch
    /// screen. Both rendered plists must name the catalog's color + image.
    #[test]
    fn regression_info_plists_name_the_splash_catalog_entries() {
        let mut m = fake_manifest();
        m.app.splash = Some(splash(Some("/p/logo.svg")));
        let sim = render_info_plist(&m, "demo", &RunMode::Local, "", "", "").unwrap();
        let device = device::render_device_info_plist(&m, "Demo", "", "").unwrap();
        for plist in [sim, device] {
            assert!(!plist.contains("{{LAUNCH_SCREEN}}"), "{plist}");
            assert!(plist.contains("<key>UIColorName</key>\n        <string>LaunchBackground</string>"), "{plist}");
            assert!(plist.contains("<key>UIImageName</key>\n        <string>LaunchLogo</string>"), "{plist}");
        }
    }

    #[test]
    fn launch_screen_entry_per_splash_shape() {
        assert_eq!(launch_screen_plist_entry(None), "<key>UILaunchScreen</key>\n    <dict/>");
        let color_only = launch_screen_plist_entry(Some(&splash(None)));
        assert!(color_only.contains("UIColorName"));
        assert!(!color_only.contains("UIImageName"));
    }

    /// The ViewController mounts on load; nothing substitutes into it.
    #[test]
    fn view_controllers_mount_immediately_with_no_placeholders() {
        for mode in [RunMode::Local, RunMode::RuntimeServer { endpoint: String::new() }] {
            let swift = view_controller_swift(&mode);
            assert!(!swift.contains("{{"), "unsubstituted placeholder in {swift}");
            assert!(!swift.contains("asyncAfter"), "mount must not be delayed");
        }
    }
}
