//! On-device regression app for a label whose word is wider than its box
//! (#994); `run.sh` drives it.
//!
//! Two labels in boxes 60 wide: "NOTIFICATIONS", one word wider than the
//! box, and "ACTIVE now", two words that each fit. The long word must stay
//! one whole line, so its label is shorter than the two-word one, which
//! still breaks between its words; and its label reaches past the box, the
//! word overflowing it as on web.
//!
//! Bug it guards: `StaticLayout` split a word that didn't fit its line
//! between characters, so a narrow upper-case table header drew "ACTIV" /
//! "E".

use runtime_core::{stylesheet, ui, Element};

stylesheet! {
    /// A box narrower than "NOTIFICATIONS" and wider than "ACTIVE". Nothing
    /// in the chain states `overflow`: a child draws past its parent unless
    /// that parent says `overflow: hidden`, on Android as on iOS and web
    /// (#2842).
    pub Narrow<()> {
        base(_t) {
            width: 60.0,
            margin_bottom: 8.0,
        }
    }
}

pub fn app() -> Element {
    ui! {
        view {
            view(style = Narrow()) { text { "NOTIFICATIONS" } }
            view(style = Narrow()) { text { "ACTIVE now" } }
            text { "这是一个没有空格的中文句子用来检查换行" }
        }
    }
}

pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}

pub fn scene_app() -> Element {
    app()
}
