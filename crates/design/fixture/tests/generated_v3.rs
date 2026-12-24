//! Generated format-3 components mounted: what a caller's change does to
//! one, which the round trip (`round_trip.rs`) can't show.

use design_fixture::v3_app_tokens::install_brand;
use design_fixture::v3_design::overview::Overview;
use design_fixture::v3_design::summary::{Summary, SummaryLayout, SummaryMode, SummaryRowsItem, SummaryRowsItemKind, SummaryStatus};
use host_mock::Harness;
use runtime_core::{signal, ui};

fn row(id: &str, name: &str) -> SummaryRowsItem {
    SummaryRowsItem {
        id: id.into(),
        kind: SummaryRowsItemKind::Team,
        late: false,
        mark: icons_lucide::FILE,
        name: name.into(),
        owner: name.into(),
    }
}

/// The text the ops since the last `clear_ops` drew.
fn drawn(h: &Harness) -> Vec<String> {
    h.flush();
    let ops = h.ops();
    h.clear_ops();
    ops
}

fn says(ops: &[String], text: &str) -> bool {
    ops.iter().any(|op| op.contains(text))
}

/// A caller's signals reach every form: templates, `if let`, `match`, a
/// chain of combinators and a list prop. The body runs once, so each
/// change redraws only what reads it.
#[test]
fn a_generated_component_follows_its_caller() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let (title, subtitle, mode, status, count, rows) = h.world.enter(|| {
        install_brand();
        (
            signal("Accounts".to_string()),
            signal(None::<String>),
            signal(SummaryMode::Compact),
            signal(SummaryStatus::Ok),
            signal(0),
            signal(Vec::<SummaryRowsItem>::new()),
        )
    });
    let _root = h.mount(h.world.enter(|| {
        ui! {
            Summary(
                title = title,
                subtitle = subtitle,
                active = "a",
                mode = mode,
                status = status,
                count = count,
                rows = rows,
                logo = icons_lucide::FOLDER,
                layout = SummaryLayout::Grid,
            ) {
                text { "child" }
            }
        }
    }));
    let ops = drawn(&h);
    for text in ["Accounts: 0 {open}", "No subtitle { yet }", "small", "grid", "quiet", "noted", "child"] {
        assert!(says(&ops, text), "{text}: {ops:#?}");
    }
    assert!(!says(&ops, "failing") && !says(&ops, " of "), "{ops:#?}");

    h.world.enter(|| title.set("People".into()));
    let ops = drawn(&h);
    assert!(says(&ops, "People: 0 {open}") && !says(&ops, "grid"), "only the title is redrawn: {ops:#?}");

    h.world.enter(|| subtitle.set(Some("All of them".into())));
    assert!(says(&drawn(&h), "All of them"));
    h.world.enter(|| subtitle.set(None));
    assert!(says(&drawn(&h), "No subtitle { yet }"));

    h.world.enter(|| mode.set(SummaryMode::Full));
    assert!(says(&drawn(&h), "People"), "the `match` arm for `full` says the title");

    h.world.enter(|| status.set(SummaryStatus::Failing));
    assert!(!says(&drawn(&h), "\"failing\""), "the count is still 0");
    h.world.enter(|| count.set(2));
    assert!(says(&drawn(&h), "\"failing\""));

    h.world.enter(|| rows.set(vec![row("a", "Ada"), row("b", "Bo")]));
    let ops = drawn(&h);
    assert!(says(&ops, "Ada of People") && says(&ops, "Bo of People"), "{ops:#?}");
    h.world.enter(|| rows.set(vec![row("a", "Ada"), row("c", "Cy")]));
    assert!(says(&drawn(&h), "Cy of People"));
}

/// The screen passes a value to each kind of prop and fills both slots.
#[test]
fn a_generated_screen_mounts() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let _root = h.mount(h.world.enter(|| {
        install_brand();
        ui! { Overview() }
    }));
    let ops = drawn(&h);
    for text in ["Overview: 3 {open}", "All accounts", "Welcome", "End"] {
        assert!(says(&ops, text), "{text}: {ops:#?}");
    }
}
