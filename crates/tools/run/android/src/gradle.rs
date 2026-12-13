//! An app built from a Gradle project of its own, with plain cargo.
//!
//! The CLI's Android path compiles the Kotlin runtime and assembles the
//! APK itself (kotlinc, aapt2, d8, apksigner). This module is for an
//! author who builds with Gradle instead: [`build`] writes one Gradle
//! *library module* holding everything the app's Rust side brings,
//! read from the app's `Cargo.toml` and its dependency graph:
//!
//! ```text
//! <module>/
//!   build.gradle.kts                 com.android.library, the Maven
//!                                    dependencies (the pinned AndroidX closure
//!                                    plus every library an SDK declares)
//!   src/main/AndroidManifest.xml     the SDKs' manifest fragments, and the
//!                                    `io.idealyst.native_lib` meta-data
//!   src/main/kotlin/                 the framework's Kotlin runtime and every
//!                                    SDK's `runtime_kotlin`
//!   src/main/java/                   every SDK's `runtime_java`
//!   src/main/res/                    every SDK's `res`
//!   src/main/jniLibs/<abi>/          the app, built per ABI with the NDK
//! ```
//!
//! The native library comes from a shim crate under the app's target dir
//! (`<target>/idealyst-pack/android/<app>/`, see [`build_ios::shim`]): a
//! `cdylib` whose `src/lib.rs` is `idealyst::android_entry!(<app>);`. Its
//! JNI exports belong to the framework's fixed-package
//! `io.idealyst.runtime.NativeBridge`, so nothing is generated per app
//! package. The app's Activity is `io.idealyst.runtime.IdealystActivity`.
//!
//! [`new_project`] writes a Gradle project around that module: an `app`
//! module whose manifest names `IdealystActivity` (with the
//! `configChanges` the framework relies on), and whose `preBuild` runs
//! `idealyst-pack gradle build` first.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use build_ios::shim::{self, ShimSpec};
use build_ios::Manifest;

use crate::kotlin_runtime;
use crate::sdk_manifest::SdkManifestContributions;

/// The API level the native library links against, as in the CLI's
/// builds (its clang wrapper is `<triple>21-clang`).
const MIN_SDK: u32 = 21;
/// `compileSdk` / `targetSdk` of the generated modules.
const COMPILE_SDK: u32 = 35;
/// The Android Gradle Plugin and Kotlin plugin the project template pins.
const AGP_VERSION: &str = "8.12.0";
const KOTLIN_VERSION: &str = "2.1.20";

/// The Android shim: a cdylib whose one line is `idealyst::android_entry!`.
fn shim_spec(gpu: bool) -> ShimSpec<'static> {
    ShimSpec {
        platform: "android",
        crate_type: "cdylib",
        entry_macro: "android_entry",
        features: if gpu { &["gpu"] } else { &[] },
        generated_by: "idealyst-pack gradle",
    }
}

/// What [`build`] builds.
#[derive(Clone, Debug)]
pub struct GradleOptions {
    /// Android ABIs (`arm64-v8a`, `x86_64`, `armeabi-v7a`, `x86`). Empty
    /// means `arm64-v8a`.
    pub abis: Vec<String>,
    /// Build the Rust side with `--release`.
    pub release: bool,
    /// Draw with the GPU renderer (`idealyst`'s `gpu` feature).
    pub gpu: bool,
}

/// What [`build`] wrote.
#[derive(Debug)]
pub struct GradleReport {
    pub module_dir: PathBuf,
    /// One per ABI: `src/main/jniLibs/<abi>/lib<name>.so`.
    pub native_libs: Vec<PathBuf>,
    /// The library name `IdealystActivity` loads.
    pub native_lib: String,
    /// The Maven coordinates the module depends on.
    pub dependencies: Vec<String>,
}

/// The rustc triple and NDK clang prefix for an Android ABI.
pub fn abi_target(abi: &str) -> Result<(&'static str, &'static str)> {
    match abi {
        "arm64-v8a" => Ok(("aarch64-linux-android", "aarch64-linux-android")),
        "x86_64" => Ok(("x86_64-linux-android", "x86_64-linux-android")),
        "armeabi-v7a" => Ok(("armv7-linux-androideabi", "armv7a-linux-androideabi")),
        "x86" => Ok(("i686-linux-android", "i686-linux-android")),
        other => bail!("unknown Android ABI {other:?}: expected arm64-v8a, x86_64, armeabi-v7a or x86"),
    }
}

