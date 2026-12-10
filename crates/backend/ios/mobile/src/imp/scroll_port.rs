//! `IntrospectionOps::scroll_port` / `set_scroll_offset` on iOS: any node
//! whose view is a `UIScrollView` (a `scroll_view`, a virtualizer's
//! collection view). A window does not scroll: no `Host` scroller.
//!
//! Also [`lead_inset`], the conversion every offset a scroller reports or
//! accepts goes through.

use objc2::msg_send;
use objc2_foundation::{CGPoint, CGRect, CGSize};
use runtime_vocabulary::caps::{NativeInjection, ScrollPort, ScrollTarget};

use super::callbacks::UIEdgeInsets;
use super::IosNode;

/// The leading `adjustedContentInset` `(left, top)`: where a scroller's
/// range starts. UIKit insets a scroll view under the status bar or a
/// navigation bar by the safe area (`contentInsetAdjustmentBehavior`), and
/// at its top `contentOffset.y` reads minus that inset (-68 under a
/// Dynamic Island). Every offset the backend reports or accepts —
/// `on_scroll`, the handle's `scroll_to`, `node_scroll` /
/// `set_node_scroll`, the Robot's scroll port — is `contentOffset` PLUS
/// this, so the top reads 0 as on every other backend, and a navigator
/// resetting a page to `(0, 0)` lands at its top rather than 68 points
/// under the status bar. The virtualizer follows the same rule
/// (`virtualizer::ListGeometry`).
pub(crate) fn lead_inset<T: objc2::Message>(view: &T) -> (f64, f64) {
    let inset: UIEdgeInsets = unsafe { msg_send![view, adjustedContentInset] };
    (inset.left, inset.top)
}

fn is_scroller(node: &IosNode) -> bool {
    unsafe { msg_send![node.as_view(), isKindOfClass: objc2::class!(UIScrollView)] }
}

/// The offset is `contentOffset` from the start of the range
/// ([`lead_inset`]); the range runs to the content's far edge plus the
/// bottom/right `adjustedContentInset` (where UIKit itself stops a drag),
/// less the visible size.
pub(crate) fn scroll_port(node: &IosNode, target: ScrollTarget) -> Option<ScrollPort> {
    if target != ScrollTarget::Node || !is_scroller(node) {
        return None;
    }
    let view = node.as_view();
    let offset: CGPoint = unsafe { msg_send![view, contentOffset] };
    let size: CGSize = unsafe { msg_send![view, contentSize] };
    let bounds: CGRect = unsafe { msg_send![view, bounds] };
    let inset: UIEdgeInsets = unsafe { msg_send![view, adjustedContentInset] };
    Some(ScrollPort {
        x: (offset.x + inset.left) as f32,
        y: (offset.y + inset.top) as f32,
        max_x: (size.width + inset.left + inset.right - bounds.size.width).max(0.0) as f32,
        max_y: (size.height + inset.top + inset.bottom - bounds.size.height).max(0.0) as f32,
        port: None,
    })
}

/// `setContentOffset:` without animation — run as an injection because it
/// fires `scrollViewDidScroll:` (`on_scroll`) synchronously.
pub(crate) fn set_scroll_offset(node: &IosNode, target: ScrollTarget, x: f32, y: f32) -> Option<NativeInjection> {
    scroll_port(node, target)?;
    let node = node.clone();
    Some(Box::new(move || {
        let (left, top) = lead_inset(node.as_view());
        let p = CGPoint { x: x as f64 - left, y: y as f64 - top };
        let _: () = unsafe { msg_send![node.as_view(), setContentOffset: p] };
        Ok(())
    }))
}
