//! `ship_beside_exe` from the app's own manifest, as a plain-cargo build
//! (`idealyst-pack windows`) runs it: an SDK's declared runtime file lands
//! beside the `.exe`, with the app's `assets/`.

use std::fs;
use std::path::Path;

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn a_declared_runtime_file_and_the_assets_land_beside_the_exe() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // The package that carries the DLL, per arch.
    write(&root.join("carrier/Cargo.toml"), "[package]\nname = \"carrier\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write(&root.join("carrier/src/lib.rs"), "");
    write(&root.join("carrier/x64/Loader.dll"), "dll bytes");
    // The SDK that declares it.
    write(
        &root.join("sdk/Cargo.toml"),
        "[package]\nname = \"sdk\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [dependencies]\ncarrier = { path = \"../carrier\" }\n\
         [package.metadata.idealyst.windows]\n\
         runtime-files = [{ package = \"carrier\", path = \"{arch}/Loader.dll\" }]\n",
    );
    write(&root.join("sdk/src/lib.rs"), "");
    // The app, using the SDK.
    write(
        &root.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n\
         [dependencies]\nsdk = { path = \"../sdk\" }\n",
    );
    write(&root.join("app/src/main.rs"), "fn main() {}\n");
    write(&root.join("app/assets/logo.svg"), "<svg/>");
    let exe = root.join("out/app.exe");
    write(&exe, "exe bytes");

    let shipped = build_windows::ship_beside_exe(&build_windows::ShipSite {
        graph_manifest: &root.join("app/Cargo.toml"),
        project_dir: &root.join("app"),
        exe: &exe,
        triple: Some("x86_64-pc-windows-gnu"),
        release: false,
        work_dir: &root.join("work"),
        target_dir: &root.join("target"),
    })
    .unwrap();

    assert_eq!(shipped, vec![root.join("out/Loader.dll")]);
    assert_eq!(fs::read_to_string(root.join("out/Loader.dll")).unwrap(), "dll bytes");
    assert_eq!(fs::read_to_string(root.join("out/assets/logo.svg")).unwrap(), "<svg/>");
}
