//! `/platforms/windows`. Facts from `crates/tools/{build,run}/windows`,
//! `crates/backend/windows`, `crates/host/win32`, `docs/windows.md`,
//! `docs/accessibility.md` and `docs/robot.md`.

use idealyst::{ui, Element};

use super::{Commands, NotYet, PipelineSteps, PlatformHeader, Topics, ViewMap};

const BUILD: &[(&str, &str)] = &[
    ("x64 or Arm", "--arch x64 is the default; --arch arm64 builds for Arm PCs."),
    (
        "One .exe",
        "It needs only the DLLs that ship with Windows 10 and 11. Copy its folder to a machine \
and run it.",
    ),
    (
        "Taskbar and notifications",
        "The app's bundle id becomes its Windows app id, so its windows group on the taskbar and \
notifications carry its name.",
    ),
];

const VIEWS: &[(&str, &str)] = &[
    ("button", "A Win32 button"),
    ("text_input, text_area", "A Win32 edit control, so typing, pasting and IME are native"),
    ("toggle", "A checkbox"),
    ("slider", "A trackbar"),
    ("activity_indicator", "A progress bar"),
    ("everything else", "Drawn by the backend itself, with GDI+ or Direct2D"),
];

const RENDER: &[(&str, &str)] = &[
    ("GDI+", "The default. Runs on the CPU, on any Windows."),
    (
        "Direct2D",
        "Draws on the GPU, with text from DirectWrite. Opt in with IDEALYST_WINDOWS_RENDERER=d2d \
while it catches up.",
    ),
    (
        "Text that fits",
        "Text is measured by the same engine that draws it, so lines wrap where they're drawn.",
    ),
];

const HANDLED: &[(&str, &str)] = &[
    (
        "High-DPI screens",
        "Each monitor's scale is respected, and the app redraws when it moves to another.",
    ),
    (
        "Keyboard",
        "The app hears keys before the focused control does, and Alt+F4 still works unless the \
app takes it.",
    ),
    (
        "Mouse",
        "Hover and pressed states, cursors, Ctrl+wheel and touchpad pinch, pointer lock.",
    ),
    ("Dropping files", "Files dragged from Explorer arrive with their real paths."),
    ("Dark mode", "The app follows the system setting live."),
    (
        "Menus and toolbars",
        "The menu and toolbar SDKs build a Win32 menu bar and toolbar.",
    ),
];

const GAPS: &[&str] = &[
    "Accessibility. Screen readers see only the native controls.",
    "Hot reload. Each save rebuilds and restarts the app.",
    "An installer, code signing, and an icon in the .exe.",
    "Menu shortcuts. They show in the menu but don't fire yet.",
    "The GPU renderer.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "Windows · idealyst",
        "An idealyst app on Windows: one native .exe for x64 or Arm, built from a Mac or a PC.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "Windows",
                lead = "A native Win32 app in a single .exe. Text fields, buttons and other \
                        controls are real Windows controls; the backend draws the rest itself.",
                cmd = "idealyst build --windows --arch arm64",
            )
            PipelineSteps(
                title = "How the .exe is built",
                intro = "Build it from a Mac: the CLI cross-compiles with MinGW, so you don't \
                         need a Windows machine. On Windows, it builds natively.",
                steps = PIPELINE,
            )
            Topics(title = "The .exe and its architectures", intro = "", items = BUILD, panel = true)
            ViewMap(
                title = "Native controls and drawn views",
                intro = "Six primitives are Win32 controls. Views, text, images and icons are \
                         drawn into the window.",
                rows = VIEWS,
                panel = false,
            )
            Topics(title = "GDI+ and Direct2D", intro = "", items = RENDER, panel = true)
            Topics(title = "DPI, input, dark mode and menus", intro = "", items = HANDLED, panel = false)
            Commands(title = "Running it from a Mac, under Wine or over SSH", items = COMMANDS, panel = true)
            NotYet(title = "Not yet supported on Windows", items = GAPS, panel = false)
        }
    }
}

const PIPELINE: &[(&str, &str)] = &[
    ("your crate", "pub fn app()"),
    ("cargo + MinGW", "x64, or llvm-mingw for Arm"),
    (".exe", "with its assets folder"),
];

const COMMANDS: &[(&str, &str)] = &[
    (
        "idealyst run windows",
        "On a Mac, start the .exe under Wine. No VM needed for most work. The Robot sends real \
Windows input, and takes screenshots from the renderer, so they work under Wine too.",
    ),
    (
        "IDEALYST_WINDOWS_REMOTE=user@host idealyst dev --windows",
        "Run on a real Windows PC over SSH instead. Runs, dev sessions and tests all go there, \
and the Robot sees the app as if it were local.",
    ),
];
