//! Local stylesheets for the marketing site's chrome (page background,
//! sidebar column, hero panel, nav links). The page content itself
//! uses `idea-ui` components, which read their styling from the
//! installed theme; these stylesheets handle the framework-level
//! layout primitives `idea-ui` doesn't have a vocabulary for.
//!
//! Palette is borrowed from the welcome example so the marketing site
//! reads as a continuation of the scaffold experience:
//!   - cream `#f7f5ef`     — page background (light)
//!   - navy  `#0a0c11`     — page background (dark)
//!   - warm sun gradient   — hero corner accent

use runtime_core::stylesheet;
use runtime_core::{
    AlignItems, Color, FlexDirection, Gradient, GradientKind, GradientStop, JustifyContent, Length, Shadow,
    Overflow, Position, RadialExtent, TextAlign, Tokenized, Transform,
};

use crate::typeface::INTER;
use idea_ui::IdeaThemeRef;

// =============================================================================
// Layout root — a full-screen flex-column root. Fills the screen and
// is the `position: Relative` positioning context for any
// `position: Absolute` chrome. Retained as a reusable layout
// primitive; the page scroll surface itself is now the website's own
// `scroll_view` (see `ScreenScroll` + `shell::layout`), not the
// navigator body.
// =============================================================================

stylesheet! {
    pub LayoutRoot<IdeaThemeRef> {
        base(_t) {
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            position: Position::Relative,
            flex_direction: FlexDirection::Column,
        }
    }
}

// =============================================================================
// Mobile header — narrow-viewport top bar
//
// Lives in the navigator's `top` slot (set via
// `.top_with(TopSlot::Custom(...))` in `lib.rs`). The slot mounts
// ONCE at navigator init and survives every screen swap — the
// header doesn't rebuild on navigation any more.
//
// Visibility is controlled via the `size` variant:
//   - `wide`: height 0, padding 0, border 0 — the
//     `.ui-nav-drawer-top` flex parent (`flex: 0 0 auto`)
//     collapses to zero height and the bar effectively disappears.
//   - `narrow`: the visible 56-px bar.
// We don't conditionally mount/unmount the subtree because the
// outer slot is already persistent — and CSS-collapsing is
// cheaper than re-running a `when()` branch on every breakpoint
// transition.
// =============================================================================

stylesheet! {
    pub MobileHeader<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.xs(),
            background: t.color.surface(),
            border_bottom_color: t.color.border(),
            font_family: &INTER,
            width: Length::pct(100.0),
            overflow: runtime_core::Overflow::Hidden,
        }
        variant size {
            // `min_height: 0` is load-bearing on native: without it,
            // Taffy's flex automatic minimum size (min-height auto →
            // min-content) floors the bar at its 56-px content despite
            // `height: 0`, so the header stayed visible on desktop at
            // wide widths. Web never showed this because CSS
            // `overflow: hidden` zeroes the automatic minimum, but on
            // native `StyleRules.overflow` is backend clipping only —
            // it is NOT forwarded into Taffy's layout style (see the
            // `scroll_content_extent` docs in `runtime-layout`).
            // `padding_vertical: 0` matters for the same reason on a
            // live narrow→wide resize: `narrow` sets it, and a variant
            // switch only overrides fields the new resolution specifies.
            #[default]
            wide(_t) {
                height: 0.0,
                min_height: 0.0,
                padding_vertical: 0.0,
                padding_horizontal: 0.0,
                border_bottom_width: 0.0,
            }
            // Content-driven height (40px button + 8px vertical padding
            // = the same 56px bar), NOT an explicit `height: 56`: the
            // mobile safe-area inset is delivered as extra padding_top
            // (see `MobileHeaderBar`), and a fixed height can't grow to
            // absorb it — the bar stays 56px and the button renders
            // under the status bar / dynamic island, clipped and
            // untappable.
            narrow(t) {
                min_height: 56.0,
                padding_vertical: t.spacing.sm(),
                padding_horizontal: t.spacing.sm(),
                border_bottom_width: 1.0,
            }
        }
        transitions {
            background: 250ms EaseInOut,
            border_bottom_color: 250ms EaseInOut,
        }
    }
}

/// Pressable button for the leading menu / trailing action slot.
/// Square 40x40 touch target, rounded, subtle hover dim.
stylesheet! {
    pub MobileHeaderButton<IdeaThemeRef> {
        base(t) {
            width: 40.0,
            height: 40.0,
            border_radius: t.radius.md(),
            background: Color("transparent".into()),
            color: t.color.text(),
            font_size: t.typography.h3_size(),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            flex_shrink: 0.0,
        }
        state hovered(t) {
            background: t.color.surface_alt(),
        }
        transitions {
            background: 150ms EaseOut,
        }
    }
}

/// Title wrapper — grows to fill the space between leading + trailing
/// slots; the title text inside is left-aligned (a center-aligned
/// header competes with the menu button visually on short titles).
stylesheet! {
    pub MobileHeaderTitleWrap<IdeaThemeRef> {
        base(t) {
            flex_basis: 0.0,
            flex_grow: 1.0,
            min_width: 0.0,
            padding_horizontal: t.spacing.xs(),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
        }
    }
}

