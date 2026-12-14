//! Cross-platform **device geolocation** — the device's raw position, as a
//! one-shot fix or a continuous stream of updates.
//!
//! The smallest useful abstraction over each platform's location stack:
//! [`current`] requests permission (through the `permissions` SDK) and
//! resolves a single [`Position`]; [`watch`] streams positions into a
//! callback until the returned [`LocationWatch`] guard is dropped. No
//! geocoding, no map rendering, no reactive `Signal` bindings, no background
//! tracking — those are deliberately separate, higher-level layers. This
//! crate just establishes the position feed.
//!
//! ```ignore
//! use location::{current, watch};
//!
//! # async fn demo() -> Result<(), location::LocationError> {
//! // One fix (prompts for permission if needed).
//! let here = current().await?;
//! println!("{}, {} (±{} m)", here.latitude, here.longitude, here.accuracy_m);
//!
//! // Continuous updates — keep the guard alive while you want them.
//! let watch = watch(|pos| {
//!     println!("moved to {}, {}", pos.latitude, pos.longitude);
//! });
//! // ... later ...
//! drop(watch); // stops updates
//! # Ok(())
//! # }
//! ```
//!
//! # Architecture
//!
//! The platform-agnostic surface ([`Position`], [`LocationError`],
//! [`LocationWatch`], [`current`], [`watch`]) lives here. Exactly one
//! cfg-gated backend module is compiled per target and supplies the `imp`
//! module the public API delegates to:
//!
//! - **web (wasm32)** — `navigator.geolocation` (`getCurrentPosition` /
//!   `watchPosition` / `clearWatch`).
//! - **iOS / macOS / tvOS** — `CLLocationManager` with a
//!   `CLLocationManagerDelegate` (objc2).
//! - **Android** — the framework `LocationManager` through a Kotlin
//!   `LocationListener` shim; works with no Activity.
//! - **Linux (desktop)** — GeoClue2 over D-Bus (`org.freedesktop.GeoClue2`)
//!   via `zbus`: `Manager.GetClient` → set `DesktopId` → `Start` → the
//!   client's `LocationUpdated` signal.
//! - **Windows** — WinRT `Windows.Devices.Geolocation` (`Geolocator`).
//!
//! Every other target gets a stub that reports
//! [`LocationError::NotSupported`].
//!
//! # Permissions
//!
//! The location-permission **grant** goes through the `permissions` SDK —
//! [`current`] requests [`Permission::LocationWhenInUse`] before reading a
//! fix and returns [`LocationError::NotAuthorized`] if denied. Only the
//! position-**data** APIs are called here directly. The app must declare the
//! platform usage-description / manifest entries (see the README); the CLI
//! injects them from this crate's `capabilities = ["location"]`.

#![deny(missing_docs)]


/// Compile-checked usage recipes (docs / MCP catalog). Present only under
/// this crate's `catalog` feature, which also turns on the async driver
/// they spawn on: `runtime-core`'s `catalog` on its own (a docs build, or
/// any dev build) compiles `recipe!` bodies but brings no driver.
#[cfg(feature = "catalog")]
pub mod recipes;

use permissions::{request, Permission};

// ---------------------------------------------------------------------------
// async bridge for the callback / delegate native APIs (Apple's delegate,
// the web `getCurrentPosition` success/error closures). A single-value
// channel from "called on a later run-loop turn" to our `async fn`.
// ---------------------------------------------------------------------------
mod oneshot;

// What the Android shim's answers mean. Platform-free, so host tests cover it.
#[cfg(any(test, all(not(target_arch = "wasm32"), target_os = "android")))]
mod android_fix;

// ---------------------------------------------------------------------------
// Public types.
// ---------------------------------------------------------------------------

