//! How `overflow` maps onto Android's clipping, kept un-gated so the
//! regression coverage runs from any host. The JNI half is
//! `imp::style::apply_overflow`; the Kotlin half is `RustViewStyle`.
//!
//! # The contract (iOS and web)
//!
//! A view's content and descendants draw past its edges unless THAT view
//! states `overflow: hidden`. A scroller cuts its content at its viewport.
//! `border_radius` alone clips nothing (it rounds the view's own background);
//! with `overflow: hidden` the clip follows the rounded corners.
//!
//! # How Android gets there
//!
//! Android's stock knob, `ViewGroup.clipChildren`, is set on a PARENT and
//! clips each CHILD to that child's own bounds, and it defaults to on. Left
//! alone, an overhang survives only if every ancestor turns it off, which
//! no author tree says. So:
//!
//! - every container the backend builds for author content turns
//!   `clipChildren` and `clipToPadding` off (`RustViewStyle.unclipped`), and
//! - a view that clips does it to itself with `clipToOutline`
//!   (`RustViewStyle.contentClip`), whose outline is the background's
//!   (rounded) shape or else the view's bounds.
//!
//! Views that cut their content without any author style: the scrollers
//! (`ScrollView`, `HorizontalScrollView`, the two-axis scroller, a
//! `RecyclerView`, the virtual grid) clip to their viewport, an `ImageView`
//! crops its picture to its box (`setCropToPadding`), and a `TextView` clips
//! its own text. The navigator containers clip their screens' transitions.

use runtime_shared::Overflow;

/// What [`content_clip`] asks `RustViewStyle.contentClip` to do. The
/// discriminants are its `CLIP_*` modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum ContentClip {
    /// `overflow: visible`: draw past the edges.
    Off = 0,
    /// `overflow: hidden`: cut to the outline.
    On = 1,
    /// No `overflow` stated: what the view does unstyled, a scroller clips
    /// and anything else does not.
    Default = 2,
}

/// The clip a style asks for. `overridden` says a previous style stated an
/// `overflow`; with none stated now the view goes back to its default, and
/// a view that never had one is left alone (`None`), which costs no JNI.
pub(crate) fn content_clip(overflow: Option<Overflow>, overridden: bool) -> Option<ContentClip> {
    match overflow {
        Some(Overflow::Visible) => Some(ContentClip::Off),
        Some(Overflow::Hidden) => Some(ContentClip::On),
        None => overridden.then_some(ContentClip::Default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW_STYLE_KT: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustViewStyle.kt");
    const FACTORY_KT: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustViewFactory.kt");

    /// Collapse whitespace so a check survives reformatting.
    fn flat(src: &str) -> String {
        src.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// #2842: an Android parent clipped each child to the child's own
    /// bounds unless the author declared `overflow: visible` on every
    /// wrapper above it, so a word wider than its label, a badge or a
    /// shadow was cut at the edge where iOS and web draw it. A `view` is
    /// now built unclipped.
    #[test]
    fn regression_2842_a_view_lets_its_children_overhang() {
        let factory = flat(FACTORY_KT);
        assert!(
            factory.contains("val v = FrameLayout(context) RustViewStyle.unclipped(v)"),
            "RustViewFactory.view must build an unclipped container"
        );
        let style = flat(VIEW_STYLE_KT);
        assert!(style.contains("group.clipChildren = false group.clipToPadding = false"));
    }

    /// With no ancestor clipping, `overflow: hidden` has to clip on the
    /// view itself, to its outline.
    #[test]
    fn regression_2842_overflow_hidden_clips_the_view_itself() {
        assert_eq!(content_clip(Some(Overflow::Hidden), false), Some(ContentClip::On));
        let style = flat(VIEW_STYLE_KT);
        assert!(style.contains("view.clipToOutline = clip"));
        // A background with no outline of its own (a ripple) must still clip.
        assert!(style.contains("if (outline.isEmpty) { outline.setRect(0, 0, view.width, view.height)"));
    }

    /// A radius rounds the background and clips nothing; the clip is
    /// `overflow`'s alone. The style pass forced `clipToOutline` on from
    /// its radius branch, so a rounded card cut its overhanging children
    /// where iOS (`apple_core::clip`) and web draw them.
    #[test]
    fn regression_2842_border_radius_alone_does_not_clip() {
        let style = include_str!("imp/style.rs");
        assert!(
            !style.contains("\"setClipToOutline\""),
            "the style pass must clip only through RustViewStyle.contentClip"
        );
    }

    #[test]
    fn overflow_visible_turns_the_clip_off() {
        assert_eq!(content_clip(Some(Overflow::Visible), false), Some(ContentClip::Off));
        assert_eq!(content_clip(Some(Overflow::Visible), true), Some(ContentClip::Off));
    }

    /// An unstyled view keeps what it was built with: no JNI.
    #[test]
    fn an_unstated_overflow_leaves_the_view_alone() {
        assert_eq!(content_clip(None, false), None);
    }

    /// A reactive style that drops `overflow: hidden` must not leave the
    /// view clipped, and one that drops it from a scroller must leave the
    /// scroller clipping its viewport.
    #[test]
    fn dropping_a_stated_overflow_restores_the_views_default() {
        assert_eq!(content_clip(None, true), Some(ContentClip::Default));
        let style = flat(VIEW_STYLE_KT);
        for scroller in ["ScrollView", "HorizontalScrollView", "RecyclerView", "RustTwoAxisScrollView", "RustVirtualGrid"] {
            assert!(style.contains(&format!("view is {scroller}")), "{scroller} clips by default");
        }
    }

    /// The Rust enum and the Kotlin modes are one numbering.
    #[test]
    fn content_clip_modes_match_the_kotlin_constants() {
        let style = flat(VIEW_STYLE_KT);
        assert!(style.contains(&format!("const val CLIP_OFF = {}", ContentClip::Off as i32)));
        assert!(style.contains(&format!("const val CLIP_ON = {}", ContentClip::On as i32)));
        assert!(style.contains(&format!("const val CLIP_DEFAULT = {}", ContentClip::Default as i32)));
    }
}
