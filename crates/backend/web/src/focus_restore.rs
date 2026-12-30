//! `PortalOps::save_focus` / `restore_focus` on web: where keyboard focus
//! was before a navigator opened a surface over a screen, or moved a live
//! screen, and putting it back.
//!
//! The saved value is a `WeakRef`, so it keeps no element alive and can
//! never name another one. The check and the `focus()` run in a microtask:
//! `focus()` fires the element's listeners synchronously, and an author
//! `on_focus` may restyle and re-enter the backend the caller is borrowing.
//!
//! The element's text selection survives a move by itself (it is element
//! state), and `focus()` puts the caret back where it was.

use std::any::Any;

use web_glue::{JsCast, JsValue};

web_glue::import! {
    /// A `WeakRef` to the focused element, or slot 0 (`undefined`) when
    /// nothing has focus.
    fn js_focus_save() -> u32 =
        "() => { const a = document.activeElement; \
           if (!a || a === document.body || a === document.documentElement) return 0; \
           return G.add(new WeakRef(a)); }";

    /// The saved element when focus may go back to it: still in the
    /// document, and focus is on nothing, on it already, or on a portal
    /// root (focused only to trap focus). Otherwise slot 0: it is gone, or
    /// the user moved on to another element.
    fn js_focus_target(weak: u32) -> u32 =
        "(w) => { const e = G.get(w).deref(); if (!e || !e.isConnected) return 0; \
           const a = document.activeElement; \
           if (a && a !== e && a !== document.body && a !== document.documentElement \
               && !a.hasAttribute('data-portal-id')) return 0; \
           return G.add(e); }";
}

struct SavedFocus(JsValue);

fn owned(idx: u32) -> Option<JsValue> {
    // SAFETY: `idx` is 0 or a slot the snippet just made with `G.add`,
    // which nothing else holds.
    let value = unsafe { JsValue::from_raw(idx) };
    (idx != 0).then_some(value)
}

pub(crate) fn save() -> Option<Box<dyn Any>> {
    let weak = owned(unsafe { js_focus_save() })?;
    Some(Box::new(SavedFocus(weak)))
}

fn target(weak: &JsValue) -> Option<web_glue::dom::HtmlElement> {
    owned(unsafe { js_focus_target(weak.raw()) })?.dyn_into::<web_glue::dom::HtmlElement>().ok()
}

pub(crate) fn restore(saved: Box<dyn Any>) -> bool {
    let Ok(saved) = saved.downcast::<SavedFocus>() else { return false };
    if target(&saved.0).is_none() {
        return false;
    }
    runtime_shared::schedule_microtask(move || {
        // Asked again: the user may have moved on since.
        let Some(element) = target(&saved.0) else { return };
        // `preventScroll`: closing a surface must not move the screen
        // beneath.
        crate::pending_focus::moving_focus(|| {
            let _ = element.focus_prevent_scroll();
        });
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;
    use web_glue::dom::{HtmlElement, HtmlInputElement};

    wasm_bindgen_test_configure!(run_in_browser);

    fn document() -> web_glue::dom::Document {
        web_glue::dom::window().expect("window").document().expect("document")
    }

    fn mount(tag: &str) -> HtmlElement {
        let element = document().create_element(tag).expect("create");
        document().body().expect("body").append_child(&element).expect("append");
        element.unchecked_into()
    }

    fn active_is(element: &HtmlElement) -> bool {
        document().active_element().is_some_and(|a| element.is_same_node(Some(a.as_ref())))
    }

    async fn microtasks_ran() {
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window()
                .expect("window")
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 0)
                .expect("timeout");
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// Focus goes back to the saved field, caret and all, after a move that
    /// dropped it (a live screen taken out of the document and put back).
    #[wasm_bindgen_test]
    async fn focus_and_selection_return_to_a_moved_field() {
        let field: HtmlInputElement = mount("input").unchecked_into();
        field.set_value("half typed");
        field.focus().expect("focus");
        field.set_selection_range(2, 6).expect("select");
        let saved = save().expect("a focused field");

        field.remove();
        document().body().expect("body").append_child(&field).expect("reattach");
        assert!(!active_is(&field), "test setup: the move dropped focus");

        assert!(restore(saved));
        microtasks_ran().await;
        assert!(active_is(&field));
        assert_eq!(field.selection_start().ok().flatten(), Some(2));
        assert_eq!(field.selection_end().ok().flatten(), Some(6));
        field.remove();
    }

    /// Focus stays put when the user moved on to another element, and when
    /// the saved one is gone. A portal root, focused only to trap focus,
    /// doesn't count as moving on.
    #[wasm_bindgen_test]
    async fn focus_is_left_alone_when_moved_on_or_gone() {
        let (row, other, trap) = (mount("button"), mount("button"), mount("div"));
        trap.set_attribute("data-portal-id", "9").expect("attr");
        trap.set_attribute("tabindex", "-1").expect("attr");
        assert!(save().is_none(), "nothing has focus");
        row.focus().expect("focus");
        let (first, second, third) = (save().unwrap(), save().unwrap(), save().unwrap());

        other.focus().expect("focus");
        assert!(!restore(first));
        microtasks_ran().await;
        assert!(active_is(&other));

        trap.focus().expect("focus");
        assert!(restore(second));
        microtasks_ran().await;
        assert!(active_is(&row));

        row.remove();
        assert!(!restore(third));
        other.remove();
        trap.remove();
    }
}
