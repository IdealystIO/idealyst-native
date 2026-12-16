//! The ports `idealyst test` hands its sessions and workers.
//!
//! A run decides every port up front (the hooks and `--env` values name
//! them) and releases it for the process that will listen on it: the dev
//! session's server binds worker 0's only after its build, minutes later.
//! A port from the OS's ephemeral range (`bind(…:0)`) was free when picked,
//! but every listener bound to port 0 and every outgoing connection in that
//! gap draws from the same range: the runner's own control socket, the dev
//! session's relay, event and control listeners, a worker's relay. One of
//! them took a picked port, and the session's server then found it held
//! (`port 44953 is already in use by pid … (idealyst)`, #3410).
//!
//! So a run picks below the ephemeral range, where the OS never assigns a
//! port on its own: only a process that names the port can take it. The
//! pick starts at a random place in the band (two runs on one machine rarely
//! try the same port), is checked free on loopback and on every interface,
//! and is never handed out twice in one run. Where the ephemeral range
//! leaves no band below it worth using, the run falls back to an OS-assigned
//! port, still never one it already handed out.

use anyhow::{Context, Result};
use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};
use std::net::TcpListener;
use std::ops::RangeInclusive;
use std::sync::Mutex;

/// The lowest port a run picks: below it sit well-known and registered
/// services a developer may start at any time.
const BAND_START: u16 = 10_000;

/// The narrowest band below the ephemeral range worth picking from.
const MIN_BAND: u16 = 1_000;

/// Ports this run has handed out.
static HANDED_OUT: Mutex<Option<HashSet<u16>>> = Mutex::new(None);

/// A port nothing listens on, outside the OS's ephemeral range when the
/// range leaves room below it, and not one this run handed out before.
pub(super) fn free_port() -> Result<u16> {
    let mut handed = HANDED_OUT.lock().unwrap_or_else(|e| e.into_inner());
    let handed = handed.get_or_insert_with(HashSet::new);
    let port = pick(band(ephemeral_ports()), random(), handed, is_free).or_else(|| os_assigned(handed));
    let port = port.context("finding a free port")?;
    handed.insert(port);
    Ok(port)
}

/// The ports a run picks from: [`BAND_START`] up to the ephemeral range,
/// or `None` when that leaves fewer than [`MIN_BAND`].
pub(super) fn band(ephemeral: RangeInclusive<u16>) -> Option<RangeInclusive<u16>> {
    let end = ephemeral.start().checked_sub(1)?;
    (end >= BAND_START && end - BAND_START + 1 >= MIN_BAND).then_some(BAND_START..=end)
}

/// The first port of `band`, from `seed` round, that is free and not in
/// `handed`.
fn pick(
    band: Option<RangeInclusive<u16>>,
    seed: u64,
    handed: &HashSet<u16>,
    free: impl Fn(u16) -> bool,
) -> Option<u16> {
    let band = band?;
    let (start, len) = (u32::from(*band.start()), u32::from(*band.end()) - u32::from(*band.start()) + 1);
    let first = (seed % u64::from(len)) as u32;
    (0..len)
        .map(|i| (start + (first + i) % len) as u16)
        .find(|p| !handed.contains(p) && free(*p))
}

/// An OS-assigned port this run has not handed out.
fn os_assigned(handed: &HashSet<u16>) -> Option<u16> {
    (0..64).find_map(|_| {
        let port = TcpListener::bind(("127.0.0.1", 0)).ok()?.local_addr().ok()?.port();
        (!handed.contains(&port)).then_some(port)
    })
}

/// Whether nothing listens on `port`, on loopback or on any interface. Both
/// are tried: on macOS a loopback listener does not stop a wildcard bind,
/// and the session binds the wildcard or loopback by its `--host`.
fn is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok() && TcpListener::bind(("0.0.0.0", port)).is_ok()
}

/// A seed that differs between processes: std's per-process random hash
/// keys, which is all the randomness a port pick needs.
fn random() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    h.finish()
}

/// The range the OS assigns `bind(…:0)` and outgoing connections from.
pub(super) fn ephemeral_ports() -> RangeInclusive<u16> {
    os_ephemeral_ports().unwrap_or(IANA_DYNAMIC)
}

/// RFC 6335's dynamic ports: the default on macOS and Windows.
const IANA_DYNAMIC: RangeInclusive<u16> = 49_152..=65_535;

#[cfg(any(target_os = "linux", target_os = "android"))]
fn os_ephemeral_ports() -> Option<RangeInclusive<u16>> {
    parse_linux_range(&std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok()?)
}

