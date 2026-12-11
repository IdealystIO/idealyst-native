//! `chat-list` — a chat: an end-anchored (`ListAnchor::End`) `flat_list`
//! of measured rows.
//!
//! 300 one-line messages, each estimated at 48 pt but about half that once
//! measured, so every row that scrolls in is measured to a new size and the
//! list corrects its offset to keep the reader's place. Fling toward the
//! top: the fling must coast on through those corrections, not stop at the
//! first one.
//!
//! The list's `test_id` is `chat`; its status line (`test_id = "status"`)
//! shows the offset and whether the reader is at the end, read through the
//! list's handle on each scroll event.

use std::rc::Rc;

use runtime_core::{signal, stylesheet, ui, Color, Element, FlatListItemSize, ListAnchor};

stylesheet! {
    pub Root<()> {
        base(_t) {
            flex_grow: 1.0,
            background: Color("#f7f8fb".into()),
        }
    }
}

stylesheet! {
    pub Fill<()> {
        base(_t) {
            flex_grow: 1.0,
        }
    }
}

stylesheet! {
    pub Message<()> {
        base(_t) {
            padding_left: 12,
            padding_right: 12,
        }
    }
}

/// The size every row is estimated at, before it is measured.
const ESTIMATE: f32 = 48.0;
const MESSAGES: u64 = 300;

pub fn app() -> Element {
    let messages = signal((0..MESSAGES).collect::<Vec<u64>>());
    let offset = signal(0.0f32);
    let at_end = signal(true);
    ui! {
        view(style = Root()) {
            text(test_id = "status") { "offset {offset}, at end {at_end}" }
            flat_list(
                data = messages,
                key = |_, m: &u64| *m,
                size = FlatListItemSize::Measured(Rc::new(|_, _| ESTIMATE)),
                render = |_, m: &u64| ui! {
                    view(style = Message()) { text { format!("message {m}") } }
                },
                style = Fill(),
                anchor = ListAnchor::End,
                on_at_end = move |v: bool| at_end.set(v),
                on_scroll = move |_x: f32, y: f32| offset.set(y.round()),
                test_id = "chat",
            )
        }
    }
}

/// The Android wrapper's entry.
pub fn scene_app() -> Element {
    app()
}

/// SDK-handler registration seam. This app registers nothing.
pub fn register_scene_extensions<H: runtime_scene::Host>(
    _registry: &mut runtime_scene::Registry<H>,
) {
}
