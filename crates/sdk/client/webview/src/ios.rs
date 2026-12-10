//! iOS hosting of the WebView SDK's `WKWebView` ([`crate::apple`]).
//!
//! The view is a plain `UIView` to the backend: `register_external_view`
//! gives it a layout node, so the flex tree sizes and places it like any
//! view, and it is returned as `IosNode::View`. Author callbacks are
//! committed with the iOS backend's `newcore::schedule_flush`.

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use backend_ios::{IosBackend, IosNode};
use objc2::rc::Retained;
use objc2_ui_kit::UIView;

use crate::{apple, WebViewOps, WebViewProps};

pub(crate) static OPS: &dyn WebViewOps = &IosWebViewOps;

/// Build the `WKWebView` for one `WebView` payload, hosted as a view.
pub(crate) fn build(props: &Rc<WebViewProps>, backend: &Rc<RefCell<IosBackend>>) -> IosNode {
    let mtm = backend.borrow().mtm();
    let web_view = apple::attach(props, mtm, backend_ios::newcore::schedule_flush);
    // A `WKWebView` is a `UIView` subclass: the cast is the type system's,
    // not a conversion.
    let view: Retained<UIView> = unsafe { Retained::cast(web_view) };
    backend.borrow_mut().register_external_view(&view);
    IosNode::View(view)
}

/// The `WKWebView` behind a handle's node, if it is one.
fn web_view_of(node: &dyn Any) -> Option<&UIView> {
    let IosNode::View(view) = node.downcast_ref::<IosNode>()? else { return None };
    apple::is_web_view(view).then_some(&**view)
}

struct IosWebViewOps;

impl WebViewOps for IosWebViewOps {
    fn post_message(&self, node: &dyn Any, msg: &str) {
        if let Some(view) = web_view_of(node) {
            apple::post_message(view, msg);
        }
    }

    fn reload(&self, node: &dyn Any) {
        if let Some(view) = web_view_of(node) {
            apple::reload(view);
        }
    }
}