stylesheet! {
    pub MobileHeaderTitle<IdeaThemeRef> {
        base(t) {
            color: t.color.text(),
            font_size: t.typography.body_lg_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
            text_align: TextAlign::Left,
            // Single-line; long titles ellipsize via the
            // browser-default for inline overflow.
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

// =============================================================================
// Sidebar
//
// The AppShell panel is a fixed full-height container and leaves
// scrolling to the author. The brand header stays PINNED at the top;
// only the nav list below it scrolls. Three layers:
//
//   `SidebarFrame` — the outer PLAIN column filling the panel. Carries
//   the surface background + right-edge divider so they span the full
//   panel height and stay put while the nav scrolls. Hosts the pinned
//   header, then the scroller.
//
//   `SidebarScroll` — the `scroll_view` under the header. Absorbs the
//   frame's remaining height (`flex_grow:1 / flex_basis:0` — an author
//   style replaces the scroll_view's default grow seed, so restate it),
//   clamping there so THIS node overflows and scrolls.
//
//   `SidebarBody` — the inner PLAIN column. Padding lives here, not on
//   the scroll view: a scroll view's own `padding` doesn't reliably
//   inset its content (its documentView isn't Taffy-positioned on
//   macOS), so keep it on an ordinary view.
// =============================================================================

stylesheet! {
    pub SidebarFrame<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            border_right_width: 1.0,
            border_right_color: t.color.border(),
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
            // Fill the AppShell panel (`Surface(grow = 1)` parent).
            flex_grow: 1.0,
            flex_basis: Length::Px(0.0),
            // Inter for sidebar text; CSS inherits to every Text child.
            // Sibling to the screen-scroll subtree, so we set it here
            // too rather than relying on a shared ancestor.
            font_family: &INTER,
        }
        transitions {
            background: 250ms EaseInOut,
            border_right_color: 250ms EaseInOut,
        }
    }
}

stylesheet! {
    pub SidebarScroll<IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
            flex_grow: 1.0,
            flex_basis: Length::Px(0.0),
        }
    }
}

stylesheet! {
    pub SidebarBody<IdeaThemeRef> {
        base(t) {
            // Top inset is the small gap under the pinned header's
            // divider (the header owns the large outer padding).
            padding_top: t.spacing.xs(),
            padding_left: t.spacing.lg(),
            padding_right: t.spacing.lg(),
            padding_bottom: t.spacing.lg(),
            gap: t.spacing.xs(),
            flex_direction: FlexDirection::Column,
            // Fill the scroller's viewport when the nav list is short so
            // `Spacer` can pin the theme toggle to the bottom; taller
            // content grows past it and scrolls.
            min_height: Length::pct(100.0),
            // Never shrink below content: the scroller is a flex column,
            // and `min_height: 100%` above replaces the default
            // content-size shrink floor — without this the body clamps
            // to the viewport height, its children overflow its own box,
            // and its bottom padding lands mid-list instead of under the
            // footer.
            flex_shrink: 0.0,
        }
    }
}

/// Logo + brand-text row at the top of the sidebar header. Bulb on
/// the left, vertically centered against the two-line stack of
/// wordmark + tagline on the right.
stylesheet! {
    pub SidebarBrandRow<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.sm(),
        }
    }
}

/// Right-hand column inside the sidebar brand row: stacks the
/// "Idealyst" H3 above the muted tagline. `min_width: 0` lets the
/// tagline wrap within the column instead of forcing the parent row
/// wider than the sidebar.
stylesheet! {
    pub SidebarBrandText<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.xs(),
            min_width: 0.0,
            flex_shrink: 1.0,
        }
    }
}

/// Sizing wrapper for the lightbulb logo in the sidebar header.
/// Size matched to the combined height of the H3 wordmark + muted
/// tagline so the bulb spans both lines visually.
stylesheet! {
    pub SidebarLogo<IdeaThemeRef> {
        base(_t) {
            width: 50.0,
            height: 50.0,
            flex_shrink: 0.0,
        }
    }
}

stylesheet! {
    pub SidebarHeader<IdeaThemeRef> {
        base(t) {
            // Pinned above the nav scroller (outside `SidebarBody`), so
            // it carries its own outer padding on the top three sides.
            padding_top: t.spacing.lg(),
            padding_left: t.spacing.lg(),
            padding_right: t.spacing.lg(),
            padding_bottom: t.spacing.md(),
            border_bottom_width: 1.0,
            border_bottom_color: t.color.border(),
            margin_bottom: t.spacing.sm(),
            gap: t.spacing.xs(),
            flex_direction: FlexDirection::Column,
        }
        transitions {
            border_bottom_color: 250ms EaseInOut,
        }
    }
}

