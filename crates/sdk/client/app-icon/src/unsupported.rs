//! A target with no app icon to change: Android, Linux, the terminal, ESP.

use crate::{Attention, Badge, Capability, Icon};

pub(crate) fn set_badge(_badge: Option<Badge>) {}

pub(crate) fn set_icon(_icon: Option<&Icon>) {}

pub(crate) fn set_badge_image(_image: Option<Icon>) {}

pub(crate) fn supports(_capability: Capability) -> bool {
    false
}

/// No progress bar on the icon here.
pub(crate) fn set_progress(_fraction: Option<f32>) {}

/// Nothing to ask the reader's attention with here.
pub(crate) fn request_attention(_kind: Attention) {}

pub(crate) fn is_focused() -> bool {
    false
}
