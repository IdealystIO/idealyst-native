//! The measure tier end to end: serve two small shop-admin fixtures
//! (`fixtures/measure/good.html` handles every check, `bad.html` falls into
//! every one), collect each check's facts with the real headless-Chromium
//! collector, and require every check to pass on the good page and fail on
//! the bad one. This is what proves the in-page probe reads the DOM the
//! way the evaluator's unit tests assume.
//!
//! Needs a Chromium (`ARENA_CHROME` or an installed one, the same lookup
//! as `arena live`); without one the test says so and returns.

use arena_spine::harness::{robot_web, serve};
use arena_spine::measure::{drive, evaluate, Facts, MeasureSpec};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The fixtures' "data" lands 1000 ms after their first render.
const FIXTURE_SETTLE_MS: f64 = 1300.0;

const CHECKS: &str = r#"
[[c]]
id = "tap"
spec = { check = "tap_targets", pages = ["/", "/products"] }
[[c]]
id = "contrast"
spec = { check = "contrast", pages = ["/"], widths = [1280] }
[[c]]
id = "overflow"
spec = { check = "no_overflow", pages = ["/orders"] }
[[c]]
id = "primary"
spec = { check = "single_primary", pages = ["/settings", "/new"], widths = [1280] }
[[c]]
id = "labels"
spec = { check = "fields_labelled", pages = ["/new"], widths = [1280] }
[[c]]
id = "shift"
spec = { check = "layout_stable", pages = ["/"], widths = [1280] }
[[c]]
id = "focus"
spec = { check = "focus_order", page = "/new" }
[[c]]
id = "grouped"
[c.spec]
check = "grouped"
page = "/settings"
fields = [
  { id = "email", value = "^hello@" }, { id = "phone", value = "555-0142" },
  { id = "standard", value = "^4\\.95$" }, { id = "express", value = "^12\\.95$" },
  { id = "threshold", value = "^7$" },
]
together = [["email", "phone"], ["standard", "express"]]
apart = [["email", "standard"]]
[[c]]
id = "orders_phone"
spec = { check = "key_values_visible", page = "/orders", anchor = "1042", values = ["Priya Natarajan", "128.50"] }
[[c]]
id = "bounded"
spec = { check = "list_bounded", page = "/products", pattern = "FF-\\d{4}" }
[[c]]
id = "search"
spec = { check = "search_narrows", page = "/products", query = "velvet moon", pattern = "FF-\\d{4}", target = "FF-0337" }
[[c]]
id = "bulk_guard"
# Word boundaries as in the real rubric: both fixtures put the SKU and the
# name in adjacent spans, so a probe reading textContent sees "FF-0001Plant"
# and ticks nothing (the bug the bad calibration app showed).
spec = { check = "destructive_guarded", page = "/products", action = "^delete", select = 2, row_pattern = "\\bFF-\\d{4}\\b" }
[[c]]
id = "store_guard"
spec = { check = "destructive_guarded", page = "/settings", action = "delete store" }
[[c]]
id = "store_distinct"
spec = { check = "destructive_distinct", page = "/settings", action = "delete store", primary = "^save" }
[[c]]
id = "errors"
[c.spec]
check = "errors_near_fields"
page = "/new"
submit = "^save"
fields = [{ id = "name", name = "^name" }, { id = "sku", name = "^sku" }, { id = "price", name = "^price" }]
[[c]]
id = "empty"
spec = { check = "empty_next_step", page = "/discounts", message = "no discount" }
[[c]]
id = "format"
spec = { check = "text_format", page = "/orders", require = ["\\$\\s?128\\.50"], forbid = ["\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}"] }
[[c]]
id = "aligned"
spec = { check = "right_aligned", page = "/orders", values = ["128\\.50", "1,?240\\.00", "\\b9\\.95"] }
"#;

#[derive(serde::Deserialize)]
struct Checks {
    c: Vec<Check>,
}
#[derive(serde::Deserialize)]
struct Check {
    id: String,
    spec: MeasureSpec,
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    drop(l);
    p
}

