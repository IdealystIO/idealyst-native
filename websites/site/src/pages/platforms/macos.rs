//! `/platforms/macos`. Facts from `crates/tools/{build,run}/macos`,
//! `crates/backend/macos`, `crates/gpu-backend/host/appkit`,
//! `docs/macos-backend-plan.md`, the menu, toolbar and auto-update SDKs,
//! and `docs/robot.md`.

use idealyst::{ui, Element};

use super::{Commands, NotYet, PipelineSteps, PlatformHeader, Topics, ViewMap};

const BUILD: &[(&str, &str)] = &[
    (
        "AppKit, not Catalyst",
        "A desktop app written against AppKit. It isn't an iPad app running on the Mac.",
    ),
    (
        "Both kinds of Mac",
        "Published builds are universal: one binary for Apple silicon and Intel. macOS 11 and up \
by default.",
    ),
];

const VIEWS: &[(&str, &str)] = &[
    ("view", "An NSView with a top-left origin, like every other backend"),
    ("text", "A label NSTextField"),
    ("text_input", "NSTextField; NSSecureTextField for passwords"),
    ("text_area", "NSTextView in an NSScrollView"),
    ("button", "NSButton"),
    ("toggle", "NSSwitch"),
    ("slider", "NSSlider"),
    ("scroll_view", "NSScrollView"),
    ("flat_list", "NSCollectionView"),
    ("graphics", "A Metal layer, for wgpu"),
];

const DESKTOP: &[(&str, &str)] = &[
    (
        "A real window",
        "Title bar, traffic lights, resizing. The app quits when its window closes.",
    ),
    (
        "Menus",
        "Every app gets an App and an Edit menu, so text fields have copy, paste and undo. The \
menu SDK builds the rest of the menu bar, with shortcuts.",
    ),
    ("Toolbar", "The toolbar SDK puts an NSToolbar with SF Symbols in the title bar."),
    (
        "Mouse and keyboard",
        "Hover and the pointing-hand cursor on links, right-click, pointer lock. Tab follows \
AppKit's key-view order.",
    ),
    (
        "Smooth animation",
        "Animations follow the display the window is on, at its refresh rate, ProMotion \
included.",
    ),
    ("VoiceOver and dark mode", "Every view gets its accessibility role, and the app follows the system appearance."),
];

const DEV: &[(&str, &str)] = &[
    (
        "Hot patching",
        "Changed function bodies are patched into the running app on Apple silicon Macs, so \
state survives a save.",
    ),
    (
        "Tied to the session",
        "Closing the window ends the dev session, and stopping the session closes the app.",
    ),
    (
        "The Robot",
        "Clicks, hover, right-click and keys arrive as real AppKit events. The Robot can also \
resize the window.",
    ),
];

const GAPS: &[&str] = &[
    "More than one window.",
    "Push notifications. The build doesn't add the entitlement yet.",
    "Translucent, blurred backgrounds (vibrancy).",
    "Maps.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "macOS · idealyst",
        "An idealyst app on the Mac: native AppKit, for the Mac App Store or direct download.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "macOS",
                lead = "A native AppKit app with a real window, menu bar and toolbar. It shares \
                        its drawing code with iOS, but it is a desktop app, built for a mouse \
                        and keyboard.",
                cmd = "idealyst publish macos --notarize",
            )
            PipelineSteps(
                title = "How the .app is built",
                intro = "No Xcode at any step. cargo builds a plain binary and the CLI wraps it \
                         in a .app with its Info.plist, icon and any bundles your SDKs ship.",
                steps = PIPELINE,
            )
            Topics(title = "Supported Macs", intro = "", items = BUILD, panel = true)
            ViewMap(
                title = "Each primitive as an AppKit view",
                intro = "The framework computes layout itself and sets each view's frame.",
                rows = VIEWS,
                panel = false,
            )
            Topics(title = "Window, menus, toolbar and input", intro = "", items = DESKTOP, panel = true)
            Commands(title = "Publishing to the App Store or as a .dmg", items = SHIP, panel = false)
            Topics(title = "Hot patching and the Robot", intro = "", items = DEV, panel = true)
            NotYet(title = "Not yet supported on macOS", items = GAPS, panel = false)
        }
    }
}

const PIPELINE: &[(&str, &str)] = &[
    ("your crate", "pub fn app()"),
    ("cargo", "a binary, per architecture"),
    ("lipo", "one universal binary"),
    ("codesign", "your Developer ID or App Store key"),
    (".app", "in a .dmg or a .pkg"),
];

const SHIP: &[(&str, &str)] = &[
    (
        "idealyst publish macos --notarize",
        "Sign with your Developer ID, notarize, staple, and make a .dmg you host yourself. Apps \
shipped this way can update themselves through Sparkle.",
    ),
    (
        "idealyst publish macos --app-store --upload",
        "Sign with sandbox entitlements, make the installer package, and send it to App Store \
Connect.",
    ),
];
