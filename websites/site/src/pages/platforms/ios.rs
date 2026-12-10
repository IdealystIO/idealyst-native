//! `/platforms/ios`. Facts from `crates/tools/{build,run}/ios`,
//! `crates/backend/ios/mobile`, `crates/tools/cli/src/cmd/publish.rs`,
//! `docs/keyboard.md`, `docs/deep-links.md`, `docs/remote-components.md`
//! and `docs/robot.md`.

use idealyst::{ui, Element};

use super::{Commands, NotYet, PipelineSteps, PlatformHeader, Topics, ViewMap};

const BUILD: &[(&str, &str)] = &[
    (
        "Signing",
        "Device builds sign with your team and register the phone automatically. The team comes \
from --team, an environment variable, or your installed certificate.",
    ),
    (
        "Permissions",
        "SDKs declare what they need; the app gives the reason in Cargo.toml. The build writes \
the Info.plist keys and entitlements.",
    ),
    (
        "Devices",
        "One app for iPhone and iPad, iOS 16 and up, every orientation.",
    ),
];

const VIEWS: &[(&str, &str)] = &[
    ("view", "A UIView, positioned by the framework's own layout pass"),
    ("text", "A UILabel"),
    ("text_input", "A UITextField; the keyboard type sets AutoFill and capitalization too"),
    ("button", "UIButton"),
    ("scroll_view", "UIScrollView"),
    ("toggle", "UISwitch"),
    ("slider", "UISlider"),
    ("activity_indicator", "UIActivityIndicatorView"),
    ("flat_list", "UICollectionView, with real cell reuse"),
    ("graphics", "A Metal layer, for wgpu"),
];

const HANDLED: &[(&str, &str)] = &[
    (
        "Safe areas",
        "The notch, the home indicator and rotation are reported as insets, and safe_area \
containers pad for them.",
    ),
    (
        "The keyboard",
        "Layout runs inside UIKit's own keyboard animation, so keyboard_avoiding_view moves in \
step with the keyboard.",
    ),
    (
        "iPad mouse and keyboard",
        "Trackpad hover, scrolling and pointer lock work. Escape closes the top overlay, and Tab \
moves between fields.",
    ),
    (
        "VoiceOver",
        "Labels, hints, traits and custom actions reach VoiceOver, and announcements are read \
aloud.",
    ),
    ("Dark mode", "The app follows the system setting live, along with Reduce Motion."),
    (
        "Links into the app",
        "Custom URL schemes and universal links. A link that launched the app arrives before \
the first screen mounts.",
    ),
];

const GAPS: &[&str] = &[
    "idealyst dev on a physical phone. It runs on the Simulator.",
    "More than one window on iPad.",
    "The iPad menu bar for keyboard shortcuts.",
    "Apple TV.",
    "Several SDKs, such as notifications, haptics and location, are compile-checked but not yet \
tested on a device.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "iOS · idealyst",
        "An idealyst app on iPhone and iPad: a native UIKit app, published to App Store Connect.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "iOS",
                lead = "The app compiles to a native ARM library and creates UIKit views \
                        directly. A small Swift shell starts it; everything on screen comes \
                        from Rust.",
                cmd = "idealyst publish ios --upload",
            )
            PipelineSteps(
                title = "How the .app is built",
                intro = "For the Simulator there is no Xcode project: the CLI compiles a small \
                         Swift shell around your library and assembles the .app itself. For a \
                         phone or the App Store, it writes the project xcodebuild needs.",
                steps = PIPELINE,
            )
            Topics(title = "Signing, permissions and devices", intro = "", items = BUILD, panel = true)
            ViewMap(
                title = "Each primitive as a UIKit view",
                intro = "The framework computes layout itself and sets each view's frame.",
                rows = VIEWS,
                panel = false,
            )
            Topics(title = "Safe areas, keyboard, VoiceOver and links", intro = "", items = HANDLED, panel = true)
            Commands(title = "CLI commands for iOS", items = COMMANDS, panel = false)
            Topics(title = "Updates between releases, and the Robot", intro = "", items = AFTER, panel = true)
            NotYet(title = "Not yet supported on iOS", items = GAPS, panel = false)
        }
    }
}

const PIPELINE: &[(&str, &str)] = &[
    ("your crate", "pub fn app()"),
    ("cargo", "a static library"),
    ("swiftc", "the Swift shell, linked in"),
    (".app", "Info.plist, icons, assets"),
    ("simctl", "installed and launched"),
];

const COMMANDS: &[(&str, &str)] = &[
    (
        "idealyst dev --ios",
        "Rebuild and relaunch on the Simulator on every save. With --runtime-server, the app is \
a thin client and your code runs on the Mac, so saves keep state.",
    ),
    (
        "idealyst run ios --device",
        "Build in release, sign, install on a connected phone and launch it.",
    ),
    (
        "idealyst publish ios --upload",
        "Archive, sign for distribution, export an .ipa and send it to App Store Connect with an \
API key, so it works in CI.",
    ),
    (
        "idealyst publish ios --interactive",
        "Open the archive in Xcode's Organizer instead, to upload with just an Apple ID.",
    ),
];

const AFTER: &[(&str, &str)] = &[
    (
        "Updates without review",
        "Remote components run in an interpreter on the device, so a signed bundle from your CDN \
can update parts of the app between store releases.",
    ),
    (
        "The Robot",
        "iOS can't fake touches, so the Robot taps through UIKit's hit test. The same test suites \
pass on the Simulator.",
    ),
];