/// Generate the shim, build it per ABI, and write the library module into
/// `module_dir`. What the project's `preBuild` runs.
pub fn build(project_dir: &Path, module_dir: &Path, opts: &GradleOptions) -> Result<GradleReport> {
    let project_dir = canonical(project_dir)?;
    let manifest = build_ios::parse_manifest(&project_dir)?;
    let spec = shim_spec(opts.gpu);
    let shim_dir = shim::write_shim(&project_dir, &manifest, &spec)?;
    fs::create_dir_all(module_dir).with_context(|| format!("create {}", module_dir.display()))?;
    let module_dir = canonical(module_dir)?;
    let dependencies = write_module(&manifest, &shim_dir, &module_dir, &spec)?;

    let abis: Vec<String> = if opts.abis.is_empty() { vec!["arm64-v8a".to_string()] } else { opts.abis.clone() };
    let toolchain = build_android::ndk_toolchain_bin(&ndk_home()?)?;
    let jni_libs = module_dir.join("src/main/jniLibs");
    let mut native_libs = Vec::new();
    for abi in &abis {
        let (triple, clang) = abi_target(abi)?;
        shim::require_rust_target(triple, &format!("leave {abi} out of --abis"))?;
        let env = ndk_env(&toolchain, triple, clang)?;
        let built = shim::build(&project_dir, &shim_dir, &manifest, &spec, triple, opts.release, &env)?;
        let dest_dir = jni_libs.join(abi);
        fs::create_dir_all(&dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;
        let dest = dest_dir.join(spec.artifact_file(&manifest));
        fs::copy(&built, &dest).with_context(|| format!("copy {} → {}", built.display(), dest.display()))?;
        native_libs.push(dest);
    }
    Ok(GradleReport { module_dir, native_libs, native_lib: spec.lib_name(&manifest), dependencies })
}

/// The NDK the native library links with: `ANDROID_NDK_HOME`, else the
/// newest `ndk/<version>` of the Android SDK (`ANDROID_HOME`,
/// `ANDROID_SDK_ROOT`, or `~/Library/Android/sdk`).
fn ndk_home() -> Result<PathBuf> {
    if let Ok(home) = std::env::var("ANDROID_NDK_HOME") {
        let home = PathBuf::from(home);
        if !home.is_dir() {
            bail!("ANDROID_NDK_HOME={} is not a directory", home.display());
        }
        return Ok(home);
    }
    let sdk = std::env::var("ANDROID_HOME")
        .or_else(|_| std::env::var("ANDROID_SDK_ROOT"))
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| Path::new(&h).join("Library/Android/sdk")))
        .context("no Android SDK: set ANDROID_NDK_HOME or ANDROID_HOME")?;
    let mut versions: Vec<PathBuf> = fs::read_dir(sdk.join("ndk"))
        .with_context(|| format!("no NDK under {}/ndk: set ANDROID_NDK_HOME", sdk.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort_by(|a, b| version_key(a).cmp(&version_key(b)));
    versions.pop().ok_or_else(|| anyhow::anyhow!("no NDK under {}/ndk: set ANDROID_NDK_HOME", sdk.display()))
}

fn version_key(p: &Path) -> Vec<u64> {
    p.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.split('.').map(|part| part.parse().unwrap_or(0)).collect())
        .unwrap_or_default()
}

/// The cargo and cc-rs variables that point an Android cross-compile at
/// the NDK, as the CLI's wrapper `.cargo/config.toml` does: the per-API
/// clang wrapper as linker, `llvm-ar`, and 16 KB ELF segment alignment
/// (devices with 16 KB pages, Android 15+, otherwise load the library in
/// a compatibility mode behind a warning, and Play requires it).
fn ndk_env(toolchain: &Path, triple: &str, clang_prefix: &str) -> Result<Vec<(String, String)>> {
    let clang = toolchain.join(format!("{clang_prefix}{MIN_SDK}-clang"));
    if !clang.is_file() {
        bail!("no NDK clang wrapper at {}; is the NDK install complete?", clang.display());
    }
    let ar = toolchain.join("llvm-ar");
    let upper = triple.to_uppercase().replace('-', "_");
    let lower = triple.replace('-', "_");
    Ok(vec![
        (format!("CARGO_TARGET_{upper}_LINKER"), clang.display().to_string()),
        (format!("CARGO_TARGET_{upper}_RUSTFLAGS"), "-C link-arg=-Wl,-z,max-page-size=16384".to_string()),
        (format!("CC_{lower}"), clang.display().to_string()),
        (format!("AR_{lower}"), ar.display().to_string()),
    ])
}

