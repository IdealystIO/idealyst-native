//! `chat-list` — a chat: an end-anchored (`ListAnchor::End`) `flat_list`
//! of measured rows.
//!
//! 300 one-line messages, each estimated at 48 pt but about half that once
//! measured, so every row that scrolls in is measured to a new size and the
//! list corrects its offset to keep the reader's place. Fling toward the
//! top: the fling must coast on through those corrections, not stop at the
//! first one.
//!
//! A reply box floats over the list's bottom edge, and the list keeps room
//! for it with `content_inset_end`, following the box's height: the last
//! message rests just above the box, stays there as the box grows a line
//! ("grow", `test_id = "grow"`), and rows still scroll under it.
//!
//! The list's `test_id` is `chat`; its status line (`test_id = "status"`)
//! shows the offset and whether the reader is at the end.

use std::rc::Rc;

use runtime_core::{
    memo, signal, stylesheet, ui, Color, Element, FlatListItemSize, Length, ListAnchor, Position,
};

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

stylesheet! {
    pub Stage<()> {
        base(_t) {
            flex_grow: 1.0,
            min_height: 0.0,
        }
    }
}

stylesheet! {
    /// Floats over the list's bottom edge; as tall as its draft lines and
    /// padding, which `box_height` mirrors for the list's inset.
    pub ReplyBox<()> {
        base(_t) {
            position: Position::Absolute,
            left: Length::Px(0.0),
            right: Length::Px(0.0),
            bottom: Length::Px(0.0),
            padding: 12,
            background: Color("#dfe6f5ee".into()),
        }
    }
}

stylesheet! {
    pub DraftLine<()> {
        base(_t) {
            height: 20.0,
        }
    }
}

/// The reply box's height for `lines` lines of draft: the lines and the
/// 12 pt padding above and below.
fn box_height(lines: usize) -> f32 {
    24.0 + 20.0 * lines as f32
}

/// The size every row is estimated at, before it is measured.
const ESTIMATE: f32 = 48.0;
const MESSAGES: u64 = 300;
/// The reply box grows to this many lines, then back to one.
const MAX_LINES: usize = 6;

pub fn app() -> Element {
    let messages = signal((0..MESSAGES).collect::<Vec<u64>>());
    let offset = signal(0.0f32);
    let at_end = signal(true);
    let lines = signal(1usize);
    let reply_height = memo(move || box_height(lines.get()));
    ui! {
        view(style = Root()) {
            text(test_id = "status") { "offset {offset}, at end {at_end}" }
            view(style = Stage()) {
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
                content_inset_end = reply_height,
                test_id = "chat",
            )
            view(style = ReplyBox()) {
                view(style = DraftLine()) {
                    button(
                        label = "grow".to_string(),
                        test_id = "grow",
                        on_click = move || lines.set(lines.get() % MAX_LINES + 1),
                    )
                }
                for line in 1..MAX_LINES {
                    if line < lines.get() {
                        view(style = DraftLine()) { text { format!("draft line {line}") } }
                    }
                }
            }
            }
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
