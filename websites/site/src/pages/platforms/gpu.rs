//! `/platforms/gpu`: the app drawn by its own wgpu renderer. Facts from
//! `crates/gpu-backend` (README, engine, text, hosts) and
//! `crates/tools/cli/src/renderer.rs`.

use idealyst::{ui, Element};

use super::{NotYet, PlatformHeader, Topics};

const HOW: &[(&str, &str)] = &[
    (
        "It draws everything",
        "No platform views. The renderer does its own layout, hit testing and drawing on a wgpu \
surface, so the app looks the same on every device.",
    ),
    (
        "Its own text",
        "Fonts, fallback, shaping, right-to-left text, line breaking and emoji are handled in \
Rust. Glyphs are cached in an atlas and drawn in one pass.",
    ),
    (
        "Look and platform are separate",
        "A painter decides how each control looks. A host owns the window and the input. Swap \
either without touching the other.",
    ),
    (
        "No window needed",
        "The renderer only needs a surface. It can draw into another wgpu app, such as a game \
or a CAD tool, or into an offscreen texture.",
    ),
];

const WHERE: &[(&str, &str)] = &[
    ("Mac", "A desktop window on Metal. idealyst dev --gpu or idealyst run macos --gpu."),
    ("iPhone", "The whole app on Metal. idealyst run ios --gpu."),
    ("Android", "The whole app on Vulkan. idealyst run android --gpu."),
    (
        "Inside another app",
        "A live GPU preview can sit inside any idealyst app's graphics view, the web included.",
    ),
    (
        "Phone look on the desktop",
        "idealyst run sim opens a window painted like iOS or Android, at phone, tablet or TV \
size, so you can design without a simulator.",
    ),
];

const USES: &[(&str, &str)] = &[
    (
        "Screenshots without a screen",
        "Headless mode renders to a texture and reads it back as a PNG. It falls back to a \
software GPU on servers that have none.",
    ),
    (
        "The Robot",
        "Dev builds answer the Robot like any native app, screenshots included.",
    ),
    (
        "Each save",
        "The app is rebuilt and restarted. There is no hot reload on the GPU renderer.",
    ),
];

const GAPS: &[&str] = &[
    "Windows and Linux desktop windows. The CLI refuses them until they're verified.",
    "A whole app on the web. The web canvas is only for previews inside another app.",
    "A release build. Only dev and run take --gpu.",
    "Accessibility on phones. On the desktop it's opt-in.",
    "Native views, such as a web view, over the surface, except on the Mac.",
    "Navigator headers, and a physical iPhone or Android device. Tested on the Simulator and \
an emulator.",
];

pub fn page() -> Element {
    super::super::page_meta(
        "GPU · idealyst",
        "The idealyst GPU renderer: the same app drawn with wgpu on the Mac, iPhone and Android.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "GPU",
                lead = "The same app, drawn by idealyst's own renderer instead of platform \
                        views. It is newer than the native backends and still rough in places.",
                cmd = "idealyst dev --gpu",
            )
            Topics(title = "Drawing, text and the renderer's layers", intro = "", items = HOW, panel = true)
            Topics(title = "Mac, iPhone, Android and embedded previews", intro = "", items = WHERE, panel = false)
            Topics(title = "Headless screenshots, the Robot and rebuilds", intro = "", items = USES, panel = true)
            NotYet(title = "Not yet supported on the GPU renderer", items = GAPS, panel = false)
        }
    }
}
