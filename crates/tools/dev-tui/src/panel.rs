//! The panel's components: an idealyst app on the framework's own
//! terminal backend.
//!
//! They render a [`crate::view::Screen`] — the layout is decided there,
//! as lines — so a component here is only structure and colour. Styles
//! are in terminal cells (the panel runs at one layout pixel per cell);
//! colour is the only styling a line carries, and only where it says
//! something: busy, landed, failed, secondary.

use std::rc::Rc;

use runtime_core::{component, raf_loop_scoped, stylesheet, ui, Element, FlexDirection, Length, ReadSignal};

pub use crate::lines::*;
use crate::view::Row;

stylesheet! {
    pub RowLayout<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
        }
    }
}

// The rows and saves, beside the robot column: they take what it leaves.
stylesheet! {
    pub BuildColumn<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
        }
    }
}

// The robot column: a fixed width at the right edge, so its rule stays put
// as apps come and go.
stylesheet! {
    pub RobotColumn<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            width: Length::Px(crate::view::ROBOT_COL as f32),
        }
    }
}

// A target's name. Its column's width is the view's padding, carried as
// the status's leading gap (see `TargetRow`), so a full-stack session's
// long server name widens every row's column alike.
stylesheet! {
    pub NameColumn<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_shrink: 0.0,
        }
    }
}

/// The whole panel. Every block is a keyed list of lines, keyed by what
/// the line says, so a line that changes is rebuilt and one that does not
/// stays put; `on_frame`, when given, runs every frame (the live panel
/// drains the session's events there — tests drive it by hand instead).
///
/// With a Robot relay, the robot block sits `beside` the rows and saves on
/// a wide terminal and under them on a narrow one.
#[component]
pub fn Panel(
    header: ReadSignal<Line>,
    rows: ReadSignal<Vec<Row>>,
    history: ReadSignal<Vec<Line>>,
    robot: ReadSignal<Vec<Line>>,
    beside: ReadSignal<bool>,
    error: ReadSignal<Vec<Line>>,
    log: ReadSignal<Vec<Line>>,
    footer: ReadSignal<Line>,
    #[prop(static)] on_frame: Option<Rc<dyn Fn()>>,
) -> Element {
    if let Some(frame) = on_frame {
        raf_loop_scoped(move || frame());
    }
    ui! {
        view(style = Frame()) {
            // Single-spaced text: nothing for the terminal to collapse.
            text { move || header.get().text }
            text { " " }
            if beside.get() {
                view(style = RowLayout()) {
                    view(style = BuildColumn()) {
                        BuildBlock(rows = rows, history = history)
                    }
                    view(style = RobotColumn()) {
                        Lines(lines = robot)
                    }
                }
            } else {
                BuildBlock(rows = rows, history = history)
                Lines(lines = robot)
            }
            Lines(lines = error)
            Lines(lines = log)
            view(style = Fill()) {}
            text(style = Ink().tone(InkTone::Muted)) { move || footer.get().text }
        }
    }
}

/// The targets' rows, then the saves.
#[component]
pub fn BuildBlock(rows: ReadSignal<Vec<Row>>, history: ReadSignal<Vec<Line>>) -> Element {
    let saves = Line { text: "  saves".into(), tone: Tone::Muted, key: String::new() };
    ui! {
        for row in rows, key = row.key.clone() {
            TargetRow(row = row.clone())
        }
        text { " " }
        Words(line = saves)
        Lines(lines = history)
    }
}

/// One target: its name, then its state in its state's colour.
#[component]
pub fn TargetRow(row: Row) -> Element {
    let row = row.get();
    // The name as the view padded it: its trailing spaces become the
    // status's leading gap (`Words` carries spacing as margins), so the
    // statuses line up at whatever width the view chose.
    let trimmed = row.name.trim_end();
    let gap = row.name.chars().count() - trimmed.chars().count();
    let name = Line { text: format!("  {trimmed}"), tone: Tone::Muted, key: String::new() };
    let status =
        Line { text: format!("{}{}", " ".repeat(gap), row.status), tone: row.tone, key: String::new() };
    ui! {
        view(style = RowLayout()) {
            view(style = NameColumn()) {
                Words(line = name)
            }
            Words(line = status)
        }
    }
}
