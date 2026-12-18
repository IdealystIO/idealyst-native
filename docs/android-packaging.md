# Android packaging

How the CLI turns an app crate into an APK: what the app declares, what an
SDK can add to the manifest, how the APK is signed and versioned, and the
device-owner provisioning helper. There is no Gradle project; the CLI drives
`aapt2`, `javac`/`kotlinc`, `d8`, `zipalign` and `apksigner` directly
(`crates/tools/run/android`).

| Command | Output |
|---|---|
| `idealyst run android` | Builds, installs and launches on an emulator or device. Cleartext HTTP allowed, so a dev build reaches an `http://` server on your machine. |
| `idealyst build --android [--release]` | A signed APK at `<project>/dist/android/<name>-<version>.apk`. Cleartext HTTP off. |
| `idealyst android provisioning-qr` | The QR code that makes a device-owner app the owner of a freshly reset device. |

## App settings: `[package.metadata.idealyst.app.android]`

```toml
[package.metadata.idealyst.app]
version = "1.4.2"

[package.metadata.idealyst.app.android]
version_code   = 42                # optional; see "Versioning"
lock_task_mode = "if_whitelisted"  # the main activity's android:lockTaskMode
home_launcher  = true              # add a HOME + DEFAULT intent filter
provisioning_hide = ["com.example.oobe"]  # hidden at the end of QR provisioning (device-admin)
content_sensitivity = "not_sensitive"     # password fields do not blank a screen share
resizeable     = false             # the main activity's android:resizeableActivity
screen_orientation = "landscape"   # the main activity's android:screenOrientation
keep_alive     = true              # keep running in the background (foreground service)

[package.metadata.idealyst.app.android.strings]
accessibility_service_label = "Example remote support"   # replace an SDK's string

[package.metadata.idealyst.app.android.signing]
keystore = "keys/release.jks"      # relative to the app crate
alias    = "release"
store_password_env = "IDEALYST_ANDROID_STORE_PASSWORD"  # the default
key_password_env   = "IDEALYST_ANDROID_KEY_PASSWORD"    # default: the store password
```

`lock_task_mode` takes `normal`, `never`, `always` or `if_whitelisted`. A
kiosk app that a device owner allow-lists uses `if_whitelisted`: it enters
lock task whenever it launches. `home_launcher` lets the app be the home
screen, which a device owner needs before it can make the app the
persistent launcher (`device_admin::set_home_activity`). Both are the app's
choice rather than an SDK's, because the same SDK is often in both the
kiosk and the app that manages it.

`resizeable = false` keeps the app out of split screen and free-form
windows. On tablets with desktop windowing (Android 16 ships it on some),
Android puts a window handle on every resizable app, a drag-down strip at
the top that can close the app even in lock task, and no device-owner
policy turns it off; a non-resizable activity gets no handle. A kiosk
should set it. `screen_orientation` takes the manifest's own values
(`landscape`, `sensorLandscape`, `portrait`, …); a kiosk usually pins
`landscape` or `sensorLandscape`. Leave either out for Android's default.
Both hold because idealyst apps target API 34: Android 16 ignores them on
large screens for apps targeting API 36.

`content_sensitivity = "not_sensitive"` keeps password fields from blanking
the app in a screen share. Android 15+ treats a window as secure, in any
other app's capture, while it holds a sensitive view, and it counts every
password field as one: a capture goes black with the toast "App content
hidden from screen share for security". A kiosk supported over live video
sets it. The default, `"auto"`, leaves Android's rule. One field can differ
from the app with `text_input`'s (or `Field`'s) `content_sensitivity`. A
GPU app (`host-android-gpu`) draws its fields into one view Android can't
see into, so the shell marks that view sensitive while a field that counts
by the same rule is on screen, and unmarks it once none is. It
does nothing below API 35, and does not change notifications, which Android
protects on its own. To see what is blanking an app, start the capture and
run `adb shell dumpsys window | grep -A3 SensitiveContentPackages`: a
`windowToken` is a view in that window, `windowToken=null` is one of the
app's notifications.