/// Write the module's build file, manifest, sources and resources (no
/// compiling). Returns its Maven dependencies.
fn write_module(manifest: &Manifest, shim_dir: &Path, module_dir: &Path, spec: &ShimSpec<'_>) -> Result<Vec<String>> {
    let metadata = kotlin_runtime::cargo_metadata(&shim_dir.join("Cargo.toml"))?;
    let main = module_dir.join("src/main");
    let dependencies = kotlin_runtime::stage_for_gradle(&metadata, &main.join("kotlin"), &main.join("java"))?;
    let contributions = SdkManifestContributions::from_metadata(&metadata)?;
    contributions.stage_res(&main.join("res"))?;
    let application_id = manifest.app.require_bundle_id()?;
    build_ios::write_if_changed(
        &main.join("AndroidManifest.xml"),
        &render_library_manifest(&contributions, application_id, &spec.lib_name(manifest)),
    )?;
    build_ios::write_if_changed(
        &module_dir.join("build.gradle.kts"),
        &render_library_build(&library_namespace(application_id), &dependencies),
    )?;
    Ok(dependencies)
}

/// The library module's namespace: the app's id under `.idealyst`, so its
/// generated `R` never collides with the app module's.
fn library_namespace(application_id: &str) -> String {
    format!("{application_id}.idealyst")
}

/// The library module's manifest: the SDKs' fragments, and the meta-data
/// naming the native library `IdealystActivity` loads. Gradle's manifest
/// merger folds it into the app's.
pub fn render_library_manifest(contributions: &SdkManifestContributions, application_id: &str, native_lib: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!-- GENERATED by `idealyst-pack gradle build` from the app's dependency graph. -->
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    xmlns:tools="http://schemas.android.com/tools">
{root}
    <application>
        <meta-data android:name="io.idealyst.native_lib" android:value="{native_lib}" />
{application}
    </application>
</manifest>
"#,
        root = contributions.render_root(application_id),
        application = contributions.render_application(application_id),
    )
}

/// The library module's `build.gradle.kts`.
pub fn render_library_build(namespace: &str, dependencies: &[String]) -> String {
    let deps: String = dependencies.iter().map(|d| format!("    implementation(\"{d}\")\n")).collect();
    format!(
        r#"// GENERATED by `idealyst-pack gradle build` from the app's dependency graph,
// on every build. Change the app's Cargo.toml, not this file.
plugins {{
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}}

android {{
    namespace = "{namespace}"
    compileSdk = {COMPILE_SDK}
    defaultConfig {{
        minSdk = {MIN_SDK}
    }}
    compileOptions {{
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }}
}}

kotlin {{
    jvmToolchain(17)
}}

dependencies {{
{deps}}}
"#
    )
}

// ---------------------------------------------------------------------------
// The Gradle project
// ---------------------------------------------------------------------------

/// What [`new_project`] writes.
#[derive(Debug)]
pub struct NewProject {
    pub project_dir: PathBuf,
}