struct Kill(std::process::Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Serve `fixture` as the app's index.html, measure every check, return
/// each check's id, verdict and evidence.
fn measure(fixture: &str) -> Option<Vec<(String, bool, String)>> {
    measure_checks(fixture, CHECKS)
}

/// [`measure`] with a check list of the caller's own.
fn measure_checks(fixture: &str, checks: &str) -> Option<Vec<(String, bool, String)>> {
    let Some(chrome) = robot_web::chrome_path() else {
        eprintln!("SKIP: no Chromium found (set ARENA_CHROME)");
        return None;
    };
    let root = std::env::temp_dir().join(format!("arena-measure-{fixture}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/measure/{fixture}.html"));
    std::fs::copy(src, dist.join("index.html")).unwrap();
    let port = free_port();
    let _server = Kill(serve::spawn(&dist, "127.0.0.1", port).unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "fixture server never came up");
        std::thread::sleep(Duration::from_millis(100));
    }

    let checks: Checks = toml::from_str(checks).unwrap();
    let items: Vec<drive::Item> = checks.c.iter().map(|c| drive::Item { id: &c.id, spec: &c.spec }).collect();
    let out = root.join("measure");
    let shots = root.join("screens");
    let pages = vec!["/".to_string()];
    let screens = drive::Screens { dir: &shots, pages: &pages };
    drive::run(&chrome, &format!("http://127.0.0.1:{port}"), &items, &out, Some(&screens), FIXTURE_SETTLE_MS).unwrap();
    for w in [390, 1280] {
        let shot = shots.join(format!("home-{w}.png"));
        let png = std::fs::read(&shot).unwrap_or_else(|_| panic!("no screenshot {}", shot.display()));
        assert_eq!(&png[1..4], b"PNG", "{} is a PNG", shot.display());
    }

    let verdicts = checks
        .c
        .iter()
        .map(|c| {
            let raw = std::fs::read_to_string(out.join(format!("{}.json", c.id))).unwrap();
            let facts: Facts = serde_json::from_str(&raw).unwrap();
            let v = evaluate(&c.spec, &facts);
            (c.id.clone(), v.passed, v.evidence)
        })
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    Some(verdicts)
}

#[test]
fn every_check_passes_on_the_good_fixture() {
    let Some(verdicts) = measure("good") else { return };
    let failed: Vec<String> = verdicts.iter().filter(|v| !v.1).map(|v| format!("{}: {}", v.0, v.2)).collect();
    for v in &verdicts {
        println!("good {} {} — {}", v.0, v.1, v.2);
    }
    assert!(failed.is_empty(), "checks failing on the good fixture:\n{}", failed.join("\n"));
}

#[test]
fn every_check_fails_on_the_bad_fixture() {
    let Some(verdicts) = measure("bad") else { return };
    let passed: Vec<String> = verdicts.iter().filter(|v| v.1).map(|v| format!("{}: {}", v.0, v.2)).collect();
    for v in &verdicts {
        println!("bad {} {} — {}", v.0, v.1, v.2);
    }
    assert!(passed.is_empty(), "checks passing on the bad fixture:\n{}", passed.join("\n"));
    let bulk = verdicts.iter().find(|v| v.0 == "bulk_guard").expect("bulk_guard ran");
    assert!(
        !bulk.2.contains("could tick"),
        "the bad fixture's bulk delete should fail for deleting at once, not for rows the probe can't tick: {}",
        bulk.2
    );
}

/// The idea-ui-layout page shape (design-judgment run-4): the window never
/// scrolls, each screen scrolls inside a rounded panel that clips its
/// overflow, and the list's search is a magnifier that opens its field.
/// Content below the panel's edge can be scrolled to, so it counts; a
/// probe that tested it against the clipping panel's box lost the
/// settings below the fold and the Delete store button, and one that only
/// looked for a field never opened the search.
const PANEL_CHECKS: &str = r#"
[[c]]
id = "grouped"
[c.spec]
check = "grouped"
page = "/settings"
fields = [
  { id = "email", value = "^hello@" }, { id = "phone", value = "555-0142" },
  { id = "standard", value = "^4\\.95$" }, { id = "express", value = "^12\\.95$" },
  { id = "threshold", value = "^7$" },
]
together = [["email", "phone"], ["standard", "express"]]
apart = [["email", "threshold"]]
[[c]]
id = "store_guard"
spec = { check = "destructive_guarded", page = "/settings", action = "delete store" }
[[c]]
id = "store_distinct"
spec = { check = "destructive_distinct", page = "/settings", action = "delete store", primary = "^save" }
[[c]]
id = "search"
spec = { check = "search_narrows", page = "/products", query = "velvet moon", pattern = "FF-\\d{4}", target = "FF-0337" }
"#;

#[test]
fn content_below_a_clipping_panel_and_a_search_behind_a_glyph_still_count() {
    let Some(verdicts) = measure_checks("panel", PANEL_CHECKS) else { return };
    let failed: Vec<String> = verdicts.iter().filter(|v| !v.1).map(|v| format!("{}: {}", v.0, v.2)).collect();
    for v in &verdicts {
        println!("panel {} {} — {}", v.0, v.1, v.2);
    }
    assert!(failed.is_empty(), "checks failing on the panel fixture:\n{}", failed.join("\n"));
}

#[test]
fn the_design_judgment_rubric_loads_and_every_measure_item_has_a_check() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scenarios/design-judgment");
    let rubric = arena_spine::Rubric::load(&root.join("rubric.toml")).unwrap();
    let scenario = arena_spine::Scenario::load(&root.join("scenario.toml")).unwrap();
    assert_eq!(rubric.scenario_id, scenario.id);
    let measured = rubric.items.iter().filter(|i| i.tier == arena_spine::Tier::Measure).count();
    assert!(measured >= 15, "{measured} measure items");
    assert_eq!(scenario.screens.len(), 6);
    // The brief never names a trap.
    for word in ["trap", "group", "section", "virtual", "confirm", "undo", "align", "card"] {
        assert!(!scenario.prompt.to_lowercase().contains(word), "the brief says `{word}`");
    }
}