/// A single device position fix.
///
/// `latitude` / `longitude` are WGS-84 degrees; `accuracy_m` is the radius of
/// 68 % confidence in metres (always present). The remaining fields are
/// `None` where the platform / hardware didn't supply them on this fix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Latitude in WGS-84 degrees, north-positive.
    pub latitude: f64,
    /// Longitude in WGS-84 degrees, east-positive.
    pub longitude: f64,
    /// Horizontal accuracy: radius of 68 % confidence, in metres.
    pub accuracy_m: f64,
    /// Altitude in metres above the WGS-84 ellipsoid, if available.
    pub altitude: Option<f64>,
    /// Heading (course) in degrees clockwise from true north (`0..360`), if
    /// available — typically only while moving.
    pub heading: Option<f64>,
    /// Ground speed in metres per second, if available.
    pub speed: Option<f64>,
    /// When the fix was made, in milliseconds since the Unix epoch. Compare it
    /// with the current time to tell a fresh fix from a remembered one, which
    /// [`current`] falls back to on Android.
    pub timestamp_ms: f64,
}

/// Why a location request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LocationError {
    /// The user denied (or hasn't granted) the location permission. Re-prompt
    /// or send the user to OS settings; the position isn't readable until
    /// granted.
    NotAuthorized,
    /// Location is switched off for the whole device. Nothing the app does
    /// helps until it is on again (Settings; on a managed Android device,
    /// `device_admin::set_location_enabled`). Told apart on Android, iOS and
    /// macOS; elsewhere it reads as [`NotAuthorized`](Self::NotAuthorized) or
    /// [`Unavailable`](Self::Unavailable).
    ServicesOff,
    /// Location services produced no fix — no signal, a timeout, or a
    /// transient hardware error. The string carries the platform detail.
    Unavailable(String),
    /// This target has no geolocation backend (desktop host, the test runner).
    NotSupported,
}

impl std::fmt::Display for LocationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LocationError::NotAuthorized => write!(f, "location permission not granted"),
            LocationError::ServicesOff => write!(f, "location is off"),
            LocationError::Unavailable(msg) => write!(f, "location unavailable: {msg}"),
            LocationError::NotSupported => {
                write!(f, "location not supported on this platform")
            }
        }
    }
}

impl std::error::Error for LocationError {}

// ---------------------------------------------------------------------------
// The watch callback bound.
//
// The native (Apple) delegate and the Android listener fire on a run-loop /
// JNI thread, so the callback must be `Send` there. The web backend runs it
// on the single wasm thread inside a JS closure holding non-`Send` JS values,
// so `Send` is both unnecessary and unsatisfiable. One cfg'd marker trait
// keeps the public `watch` signature identical on every target.
// ---------------------------------------------------------------------------

/// The bound a [`watch`] callback must satisfy. Implemented automatically for
/// any matching closure — pass a `|pos| { .. }` closure; you never write
/// `impl PositionCallback` yourself.
///
/// `Send` on native/Android (the callback runs on the location thread), not
/// on web (it runs on the main thread). The closure is `Fn` (callable
/// repeatedly): a self-re-dispatching native callback must not require
/// `FnMut`.
#[cfg(not(target_arch = "wasm32"))]
pub trait PositionCallback: Fn(Position) + Send + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Fn(Position) + Send + 'static> PositionCallback for T {}

/// See the non-wasm definition; on web the `Send` bound is dropped.
#[cfg(target_arch = "wasm32")]
pub trait PositionCallback: Fn(Position) + 'static {}
#[cfg(target_arch = "wasm32")]
impl<T: Fn(Position) + 'static> PositionCallback for T {}

/// The boxed form backends receive. Mirrors [`PositionCallback`]'s cfg'd
/// `Send`-ness.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type BoxedCallback = Box<dyn Fn(Position) + Send + 'static>;
#[cfg(target_arch = "wasm32")]
pub(crate) type BoxedCallback = Box<dyn Fn(Position) + 'static>;

// ---------------------------------------------------------------------------
// Backend selector. Exactly one `imp` compiles per target; each supplies
// `current_fix()`, `services_off()` (whether the platform says Location is
// off for the device), `start_watch()`, and a `WatchHandle` whose `Drop` stops
// updates. The fallback stub (any other target) reports `NotSupported`.
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
#[path = "web.rs"]
mod imp;

#[cfg(all(
    not(target_arch = "wasm32"),
    any(target_os = "ios", target_os = "macos", target_os = "tvos")
))]
#[path = "apple.rs"]
mod imp;

#[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
#[path = "android.rs"]
mod imp;

