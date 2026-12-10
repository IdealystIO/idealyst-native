//! The site's stylesheets. Colors are placeholders until the brand
//! palette is settled (proposal §10 Q2): the lightbulb yellow, a dark
//! ink, and warm neutrals. Every layout wraps instead of breaking, so the
//! same tree reads at phone and desktop widths.

use idealyst::stylesheet;
use idealyst::{AlignItems, AlignSelf, Color, Cursor, Position, FlexDirection, FlexWrap, FontWeight, JustifyContent, Length};

const INK: &str = "#16171B";
const DARK: &str = "#0E0F12";
const PAPER: &str = "#FAFAF7";
const PANEL: &str = "#F1F1EC";
const WHITE: &str = "#FFFFFF";
const BORDER: &str = "#E6E6E0";
const MUTED: &str = "#4A4B46";
const SUBTLE: &str = "#6E6F69";
const ON_DARK: &str = "#F4F4F0";
const ON_DARK_MUTED: &str = "#B9BAB4";
const CODE_BG: &str = "#17181C";
pub const CODE_INK: &str = "#D8D9D3";
pub const ACCENT: &str = "#EFDD74";
const OLIVE: &str = "#6B5D0F";
const MONO: &str = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";
const SANS: &str = "Inter, system-ui, -apple-system, Segoe UI, Roboto, sans-serif";

fn c(hex: &str) -> Color {
    Color(hex.into())
}

// ---- Frame -------------------------------------------------------------

stylesheet! {
    pub Root<()> {
        base(_t) {
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            flex_direction: FlexDirection::Column,
            background: c(PAPER),
            font_family: SANS,
        }
    }
}

stylesheet! {
    pub Scroll<()> {
        base(_t) {
            flex_grow: 1.0,
            min_height: 0.0,
        }
    }
}

stylesheet! {
    pub Page<()> {
        base(_t) {
            width: Length::pct(100.0),
            flex_direction: FlexDirection::Column,
        }
    }
}

stylesheet! {
    pub Outlet<()> {
        base(_t) {
            width: Length::pct(100.0),
            flex_grow: 0.0,
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
        }
    }
}

// ---- Top bar and footer ------------------------------------------------

stylesheet! {
    pub TopBar<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            row_gap: 10.0,
            column_gap: 32.0,
            padding_vertical: 14.0,
            padding_horizontal: 20.0,
            background: c(DARK),
        }
        breakpoint md(_t) {
            padding_vertical: 16.0,
            padding_horizontal: 24.0,
        }
    }
}

stylesheet! {
    pub Brand<()> {
        base(_t) {
            color: c(ON_DARK),
            font_size: 20.0,
            font_weight: FontWeight::Bold,
        }
    }
}

stylesheet! {
    pub BrandLogo<()> {
        base(_t) {
            width: 30.0,
            height: 30.0,
            flex_shrink: 0.0,
        }
    }
}

stylesheet! {
    pub BrandRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: 6.0,
        }
    }
}

stylesheet! {
    pub NavRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            column_gap: 20.0,
            row_gap: 8.0,
            flex_grow: 1.0,
        }
        // On a wide screen the links sit at the right of the bar; on a
        // phone they wrap under the brand, from the left.
        breakpoint md(_t) {
            column_gap: 24.0,
            justify_content: JustifyContent::FlexEnd,
        }
    }
}

stylesheet! {
    pub NavText<()> {
        base(_t) {
            font_size: 15.0,
            color: c(ON_DARK_MUTED),
        }
        variant active {
            #[default]
            off(_t) {}
            on(_t) {
                color: c(ON_DARK),
                font_weight: FontWeight::SemiBold,
            }
        }
    }
}

stylesheet! {
    pub Footer<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            justify_content: JustifyContent::SpaceBetween,
            row_gap: 24.0,
            column_gap: 48.0,
            padding_vertical: 40.0,
            padding_horizontal: 24.0,
            background: c(DARK),
        }
    }
}

stylesheet! {
    pub FooterCol<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            gap: 8.0,
            min_width: 180.0,
        }
    }
}

stylesheet! {
    pub FooterHead<()> {
        base(_t) {
            color: c(ON_DARK),
            font_size: 14.0,
            font_weight: FontWeight::SemiBold,
        }
    }
}

