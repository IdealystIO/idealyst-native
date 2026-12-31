use charts::{datum, Color, Datum};
use idea_ui::IdeaThemeRef;
use idealyst::{component, component_styles, ui, Children, Element};
use idealyst::{Length, PointerEvents, Position};

// These four stay apart for color-blind readers, on white and on black.
pub const BLUE: Color = Color::rgb(0x33, 0x8c, 0xed);
pub const ORANGE: Color = Color::rgb(0xe7, 0x66, 0x24);
pub const GREEN: Color = Color::rgb(0x00, 0xa8, 0x88);
pub const YELLOW: Color = Color::rgb(0xd2, 0x8e, 0x05);

// See-through, for a fill behind data.
pub const FAINT_BLUE: Color = Color::rgba(0x33, 0x8c, 0xed, 40);
pub const FAINT_GREEN: Color = Color::rgba(0x00, 0xa8, 0x88, 40);

/// One point per value, evenly spaced from x = 0.
pub fn points(values: &[f64]) -> Vec<Datum> {
    values.iter().enumerate().map(|(x, y)| datum(x as f64, *y)).collect()
}

/// The box a chart fills. It has a height, so the chart has one too.
#[component]
pub fn Plot(children: Children) -> Element {
    // These examples load late on web, and bring their renderer with them.
    #[cfg(target_arch = "wasm32")]
    canvas_native::register_from_chunk();

    ui! {
        view(style = PlotStyles::plot()) { children }
    }
}

// idealyst-lint-disable-file theme-only -- a chart's size has no theme token
component_styles! {
    pub Plot<IdeaThemeRef> {
        slot plot {
            base(_t) {
                position: Position::Relative,
                width: Length::pct(100.0),
                height: 240.0,
            }
        }
        slot spark {
            base(_t) { width: 160.0, height: 40.0 }
        }
        slot tip {
            base(t) {
                position: Position::Absolute,
                width: 128.0,
                padding: t.spacing.sm(),
                border_radius: t.radius.md(),
                background: t.color.text(),
                // Or the bubble would end the hover that opened it.
                pointer_events: PointerEvents::None,
            }
        }
        slot tip_text {
            base(t) { color: t.color.background() }
        }
    }
}
