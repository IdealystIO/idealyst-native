# Desktop apps without the CLI

A desktop app is the app crate's own binary: `src/main.rs` is
`idealyst::entry!(my_app)`, and an `idealyst` feature picks the shell.

```toml
[dependencies]
idealyst = { version = "…", features = ["appkit"] }   # or "gpu", "gtk", "win32", "terminal"
```

```
cargo run          # from the crate's directory, so `asset!` files resolve under ./assets
```

An app that ships on several desktops picks its shell per OS
(`[target.'cfg(target_os = "macos")'.dependencies] idealyst = { …, features
= ["appkit"] }`, one block per OS). `examples/desktop-shells` runs every
shell this way.

`cargo run` is enough to develop. Shipping needs what the platform reads
outside the binary, which `idealyst-pack` (crate `pack`, see
`docs/web-without-cli.md` for installing it) adds from the app's
`[package.metadata.idealyst]` and its dependency graph, with the code the
CLI runs.

## macOS: the `.app`

```
cargo build --release --features appkit
idealyst-pack macos target/release/my-app --release
```

writes `target/release/<Name>.app`: `Info.plist` (bundle id, version, the
usage strings for every capability the app's SDKs declare, URL schemes),
`AppIcon.icns` (the declared icon, or a placeholder), `assets/` under
`Contents/Resources`, the SDKs' nested bundles (plug-ins, system
extensions), signed. `--sign` picks the signature: `development` (the
default: the first Apple Development certificate, so camera and screen
recording grants survive rebuilds, else ad hoc), `adhoc`, `none`, or a
certificate name. Sandboxing, the hardened runtime, notarization and a
`.dmg` are `idealyst publish --macos`.

## Windows: files beside the `.exe`

```
cargo build --release --features win32 --target x86_64-pc-windows-gnu
idealyst-pack windows target/x86_64-pc-windows-gnu/release/my-app.exe --target x86_64-pc-windows-gnu --release
```

copies the app's `assets/` beside the `.exe`, every runtime file its
dependencies declare (the webview SDK's `WebView2Loader.dll`), and builds
and copies every SDK artifact (a COM server DLL). Ship that directory.

Linux has no packaging step yet (no `.desktop` file, AppImage or package);
the binary and its `assets/` directory are the app.

Tests: `crates/tools/run/macos/tests/bundle_app.rs` (a plain binary becomes
a signed `.app` whose plist, icon and assets are the CLI's) and
`crates/tools/build/windows/tests/ship_beside_exe.rs` (a declared runtime
file and the assets land beside the `.exe`).
