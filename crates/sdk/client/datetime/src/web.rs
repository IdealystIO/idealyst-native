//! Web clock: the browser's `Date` and `Intl`, through web-glue bindings
//! (no wasm-bindgen, no js-sys). Both exist in windows and workers alike, so
//! nothing here needs a `window`.

use web_glue::string;

web_glue::import! {
    // `new Date(ms).getTimezoneOffset()` is UTC minus local, in minutes, for
    // THAT instant — the browser applies the zone's rule for the date, so a
    // past or future DST state comes out right.
    fn js_tz_offset_at(ms: f64) -> f64 = "(ms) => new Date(ms).getTimezoneOffset()";
    // 1 and the zone name written to `out`, or 0 when the engine has no
    // `Intl` (or reports no zone). `resolvedOptions().timeZone` is the
    // IANA name the browser resolved for the user (`"Europe/Paris"`).
    fn js_tz_name(out: usize) -> u32 =
        "(o) => { try { const z = Intl.DateTimeFormat().resolvedOptions().timeZone; \
           if (typeof z !== 'string' || z === '') return 0; G.retStr(z, o); return 1; } \
           catch (e) { return 0; } }";
}

pub(crate) fn now_micros() -> i64 {
    // `Date.now()` is whole milliseconds; `as` saturates the (impossible)
    // out-of-range case instead of wrapping.
    (web_glue::dom::date_now() as i64).saturating_mul(1_000)
}

pub(crate) fn offset_seconds_at(unix_micros: i64) -> i32 {
    let ms = unix_micros.div_euclid(1_000) as f64;
    let utc_minus_local = unsafe { js_tz_offset_at(ms) };
    // NaN (an instant outside `Date`'s ±8.64e15 ms range) reads as UTC.
    if !utc_minus_local.is_finite() {
        return 0;
    }
    // Negate: JS reports UTC − local, this crate local − UTC. Historic LMT
    // offsets can be fractional minutes; round to the second.
    (-utc_minus_local * 60.0).round() as i32
}

pub(crate) fn timezone() -> Option<String> {
    let mut hit = 0;
    let name = string::receive(|o| hit = unsafe { js_tz_name(o) });
    (hit != 0).then_some(name)
}

// ---------------------------------------------------------------------------
// Named zones (`Zone`)
// ---------------------------------------------------------------------------

web_glue::import! {
    // 1 when `Intl` knows the zone (its constructor throws a RangeError
    // otherwise). The formatter is kept per name on `globalThis`, so each
    // zone builds one once.
    fn js_zone_open(p: usize, l: usize) -> u32 =
        "(p, l) => { const n = G.str(p, l); \
           const c = globalThis.__idealystZones || (globalThis.__idealystZones = new Map()); \
           if (!c.has(n)) { let f = null; \
             try { f = new Intl.DateTimeFormat('en-US', { timeZone: n, hourCycle: 'h23', era: 'short', \
               year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', \
               second: 'numeric' }); } catch (e) {} \
             c.set(n, f); } \
           return c.get(n) ? 1 : 0; }";
    // Seconds east of UTC in zone `n` at Unix second `s`: the zone's wall
    // time there, read as if it were UTC, minus the instant. Works in every
    // engine with `Intl` (unlike `timeZoneName: 'longOffset'`, which older
    // Safari lacks). NaN for a zone not opened.
    fn js_zone_offset(p: usize, l: usize, s: f64) -> f64 =
        "(p, l, s) => { const c = globalThis.__idealystZones; const f = c && c.get(G.str(p, l)); \
           if (!f) return NaN; const v = {}; \
           for (const x of f.formatToParts(new Date(s * 1000))) v[x.type] = x.value; \
           let y = +v.year; if (v.era === 'BC' || v.era === 'B') y = 1 - y; \
           const d = new Date(0); d.setUTCFullYear(y, +v.month - 1, +v.day); \
           d.setUTCHours(+v.hour % 24, +v.minute, +v.second, 0); \
           return d.getTime() / 1000 - s; }";
}

/// Whether the browser knows zone `name` (and its formatter is ready).
pub(crate) fn zone_open(name: &str) -> bool {
    let (p, l) = string::abi(name);
    unsafe { js_zone_open(p, l) != 0 }
}

/// Seconds east of UTC in zone `name` (opened) at Unix second `t`.
pub(crate) fn zone_offset_seconds(name: &str, t: i64) -> i32 {
    let (p, l) = string::abi(name);
    let s = unsafe { js_zone_offset(p, l, t as f64) };
    if s.is_finite() {
        s.round() as i32
    } else {
        0
    }
}
