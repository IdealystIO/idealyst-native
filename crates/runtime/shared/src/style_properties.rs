//! Every [`StyleRules`] property with the kind of value it takes, read
//! off the field's own type: what a design model checks a token restyle
//! against (a `Color` token fits a `Color` property, a `Length` token a
//! `Length` one) and what the catalog lists as `"style_properties"`.
//!
//! The names are listed once below; the compiler rejects a name that
//! isn't a field, and `every_style_rules_field_is_listed` fails when a
//! field is added without one. The kinds are never written by hand.

use std::any::TypeId;

use crate::style::{Color, Length, StyleRules, Tokenized};

/// The kind of value a property field of type `Option<T>` takes:
/// `Color`, `Length` and `Number` for the token-typed fields (a theme
/// token of that type fits), `Number` / `Bool` for a plain value, and
/// otherwise the value type's name without its paths (`FlexDirection`,
/// `Vec<TrackSize>`).
fn kind_of<T: 'static>(_field: fn(&StyleRules) -> &Option<T>) -> String {
    let id = TypeId::of::<T>();
    if id == TypeId::of::<Tokenized<Color>>() {
        "Color".into()
    } else if id == TypeId::of::<Tokenized<Length>>() {
        "Length".into()
    } else if [TypeId::of::<Tokenized<f32>>(), TypeId::of::<f32>(), TypeId::of::<i32>(), TypeId::of::<u32>()]
        .contains(&id)
    {
        "Number".into()
    } else if id == TypeId::of::<bool>() {
        "Bool".into()
    } else {
        without_paths(std::any::type_name::<T>())
    }
}

/// `alloc::vec::Vec<runtime_shared::grid::TrackSize>` → `Vec<TrackSize>`.
fn without_paths(name: &str) -> String {
    let mut out = String::new();
    let mut segment = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            segment.push(c);
        } else {
            out.push_str(segment.rsplit("::").next().unwrap_or(""));
            segment.clear();
            out.push(c);
        }
    }
    out.push_str(segment.rsplit("::").next().unwrap_or(""));
    out
}

macro_rules! style_properties {
    ($($field:ident),* $(,)?) => {
        /// Every `StyleRules` property, in declaration order, with the kind
        /// of value it takes (see the module docs).
        pub fn style_property_kinds() -> Vec<(&'static str, String)> {
            vec![$((stringify!($field), kind_of(|r: &StyleRules| &r.$field))),*]
        }
    };
}

// The catalog's `"style_properties"`: registered as one set, since the
// kinds are computed at run time.
#[cfg(feature = "catalog")]
mcp_catalog::inventory::submit! {
    mcp_catalog::StylePropertySetEntry { properties: style_property_kinds }
}

style_properties! {
    background,
    color,
    caret_color,
    font_size,
    display,
    grid_template_columns,
    grid_row,
    grid_column,
    flex_direction,
    flex_wrap,
    justify_content,
    align_items,
    align_content,
    gap,
    row_gap,
    column_gap,
    flex_grow,
    flex_shrink,
    flex_basis,
    align_self,
    width,
    height,
    min_width,
    min_height,
    max_width,
    max_height,
    aspect_ratio,
    padding_top,
    padding_right,
    padding_bottom,
    padding_left,
    margin_top,
    margin_right,
    margin_bottom,
    margin_left,
    border_top_left_radius,
    border_top_right_radius,
    border_bottom_left_radius,
    border_bottom_right_radius,
    border_top_width,
    border_right_width,
    border_bottom_width,
    border_left_width,
    border_top_color,
    border_right_color,
    border_bottom_color,
    border_left_color,
    border_style,
    position,
    top,
    right,
    bottom,
    left,
    z_index,
    font_family,
    font_weight,
    font_style,
    line_height,
    letter_spacing,
    font_scale,
    text_align,
    underline,
    strikethrough,
    text_transform,
    max_lines,
    opacity,
    overflow,
    overscroll_behavior,
    scrollbar,
    object_fit,
    object_position,
    shadow,
    text_shadow,
    background_gradient,
    transform,
    transform_origin,
    cursor,
    user_select,
    pointer_events,
    hit_slop_top,
    hit_slop_right,
    hit_slop_bottom,
    hit_slop_left,
    min_hit_size,
    background_transition,
    color_transition,
    caret_color_transition,
    opacity_transition,
    transform_transition,
    width_transition,
    height_transition,
    max_width_transition,
    max_height_transition,
    min_width_transition,
    min_height_transition,
    top_transition,
    right_transition,
    bottom_transition,
    left_transition,
    padding_top_transition,
    padding_right_transition,
    padding_bottom_transition,
    padding_left_transition,
    margin_top_transition,
    margin_right_transition,
    margin_bottom_transition,
    margin_left_transition,
    border_top_left_radius_transition,
    border_top_right_radius_transition,
    border_bottom_left_radius_transition,
    border_bottom_right_radius_transition,
    border_top_width_transition,
    border_right_width_transition,
    border_bottom_width_transition,
    border_left_width_transition,
    border_top_color_transition,
    border_right_color_transition,
    border_bottom_color_transition,
    border_left_color_transition,
    shadow_transition,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new `StyleRules` field must be listed, or the catalog would not
    /// offer it to a restyle. The field names come from the derived
    /// `Debug`, which prints every field.
    #[test]
    fn every_style_rules_field_is_listed() {
        let debug = format!("{:?}", StyleRules::default());
        let fields: Vec<&str> = debug
            .trim_start_matches("StyleRules {")
            .split(", ")
            .filter_map(|part| part.trim().split(':').next())
            .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .collect();
        let listed: Vec<&str> = style_property_kinds().into_iter().map(|(name, _)| name).collect();
        assert_eq!(listed, fields);
    }

    #[test]
    fn kinds_come_from_the_field_types() {
        let kinds = style_property_kinds();
        let kind = |name: &str| kinds.iter().find(|(n, _)| *n == name).map(|(_, k)| k.as_str()).unwrap();
        assert_eq!(kind("background"), "Color");
        assert_eq!(kind("border_top_color"), "Color");
        assert_eq!(kind("padding_top"), "Length");
        assert_eq!(kind("border_top_left_radius"), "Length");
        assert_eq!(kind("opacity"), "Number");
        assert_eq!(kind("z_index"), "Number");
        assert_eq!(kind("underline"), "Bool");
        assert_eq!(kind("flex_direction"), "FlexDirection");
        assert_eq!(kind("grid_template_columns"), "Vec<TrackSize>");
    }
}
