#![cfg(feature = "server")]
use design_fixture::directory::CALLS;

#[test]
fn invite_retries_then_refreshes() {
    use host_mock::{pump, Harness};
    pump::install_executor();
    pump::install_scheduler();
    let h = Harness::new();
    let _mount = h.mount(h.world.enter(|| {
        design_fixture::brand::install();
        runtime_core::ui! {design_fixture::design::invite_screen::InviteScreen()}
    }));
    let settle = || {
        h.flush();
        h.world.enter(pump::pump_tasks);
        h.flush();
    };
    settle();
    assert_eq!(CALLS.get(), 1);
    h.world.enter(|| h.press_labelled("Invite"));
    settle();
    assert!(h.ops().iter().any(|op| op.contains("Enter a name")));
    assert_eq!(CALLS.get(), 2);
    h.clear_ops();
    let change = h.text_input_change(0);
    h.world.enter(|| change("Lin".into()));
    h.flush();
    h.clear_ops();
    h.world.enter(|| h.press_labelled("Invite"));
    settle();
    settle();
    assert_eq!(CALLS.get(), 4);
    assert!(h.ops().iter().any(|op| op.contains("Lin")));
}