/// Footer row at the bottom of the sidebar — holds the dark-mode
/// switch. Preceded by an `idea_ui::Spacer` so the footer is pushed
/// to the visual bottom of the sidebar column even when the
/// nav-link list is short.
stylesheet! {
    pub SidebarFooter<IdeaThemeRef> {
        base(t) {
            padding_top: t.spacing.md(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            flex_direction: FlexDirection::Column,
            gap: t.spacing.sm(),
        }
        transitions {
            border_top_color: 250ms EaseInOut,
        }
    }
}

/// Section header above a group of nav links in the sidebar.
stylesheet! {
    pub SidebarSection<IdeaThemeRef> {
        base(t) {
            padding_top: t.spacing.md(),
            padding_bottom: t.spacing.xs(),
            padding_horizontal: t.spacing.md(),
            color: t.color.text_muted(),
            font_size: t.typography.overline_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
            letter_spacing: 0.8,
            text_align: TextAlign::Left,
        }
    }
}

stylesheet! {
    pub ScreenScroll<IdeaThemeRef> {
        base(t) {
            // The website's OWN scroll surface (and the wrapper that
            // fills the navigator body around it). The navigator
            // outlet is a plain non-scrolling flex child, so this
            // `scroll_view` must
            // grow to claim the leftover height under the (conditional)
            // mobile header and scroll its content internally.
            // `flex_grow/shrink/basis` fill the body; `width: 100%`
            // ensures full-bleed children (hero, footer) span the
            // viewport. Background + font are inherited by every
            // Text/View descendant of the screen.
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 0.0,
            background: t.color.background(),
            color: t.color.text(),
            font_family: &INTER,
        }
        transitions {
            background: 250ms EaseInOut,
            color: 250ms EaseInOut,
        }
    }
}

/// Content-sized column that wraps the WHOLE scrolled tree (page row
/// + footer) inside `LayoutWithToc`'s `scroll_view`. Bound to a
/// `Ref<ViewHandle>` whose `absolute_frame().height` the scroll-spy
/// reads as the total scrollable content height. Deliberately has NO
/// `flex_grow` (it must size to its content, not fill the viewport)
/// and no `max_width` (the footer is full-bleed).
stylesheet! {
    pub PageScrollColumn<IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
        }
    }
}

/// Padded wrapper for non-hero pages — gives them the same gutters
/// the hero would use, without forcing it on the home page.
///
/// Numbers are literal-pixel (not theme-tokenized) because they're
/// website-specific layout decisions, not theme tokens that should
/// scale with `set_theme`. The values target a Material-UI-style
/// reading experience: ~780 px max column for prose, 72 px between
/// top-level sections (so H2 headings have a clear vertical gap
/// from the preceding paragraph), 56 px outer padding so the column
/// sits comfortably inside the drawer body.
stylesheet! {
    pub PagePad<IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            max_width: 820.0,
            // Centers the column within the screen-scroll wrapper.
            // Without this the content sits flush-left against the
            // sidebar's right edge; with it, the column gets equal
            // gutters on both sides and reads as the intentional
            // focal point.
            align_self: runtime_core::AlignSelf::Center,
            width: Length::pct(100.0),
        }
        variant size {
            #[default]
            wide(t) {
                padding: t.spacing.xxl(),
                gap: t.spacing.xxl(),
            }
            narrow(t) {
                padding: t.spacing.xl(),
                gap: t.spacing.xxl(),
            }
        }
    }
}

// =============================================================================
// Page row + table-of-contents panel
//
// `LayoutWithToc` (see `shell.rs`) wraps the page content in a
// flex row: the PagePad column on the left, a sticky TOC on the
// right. Wide-viewport docs sites (Material UI, the React docs, etc.)
// have this pattern \u{2014} the TOC shows the H2/H3 outline and
// highlights the section currently in view.
// =============================================================================

stylesheet! {
    pub PageRow<IdeaThemeRef> {
        base(_t) {
            align_items: AlignItems::FlexStart,
            justify_content: JustifyContent::Center,
            width: Length::pct(100.0),
            max_width: 1200.0,
            align_self: runtime_core::AlignSelf::Center,
        }
        variant size {
            #[default]
            wide(t) {
                flex_direction: FlexDirection::Row,
                gap: t.spacing.xxl(),
                padding: t.spacing.xxl(),
            }
            narrow(t) {
                // Single-column stack on narrow viewports — the
                // PageColumn loses its TOC sibling, so a row layout
                // adds nothing but extra side gutters.
                flex_direction: FlexDirection::Column,
                gap: t.spacing.xxl(),
                padding: t.spacing.xl(),
            }
        }
    }
}

stylesheet! {
    pub PageColumn<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.xxl(),
            flex_basis: 0.0,
            flex_grow: 1.0,
            min_width: 0.0,
            max_width: 820.0,
        }
    }
}

stylesheet! {
    pub SectionWrap<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.lg(),
        }
    }
}

stylesheet! {
    pub TocPanel<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.xs(),
            width: 220.0,
            min_width: 220.0,
            flex_shrink: 0.0,
            padding_top: t.spacing.sm(),
            // Sticky positioning so the TOC stays in view as the
            // page content scrolls. Web emits CSS `sticky`; iOS,
            // macOS, Android, and wgpu pin via their per-backend
            // sticky registries (see the `Position::Sticky` doc
            // comment in runtime-core for the coverage list).
            position: Position::Sticky,
            top: Length::Px(32.0),
        }
    }
}

stylesheet! {
    pub TocHeader<IdeaThemeRef> {
        base(t) {
            color: t.color.text_muted(),
            font_size: t.typography.overline_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
            letter_spacing: 0.8,
            text_transform: runtime_core::TextTransform::Uppercase,
            padding_bottom: t.spacing.sm(),
        }
    }
}

