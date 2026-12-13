//! `bundle_app`: the `.app` a plain-cargo macOS build gets from
//! `idealyst-pack macos`, the same assembly and signing `idealyst run
//! --macos` does.
#![cfg(target_os = "macos")]

use std::fs;
use std::path::Path;
use std::process::Command;

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn a_plain_cargo_binary_becomes_a_signed_app_with_its_plist_assets_and_icon() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("app");
    write(
        &project.join("Cargo.toml"),
        "[package]\nname = \"bundle-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n\
         [package.metadata.idealyst.app]\nname = \"Bundle Probe\"\nbundle_id = \"io.idealyst.bundle-probe\"\n\
         version = \"1.2.3\"\n",
    );
    write(&project.join("src/main.rs"), "fn main() {}\n");
    write(&project.join("assets/logo.svg"), "<svg/>");
    // A real executable for the bundle to hold and the signature to seal.
    let binary = tmp.path().join("target/release/bundle-probe");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::copy("/usr/bin/true", &binary).unwrap();

    let app = run_macos::bundle_app(&project, &binary, true, &run_macos::Signing::AdHoc).unwrap();

    assert_eq!(app.app_dir, tmp.path().join("target/release/Bundle Probe.app"));
    assert_eq!(app.executable, app.app_dir.join("Contents/MacOS/bundle-probe"));
    let plist = fs::read_to_string(app.app_dir.join("Contents/Info.plist")).unwrap();
    for (key, value) in [
        ("CFBundleIdentifier", "io.idealyst.bundle-probe"),
        ("CFBundleExecutable", "bundle-probe"),
        ("CFBundleName", "Bundle Probe"),
        ("CFBundleShortVersionString", "1.2.3"),
        ("CFBundleIconFile", "AppIcon"),
    ] {
        assert!(
            plist.contains(&format!("<key>{key}</key>\n    <string>{value}</string>")),
            "{key} = {value} in:\n{plist}"
        );
    }
    assert!(app.app_dir.join("Contents/Resources/AppIcon.icns").is_file(), "an icon, generated when none is declared");
    assert_eq!(fs::read_to_string(app.app_dir.join("Contents/Resources/assets/logo.svg")).unwrap(), "<svg/>");

    let verify = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&app.app_dir)
        .output()
        .unwrap();
    assert!(verify.status.success(), "the signature verifies: {}", String::from_utf8_lossy(&verify.stderr));
}