stylesheet! {
    pub FooterText<()> {
        base(_t) {
            color: c(ON_DARK_MUTED),
            font_size: 14.0,
            line_height: 22.0,
        }
    }
}

// ---- Sections ----------------------------------------------------------

stylesheet! {
    pub Section<()> {
        base(_t) {
            width: Length::pct(100.0),
            padding_vertical: 40.0,
            padding_horizontal: 20.0,
            align_items: AlignItems::Center,
        }
        breakpoint md(_t) {
            padding_vertical: 64.0,
            padding_horizontal: 24.0,
        }
        variant tone {
            #[default]
            paper(_t) { background: c(PAPER) }
            panel(_t) { background: c(PANEL) }
            dark(_t) { background: c(DARK) }
        }
    }
}

stylesheet! {
    pub Inner<()> {
        base(_t) {
            width: Length::pct(100.0),
            max_width: 1180.0,
            flex_direction: FlexDirection::Column,
            gap: 20.0,
        }
    }
}

stylesheet! {
    pub Narrow<()> {
        base(_t) {
            width: Length::pct(100.0),
            max_width: 760.0,
            flex_direction: FlexDirection::Column,
            gap: 16.0,
        }
    }
}

// Side-by-side on a wide screen, stacked on a phone: children wrap.
stylesheet! {
    pub Split<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            gap: 40.0,
            align_items: AlignItems::FlexStart,
        }
        variant align {
            #[default]
            start(_t) {}
            center(_t) { align_items: AlignItems::Center }
        }
    }
}

stylesheet! {
    pub SplitCol<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 360.0,
            min_width: 0.0,
            flex_direction: FlexDirection::Column,
            gap: 16.0,
        }
        // `wide` takes twice the spare width of its sibling.
        variant weight {
            #[default]
            even(_t) {}
            wide(_t) { flex_grow: 2.0, flex_basis: 480.0 }
        }
    }
}

stylesheet! {
    pub Cards<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            gap: 16.0,
        }
    }
}

stylesheet! {
    pub Card<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 240.0,
            min_width: 0.0,
            flex_direction: FlexDirection::Column,
            gap: 10.0,
            padding: 20.0,
            border_radius: 16.0,
            border_width: 1.0,
            border_color: c(BORDER),
            background: c(WHITE),
        }
    }
}

// A step in a flow (build → host → browser). The top edge carries
// where the step runs.
stylesheet! {
    pub Step<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 210.0,
            min_width: 0.0,
            flex_direction: FlexDirection::Column,
            gap: 8.0,
            padding: 16.0,
            border_radius: 12.0,
            border_left_width: 1.0,
            border_right_width: 1.0,
            border_bottom_width: 1.0,
            border_top_width: 4.0,
            border_color: c(BORDER),
            background: c(WHITE),
        }
        variant place {
            #[default]
            build(_t) { border_top_color: c("#3B6FB6") }
            server(_t) { border_top_color: c("#B4532A") }
            host(_t) { border_top_color: c(OLIVE) }
            client(_t) { border_top_color: c("#2F7D4F") }
        }
    }
}

// ---- Type --------------------------------------------------------------

stylesheet! {
    pub Eyebrow<()> {
        base(_t) {
            font_size: 14.0,
            font_weight: FontWeight::SemiBold,
            color: c(OLIVE),
        }
        variant on {
            #[default]
            light(_t) {}
            dark(_t) { color: c(ACCENT) }
        }
    }
}

stylesheet! {
    pub H1<()> {
        base(_t) {
            font_size: 36.0,
            line_height: 42.0,
            letter_spacing: -0.8,
            font_weight: FontWeight::Bold,
            color: c(INK),
        }
        breakpoint md(_t) {
            font_size: 52.0,
            line_height: 58.0,
            letter_spacing: -1.2,
        }
        variant on {
            #[default]
            light(_t) {}
            dark(_t) { color: c(ON_DARK) }
        }
    }
}

stylesheet! {
    pub H2<()> {
        base(_t) {
            font_size: 26.0,
            line_height: 32.0,
            letter_spacing: -0.4,
            font_weight: FontWeight::Bold,
            color: c(INK),
        }
        breakpoint md(_t) {
            font_size: 32.0,
            line_height: 38.0,
            letter_spacing: -0.6,
        }
    }
}

