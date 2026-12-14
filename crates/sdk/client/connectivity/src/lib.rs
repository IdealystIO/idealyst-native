//! Cross-platform **network reachability**.
//!
//! The smallest useful abstraction over the platform's connectivity state:
//! ask whether the device currently has network access and over what
//! transport, and subscribe to be told when that changes. No bandwidth
//! estimation, no metered/expensive flags, no reactive-`Signal` wrapper —
//! those are higher-level layers. This crate just reports reachability and a
//! coarse transport type.
//!
//! # API
//!
//! - [`current`] — a synchronous snapshot ([`Connectivity`]). Best-effort:
//!   platforms that can't answer cheaply fall back to
//!   `{ online: true, transport: Other }` (documented per-platform below).
//! - [`watch`] — register a callback fired on every change. The returned
//!   [`ConnectivitySubscription`] is an RAII guard: hold it for as long as
//!   you want updates, drop it to unregister. Don't `mem::forget` it — store
//!   it in your app/component state.
//!
//! ```ignore
//! use connectivity::{current, watch};
//!
//! // Snapshot now.
//! let net = current();
//! println!("online={} via {:?}", net.online, net.transport);
//!
//! // Subscribe to changes; keep `sub` alive to keep receiving them.
//! let sub = watch(|net| {
//!     println!("changed: online={} via {:?}", net.online, net.transport);
//! });
//! // ... later: drop(sub) to stop.
//! ```
//!
//! # Per-platform mechanism
//!
//! Exactly one cfg-gated backend module is compiled per target; the public
//! API delegates to its `imp` functions. The *observable behavior* is
//! identical across them — they diverge only in mechanism.
//!
//! - **web (wasm32)** — `navigator.onLine` for [`Connectivity::online`];
//!   the window `online` / `offline` events drive [`watch`];
//!   `navigator.connection` (NetworkInformation) supplies the transport hint
//!   where the browser exposes it (else [`Transport::Other`]).
//! - **iOS / macOS / tvOS** — `NWPathMonitor` from the Network framework:
//!   `currentPath.status == .satisfied` is online, and `usesInterfaceType:`
//!   picks the transport. The path-update block sends each change to the
//!   main thread, where the [`watch`] callback runs; the monitor lives
//!   inside the subscription and is `cancel`led on drop.
//! - **Android** — `ConnectivityManager`: `getActiveNetwork` +
//!   `getNetworkCapabilities` answer [`current`]; the transport comes from
//!   `hasTransport(TRANSPORT_WIFI/CELLULAR/ETHERNET)` and online-ness from
//!   `NET_CAPABILITY_VALIDATED`. [`watch`] is structured around
//!   `registerDefaultNetworkCallback`, but the `NetworkCallback` requires a
//!   Java/Kotlin subclass that pure JNI can't synthesize — see
//!   [`watch`]'s notes for the host-shim seam. *Compile-checked only.*
//! - **Linux (desktop / GTK4)** — **NetworkManager** over the system D-Bus
//!   (`zbus`, pure-Rust async backend). [`current`] reads NM's `State`
//!   property (online iff `CONNECTED_GLOBAL` — verified reachability, the same
//!   bar as Android's `VALIDATED` and Apple's `satisfied`) and maps
//!   `PrimaryConnectionType` to the transport. [`watch`] spawns one thread that
//!   blocks on NM's `State` / `PrimaryConnectionType` property-change streams
//!   and delivers a fresh snapshot on each; the subscription's `Drop` shuts the
//!   thread down. Needs a running system bus + NetworkManager; if absent,
//!   [`current`] degrades to the best-effort `ASSUME_ONLINE` and [`watch`] is
//!   inert. See `src/linux.rs`.
//! - **Windows** — WinRT `Windows.Networking.Connectivity`: online iff the
//!   internet connection profile's connectivity level is `InternetAccess`
//!   (Windows' own verified-internet check, the same bar as the others);
//!   the profile gives the transport, and `NetworkStatusChanged` drives
//!   [`watch`], delivered on the UI thread through the host's async
//!   executor (on WinRT's thread pool when none is installed). See
//!   `src/windows.rs`.
//! - **other native (other Unix / tests)** — no platform monitor;
//!   [`current`] returns the best-effort `{ online: true, transport: Other }`
//!   fallback and [`watch`] never fires (the guard is inert).
//!
//! # Permissions
//!
//! Only Android needs one: `ACCESS_NETWORK_STATE`. iOS / macOS / web need
//! none. The capability is declared as `network_state` in this crate's
//! `[package.metadata.idealyst]`; the CLI maps it to the Android manifest
//! permission and injects nothing elsewhere.