// Linux desktop: GeoClue2 over D-Bus (the standard desktop location provider).
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
#[path = "linux.rs"]
mod imp;

// Windows: WinRT `Windows.Devices.Geolocation`.
#[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
#[path = "windows.rs"]
mod imp;

// Fallback for every remaining target with no geolocation backend (the host
// running `cargo test` on another desktop).
#[cfg(all(
    not(target_arch = "wasm32"),
    not(any(target_os = "ios", target_os = "macos", target_os = "tvos")),
    not(target_os = "android"),
    not(any(target_os = "linux", target_os = "windows"))
))]
mod imp {
    use super::{BoxedCallback, LocationError, Position};

    /// No backend on this target — every fix is `NotSupported`.
    pub(crate) async fn current_fix() -> Result<Position, LocationError> {
        Err(LocationError::NotSupported)
    }

    /// A no-op handle; there are no updates to stop on an unsupported target.
    pub(crate) struct WatchHandle;

    pub(crate) fn services_off() -> bool {
        false
    }

    /// `watch` is best-effort: on an unsupported target it installs nothing
    /// and the callback simply never fires.
    pub(crate) fn start_watch(_callback: BoxedCallback) -> WatchHandle {
        WatchHandle
    }
}

// Robot test controls (`location.set` / `location.clear`): only in robot
// builds; a release build's `watch` keeps no tap.
runtime_vocabulary::robot_select! {
    on: {
        mod robot_controls;
        use robot_controls::WatchTap;
    }
    off: {
        type WatchTap = ();
    }
}

// ---------------------------------------------------------------------------
// Public API.
// ---------------------------------------------------------------------------

/// Request a single device position fix.
///
/// Requests [`Permission::LocationWhenInUse`] through the `permissions` SDK
/// first (surfacing the OS prompt when undetermined); returns
/// [`LocationError::NotAuthorized`] if the user denies it. With permission in
/// hand it reads one fix from the platform's location stack.
///
/// Resolves [`LocationError::ServicesOff`] when Location is off for the
/// device, [`LocationError::Unavailable`] when there's no signal or the
/// platform times out, and [`LocationError::NotSupported`] on a target with no
/// geolocation backend.
///
/// On Android the fix is one made after the call, from the best provider that
/// is on (the fused one where the device has it), within 30 s; failing that it
/// is the newest the device knows, so check its `timestamp_ms` where age
/// matters. It needs no Activity: with `ACCESS_BACKGROUND_LOCATION` granted it
/// works from a background process (see the README).
pub async fn current() -> Result<Position, LocationError> {
    runtime_vocabulary::robot_only! {
        if let Some(fake) = robot_controls::fake() {
            return Ok(fake);
        }
    }
    // The grant flow is owned by the `permissions` SDK — we never call the OS
    // location-permission API ourselves, only the position-data API below.
    //
    // Gate on `is_usable()` (Granted *or* Unsupported), not `is_granted()`.
    // Platforms with a real grant model (iOS/macOS/Android/web) are unaffected:
    // there `LocationWhenInUse` is Granted or Denied, so `is_usable()` and
    // `is_granted()` agree — a denial still short-circuits to `NotAuthorized`.
    // The difference is a target where `permissions` reports `Unsupported`
    // (no OS-level grant model): the backend-less test host, and **Linux
    // desktop**, where GeoClue2 owns authorization itself (its own agent /
    // system location toggle) rather than a `permissions`-visible prompt.
    // `is_granted()` would wrongly reject those before the backend runs; with
    // `is_usable()` we delegate to the backend, which then reports honestly —
    // `NotSupported` from the stub host, or GeoClue2's real result on Linux
    // (a denied/disabled fix mapping to `NotAuthorized` there). This also
    // aligns the code with this fn's own doc contract that a backend-less
    // target resolves `NotSupported`, not `NotAuthorized`.
    if !request(Permission::LocationWhenInUse).await.is_usable() {
        // Apple reports a device with Location off as a denial.
        return Err(if imp::services_off() {
            LocationError::ServicesOff
        } else {
            LocationError::NotAuthorized
        });
    }
    imp::current_fix().await
}

