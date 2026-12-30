//! Wire → in-memory conversions used by [`crate::WireBackend`] when
//! replaying commands. Mirrors are intentionally lossy for the
//! prototype: `Tokenized<T>` becomes a plain literal (the dev side
//! resolves tokens before serialization), unsupported wire variants
//! are mapped to sensible defaults.

use std::rc::Rc;

use runtime_shared::accessibility::{
    AccessibilityProps, AccessibilityTraits, LiveRegionPriority, Role,
};
use runtime_shared::primitives;
use runtime_shared::style::{
    AlignContent, AlignSelf, DisplayKind, FlexWrap, GridPlacement, OverscrollBehavior,
    PointerEvents, ScrollbarVisibility, TextTransform, TrackSize, Transition, UserSelect,
};
use runtime_shared::{
    AlignItems, AssetId as CoreAssetId, AssetSource, AssetTag, Color, Easing, FlexDirection,
    FontFamily, FontStyle, FontWeight, Gradient, GradientKind, GradientStop, JustifyContent,
    Length, ObjectFit, Overflow, Position, RadialExtent, StateBits, StyleRules, SystemFallback,
    TextAlign, Tokenized, Transform, TypefaceFace, TypefaceId as CoreTypefaceId,
};
use wire::{
    AssetId as WireAssetId, HandlerId, TypefaceId as WireTypefaceId, WireAccessibilityProps,
    WireAlignItems, WireAssetSource, WireAssetTag, WireColor, WireEasing, WireFillRule,
    WireFlexDirection, WireFontFamily, WireFontStyle, WireFontWeight, WireGradient,
    WireGradientKind, WireGradientStop, WireIconData, WireJustifyContent, WireLength,
    WireLiveRegionPriority, WireObjectFit, WireOverflow, WirePosition, WirePresenceState,
    WireRadialExtent, WireRole, WireScreenOptions, WireStateBit, WireStyleRules, WireSystemFallback,
    WireTextAlign, WireTransform, WireTypefaceFace,
};

pub fn wire_color_to_color(c: WireColor) -> Color {
    Color(c.0)
}

pub fn wire_length(l: WireLength) -> Length {
    match l {
        WireLength::Px(v) => Length::Px(v),
        WireLength::Pct(v) => Length::Percent(v),
        WireLength::Auto => Length::Auto,
        WireLength::Full => Length::Full,
        WireLength::FitContent => Length::FitContent,
        WireLength::Vw(v) => Length::Vw(v),
        WireLength::Vh(v) => Length::Vh(v),
        WireLength::Vmin(v) => Length::Vmin(v),
        WireLength::Vmax(v) => Length::Vmax(v),
        WireLength::Dvh(v) => Length::Dvh(v),
        WireLength::Svh(v) => Length::Svh(v),
        WireLength::Lvh(v) => Length::Lvh(v),
    }
}

pub fn wire_flex_direction(d: WireFlexDirection) -> FlexDirection {
    match d {
        WireFlexDirection::Row => FlexDirection::Row,
        WireFlexDirection::Column => FlexDirection::Column,
        WireFlexDirection::RowReverse => FlexDirection::RowReverse,
        WireFlexDirection::ColumnReverse => FlexDirection::ColumnReverse,
    }
}

pub fn wire_justify_content(j: WireJustifyContent) -> JustifyContent {
    match j {
        WireJustifyContent::FlexStart => JustifyContent::FlexStart,
        WireJustifyContent::FlexEnd => JustifyContent::FlexEnd,
        WireJustifyContent::Center => JustifyContent::Center,
        WireJustifyContent::SpaceBetween => JustifyContent::SpaceBetween,
        WireJustifyContent::SpaceAround => JustifyContent::SpaceAround,
        WireJustifyContent::SpaceEvenly => JustifyContent::SpaceEvenly,
    }
}

pub fn wire_align_items(a: WireAlignItems) -> AlignItems {
    match a {
        WireAlignItems::FlexStart => AlignItems::FlexStart,
        WireAlignItems::FlexEnd => AlignItems::FlexEnd,
        WireAlignItems::Center => AlignItems::Center,
        WireAlignItems::Stretch => AlignItems::Stretch,
        WireAlignItems::Baseline => AlignItems::Baseline,
    }
}

pub fn wire_font_weight(w: WireFontWeight) -> FontWeight {
    match w {
        WireFontWeight::Thin => FontWeight::Thin,
        WireFontWeight::ExtraLight => FontWeight::ExtraLight,
        WireFontWeight::Light => FontWeight::Light,
        WireFontWeight::Regular => FontWeight::Normal,
        WireFontWeight::Medium => FontWeight::Medium,
        WireFontWeight::SemiBold => FontWeight::SemiBold,
        WireFontWeight::Bold => FontWeight::Bold,
        WireFontWeight::ExtraBold => FontWeight::ExtraBold,
        WireFontWeight::Black => FontWeight::Black,
    }
}

pub fn wire_text_align(t: WireTextAlign) -> TextAlign {
    match t {
        WireTextAlign::Left | WireTextAlign::Start => TextAlign::Left,
        WireTextAlign::Right | WireTextAlign::End => TextAlign::Right,
        WireTextAlign::Center => TextAlign::Center,
        WireTextAlign::Justify => TextAlign::Justify,
    }
}

/// Wire-to-framework reverse of `dev_server::convert_out::keyboard_kind_to_wire`.
pub fn wire_keyboard_kind(
    k: wire::WireKeyboardKind,
) -> runtime_shared::primitives::text_input::KeyboardKind {
    use runtime_shared::primitives::text_input::KeyboardKind as K;
    match k {
        wire::WireKeyboardKind::Default => K::Default,
        wire::WireKeyboardKind::Email => K::Email,
        wire::WireKeyboardKind::Phone => K::Phone,
        wire::WireKeyboardKind::Number => K::Number,
        wire::WireKeyboardKind::Decimal => K::Decimal,
        wire::WireKeyboardKind::SignedDecimal => K::SignedDecimal,
        wire::WireKeyboardKind::Url => K::Url,
    }
}

/// Wire-to-framework reverse of `dev_server::convert_out::content_sensitivity_to_wire`.
pub fn wire_content_sensitivity(
    s: wire::WireContentSensitivity,
) -> runtime_shared::primitives::text_input::ContentSensitivity {
    use runtime_shared::primitives::text_input::ContentSensitivity as S;
    match s {
        wire::WireContentSensitivity::Auto => S::Auto,
        wire::WireContentSensitivity::Sensitive => S::Sensitive,
        wire::WireContentSensitivity::NotSensitive => S::NotSensitive,
    }
}

