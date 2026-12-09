//! Windows implementation of the SVG SDK — the backend's own SVG image.
//!
//! One `image()` node fed the markup as an SVG `data:` URI; the shared
//! [`crate::image_leaf`] explains why.
//!
//! Gap: the Windows image decoder is built without a font stack, so SVG
//! `<text>` is not drawn (the image contract states this for native); iOS,
//! macOS, Android and Linux shape it against system fonts.

use std::cell::RefCell;
use std::rc::Rc;

use backend_windows::{WindowsBackend, WindowsNode};

use crate::{SvgOps, SvgProps};

pub(crate) static OPS: &dyn SvgOps = &WindowsSvgOps;

fn key(node: &WindowsNode) -> usize {
    node.id() as usize
}

/// Build the image node for one `Svg` payload and bind its markup.
pub(crate) fn build(props: &Rc<SvgProps>, backend: &Rc<RefCell<WindowsBackend>>) -> WindowsNode {
    crate::image_leaf::build(props, backend, key)
}

struct WindowsSvgOps;

impl SvgOps for WindowsSvgOps {
    fn intrinsic_size(&self, node: &dyn std::any::Any) -> Option<(f32, f32)> {
        crate::image_leaf::intrinsic_size(key(node.downcast_ref::<WindowsNode>()?))
    }
}
