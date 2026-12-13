//! A project component: usage as a row of bars.
//!
//! The highlighted bar's colour is hard-coded **on purpose**: the design
//! model's proof checks that both the `theme-only` lint and the probe-theme
//! comparison catch a value that doesn't follow the theme. Everything else
//! here is drawn from tokens.

use idea_ui::{IdeaThemeRef, Stack, StackGap, Typography, TypographyKind};
use runtime_core::{component, stylesheet, ui, AlignItems, Color, Element, FlexDirection, Length};

/// The span of time a [`UsageChart`] covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, runtime_core::PropControl)]
pub enum UsageRange {
    Day,
    #[default]
    Week,
    Month,
}

/// Usage over `range`, as bars, with the latest period highlighted.
#[component]
pub fn UsageChart(range: UsageRange) -> Element {
    ui! {
        Stack(gap = StackGap::Sm) {
            match range.get() {
                UsageRange::Day => { Typography(content = "Today", kind = TypographyKind::Caption) }
                UsageRange::Week => { Typography(content = "This week", kind = TypographyKind::Caption) }
                UsageRange::Month => { Typography(content = "This month", kind = TypographyKind::Caption) }
            }
            view(style = Bars()) {
                view(style = Bar())
                view(style = Bar())
                view(style = BarLatest())
            }
        }
    }
}

stylesheet! {
    Bars<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FlexEnd,
            gap: t.spacing.xs(),
            height: Length::Px(48.0),
        }
    }
}

stylesheet! {
    Bar<IdeaThemeRef> {
        base(t) {
            width: Length::Px(16.0),
            height: Length::Px(32.0),
            background: t.color.border(),
            border_radius: t.radius.sm(),
        }
    }
}

stylesheet! {
    BarLatest<IdeaThemeRef> {
        base(t) {
            width: Length::Px(16.0),
            height: Length::Px(44.0),
            // Deliberately off the theme (see the module docs).
            background: Color::from("#ff6a00"),
            border_radius: t.radius.sm(),
        }
    }
}