/// Wire-to-framework reverse of `dev_server::convert_out::return_key_to_wire`.
pub fn wire_return_key(k: wire::WireReturnKey) -> runtime_shared::primitives::text_input::ReturnKey {
    use runtime_shared::primitives::text_input::ReturnKey as K;
    match k {
        wire::WireReturnKey::Default => K::Default,
        wire::WireReturnKey::Next => K::Next,
        wire::WireReturnKey::Go => K::Go,
        wire::WireReturnKey::Done => K::Done,
        wire::WireReturnKey::Send => K::Send,
        wire::WireReturnKey::Search => K::Search,
    }
}

pub fn wire_easing(e: WireEasing) -> Easing {
    match e {
        WireEasing::Linear => Easing::Linear,
        WireEasing::Ease => Easing::Ease,
        WireEasing::EaseIn => Easing::EaseIn,
        WireEasing::EaseOut => Easing::EaseOut,
        WireEasing::EaseInOut => Easing::EaseInOut,
        WireEasing::Cubic(a, b, c, d) => Easing::CubicBezier(a, b, c, d),
    }
}

/// Wire-to-framework reverse of `dev_server::convert_out::anim_prop_to_wire`.
/// Returns `None` for the forward-compat `Unknown` variant — caller
/// drops the animation tick rather than aborting the batch (the next
/// tick supersedes anyway).
pub fn wire_anim_prop(w: wire::WireAnimProp) -> Option<runtime_shared::animation::AnimProp> {
    use runtime_shared::animation::AnimProp;
    Some(match w {
        wire::WireAnimProp::Opacity => AnimProp::Opacity,
        wire::WireAnimProp::TranslateX => AnimProp::TranslateX,
        wire::WireAnimProp::TranslateY => AnimProp::TranslateY,
        wire::WireAnimProp::Scale => AnimProp::Scale,
        wire::WireAnimProp::ScaleX => AnimProp::ScaleX,
        wire::WireAnimProp::ScaleY => AnimProp::ScaleY,
        wire::WireAnimProp::RotateZ => AnimProp::RotateZ,
        wire::WireAnimProp::ZIndex => AnimProp::ZIndex,
        wire::WireAnimProp::MaxHeight => AnimProp::MaxHeight,
        wire::WireAnimProp::BackgroundColor => AnimProp::BackgroundColor,
        wire::WireAnimProp::ForegroundColor => AnimProp::ForegroundColor,
        wire::WireAnimProp::GradientStopColor(idx) => AnimProp::GradientStopColor(idx),
        wire::WireAnimProp::Unknown => return None,
    })
}

pub fn wire_state_bit(b: WireStateBit) -> StateBits {
    match b {
        WireStateBit::Hovered => StateBits::HOVERED,
        WireStateBit::Pressed => StateBits::PRESSED,
        WireStateBit::Focused => StateBits::FOCUSED,
        WireStateBit::Disabled => StateBits::DISABLED,
    }
}

/// Wire-to-framework reverse of `dev_server::convert_out::breakpoint_to_wire`.
pub fn wire_breakpoint(b: wire::WireBreakpoint) -> runtime_shared::Breakpoint {
    use runtime_shared::Breakpoint as B;
    match b {
        wire::WireBreakpoint::Xs => B::Xs,
        wire::WireBreakpoint::Sm => B::Sm,
        wire::WireBreakpoint::Md => B::Md,
        wire::WireBreakpoint::Lg => B::Lg,
        wire::WireBreakpoint::Xl => B::Xl,
    }
}

pub fn axis_name_to_wire_state(axis: &'static str) -> Option<WireStateBit> {
    match axis {
        "__state_hovered" => Some(WireStateBit::Hovered),
        "__state_pressed" => Some(WireStateBit::Pressed),
        "__state_focused" => Some(WireStateBit::Focused),
        "__state_disabled" => Some(WireStateBit::Disabled),
        _ => None,
    }
}

pub fn wire_presence_state(s: WirePresenceState) -> primitives::presence::PresenceState {
    let mut state = primitives::presence::PresenceState::rest();
    if let Some(v) = s.opacity {
        state.opacity = Some(v);
    }
    if let Some(v) = s.tx {
        state.translate_x = Some(v);
    }
    if let Some(v) = s.ty {
        state.translate_y = Some(v);
    }
    if let Some(v) = s.scale {
        state.scale = Some(v);
    }
    state
}

pub fn wire_activity_size(
    s: wire::WireActivityIndicatorSize,
) -> primitives::activity_indicator::ActivityIndicatorSize {
    match s {
        wire::WireActivityIndicatorSize::Small => {
            primitives::activity_indicator::ActivityIndicatorSize::Small
        }
        wire::WireActivityIndicatorSize::Large => {
            primitives::activity_indicator::ActivityIndicatorSize::Large
        }
    }
}

/// Convert a wire icon to the framework's static-borrow form.
///
/// Framework `IconData` requires `&'static [&'static str]` for its
/// path list because in normal usage icons are `const`-built and live
/// in `.rodata`. The wire ships dynamic strings, so we lean on a
/// thread-local arena to give each replayed icon a stable 'static
/// lifetime. Memory leaks accumulate across reloads but this is dev
/// mode — same lifetime as the dev session.
pub fn wire_icon_to_static(w: WireIconData) -> primitives::icon::IconData {
    let paths_static: &'static [&'static str] = leak_paths(w.paths);
    primitives::icon::IconData {
        view_box: w.view_box,
        paths: paths_static,
        fill_rule: match w.fill_rule {
            WireFillRule::NonZero => primitives::icon::FillRule::NonZero,
            WireFillRule::EvenOdd => primitives::icon::FillRule::EvenOdd,
        },
        filled: w.filled,
    }
}