`keep_alive = true` is for an app that must keep working while it is in the
background: a websocket (`server::Socket`), a heartbeat, a timer. Android
12+ freezes a backgrounded app's process once it is cached (from about ten
seconds after another app has been in front): the process stays alive but
none of its threads run, so `after_ms` timers, the async executor and
sockets all stop until the app is in front again. Nothing in the app can
prevent that; a running foreground service can. With `keep_alive` the build
declares a `specialUse` foreground service (plus the `FOREGROUND_SERVICE`
and `FOREGROUND_SERVICE_SPECIAL_USE` permissions), and the generated
`MainActivity` starts it when it is created. It shows an ongoing, low-importance
notification titled with the app's name, has no time limit, and ends when
the user removes the app's task. A Play Store app must justify `specialUse`
in its listing. It does not hold a wake lock: with the screen off the CPU
can still sleep, and timers wait for it to wake. A device-owner app that
must also run after boot with no Activity (an MDM agent) uses
`device_admin::start_keep_alive` instead.

### SDK strings

Some SDKs ship user-visible text as Android string resources, such as the
label and description Settings shows for `accessibility-service`'s
service. `[package.metadata.idealyst.app.android.strings]` replaces them by
resource name: the build writes the values into the app's own resources
and links them after the SDKs', so each one overrides the SDK's default.
Quotes, apostrophes, `&`, `<`, a leading `@` or `?` and newlines are
escaped for you. A name that no SDK in the dependency graph declares fails
the build and lists the names that are declared, so a typo cannot quietly
leave the default in place. Each SDK's README names the strings it
declares.

### System Back

Android's Back button and back gesture go to the app's navigators first: a
stack pops its pushed screens and keeps Back on a screen marked
`back_enabled(false)`, including its root, and a swap navigator built with
`back_history(true)` returns to the screen selected before (tabs leave it
off, so Back does not walk through every tab). A Back no navigator takes goes
to the app's `on_back` handlers (newest first), and only then finishes the
Activity (or moves its task to the back):

```rust
use idealyst::{on_back, BackOutcome};

// In a component: while it is mounted, Back never leaves the app.
on_back(|| BackOutcome::Consume);
```

`BackOutcome::Default` passes Back on. `add_back_handler(f)` returns a
guard for code outside a component. The backend enables its
`OnBackPressedCallback` only while a handler is registered, so an app
without one keeps Android's predictive back-to-home animation. A GPU-mode
app (`host-android-gpu`) routes Back the same way, through the same
`RustSystemBack` callback; its navigators have no native presenter, so
every stack pop on Back goes through this path. Other
platforms have no system Back to route; `on_back` compiles everywhere and
does nothing there.

### Versioning

Android refuses an update whose `versionCode` is not higher than the
installed one. With no `version_code`, it is derived from `app.version` as
`major × 1,000,000 + minor × 1,000 + patch` (`1.4.2` → `1004002`), which
keeps semver order while minor and patch stay below 1000. A pre-release
suffix is ignored, so `1.4.2-beta.1` and `1.4.2` share a code. Set
`version_code` explicitly to use a counter instead. `versionName` is
`app.version`.

### Signing

With a `signing` block, every build of the app is signed with that key,
`idealyst run` included. A device refuses an update signed with a different
certificate, so a debug-signed dev install and a release-signed build cannot
replace each other; uninstall to switch. The passwords are read from the
named environment variables by `apksigner` itself (`--ks-pass env:VAR`), so
they never appear in a process argument list. A missing variable or keystore
fails the build before anything compiles.

Without a `signing` block, builds use `~/.android/debug.keystore` (password
`android`), which Android Studio creates on first launch.

## SDK contributions: `[package.metadata.idealyst.android]`

An SDK crate declares what it adds to every app whose dependency graph
contains it. Paths are relative to the SDK's own directory.