#![deny(missing_docs)]


// Backend selector. Exactly one compiles per target; each supplies the `imp`
// functions `current()` and `watch()` plus a `Subscription` whose `Drop`
// unregisters. Targets with no native monitor fall through to the inert
// `fallback` impl.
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

// Linux (desktop / GTK4): real reachability via NetworkManager over D-Bus
// (`zbus`). Unlike the inert `fallback`, this reports actual online/offline and
// fires `watch` on network changes.
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
#[path = "linux.rs"]
mod imp;

// Windows: real reachability via WinRT `NetworkInformation`.
#[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
#[path = "windows.rs"]
mod imp;

// Everything else with no native monitor (other Unix / CI hosts): the inert
// best-effort fallback.
#[cfg(all(
    not(target_arch = "wasm32"),
    not(any(target_os = "ios", target_os = "macos", target_os = "tvos")),
    not(target_os = "android"),
    not(any(target_os = "linux", target_os = "windows"))
))]
#[path = "fallback.rs"]
mod imp;

// Apple and Windows report changes on a thread of their own; this carries
// them to the UI thread.
#[cfg(all(
    not(target_arch = "wasm32"),
    any(target_os = "ios", target_os = "macos", target_os = "tvos", target_os = "windows")
))]
mod ui_thread;

#[doc(hidden)]
#[cfg(feature = "catalog")]
mod recipes;

// Robot test controls (`connectivity.set` / `connectivity.clear`): only in
// robot builds; a release build's `watch` keeps no tap.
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
// Public, platform-agnostic surface.
// ---------------------------------------------------------------------------

/// The coarse kind of network transport currently carrying traffic.
///
/// Deliberately coarse — this is the reachability *category*, not a precise
/// link descriptor. Where a platform can't distinguish the medium it reports
/// [`Transport::Other`]; when there's no connectivity at all it's
/// [`Transport::None`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A wifi (WLAN) link.
    Wifi,
    /// A cellular (mobile data) link.
    Cellular,
    /// A wired ethernet link.
    Ethernet,
    /// Connected over some other / undetermined medium (VPN, loopback, a
    /// transport the platform doesn't categorize, or a platform that can't
    /// tell). Pairs with `online: true`.
    Other,
    /// No transport — the device is offline. Pairs with `online: false`.
    None,
}

/// A snapshot of the device's network reachability.
///
/// `online` and `transport` are consistent: an offline snapshot is
/// `{ online: false, transport: None }`; an online one carries a non-`None`
/// transport (`Other` when the medium is unknown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connectivity {
    /// Whether the device currently has network access.
    pub online: bool,
    /// The transport carrying that access (or [`Transport::None`] offline).
    pub transport: Transport,
}

impl Connectivity {
    /// An offline snapshot: `{ online: false, transport: None }`.
    pub const OFFLINE: Connectivity = Connectivity {
        online: false,
        transport: Transport::None,
    };

    /// The best-effort "we can't tell cheaply, assume reachable" snapshot:
    /// `{ online: true, transport: Other }`. Platforms with no synchronous
    /// query return this from [`current`].
    pub const ASSUME_ONLINE: Connectivity = Connectivity {
        online: true,
        transport: Transport::Other,
    };
}

/// A synchronous best-effort snapshot of the current network reachability.
///
/// Cheap to call. Where a platform exposes no synchronous query it returns
/// [`Connectivity::ASSUME_ONLINE`] (`{ online: true, transport: Other }`)
/// rather than blocking — assuming reachability is the safe default for a
/// "should I attempt the request?" check. Use [`watch`] for authoritative,
/// up-to-the-moment state delivered as it changes.
pub fn current() -> Connectivity {
    runtime_vocabulary::robot_only! {
        if let Some(fake) = robot_controls::fake() {
            return fake;
        }
    }
    imp::current()
}

