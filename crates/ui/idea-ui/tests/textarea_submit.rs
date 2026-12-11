//! `Textarea`'s `on_submit` (Enter sends, Shift/Alt+Enter starts a line) and
//! `return_key`, mounted on the recording host. ade's reply box (#2832).

use std::cell::Cell;
use std::rc::Rc;

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme, Textarea};
use runtime_core::primitives::key::{KeyEvent, KeyOutcome, KeySource};
use runtime_core::primitives::text_input::ReturnKey;
use runtime_core::{handle, signal, ui, Element, Signal};

fn mount(h: &Harness, build: impl FnOnce() -> Element) -> runtime_scene::Realized<u32> {
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    realized
}

/// `on_change` writing the text back into `text`.
fn setter(text: Signal<String>) -> Rc<dyn Fn(String)> {
    Rc::new(move |v: String| text.set(v))
}

fn key(key: &str, shift: bool, ctrl: bool, alt: bool, meta: bool) -> KeyEvent {
    KeyEvent { shift, ctrl, alt, meta, ..KeyEvent::new(key) }
}

#[test]
fn enter_submits_and_shift_or_alt_enter_starts_a_line() {
    let h = Harness::new();
    let sent = Rc::new(Cell::new(0));
    let _realized = {
        let sent = sent.clone();
        mount(&h, move || {
            let draft = signal(String::new());
            ui! {
                Textarea(
                    value = draft,
                    on_change = setter(draft),
                    on_submit = Some(handle(move || sent.set(sent.get() + 1))),
                )
            }
        })
    };
    let press = h.key_down_handler(0).expect("on_submit wires the text area's on_key_down");

    // Enter sends, and types no line break.
    assert_eq!(press(&key("Enter", false, false, false, false)), KeyOutcome::PreventDefault);
    assert_eq!(sent.get(), 1);
    // Ctrl+Enter and Cmd+Enter send too.
    assert_eq!(press(&key("Enter", false, true, false, false)), KeyOutcome::PreventDefault);
    assert_eq!(press(&key("Enter", false, false, false, true)), KeyOutcome::PreventDefault);
    assert_eq!(sent.get(), 3);
    // Shift+Enter and Alt/Option+Enter are left to the text area, which
    // types the line break on every backend.
    assert_eq!(press(&key("Enter", true, false, false, false)), KeyOutcome::Default);
    assert_eq!(press(&key("Enter", false, false, true, false)), KeyOutcome::Default);
    assert_eq!(press(&key("Enter", true, false, false, true)), KeyOutcome::Default);
    // Any other key types as usual.
    assert_eq!(press(&key("a", false, false, false, false)), KeyOutcome::Default);
    assert_eq!(sent.get(), 3, "only the plain and Ctrl/Cmd Enters sent");
}

/// An Enter that confirms an IME composition (a Japanese conversion) is
/// the input method's: it neither sends nor is kept from the IME.
#[test]
fn enter_during_ime_composition_does_not_submit() {
    let h = Harness::new();
    let sent = Rc::new(Cell::new(0));
    let _realized = {
        let sent = sent.clone();
        mount(&h, move || {
            let draft = signal(String::new());
            ui! { Textarea(value = draft, on_change = setter(draft), on_submit = Some(handle(move || sent.set(sent.get() + 1)))) }
        })
    };
    let press = h.key_down_handler(0).expect("on_key_down");
    let confirming = KeyEvent { composing: true, ..KeyEvent::new("Enter") };
    assert_eq!(press(&confirming), KeyOutcome::Default);
    assert_eq!(sent.get(), 0);
    // Once the composition is confirmed, Enter sends.
    assert_eq!(press(&KeyEvent::new("Enter")), KeyOutcome::PreventDefault);
    assert_eq!(sent.get(), 1);
}

/// A phone's soft keyboard keeps its newline key: its return starts a line
/// unless `return_key` labels it as an action, and then it sends. A
/// hardware keyboard's Enter sends either way.
#[test]
fn soft_keyboard_return_sends_only_with_a_labelled_return_key() {
    for (return_key, soft_sends) in [(ReturnKey::Default, false), (ReturnKey::Send, true)] {
        let h = Harness::new();
        let sent = Rc::new(Cell::new(0));
        let _realized = {
            let sent = sent.clone();
            mount(&h, move || {
                let draft = signal(String::new());
                ui! {
                    Textarea(
                        value = draft,
                        on_change = setter(draft),
                        on_submit = Some(handle(move || sent.set(sent.get() + 1))),
                        return_key = return_key,
                    )
                }
            })
        };
        let press = h.key_down_handler(0).expect("on_key_down");
        let soft = KeyEvent { source: KeySource::SoftKeyboard, ..KeyEvent::new("Enter") };
        let want = if soft_sends { KeyOutcome::PreventDefault } else { KeyOutcome::Default };
        assert_eq!(press(&soft), want, "{return_key:?}");
        assert_eq!(sent.get(), soft_sends as u32, "{return_key:?}");
        assert_eq!(press(&KeyEvent::new("Enter")), KeyOutcome::PreventDefault, "{return_key:?}");
    }
}

/// With no `on_submit`, Enter is left alone: no key handler at all, so a
/// Textarea that isn't a chat box behaves as it always has.
#[test]
fn without_on_submit_the_text_area_takes_no_key_handler() {
    let h = Harness::new();
    let _realized = mount(&h, || {
        let text = signal(String::new());
        ui! { Textarea(value = text, on_change = setter(text)) }
    });
    assert!(h.key_down_handler(0).is_none());
}

#[test]
fn return_key_reaches_the_text_area_and_default_makes_no_call() {
    let h = Harness::new();
    h.record_all();
    let _realized = mount(&h, || {
        let a = signal(String::new());
        let b = signal(String::new());
        ui! {
            view() {
                Textarea(value = a, on_change = setter(a), return_key = ReturnKey::Send)
                Textarea(value = b, on_change = setter(b))
            }
        }
    });
    let ops: Vec<String> =
        h.take_log().into_iter().filter(|l| l.starts_with("update_text_input_return_key")).collect();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert!(ops[0].ends_with(" Send"), "{ops:?}");
}
