//! Generated format-3 components mounted: what a caller's change does to
//! one, which the round trip (`round_trip.rs`) can't show.

use design_fixture::v3_app_tokens::install_brand;
use design_fixture::v3_design::overview::Overview;
use design_fixture::v3_design::picker::{Picker, PickerOptionsItem, PickerOptionsItemKind, PickerSize};
use design_fixture::v3_design::row::Row;
use design_fixture::v3_design::summary::{Summary, SummaryLayout, SummaryMode, SummaryRowsItem, SummaryRowsItemKind, SummaryStatus};
use std::cell::RefCell;
use std::rc::Rc;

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

/// Press the control labelled `label`, as a tap would.
fn press(h: &Harness, label: &str) {
    let found = h.shared.a11y.borrow().iter().find(|(_, (props, _))| props.label.as_deref() == Some(label)).map(|(n, _)| *n);
    let on_press = h.shared.press_by_node.borrow()[&found.unwrap_or_else(|| panic!("no control labelled {label:?}"))].clone();
    h.world.enter(|| on_press());
    h.flush();
}

/// What the handlers of a mounted component reported, in order.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>);

impl Log {
    fn entry(&self, name: &'static str) -> impl Fn(String) + 'static {
        let log = self.0.clone();
        move |payload| log.borrow_mut().push(format!("{name} {payload}"))
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// T-22: the generated handlers run with the payloads the design says: a
/// value read when the event fires, a payload mapped, passed on whole
/// through another component, and its values swapped.
#[test]
fn t22_generated_handlers_carry_their_payloads() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let log = Log::default();
    let (change, rename, moved) = (log.entry("change"), log.entry("rename"), log.entry("moved"));
    let (save, open) = (log.entry("save"), log.entry("open"));
    let (id, checked) = h.world.enter(|| (signal("a".to_string()), signal(false)));
    let _root = h.mount(h.world.enter(|| {
        install_brand();
        ui! {
            Row(
                id = id,
                checked = checked,
                open = true,
                on_change = move |on| change(on.to_string()),
                on_rename = move |id, name| rename(format!("{id} {name}")),
                on_moved = move |x, y| moved(format!("{x} {y}")),
                on_save = move |id| save(id),
                on_open = move || open("it".into()),
            )
        }
    }));
    h.flush();

    press(&h, "Flip");
    assert_eq!(log.take(), ["change true"]);
    h.world.enter(|| checked.set(true));
    h.flush();
    press(&h, "Flip");
    assert_eq!(log.take(), ["change false"], "the value is read when the event fires");

    h.world.enter(|| id.set("b".into()));
    h.flush();
    let type_name = h.text_input_change(0);
    h.world.enter(|| type_name("New".into()));
    h.flush();
    assert_eq!(log.take(), ["rename b New"]);

    // Nobody binds `on_remove`, so its control isn't drawn.
    assert!(h.a11y_by_label("Remove").is_none());
    press(&h, "Open");
    assert_eq!(log.take(), ["open it"]);

    press(&h, "Swapped move");
    press(&h, "Plain move");
    assert_eq!(log.take(), ["moved 2.5 1", "moved 1 2.5"]);
}

/// T-22: a list runs in order, and a record, a choice and a whole number
/// arrive as the types their values have.
#[test]
fn t22_generated_events_carry_their_values_types() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let log = Log::default();
    let (pick, kind, resize, count) = (log.entry("pick"), log.entry("kind"), log.entry("resize"), log.entry("count"));
    let _root = h.mount(h.world.enter(|| {
        install_brand();
        let options = vec![PickerOptionsItem { id: "o1".into(), kind: PickerOptionsItemKind::Folder, label: "One".into() }];
        ui! {
            Picker(
                options = options,
                count = 7,
                on_pick = move |o| pick(o.id),
                on_kind = move |k| kind(format!("{k:?}")),
                on_resize = move |s: PickerSize| resize(format!("{s:?}")),
                on_count = move |n: i32| count(n.to_string()),
            )
        }
    }));
    h.flush();
    for control in ["One", "Grow", "Same", "Reset"] {
        press(&h, control);
    }
    assert_eq!(log.take(), ["pick o1", "kind Folder", "resize Lg", "count 7", "count 0"]);
}