fn leak_paths(paths: Vec<String>) -> &'static [&'static str] {
    // Leak each String to get a 'static &str, then leak the Vec to
    // get a 'static slice. This is dev-mode only; the leak is
    // proportional to "icons-seen-this-dev-session" which is bounded
    // by the application's vocabulary.
    let static_paths: Vec<&'static str> =
        paths.into_iter().map(|s| Box::leak(s.into_boxed_str()) as &'static str).collect();
    Box::leak(static_paths.into_boxed_slice())
}

/// Wire → screen-options stub. Returns an opaque `Box<dyn Any>`: the
/// runtime has no typed screen-options value for the replayer to
/// rebuild, so the wire options are ignored on the client.
pub fn wire_screen_options(
    _w: &WireScreenOptions,
    _handler_factory: impl FnMut(HandlerId) -> Rc<dyn Fn()>,
) -> Box<dyn std::any::Any> {
    Box::new(())
}

/// Materialize a wire style into a concrete `StyleRules`. Tokenized
/// values are emitted as `Tokenized::Literal` since the dev side
/// already resolved tokens against the active theme.
///
/// **Exhaustive by construction**, mirroring
/// `dev_server::convert_out::style_rules_to_wire`: `WireStyleRules` is
/// destructured with no `..` and `StyleRules` is built as a literal with
/// no `..Default::default()`. A field added to either struct is a compile
/// error here until it is mapped, so no property can cross the wire and
/// then be dropped on the floor (or never cross at all) without someone
/// deciding so in code.
pub fn wire_style_to_rules(w: WireStyleRules) -> StyleRules {
    let WireStyleRules {
        background,
        color,
        font_size,
        flex_direction,
        justify_content,
        align_items,
        gap,
        flex_grow,
        flex_shrink,
        flex_basis,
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
        opacity,
        font_weight,
        font_family,
        text_align,
        position,
        top,
        right,
        bottom,
        left,
        overflow,
        transform,
        background_gradient,
        object_fit,
        object_position,
        border_top_width,
        border_right_width,
        border_bottom_width,
        border_left_width,
        border_top_color,
        border_right_color,
        border_bottom_color,
        border_left_color,
        shadow,
        text_shadow,
        cursor,
        line_height,
        letter_spacing,
        border_style,
        max_lines,
        z_index,
        caret_color,
        display,
        grid_template_columns,
        grid_row,
        grid_column,
        flex_wrap,
        align_content,
        row_gap,
        column_gap,
        align_self,
        font_style,
        underline,
        strikethrough,
        text_transform,
        overscroll_behavior,
        scrollbar,
        transform_origin,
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
    } = w;
    let len = |l: Option<WireLength>| l.map(|l| Tokenized::Literal(wire_length(l)));
    let col = |c: Option<WireColor>| c.map(|c| Tokenized::Literal(wire_color_to_color(c)));
    let num = |n: Option<f32>| n.map(Tokenized::Literal);
    let tr = |t: Option<wire::WireTransition>| t.map(wire_transition);

    StyleRules {
        background: col(background),
        color: col(color),
        caret_color: col(caret_color),
        font_size: len(font_size),

        display: display.map(wire_display),
        grid_template_columns: grid_template_columns
            .map(|t| t.into_iter().map(wire_track_size).collect()),
        grid_row: grid_row.map(wire_grid_placement),
        grid_column: grid_column.map(wire_grid_placement),

        flex_direction: flex_direction.map(wire_flex_direction),
        flex_wrap: flex_wrap.map(wire_flex_wrap),
        justify_content: justify_content.map(wire_justify_content),
        align_items: align_items.map(wire_align_items),
        align_content: align_content.map(wire_align_content),
        gap: len(gap),
        row_gap: len(row_gap),
        column_gap: len(column_gap),

        flex_grow: num(flex_grow),
        flex_shrink: num(flex_shrink),
        flex_basis: len(flex_basis),
        align_self: align_self.map(wire_align_self),

        width: len(width),
        height: len(height),
        min_width: len(min_width),
        min_height: len(min_height),
        max_width: len(max_width),
        max_height: len(max_height),
        aspect_ratio,

        padding_top: len(padding_top),
        padding_right: len(padding_right),
        padding_bottom: len(padding_bottom),
        padding_left: len(padding_left),

        margin_top: len(margin_top),
        margin_right: len(margin_right),
        margin_bottom: len(margin_bottom),
        margin_left: len(margin_left),

        border_top_left_radius: len(border_top_left_radius),
        border_top_right_radius: len(border_top_right_radius),
        border_bottom_left_radius: len(border_bottom_left_radius),
        border_bottom_right_radius: len(border_bottom_right_radius),

        border_top_width: num(border_top_width),
        border_right_width: num(border_right_width),
        border_bottom_width: num(border_bottom_width),
        border_left_width: num(border_left_width),
        border_top_color: col(border_top_color),
        border_right_color: col(border_right_color),
        border_bottom_color: col(border_bottom_color),
        border_left_color: col(border_left_color),
        border_style: border_style.map(wire_border_style),

        position: position.map(wire_position),
        top: len(top),
        right: len(right),
        bottom: len(bottom),
        left: len(left),
        z_index,

        font_family: font_family.map(wire_font_family),
        font_weight: font_weight.map(wire_font_weight),
        font_style: font_style.map(wire_font_style),
        line_height: num(line_height),
        letter_spacing: num(letter_spacing),
        // The sidecar sends text already scaled for the OS text size, so
        // the client never re-applies a per-text cap.
        font_scale: None,
        text_align: text_align.map(wire_text_align),
        underline,
        strikethrough,
        text_transform: text_transform.map(wire_text_transform),
        max_lines,

        opacity: num(opacity),
        overflow: overflow.map(wire_overflow),
        overscroll_behavior: overscroll_behavior.map(wire_overscroll_behavior),
        scrollbar: scrollbar.map(wire_scrollbar),
        object_fit: object_fit.map(wire_object_fit),
        object_position: object_position.map(wire_object_position),
        shadow: shadow.map(wire_shadow),
        text_shadow: text_shadow.map(wire_shadow),
        background_gradient: background_gradient.map(wire_gradient),
        transform: transform.map(|t| t.into_iter().map(wire_transform).collect()),
        transform_origin: transform_origin.map(|(x, y)| (wire_length(x), wire_length(y))),

        cursor: cursor.map(wire_cursor),
        user_select: user_select.map(wire_user_select),
        pointer_events: pointer_events.map(wire_pointer_events),
        hit_slop_top: len(hit_slop_top),
        hit_slop_right: len(hit_slop_right),
        hit_slop_bottom: len(hit_slop_bottom),
        hit_slop_left: len(hit_slop_left),
        min_hit_size: len(min_hit_size),

        background_transition: tr(background_transition),
        color_transition: tr(color_transition),
        caret_color_transition: tr(caret_color_transition),
        opacity_transition: tr(opacity_transition),
        transform_transition: tr(transform_transition),
        width_transition: tr(width_transition),
        height_transition: tr(height_transition),
        max_width_transition: tr(max_width_transition),
        max_height_transition: tr(max_height_transition),
        min_width_transition: tr(min_width_transition),
        min_height_transition: tr(min_height_transition),
        top_transition: tr(top_transition),
        right_transition: tr(right_transition),
        bottom_transition: tr(bottom_transition),
        left_transition: tr(left_transition),
        padding_top_transition: tr(padding_top_transition),
        padding_right_transition: tr(padding_right_transition),
        padding_bottom_transition: tr(padding_bottom_transition),
        padding_left_transition: tr(padding_left_transition),
        margin_top_transition: tr(margin_top_transition),
        margin_right_transition: tr(margin_right_transition),
        margin_bottom_transition: tr(margin_bottom_transition),
        margin_left_transition: tr(margin_left_transition),
        border_top_left_radius_transition: tr(border_top_left_radius_transition),
        border_top_right_radius_transition: tr(border_top_right_radius_transition),
        border_bottom_left_radius_transition: tr(border_bottom_left_radius_transition),
        border_bottom_right_radius_transition: tr(border_bottom_right_radius_transition),
        border_top_width_transition: tr(border_top_width_transition),
        border_right_width_transition: tr(border_right_width_transition),
        border_bottom_width_transition: tr(border_bottom_width_transition),
        border_left_width_transition: tr(border_left_width_transition),
        border_top_color_transition: tr(border_top_color_transition),
        border_right_color_transition: tr(border_right_color_transition),
        border_bottom_color_transition: tr(border_bottom_color_transition),
        border_left_color_transition: tr(border_left_color_transition),
        shadow_transition: tr(shadow_transition),
    }
}

pub fn wire_transition(t: wire::WireTransition) -> Transition {
    Transition { duration_ms: t.duration_ms, easing: wire_easing(t.easing) }
}

pub fn wire_display(d: wire::WireDisplay) -> DisplayKind {
    match d {
        wire::WireDisplay::Flex => DisplayKind::Flex,
        wire::WireDisplay::Grid => DisplayKind::Grid,
        wire::WireDisplay::None => DisplayKind::None,
    }
}

pub fn wire_track_size(t: wire::WireTrackSize) -> TrackSize {
    use wire::WireTrackSize as W;
    match t {
        W::Auto => TrackSize::Auto,
        W::MinContent => TrackSize::MinContent,
        W::MaxContent => TrackSize::MaxContent,
        W::Fr(v) => TrackSize::Fr(v),
        W::Px(v) => TrackSize::Px(v),
        W::Minmax(lo, hi) => {
            TrackSize::Minmax(Box::new(wire_track_size(*lo)), Box::new(wire_track_size(*hi)))
        }
        W::FitContent(v) => TrackSize::FitContent(v),
    }
}

pub fn wire_grid_placement(p: wire::WireGridPlacement) -> GridPlacement {
    match p {
        wire::WireGridPlacement::Line(l) => GridPlacement::Line(l),
        wire::WireGridPlacement::Lines(a, b) => GridPlacement::Lines(a, b),
    }
}

pub fn wire_flex_wrap(w: wire::WireFlexWrap) -> FlexWrap {
    match w {
        wire::WireFlexWrap::NoWrap => FlexWrap::NoWrap,
        wire::WireFlexWrap::Wrap => FlexWrap::Wrap,
        wire::WireFlexWrap::WrapReverse => FlexWrap::WrapReverse,
    }
}

pub fn wire_align_content(a: wire::WireAlignContent) -> AlignContent {
    use wire::WireAlignContent as W;
    match a {
        W::FlexStart => AlignContent::FlexStart,
        W::FlexEnd => AlignContent::FlexEnd,
        W::Center => AlignContent::Center,
        W::Stretch => AlignContent::Stretch,
        W::SpaceBetween => AlignContent::SpaceBetween,
        W::SpaceAround => AlignContent::SpaceAround,
    }
}

pub fn wire_align_self(a: wire::WireAlignSelf) -> AlignSelf {
    use wire::WireAlignSelf as W;
    match a {
        W::Auto => AlignSelf::Auto,
        W::FlexStart => AlignSelf::FlexStart,
        W::FlexEnd => AlignSelf::FlexEnd,
        W::Center => AlignSelf::Center,
        W::Stretch => AlignSelf::Stretch,
        W::Baseline => AlignSelf::Baseline,
    }
}

pub fn wire_text_transform(t: wire::WireTextTransform) -> TextTransform {
    use wire::WireTextTransform as W;
    match t {
        W::None => TextTransform::None,
        W::Uppercase => TextTransform::Uppercase,
        W::Lowercase => TextTransform::Lowercase,
        W::Capitalize => TextTransform::Capitalize,
    }
}

pub fn wire_overscroll_behavior(o: wire::WireOverscrollBehavior) -> OverscrollBehavior {
    use wire::WireOverscrollBehavior as W;
    match o {
        W::Auto => OverscrollBehavior::Auto,
        W::Contain => OverscrollBehavior::Contain,
        W::None => OverscrollBehavior::None,
    }
}

pub fn wire_scrollbar(s: wire::WireScrollbarVisibility) -> ScrollbarVisibility {
    match s {
        wire::WireScrollbarVisibility::Auto => ScrollbarVisibility::Auto,
        wire::WireScrollbarVisibility::Hidden => ScrollbarVisibility::Hidden,
    }
}

pub fn wire_user_select(u: wire::WireUserSelect) -> UserSelect {
    use wire::WireUserSelect as W;
    match u {
        W::Auto => UserSelect::Auto,
        W::None => UserSelect::None,
        W::Text => UserSelect::Text,
        W::All => UserSelect::All,
    }
}

pub fn wire_pointer_events(p: wire::WirePointerEvents) -> PointerEvents {
    match p {
        wire::WirePointerEvents::Auto => PointerEvents::Auto,
        wire::WirePointerEvents::None => PointerEvents::None,
    }
}

pub fn wire_border_style(b: wire::WireBorderStyle) -> runtime_shared::style::BorderStyle {
    use runtime_shared::style::BorderStyle as B;
    use wire::WireBorderStyle as W;
    match b {
        W::Solid => B::Solid,
        W::Dashed => B::Dashed,
        W::Dotted => B::Dotted,
    }
}

pub fn wire_shadow(s: wire::WireShadow) -> runtime_shared::style::Shadow {
    runtime_shared::style::Shadow {
        x: s.x,
        y: s.y,
        blur: s.blur,
        color: wire_color_to_color(s.color).into(),
    }
}

pub fn wire_cursor(c: wire::WireCursor) -> runtime_shared::style::Cursor {
    use runtime_shared::style::Cursor as C;
    use wire::WireCursor as W;
    match c {
        W::Auto => C::Auto,
        W::Default => C::Default,
        W::Pointer => C::Pointer,
        W::Text => C::Text,
        W::Wait => C::Wait,
        W::Progress => C::Progress,
        W::Help => C::Help,
        W::NotAllowed => C::NotAllowed,
        W::Move => C::Move,
        W::Grab => C::Grab,
        W::Grabbing => C::Grabbing,
        W::Crosshair => C::Crosshair,
        W::ColResize => C::ColResize,
        W::RowResize => C::RowResize,
        W::EwResize => C::EwResize,
        W::NsResize => C::NsResize,
    }
}

/// The wire's page metadata back as `PageMetadata`. Destructured without
/// `..`, so a field added to the wire struct breaks this build until it
/// is mapped. A `twitter_card` value this client doesn't know (from a
/// newer server) is dropped.
pub fn wire_page_metadata(meta: wire::WirePageMetadata) -> runtime_shared::PageMetadata {
    let wire::WirePageMetadata {
        title,
        description,
        og_image,
        canonical_url,
        og_type,
        og_url,
        twitter_card,
        noindex,
    } = meta;
    runtime_shared::PageMetadata {
        title,
        description,
        og_image,
        canonical_url,
        og_type,
        og_url,
        twitter_card: twitter_card.as_deref().and_then(runtime_shared::TwitterCard::parse),
        noindex,
        ..Default::default()
    }
}

pub fn wire_object_position(p: wire::WireObjectPosition) -> runtime_shared::ObjectPosition {
    use runtime_shared::ObjectPosition as P;
    use wire::WireObjectPosition as W;
    match p {
        W::Center => P::Center,
        W::Top => P::Top,
        W::Bottom => P::Bottom,
        W::Left => P::Left,
        W::Right => P::Right,
        W::TopLeft => P::TopLeft,
        W::TopRight => P::TopRight,
        W::BottomLeft => P::BottomLeft,
        W::BottomRight => P::BottomRight,
    }
}

pub fn wire_object_fit(o: WireObjectFit) -> ObjectFit {
    match o {
        WireObjectFit::Fill => ObjectFit::Fill,
        WireObjectFit::Contain => ObjectFit::Contain,
        WireObjectFit::Cover => ObjectFit::Cover,
    }
}

pub fn wire_position(p: WirePosition) -> Position {
    match p {
        WirePosition::Relative => Position::Relative,
        WirePosition::Absolute => Position::Absolute,
        WirePosition::Sticky => Position::Sticky,
    }
}

pub fn wire_overflow(o: WireOverflow) -> Overflow {
    match o {
        WireOverflow::Visible => Overflow::Visible,
        WireOverflow::Hidden => Overflow::Hidden,
    }
}

pub fn wire_transform(t: WireTransform) -> Transform {
    match t {
        WireTransform::TranslateX(l) => Transform::TranslateX(wire_length(l)),
        WireTransform::TranslateY(l) => Transform::TranslateY(wire_length(l)),
        WireTransform::Scale(s) => Transform::Scale(s),
        WireTransform::ScaleXY { x, y } => Transform::ScaleXY { x, y },
        WireTransform::Rotate(deg) => Transform::Rotate(deg),
        WireTransform::SkewX(deg) => Transform::SkewX(deg),
        WireTransform::SkewY(deg) => Transform::SkewY(deg),
    }
}

pub fn wire_gradient(g: WireGradient) -> Gradient {
    Gradient {
        kind: wire_gradient_kind(g.kind),
        stops: g.stops.into_iter().map(wire_gradient_stop).collect(),
    }
}

pub fn wire_gradient_kind(k: WireGradientKind) -> GradientKind {
    match k {
        WireGradientKind::Linear { angle_deg } => GradientKind::Linear { angle_deg },
        WireGradientKind::Radial { center, radius, extent } => GradientKind::Radial {
            center,
            radius,
            extent: wire_radial_extent(extent),
        },
    }
}

pub fn wire_gradient_stop(s: WireGradientStop) -> GradientStop {
    GradientStop {
        offset: s.offset,
        color: wire_color_to_color(s.color).into(),
    }
}

pub fn wire_radial_extent(e: WireRadialExtent) -> RadialExtent {
    match e {
        WireRadialExtent::ClosestSide => RadialExtent::ClosestSide,
        WireRadialExtent::FarthestCorner => RadialExtent::FarthestCorner,
    }
}

/// `WireFontFamily::Typeface` only carries an id — the dev side
/// shipped the corresponding `RegisterTypeface` already, and the
/// app-side backend keeps the registration in its own table. The
/// replay path here reconstructs a [`FontFamily::Typeface`] from
/// a synthetic placeholder so the [`StyleRules`] is well-formed;
/// the web backend reads `tf.family_name` to emit
/// `font-family: "{name}"`, which works as long as the matching
/// `@font-face` rule has been injected.
///
/// We don't keep the registered name on the wire side at replay
/// time because the recording side already serialized the family
/// name into the registered typeface; the web backend looks it up
/// via its own `AssetOps::register_typeface` handler.
/// Reconstruct a `FontFamily` from its wire form. The `Typeface`
/// variant rehydrates an in-memory [`Typeface`](runtime_shared::Typeface)
/// from the wire's `(id, family_name)` pair, leaking the name into a
/// `&'static str` so the struct matches the type of an
/// authoring-side `typeface!{}` literal. The face list is left empty
/// — the corresponding `Command::RegisterTypeface` arrived earlier
/// and the backend already holds the full registration.
pub fn wire_font_family(w: WireFontFamily) -> FontFamily {
    match w {
        WireFontFamily::System(name) => FontFamily::System(name),
        WireFontFamily::Typeface { id, family_name } => {
            let family_name_static: &'static str = Box::leak(family_name.into_boxed_str());
            FontFamily::Typeface(runtime_shared::Typeface {
                id: wire_typeface_id(id),
                family_name: family_name_static,
                faces: &[],
                fallback: SystemFallback::None,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Asset conversions
// ---------------------------------------------------------------------------

pub fn wire_asset_id(id: WireAssetId) -> CoreAssetId {
    CoreAssetId(id.0)
}

pub fn wire_typeface_id(id: WireTypefaceId) -> CoreTypefaceId {
    CoreTypefaceId(id.0)
}

pub fn wire_asset_tag(t: WireAssetTag) -> AssetTag {
    match t {
        WireAssetTag::Font => AssetTag::Font,
        WireAssetTag::Image => AssetTag::Image,
        WireAssetTag::Audio => AssetTag::Audio,
        WireAssetTag::Video => AssetTag::Video,
        WireAssetTag::Blob => AssetTag::Blob,
    }
}

/// A [`wire::Command::QueryFontMetrics`] spec, as the client backend's
/// `TextOps::font_metrics` takes it.
pub fn wire_font_spec(spec: wire::WireFontSpec) -> runtime_shared::FontSpec {
    runtime_shared::FontSpec {
        family: wire_font_family(spec.family),
        size: spec.size,
        weight: wire_font_weight(spec.weight),
        style: wire_font_style(spec.style),
    }
}

/// The client backend's metrics, for [`wire::AppToDev::FontMetrics`].
pub fn font_metrics_to_wire(m: runtime_shared::FontMetrics) -> wire::WireFontMetrics {
    wire::WireFontMetrics {
        advance: m.advance,
        line_height: m.line_height,
        ascent: m.ascent,
        descent: m.descent,
        monospace: m.monospace,
        resolved_family: m.resolved_family,
    }
}

pub fn wire_font_style(s: WireFontStyle) -> FontStyle {
    match s {
        WireFontStyle::Normal => FontStyle::Normal,
        WireFontStyle::Italic => FontStyle::Italic,
    }
}

pub fn wire_system_fallback(f: WireSystemFallback) -> SystemFallback {
    match f {
        WireSystemFallback::Serif => SystemFallback::Serif,
        WireSystemFallback::SansSerif => SystemFallback::SansSerif,
        WireSystemFallback::Monospace => SystemFallback::Monospace,
        WireSystemFallback::None => SystemFallback::None,
    }
}

/// `AssetSource` cannot reference the wire's owned `String` / `Vec<u8>`
/// once the command is consumed — `runtime_shared::AssetSource` keeps
/// `&'static` slices. To bridge them at runtime we leak the bytes /
/// path / URL into a static box. This is acceptable because (a) on the
/// authoring side `asset!` always produces literally-static data, so a
/// matching runtime lifetime is the natural reconstruction, and (b)
/// each unique asset is leaked at most once per session — the
/// `WireBackend` dedupes by [`AssetId`] before calling this. Callers
/// that re-register with new sources will leak proportionally; that
/// matches the dev-mode-only lifetime of the wire path.
pub fn wire_asset_source(s: WireAssetSource) -> AssetSource {
    match s {
        WireAssetSource::Bundled { path } => AssetSource::Bundled {
            path: Box::leak(path.into_boxed_str()),
        },
        WireAssetSource::Remote { url } => AssetSource::Remote {
            url: Box::leak(url.into_boxed_str()),
        },
        WireAssetSource::Embedded { bytes, extension } => AssetSource::Embedded {
            bytes: Box::leak(bytes.into_boxed_slice()),
            extension: Box::leak(extension.into_boxed_str()),
        },
    }
}

// ---------------------------------------------------------------------------
// Accessibility: wire → runtime_core.
// ---------------------------------------------------------------------------

/// Reconstruct an `AccessibilityProps` from its wire mirror. Traits
/// decode via `from_bits_truncate` so an unknown future bit silently
/// drops on this side rather than failing the whole batch. Each
/// [`wire::WireAccessibilityAction`] becomes an
/// [`runtime_shared::accessibility::AccessibilityAction`] whose
/// `handler` is built via `handler_factory(id)` — the standard
/// trampoline that posts `AppToDev::Event { handler, args: Unit }`
/// over the reverse channel, matching how `on_click` / `on_change`
/// resolve.
///
/// `handler_factory` mirrors the signature used by
/// [`wire_screen_options`]: callers pass a closure that captures the
/// app-side `WireBackend`'s outbound channel sender. See
/// `dev-client/src/lib.rs` for the canonical call sites.
pub fn wire_a11y_to_props(
    w: WireAccessibilityProps,
    mut handler_factory: impl FnMut(HandlerId) -> Rc<dyn Fn()>,
) -> AccessibilityProps {
    AccessibilityProps {
        label: w.label,
        hint: w.hint,
        identifier: w.identifier,
        hidden: w.hidden,
        role: w.role.and_then(wire_role_to_role),
        traits: AccessibilityTraits::from_bits_truncate(w.traits),
        live_region: w.live_region.map(wire_live_region_to_priority),
        heading_level: w.heading_level,
        actions: w
            .actions
            .into_iter()
            .map(|a| runtime_shared::accessibility::AccessibilityAction {
                name: a.name,
                handler: handler_factory(a.handler),
            })
            .collect(),
    }
}

/// Reverse of `WireRole`. `Unknown` decodes to `None` (caller treats
/// it as "no override; let the primitive's inferred role stand"), per
/// the design note on `WireRole::Unknown`.
pub fn wire_role_to_role(r: WireRole) -> Option<Role> {
    Some(match r {
        WireRole::Button => Role::Button,
        WireRole::Link => Role::Link,
        WireRole::Image => Role::Image,
        WireRole::Text => Role::Text,
        WireRole::Header => Role::Header,
        WireRole::List => Role::List,
        WireRole::ListItem => Role::ListItem,
        WireRole::Group => Role::Group,
        WireRole::Separator => Role::Separator,
        WireRole::TextField => Role::TextField,
        WireRole::TextArea => Role::TextArea,
        WireRole::Switch => Role::Switch,
        WireRole::Slider => Role::Slider,
        WireRole::Checkbox => Role::Checkbox,
        WireRole::RadioButton => Role::RadioButton,
        WireRole::RadioGroup => Role::RadioGroup,
        WireRole::ComboBox => Role::ComboBox,
        WireRole::SearchField => Role::SearchField,
        WireRole::Tab => Role::Tab,
        WireRole::TabList => Role::TabList,
        WireRole::TabPanel => Role::TabPanel,
        WireRole::NavigationLink => Role::NavigationLink,
        WireRole::MenuItem => Role::MenuItem,
        WireRole::Menu => Role::Menu,
        WireRole::MenuBar => Role::MenuBar,
        WireRole::Toolbar => Role::Toolbar,
        WireRole::Alert => Role::Alert,
        WireRole::Status => Role::Status,
        WireRole::ProgressBar => Role::ProgressBar,
        WireRole::Spinner => Role::Spinner,
        WireRole::Dialog => Role::Dialog,
        WireRole::AlertDialog => Role::AlertDialog,
        WireRole::Drawer => Role::Drawer,
        WireRole::Popover => Role::Popover,
        WireRole::Tooltip => Role::Tooltip,
        WireRole::Region => Role::Region,
        WireRole::Unknown => return None,
    })
}

pub fn wire_live_region_to_priority(p: WireLiveRegionPriority) -> LiveRegionPriority {
    match p {
        WireLiveRegionPriority::Polite => LiveRegionPriority::Polite,
        WireLiveRegionPriority::Assertive => LiveRegionPriority::Assertive,
    }
}

pub fn wire_typeface_face(f: WireTypefaceFace) -> TypefaceFace {
    TypefaceFace {
        weight: wire_font_weight(f.weight),
        style: wire_font_style(f.style),
        asset: wire_asset_id(f.asset),
        // The face's source rides on the corresponding RegisterAsset
        // command — the wire form keeps them separate. At replay
        // time the backend uses `face.asset` (the id) for lookup
        // and ignores `source` on the face itself; we synthesize a
        // placeholder so the struct is well-formed. Web's
        // `register_typeface` queries `asset_urls` by id and never
        // touches this field.
        source: AssetSource::Bundled { path: "" },
    }
}

/// Inverse of `dev-server`'s `convert_out::virtual_layout_to_wire`:
/// rebuild the in-memory layout descriptor from its wire mirror. The
/// ONE in-memory definition is
/// `runtime_shared::primitives::virtualizer::VirtualLayout`
/// (re-exported through `runtime_core`). Matches
/// are exhaustive so a new `WireLanes` variant fails compile here
/// instead of silently flattening to a list. Round-trip pinned by
/// `wire/tests/virtual_layout_roundtrip.rs`.
pub fn wire_virtual_layout(
    w: wire::WireVirtualLayout,
) -> primitives::virtualizer::VirtualLayout {
    use primitives::virtualizer::{Axis, Lanes, VirtualLayout};
    let wire::WireVirtualLayout { horizontal, lanes, main_spacing, cross_spacing } = w;
    VirtualLayout {
        axis: if horizontal { Axis::Horizontal } else { Axis::Vertical },
        lanes: match lanes {
            wire::WireLanes::Fixed(n) => Lanes::Fixed(n),
            wire::WireLanes::AutoFit { min_cross } => Lanes::AutoFit { min_cross },
        },
        main_spacing,
        cross_spacing,
    }
}

#[cfg(test)]
mod page_metadata_tests {
    use super::*;

    /// The client half: the wire's share fields become the backend's.
    #[test]
    fn wire_page_metadata_share_fields_reach_the_backend() {
        let m = wire_page_metadata(wire::WirePageMetadata {
            og_type: Some("article".into()),
            og_url: Some("https://acme.test/a".into()),
            twitter_card: Some("summary".into()),
            noindex: true,
            ..Default::default()
        });
        assert_eq!(m.og_type.as_deref(), Some("article"));
        assert_eq!(m.og_url.as_deref(), Some("https://acme.test/a"));
        assert_eq!(m.twitter_card, Some(runtime_shared::TwitterCard::Summary));
        assert!(m.noindex);
    }

    /// A card kind from a newer server is dropped, not an error.
    #[test]
    fn wire_page_metadata_drops_an_unknown_card() {
        let m = wire_page_metadata(wire::WirePageMetadata {
            title: Some("T".into()),
            twitter_card: Some("player".into()),
            ..Default::default()
        });
        assert_eq!(m.twitter_card, None);
        assert_eq!(m.title.as_deref(), Some("T"));
    }
}

#[cfg(test)]
mod definition_tests {
    use super::*;

    /// The fields that make an app look like an app.
    ///
    /// `WireStyleRules` carried 46 of `StyleRules`' 109 properties, and
    /// the absent ones were not exotic: every border width and colour,
    /// both shadows, the cursor, line-height and letter-spacing. A
    /// wire-mode app therefore rendered FLAT — cards, inputs, dividers
    /// and separators with no edge, nothing raised, the default arrow
    /// over every button, and text at the browser's default leading.
    ///
    /// This is the CLIENT half; `dev-server`'s `convert_out` suite
    /// pins the recorder half, and `mock-backend`'s wire goldens pin
    /// that the two agree on the encoding.
    #[test]
    fn regression_definition_properties_reach_the_style_rules() {
        let w = wire::WireStyleRules {
            border_top_width: Some(2.0),
            border_right_width: Some(3.0),
            border_bottom_width: Some(4.0),
            border_left_width: Some(5.0),
            border_top_color: Some(wire::WireColor("#102030".into())),
            border_right_color: Some(wire::WireColor("#112233".into())),
            border_bottom_color: Some(wire::WireColor("#223344".into())),
            border_left_color: Some(wire::WireColor("#334455".into())),
            shadow: Some(wire::WireShadow {
                x: 0.0,
                y: 4.0,
                blur: 12.0,
                color: wire::WireColor("#00000033".into()),
            }),
            text_shadow: Some(wire::WireShadow {
                x: 1.0,
                y: 1.0,
                blur: 2.0,
                color: wire::WireColor("#000000".into()),
            }),
            cursor: Some(wire::WireCursor::Pointer),
            line_height: Some(1.5),
            letter_spacing: Some(0.4),
            border_style: Some(wire::WireBorderStyle::Dashed),
            max_lines: Some(2),
            z_index: Some(4),
            ..Default::default()
        };
        let s = wire_style_to_rules(w);
        assert_eq!(s.border_style, Some(runtime_shared::style::BorderStyle::Dashed));
        assert_eq!(s.max_lines, Some(2));
        assert_eq!(s.z_index, Some(4));

        assert_eq!(s.border_top_width.map(|t| *t.value()), Some(2.0));
        assert_eq!(s.border_right_width.map(|t| *t.value()), Some(3.0));
        assert_eq!(s.border_bottom_width.map(|t| *t.value()), Some(4.0));
        assert_eq!(s.border_left_width.map(|t| *t.value()), Some(5.0));
        assert!(s.border_top_color.is_some(), "a card with no edge is the bug");
        assert!(s.border_left_color.is_some());
        let sh = s.shadow.expect("shadow must cross");
        assert_eq!((sh.x, sh.y, sh.blur), (0.0, 4.0, 12.0));
        assert!(s.text_shadow.is_some());
        assert_eq!(s.cursor, Some(runtime_shared::style::Cursor::Pointer));
        assert_eq!(s.line_height.map(|t| *t.value()), Some(1.5));
        assert_eq!(s.letter_spacing.map(|t| *t.value()), Some(0.4));
    }

    /// Every cursor maps to its twin — a silent fallback to `Auto` on
    /// one of them is a control that stops showing its affordance.
    #[test]
    fn every_cursor_maps_to_its_twin() {
        use runtime_shared::style::Cursor as C;
        use wire::WireCursor as W;
        let pairs = [
            (W::Auto, C::Auto), (W::Default, C::Default), (W::Pointer, C::Pointer),
            (W::Text, C::Text), (W::Wait, C::Wait), (W::Progress, C::Progress),
            (W::Help, C::Help), (W::NotAllowed, C::NotAllowed), (W::Move, C::Move),
            (W::Grab, C::Grab), (W::Grabbing, C::Grabbing), (W::Crosshair, C::Crosshair),
            (W::ColResize, C::ColResize), (W::RowResize, C::RowResize),
            (W::EwResize, C::EwResize), (W::NsResize, C::NsResize),
        ];
        for (w, c) in pairs {
            assert_eq!(wire_cursor(w), c, "{w:?} mapped wrong");
        }
    }

    /// A peer that has not learned a cursor yet decodes it as `Auto` —
    /// what the node would have had anyway — rather than failing the
    /// decode and dropping the whole style.
    #[test]
    fn an_unknown_cursor_decodes_as_auto() {
        let c: wire::WireCursor = serde_json::from_str("\"SomethingNewerThanUs\"").unwrap();
        assert_eq!(c, wire::WireCursor::Auto);
    }

    /// A v18 peer omits the whole block; decoding must still succeed
    /// and simply carry no definition, not fail the frame.
    #[test]
    fn a_style_from_an_older_peer_still_decodes() {
        let json = r#"{"background":null,"color":null,"font_size":null,
            "flex_direction":null,"justify_content":null,"align_items":null,"gap":null,
            "flex_grow":null,"flex_shrink":null,"flex_basis":null,
            "width":null,"height":null,"min_width":null,"min_height":null,
            "max_width":null,"max_height":null,"aspect_ratio":null,
            "padding_top":null,"padding_right":null,"padding_bottom":null,"padding_left":null,
            "margin_top":null,"margin_right":null,"margin_bottom":null,"margin_left":null,
            "border_top_left_radius":null,"border_top_right_radius":null,
            "border_bottom_left_radius":null,"border_bottom_right_radius":null,
            "opacity":null,"font_weight":null,"font_family":null,"text_align":null}"#;
        let w: wire::WireStyleRules = serde_json::from_str(json).expect("v18 style decodes");
        assert!(w.cursor.is_none() && w.shadow.is_none() && w.border_top_width.is_none());
        assert!(w.border_style.is_none());
    }

    /// A pattern a newer peer knows and this one doesn't draws solid —
    /// what this peer would have drawn anyway — instead of failing the frame.
    #[test]
    fn an_unknown_border_style_decodes_as_solid() {
        let b: wire::WireBorderStyle = serde_json::from_str("\"Double\"").unwrap();
        assert_eq!(b, wire::WireBorderStyle::Solid);
    }

    #[test]
    fn every_border_style_maps_to_its_twin() {
        use runtime_shared::style::BorderStyle as B;
        use wire::WireBorderStyle as W;
        for (w, b) in [(W::Solid, B::Solid), (W::Dashed, B::Dashed), (W::Dotted, B::Dotted)] {
            assert_eq!(wire_border_style(w), b, "{w:?} mapped wrong");
        }
    }
}

/// A focusable view's key event, for [`wire::EventArgs::Key`].
pub fn key_event_to_wire(e: &runtime_shared::KeyEvent) -> wire::WireKeyEvent {
    wire::WireKeyEvent {
        key: e.key.clone(),
        shift: e.shift,
        ctrl: e.ctrl,
        alt: e.alt,
        meta: e.meta,
        composing: e.composing,
        soft_keyboard: e.source == runtime_shared::primitives::key::KeySource::SoftKeyboard,
    }
}

/// A focusable view's text event, for [`wire::EventArgs::Text`].
pub fn text_event_to_wire(e: &runtime_shared::TextEvent) -> wire::WireTextEvent {
    use runtime_shared::TextEventSource as S;
    let source = match e.source {
        S::Ime => wire::WireTextEventSource::Ime,
        S::Paste => wire::WireTextEventSource::Paste,
        S::Dictation => wire::WireTextEventSource::Dictation,
        // `TextEventSource` is `#[non_exhaustive]`; a source newer than
        // this wire is reported as typed text.
        _ => wire::WireTextEventSource::Typed,
    };
    wire::WireTextEvent { text: e.text.clone(), source }
}

/// `wire::WireImageHints` back into `runtime_shared::ImageHints`.
pub(crate) fn wire_image_hints(w: wire::WireImageHints) -> runtime_shared::ImageHints {
    use runtime_shared::{CandidateDescriptor, FetchPriority, ImageCandidate, ImageLoading, ImageSize, ImageSrcSet};
    let srcset = (!w.srcset.is_empty()).then(|| ImageSrcSet {
        candidates: w
            .srcset
            .into_iter()
            .map(|(url, d)| ImageCandidate {
                url,
                descriptor: match d {
                    wire::WireCandidateDescriptor::Width(px) => CandidateDescriptor::Width(px),
                    wire::WireCandidateDescriptor::Density(x) => CandidateDescriptor::Density(x),
                },
            })
            .collect(),
        sizes: w.sizes,
    });
    runtime_shared::ImageHints {
        srcset,
        loading: if w.lazy { ImageLoading::Lazy } else { ImageLoading::Eager },
        fetch_priority: match w.fetch_priority {
            wire::WireFetchPriority::Auto => FetchPriority::Auto,
            wire::WireFetchPriority::High => FetchPriority::High,
            wire::WireFetchPriority::Low => FetchPriority::Low,
        },
        size: w.size.map(|(width, height)| ImageSize::new(width, height)),
    }
}