/// `/proc/sys/net/ipv4/ip_local_port_range`: `32768\t60999`.
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn parse_linux_range(text: &str) -> Option<RangeInclusive<u16>> {
    let mut it = text.split_whitespace().map(|n| n.parse::<u16>().ok());
    let (lo, hi) = (it.next()??, it.next()??);
    (lo <= hi).then_some(lo..=hi)
}

/// macOS assigns from `portrange.first..last` and, for a socket that asks
/// for it, `hifirst..hilast`: the union of both.
#[cfg(target_os = "macos")]
fn os_ephemeral_ports() -> Option<RangeInclusive<u16>> {
    fn int(name: &std::ffi::CStr) -> Option<u16> {
        let mut v: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        // SAFETY: a c_int-sized out buffer with its size, a NUL-terminated
        // name, and no new value.
        let ok = unsafe {
            libc::sysctlbyname(name.as_ptr(), (&mut v as *mut libc::c_int).cast(), &mut len, std::ptr::null_mut(), 0)
        } == 0;
        ok.then(|| u16::try_from(v).ok()).flatten()
    }
    let lo = int(c"net.inet.ip.portrange.first")?.min(int(c"net.inet.ip.portrange.hifirst").unwrap_or(u16::MAX));
    let hi = int(c"net.inet.ip.portrange.last")?.max(int(c"net.inet.ip.portrange.hilast").unwrap_or(0));
    (lo <= hi).then_some(lo..=hi)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn os_ephemeral_ports() -> Option<RangeInclusive<u16>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REGRESSION #3410: the isolated session's server found its port held
    /// by another idealyst process (`port 44953 is already in use by pid …
    /// (idealyst)`) and the tests never started. The run had picked an
    /// ephemeral port and released it, and a listener bound to port 0 in
    /// the minutes before the server bound it — the runner's control
    /// socket, the session's relay — can be handed exactly that port. A
    /// pick is now never in the ephemeral range, so no `bind(…:0)` can take
    /// it, and one run never hands out the same port twice.
    #[test]
    fn regression_3410_test_ports_are_never_ones_the_os_assigns() {
        let ephemeral = ephemeral_ports();
        assert!(band(ephemeral.clone()).is_some(), "this machine's ephemeral range {ephemeral:?} leaves a band");
        let picks: Vec<u16> = (0..64).map(|_| free_port().unwrap()).collect();
        for p in &picks {
            assert!(!ephemeral.contains(p), "{p} is in the ephemeral range {ephemeral:?}");
            assert!(*p >= BAND_START, "{p}");
        }
        let distinct: HashSet<u16> = picks.iter().copied().collect();
        assert_eq!(distinct.len(), picks.len(), "a port handed out twice: {picks:?}");
        // What took the port before: listeners on port 0.
        let zero: Vec<TcpListener> = (0..256).map(|_| TcpListener::bind(("127.0.0.1", 0)).unwrap()).collect();
        for l in &zero {
            assert!(!picks.contains(&l.local_addr().unwrap().port()));
        }
    }

    #[test]
    fn the_band_ends_below_the_ephemeral_range() {
        assert_eq!(band(32_768..=60_999), Some(10_000..=32_767), "Linux default");
        assert_eq!(band(49_152..=65_535), Some(10_000..=49_151), "macOS and Windows default");
        assert_eq!(band(10_500..=65_535), None, "too little room below");
        assert_eq!(band(1_024..=65_535), None);
        assert_eq!(band(0..=65_535), None);
    }

    #[test]
    fn a_pick_skips_held_and_handed_out_ports_and_wraps_round() {
        let handed: HashSet<u16> = [10_002].into();
        let held = |p: u16| p != 10_001;
        assert_eq!(pick(Some(10_000..=10_003), 1, &handed, held), Some(10_003));
        assert_eq!(pick(Some(10_000..=10_003), 3, &handed, |p| p == 10_000), Some(10_000), "wraps round");
        assert_eq!(pick(Some(10_000..=10_003), 0, &handed, |_| false), None);
        assert_eq!(pick(None, 0, &handed, |_| true), None);
    }

    #[test]
    fn a_held_port_is_not_free() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(!is_free(l.local_addr().unwrap().port()));
    }

    #[test]
    fn the_linux_range_file_parses() {
        assert_eq!(parse_linux_range("32768\t60999\n"), Some(32_768..=60_999));
        assert_eq!(parse_linux_range("60999 32768"), None);
        assert_eq!(parse_linux_range("x"), None);
    }
}
