//! The test leg: records what the platform would be told.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use runtime_shared::color::Rgba;

use crate::policy::{insets_over_content, Limits, WindowState};
use crate::{Backdrop, Capability, Frame, Insets, SystemButtonPlacement};

/// One call the platform got.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Told {
    Title(String),
    Edited(bool),
    Represented(Option<PathBuf>),
    Limits(Limits),
    Resizable(bool),
    OnTop(bool),
    Minimize,
    Maximize,
    Restore,
    Frame(Frame),
    Drag(f32, f32),
    Backdrop(Backdrop),
    Close,
    Placement(Option<SystemButtonPlacement>),
    TitleBarColor(Option<Rgba>),
}

runtime_tls::thread_local! {
    static TOLD: RefCell<Vec<Told>> = const { RefCell::new(Vec::new()) };
    /// What `watch` finds the window in.
    static WINDOW_STATE: Cell<Option<WindowState>> = const { Cell::new(None) };
    /// What a moved button corner and the frame give, like the macOS leg.
    static FRAME: Cell<Frame> = const { Cell::new(Frame::Standard) };
    static PLACEMENT: Cell<Option<SystemButtonPlacement>> = const { Cell::new(None) };
}

fn tell(t: Told) {
    TOLD.with(|c| c.borrow_mut().push(t));
}

pub(crate) fn set_title(title: &str) {
    tell(Told::Title(title.to_string()));
}

pub(crate) fn set_edited(edited: bool) {
    tell(Told::Edited(edited));
}

pub(crate) fn set_represented_file(path: Option<&Path>) {
    tell(Told::Represented(path.map(Path::to_path_buf)));
}

pub(crate) fn set_size_limits(limits: Limits) {
    tell(Told::Limits(limits));
}

pub(crate) fn set_resizable(on: bool) {
    tell(Told::Resizable(on));
}

pub(crate) fn set_always_on_top(on: bool) {
    tell(Told::OnTop(on));
}

pub(crate) fn minimize() {
    tell(Told::Minimize);
}

pub(crate) fn maximize() {
    tell(Told::Maximize);
}

pub(crate) fn restore() {
    tell(Told::Restore);
}

/// The insets a hidden title bar reports here: a stand-in for the traffic
/// lights' corner.
pub(crate) const HIDDEN_TITLE_BAR_INSETS: Insets = Insets { top: 28.0, right: 0.0, bottom: 0.0, left: 78.0 };

/// The buttons' corner: the stand-in, or the bar a placement centres them
/// in and its leading margin plus the stand-in's button row.
fn corner() -> Insets {
    let fullscreen = WINDOW_STATE.with(Cell::get).is_some_and(|s| s.fullscreen);
    let measured = match PLACEMENT.with(Cell::get) {
        None => HIDDEN_TITLE_BAR_INSETS,
        Some(p) => Insets {
            top: p.bar_height,
            left: p.leading.unwrap_or(BUTTON_MARGIN) + BUTTON_ROW + BUTTON_MARGIN,
            ..Insets::default()
        },
    };
    insets_over_content(FRAME.with(Cell::get), fullscreen, measured)
}

/// The stand-in's margin before the first button and the width of the row.
const BUTTON_MARGIN: f32 = 8.0;
const BUTTON_ROW: f32 = 62.0;

pub(crate) fn set_frame(frame: Frame) -> Insets {
    tell(Told::Frame(frame));
    FRAME.with(|f| f.set(frame));
    corner()
}

pub(crate) fn set_system_button_placement(placement: Option<SystemButtonPlacement>) -> Insets {
    tell(Told::Placement(placement));
    PLACEMENT.with(|p| p.set(placement));
    corner()
}

pub(crate) fn set_title_bar_color(color: Option<Rgba>) {
    tell(Told::TitleBarColor(color));
}

pub(crate) fn close() {
    tell(Told::Close);
}

pub(crate) fn watch() -> Option<WindowState> {
    WINDOW_STATE.with(Cell::get)
}

/// The window changes state, as a system notification would say: the next
/// `watch` finds it so, and the crate hears it now.
pub(crate) fn system_reports(state: WindowState) {
    WINDOW_STATE.with(|s| s.set(Some(state)));
    crate::report_state(state);
    crate::report_insets(corner());
}

pub(crate) fn begin_drag(x: f32, y: f32) -> bool {
    tell(Told::Drag(x, y));
    true
}

pub(crate) fn set_backdrop(backdrop: Backdrop) {
    tell(Told::Backdrop(backdrop));
}

pub(crate) fn supports(_capability: Capability) -> bool {
    true
}

pub(crate) fn told() -> Vec<Told> {
    TOLD.with(|c| c.borrow().clone())
}

pub(crate) fn reset() {
    TOLD.with(|c| c.borrow_mut().clear());
    WINDOW_STATE.with(|s| s.set(None));
    FRAME.with(|f| f.set(Frame::Standard));
    PLACEMENT.with(|p| p.set(None));
}
