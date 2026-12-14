//! Plugin points an app offers its plugins (`tests/points.rs`).

use runtime_core::{plugin_point, ReadSignal, Remote, Signal};

/// A value type crossing by value inside a point's props.
#[derive(Clone, Debug, PartialEq, Remote)]
pub struct Head {
    pub id: String,
    pub title: String,
}

/// A tab in a preview pane: a value copied at mount, a signal read live, and
/// a signal the plugin writes.
#[plugin_point]
pub fn Tab(head: Head, title: ReadSignal<String>, picks: Signal<i64>);

/// A point whose parameters differ between the app and the plugin, as when
/// a plugin was built against an older version of the point: the plugin's
/// build (`idealyst_stream_guest`) has no `extra`.
#[cfg(idealyst_stream_guest)]
#[plugin_point]
pub fn Changed(title: String);
/// A point whose parameters differ between the app and the plugin (see the
/// bundle build's version).
#[cfg(not(idealyst_stream_guest))]
#[plugin_point]
pub fn Changed(title: String, extra: i64);

/// A point the tests' app never offers.
#[plugin_point]
pub fn Unoffered(title: String);

/// Context the app offers its plugins: `Panel`'s implementation reads it
/// with `inject`, which reaches the app through the component table on web.
#[derive(Clone, Debug, PartialEq, Remote)]
pub struct Accent {
    pub name: String,
}

/// A panel built from the app's idea-ui components: the point the
/// host-winit and web twins (`stream-spike-web`) mount, the same bundle on
/// both. Not offered by `tests/points.rs`, so its listings don't change.
#[plugin_point]
pub fn Panel(title: String);
