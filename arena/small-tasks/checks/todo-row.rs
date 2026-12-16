#[test]
fn seed_items_have_stable_order_and_ids() {
    let rows = arena_small_app::store::initial_todos();
    let actual: Vec<_> = rows.iter().map(|row| (row.id, row.title)).collect();
    assert_eq!(actual, [(1, "Plan"), (2, "Review"), (3, "Ship")]);
}
