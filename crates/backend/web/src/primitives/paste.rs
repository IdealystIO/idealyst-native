//! `on_paste` for the web's `<input>` and `<textarea>`.
//!
//! A `paste` listener on the field reads `ClipboardEvent.clipboardData`.
//! Its `files` are what the browser hands over without a permission
//! prompt (a screenshot arrives as `image.png`, a copied file as itself),
//! and the paste event is the only place it does. They become the same
//! [`DroppedFile`](runtime_shared::DroppedFile)s a drop delivers
//! (`file_drop::files_of`), so file-picker reads both alike.
//!
//! The handler runs synchronously inside the event, before the browser
//! inserts the text, so a handler that calls `skip_text` is honoured with
//! `preventDefault()`. A paste with no files never reaches the handler
//! (`runtime_shared::paste::deliver`), and its default is untouched.

use runtime_shared::PasteHandler;
use web_glue::JsCast;
use web_glue::dom::{ClipboardEvent, Node};

use crate::WebBackend;

/// Listen for pastes on the field `node` (the `<input>` / `<textarea>`).
/// The listener is tracked with the node, so it goes when the node does.
pub(crate) fn install(b: &mut WebBackend, node: &Node, handler: PasteHandler) {
    let id = b.node_id(node);
    b.track_listener(id, node, "paste", false, move |ev| {
        let ev: ClipboardEvent = ev.unchecked_into();
        if !deliver(&ev, &*handler) {
            ev.prevent_default();
        }
    });
}

/// Hand `ev`'s files to `handler`; whether the field should still insert
/// the paste's text. Text counts only as `text/plain`, the flavour an
/// `<input>` / `<textarea>` inserts.
pub(crate) fn deliver(ev: &ClipboardEvent, handler: &dyn Fn(&runtime_shared::PasteEvent)) -> bool {
    let Some(dt) = ev.clipboard_data() else {
        return true;
    };
    let files = super::file_drop::files_of(&dt);
    let has_text = dt.types().iter().any(|t| t == "text/plain");
    runtime_shared::paste::deliver(handler, files, has_text)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use runtime_shared::PasteEvent;
    use wasm_bindgen_test::*;
    use web_glue::JsCast;

    use crate::WebBackend;
    use runtime_vocabulary::caps::TextInputOps;

    /// A `paste` the way a browser fires one: `clipboardData` holding
    /// `files` (name, type, text) and, when `text` is `Some`, `text/plain`.
    fn paste_event(files: &[(&str, &str, &str)], text: Option<&str>) -> web_glue::dom::ClipboardEvent {
        let mut src = String::from("const dt = new DataTransfer();");
        for (name, ty, body) in files {
            src.push_str(&format!("dt.items.add(new File([{body:?}], {name:?}, {{ type: {ty:?} }}));"));
        }
        if let Some(t) = text {
            src.push_str(&format!("dt.setData('text/plain', {t:?});"));
        }
        src.push_str("return new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true });");
        let make = web_glue::js::Function::new_no_args(&src);
        make.call0(&web_glue::JsValue::undefined()).unwrap().unchecked_into()
    }

    type Seen = Rc<RefCell<Vec<(Vec<String>, bool)>>>;

    fn recorder(seen: &Seen, skip: bool) -> runtime_shared::PasteHandler {
        let seen = seen.clone();
        Rc::new(move |e: &PasteEvent| {
            seen.borrow_mut().push((e.files.iter().map(|f| f.name.clone()).collect(), e.has_text()));
            if skip {
                e.skip_text();
            }
        })
    }

    fn setup() -> WebBackend {
        crate::tests::install_mount();
        WebBackend::new("#app")
    }

    /// The pasted screenshot reaches `on_paste` as the browser's own
    /// `File`, the same handle a drop gives file-picker; the text beside
    /// it still inserts (the default isn't prevented).
    #[wasm_bindgen_test]
    fn a_pasted_image_reaches_on_paste_and_the_text_still_inserts() {
        let mut b = setup();
        let node = b.create_text_input("", None, Rc::new(|_| {}), None, None, false, &Default::default());
        let seen: Seen = Rc::default();
        b.set_text_input_paste_handler(&node, recorder(&seen, false));
        let ev = paste_event(&[("image.png", "image/png", "png")], Some("caption"));
        node.dispatch_event(&ev).unwrap();
        assert_eq!(*seen.borrow(), vec![(vec!["image.png".to_string()], true)]);
        assert!(!ev.default_prevented(), "the text inserts as it always did");
    }

    /// `skip_text` keeps the text out: the paste's default is prevented.
    #[wasm_bindgen_test]
    fn skip_text_prevents_the_default_paste() {
        let mut b = setup();
        let node = b.create_text_area("", None, true, None, None, Rc::new(|_| {}), None, &Default::default());
        let seen: Seen = Rc::default();
        b.set_text_input_paste_handler(&node, recorder(&seen, true));
        let ev = paste_event(&[("a.pdf", "application/pdf", "%PDF")], Some("a.pdf"));
        node.dispatch_event(&ev).unwrap();
        assert_eq!(seen.borrow().len(), 1);
        assert!(ev.default_prevented());
    }

    /// A text-only paste never reaches `on_paste`, and nothing about the
    /// paste changes.
    #[wasm_bindgen_test]
    fn a_text_only_paste_is_left_alone() {
        let mut b = setup();
        let node = b.create_text_input("", None, Rc::new(|_| {}), None, None, false, &Default::default());
        let seen: Seen = Rc::default();
        b.set_text_input_paste_handler(&node, recorder(&seen, true));
        let ev = paste_event(&[], Some("hello"));
        node.dispatch_event(&ev).unwrap();
        assert!(seen.borrow().is_empty());
        assert!(!ev.default_prevented());
    }

    /// The file rides in `source` as a `web_glue::dom::File`, which is
    /// what file-picker's `picked_from_dropped` downcasts.
    #[wasm_bindgen_test]
    fn a_pasted_file_carries_the_glue_file() {
        let ev = paste_event(&[("shot.png", "image/png", "abc")], None);
        let got: Rc<RefCell<Option<(String, String, Option<u64>, bool)>>> = Rc::default();
        let g = got.clone();
        super::deliver(&ev, &move |e: &PasteEvent| {
            let f = &e.files[0];
            let is_file = f.source.as_ref().is_some_and(|s| s.downcast_ref::<web_glue::dom::File>().is_some());
            *g.borrow_mut() = Some((f.name.clone(), f.mime.clone(), f.size, is_file));
        });
        assert_eq!(got.borrow().clone(), Some(("shot.png".into(), "image/png".into(), Some(3), true)));
    }
}