stylesheet! {
    pub TocLink<IdeaThemeRef> {
        base(t) {
            padding_vertical: t.spacing.sm(),
            padding_left: t.spacing.md(),
            border_left_width: 2.0,
            border_left_color: t.color.border(),
            color: t.color.text_muted(),
            font_size: t.typography.body_sm_size(),
            line_height: 18.0,
            text_align: TextAlign::Left,
        }
        variant active {
            #[default]
            off(_t) {}
            on(t) {
                border_left_color: t.intent.primary.fg(),
                color: t.intent.primary.fg(),
                font_weight: runtime_core::FontWeight::SemiBold,
            }
        }
        state hovered(t) {
            color: t.color.text(),
        }
        transitions {
            color: 180ms EaseOut,
            border_left_color: 180ms EaseOut,
        }
    }
}

// =============================================================================
// Nav link
// =============================================================================

stylesheet! {
    pub NavLink<IdeaThemeRef> {
        base(t) {
            padding_vertical: t.spacing.sm(),
            padding_horizontal: t.spacing.md(),
            border_radius: t.radius.md(),
            background: Color("transparent".into()),
            color: t.color.text_muted(),
            font_size: t.typography.body_size(),
            text_align: TextAlign::Left,
        }
        variant active {
            #[default]
            off(_t) {}
            on(t) {
                // Theme-tokenized so the active-link highlight adapts
                // to dark mode. Uses idea-ui's intent-primary-soft
                // tokens (the same pair Tag/Alert use for the
                // Soft kind), so the active link reads as "selected"
                // in the framework's vocabulary on either palette.
                background: t.intent.primary.soft_bg(),
                color: t.intent.primary.fg(),
            }
        }
        state hovered(t) {
            color: t.color.text(),
        }
        transitions {
            background: 180ms EaseOut,
            color: 180ms EaseOut,
        }
    }
}

// =============================================================================
// Hero — full-bleed top section on the Home page
// =============================================================================

/// Hero band — the first thing on / . Embeds a live wgpu simulator
/// alongside the headline, so vertical padding is tighter than a
/// text-only hero would use (the device's ~700 px height carries the
/// vertical rhythm).
stylesheet! {
    pub Hero<IdeaThemeRef> {
        base(t) {
            position: Position::Relative,
            overflow: Overflow::Hidden,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            // Slight surface lift over the page background.
            background: t.color.surface(),
            border_bottom_width: 1.0,
            border_bottom_color: t.color.border(),
        }
        variant size {
            #[default]
            wide(t) {
                padding_horizontal: t.spacing.xxl(),
                padding_top: t.spacing.xxl(),
                padding_bottom: t.spacing.xxl(),
            }
            narrow(t) {
                padding_horizontal: t.spacing.xl(),
                padding_top: t.spacing.xxl(),
                padding_bottom: t.spacing.xxl(),
            }
        }
        transitions {
            background: 250ms EaseInOut,
            border_bottom_color: 250ms EaseInOut,
        }
    }
}

stylesheet! {
    // Static sun-glare disc anchored to the hero's top-right corner,
    // frozen (no animation). It is tinted from the theme's warning
    // intent and glow so a retheme recolours it. Pointer-events stay
    // off the absolute child so clicks on the hero text below pass
    // through.
    pub HeroGlare<IdeaThemeRef> {
        base(t) {
            position: Position::Absolute,
            top: Length::Px(0.0),
            right: Length::Px(0.0),
            width: Length::Px(520.0),
            height: Length::Px(520.0),
            transform: vec![
                Transform::TranslateX(Length::Percent(45.0)),
                Transform::TranslateY(Length::Percent(-45.0)),
            ],
            border_radius: t.radius.pill(),
            overflow: Overflow::Hidden,
            background_gradient: Gradient {
                kind: GradientKind::Radial {
                    center: (0.5, 0.5),
                    radius: 1.0,
                    extent: RadialExtent::ClosestSide,
                },
                stops: vec![
                    GradientStop { offset: 0.0, color: t.intent.warning.soft_bg() },
                    GradientStop { offset: 0.45, color: t.effect.glow_warning() },
                    GradientStop { offset: 1.0, color: Color("transparent".into()).into() },
                ],
            },
        }
    }
}

/// Headline wrapper so the text claims the column width without the
/// glare overlapping it visually. Inside `HeroRow`, this is the
/// LEFT column \u{2014} `flex_basis: 0` + `flex_grow: 1` so it
/// absorbs whatever width the device column doesn't claim;
/// `min_width: 0` so long subhead lines wrap inside the column
/// instead of forcing horizontal scroll.
stylesheet! {
    pub HeroText<IdeaThemeRef> {
        base(t) {
            position: Position::Relative,
            gap: t.spacing.lg(),
            flex_direction: FlexDirection::Column,
            flex_basis: 0.0,
            flex_grow: 1.0,
            min_width: 0.0,
            max_width: 720.0,
        }
    }
}

stylesheet! {
    pub HeroHeadline<IdeaThemeRef> {
        base(t) {
            color: t.color.text(),
            font_weight: runtime_core::FontWeight::Bold,
        }
        variant size {
            #[default]
            wide(t) {
                font_size: t.typography.display_size(),
                letter_spacing: -1.4,
                line_height: 60.0,
            }
            narrow(t) {
                font_size: t.typography.h1_size(),
                letter_spacing: -0.8,
                line_height: 42.0,
            }
        }
    }
}

