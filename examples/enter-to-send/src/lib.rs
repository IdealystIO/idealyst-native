//! `enter-to-send` — a chat reply box: idea-ui's `Textarea` with
//! `on_submit`.
//!
//! Enter (and Ctrl/Cmd+Enter) sends the draft and empties the box;
//! Shift+Enter and Alt/Option+Enter start a new line; an Enter that
//! confirms an input method's composition goes to the input method. The
//! first box keeps the phone keyboard's newline key; the second labels it
//! Send (`return_key`), so that key sends too.
//!
//! Robot handles: the boxes are `test_id = "reply"` and `"reply_send_key"`;
//! `sent` shows how many messages went and the last one, `draft` the
//! first box's text with line breaks shown as `⏎`, and `preview` the same
//! text as one truncated line (`lines = Some(1)`), as a chat list shows a
//! last message. `raw` is a bare
//! `text_area` whose last `on_key_down` event `keylog` shows (key,
//! modifiers, `composing`, `source`), to see what a platform reports.

use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme, Textarea, Typography};
use runtime_core::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{handle, rx, signal, stylesheet, text_area, ui, Color, Element, ReturnKey, Signal};

stylesheet! {
    pub Root<()> {
        base(_t) {
            flex_grow: 1.0,
            padding: 24.0,
            gap: 12.0,
            background: Color("#f7f8fb".into()),
        }
    }
}

/// A box's `on_change`, writing its text back.
fn setter(text: Signal<String>) -> Rc<dyn Fn(String)> {
    Rc::new(move |v: String| text.set(v))
}

pub fn app() -> Element {
    install_idea_theme(light_theme());
    let draft = signal(String::new());
    let other = signal(String::new());
    let sent = signal(Vec::<String>::new());
    let raw = signal(String::new());
    let keylog = signal(String::from("-"));
    let raw_area = text_area(raw, move |v: String| raw.set(v))
        .test_id("raw")
        .min_rows(1)
        .on_key_down(move |e: &KeyEvent| {
            let mods = [(e.shift, "shift"), (e.ctrl, "ctrl"), (e.alt, "alt"), (e.meta, "meta")]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, n)| *n)
                .collect::<Vec<_>>()
                .join("+");
            keylog.set(format!("{} [{mods}] composing={} {:?}", e.key, e.composing, e.source));
            KeyOutcome::Default
        });
    let send = |text: Signal<String>| {
        handle(move || {
            let t = text.get();
            if !t.trim().is_empty() {
                sent.update(|v| {
                    let mut v = v.clone();
                    v.push(t.replace('\n', "⏎"));
                    v
                });
                text.set(String::new());
            }
        })
    };
    ui! {
        view(style = Root()) {
            Textarea(
                value = draft,
                on_change = setter(draft),
                placeholder = Some("Reply (Enter sends, Shift+Enter starts a line)".to_string()),
                rows = 1u32,
                max_rows = 6u32,
                on_submit = Some(send(draft)),
                test_id = Some("reply"),
            )
            Textarea(
                value = other,
                on_change = setter(other),
                placeholder = Some("Reply with a Send key on a phone".to_string()),
                rows = 1u32,
                max_rows = 6u32,
                on_submit = Some(send(other)),
                return_key = ReturnKey::Send,
                test_id = Some("reply_send_key"),
            )
            text(test_id = "sent") {
                move || match sent.get().last() {
                    Some(last) => format!("sent {}: {last}", sent.get().len()),
                    None => "sent 0".to_string(),
                }
            }
            raw_area
            text(test_id = "keylog") { move || format!("key: {}", keylog.get()) }
            text(test_id = "draft") { move || format!("draft: {}", draft.get().replace('\n', "⏎")) }
            Typography(
                content = rx!(format!("preview: {}", draft.get().replace('\n', " "))),
                lines = Some(1),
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
