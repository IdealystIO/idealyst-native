//! The test panel's components. [`super::view`] decides what is where; these
//! only draw it.

use std::rc::Rc;

use runtime_core::{component, raf_loop_scoped, stylesheet, ui, Element, FlexDirection, Length, ReadSignal};

use super::model::BoxState;
use super::view::{GridBox, GridRow};
use crate::brand;
use crate::lines::{Fill, Frame, Line, Lines, Tone, Words};
use crate::panel::RowLayout;

// A box: three cells, filled once its test ran.
stylesheet! {
    pub BoxFill<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_shrink: 0.0,
            width: Length::Px(3.0),
        }
        variant fill {
            #[default]
            none(_t) {}
            running(_t) {
                background: brand::busy(),
            }
            passed(_t) {
                background: brand::ok(),
            }
            failed(_t) {
                background: brand::error(),
            }
        }
        override margin_left: f32
    }
}

// The glyph in a box, placed by margin: `text` drops leading spaces.
stylesheet! {
    pub BoxInk<()> {
        base(_t) {}
        variant ink {
            #[default]
            plain(_t) {}
            on_fill(_t) {
                color: brand::on_fill(),
            }
            faint(_t) {
                color: brand::muted(),
            }
        }
        override margin_left: f32
    }
}

fn paint(state: Option<BoxState>) -> (BoxFillFill, BoxInkInk) {
    match state {
        Some(BoxState::Running) => (BoxFillFill::Running, BoxInkInk::OnFill),
        Some(BoxState::Passed) => (BoxFillFill::Passed, BoxInkInk::OnFill),
        Some(BoxState::Failed | BoxState::Error) => (BoxFillFill::Failed, BoxInkInk::OnFill),
        Some(BoxState::Waiting | BoxState::Skipped | BoxState::NotApplicable) => {
            (BoxFillFill::None, BoxInkInk::Faint)
        }
        None => (BoxFillFill::None, BoxInkInk::Plain),
    }
}

/// One box. At the cursor its two spaces are brackets.
#[component]
pub fn TestBox(cell: GridBox) -> Element {
    let cell = cell.get();
    let (fill, ink) = paint(cell.paint);
    let (content, indent) = match cell.cursor {
        Some((open, close)) => (format!("{open}{}{close}", cell.glyph), 0.0),
        None => (cell.glyph.to_string(), 1.0),
    };
    ui! {
        view(style = BoxFill().fill(fill).margin_left(cell.lead as f32)) {
            text(style = BoxInk().ink(ink).margin_left(indent)) { content }
        }
    }
}

/// One test: its name, then its boxes.
#[component]
pub fn GridLine(row: GridRow) -> Element {
    let row = row.get();
    let name = Line { text: row.name.clone(), tone: Tone::Normal, key: String::new() };
    let boxes = row.boxes.clone();
    ui! {
        view(style = RowLayout()) {
            Words(line = name)
            for cell in boxes {
                TestBox(cell = cell)
            }
        }
    }
}

/// The whole panel, a keyed list per block. `on_frame`, when given, runs
/// every frame.
#[component]
pub fn TestPanel(
    header: ReadSignal<Vec<Line>>,
    progress: ReadSignal<Vec<Line>>,
    workers: ReadSignal<Vec<Line>>,
    headings: ReadSignal<Vec<Line>>,
    rows: ReadSignal<Vec<GridRow>>,
    message: ReadSignal<Vec<Line>>,
    position: ReadSignal<Vec<Line>>,
    detail: ReadSignal<Vec<Line>>,
    log: ReadSignal<Vec<Line>>,
    footer: ReadSignal<Vec<Line>>,
    #[prop(static)] on_frame: Option<Rc<dyn Fn()>>,
) -> Element {
    if let Some(frame) = on_frame {
        raf_loop_scoped(move || frame());
    }
    ui! {
        view(style = Frame()) {
            Lines(lines = header)
            Lines(lines = progress)
            text { " " }
            if !workers.get().is_empty() {
                Lines(lines = workers)
                text { " " }
            }
            Lines(lines = headings)
            for row in rows, key = row.key.clone() {
                GridLine(row = row.clone())
            }
            Lines(lines = message)
            Lines(lines = position)
            text { " " }
            Lines(lines = detail)
            Lines(lines = log)
            view(style = Fill()) {}
            Lines(lines = footer)
        }
    }
}