stylesheet! {
    pub H3<()> {
        base(_t) {
            font_size: 20.0,
            line_height: 26.0,
            font_weight: FontWeight::SemiBold,
            color: c(INK),
        }
    }
}

stylesheet! {
    pub Body<()> {
        base(_t) {
            font_size: 17.0,
            line_height: 27.0,
            color: c(MUTED),
        }
        variant on {
            #[default]
            light(_t) {}
            dark(_t) { color: c(ON_DARK_MUTED) }
        }
    }
}

stylesheet! {
    pub Small<()> {
        base(_t) {
            font_size: 14.0,
            line_height: 21.0,
            color: c(MUTED),
        }
    }
}

stylesheet! {
    pub Label<()> {
        base(_t) {
            font_size: 13.0,
            color: c(SUBTLE),
        }
    }
}

stylesheet! {
    pub Strong<()> {
        base(_t) {
            font_size: 15.0,
            line_height: 22.0,
            font_weight: FontWeight::SemiBold,
            color: c(INK),
        }
    }
}

stylesheet! {
    pub CardNum<()> {
        base(_t) {
            font_family: MONO,
            font_size: 13.0,
            color: c(OLIVE),
        }
    }
}

stylesheet! {
    pub LinkText<()> {
        base(_t) {
            font_size: 16.0,
            font_weight: FontWeight::SemiBold,
        }
        variant on {
            #[default]
            light(_t) { color: c(INK) }
            dark(_t) { color: c(ACCENT) }
        }
    }
}

stylesheet! {
    pub LinkRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            gap: 24.0,
        }
    }
}

// ---- Code and the live counter ----------------------------------------

stylesheet! {
    pub CodePanel<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            gap: 2.0,
            padding: 16.0,
            border_radius: 14.0,
            border_width: 1.0,
            border_color: c("#2A2B30"),
            background: c(CODE_BG),
        }
    }
}

// The code block itself: monospace, with the panel's inset inside the
// scrolling region so long lines scroll with their padding.
stylesheet! {
    pub CodeText<()> {
        base(_t) {
            font_family: MONO,
            font_size: 12.0,
            line_height: 19.0,
            color: c(CODE_INK),
            padding: 16.0,
        }
        breakpoint md(_t) {
            font_size: 14.0,
            line_height: 22.0,
            padding: 20.0,
        }
    }
}

// A bare, outlined icon button floating over a code sample's bottom
// right corner.
stylesheet! {
    pub CopyButton<()> {
        base(_t) {
            position: Position::Absolute,
            // Clear of the horizontal scrollbar under the last line.
            right: 12.0,
            bottom: 20.0,
            width: 32.0,
            height: 32.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border_radius: 8.0,
            border_width: 1.0,
            border_color: c("#4A4B50"),
            cursor: Cursor::Pointer,
        }
    }
}

stylesheet! {
    pub CopyGlyph<()> {
        base(_t) {
            width: 16.0,
            height: 16.0,
        }
    }
}

// A code panel whose block brings its own inset (see `CodeText`).
stylesheet! {
    pub CodeFrame<()> {
        base(_t) {
            border_radius: 14.0,
            border_width: 1.0,
            border_color: c("#2A2B30"),
            background: c(CODE_BG),
            overflow: idealyst::Overflow::Hidden,
            // The copy button positions against the frame.
            position: Position::Relative,
        }
    }
}

stylesheet! {
    pub CodeLine<()> {
        base(_t) {
            font_family: MONO,
            font_size: 12.0,
            line_height: 19.0,
            color: c(CODE_INK),
        }
        breakpoint md(_t) {
            font_size: 14.0,
            line_height: 22.0,
        }
    }
}

stylesheet! {
    pub Command<()> {
        base(_t) {
            align_self: AlignSelf::FlexStart,
            max_width: Length::pct(100.0),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: 12.0,
            padding_vertical: 8.0,
            padding_left: 14.0,
            padding_right: 8.0,
            border_radius: 10.0,
            border_width: 1.0,
            border_color: c("#2A2B30"),
            background: c(CODE_BG),
        }
    }
}

// The copy button at the end of a one-line command.
stylesheet! {
    pub CopyInline<()> {
        base(_t) {
            width: 28.0,
            height: 28.0,
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border_radius: 7.0,
            border_width: 1.0,
            border_color: c("#4A4B50"),
            cursor: Cursor::Pointer,
        }
    }
}

