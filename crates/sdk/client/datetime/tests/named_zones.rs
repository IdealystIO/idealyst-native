//! Named zones on the host (CoreFoundation on Apple, the zone files on
//! Linux, ICU on Windows): known offsets, half-hour and 45-minute zones,
//! both hemispheres, and the instant a clock changes.

#![cfg(not(target_arch = "wasm32"))]

use datetime::{zone_offset_at, Timestamp, Zone};

/// Seconds since the epoch of "YYYY-MM-DDTHH:MM:SSZ".
fn at(s: &str) -> Timestamp {
    let n = |a: usize, b: usize| s[a..b].parse::<i64>().unwrap();
    let (y, m, d) = (n(0, 4), n(5, 7), n(8, 10));
    // Days from civil (proleptic Gregorian).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Timestamp::from_unix_seconds(days * 86_400 + n(11, 13) * 3600 + n(14, 16) * 60 + n(17, 19))
}

fn offset(name: &str, when: &str) -> i32 {
    zone_offset_at(name, at(when))
        .unwrap_or_else(|| panic!("{name} unknown"))
        .seconds()
}

#[test]
fn known_offsets_in_both_seasons() {
    let h = 3600;
    assert_eq!(offset("America/Toronto", "2026-07-01T12:00:00Z"), -4 * h);
    assert_eq!(offset("America/Toronto", "2026-01-15T12:00:00Z"), -5 * h);
    assert_eq!(offset("Europe/Paris", "2026-07-01T12:00:00Z"), 2 * h);
    assert_eq!(offset("Europe/Paris", "2026-01-15T12:00:00Z"), h);
    assert_eq!(offset("Asia/Kolkata", "2026-07-01T12:00:00Z"), 5 * h + 1800);
    // Half-hour daylight saving, southern hemisphere.
    assert_eq!(
        offset("Australia/Lord_Howe", "2026-01-15T12:00:00Z"),
        11 * h
    );
    assert_eq!(
        offset("Australia/Lord_Howe", "2026-07-15T12:00:00Z"),
        10 * h + 1800
    );
    // +12:45 / +13:45.
    assert_eq!(
        offset("Pacific/Chatham", "2026-07-15T12:00:00Z"),
        12 * h + 2700
    );
    assert_eq!(
        offset("Pacific/Chatham", "2026-01-15T12:00:00Z"),
        13 * h + 2700
    );
    assert_eq!(offset("UTC", "2026-07-01T12:00:00Z"), 0);
    // Past the rules in force today: 2006's US rule started in April.
    assert_eq!(offset("America/Toronto", "2006-03-20T12:00:00Z"), -5 * h);
    // Far ahead: today's rule carried forward.
    assert_eq!(offset("America/Toronto", "2090-07-01T12:00:00Z"), -4 * h);
}

#[test]
fn the_offset_changes_at_the_transition_instant() {
    // Toronto springs forward at 2026-03-08T07:00:00Z.
    assert_eq!(offset("America/Toronto", "2026-03-08T06:59:59Z"), -5 * 3600);
    assert_eq!(offset("America/Toronto", "2026-03-08T07:00:00Z"), -4 * 3600);
}

#[test]
fn unknown_and_malformed_names_are_none() {
    for name in [
        "Mars/Olympus_Mons",
        "",
        "../../etc/passwd",
        "/usr/share/zoneinfo/UTC",
        "America//Toronto",
        "+05:00",
    ] {
        assert!(Zone::named(name).is_none(), "{name:?}");
    }
}

#[test]
fn a_zone_keeps_its_name_and_is_shared() {
    let a = Zone::named("Europe/Paris").unwrap();
    let b = Zone::named("Europe/Paris").unwrap();
    assert_eq!(a.name(), "Europe/Paris");
    assert_eq!(a, b);
    assert_ne!(a, Zone::named("Asia/Kolkata").unwrap());
}

#[cfg(feature = "chrono")]
#[test]
fn chrono_values_in_a_named_zone() {
    let paris = Zone::named("Europe/Paris").unwrap();
    let dt = paris.to_chrono(at("2026-07-01T12:00:00Z"));
    use chrono::Timelike;
    assert_eq!(dt.offset().local_minus_utc(), 7200);
    assert_eq!((dt.hour(), dt.minute()), (14, 0));
}