```toml
[package.metadata.idealyst.android]
runtime_kotlin = ["runtime/kotlin/io/example/RustFoo.kt"]
runtime_java   = ["runtime/java/io/example/FooBridge.java"]
androidx       = [["androidx.media3", "media3-exoplayer", "1.1.1"]]
manifest_application = ["manifest/application.xml"]  # inside <application>
manifest_root        = ["manifest/root.xml"]         # inside <manifest>
res                  = ["res/xml/foo.xml"]           # compiled into the APK
```

- **`manifest_application` / `manifest_root`**: files holding a sequence
  of manifest elements, with no root element and no XML declaration. The
  `android:` prefix is predeclared. Each file must be well-formed XML, and
  each top-level element must be legal where it is spliced. Inside
  `<application>` that means `activity`, `activity-alias`, `receiver`,
  `service`, `provider`, `meta-data`, `uses-library`,
  `uses-native-library`, `profileable` and `property`. Inside `<manifest>`
  it means `uses-permission`, `uses-permission-sdk-23`, `permission`,
  `permission-group`, `permission-tree`, `uses-feature`, `queries` and
  `supports-screens`. A violation fails the build and names the SDK.
  `${applicationId}` is replaced with the app's package name.
- **`res`**: each entry is `res/<type>/<file>` with a lowercase file name
  (`res/xml/device_admin.xml`). Two SDKs declaring the same resource is an
  error, because resource names share one namespace in the APK. A
  `<string>` in a `res/values*/` file is a default the app can replace in
  `[package.metadata.idealyst.app.android.strings]` (see "SDK strings").
- **`androidx`**: Maven libraries the SDK's Kotlin/Java needs, as
  `[group, artifact, version]` (any group, not only `androidx.*`). See
  "Android libraries" below for how they resolve.
- Prefer `[package.metadata.idealyst] capabilities` for plain permissions:
  it also covers iOS and the app's reason strings.

Everything an SDK declares lands in every app that depends on it, so an SDK
should only declare components that stay inert until something enables
them.

## Android libraries (AndroidX)

The framework's Kotlin runtime (`io.idealyst.runtime.*`) and the
`FragmentActivity` the app's Activity (`IdealystActivity`) extends need AndroidX. Every
build links one pinned set: `PINNED_ANDROIDX` in
`crates/tools/run/android/src/kotlin_runtime.rs`, the complete closure of
fragment 1.6.2, activity 1.8.2, drawerlayout 1.2.0, recyclerview 1.3.2,
core 1.12.0, lifecycle 2.6.2, savedstate 1.2.1 and kotlinx-coroutines 1.7.3,
29 libraries in all. Each entry is an exact version, file type and SHA-1, so
a clean machine links the same bytes the runtime was tested with, whatever
Google has released since. The set predates the Kotlin-multiplatform split
of lifecycle and savedstate and `androidx.navigationevent`.

Each file comes from, in order:

1. the gradle cache (`~/.gradle/caches/modules-2/files-2.1`, which Android
   Studio fills), at exactly the pinned version and SHA-1;
2. the idealyst cache, `~/.idealyst/maven`;
3. Google's Maven repository, then Maven Central. The file is downloaded
   once, refused unless its SHA-1 matches the pin, and kept in the
   idealyst cache, so later builds are offline.

An SDK's `androidx` entries resolve on top of the pinned set:

- `["group", "artifact", "version"]` takes that version and its transitive
  runtime dependencies, read from the published metadata. Where the POM
  defers to Gradle module metadata (`.module`), the `.module` is read: a
  Kotlin-multiplatform library's base artifact is an umbrella whose AAR has
  no classes, and the `.module` sends Android to the `-android` (or `-jvm`)
  variant, whose own `.module` lists the real AAR and the dependencies.
  Where two requests for one library disagree, the higher version wins, as
  in Gradle. Every downloaded file, metadata included, must match the
  repository's `.sha1`.
- `["group", "artifact"]` is accepted only for a library the framework pins,
  and resolves to the pin. Any other library needs a version: "the newest"
  would make the build depend on the day it ran.
