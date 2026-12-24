//! The `button` primitive — a `<button>` element plus a click closure
//! the element owns (`glue_dom::set_press_onclick`).

use crate::WebBackend;
use runtime_shared::{ButtonHandle, ButtonOps};
use std::any::Any;
use std::rc::Rc;
use web_glue::JsCast;
use web_glue::dom::Node;

pub(crate) fn create(
    b: &mut WebBackend,
    label: &str,
    on_click: Rc<dyn Fn()>,
    leading_icon: Option<&runtime_shared::IconData>,
    trailing_icon: Option<&runtime_shared::IconData>,
) -> Node {
    // Ensure the global style element exists so the `:where(button)`
    // UA reset is in place before any author class rules attach to
    // this element. Cheap after the first call (just a flag check).
    let _ = b.ensure_style_element();
    // HYDRATION: adopt the SSR `<button>` (its label/content is already
    // there) and only wire the click handler below. The button's content
    // is built internally (not via separate scene `create_*` calls), so
    // the cursor treats it as one node — we skip the content-build branch.
    // The icons and label `<span>` inside are built here, so the cursor
    // must skip them.
    if let Some(adopted) = b.hydrate_next_skip_subtree("button") {
        let button: web_glue::dom::HtmlElement = adopted.unchecked_into();
        crate::glue_dom::set_press_onclick(&button, move || on_click());
        // See the fresh-create path below.
        super::touch::swallow_ancestor_touch(button.as_ref());
        return button.unchecked_into::<Node>();
    }
    let button = b
        .doc
        .create_element("button")
        .expect("create button")
        .unchecked_into::<web_glue::dom::HtmlElement>();

    // If icons are present, build structured content; otherwise plain text.
    if leading_icon.is_some() || trailing_icon.is_some() {
        // Use inline-flex layout for icon + text alignment.
        let _ = button.set_attribute("style", css::BUTTON_CONTENT_STYLE);
        if let Some(icon_data) = leading_icon {
            let svg_node = super::icon::create(b, icon_data, None);
            let _ = button.append_child(&svg_node);
        }
        // Label as a <span>.
        let span = b.doc.create_element("span").expect("create span");
        span.set_text_content(Some(label));
        let _ = button.append_child(&span);
        if let Some(icon_data) = trailing_icon {
            let svg_node = super::icon::create(b, icon_data, None);
            let _ = button.append_child(&svg_node);
        }
    } else {
        button.set_text_content(Some(label));
    }

    crate::glue_dom::set_press_onclick(&button, move || on_click());
    // Consume the press from ancestor `on_touch` recognizers so a button
    // inside a clickable row / tappable card doesn't ALSO trigger the
    // ancestor — matching native's single-view touch delivery. See
    // `touch::swallow_ancestor_touch`.
    super::touch::swallow_ancestor_touch(button.as_ref());
    let node: Node = button.unchecked_into();
    b.hydrate_note_fresh(&node);
    node
}

/// Rebuild the button's content around its current label for live icons.
pub(crate) fn update_icons(
    b: &mut WebBackend,
    node: &Node,
    leading_icon: Option<&runtime_shared::IconData>,
    trailing_icon: Option<&runtime_shared::IconData>,
) {
    let Some(button) = node.dyn_ref::<web_glue::dom::HtmlElement>() else { return };
    // Icons are `<svg>`s with no text, so this is the label.
    let label = button.text_content().unwrap_or_default();
    button.set_text_content(Some(""));
    if leading_icon.is_none() && trailing_icon.is_none() {
        button.set_text_content(Some(&label));
        return;
    }
    // Property by property: the style attribute also holds the author's
    // inline layer. `BUTTON_CONTENT_STYLE`'s declarations.
    let style = button.style();
    for declaration in css::BUTTON_CONTENT_STYLE.split(';') {
        if let Some((name, value)) = declaration.split_once(':') {
            let _ = style.set_property(name.trim(), value.trim());
        }
    }
    if let Some(icon) = leading_icon {
        let svg = super::icon::create(b, icon, None);
        let _ = button.append_child(&svg);
    }
    let span = b.doc.create_element("span").expect("create span");
    span.set_text_content(Some(&label));
    let _ = button.append_child(&span);
    if let Some(icon) = trailing_icon {
        let svg = super::icon::create(b, icon, None);
        let _ = button.append_child(&svg);
    }
}

/// A live label: with icons it is the `<span>` between them, and writing the
/// button's own text would remove them.
pub(crate) fn update_label(node: &Node, label: &str) {
    let span = node
        .dyn_ref::<web_glue::dom::Element>()
        .and_then(|button| button.query_selector(":scope > span").ok().flatten());
    match span {
        Some(span) => span.set_text_content(Some(label)),
        None => node.set_text_content(Some(label)),
    }
}

/// The node was created via `create_element("button")` then upcast to
/// `Node`. Cast it back to `HtmlElement` so the ops table can call
/// `.click()` on it. The clone is cheap — it's a glue `JsValue`
/// clone (refcount bump on the JS object handle, no DOM duplication).
pub(crate) fn make_handle(node: &Node) -> ButtonHandle {
    let html: web_glue::dom::HtmlElement = node
        .clone()
        .dyn_into()
        .expect("button node is not an HtmlElement");
    ButtonHandle::new(Rc::new(html), &WebButtonOps)
}

/// `ButtonOps` impl for the web backend. The `node` parameter comes
/// from the `ButtonHandle`'s internal `Rc<dyn Any>`, which we built
/// out of an `HtmlElement` in `make_handle`. Downcast back to invoke
/// the DOM API.
struct WebButtonOps;
impl ButtonOps for WebButtonOps {
    fn click(&self, node: &dyn Any) {
        if let Some(html) = node.downcast_ref::<web_glue::dom::HtmlElement>() {
            html.click();
        }
    }

    fn rect(&self, node: &dyn Any) -> runtime_shared::ViewportRect {
        node.downcast_ref::<web_glue::dom::HtmlElement>()
            .map(measure_element_rect)
            .unwrap_or_default()
    }
}

fn measure_element_rect(el: &web_glue::dom::HtmlElement) -> runtime_shared::ViewportRect {
    let r = el.get_bounding_client_rect();
    runtime_shared::ViewportRect {
        x: r.x() as f32,
        y: r.y() as f32,
        width: r.width() as f32,
        height: r.height() as f32,
    }
}
