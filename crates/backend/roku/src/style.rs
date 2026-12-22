//! Lower a framework `StyleRules` into a `WireStyle` the BrightScript
//! client consumes.
//!
//! The mapping is intentionally lossy — Roku's SceneGraph has no
//! direct analogue for shadows, transforms, transitions, or per-side
//! borders. We send what the client can express and drop the rest.

use runtime_shared::{Color, FontWeight, Length, StyleRules, Tokenized};

use crate::command::{
    AlignItems as WireAlignItems, FlexDirection as WireFlexDirection,
    JustifyContent as WireJustifyContent, TextAlign as WireTextAlign, WireColor, WireLength,
    WireStyle,
};

pub fn lower_style(rules: &StyleRules) -> WireStyle {
    WireStyle {
        background: rules.background.as_ref().map(tokenized_color),
        color: rules.color.as_ref().map(tokenized_color),
        font_size: rules.font_size.as_ref().map(|t| length_px(t.value())),
        font_weight: rules.font_weight.map(font_weight_to_numeric),

        width: rules.width.as_ref().map(tokenized_length),
        height: rules.height.as_ref().map(tokenized_length),
        min_width: rules.min_width.as_ref().map(tokenized_length),
        min_height: rules.min_height.as_ref().map(tokenized_length),
        max_width: rules.max_width.as_ref().map(tokenized_length),
        max_height: rules.max_height.as_ref().map(tokenized_length),
        aspect_ratio: rules.aspect_ratio,

        padding_top: rules.padding_top.as_ref().map(|t| length_px(t.value())),
        padding_right: rules.padding_right.as_ref().map(|t| length_px(t.value())),
        padding_bottom: rules.padding_bottom.as_ref().map(|t| length_px(t.value())),
        padding_left: rules.padding_left.as_ref().map(|t| length_px(t.value())),

        margin_top: rules.margin_top.as_ref().map(|t| length_px(t.value())),
        margin_right: rules.margin_right.as_ref().map(|t| length_px(t.value())),
        margin_bottom: rules.margin_bottom.as_ref().map(|t| length_px(t.value())),
        margin_left: rules.margin_left.as_ref().map(|t| length_px(t.value())),

        flex_direction: rules.flex_direction.map(flex_direction),
        justify_content: rules.justify_content.map(justify_content),
        align_items: rules.align_items.map(align_items),
        gap: rules.gap.as_ref().map(|t| length_px(t.value())),

        border_top_left_radius: rules.border_top_left_radius.as_ref().map(|t| length_px(t.value())),
        border_top_right_radius: rules.border_top_right_radius.as_ref().map(|t| length_px(t.value())),
        border_bottom_left_radius: rules.border_bottom_left_radius.as_ref().map(|t| length_px(t.value())),
        border_bottom_right_radius: rules.border_bottom_right_radius.as_ref().map(|t| length_px(t.value())),

        opacity: rules.opacity.as_ref().map(|t| *t.value()),
        text_align: rules.text_align.map(text_align),
    }
}

/// Lower a `Tokenized<Color>` to a `WireColor`. Token references
/// preserve their name + fallback so the BS runtime can re-resolve
/// against the active theme variant; literals pass through.
pub(crate) fn tokenized_color(t: &Tokenized<Color>) -> WireColor {
    match t {
        Tokenized::Literal(c) => WireColor::Literal { value: c.0.clone() },
        Tokenized::Token { name, fallback } => WireColor::Token {
            name: name.to_string(),
            fallback: fallback.0.clone(),
        },
    }
}

/// Lower a `Tokenized<Length>` to a `WireLength`. Same shape as
/// `tokenized_color` — token references carry the name + fallback.
pub(crate) fn tokenized_length(t: &Tokenized<Length>) -> WireLength {
    match t {
        Tokenized::Literal(l) => length(l),
        Tokenized::Token { name, fallback } => WireLength::Token {
            name: name.to_string(),
            fallback: Box::new(length(fallback)),
        },
    }
}

pub(crate) fn length(l: &Length) -> WireLength {
    match l {
        Length::Px(v) => WireLength::Px(*v),
        Length::Percent(v) => WireLength::Percent(*v),
        Length::Auto => WireLength::Auto,
        // The wire has no pill and is resolved before the client knows
        // the box — the case `FULL_RADIUS_FALLBACK_PX` exists for, and
        // the same collapse `length_px` below already makes. Every arm
        // is named (no wildcard) so a new `Length` variant fails to
        // compile here; the test below keeps it loud in one place.
        Length::Full => WireLength::Px(Length::FULL_RADIUS_FALLBACK_PX),
        // The client's own layout has no fit-content; auto hugs there.
        Length::FitContent => WireLength::Auto,
        // Roku takes the natively-handled style path, whose rules reach
        // here unresolved, and has no viewport model of its own: a viewport
        // unit falls back to `auto` like a fit-content.
        Length::Vw(_) | Length::Vh(_) | Length::Vmin(_) | Length::Vmax(_) | Length::Dvh(_) | Length::Svh(_) | Length::Lvh(_) => {
            WireLength::Auto
        }
    }
}