stylesheet! {
    pub HeroSubhead<IdeaThemeRef> {
        base(t) {
            color: t.color.text_muted(),
            font_weight: runtime_core::FontWeight::Normal,
            max_width: 680.0,
        }
        variant size {
            #[default]
            wide(t) {
                font_size: t.typography.h3_size(),
                line_height: 32.0,
            }
            narrow(t) {
                font_size: t.typography.body_lg_size(),
                line_height: 26.0,
            }
        }
    }
}

/// Side-by-side row for the hero CTA buttons.
stylesheet! {
    pub HeroCtaRow<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            gap: t.spacing.md(),
            margin_top: t.spacing.md(),
            flex_wrap: runtime_core::FlexWrap::Wrap,
        }
    }
}

// =============================================================================
// Code panel — wraps an `codeblock` so it sits on a neutral
// surface card with monospace font + comfortable padding.
// =============================================================================

stylesheet! {
    pub CodePanel<IdeaThemeRef> {
        base(t) {
            // Theme-tokenized so the code panel adapts in dark mode.
            // `color-surface-alt` is idea-ui's secondary surface
            // token \u{2014} a touch off the page background so the
            // panel reads as a distinct surface in both themes.
            background: t.color.surface_alt(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.lg(),
            // NO padding here: the panel's inset lives on the code block
            // itself (`CodeText`'s `padding`), INSIDE its scroll region,
            // so scrolled code reaches this panel's edge before clipping.
            // Panel-level padding would shrink the native scroll viewport
            // and clip moving text 20px before the border (web didn't show
            // the same because CSS `overflow: hidden` clips at the padding
            // box, letting overflow paint across the padding).
            overflow: Overflow::Hidden,
            // Without this, the flexbox default `min-width: auto` on
            // the panel equals its content's intrinsic min-content —
            // and the inner `<pre>`'s no-wrap text has min-content of
            // "the entire longest code line" (~650 px). The panel
            // then refuses to shrink below that, pushing its parent
            // column wider than the viewport on narrow screens.
            // Setting `min_width: 0` lets the panel shrink to fit
            // its parent; `overflow: Hidden` (above) clips the
            // overflowing code text. Paired with the responsive
            // `<pre>` wrap rule in `responsive.rs`'s CSS, the code
            // wraps at narrow viewports so nothing is actually lost.
            min_width: 0.0,
        }
        // No background/border transitions on the panel.
        //
        // The framework's per-node style emission re-emits the
        // panel's CSS rule when the screen mounts (class-swap
        // semantics during build), which makes the panel briefly
        // start at a different background/border color and animate
        // to the final value — visible as a "fade-in" every time
        // a screen with code blocks mounts. Theme-switch fades
        // would have been nice for parity with the other surfaces,
        // but mount-time fade > theme-switch fade in terms of
        // perceived jank. Re-add transitions once the framework
        // grows a "no transitions on first apply" mechanism.
    }
}

stylesheet! {
    pub CodeText<IdeaThemeRef> {
        base(t) {
            // Inherited by the code-block leaf so each colored span
            // renders monospace without per-span font wiring. The
            // base color is theme-tokenized (this is the color the
            // \"ink\" runs of the syntax highlighter will inherit
            // when they don't override). Individual span colors are
            // still stamped by the highlighter \u{2014} see
            // `common::highlight` for the palette.
            font_family: "ui-monospace, SFMono-Regular, Menlo, monospace",
            font_size: t.typography.body_size(),
            line_height: 22.0,
            color: t.color.text(),
            // The code surface's inset. Lives on the code block (not the
            // wrapping panel) so it sits INSIDE the scroll region: native
            // backends divert it to the text widget's insets, so the
            // padding scrolls with the content and mid-scroll text reaches
            // the panel edge — the `<pre> { padding }` observable model.
            padding: t.spacing.lg(),
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

// NB: inline-code chips in body copy are styled by
// `components::prose::code_run_style()` (a `TextRunStyle` on the
// framework's styled-text primitive), not by a stylesheet here — a
// per-run style has no class to attach.

// =============================================================================
// Demo showcase card — one card split into two color regions: a clean
// `color-surface` "preview" area on top and a tinted `color-surface-alt`
// "code" area below, divided by a hairline top border. The distinct
// backgrounds give a clear visual break between the running demo and its
// source. (The animation stages also use `color-surface-alt`, so without
// separate regions the stage and the code block read as one continuous
// block — see `DemoStageRow`.) Mirrors idea-ui's `Card` chrome (surface
// bg, `color-border`, `radius-lg`) so it sits consistently beside the
// plain `Card`s used by the component sections.
// =============================================================================

stylesheet! {
    pub ShowcaseCard<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.lg(),
            // Clip the tinted code region's background to the rounded
            // corners (otherwise its square bottom corners poke past the
            // card radius).
            overflow: Overflow::Hidden,
        }
    }
}

stylesheet! {
    pub ShowcaseDemo<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.md(),
            padding: t.spacing.lg(),
            background: t.color.surface(),
        }
    }
}

