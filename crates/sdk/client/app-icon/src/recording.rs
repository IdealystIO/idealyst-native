//! The test leg: records what the platform would be told.

// The readers serve the host-mock tests, which don't build for wasm.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::cell::RefCell;

use crate::{Badge, Capability, Icon};

runtime_tls::thread_local! {
    static BADGES: RefCell<Vec<Option<Badge>>> = const { RefCell::new(Vec::new()) };
    static ICONS: RefCell<Vec<Option<Icon>>> = const { RefCell::new(Vec::new()) };
    static BADGE_IMAGES: RefCell<Vec<Option<Icon>>> = const { RefCell::new(Vec::new()) };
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
}
