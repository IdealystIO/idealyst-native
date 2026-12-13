//! The test leg: records what the platform would be told.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use crate::policy::Limits;
use crate::{Backdrop, Capability, Frame, Insets};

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
}

runtime_tls::thread_local! {
    static TOLD: RefCell<Vec<Told>> = const { RefCell::new(Vec::new()) };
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

pub(crate) fn set_frame(frame: Frame) -> Insets {
    tell(Told::Frame(frame));
    match frame {
        Frame::HiddenTitleBar => HIDDEN_TITLE_BAR_INSETS,
        Frame::Standard | Frame::Frameless => Insets::default(),
    }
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
}
