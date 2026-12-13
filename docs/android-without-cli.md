# Android apps without the CLI

An Android app runs in an Activity, which loads the Rust app as a native
library (`System.loadLibrary`) and calls static natives on the
framework's `io.idealyst.runtime.NativeBridge`. The `idealyst` facade
provides those natives: `idealyst::android_entry!(my_app)` emits them over
`idealyst::boot::android`, which mounts the app in the Activity's content
view with Android views, or with the GPU renderer under the facade's
`gpu` feature. The bridge class has one fixed package, so no export name
carries the app's package; the Activity is
`io.idealyst.runtime.IdealystActivity`, from the same Kotlin runtime.

`idealyst-pack gradle` (crate `pack`; see `docs/web-without-cli.md` for
installing it) does the rest from the app's `Cargo.toml` and its
dependency graph, with the code `idealyst run --android` runs. The app
stays one crate: the `cdylib` holding `android_entry!` is generated under
the app's target dir.

## A new Gradle project

```
idealyst-pack gradle project           # from the app's directory; writes ./android
cd android && gradle assembleDebug     # or open it in Android Studio
```

writes:

```text
android/
  settings.gradle.kts, build.gradle.kts, gradle.properties   (yours)
  app/                 the application module (yours): IdealystActivity as the launcher
  idealyst/            the library module, generated on every build (add it to .gitignore)
```

The app module's `preBuild` runs `idealyst-pack gradle build`, which
builds the app (`--release` for a release task) and rewrites `idealyst/`:

- `src/main/jniLibs/<abi>/` the native library, built with the NDK
  (`ANDROID_NDK_HOME`, else the newest NDK in the Android SDK), API 21,
  16 KB page alignment;
- `src/main/kotlin/`, `src/main/java/` the framework's Kotlin runtime and
  every SDK's `runtime_kotlin` / `runtime_java`;
- `src/main/AndroidManifest.xml` every SDK's manifest fragments (Gradle's
  merger folds them into the app's), and the `io.idealyst.native_lib`
  meta-data naming the library `IdealystActivity` loads;
- `src/main/res/` every SDK's resources;
- `build.gradle.kts` the AndroidX libraries the runtime is tested against,
  plus every library an SDK declares.

Notes:

- **`idealyst-pack` and cargo must be on `PATH`**; the environment
  variable `IDEALYST_PACK` names another binary.
- **ABIs:** `arm64-v8a` by default. Change the `buildRust` task's
  arguments in `app/build.gradle.kts` (`--abis arm64-v8a,x86_64`); each
  needs its Rust target (`rustup target add x86_64-linux-android`).
- **Gradle configures before `preBuild` runs.** A change to the module's
  build file (an SDK that declares a new library) takes effect on the build
  after the one that wrote it.
- **Keep the activity's `configChanges`** (orientation, screenSize,
  screenLayout, smallestScreenSize, keyboard, keyboardHidden, navigation,
  uiMode, density, fontScale) and `launchMode="singleTask"`: the framework
  assumes its Activity is never recreated and hears about those changes
  through `onConfigurationChanged`, and a link must re-deliver to the
  running Activity rather than mount a second app.
- `--gpu` (on `project` or `build`) draws the app with the GPU renderer.

## A Gradle project of your own

Run `idealyst-pack gradle build --project <app> --out <module>` before the
build (the template's `buildRust` task is the model), include the module,
depend on it from the application module, and launch
`io.idealyst.runtime.IdealystActivity`, or a subclass of it. A subclass
can override `nativeLibrary()` instead of reading the meta-data.
`IdealystActivity` makes these calls:

| `NativeBridge` native | When |
|---|---|
| `setLaunchUrl(String)` | `onCreate`, with an `ACTION_VIEW` intent's data URI, before `attach` |
| `attach(Context, ViewGroup)` | `onCreate`, with a full-size `FrameLayout` content view |
| `deliverLink(String)` | `onNewIntent` |
| `notifyConfigChanged()` | `onConfigurationChanged` |
| `detach(Context)` | `onDestroy` |

and forwards activity and permission results to `RustActivityResult` and
`RustPermissionsResult`, which SDKs register with.

Before `attach` it also reads the application's `io.idealyst.env`
meta-data, `KEY=VALUE` pairs joined by `;`, and sets each `IDEALYST_*`
pair in the process environment. An Android app inherits no environment
from whatever launched it; this is how `idealyst dev` hands its apps the
dev server's URL and the Robot relay's (`IDEALYST_SERVER_URL`,
`IDEALYST_ROBOT_RELAY_URL`). Leave it out of a release build.

`idealyst run android` and `idealyst dev --android` launch the same
Activity. Their generated `MainActivity` subclasses `IdealystActivity`,
adding the launch-screen theme switch, the keep-alive service and the
status-bar color, and their library exports the same natives. It is a
`FragmentActivity` because navigators host each screen as a Fragment.

## What the step generates

The native library comes from a shim crate under
`<target>/idealyst-pack/android/<app>/`, in the iOS shim's shape (see
`docs/ios-without-cli.md`): `crate-type = ["cdylib"]`, a path dependency
on the app, the `idealyst` the app itself resolves, the app workspace's
`[patch]` tables, and a `Cargo.lock` seeded from the app's. It builds into
its own target dir there. The app must depend on `idealyst`.

Signing, bundles (`.aab`) and store upload are Gradle's own
(`bundleRelease`, a signing config), or `idealyst publish android`.

Tests: `crates/tools/run/android/src/gradle.rs` (ABI and NDK wiring, the
module's manifest and dependencies, the activity contract, the app
module's task resolving the app's path) and `kotlin_runtime.rs`'s
`regression_gradle_dependencies_name_multiplatform_umbrellas`.
