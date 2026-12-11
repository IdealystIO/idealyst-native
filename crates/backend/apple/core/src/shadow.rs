//! Where a view's box shadow has to be painted, shared by the iOS and macOS
//! backends.
//!
//! ## The conflict this resolves
//!
//! CSS draws `box-shadow` and `overflow: hidden` independently: `overflow`
//! clips an element's *descendants*, and never clips the element's own shadow.
//! CoreAnimation has no single-layer expression of that. `masksToBounds`
//! (AppKit) / `clipsToBounds` (UIKit) clips the layer's whole composite, and an
//! outer drop shadow is by definition painted OUTSIDE the bounds, so turning
//! the clip on erases the shadow. Swapping the bounds mask for a `layer.mask`
//! does not help either — a mask layer "defines the part of the parent layer
//! that is visible, and this also affects any shadow rendered by the layer".
//!
//! So an idea-ui `Card` with a rounded, clipped image header would render a
//! shadow on web and a flat box on both Apple backends, from one author tree —
//! a Rule #7 divergence.
//!
//! ## The fix: paint the shadow on a sibling layer
//!
//! When a style asks for both, the backend synthesizes a second CALayer holding
//! *only* the shadow and inserts it into the **parent's** layer, directly
//! beneath the view's own. Nothing clips it, because it is not a descendant of
//! the masked layer. The view hierarchy is untouched — no extra `NSView` /
//! `UIView` — so child indexing, the Taffy mirror, hit-testing and robot
//! introspection all behave exactly as before.
//!
//! [`shadow_placement`] is the decision, kept here so both backends branch
//! identically and so it is unit-testable on the host (the backends' UIKit /
//! AppKit modules are `cfg`-gated to their target OS, where a `cargo test`
//! never reaches them).

use runtime_shared::StyleRules;

/// Which layer paints a view's `StyleRules.shadow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowPlacement {
    /// No shadow. The caller must still CLEAR any shadow a previous apply left
    /// behind — including tearing down a sibling layer — or a reactively
    /// removed shadow keeps painting.
    None,
    /// Paint on the view's own layer. The cheap, ordinary case: one layer, no
    /// extra lifecycle, and CoreAnimation keeps the shadow glued to the view
    /// through animations and transforms for free.
    OwnLayer,
    /// Paint on a synthesized sibling layer in the parent's layer, because the
    /// view's own layer is bounds-masked and would clip its shadow away.
    Sibling,
}

/// Decide where this style's shadow gets painted.
///
/// `clips_naturally` is whether the view masks its layer with no style at all
/// (`style_reset::natural_clip`): a `UIScrollView`, and so a `scroll_view` or a
/// `flat_list` on iOS, does. A style that says nothing about `overflow` leaves
/// that clip in place, so such a view's shadow needs the sibling too. Painting
/// it on the view's own layer would mean dropping the clip, and then the
/// list's rows draw over the views around it.
///
/// The `Sibling` branch is deliberately narrow — it costs a second layer, and
/// layers are the dominant per-frame cost when compositing a long scrolling
/// page. Only a view that asks for a shadow *and* clips its children pays it.
pub fn shadow_placement(style: &StyleRules, clips_naturally: bool) -> ShadowPlacement {
    if style.shadow.is_none() {
        return ShadowPlacement::None;
    }
    // `Some(false)` (an explicit `overflow: visible`) leaves the layer
    // unmasked, and so does `None` (unset) on a view that doesn't clip on its
    // own: the shadow is safe on the view's own layer.
    if crate::clip::clips_to_bounds(style).unwrap_or(clips_naturally) {
        ShadowPlacement::Sibling
    } else {
        ShadowPlacement::OwnLayer
    }
}

/// How a box-shadow write moves from what is on screen to what the style asks
/// for. The CSS rule, held identically by iOS and macOS: a declared
/// `shadow_transition` animates a *change* on a view that is already on
/// screen; a first paint, and anything without a transition, snaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowTween {
    /// Write the new values; nothing animates.
    Snap,
    /// A shadow is painting and the style keeps one: tween color, blur and
    /// offset from their on-screen values.
    Morph,
    /// No shadow is painting and the style adds one: fade `shadowOpacity` in.
    /// This is how a hover glow grows out of nothing, matching CSS, which
    /// interpolates `box-shadow: none` as a transparent shadow.
    FadeIn,
    /// A shadow is painting and the style drops it: fade `shadowOpacity` out.
    FadeOut,
}

