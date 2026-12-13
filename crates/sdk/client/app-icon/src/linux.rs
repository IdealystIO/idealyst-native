//! Linux: the launcher's count and progress, through
//! `com.canonical.Unity.LauncherEntry`. The app emits an `Update` signal on
//! the session bus naming its `.desktop` file; docks that read it (KDE's task
//! manager, Plank, Dash to Dock) draw the count and the bar on its icon.
//! Stock GNOME reads none, and a reader owns no bus name, so its presence
//! can't be asked: `is_supported` answers for the bus and the app id only.
//!
//! The app id is the running `GApplication`'s (the GTK host sets it), so the
//! `.desktop` file is `<app id>.desktop`, as the desktop-entry spec names it.
//! No dot (the protocol has counts only), no runtime icon (GTK4 takes icons
//! from the theme by name), no attention (GTK4 has no urgency hint).

use std::cell::RefCell;

use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;

use crate::{Attention, Badge, Capability, Icon};

/// The protocol's interface and signal.
const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";
const SIGNAL: &str = "Update";
/// Unity's own object path for an entry; the path carries no meaning to a
/// reader, which matches on the interface and the app URI.
const PATH: &str = "/com/canonical/unity/launcherentry/idealyst";

runtime_tls::thread_local! {
    /// The session bus, connected once (`None` inside: no bus).
    static BUS: RefCell<Option<Option<gio::DBusConnection>>> = const { RefCell::new(None) };
}

fn bus() -> Option<gio::DBusConnection> {
    BUS.with(|b| {
        b.borrow_mut()
            .get_or_insert_with(|| gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).ok())
            .clone()
    })
}

/// `application://<app id>.desktop`, the entry a reader matches.
fn app_uri() -> Option<String> {
    let id = gio::Application::default()?.application_id()?;
    Some(format!("application://{id}.desktop"))
}

/// Emit an `Update` with `props` (`a{sv}`); the others keep their values.
fn update(props: &[(&str, glib::Variant)]) {
    let (Some(bus), Some(uri)) = (bus(), app_uri()) else { return };
    let dict = glib::VariantDict::new(None);
    for (key, value) in props {
        dict.insert_value(key, value);
    }
    let params = glib::Variant::tuple_from_iter([uri.to_variant(), dict.end()]);
    if let Err(e) = bus.emit_signal(None, PATH, INTERFACE, SIGNAL, Some(&params)) {
        runtime_shared::logging::log(
            runtime_shared::logging::LogLevel::Warn,
            &format!("app_icon: the launcher update failed ({e})"),
        );
    }
}

/// The count only: a dot has no form in the protocol (`supports(BadgeDot)`
/// is false), so it shows no badge.
pub(crate) fn set_badge(badge: Option<Badge>) {
    let count = match badge {
        Some(Badge::Count(n)) => Some(i64::from(n)),
        None | Some(Badge::Dot) => None,
    };
    update(&[
        ("count", count.unwrap_or(0).to_variant()),
        ("count-visible", count.is_some().to_variant()),
    ]);
}

pub(crate) fn set_progress(fraction: Option<f32>) {
    update(&[
        ("progress", f64::from(fraction.unwrap_or(0.0)).to_variant()),
        ("progress-visible", fraction.is_some().to_variant()),
    ]);
}

pub(crate) fn set_icon(_icon: Option<&Icon>) {}

pub(crate) fn set_badge_image(_image: Option<Icon>) {}

pub(crate) fn request_attention(_kind: Attention) {}

pub(crate) fn is_focused() -> bool {
    false
}

pub(crate) fn supports(capability: Capability) -> bool {
    match capability {
        Capability::Badge | Capability::Progress => bus().is_some() && app_uri().is_some(),
        _ => false,
    }
}
