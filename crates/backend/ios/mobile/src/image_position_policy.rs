//! Pure decisions behind the iOS `image` primitive's `object_fit` and
//! `object_position`, kept un-gated so they run from any host
//! (`cargo test -p backend-ios-mobile`). The UIKit half
//! (`imp::image`) applies them.
//!
//! # Why a content subview
//!
//! `UIImageView.contentMode` either scales (`scaleAspectFit`, …) or aligns
//! (`top`, `topLeft`, …), never both, and a layer's `contentsRect` can only
//! crop (a rect past the unit square smears the edge pixels instead of
//! leaving a gap). So `contain` + `top` has no `contentMode`. A centred
//! image (the default) keeps the `contentMode` path. An off-centre one
//! holds its `UIImage` aside, gives the image view no image, and shows the
//! bitmap in a plain `UIImageView` subview (`scaleToFill`) framed to
//! [`runtime_shared::object_fit_rect`], the rect every backend draws. A
//! subview keeps UIKit's handling of the image's scale and EXIF
//! orientation, which a raw `CGImage` on a layer would lose.

use runtime_shared::{FitRect, ObjectFit, ObjectPosition};

/// `UIViewContentMode` for a centred fit: `scaleToFill` = 0,
/// `scaleAspectFit` = 1, `scaleAspectFill` = 2.
pub(crate) fn content_mode(fit: ObjectFit) -> i64 {
    match fit {
        ObjectFit::Fill => 0,
        ObjectFit::Contain => 1,
        ObjectFit::Cover => 2,
    }
}

/// Whether `position` takes the content-subview path.
pub(crate) fn uses_content_view(position: ObjectPosition) -> bool {
    position != ObjectPosition::Center
}

/// The content subview's frame (points, top-down like UIKit) for an image
/// of `natural` points in a view of `bounds` points.
pub(crate) fn content_frame(
    fit: ObjectFit,
    position: ObjectPosition,
    bounds: (f64, f64),
    natural: (f64, f64),
) -> FitRect {
    runtime_shared::object_fit_rect(
        fit,
        position,
        (bounds.0 as f32, bounds.1 as f32),
        (natural.0 as f32, natural.1 as f32),
    )
}

/// What the image view reports as `intrinsicContentSize`, which the Taffy
/// measure reads. Centred, it is UIKit's own (`uikit`, the image's size);
/// off centre the image view holds no image, so it reports the held
/// image's size (`held`), or no metric (`-1`) with none. Either way an
/// image measures the same with and without a position.
pub(crate) fn intrinsic_size(
    position: ObjectPosition,
    held: Option<(f64, f64)>,
    uikit: (f64, f64),
) -> (f64, f64) {
    if !uses_content_view(position) {
        return uikit;
    }
    held.unwrap_or((-1.0, -1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A centred image keeps the old `contentMode` values.
    #[test]
    fn centred_images_keep_the_content_mode_path() {
        assert!(!uses_content_view(ObjectPosition::Center));
        assert_eq!(content_mode(ObjectFit::Fill), 0);
        assert_eq!(content_mode(ObjectFit::Contain), 1);
        assert_eq!(content_mode(ObjectFit::Cover), 2);
        for p in ObjectPosition::ALL {
            assert_eq!(uses_content_view(p), p != ObjectPosition::Center, "{p:?}");
        }
    }

    /// An image measures the same with and without a position: UIKit's
    /// intrinsic size for a 120×80 pt image is 120×80; held aside off
    /// centre, the held image's size is reported instead.
    #[test]
    fn measured_size_is_the_same_with_and_without_position() {
        let image = (120.0, 80.0);
        let centred = intrinsic_size(ObjectPosition::Center, None, image);
        for p in ObjectPosition::ALL {
            let held = uses_content_view(p).then_some(image);
            // Off centre UIKit sees no image (`-1`), and the held one counts.
            let uikit = if uses_content_view(p) { (-1.0, -1.0) } else { image };
            assert_eq!(intrinsic_size(p, held, uikit), centred, "{p:?}");
        }
        // No image at all: no metric either way.
        assert_eq!(intrinsic_size(ObjectPosition::Top, None, (-1.0, -1.0)), (-1.0, -1.0));
    }

    /// Cover + Top: the subview spans the width and hangs below the
    /// bottom edge, its top at y 0.
    #[test]
    fn cover_top_frame_keeps_the_top_edge() {
        let r = content_frame(ObjectFit::Cover, ObjectPosition::Top, (200.0, 100.0), (50.0, 50.0));
        assert_eq!(r, FitRect { x: 0.0, y: 0.0, width: 200.0, height: 200.0 });
    }

    /// Contain + BottomLeft in a tall box: the subview sits at the bottom.
    #[test]
    fn contain_bottom_left_frame_sits_at_the_bottom() {
        let r = content_frame(ObjectFit::Contain, ObjectPosition::BottomLeft, (100.0, 300.0), (50.0, 50.0));
        assert_eq!(r, FitRect { x: 0.0, y: 200.0, width: 100.0, height: 100.0 });
    }
}
