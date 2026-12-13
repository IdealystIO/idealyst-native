//! `idealyst-pack`: packaging steps for an idealyst app built with plain
//! cargo. See the `pack` library docs and `docs/web-without-cli.md`.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "idealyst-pack", version, about = "Package an idealyst app built with plain cargo")]
struct Cli {
    #[command(subcommand)]
    step: Step,
}

#[derive(Subcommand)]
enum Step {
    /// Turn a `.wasm` cargo built for wasm32-unknown-unknown into a page
    /// that loads: a staged bundle (index.html, content-addressed pkg/,
    /// service worker, icons). Works as the wasm32 target's cargo `runner`.
    Web {
        /// The module cargo built (`target/wasm32-unknown-unknown/<profile>/<bin>.wasm`).
        wasm: PathBuf,
        /// Where to stage the bundle. Default: `<bin>-web` beside the module.
        #[arg(long)]
        out: Option<PathBuf>,
        /// The app's Cargo.toml. Default: the workspace package with a bin
        /// named after the module.
        #[arg(long)]
        manifest_path: Option<PathBuf>,
        /// Release passes (wasm-opt). Default: the module is under `release/`.
        #[arg(long, conflicts_with = "debug")]
        release: bool,
        /// No release passes, whatever the module's path.
        #[arg(long)]
        debug: bool,
        /// Split at lazy boundaries (the module must be linked with --emit-relocs).
        #[arg(long, conflicts_with = "no_split")]
        split: bool,
        /// Keep lazy code in the main module (needs --export-table).
        #[arg(long)]
        no_split: bool,
        /// Gzip every staged file in place.
        #[arg(long)]
        gzip: bool,
        /// Write a .br beside every compressible staged file.
        #[arg(long)]
        brotli: bool,
        /// Build and run the app's premint-dump bin of this name and link
        /// its stylesheet (the module must be built with --cfg idealyst_premint).
        #[arg(long, value_name = "BIN")]
        premint: Option<String>,
        /// Then serve the bundle for a preview (default address 127.0.0.1:8080).
        #[arg(long, value_name = "ADDR", num_args = 0..=1, default_missing_value = "127.0.0.1:8080")]
        serve: Option<String>,
    },
    /// Wrap a macOS binary in a signed `<Name>.app` (plist, icon, assets,
    /// SDK bundles), as `idealyst run --macos` does.
    Macos {
        /// The binary cargo built.
        binary: PathBuf,
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Build the SDKs' nested bundles with the release profile.
        #[arg(long)]
        release: bool,
        /// `development` (the first Apple Development certificate, else ad
        /// hoc), `adhoc`, `none`, or a certificate name / SHA-1.
        #[arg(long, default_value = "development")]
        sign: String,
    },
    /// Put the runtime files and SDK artifacts a Windows app needs beside
    /// its `.exe`, with its assets.
    Windows {
        /// The `.exe` cargo built.
        exe: PathBuf,
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// The target triple the exe was built for (default: this host).
        #[arg(long)]
        target: Option<String>,
        /// Build SDK artifacts with the release profile.
        #[arg(long)]
        release: bool,
    },
    /// iOS through Xcode: build the app's staticlib and write what an Xcode
    /// target links and ships, or write a ready Xcode project.
    Xcode {
        #[command(subcommand)]
        action: XcodeAction,
    },
    /// Android through Gradle: build the app's native library and write a
    /// Gradle library module, or write a ready Gradle project.
    Gradle {
        #[command(subcommand)]
        action: GradleAction,
    },
    /// Build and run the app's premint-dump bin and write the stylesheet.
    Premint {
        /// The dump bin's name.
        #[arg(long, default_value = "premint-dump")]
        bin: String,
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Where to write the stylesheet.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum XcodeAction {
    /// Build the staticlib for Xcode's platform and archs and write
    /// idealyst.xcconfig, Info.plist, entitlements, the asset catalog,
    /// assets/ and SDK Swift files into --out. What the project's Run
    /// Script phase runs.
    Build {
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Where to write the outputs.
        #[arg(long)]
        out: PathBuf,
        /// Xcode's PLATFORM_NAME: iphonesimulator or iphoneos.
        #[arg(long, default_value = "iphonesimulator")]
        platform: String,
        /// Xcode's ARCHS, space-separated (default: this Mac's arch).
        #[arg(long, default_value = "")]
        archs: String,
        /// Xcode's CONFIGURATION; "Release" builds the Rust side with --release.
        #[arg(long, default_value = "Debug")]
        configuration: String,
        /// Draw with the GPU renderer instead of UIKit widgets.
        #[arg(long)]
        gpu: bool,
    },
    /// Write <out>/<Name>.xcodeproj, its Swift host (host/, kept where it
    /// exists) and a first idealyst/ directory.
    Project {
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Where the Xcode project goes. Default: <project>/ios.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Draw with the GPU renderer instead of UIKit widgets.
        #[arg(long)]
        gpu: bool,
    },
}

#[derive(Subcommand)]
enum GradleAction {
    /// Build the native library per ABI and write the Gradle library module
    /// (Kotlin runtime, SDK sources, manifest fragments, resources,
    /// dependencies, jniLibs/) into --out. What the project's preBuild runs.
    Build {
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// The module directory to write.
        #[arg(long)]
        out: PathBuf,
        /// Android ABIs, comma-separated (default arm64-v8a).
        #[arg(long, value_delimiter = ',')]
        abis: Vec<String>,
        /// Build the Rust side with --release.
        #[arg(long)]
        release: bool,
        /// Draw with the GPU renderer instead of Android views.
        #[arg(long)]
        gpu: bool,
    },
    /// Write a Gradle project (settings, an app module launching
    /// IdealystActivity, and a first idealyst module) into --out.
    Project {
        /// The app's directory.
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Where the Gradle project goes. Default: <project>/android.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Draw with the GPU renderer instead of Android views.
        #[arg(long)]
        gpu: bool,
    },
}

fn main() -> Result<()> {
    match Cli::parse().step {
        Step::Web { wasm, out, manifest_path, release, debug, split, no_split, gzip, brotli, premint, serve } => {
            let opts = pack::web::WebOptions {
                manifest_path,
                out,
                release: if release { Some(true) } else if debug { Some(false) } else { None },
                split: if split {
                    pack::web::Split::Always
                } else if no_split {
                    pack::web::Split::Never
                } else {
                    pack::web::Split::Auto
                },
                gzip,
                brotli,
                premint_bin: premint,
            };
            let report = pack::web::package(&wasm, &opts)?;
            eprintln!(
                "staged {} (entry pkg/{}{})",
                report.dir.display(),
                report.entry_js,
                if report.split { ", split" } else { "" }
            );
            if let Some(addr) = serve {
                pack::serve_dir(&report.dir, &addr, gzip)?;
            }
        }
        Step::Macos { binary, project, release, sign } => {
            let signing = match sign.as_str() {
                "development" => pack::macos::Signing::Development,
                "adhoc" => pack::macos::Signing::AdHoc,
                "none" => pack::macos::Signing::None,
                identity => pack::macos::Signing::Identity(identity.to_string()),
            };
            let app = pack::macos::bundle(&project, &binary, release, &signing)?;
            eprintln!("bundled {}", app.app_dir.display());
        }
        Step::Windows { exe, project, target, release } => {
            let shipped = pack::windows::ship(&project, &exe, target.as_deref(), release)?;
            for file in shipped {
                eprintln!("shipped {}", file.display());
            }
        }
        Step::Xcode { action: XcodeAction::Build { project, out, platform, archs, configuration, gpu } } => {
            let opts = pack::xcode::XcodeOptions {
                platform: pack::xcode::Platform::from_xcode(&platform)?,
                archs: archs.split_whitespace().map(str::to_string).collect(),
                release: configuration.eq_ignore_ascii_case("release"),
                gpu,
            };
            let report = pack::xcode::build(&project, &out, &opts)?;
            eprintln!("built {}", report.staticlib.display());
        }
        Step::Xcode { action: XcodeAction::Project { project, out, gpu } } => {
            let out = out.unwrap_or_else(|| project.join("ios"));
            let made = pack::xcode::new_project(&project, &out, gpu)?;
            eprintln!("wrote {} (target {})", made.xcodeproj.display(), made.target);
        }
        Step::Gradle { action: GradleAction::Build { project, out, abis, release, gpu } } => {
            let report = pack::gradle::build(&project, &out, &pack::gradle::GradleOptions { abis, release, gpu })?;
            for lib in &report.native_libs {
                eprintln!("built {}", lib.display());
            }
        }
        Step::Gradle { action: GradleAction::Project { project, out, gpu } } => {
            let out = out.unwrap_or_else(|| project.join("android"));
            let made = pack::gradle::new_project(&project, &out, gpu)?;
            eprintln!("wrote {}", made.project_dir.display());
        }
        Step::Premint { bin, project, out } => {
            let css = pack::premint::run(&project, &bin)?;
            std::fs::write(&out, css)?;
            eprintln!("wrote {}", out.display());
        }
    }
    Ok(())
}
