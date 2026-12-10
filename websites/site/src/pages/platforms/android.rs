//! `/platforms/android`. Facts from `crates/tools/run/android`,
//! `crates/tools/build/android`, `crates/backend/android/mobile`,
//! `docs/android-packaging.md`, `docs/keyboard.md`, `docs/deep-links.md`,
//! `docs/robot.md` and the device-admin SDK's README.

use idealyst::{ui, Element};

use super::{Commands, NotYet, PipelineSteps, PlatformHeader, Topics, ViewMap};

const BUILD: &[(&str, &str)] = &[
    (
        "AndroidX, pinned",
        "The AndroidX libraries the runtime needs are pinned by version and checksum, \
downloaded once and cached. SDKs can add their own Maven libraries.",
    ),
    (
        "Settings in Cargo.toml",
        "Orientation, kiosk mode, keep-alive, splash screen, version code and signing all live \
under [package.metadata.idealyst.app.android].",
    ),
    (
        "Signing",
        "Your keystore signs every build, dev runs included, because Android refuses an update \
signed with a different key. Passwords are read from environment variables.",
    ),
    (
        "Devices",
        "64-bit ARM phones and tablets, Android 5.0 (API 21) and up.",
    ),
];

const VIEWS: &[(&str, &str)] = &[
    ("view", "FrameLayout, positioned by the framework's own layout pass"),
    ("text", "A custom view that lays out and draws its own text; a TextView when selectable"),
    ("text_input", "An EditText subclass"),
    ("button", "android.widget.Button"),
    ("scroll_view", "ScrollView, HorizontalScrollView, or a two-axis scroller"),
    ("image, icon", "ImageView; icons are vector paths"),
    ("toggle", "Switch"),
    ("slider", "SeekBar"),
    ("activity_indicator", "ProgressBar"),
    ("flat_list", "RecyclerView, laid out from Rust"),
];

const HANDLED: &[(&str, &str)] = &[
    (
        "Back button and gesture",
        "Back goes to the navigators first, then to on_back handlers, then closes the app. An \
app with no handler keeps Android's predictive back animation.",
    ),
    (
        "Edge to edge",
        "The app draws under the system bars, and safe areas account for the bars and the \
display cutout.",
    ),
    (
        "The keyboard",
        "keyboard_avoiding_view follows the keyboard's own animation frame by frame, so content \
moves with it rather than after it.",
    ),
    (
        "Rotation and resizing",
        "Rotation, split screen and font size changes don't restart the activity. State and \
running animations carry on.",
    ),
    (
        "TalkBack",
        "Labels, roles, states and custom actions reach TalkBack, and announcements are read \
aloud.",
    ),
    (
        "Links into the app",
        "Custom schemes and verified https App Links. The web build writes the assetlinks.json \
that verifies them.",
    ),
];

const ANDROID_ONLY: &[(&str, &str)] = &[
    (
        "Kiosk and device owner",
        "The device-admin SDK pins the app to the screen, makes it the home app, turns the lock \
screen off and restricts what users can change. Tested on emulators.",
    ),
    (
        "Updates without a store",
        "A device-owner app can install, update and roll back APKs silently, after checking \
the signing certificate.",
    ),
    (
        "Staying alive in the background",
        "keep_alive adds a foreground service, so Android 12 and later don't freeze the app \
while it works in the background.",
    ),
];

const GAPS: &[&str] = &[
    "Play Store upload. The build makes a signed APK; Play wants an app bundle (AAB) for new \
apps, which the CLI doesn't make yet.",
    "32-bit ARM and x86 devices. Only 64-bit ARM is built.",
    "Hot patching while the app runs on the device. Each save reinstalls it.",
    "System bars that follow dark mode. They stay light.",
    "Web views and maps. Those SDKs show a placeholder on Android.",
    "Android TV.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "Android · idealyst",
        "An idealyst app on Android: a native library in a thin shell, drawing Android views.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "Android",
                lead = "The app compiles to a native library that a thin Java activity loads. \
                        It creates and updates real Android views from Rust, and the CLI \
                        packages it into a signed APK without Gradle.",
                cmd = "idealyst build --android --release",
            )
            PipelineSteps(
                title = "How the APK is built",
                intro = "No Gradle and no Android Studio project. The CLI runs the Android SDK \
                         tools itself, and a generated Java activity loads your library.",
                steps = PIPELINE,
            )
            Topics(title = "Settings in Cargo.toml, and signing", intro = "", items = BUILD, panel = true)
            ViewMap(
                title = "Each primitive as an Android view",
                intro = "The framework computes layout itself and positions each view.",
                rows = VIEWS,
                panel = false,
            )
            Topics(title = "Back button, insets, keyboard and TalkBack", intro = "", items = HANDLED, panel = true)
            Topics(title = "Kiosk mode, device owner and background work", intro = "", items = ANDROID_ONLY, panel = false)
            Commands(title = "CLI commands for Android", items = COMMANDS, panel = true)
            Topics(title = "Driving the app with the Robot", intro = "", items = ROBOT, panel = false)
            NotYet(title = "Not yet supported on Android", items = GAPS, panel = true)
        }
    }
}

const PIPELINE: &[(&str, &str)] = &[
    ("your crate", "pub fn app()"),
    ("cargo + NDK clang", "a .so for arm64"),
    ("javac, kotlinc", "the activity and runtime"),
    ("d8", "to Android bytecode"),
    ("aapt2", "manifest and resources"),
    ("zipalign, apksigner", "aligned and signed"),
    (".apk", "dist/android"),
];

const COMMANDS: &[(&str, &str)] = &[
    (
        "idealyst run android",
        "Build, install and launch. Boots an emulator if no device is connected.",
    ),
    (
        "idealyst dev --android",
        "Rebuild, reinstall and relaunch on every save. With --runtime-server, the APK is a thin \
renderer and the app runs on your computer.",
    ),
    (
        "idealyst test --android",
        "Run Robot suites on emulators, turning the screen for orientation tests.",
    ),
    (
        "idealyst android provisioning-qr",
        "Print the QR code that sets up a factory-reset device with your app as its owner.",
    ),
];

const ROBOT: &[(&str, &str)] = &[
    ("Real input", "Taps and keys reach the app as Android touch and key events."),
    ("Screenshots", "Drawn from the view tree, so no capture permission is needed."),
];
