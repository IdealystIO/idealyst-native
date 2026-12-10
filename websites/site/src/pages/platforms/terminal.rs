//! `/platforms/terminal`. Facts from `crates/tools/build/terminal`,
//! `crates/backend/terminal`, `crates/gpu-backend/host/terminal`,
//! `crates/tools/dev-tui` and `docs/app-input.md`.

use idealyst::{ui, Element};

use super::{NotYet, PipelineSteps, PlatformHeader, Topics};

const HOW: &[(&str, &str)] = &[
    (
        "A grid of characters",
        "Layout runs as usual, then the tree is drawn into a grid of cells. Only the cells that \
changed are sent to the terminal.",
    ),
    (
        "Your styles still fit",
        "An app that also targets other platforms gets 8×16 pixels per cell, so the same \
stylesheets lay out sensibly.",
    ),
    (
        "What it draws",
        "Text, buttons, toggles, spinners, text fields (with masked passwords), scroll views with \
scrollbars, borders and gradients, in 24-bit color.",
    ),
    (
        "Mouse and keys",
        "Clicks, the wheel and focus work. q, Esc or Ctrl-C quits unless the app uses the key.",
    ),
];

const DEV: &[(&str, &str)] = &[
    (
        "Hot reload",
        "In runtime-server mode the binary is a thin client and the app runs in the dev session, \
so saves keep state.",
    ),
    ("Logs", "Log output goes to a file, so it doesn't scribble over the screen."),
    (
        "Tests without a terminal",
        "The backend renders to a grid in memory, and tests compare it with a saved copy.",
    ),
    (
        "We use it ourselves",
        "The status panel of idealyst dev --interactive is an idealyst app on this backend.",
    ),
];

const GAPS: &[&str] = &[
    "Images and icons. They render as empty space.",
    "Sliders, multi-line text fields, virtualized lists and graphics.",
    "Overlays. Modals and popovers render inline.",
    "Accessibility, and Robot screenshots and inspection.",
    "Terminals without 24-bit color.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "Terminal · idealyst",
        "An idealyst app in the terminal: the same components, drawn as text.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "Terminal",
                lead = "The same app, drawn as text in a terminal. It suits dashboards, forms \
                        and lists more than media.",
                cmd = "idealyst run terminal",
            )
            PipelineSteps(
                title = "From the tree to the terminal",
                intro = "Built for the machine you're on. Only the cells that change are sent \
                         to the terminal.",
                steps = PIPELINE,
            )
            Topics(title = "Character grid, styles, mouse and keys", intro = "", items = HOW, panel = true)
            Topics(title = "Hot reload, logs and grid tests", intro = "", items = DEV, panel = false)
            NotYet(title = "Not yet supported in the terminal", items = GAPS, panel = true)
        }
    }
}

const PIPELINE: &[(&str, &str)] = &[
    ("your crate", "pub fn app()"),
    ("layout", "in pixels, 8×16 per cell"),
    ("character grid", "text, borders, color"),
    ("ANSI", "only what changed"),
];