/// Write a Gradle project for the app at `project_dir` into `out`:
/// `settings.gradle.kts`, the root `build.gradle.kts`, `gradle.properties`,
/// an `app` module (yours to edit, written only where a file is missing)
/// and the generated `idealyst` module (written now, rewritten by every
/// build).
pub fn new_project(project_dir: &Path, out: &Path, gpu: bool) -> Result<NewProject> {
    let project_dir = canonical(project_dir)?;
    let manifest = build_ios::parse_manifest(&project_dir)?;
    fs::create_dir_all(out).with_context(|| format!("create {}", out.display()))?;
    let out = canonical(out)?;
    let application_id = manifest.app.require_bundle_id()?.to_string();

    let spec = shim_spec(gpu);
    let shim_dir = shim::write_shim(&project_dir, &manifest, &spec)?;
    write_module(&manifest, &shim_dir, &out.join("idealyst"), &spec)?;

    let project_arg = relative_project(&project_dir, &out);
    let files: Vec<(PathBuf, String)> = vec![
        (out.join("settings.gradle.kts"), settings_gradle(&manifest.app.name)),
        (out.join("build.gradle.kts"), root_build_gradle()),
        (out.join("gradle.properties"), "android.useAndroidX=true\norg.gradle.jvmargs=-Xmx2g\n".to_string()),
        (out.join("app/build.gradle.kts"), app_build_gradle(&application_id, &manifest, &project_arg, gpu)),
        (out.join("app/src/main/AndroidManifest.xml"), app_manifest(&manifest.app.name)),
    ];
    for (path, text) in files {
        if path.exists() {
            continue;
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        fs::write(&path, text).with_context(|| format!("write {}", path.display()))?;
    }
    Ok(NewProject { project_dir: out })
}

/// The app's directory as the app module's build file names it: relative
/// to the Gradle root (`rootDir`) when inside it, else absolute.
fn relative_project(project_dir: &Path, gradle_root: &Path) -> String {
    match gradle_root.strip_prefix(project_dir) {
        Ok(inner) => {
            let ups = inner.components().count();
            if ups == 0 { ".".to_string() } else { vec![".."; ups].join("/") }
        }
        Err(_) => project_dir.display().to_string(),
    }
}

fn settings_gradle(app_name: &str) -> String {
    format!(
        r#"// Written by `idealyst-pack gradle project`; yours to edit.
pluginManagement {{
    repositories {{
        google()
        mavenCentral()
        gradlePluginPortal()
    }}
}}
dependencyResolutionManagement {{
    repositories {{
        google()
        mavenCentral()
    }}
}}
rootProject.name = {app_name:?}
// `idealyst` is generated by `idealyst-pack gradle build` (see app/build.gradle.kts).
include(":app", ":idealyst")
"#
    )
}

fn root_build_gradle() -> String {
    format!(
        r#"// Written by `idealyst-pack gradle project`; yours to edit.
plugins {{
    id("com.android.application") version "{AGP_VERSION}" apply false
    id("com.android.library") version "{AGP_VERSION}" apply false
    id("org.jetbrains.kotlin.android") version "{KOTLIN_VERSION}" apply false
}}
"#
    )
}

/// The app module's build file. Its `buildRust` task runs
/// `idealyst-pack gradle build` (IDEALYST_PACK names another binary)
/// before every build, which rewrites the `idealyst` module.
pub fn app_build_gradle(application_id: &str, manifest: &Manifest, project: &str, gpu: bool) -> String {
    let gpu = if gpu { "\n        args(\"--gpu\")" } else { "" };
    format!(
        r#"// Written by `idealyst-pack gradle project`; yours to edit.
plugins {{
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}}

android {{
    namespace = "{application_id}"
    compileSdk = {COMPILE_SDK}
    defaultConfig {{
        applicationId = "{application_id}"
        minSdk = {MIN_SDK}
        targetSdk = {COMPILE_SDK}
        versionCode = {version_code}
        versionName = "{version}"
    }}
    compileOptions {{
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }}
}}

kotlin {{
    jvmToolchain(17)
}}

dependencies {{
    implementation(project(":idealyst"))
}}

// Build the Rust app and rewrite the `idealyst` module before anything
// compiles. `idealyst-pack` must be on PATH (or named by IDEALYST_PACK).
val buildRust by tasks.registering(Exec::class) {{
    val release = gradle.startParameter.taskNames.any {{ it.contains("Release") }}
    workingDir = rootDir
    executable = System.getenv("IDEALYST_PACK") ?: "idealyst-pack"
    // `rootProject.file` keeps an absolute path and resolves a relative
    // one against the Gradle root.
    args("gradle", "build", "--project", rootProject.file("{project}").absolutePath, "--out", rootProject.file("idealyst").absolutePath)
    if (release) {{
        args("--release")
    }}{gpu}
}}
tasks.named("preBuild") {{ dependsOn(buildRust) }}
"#,
        version_code = manifest.app.build_number.parse::<u64>().unwrap_or(1),
        version = manifest.app.version,
    )
}

/// The app module's manifest: `IdealystActivity` as the launcher, with the
/// `configChanges` the framework relies on (it assumes the Activity is
/// never recreated) and `singleTask` (a link re-delivers to the running
/// Activity instead of mounting a second app).
pub fn app_manifest(app_name: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Written by `idealyst-pack gradle project`; yours to edit. Keep the
     activity's configChanges: the framework assumes the Activity is never
     recreated, and hears about these changes through onConfigurationChanged. -->
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application
        android:label="{label}"
        android:theme="@android:style/Theme.DeviceDefault.Light.NoActionBar">
        <activity
            android:name="io.idealyst.runtime.IdealystActivity"
            android:exported="true"
            android:launchMode="singleTask"
            android:configChanges="orientation|screenSize|screenLayout|smallestScreenSize|keyboard|keyboardHidden|navigation|uiMode|density|fontScale">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
"#,
        label = xml_escape(app_name),
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn canonical(p: &Path) -> Result<PathBuf> {
    fs::canonicalize(p).with_context(|| format!("resolve {}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abis_map_to_rust_triples_and_ndk_clang() {
        assert_eq!(abi_target("arm64-v8a").unwrap(), ("aarch64-linux-android", "aarch64-linux-android"));
        assert_eq!(abi_target("armeabi-v7a").unwrap(), ("armv7-linux-androideabi", "armv7a-linux-androideabi"));
        assert!(abi_target("mips").is_err());
    }

    #[test]
    fn ndk_env_points_cargo_and_cc_at_the_api_level_clang() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("aarch64-linux-android21-clang"), "").unwrap();
        let env = ndk_env(tmp.path(), "aarch64-linux-android", "aarch64-linux-android").unwrap();
        let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert!(get("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER").unwrap().ends_with("aarch64-linux-android21-clang"));
        assert_eq!(
            get("CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS").as_deref(),
            Some("-C link-arg=-Wl,-z,max-page-size=16384")
        );
        assert!(get("CC_aarch64_linux_android").is_some() && get("AR_aarch64_linux_android").is_some());
        assert!(ndk_env(tmp.path(), "x86_64-linux-android", "x86_64-linux-android").is_err(), "missing clang");
    }

    /// The module names the library `IdealystActivity` loads, and carries
    /// the SDKs' fragments and every dependency.
    #[test]
    fn library_module_names_the_native_lib_and_its_dependencies() {
        let manifest = render_library_manifest(&SdkManifestContributions::default(), "com.example.app", "demo_android_shim");
        assert!(manifest.contains(r#"<meta-data android:name="io.idealyst.native_lib" android:value="demo_android_shim" />"#), "{manifest}");
        let build = render_library_build("com.example.app.idealyst", &["androidx.fragment:fragment:1.6.2".to_string()]);
        assert!(build.contains("id(\"com.android.library\")"), "{build}");
        assert!(build.contains("namespace = \"com.example.app.idealyst\""), "{build}");
        assert!(build.contains("    implementation(\"androidx.fragment:fragment:1.6.2\")\n"), "{build}");
    }

    #[test]
    fn app_manifest_keeps_the_activity_contract() {
        let m = app_manifest("Demo & Co");
        assert!(m.contains(r#"android:name="io.idealyst.runtime.IdealystActivity""#), "{m}");
        assert!(m.contains(r#"android:launchMode="singleTask""#), "{m}");
        for axis in ["orientation", "screenSize", "uiMode", "density", "fontScale", "keyboardHidden"] {
            assert!(m.contains(axis), "configChanges must list {axis}: {m}");
        }
        assert!(roxmltree::Document::parse(&m).is_ok(), "well-formed: {m}");
    }

    /// Regression: the task joined `$rootDir/` onto an absolute app path
    /// (`/root/Users/…`), and the first build failed to find the app.
    #[test]
    fn regression_app_build_resolves_an_absolute_project_path() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[package.metadata.idealyst.app]\nname = \"Demo\"\nbundle_id = \"com.example.demo\"\n",
        )
        .unwrap();
        let manifest = build_ios::parse_manifest(tmp.path()).unwrap();
        let text = app_build_gradle("com.example.demo", &manifest, "/abs/app", false);
        assert!(text.contains(r#"rootProject.file("/abs/app").absolutePath"#), "{text}");
        assert!(!text.contains("$rootDir/"), "{text}");
        assert!(text.contains(r#"tasks.named("preBuild") { dependsOn(buildRust) }"#), "{text}");
    }

    #[test]
    fn relative_project_from_the_gradle_root() {
        assert_eq!(relative_project(Path::new("/app"), Path::new("/app/android")), "..");
        assert_eq!(relative_project(Path::new("/app"), Path::new("/app")), ".");
        assert_eq!(relative_project(Path::new("/app"), Path::new("/x")), "/app");
    }
}
