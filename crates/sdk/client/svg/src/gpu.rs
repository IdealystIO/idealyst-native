//! GPU backend (`render-wgpu`) implementation of the SVG SDK, behind the
//! `gpu` feature: one `image()` node fed the markup as an SVG `data:` URI
//! ([`crate::image_leaf`]).
//!
//! # Why the image path, not a vector path
//!
//! The engine's `image()` already decodes SVG with resvg and re-rasterizes
//! it at the size it is drawn and the surface's pixel scale, so it is crisp
//! on a Retina surface and through resizes, and it draws everything SVG
//! has (every filter, mask and gradient) exactly as the Linux and Windows
//! leaves do. A vector path would mean tessellating usvg's paths in the
//! engine's pipeline and rebuilding clip paths, masks, group opacity and
//! filters there — a second SVG renderer, inside a crate this SDK does not
//! own, to reach output resvg already produces. The one thing it would buy
//! is sharpness under a GPU transform animation mid-scale, which the image
//! path recovers at the next re-raster.

use std::cell::RefCell;
use std::rc::Rc;

use render_wgpu::{WgpuBackend, WgpuNode};

use crate::{SvgOps, SvgProps};

pub(crate) static OPS: &dyn SvgOps = &GpuSvgOps;

fn key(node: &WgpuNode) -> usize {
    Rc::as_ptr(node) as usize
}

/// Build the image node for one `Svg` payload and bind its markup.
pub(crate) fn build(props: &Rc<SvgProps>, backend: &Rc<RefCell<WgpuBackend>>) -> WgpuNode {
    crate::image_leaf::build(props, backend, key)
}

struct GpuSvgOps;

impl SvgOps for GpuSvgOps {
    fn intrinsic_size(&self, node: &dyn std::any::Any) -> Option<(f32, f32)> {
        crate::image_leaf::intrinsic_size(key(node.downcast_ref::<WgpuNode>()?))
    }
}
