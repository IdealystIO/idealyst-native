//! Browser tests for named zones (`Intl.DateTimeFormat` through
//! web-glue). The offsets are the zones', not the browser's, so they hold
//! in whatever zone the browser runs.
//!
//! Run with
//! `cargo test -p datetime --target wasm32-unknown-unknown --features chrono`
//! (see `tests/web_clock.rs`).

#![cfg(target_arch = "wasm32")]

use datetime::{zone_offset_at, Timestamp, Zone};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

fn offset(name: &str, unix_seconds: i64) -> i32 {
    zone_offset_at(name, Timestamp::from_unix_seconds(unix_seconds))
        .unwrap_or_else(|| panic!("{name} unknown"))
        .seconds()
}

// 2026-07-01T12:00:00Z, 2026-01-15T12:00:00Z, 2026-07-15T12:00:00Z.
const JULY: i64 = 1_782_907_200;
const JANUARY: i64 = 1_768_478_400;
const MID_JULY: i64 = 1_784_116_800;

#[wasm_bindgen_test]
fn known_offsets_in_both_seasons() {
    let h = 3600;
    assert_eq!(offset("America/Toronto", JULY), -4 * h);
    assert_eq!(offset("America/Toronto", JANUARY), -5 * h);
    assert_eq!(offset("Europe/Paris", JULY), 2 * h);
    assert_eq!(offset("Asia/Kolkata", JULY), 5 * h + 1800);
    assert_eq!(offset("Australia/Lord_Howe", JANUARY), 11 * h);
    assert_eq!(offset("Australia/Lord_Howe", MID_JULY), 10 * h + 1800);
    assert_eq!(offset("Pacific/Chatham", MID_JULY), 12 * h + 2700);
    assert_eq!(offset("UTC", JULY), 0);
}

#[wasm_bindgen_test]
fn the_offset_changes_at_the_transition_instant() {
    // Toronto springs forward at 2026-03-08T07:00:00Z.
    assert_eq!(offset("America/Toronto", 1_772_953_199), -5 * 3600);
    assert_eq!(offset("America/Toronto", 1_772_953_200), -4 * 3600);
}

#[wasm_bindgen_test]
fn unknown_zones_are_none() {
    assert!(Zone::named("Mars/Olympus_Mons").is_none());
    assert!(
        Zone::named("+05:00").is_none(),
        "refused before Intl, which may take offsets"
    );
    assert_eq!(Zone::named("Europe/Paris").unwrap().name(), "Europe/Paris");
}