- A dependency on a pinned library always gets the pin; one asking for a
  higher version is reported on stderr. Declaring a pinned library at a
  different version fails the build.
- The Kotlin stdlib is never downloaded (the Kotlin distribution's is
  linked), nor `org.jetbrains:annotations` or `androidx.profileinstaller`.
- An AAR with no `classes.jar` contributes its resources and no classes.
- A resolved library outside the pinned set brings its own manifest, as
  Gradle's merger would: the permissions, `<queries>` and other elements
  legal inside `<manifest>`, and the activities, services, receivers,
  providers and `<meta-data>` inside its `<application>`. A relative class
  name (`.api.ProxyBillingActivity`) resolves against the library's
  package, `tools:` attributes are dropped, an element marked
  `tools:node="remove"` is left out, and an element the manifest already
  has (same tag and `android:name`) is not repeated. So an SDK using Play
  Billing declares only the library, not its permission and activity. The
  pinned libraries' manifests are not merged: the runtime does without
  their components (`androidx.startup`'s initializer provider,
  profileinstaller's receiver).

Two environment variables control the caches:

| Variable | Effect |
|---|---|
| `IDEALYST_MAVEN_CACHE=<dir>` | Use `<dir>` instead of `~/.idealyst/maven`. |
| `IDEALYST_NO_GRADLE_CACHE=1` | Ignore the gradle cache, so a build behaves like one on a machine without Android Studio. |

Together they reproduce a clean machine:
`IDEALYST_MAVEN_CACHE=$(mktemp -d) IDEALYST_NO_GRADLE_CACHE=1 idealyst build --android`.

## Device-owner provisioning

A device owner (see the `device-admin` SDK) can only be set on a freshly
reset device with no accounts. Two routes:

```sh
# Development: over adb.
adb shell dpm set-device-owner <package>/io.idealyst.deviceadmin.AdminReceiver

# Production: a QR code scanned from the setup wizard (tap the welcome
# screen six times). Build, host that exact APK over https, then:
idealyst build --android --release
idealyst android provisioning-qr --download-url https://example.com/agent.apk \
    --extras '{"server": "https://example.com", "enrolment_token": "…"}' \
    --svg provisioning.svg
```

`provisioning-qr` reads the package, the receiver guarded by
`android.permission.BIND_DEVICE_ADMIN`, and the signing certificate from
the APK (`--apk`, default `dist/android/<name>-<version>.apk`). It prints the
payload JSON and the QR code, and with `--svg` also writes the code to a
file. The `--extras` object reaches the app as
`device_admin::Event::ProvisioningComplete`. Its values must be strings,
numbers, booleans or nested objects, because they travel as an Android
`PersistableBundle`.

Provisioning removes the manufacturer's bundled (system) apps for the
user, which is what a kiosk wants. Pass `--leave-system-apps` to keep them
(`PROVISIONING_LEAVE_ALL_SYSTEM_APPS_ENABLED`). Either way the device owner
can change its mind later: `device_admin::enable_system_app` restores a
removed one, and `set_application_hidden` / `set_packages_suspended` switch
off one that was kept.

At the last step of provisioning (`ADMIN_POLICY_COMPLIANCE`), while the
app is already device owner and before setup finishes, `device-admin`:

- makes the app the persistent home app if it declares
  `home_launcher = true`. Setup ends by going home, so the app starts there
  with nobody opening it, and its `ProvisioningComplete` listener fires on
  that first start. Without `home_launcher`, setup ends on the maker's
  launcher and the app first runs when someone opens it.
- hides the packages named by the app's `provisioning_hide` list and by the
  QR code's `idealyst.hide_packages` admin extra (comma-separated), so a
  maker's out-of-box apps never open. A package that is not installed is
  skipped, so one list can name several makers' apps. The extras route
  lets a server change the list without a new build:
  `--extras '{"idealyst.hide_packages": "com.aura.oobe.lenovo,com.discovery.oobe"}'`.

Neither step can fail provisioning: a failure is logged (tag
`device_admin`) and setup carries on.
