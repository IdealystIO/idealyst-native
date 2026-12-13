//! The test leg: records what the platform would be told.

// The readers serve the host-mock tests, which don't build for wasm.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::cell::RefCell;

use std::cell::Cell;

use crate::{Attention, Badge, Capability, Icon};

runtime_tls::thread_local! {
    static BADGES: RefCell<Vec<Option<Badge>>> = const { RefCell::new(Vec::new()) };
    static ICONS: RefCell<Vec<Option<Icon>>> = const { RefCell::new(Vec::new()) };
    static BADGE_IMAGES: RefCell<Vec<Option<Icon>>> = const { RefCell::new(Vec::new()) };
    static PROGRESS: RefCell<Vec<Option<f32>>> = const { RefCell::new(Vec::new()) };
    static ATTENTION: RefCell<Vec<Attention>> = const { RefCell::new(Vec::new()) };
    static FOCUSED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn set_progress(fraction: Option<f32>) {
    PROGRESS.with(|p| p.borrow_mut().push(fraction));
}

pub(crate) fn progress() -> Vec<Option<f32>> {
    PROGRESS.with(|p| p.borrow().clone())
}

pub(crate) fn request_attention(kind: Attention) {
    ATTENTION.with(|a| a.borrow_mut().push(kind));
}

pub(crate) fn attention() -> Vec<Attention> {
    ATTENTION.with(|a| a.borrow().clone())
}

pub(crate) fn is_focused() -> bool {
    FOCUSED.with(Cell::get)
}

pub(crate) fn set_focused(focused: bool) {
    FOCUSED.with(|f| f.set(focused));
}

pub(crate) fn set_badge_image(image: Option<Icon>) {
    BADGE_IMAGES.with(|i| i.borrow_mut().push(image));
}

pub(crate) fn badge_images() -> Vec<Option<Icon>> {
    BADGE_IMAGES.with(|i| i.borrow().clone())
}

pub(crate) fn set_badge(badge: Option<Badge>) {
    BADGES.with(|b| b.borrow_mut().push(badge));
}

pub(crate) fn set_icon(icon: Option<&Icon>) {
    ICONS.with(|i| i.borrow_mut().push(icon.cloned()));
}

pub(crate) fn supports(_capability: Capability) -> bool {
    true
}

pub(crate) fn badges() -> Vec<Option<Badge>> {
    BADGES.with(|b| b.borrow().clone())
}

pub(crate) fn icons() -> Vec<Option<Icon>> {
    ICONS.with(|i| i.borrow().clone())
}

pub(crate) fn reset() {
    BADGES.with(|b| b.borrow_mut().clear());
    ICONS.with(|i| i.borrow_mut().clear());
    BADGE_IMAGES.with(|i| i.borrow_mut().clear());
    PROGRESS.with(|p| p.borrow_mut().clear());
    ATTENTION.with(|a| a.borrow_mut().clear());
    FOCUSED.with(|f| f.set(false));
}
