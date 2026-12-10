//! `desktop-shells`: one app, run on every desktop shell with plain
//! `cargo run` (see `Cargo.toml` for the commands).
//!
//! It shows an `asset!` image from `assets/images/logo.png`, which no
//! build step copies anywhere: run from this directory, every shell finds
//! it under `<cwd>/assets`. The line under the image says whether it
//! loaded.
//!
//! `DESKTOP_SHELLS_EXIT_ON_IMAGE=1` exits once the image settles: status 0
//! when it loaded, 3 when it failed. That makes a shell check scriptable
//! without anyone looking at the window.

use idealyst::assets::{kinds::Image, Asset};
use idealyst::{signal, ui, Element};

/// Read from `assets/images/logo.png` at run time; nothing embeds it.
static LOGO: Asset<Image> = idealyst::asset!("images/logo.png");

/// The app: a title, the bundled logo and its load status.
pub fn app() -> Element {
    let status = signal("Loading assets/images/logo.png…".to_string());
    let loaded = move |_: &idealyst::ImageLoadEvent| {
        status.set("Image loaded from assets/images/logo.png".to_string());
        settle(true);
    };
    let failed = move || {
        status.set("Image failed to load".to_string());
        settle(false);
    };
    ui! {
        view {
            text { "Hello from plain cargo run" }
            image(
                asset = &LOGO,
                on_load = loaded,
                on_error = failed,
            )
            text { move || status.get() }
        }
    }
}

fn settle(loaded: bool) {
    eprintln!("[desktop-shells] image {}", if loaded { "loaded" } else { "failed" });
    if std::env::var_os("DESKTOP_SHELLS_EXIT_ON_IMAGE").is_some() {
        std::process::exit(if loaded { 0 } else { 3 });
    }
}

/// No SDK payloads to register.
pub fn register_scene_extensions<H: idealyst::scene::Host>(
    _registry: &mut idealyst::scene::Registry<H>,
) {
}
