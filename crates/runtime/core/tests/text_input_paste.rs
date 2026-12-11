//! `on_paste` on the AUTHOR surface: `ui!` accepts it inline on
//! `text_input`, the builder chain takes it on `text_area`, and the event
//! types are spelled through `runtime_core` (no `runtime-shared`
//! dependency). The compile-time pin for the paste channel.

use runtime_core::{signal, text_area, ui, DroppedFile, Element, FileBytes, PasteEvent};

#[allow(dead_code)]
fn chat_box() -> Element {
    let draft = signal(String::new());
    ui! {
        view() {
            text_input(
                value = draft,
                on_change = move |s| draft.set(s),
                on_paste = move |e: &PasteEvent| {
                    let _: &Vec<DroppedFile> = &e.files;
                    if e.has_text() {
                        e.skip_text();
                    }
                },
            )
            text_area(draft, move |s| draft.set(s)).on_paste(|e: &PasteEvent| {
                let _ = e.files.iter().filter(|f| f.source.as_ref().is_some_and(|s| s.is::<FileBytes>())).count();
            })
        }
    }
}

#[test]
fn on_paste_is_reachable_from_runtime_core() {
    let ev = PasteEvent::new(Vec::new(), true);
    ev.skip_text();
    assert!(ev.text_skipped());
    let _ = chat_box as fn() -> Element;
}