/// Stream continuous position updates into `callback` until the returned
/// [`LocationWatch`] is dropped.
///
/// Unlike [`current`], this does not itself await a permission grant (it's a
/// synchronous installer so it can be called from non-async UI code). Call
/// [`current`] — or `permissions::request(Permission::LocationWhenInUse)` —
/// first to ensure the grant; without it the platform delivers no updates and
/// the callback never fires. The callback runs on the location thread on
/// native/Android and the main thread on web — keep it fast.
#[must_use = "dropping the LocationWatch immediately stops updates"]
pub fn watch(callback: impl PositionCallback) -> LocationWatch {
    let boxed: BoxedCallback = Box::new(callback);
    let (boxed, tap): (BoxedCallback, WatchTap) = runtime_vocabulary::robot_select! {
        on: { robot_controls::tap_watch(boxed) }
        off: { (boxed, ()) }
    };
    LocationWatch {
        _handle: imp::start_watch(boxed),
        _robot: tap,
    }
}

/// Register this SDK's robot test controls, for E2E tests that need a
/// position the device doesn't have: `location.set {latitude, longitude,
/// accuracy_m?, altitude?, heading?, speed?}` fakes one — [`current`]
/// resolves it without a permission prompt and every live [`watch`]
/// receives it, the platform's own updates ignored meanwhile — and
/// `location.clear` stops faking. Call once at boot, on the UI thread; a
/// no-op outside robot (dev) builds.
pub fn register_robot_controls() {
    runtime_vocabulary::robot_only! {
        robot_controls::register();
    }
}

/// An RAII guard for an active [`watch`]. Updates flow for as long as this
/// value is alive; **dropping it stops them** and releases the native
/// location manager.
///
/// Hold it in your app state for the duration you want updates. Do **not**
/// `mem::forget` it — that leaks the native manager and leaves the device's
/// location hardware running.
///
/// Not `Send` on native targets — the underlying platform manager is tied to
/// the thread (run loop) that created it. Keep it on that thread.
pub struct LocationWatch {
    // The concrete handle is backend-specific; its `Drop` stops updates.
    _handle: imp::WatchHandle,
    // Robot builds: keeps the callback reachable by a fake position.
    _robot: WatchTap,
}

#[cfg(test)]
mod tests {
    use super::*;

    // NB: `current()` is intentionally NOT unit-tested against the host. Its
    // first step awaits `permissions::request(LocationWhenInUse)`, which on a
    // macOS host runs the real `CLLocationManager` authorization path (not a
    // stub) — that's outside this crate's control and platform-dependent. The
    // permission-gate logic that IS ours (return `NotAuthorized` unless
    // granted; otherwise delegate to the backend) is straight-line and covered
    // by reading the code; the device behavior is the compile-checked native
    // path. We test the deterministic, host-owned surface below.

    /// `watch` installs without panicking on every target and hands back a
    /// guard; on the test host the callback never fires. The guard
    /// drops cleanly (no `mem::forget`, no leak).
    #[test]
    fn host_watch_installs_and_drops() {
        let guard = watch(|_pos| {
            // never fires on the test host
        });
        drop(guard);
    }

    /// `Position` is the plain value type callers thread through their app —
    /// it's `Copy` + `PartialEq` so it slots into reactive state cheaply.
    #[test]
    fn position_is_a_plain_copy_value() {
        let p = Position {
            latitude: 37.7749,
            longitude: -122.4194,
            accuracy_m: 5.0,
            altitude: Some(16.0),
            heading: None,
            speed: Some(0.0),
            timestamp_ms: 1_700_000_000_000.0,
        };
        let q = p; // Copy
        assert_eq!(p, q);
        assert_eq!(q.latitude, 37.7749);
    }

    /// Errors render readable, distinct messages (the `Display`/`Error` impl
    /// callers log).
    #[test]
    fn error_display_is_readable() {
        assert_eq!(
            LocationError::NotAuthorized.to_string(),
            "location permission not granted"
        );
        assert_eq!(LocationError::ServicesOff.to_string(), "location is off");
        assert!(LocationError::Unavailable("no fix".into())
            .to_string()
            .contains("no fix"));
        assert_eq!(
            LocationError::NotSupported.to_string(),
            "location not supported on this platform"
        );
    }
}
