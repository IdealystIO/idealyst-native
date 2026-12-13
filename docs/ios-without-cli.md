# iOS apps without the CLI

An iOS app is launched by a Swift host (`UIApplicationMain`), which links
the Rust app as a static library and calls four C functions in it. The
`idealyst` facade provides those functions: `idealyst::ios_entry!(my_app)`
emits them over `idealyst::boot::ios`, which mounts the app in the
host's view with UIKit widgets, or with the GPU renderer under the
facade's `gpu` feature.

`idealyst-pack xcode` (crate `pack`; see `docs/web-without-cli.md` for
installing it) does the rest from the app's `Cargo.toml` and its
dependency graph, with the code `idealyst run --ios` runs. The app stays
one crate: the `staticlib` holding `ios_entry!` is generated under the
app's target dir.

## A new Xcode project

```
idealyst-pack xcode project            # from the app's directory; writes ./ios
open ios/<Name>.xcodeproj
```

writes:

```text
ios/
  <Name>.xcodeproj     one app target
  host/                AppDelegate.swift, ViewController.swift, BridgingHeader.h (yours)
  idealyst/            generated on every build (add it to .gitignore)
```

Build and run it from Xcode, or:

```
xcodebuild -project ios/<Name>.xcodeproj -target <Name> -sdk iphonesimulator -arch arm64 build
```

The target's first build phase runs `idealyst-pack xcode build`, which
builds the app for Xcode's platform, archs and configuration (`Release`
builds the Rust side with `--release`) and rewrites `idealyst/`. The
target's configurations are based on `idealyst/idealyst.xcconfig`, so the
link line, the Info.plist and the bundle id follow the manifest.

- **`idealyst-pack` and cargo must be on the phase's `PATH`.** The phase
  adds `~/.cargo/bin`; a build setting or environment variable
  `IDEALYST_PACK` names another binary.
- **Every arch needs its Rust target.** Without a run destination Xcode
  builds every arch of the SDK (an Intel simulator slice too). Install the
  target (`rustup target add x86_64-apple-ios`), pick a destination or
  `-arch`, or set `EXCLUDED_ARCHS`.
- **Build settings are read before the phase runs.** A change that moves
  them (an SDK with a new framework, a new bundle id) takes effect on the
  build after the one that wrote it. An SDK that ships Swift files needs
  `idealyst-pack xcode project` again: the project lists its sources. That
  rerun rewrites the project file and keeps `host/`.
- **Signing:** `apple_team_id` in `[package.metadata.idealyst.app.links]`
  becomes `DEVELOPMENT_TEAM`; otherwise set the team in Xcode. Simulator
  builds need none.
- `--gpu` draws the app with the GPU renderer.

## An Xcode project of your own

Run the same step from a Run Script phase placed before Compile Sources,
with "Based on dependency analysis" off and user script sandboxing off
(`ENABLE_USER_SCRIPT_SANDBOXING = NO`):

```sh
export PATH="$HOME/.cargo/bin:$PATH"
idealyst-pack xcode build --project "$SRCROOT/.." --out "$SRCROOT/idealyst" \
  --platform "$PLATFORM_NAME" --archs "$ARCHS" --configuration "$CONFIGURATION"
```

and base the target's configurations on `idealyst/idealyst.xcconfig`. It
sets:

| Setting | From |
|---|---|
| `LIBRARY_SEARCH_PATHS`, `OTHER_LDFLAGS` | `-lidealyst_app` (`idealyst/lib/<platform>/libidealyst_app.a`), the base frameworks with UIKit and Foundation weak, every framework an SDK declares (`[package.metadata.idealyst.ios] frameworks`) |
| `INFOPLIST_FILE` | `idealyst/Info.plist`: name, version, build number, URL types and associated domains, NFC, the splash, and the usage string of every capability the app's SDKs declare |
| `CODE_SIGN_ENTITLEMENTS` | `idealyst/App.entitlements`, when a link or capability needs one |
| `PRODUCT_BUNDLE_IDENTIFIER`, `DEVELOPMENT_TEAM`, `IPHONEOS_DEPLOYMENT_TARGET`, `TARGETED_DEVICE_FAMILY` | the manifest, iOS 16, iPhone and iPad |

A target setting of the same name overrides the xcconfig. Add to the
target `idealyst/Assets.xcassets` (the icon, a placeholder without one,
and the splash), the `idealyst/assets` folder as a folder reference
(`asset!` files), and each `idealyst/sdk/*.swift`.

The Swift host calls:

| C function | When |
|---|---|
| `ios_launch_url(const char *)` | `didFinishLaunching`, with the launch URL, before `ios_main` |
| `ios_main(void *view)` | the view controller's `viewDidLoad`, with its view |
| `ios_open_url(const char *)` | a link while running |
| `ios_teardown()` | the view controller's `deinit` |

and its view controller implements `applyFullscreen:` and
`applyPointerLock:` (a full-screen screen, `request_pointer_lock()`); the
backend calls them through `respondsToSelector:`, and without them both do
nothing. `crates/tools/run/ios/templates/` holds the host the CLI and the
new project use.

## What the step generates

The staticlib comes from a shim crate under
`<target>/idealyst-pack/ios/<app>/`: `crate-type = ["staticlib"]`, a path
dependency on the app, the `idealyst` the app itself resolves (path,
registry or git, as `cargo metadata` reports it), the app workspace's
`[patch]` tables, and a `Cargo.lock` seeded from the app's, so the shim
builds the versions the app locked. It builds into its own target dir
there. The app must depend on `idealyst`.

Distribution (archive, export, upload) stays with `idealyst publish ios`,
or Xcode's own Archive.

Tests: `crates/tools/run/ios/src/xcode.rs` (the xcconfig carries an SDK's
frameworks, the project's Run Script runs before Swift compiles and its
brackets balance, the shim names the `idealyst` the app resolved in each
source form).
