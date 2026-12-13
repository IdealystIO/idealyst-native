//! The test leg: records what the platform would be told.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use crate::policy::Limits;
use crate::Capability;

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

pub(crate) fn supports(_capability: Capability) -> bool {
    true
}

pub(crate) fn told() -> Vec<Told> {
    TOLD.with(|c| c.borrow().clone())
}

pub(crate) fn reset() {
    TOLD.with(|c| c.borrow_mut().clear());
}
