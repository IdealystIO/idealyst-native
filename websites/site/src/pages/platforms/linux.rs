//! `/platforms/linux`. Facts from `crates/tools/build/linux`,
//! `crates/backend/linux`, the SDK READMEs, `docs/accessibility.md` and
//! `docs/robot.md`.

use idealyst::{ui, Element};

use super::{NotYet, PipelineSteps, PlatformHeader, Topics, ViewMap};

const BUILD: &[(&str, &str)] = &[
    ("x86_64 or arm64", "Whichever the build machine is."),
    (
        "GTK 4",
        "The binary links GTK 4.14 or later, so the machine it runs on needs that installed.",
    ),
    (
        "Images without system codecs",
        "PNG, JPEG, GIF, WebP and SVG are decoded inside the app, so they work the same on every \
distribution.",
    ),
];

const VIEWS: &[(&str, &str)] = &[
    ("view", "A custom GTK widget, drawn with GTK's own render nodes"),
    ("text", "GtkLabel, styled with Pango"),
    ("text_input", "GtkEntry"),
    ("text_area", "GtkTextView"),
    ("button", "GtkButton"),
    ("toggle", "GtkSwitch"),
    ("slider", "GtkScale"),
    ("scroll_view", "GtkScrolledWindow"),
    ("image", "GtkPicture"),
    ("graphics", "GtkGLArea"),
];

const HANDLED: &[(&str, &str)] = &[
    (
        "X11 and Wayland",
        "Keyboard and mouse work on both. Key codes come from the hardware, so shortcuts don't \
change with the layout.",
    ),
    (
        "The desktop's settings",
        "Dark mode comes from the desktop portal and is followed live. Reduce motion comes from \
GTK's animation setting.",
    ),
    ("HiDPI", "Images, icons and GL views redraw at the screen's scale."),
    ("Dropping files", "Files dropped on the window arrive with their paths."),
    (
        "Menus and header bar",
        "The menu SDK builds a GTK menu bar; the toolbar SDK puts a GtkHeaderBar in the title bar.",
    ),
    (
        "Desktop services",
        "File pickers, sharing and screen capture go through the desktop portal. Media uses \
GStreamer, notifications and network status use D-Bus.",
    ),
];

const DEV: &[(&str, &str)] = &[
    ("Each save", "idealyst dev --linux rebuilds and relaunches the app."),
    (
        "Screenshots",
        "The Robot re-renders the window inside the app, so screenshots need no screen-capture \
permission.",
    ),
];

const GAPS: &[&str] = &[
    "Packages: .deb, .rpm, Flatpak, AppImage and Snap.",
    "Hot reload.",
    "Accessibility beyond buttons and links.",
    "Real clicks and hover from the Robot. Keys go through the framework instead.",
    "Pointer lock on Wayland.",
    "Virtualized grids, and the GPU renderer.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "Linux · idealyst",
        "An idealyst app on Linux: real GTK 4 widgets, on X11 and Wayland.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "Linux",
                lead = "A native GTK 4 app. Each primitive is a real GTK widget, and GTK itself \
                        measures the text.",
                cmd = "idealyst build --linux",
            )
            PipelineSteps(
                title = "How the binary is built",
                intro = "There is no cross-compiling: build on a Linux machine or in a container.",
                steps = PIPELINE,
            )
            Topics(title = "Requirements", intro = "", items = BUILD, panel = true)
            ViewMap(
                title = "Each primitive as a GTK widget",
                intro = "The framework computes layout and sets each widget's size and position.",
                rows = VIEWS,
                panel = false,
            )
            Topics(title = "X11, Wayland and desktop integration", intro = "", items = HANDLED, panel = true)
            Topics(title = "Rebuilds and Robot screenshots", intro = "", items = DEV, panel = false)
            NotYet(title = "Not yet supported on Linux", items = GAPS, panel = true)
        }
    }
}

const PIPELINE: &[(&str, &str)] = &[
    ("your crate", "pub fn app()"),
    ("cargo", "with the host's toolchain"),
    ("binary", "linked to GTK 4"),
];
