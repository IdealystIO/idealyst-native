//! A target with no app icon to change: Android, Linux, the terminal, ESP.

use crate::{Badge, Capability, Icon};

pub(crate) fn set_badge(_badge: Option<Badge>) {}

pub(crate) fn set_icon(_icon: Option<&Icon>) {}

pub(crate) fn set_badge_image(_image: Option<Icon>) {}

pub(crate) fn supports(_capability: Capability) -> bool {
    false
}