/// Decide the [`ShadowTween`] for one apply.
///
/// `on_screen` is "the layer has a superlayer": styles are applied to freshly
/// created views before insertion, so this is what keeps a mount from fading
/// its shadow in (web paints a mounted element's shadow at once).
/// `painting` is "a box shadow is currently visible on the layer".
pub fn shadow_tween(has_transition: bool, on_screen: bool, painting: bool, wants: bool) -> ShadowTween {
    if !has_transition || !on_screen {
        return ShadowTween::Snap;
    }
    match (painting, wants) {
        (true, true) => ShadowTween::Morph,
        (false, true) => ShadowTween::FadeIn,
        (true, false) => ShadowTween::FadeOut,
        (false, false) => ShadowTween::Snap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::{Color, Overflow, Shadow};

    fn shadow() -> Option<Shadow> {
        Some(Shadow {
            x: 0.0,
            y: 4.0,
            blur: 12.0,
            color: Color::from("rgba(0,0,0,0.25)").into(),
        })
    }

    #[test]
    fn no_shadow_is_none_whatever_overflow_says() {
        assert_eq!(shadow_placement(&StyleRules::default(), false), ShadowPlacement::None);
        assert_eq!(
            shadow_placement(&StyleRules {
                overflow: Some(Overflow::Hidden),
                ..Default::default()
            }, false),
            ShadowPlacement::None,
            "a clipped view with no shadow must not grow a sibling layer",
        );
    }

    /// The ordinary case must stay on one layer. Promoting every shadow to a
    /// sibling would double the layer count of a card-heavy page, and layer
    /// count is what the render server's per-frame cost scales with.
    #[test]
    fn shadow_without_clipping_stays_on_the_views_own_layer() {
        assert_eq!(
            shadow_placement(&StyleRules { shadow: shadow(), ..Default::default() }, false),
            ShadowPlacement::OwnLayer,
        );
        assert_eq!(
            shadow_placement(&StyleRules {
                shadow: shadow(),
                overflow: Some(Overflow::Visible),
                ..Default::default()
            }, false),
            ShadowPlacement::OwnLayer,
            "an explicit `overflow: visible` leaves the layer unmasked, so the \
             shadow survives on it",
        );
    }

    /// Regression: `shadow` + `overflow: hidden` on the SAME view rendered no
    /// shadow at all on iOS and macOS, while web rendered both. The bounds mask
    /// clipped the shadow away and the overflow branch ran last, so it always
    /// won. This is the combination that must route to the sibling layer.
    #[test]
    fn regression_shadow_plus_overflow_hidden_needs_a_sibling_layer() {
        assert_eq!(
            shadow_placement(&StyleRules {
                shadow: shadow(),
                overflow: Some(Overflow::Hidden),
                ..Default::default()
            }, false),
            ShadowPlacement::Sibling,
            "masksToBounds clips an outer drop shadow away, so the shadow has \
             to move off the masked layer entirely",
        );
    }

    /// Regression (#2898): on iOS a `flat_list` or `scroll_view` with a shadow
    /// and no `overflow` went to the own-layer branch, which cleared the
    /// `UIScrollView`'s natural `clipsToBounds` so the shadow could show, and
    /// the list's rows then drew over the views above and below it. A view
    /// that clips on its own keeps clipping, and its shadow moves to the
    /// sibling, as for `overflow: hidden`.
    #[test]
    fn regression_a_naturally_clipping_view_keeps_its_clip_under_a_shadow() {
        let shadowed = StyleRules { shadow: shadow(), ..Default::default() };
        assert_eq!(
            shadow_placement(&shadowed, true),
            ShadowPlacement::Sibling,
            "a scroll viewport clips with no style; its shadow must not cost it \
             the clip",
        );
        assert_eq!(
            shadow_placement(
                &StyleRules { overflow: Some(Overflow::Visible), ..shadowed.clone() },
                true,
            ),
            ShadowPlacement::OwnLayer,
            "an explicit `overflow: visible` still unmasks it",
        );
        assert_eq!(shadow_placement(&StyleRules::default(), true), ShadowPlacement::None);
    }

    /// A rounded card that says nothing about `overflow` is NOT clipped (see
    /// `clip::clips_to_bounds`), so it must not pay for a sibling layer.
    #[test]
    fn border_radius_alone_does_not_force_a_sibling_layer() {
        use runtime_shared::{Length, Tokenized};
        let r = || Some(Tokenized::Literal(Length::Px(12.0)));
        assert_eq!(
            shadow_placement(&StyleRules {
                shadow: shadow(),
                border_top_left_radius: r(),
                border_top_right_radius: r(),
                border_bottom_left_radius: r(),
                border_bottom_right_radius: r(),
                ..Default::default()
            }, false),
            ShadowPlacement::OwnLayer,
        );
    }

    /// A hover glow: no shadow at rest, one on hover, `shadow_transition`
    /// declared. Entering hover must fade in and leaving must fade out — the
    /// CSS `box-shadow: none` ↔ shadow interpolation — on a view on screen.
    #[test]
    fn hover_glow_fades_in_and_out_on_screen() {
        assert_eq!(shadow_tween(true, true, false, true), ShadowTween::FadeIn);
        assert_eq!(shadow_tween(true, true, true, false), ShadowTween::FadeOut);
        assert_eq!(shadow_tween(true, true, true, true), ShadowTween::Morph);
    }

    /// Styles land on a new view before it is inserted. Animating then would
    /// fade every shadowed card in on mount, which web never does.
    #[test]
    fn first_paint_and_undeclared_changes_snap() {
        for (painting, wants) in [(false, true), (true, false), (true, true)] {
            assert_eq!(shadow_tween(true, false, painting, wants), ShadowTween::Snap);
            assert_eq!(shadow_tween(false, true, painting, wants), ShadowTween::Snap);
        }
        assert_eq!(shadow_tween(true, true, false, false), ShadowTween::Snap);
    }
}
