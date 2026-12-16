use arena_small_app::store::DeleteDialog;

#[test]
fn cancel_clears_only_pending_selection() {
    let mut dialog = DeleteDialog::default();
    dialog.cancel();
    dialog.open(3);
    assert_eq!(dialog.pending, Some(3));
    dialog.cancel();
    assert_eq!(dialog.pending, None);
    dialog.open(7);
    assert_eq!(dialog.pending, Some(7));
}
