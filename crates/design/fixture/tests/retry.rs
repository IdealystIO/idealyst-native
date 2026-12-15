#[test]
fn retry_and_search() {
    use host_mock::{pump, Harness};
    pump::install_executor();
    pump::install_scheduler();
    let h = Harness::new();
    let _mount = h.mount(h.world.enter(|| {
        design_fixture::design::members_screen_slots::FAIL.set(true);
        design_fixture::brand::install();
        runtime_core::ui! {design_fixture::design::members_screen::MembersScreen()}
    }));
    h.flush();
    let shows = |text: &str| assert!(h.ops().iter().any(|op| op.contains(text)), "missing {text}");
    let settle = || {
        h.world.enter(pump::pump_tasks);
        h.flush();
    };
    shows("Loading members");
    settle();
    shows("Offline");
    h.clear_ops();
    h.world.enter(|| h.press_labelled("Try again"));
    h.flush();
    settle();
    shows("Ada");
    h.clear_ops();
    let change = h.text_input_change(0);
    h.world.enter(|| change("xyz".into()));
    h.flush();
    settle();
    shows("No matching members");
}