stylesheet! {
    pub ShowcaseCode<IdeaThemeRef> {
        base(t) {
            background: t.color.surface_alt(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            // NO padding — the inset lives on the code block itself
            // (`CodeText`), inside its scroll region. See `CodePanel`.
            overflow: Overflow::Hidden,
            // Let the region shrink below its longest code line's
            // intrinsic width (paired with the responsive `<pre>` wrap).
            min_width: 0.0,
        }
    }
}

// =============================================================================
// Differentiator grid — the cards under the hero on Home.
// =============================================================================

stylesheet! {
    pub PillarGrid<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            gap: t.spacing.lg(),
            flex_wrap: runtime_core::FlexWrap::Wrap,
        }
    }
}

stylesheet! {
    pub PillarCard<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.lg(),
            padding: t.spacing.lg(),
            gap: t.spacing.sm(),
            flex_direction: FlexDirection::Column,
            flex_basis: 0.0,
            flex_grow: 1.0,
            min_width: 240.0,
        }
        transitions {
            background: 250ms EaseInOut,
            border_color: 250ms EaseInOut,
        }
    }
}

stylesheet! {
    pub PillarCta<IdeaThemeRef> {
        base(t) {
            // Footer "Read more \u{2192}" link inside each pillar card.
            // `margin_top: auto` (inside the card's flex-column) sticks
            // the CTA to the bottom regardless of blurb length, so
            // cards on the same row align their CTAs even when the
            // body text varies.
            color: t.color.text_muted(),
            font_size: t.typography.body_sm_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
            margin_top: t.spacing.sm(),
        }
    }
}

// =============================================================================
// Footer — full-bleed band at the bottom of every screen, inside the
// ScrollView so it scrolls with content. Provides extra scroll
// height for the sticky TOC's spy logic, and a place for project
// links / copyright.
// =============================================================================

stylesheet! {
    pub Footer<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            // Set Inter on the footer root so every Text child picks it
            // up regardless of the surrounding scroll/page font chain.
            font_family: &INTER,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            width: Length::pct(100.0),
        }
        variant size {
            #[default]
            wide(t) {
                padding_horizontal: t.spacing.xxl(),
                padding_vertical: t.spacing.xxl(),
                gap: t.spacing.xxl(),
            }
            narrow(t) {
                padding_horizontal: t.spacing.xl(),
                padding_vertical: t.spacing.xxl(),
                gap: t.spacing.xxl(),
            }
        }
        transitions {
            background: 250ms EaseInOut,
            border_top_color: 250ms EaseInOut,
        }
    }
}

/// Inner column-grid: at wide, the brand block sits on the left
/// and the link columns flex along the right; at narrow they stack
/// vertically. `max_width` caps the grid so on ultrawides the
/// columns don't drift apart.
stylesheet! {
    pub FooterGrid<IdeaThemeRef> {
        base(_t) {
            width: Length::pct(100.0),
            max_width: 1120.0,
            align_self: runtime_core::AlignSelf::Center,
        }
        variant size {
            #[default]
            wide(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::FlexStart,
                gap: t.spacing.xxl(),
            }
            narrow(t) {
                flex_direction: FlexDirection::Column,
                gap: t.spacing.xxl(),
            }
        }
    }
}

/// Brand block on the left of the footer grid. Slightly wider than
/// the link columns so the tagline can breathe.
stylesheet! {
    pub FooterBrand<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.sm(),
            flex_basis: 0.0,
            flex_grow: 1.5,
            min_width: 0.0,
            max_width: 320.0,
        }
    }
}

/// One link column. Equal flex on the right side of the grid.
stylesheet! {
    pub FooterColumn<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.sm(),
            flex_basis: 0.0,
            flex_grow: 1.0,
            min_width: 140.0,
        }
    }
}

