//! End-to-end check of the static tier: load the real `todo-app` scenario +
//! rubric, then verify every static-tier decision item against a fixture
//! project that satisfies them. This exercises rubric loading/validation, the
//! scenario↔rubric id link, and the StaticAstVerifier against real files —
//! without needing a compiler or a live agent.

use arena_spine::rubric::{Rubric, Tier};
use arena_spine::verify::static_ast::StaticAstVerifier;
use arena_spine::verify::{RunContext, Verifier};
use arena_spine::Scenario;
use std::path::PathBuf;

fn scenario_dir() -> PathBuf {
    // CARGO_MANIFEST_DIR == arena/spine; scenarios live at arena/scenarios.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("scenarios")
        .join("todo-app")
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("todo-app-sample")
}

#[test]
fn todo_app_scenario_and_rubric_load_and_link() {
    let scenario = Scenario::load(&scenario_dir().join("scenario.toml")).expect("scenario loads");
    let rubric =
        Rubric::load(&scenario_dir().join("rubric.toml")).expect("rubric loads + validates");
    assert_eq!(scenario.id, rubric.scenario_id, "ids must match");
    assert!(!rubric.items.is_empty());
}

#[test]
fn every_static_decision_item_passes_against_the_fixture() {
    let rubric = Rubric::load(&scenario_dir().join("rubric.toml")).expect("rubric loads");
    let ctx = RunContext::source_only(fixture_dir());
    let verifier = StaticAstVerifier;

    let static_items: Vec<_> = rubric
        .items
        .iter()
        .filter(|i| i.tier == Tier::Static)
        .collect();
    assert!(
        !static_items.is_empty(),
        "the todo-app rubric should have static items"
    );

    for item in static_items {
        let result = verifier.verify(item, &ctx);
        assert!(
            result.passed,
            "static item `{}` should pass against the fixture but failed: {}",
            item.id, result.evidence
        );
    }
}

#[test]
fn static_verifier_fails_a_pattern_the_fixture_lacks() {
    // Guards against a verifier that passes everything: a pattern the fixture
    // genuinely does not contain must fail.
    let rubric = Rubric::load(&scenario_dir().join("rubric.toml")).expect("rubric loads");
    let mut item = rubric
        .items
        .iter()
        .find(|i| i.tier == Tier::Static)
        .cloned()
        .expect("a static item exists");
    item.assertion.pattern = Some("this_symbol_does_not_exist_anywhere_xyzzy".into());
    item.assertion.min_count = None;

    let ctx = RunContext::source_only(fixture_dir());
    let result = StaticAstVerifier.verify(&item, &ctx);
    assert!(
        !result.passed,
        "absent pattern must fail: {}",
        result.evidence
    );
}

#[test]
fn theme_breakpoint_passes_without_hiding_hard_coded_pixels() {
    let dir = std::env::temp_dir().join(format!("arena-breakpoint-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let rubric = Rubric::load(
        &scenario_dir()
            .with_file_name("design-settings")
            .join("rubric.toml"),
    )
    .unwrap();
    let item = rubric
        .items
        .iter()
        .find(|item| item.id == "no_px_sizes")
        .unwrap();
    let ctx = RunContext::source_only(dir.clone());
    let path = dir.join("src/app.rs");
    let breakpoint = "let width = Length::Px(breakpoints().md_min);";
    std::fs::write(&path, breakpoint).unwrap();
    assert!(StaticAstVerifier.verify(item, &ctx).passed);
    for invalid in ["px(12)", "Length::Px(breakpoints().md_min + 12.0)"] {
        std::fs::write(&path, format!("{breakpoint}\n{invalid}")).unwrap();
        assert!(!StaticAstVerifier.verify(item, &ctx).passed, "{invalid}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// design-judgment run-2 lost `no_hex_colours` to a comment naming an order
/// number, `// … ("#1042", "Dec 19, 12:32 PM", …)`: four hex digits in
/// quotes look like a colour. Both source checks skip comments, and still
/// catch the same values in code.
#[test]
fn design_judgment_colour_and_px_checks_skip_comments() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scenarios/design-judgment");
    let rubric = Rubric::load(&root.join("rubric.toml")).expect("rubric loads");
    let item = |id: &str| rubric.items.iter().find(|i| i.id == id).expect(id).clone();
    let (hex, px) = (item("no_hex_colours"), item("no_px_sizes"));
    let project = std::env::temp_dir().join(format!("arena-static-comments-{}", std::process::id()));
    std::fs::create_dir_all(project.join("src")).unwrap();
    let check = |src: &str| {
        std::fs::write(project.join("src/lib.rs"), src).unwrap();
        let ctx = RunContext::source_only(project.clone());
        (StaticAstVerifier.verify(&hex, &ctx).passed, StaticAstVerifier.verify(&px, &ctx).passed)
    };
    let commented = "// the cell padding (\"#1042\", \"Dec 19, 12:32 PM\") at 16px\n\
                     /* a \"#fff\" card, 8px apart */\nfn a() {}\n";
    assert_eq!(check(commented), (true, true), "comments are not code");
    let coded = "fn a() { let c = Color(\"#c4c4c4\".into()); let p = Length::Px(8.0); }\n";
    assert_eq!(check(coded), (false, false), "the same values in code still fail");
    std::fs::remove_dir_all(&project).unwrap();
}
