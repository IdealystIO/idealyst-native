//! `IntrospectionOps::content_clip` on Android, as a decision over what the
//! JNI read collects: whether the view can scroll now
//! (`canScrollVertically` / `canScrollHorizontally`, either direction) and
//! `View.getClipToOutline()`.
//!
//! A view that can scroll cuts its children at its viewport, but scrolling
//! brings them in ([`ContentClip::Scroll`]). Any other view clips its
//! content only when it clips to its outline, which is how this backend
//! spells `overflow: hidden` (`crate::overflow_clip_policy`); its parent's
//! `clipChildren` is off on every container the backend builds. A scroller
//! whose content fits is the same: nothing outside it can be scrolled to.

use runtime_vocabulary::caps::ContentClip;

/// `can_scroll`: the view can scroll on some axis in some direction.
/// `clips_to_outline`: `getClipToOutline()`.
pub(crate) fn content_clip(can_scroll: bool, clips_to_outline: bool) -> ContentClip {
    if can_scroll {
        ContentClip::Scroll
    } else if clips_to_outline {
        ContentClip::Hidden
    } else {
        ContentClip::Visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroller_with_somewhere_to_scroll_scrolls() {
        assert_eq!(content_clip(true, true), ContentClip::Scroll);
    }

    /// #2842: a container no longer clips by default; only one that clips
    /// to its outline (`overflow: hidden`) reports `Hidden`.
    #[test]
    fn a_view_clips_only_when_it_clips_to_its_outline() {
        assert_eq!(content_clip(false, true), ContentClip::Hidden);
        assert_eq!(content_clip(false, false), ContentClip::Visible);
    }
}