/// For properties Roku only expresses in raw pixels (padding, margin,
/// gap, font-size, border-radius). Percent → 0; Auto → 0. Authors who
/// want percentage padding on Roku will need to use width/height
/// percent on the parent instead.
fn length_px(l: &Length) -> f32 {
    match l {
        Length::Px(v) => *v,
        // Only ever authored on a corner radius, and resolved here before the
        // box is known. See `Length::FULL_RADIUS_FALLBACK_PX`.
        Length::Full => Length::FULL_RADIUS_FALLBACK_PX,
        Length::Percent(_) | Length::Auto | Length::FitContent | Length::Vw(_) | Length::Vh(_) | Length::Vmin(_) | Length::Vmax(_) | Length::Dvh(_) | Length::Svh(_) | Length::Lvh(_) => 0.0,
    }
}

fn flex_direction(d: runtime_shared::FlexDirection) -> WireFlexDirection {
    match d {
        runtime_shared::FlexDirection::Row => WireFlexDirection::Row,
        runtime_shared::FlexDirection::Column => WireFlexDirection::Column,
        runtime_shared::FlexDirection::RowReverse => WireFlexDirection::RowReverse,
        runtime_shared::FlexDirection::ColumnReverse => WireFlexDirection::ColumnReverse,
    }
}

fn justify_content(j: runtime_shared::JustifyContent) -> WireJustifyContent {
    use runtime_shared::JustifyContent::*;
    match j {
        FlexStart => WireJustifyContent::Start,
        Center => WireJustifyContent::Center,
        FlexEnd => WireJustifyContent::End,
        SpaceBetween => WireJustifyContent::SpaceBetween,
        SpaceAround => WireJustifyContent::SpaceAround,
        SpaceEvenly => WireJustifyContent::SpaceEvenly,
    }
}

fn align_items(a: runtime_shared::AlignItems) -> WireAlignItems {
    use runtime_shared::AlignItems::*;
    match a {
        FlexStart => WireAlignItems::Start,
        Center => WireAlignItems::Center,
        FlexEnd => WireAlignItems::End,
        Stretch => WireAlignItems::Stretch,
        Baseline => WireAlignItems::Baseline,
    }
}

fn text_align(t: runtime_shared::TextAlign) -> WireTextAlign {
    use runtime_shared::TextAlign::*;
    match t {
        Left => WireTextAlign::Left,
        Center => WireTextAlign::Center,
        Right => WireTextAlign::Right,
        Justify => WireTextAlign::Justify,
    }
}

/// Numeric weight matches CSS — easiest for the BrightScript client
/// to plug into a font-weight lookup.
fn font_weight_to_numeric(w: FontWeight) -> u32 {
    match w {
        FontWeight::Thin => 100,
        FontWeight::ExtraLight => 200,
        FontWeight::Light => 300,
        FontWeight::Normal => 400,
        FontWeight::Medium => 500,
        FontWeight::SemiBold => 600,
        FontWeight::Bold => 700,
        FontWeight::ExtraBold => 800,
        FontWeight::Black => 900,
    }
}

#[cfg(test)]
mod length_tests {
    use super::*;

    /// Regression: `Length::Full` reached `length_px` but not `length`,
    /// so `backend-roku` did not compile — and shipped that way as
    /// 1.5.2. Every variant reaches the wire; the pill reaches it as
    /// the sentinel the other style-time backends use.
    #[test]
    fn regression_every_length_reaches_the_wire_and_full_is_the_sentinel() {
        // `matches!`: `WireLength` is a serialization type without `PartialEq`.
        assert!(matches!(length(&Length::Px(16.0)), WireLength::Px(v) if v == 16.0));
        assert!(matches!(length(&Length::Percent(50.0)), WireLength::Percent(v) if v == 50.0));
        assert!(matches!(length(&Length::Auto), WireLength::Auto));
        assert!(matches!(
            length(&Length::Full),
            WireLength::Px(v) if v == Length::FULL_RADIUS_FALLBACK_PX
        ));
        assert!(
            (length_px(&Length::Full) - Length::FULL_RADIUS_FALLBACK_PX).abs() < f32::EPSILON,
            "the two converters must agree on the pill"
        );
    }
}