/// Section header above each link column ("Project", "Resources").
stylesheet! {
    pub FooterTitle<IdeaThemeRef> {
        base(t) {
            color: t.color.text_muted(),
            font_size: t.typography.overline_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
            letter_spacing: 0.8,
            text_transform: runtime_core::TextTransform::Uppercase,
            padding_bottom: t.spacing.xs(),
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

/// Footer link text. Same hover-brighten pattern as `NavLink` so
/// the footer reads as "more nav" rather than "ad surface".
stylesheet! {
    pub FooterLink<IdeaThemeRef> {
        base(t) {
            color: t.color.text_muted(),
            font_size: t.typography.body_size(),
            line_height: 20.0,
            text_align: TextAlign::Left,
        }
        state hovered(t) {
            color: t.color.text(),
        }
        transitions {
            color: 180ms EaseOut,
        }
    }
}

/// "Idealyst" wordmark in the brand block — slightly larger than
/// the tagline. Reuses the typography H3 size token so dark-mode
/// + theme-typography overrides apply consistently.
stylesheet! {
    pub FooterWordmark<IdeaThemeRef> {
        base(t) {
            color: t.color.text(),
            font_size: t.typography.h3_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

stylesheet! {
    pub FooterTagline<IdeaThemeRef> {
        base(t) {
            color: t.color.text_muted(),
            font_size: t.typography.body_size(),
            line_height: 20.0,
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

/// Bottom strip with the copyright line. Sits below the grid,
/// separated by a thin top border that runs the full width of the
/// content max-width.
stylesheet! {
    pub FooterBottom<IdeaThemeRef> {
        base(t) {
            width: Length::pct(100.0),
            max_width: 1120.0,
            align_self: runtime_core::AlignSelf::Center,
            padding_top: t.spacing.xl(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
        }
        transitions {
            border_top_color: 250ms EaseInOut,
        }
    }
}

stylesheet! {
    pub FooterCopy<IdeaThemeRef> {
        base(t) {
            color: t.color.text_muted(),
            font_size: t.typography.caption_size(),
            text_align: TextAlign::Center,
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

/// Centered, padded wrapper for the home page sections under the hero.
stylesheet! {
    pub HomeSection<IdeaThemeRef> {
        base(t) {
            gap: t.spacing.xl(),
            flex_direction: FlexDirection::Column,
            max_width: 1120.0,
            align_self: runtime_core::AlignSelf::Center,
            width: Length::pct(100.0),
        }
        variant size {
            #[default]
            wide(t) {
                padding_horizontal: t.spacing.xxl(),
                padding_vertical: t.spacing.xxl(),
            }
            narrow(t) {
                padding_horizontal: t.spacing.xl(),
                padding_vertical: t.spacing.xxl(),
            }
        }
    }
}

/// Vertical stack that hosts the iOS/Android tab strip and the
/// embedded Simulator preview. Stays narrow so it can sit alongside
/// an explanatory copy column instead of stacking the preview
/// above/below the text. Width is
/// `auto` (the canvas wrapper's own fixed 300 px provides the
/// inner dimension).
stylesheet! {
    pub SimulatorStage<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            gap: t.spacing.xl(),
            padding_top: t.spacing.sm(),
            flex_shrink: 0.0,
        }
    }
}

/// Horizontal row inside the Hero band: headline + CTA column on
/// the left, embedded Simulator on the right. `align_items: Center`
/// vertically centers the text column against the taller device,
/// so the headline lands at the device's mid-height; `gap: 72`
/// separates the two columns without competing with the hero's own
/// horizontal padding.
stylesheet! {
    pub HeroRow<IdeaThemeRef> {
        base(_t) {
            width: Length::pct(100.0),
            // Sits above the absolutely-positioned glare gradient
            // (which has `position: Absolute` + no z-index) so the
            // text and device both render in front of the wash.
            position: Position::Relative,
        }
        variant size {
            #[default]
            wide(t) {
                // Side-by-side: headline + CTAs on the left, simulator
                // on the right.
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.xxl(),
            }
            narrow(t) {
                // Stacked: headline on top, simulator below. Keep the
                // device centered horizontally so it doesn't read as
                // mis-anchored against the left-aligned text column.
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                gap: t.spacing.xxl(),
            }
        }
    }
}

// Outer chassis around the embedded wgpu canvas lives on the
// `Simulator` component (`websites/website/src/components/simulator.rs`,
// `chassis_sheet`) so the loaded and placeholder paths render the
// same bezel without duplicating the style here.

/// Stage for an animation demo: a fixed-size colored box that one
/// or more `AnimatedValue`s push transform / opacity / color
/// updates into. Centered inside a host View so its transform-origin
/// is the box's center (matters for scale animations).
stylesheet! {
    pub DemoStage<IdeaThemeRef> {
        base(t) {
            width: 80.0,
            height: 80.0,
            border_radius: t.radius.lg(),
            background: t.intent.primary.solid_bg(),
        }
    }
}

stylesheet! {
    pub DemoStageRow<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            gap: t.spacing.xl(),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            padding_vertical: t.spacing.xl(),
            min_height: 140.0,
            background: t.color.surface_alt(),
            border_radius: t.radius.lg(),
        }
    }
}

stylesheet! {
    pub PlaceholderBox<IdeaThemeRef> {
        base(t) {
            background: t.color.surface_alt(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.lg(),
            padding: t.spacing.xl(),
            gap: t.spacing.md(),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::FlexStart,
            justify_content: JustifyContent::Center,
            min_height: 120.0,
        }
    }
}

// =============================================================================
// Primitives showcase — the `/primitives` page's gallery chrome. Each
// leaf primitive sits in its own bordered cell inside a wrapping grid,
// with a monospace tag label, a one-line blurb, and a live instance.
// =============================================================================

/// Wrapping flex-row grid that flows the primitive cells. Cells size to
/// `flex_basis: 0 + flex_grow: 1` with a `min_width` (see `PrimCard`),
/// so a row holds as many equal-width cells as fit and wraps the rest.
stylesheet! {
    pub PrimGrid<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: runtime_core::FlexWrap::Wrap,
            gap: t.spacing.lg(),
        }
    }
}

/// One primitive cell — a bordered surface card holding the tag, blurb,
/// and live demo. `min_width` keeps cells readable; the flex grow/basis
/// pair makes same-row cells share width evenly.
stylesheet! {
    pub PrimCard<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.lg(),
            padding: t.spacing.lg(),
            gap: t.spacing.md(),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::FlexStart,
            flex_basis: 0.0,
            flex_grow: 1.0,
            min_width: 240.0,
        }
        transitions {
            background: 250ms EaseInOut,
            border_color: 250ms EaseInOut,
        }
    }
}

/// Monospace tag label naming the primitive (`view`, `slider`, …) at the
/// top of each cell. Tinted with the primary intent so it reads as a
/// code identifier, matching the lowercase-primitive convention.
stylesheet! {
    pub PrimTag<IdeaThemeRef> {
        base(t) {
            font_family: "ui-monospace, SFMono-Regular, Menlo, monospace",
            font_size: t.typography.body_size(),
            font_weight: runtime_core::FontWeight::SemiBold,
            color: t.intent.primary.fg(),
        }
        transitions {
            color: 250ms EaseInOut,
        }
    }
}

/// Inline row for a demo's controls (a button beside its state readout,
/// a trigger beside its swatch). Wraps so narrow cells stack gracefully.
stylesheet! {
    pub PrimRow<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.md(),
            flex_wrap: runtime_core::FlexWrap::Wrap,
        }
    }
}

/// Full-width wrapper so an input primitive (text field, slider) stretches
/// to the cell width instead of collapsing to its intrinsic minimum.
stylesheet! {
    pub PrimControl<IdeaThemeRef> {
        base(_t) {
            width: Length::pct(100.0),
            flex_direction: FlexDirection::Column,
        }
    }
}

/// A plain colored box — the canonical "this is a `view`" swatch, also
/// reused as the thing a `presence` mounts/unmounts.
stylesheet! {
    pub PrimSwatch<IdeaThemeRef> {
        base(t) {
            width: 64.0,
            height: 64.0,
            border_radius: t.radius.lg(),
            background: t.intent.primary.solid_bg(),
        }
    }
}

/// Sizing wrapper for the `icon` demo — pins the vector glyph to a
/// 48×48 square so it reads at a comfortable size in the cell.
stylesheet! {
    pub PrimIcon<IdeaThemeRef> {
        base(_t) {
            width: 48.0,
            height: 48.0,
            flex_shrink: 0.0,
        }
    }
}

/// Fixed-height bordered box that gives `scroll_view` and `flat_list` a
/// bounded viewport to scroll within. `overflow: Hidden` clips the
/// rounded corners over the scrolling content.
stylesheet! {
    pub PrimScrollBox<IdeaThemeRef> {
        base(t) {
            height: 160.0,
            width: Length::pct(100.0),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.md(),
            padding: t.spacing.sm(),
            gap: t.spacing.sm(),
            flex_direction: FlexDirection::Column,
            background: t.color.surface_alt(),
            overflow: Overflow::Hidden,
            // Undo the native scroll-view flex seed. Backends seed a
            // scroll node with `flex_grow:1 / flex_basis:0` (the
            // "fill a bounded parent" shape) via `set_overflow_scroll`.
            // Our explicit `height` alone doesn't clear it, so in a
            // hug-content column parent (the wrapping demo grid's cell,
            // once it wraps to stand alone) the seeded `flex_basis:0`
            // contributes 0 to the cell's content height and the box
            // collapses to ~0 on native — while web, which has no seed,
            // just honors `height:160`. `flex_grow:0 + flex_basis:auto`
            // makes `height` drive the box, matching web. Same fix as
            // idea-ui's `modal_scroll_sheet`.
            flex_grow: 0.0,
            flex_basis: Length::Auto,
        }
    }
}

/// Floating card surface for the `overlay` / `anchored_overlay` demos —
/// the content that escapes the cell's layout into a window-level portal.
stylesheet! {
    pub PrimPopCard<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.lg(),
            padding: t.spacing.lg(),
            gap: t.spacing.md(),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::FlexStart,
            max_width: 280.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_core::VariantSet;

    fn px(field: &Option<Tokenized<Length>>) -> Option<f32> {
        field.as_ref().map(|t| match *t.value() {
            Length::Px(v) => v,
            ref other => panic!("expected px length, got {other:?}"),
        })
    }

    /// Regression: on desktop native at wide viewports the mobile
    /// header bar stayed visible. The `wide` variant only set
    /// `height: 0`, and on native Taffy floors a flex item at its
    /// automatic minimum size (min-height auto → the 56-px content)
    /// because `StyleRules.overflow: Hidden` is backend clipping only
    /// and never reaches Taffy's layout style. Web masked the bug:
    /// CSS `overflow: hidden` zeroes the automatic minimum. The fix
    /// is an explicit `min_height: 0` (plus `padding_vertical: 0` so
    /// a live narrow→wide resize also clears the fields `narrow`
    /// sets). This test pins the resolved `wide` rules to a shape
    /// that collapses to zero height under Taffy.
    #[test]
    fn regression_mobile_header_wide_variant_collapses_on_native() {
        let sheet = MobileHeader::sheet();

        let wide = sheet.resolve(&VariantSet::new().with("size", "wide"));
        assert_eq!(px(&wide.height), Some(0.0));
        assert_eq!(
            px(&wide.min_height),
            Some(0.0),
            "wide variant must pin min_height to 0 — leaving it unset lets \
             Taffy's automatic minimum size floor the bar at its content \
             height on native, so the header shows at desktop widths"
        );
        assert_eq!(px(&wide.padding_top), Some(0.0));
        assert_eq!(px(&wide.padding_bottom), Some(0.0));

        // Sanity: the visible bar is unchanged.
        let narrow = sheet.resolve(&VariantSet::new().with("size", "narrow"));
        assert_eq!(px(&narrow.min_height), Some(56.0));
    }
}