stylesheet! {
    pub CounterCard<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            gap: 16.0,
            padding: 28.0,
            border_radius: 14.0,
            background: c(WHITE),
        }
    }
}

stylesheet! {
    pub CountText<()> {
        base(_t) {
            font_size: 22.0,
            font_weight: FontWeight::SemiBold,
            color: c(INK),
        }
    }
}

stylesheet! {
    pub PrimaryButton<()> {
        base(_t) {
            padding_vertical: 10.0,
            padding_horizontal: 20.0,
            min_height: 44.0,
            align_self: AlignSelf::FlexStart,
            border_radius: 10.0,
            background: c(INK),
            color: c(PAPER),
            font_size: 15.0,
            font_weight: FontWeight::SemiBold,
            cursor: Cursor::Pointer,
        }
        state hovered(_t) { background: c(INK_HOVER) }
        state pressed(_t) { background: c(INK_PRESSED) }
        transitions {
            background: 120ms EaseOut,
        }
    }
}

/// The primary button's fill under the pointer, and while held down.
const INK_HOVER: &str = "#3A3C42";
const INK_PRESSED: &str = "#000000";

// ---- Pickers -----------------------------------------------------------

stylesheet! {
    pub Pills<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            gap: 8.0,
        }
    }
}

stylesheet! {
    pub Pill<()> {
        base(_t) {
            padding_vertical: 10.0,
            padding_horizontal: 16.0,
            min_height: 44.0,
            border_radius: 999.0,
            border_width: 1.0,
            font_size: 15.0,
            font_weight: FontWeight::SemiBold,
        }
        variant active {
            #[default]
            off(_t) {
                background: c(WHITE),
                color: c(INK),
                border_color: c("#CFCFC8"),
            }
            on(_t) {
                background: c(INK),
                color: c(PAPER),
                border_color: c(INK),
            }
        }
    }
}

stylesheet! {
    pub Note<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 300.0,
            min_width: 0.0,
            padding_vertical: 14.0,
            padding_horizontal: 16.0,
            border_radius: 12.0,
            background: c(WHITE),
        }
    }
}

stylesheet! {
    pub Bar<()> {
        base(_t) {
            width: Length::pct(100.0),
            height: 14.0,
            border_radius: 7.0,
            background: c(PANEL),
            overflow: idealyst::Overflow::Hidden,
        }
    }
}

stylesheet! {
    pub ChunkCard<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            gap: 14.0,
            padding: 20.0,
            border_radius: 16.0,
            border_width: 1.0,
            border_color: c(BORDER),
            background: c(WHITE),
        }
    }
}

stylesheet! {
    pub ChunkRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            gap: 6.0,
        }
    }
}

stylesheet! {
    pub ChunkHead<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceBetween,
            gap: 12.0,
        }
    }
}

stylesheet! {
    pub ChunkName<()> {
        base(_t) {
            font_family: MONO,
            font_size: 13.0,
            color: c(OLIVE),
        }
    }
}

stylesheet! {
    pub ChunkState<()> {
        base(_t) {
            font_size: 14.0,
            color: c(MUTED),
        }
    }
}

// The filled part of a download bar. Lengths are illustrative.
stylesheet! {
    pub BarFill<()> {
        base(_t) {
            height: Length::pct(100.0),
            background: c(INK),
        }
        variant size {
            #[default]
            none(_t) { width: Length::pct(0.0) }
            main(_t) { width: Length::pct(62.0) }
            small(_t) { width: Length::pct(14.0) }
            chunk(_t) { width: Length::pct(38.0), background: c("#B39A12") }
        }
        transitions {
            width: 500ms EaseOut,
        }
    }
}

// ---- Platforms menu ----------------------------------------------------

// The top bar's "Platforms" trigger: reads like the other nav links.
stylesheet! {
    pub NavButton<()> {
        base(_t) {
            padding: 0.0,
            background: c("transparent"),
            color: c(ON_DARK_MUTED),
            font_size: 15.0,
            cursor: Cursor::Pointer,
        }
        state hovered(_t) { color: c(ON_DARK) }
        variant active {
            #[default]
            off(_t) {}
            on(_t) {
                color: c(ON_DARK),
                font_weight: FontWeight::SemiBold,
            }
        }
    }
}

