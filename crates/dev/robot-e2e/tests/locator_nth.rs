//! `Locator::nth`: the conformance suite's "a flat_list row sits in its
//! slot" read the first row with `get_by_test_id("cap-row")`, a single
//! lookup. Since test ids became unique for a single lookup (#3370) that
//! resolves to no element when every row carries the id, so the test failed
//! on every platform. `nth(n)` picks the `n`th match in document order.

use host_mock::Harness;
use robot_e2e::{expect, Page};
use runtime_scene::realize;
use runtime_vocabulary::builders::view;
use runtime_vocabulary::robot::Robot;

#[test]
fn regression_a_repeated_test_id_resolved_to_no_element() {
    Robot::new().reset();
    let h = Harness::new();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(view().test_id("row").build())
                .child(view().test_id("row").build())
                .child(view().test_id("lone").build())
                .build(),
        )
    });
    let page = Page::new();
    let rows = page.get_by_test_id("row");

    assert!(rows.frame().unwrap_err().contains("resolved to no element"), "a single lookup stays ambiguous");
    expect(&rows).to_have_count(2).unwrap();
    assert_eq!(rows.nth(0).count(), 1);
    assert_eq!(rows.nth(1).count(), 1);
    assert_eq!(rows.nth(2).count(), 0, "past the last match");
    assert_eq!(page.get_by_test_id("lone").nth(0).count(), 1);
    Robot::new().reset();
}
