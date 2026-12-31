//! What the date+time pickers hand the host when one half changes.
//!
//! `DateTimePicker` and `DateTimeInput` keep the date and the time as
//! two component-local signals and send the host one combined
//! `CivilDateTime`. A pick writes its half and commits in the same turn,
//! when that write is still staged: reading the half back with `peek`
//! returns the value from before the pick. So the commit is built from
//! the new half itself. These tests open each popup on `host-mock`,
//! pick a day or type a time, and check what the host received.

use std::cell::RefCell;
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::date_input::DateTimeInput;
use idea_ui::components::date_picker::DateTimePicker;
use idea_ui::date::{CivilDate, CivilDateTime, CivilTime};
use runtime_core::{signal, ui, Element, Signal};
use runtime_scene::Realized;

type Seen = Rc<RefCell<Vec<Option<CivilDateTime>>>>;

/// The host's side: a value signal and a log of every `on_change`.
fn host(initial: Option<CivilDateTime>) -> (Signal<Option<CivilDateTime>>, Seen) {
    (signal(initial), Rc::new(RefCell::new(Vec::new())))
}

fn recorder(value: Signal<Option<CivilDateTime>>, seen: &Seen) -> Rc<dyn Fn(Option<CivilDateTime>)> {
    let seen = seen.clone();
    Rc::new(move |v: Option<CivilDateTime>| {
        seen.borrow_mut().push(v);
        value.set(v);
    })
}

fn mount(harness: &host_mock::Harness, build: impl FnOnce() -> Element) -> Realized<u32> {
    let tree = harness.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = harness.mount(tree);
    harness.flush();
    realized
}

fn press(harness: &host_mock::Harness, label: &str) {
    harness.world.enter(|| harness.press_labelled(label));
    harness.flush();
}

fn type_time(harness: &host_mock::Harness, input: usize, text: &str) {
    let change = harness.text_input_change(input);
    harness.world.enter(|| (change)(text.to_string()));
    harness.flush();
}

fn at(date: CivilDate, h: u8, m: u8) -> CivilDateTime {
    CivilDateTime::new(date, CivilTime::new(h, m, 0).unwrap())
}

fn march_7() -> CivilDate {
    CivilDate::new(2026, 3, 7).unwrap()
}

/// The one commit the host saw, which must be the 7th of the month the
/// calendar opened on, at 14:00.
fn assert_picked_the_7th_at_two(seen: &Seen) {
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1, "one pick, one commit: {seen:?}");
    let dt = seen[0].expect("a picked day commits a value");
    assert_eq!(dt.date.day, 7, "the commit carries the day just picked: {dt:?}");
    assert_eq!(dt.time, CivilTime::new(14, 0, 0).unwrap(), "with the default time: {dt:?}");
}

#[test]
fn regression_date_time_picker_commits_the_day_just_picked() {
    let harness = host_mock::Harness::new();
    let (value, seen) = harness.world.enter(|| host(None));
    let on_change = recorder(value, &seen);
    let _tree = mount(&harness, || {
        ui! {
            DateTimePicker(
                value = value,
                on_change = on_change,
                placeholder = Some(String::from("When")),
                default_time = CivilTime::new(14, 0, 0).unwrap(),
            )
        }
    });
    press(&harness, "When");
    press(&harness, "7");
    assert_picked_the_7th_at_two(&seen);
}

#[test]
fn regression_date_time_picker_commits_the_time_just_typed() {
    let harness = host_mock::Harness::new();
    let (value, seen) = harness.world.enter(|| host(Some(at(march_7(), 14, 0))));
    let on_change = recorder(value, &seen);
    let _tree = mount(&harness, || {
        ui! {
            DateTimePicker(value = value, on_change = on_change)
        }
    });
    press(&harness, "2026-03-07 14:00");
    // The popup's TimeInput is the only text input on screen.
    type_time(&harness, 0, "09:30");
    assert_eq!(*seen.borrow(), vec![Some(at(march_7(), 9, 30))]);
}

#[test]
fn regression_date_time_input_commits_the_day_just_picked() {
    let harness = host_mock::Harness::new();
    let (value, seen) = harness.world.enter(|| host(None));
    let on_change = recorder(value, &seen);
    let _tree = mount(&harness, || {
        ui! {
            DateTimeInput(
                value = value,
                on_change = on_change,
                label = "Deadline".to_string(),
                default_time = CivilTime::new(14, 0, 0).unwrap(),
                test_id = "deadline",
            )
        }
    });
    open_date_time_input(&harness);
    press(&harness, "7");
    assert_picked_the_7th_at_two(&seen);
}

#[test]
fn regression_date_time_input_commits_the_time_just_typed() {
    let harness = host_mock::Harness::new();
    let (value, seen) = harness.world.enter(|| host(Some(at(march_7(), 14, 0))));
    let on_change = recorder(value, &seen);
    let _tree = mount(&harness, || {
        ui! {
            DateTimeInput(
                value = value,
                on_change = on_change,
                label = "Deadline".to_string(),
                test_id = "deadline",
            )
        }
    });
    open_date_time_input(&harness);
    // Input 0 is the typed field; the popup's TimeInput mounts after it.
    type_time(&harness, 1, "09:30");
    assert_eq!(*seen.borrow(), vec![Some(at(march_7(), 9, 30))]);
}

/// Open a `DateTimeInput`'s popup through its calendar button: glyph
/// only, so it shows no text to press by, and it is the field's only
/// pressable while the popup is shut.
fn open_date_time_input(harness: &host_mock::Harness) {
    let open = harness.press_handler(0);
    harness.world.enter(|| (open)());
    harness.flush();
}