/// Subscribe to connectivity changes. `callback` is invoked with a fresh
/// [`Connectivity`] snapshot on every change the platform reports.
///
/// The returned [`ConnectivitySubscription`] is an RAII guard that
/// unregisters the callback (and tears down any native monitor it owns) when
/// dropped. **Hold onto it** for as long as you want updates — store it in
/// your component/app state. Dropping it stops delivery; do not `mem::forget`
/// it (that would leak the monitor and, on web, the JS closure).
///
/// The callback is *not* invoked immediately with the current state — call
/// [`current`] yourself to seed initial UI, then let `watch` deliver changes.
///
/// ## Threading
///
/// The callback runs on the UI thread on web, Apple and Windows, so it may
/// read and write signals; Apple and Windows carry each change there through
/// the host's async executor (with none installed, as in a bare test
/// process, it runs on the platform's own thread: the monitor's dispatch
/// queue, WinRT's thread pool). It runs on a `ConnectivityManager` callback
/// thread on Android and a watcher thread on Linux. Keep it fast and
/// non-blocking; copy out what you need.
///
/// ## Android seam
///
/// On Android, change delivery uses `registerDefaultNetworkCallback`, which
/// needs a `ConnectivityManager.NetworkCallback` *subclass* to receive
/// `onAvailable` / `onLost` / `onCapabilitiesChanged`. Pure JNI can't define
/// a new Java class, so a small host-provided Java/Kotlin shim must forward
/// those callbacks back across JNI. Until that shim is wired by the host, the
/// Android [`watch`] registers the underlying request but the callback may
/// not fire on change — see `src/android.rs`. [`current`] is fully
/// implemented and authoritative on Android regardless.
pub fn watch(callback: impl Fn(Connectivity) + 'static) -> ConnectivitySubscription {
    let boxed: WatchCallback = Box::new(callback);
    let (boxed, tap): (WatchCallback, WatchTap) = runtime_vocabulary::robot_select! {
        on: { robot_controls::tap_watch(boxed) }
        off: { (boxed, ()) }
    };
    ConnectivitySubscription {
        _inner: imp::watch(boxed),
        _robot: tap,
    }
}

/// Register this SDK's robot test controls, for E2E tests of offline and
/// transport-dependent behavior: `connectivity.set {online, transport?}`
/// fakes the network — [`current`] reports it and every live [`watch`]
/// receives it, the platform's own reports ignored meanwhile — and
/// `connectivity.clear` stops faking. Call once at boot, on the UI thread;
/// a no-op outside robot (dev) builds.
pub fn register_robot_controls() {
    runtime_vocabulary::robot_only! {
        robot_controls::register();
    }
}

/// The boxed callback shape backends receive from [`watch`].
///
/// Not `Send` — change delivery happens on the UI thread on web, Apple and
/// Windows (see [`watch`]), and the web backend captures non-`Send`
/// JS values, so a `Send` bound would be both unnecessary and unsatisfiable.
pub(crate) type WatchCallback = Box<dyn Fn(Connectivity) + 'static>;

/// An active connectivity subscription. Holds the platform monitor and
/// unregisters it on drop — keep it alive for as long as you want change
/// notifications (see [`watch`]). Dropping it stops delivery and releases the
/// native monitor.
pub struct ConnectivitySubscription {
    // The concrete type is backend-specific; its `Drop` does the teardown.
    _inner: imp::Subscription,
    // Robot builds: keeps the callback reachable by a fake network.
    _robot: WatchTap,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `current()` returns a self-consistent snapshot on whatever host runs
    /// the tests. On Linux/Windows CI that's the `fallback` impl
    /// (`ASSUME_ONLINE`); on macOS it's the real `NWPathMonitor` path. Either
    /// way the online/transport pair must be consistent.
    #[test]
    fn current_is_self_consistent() {
        let net = current();
        if net.online {
            assert_ne!(
                net.transport,
                Transport::None,
                "an online snapshot must not carry Transport::None"
            );
        } else {
            assert_eq!(
                net.transport,
                Transport::None,
                "an offline snapshot must carry Transport::None"
            );
        }
    }

    /// The two named constants must satisfy the same consistency invariant.
    #[test]
    fn constants_are_consistent() {
        assert!(!Connectivity::OFFLINE.online);
        assert_eq!(Connectivity::OFFLINE.transport, Transport::None);
        assert!(Connectivity::ASSUME_ONLINE.online);
        assert_ne!(Connectivity::ASSUME_ONLINE.transport, Transport::None);
    }

    /// `watch` returns a guard that drops cleanly without firing (the test
    /// host doesn't change network state mid-run). This exercises the
    /// register → drop/unregister lifecycle on every platform's impl that
    /// compiles for the host.
    #[test]
    fn watch_registers_and_drops_cleanly() {
        let sub = watch(|_net| {
            // No assertion: on a CI host the network doesn't flip during the
            // test, so this may never run. The point is that register + the
            // RAII unregister on drop don't panic.
        });
        drop(sub);
    }

    /// The fallback used by hosts with no native monitor must be the
    /// documented best-effort snapshot, so a "should I try the request?"
    /// check defaults to attempting it.
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(any(target_os = "ios", target_os = "macos", target_os = "tvos")),
        not(target_os = "android"),
        not(any(target_os = "linux", target_os = "windows"))
    ))]
    #[test]
    fn fallback_assumes_online() {
        assert_eq!(current(), Connectivity::ASSUME_ONLINE);
    }
}