// The dropdown under the trigger: one row per platform.
stylesheet! {
    pub MenuPanel<()> {
        base(_t) {
            min_width: 220.0,
            flex_direction: FlexDirection::Column,
            padding: 6.0,
            border_radius: 12.0,
            border_width: 1.0,
            border_color: c("#2A2B30"),
            background: c("#1B1C21"),
        }
    }
}

stylesheet! {
    pub MenuItem<()> {
        base(_t) {
            padding_vertical: 9.0,
            padding_horizontal: 12.0,
            border_radius: 8.0,
        }
        variant active {
            #[default]
            off(_t) {}
            on(_t) { background: c("#2A2B30") }
        }
    }
}

// ---- Platform pages ----------------------------------------------------

// What each primitive becomes on a platform: name on the left, the
// native view on the right.
stylesheet! {
    pub ViewTable<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            border_radius: 14.0,
            border_width: 1.0,
            border_color: c(BORDER),
            background: c(WHITE),
            overflow: idealyst::Overflow::Hidden,
        }
    }
}

stylesheet! {
    pub ViewRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: 16.0,
            row_gap: 4.0,
            padding_vertical: 12.0,
            padding_horizontal: 16.0,
            border_top_width: 1.0,
            border_color: c(BORDER),
        }
        variant first {
            #[default]
            no(_t) {}
            yes(_t) { border_top_width: 0.0 }
        }
    }
}

stylesheet! {
    pub ViewName<()> {
        base(_t) {
            width: 160.0,
            font_family: MONO,
            font_size: 14.0,
            color: c(INK),
        }
    }
}

stylesheet! {
    pub ViewNative<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 200.0,
            min_width: 0.0,
            font_size: 15.0,
            line_height: 22.0,
            color: c(MUTED),
        }
    }
}

// A topic list: the topic on the left, what to know on the right, a
// rule between rows. Stacks on a phone.
stylesheet! {
    pub TopicList<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            border_bottom_width: 1.0,
            border_color: c(BORDER),
        }
    }
}

stylesheet! {
    pub TopicRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            column_gap: 32.0,
            row_gap: 6.0,
            padding_vertical: 18.0,
            border_top_width: 1.0,
            border_color: c(BORDER),
        }
    }
}

stylesheet! {
    pub TopicHead<()> {
        base(_t) {
            flex_grow: 0.0,
            flex_shrink: 0.0,
            flex_basis: 260.0,
            font_size: 16.0,
            line_height: 24.0,
            font_weight: FontWeight::SemiBold,
            color: c(INK),
        }
    }
}

stylesheet! {
    pub TopicBody<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: 320.0,
            min_width: 0.0,
            font_size: 16.0,
            line_height: 25.0,
            color: c(MUTED),
        }
    }
}

// The build as a row of tools joined by arrows; wraps on a phone.
stylesheet! {
    pub Pipeline<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            gap: 10.0,
        }
    }
}

stylesheet! {
    pub PipeStep<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            gap: 4.0,
            padding_vertical: 12.0,
            padding_horizontal: 14.0,
            border_radius: 10.0,
            background: c(CODE_BG),
        }
        variant last {
            #[default]
            no(_t) {}
            yes(_t) { background: c(OLIVE) }
        }
    }
}

stylesheet! {
    pub PipeTool<()> {
        base(_t) {
            font_family: MONO,
            font_size: 14.0,
            color: c(ON_DARK),
        }
    }
}

stylesheet! {
    pub PipeWhat<()> {
        base(_t) {
            font_size: 13.0,
            color: c(ON_DARK_MUTED),
        }
    }
}

stylesheet! {
    pub PipeArrow<()> {
        base(_t) {
            font_size: 18.0,
            color: c(SUBTLE),
        }
    }
}

// A command and what it does, one per row.
stylesheet! {
    pub CommandRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            gap: 8.0,
            padding_vertical: 16.0,
            border_top_width: 1.0,
            border_color: c(BORDER),
        }
    }
}

// "Not there yet": a plain list with a dash per line.
stylesheet! {
    pub GapRow<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            gap: 12.0,
        }
    }
}

stylesheet! {
    pub GapMark<()> {
        base(_t) {
            font_size: 16.0,
            line_height: 25.0,
            color: c(SUBTLE),
        }
    }
}
