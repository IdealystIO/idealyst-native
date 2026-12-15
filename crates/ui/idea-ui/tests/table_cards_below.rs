//! `Table(cards_below = …)`: one virtualized table that draws its rows as
//! `TableCards` under a width and as the grid at or above it, from the same
//! columns and `VirtualRows`, switching as the viewport crosses the width.
//!
//! LumiTask #958: an app had to branch on the breakpoint itself and hand two
//! components the same columns and renderer.

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme, CardSlot, ColumnId, RowId, Table, TableColumn, TableProps, VirtualRows};
use runtime_core::{signal, ui, viewport_size, Breakpoint, ViewportSize};

const PHONE: f32 = 390.0;
const DESKTOP: f32 = 1280.0;

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name").label("Name").card(CardSlot::Title),
        TableColumn::new("role").label("Role").card(CardSlot::Field),
    ]
}

struct Fixture {
    h: Harness,
    _realized: runtime_scene::Realized<u32>,
}

fn mount(width: f32) -> Fixture {
    mount_with(width, |rows| rows)
}

fn mount_with(width: f32, extra: impl FnOnce(VirtualRows) -> VirtualRows) -> Fixture {
    let h = Harness::new();
    // The viewport is in before the first build, as a platform seeds it;
    // a write lands at the next flush.
    h.world.enter(|| viewport_size().set(ViewportSize::new(width, 800.0)));
    h.flush();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows = signal(vec!["Ada".to_string(), "Grace".to_string()]);
        let rows = VirtualRows::new(
            move || rows.with(|r| r.len()),
            move |i| RowId::from(i),
            move |i, col: &ColumnId| {
                let s = format!("{} / {}", rows.with(|r| r[i].clone()), col.as_str());
                ui! { text { s } }
            },
        );
        let rows = extra(rows);
        Table(TableProps {
            columns: columns(),
            virtualized: Some(rows),
            cards_below: Some(Breakpoint::Sm),
            ..Default::default()
        })
    });
    let realized = h.mount(tree);
    h.flush();
    Fixture { h, _realized: realized }
}

impl Fixture {
    /// Card lists built so far: the card list measures its cards' heights
    /// (the grid's own list helpers don't).
    fn lists(&self) -> usize {
        self.h.shared.virtualizers.borrow().iter().filter(|v| v.measure_sizes).count()
    }

    fn grids(&self) -> usize {
        self.h.shared.virtual_grids.borrow().len()
    }

    fn resize(&self, width: f32) {
        self.h.world.enter(|| viewport_size().set(ViewportSize::new(width, 800.0)));
        self.h.flush();
    }

    fn live(&self) -> String {
        self.h.live_roots().into_iter().map(|r| self.h.live_tree(r)).collect::<Vec<_>>().join("\n")
    }
}

#[test]
fn a_phone_draws_the_rows_as_cards_from_the_same_columns_and_rows() {
    let f = mount(PHONE);
    assert_eq!((f.lists(), f.grids()), (1, 0), "a card list, no grid");
    let i = f.h.shared.virtualizers.borrow().iter().position(|v| v.measure_sizes).expect("the card list");
    let list = f.h.virtualizer(i);
    assert_eq!(f.h.world.enter(|| (list.item_count)()), 2, "the rows' count");
    let _ = f.h.world.enter(|| (list.mount_item)(1));
    f.h.flush();
    let live = f.live();
    assert!(live.contains("Grace / name"), "the card's title is the rows' cell: {live}");
    assert!(live.contains("Grace / role"), "and its field cell");
    assert!(live.contains("Role"), "labelled with the column's label");
}

/// The card-only knobs ride on `VirtualRows`: an empty cell is left off the
/// card. The grid ignores them.
#[test]
fn virtual_rows_card_knobs_reach_the_cards() {
    let f = mount_with(PHONE, |rows| rows.cell_empty(|_, col| col.as_str() == "role"));
    let i = f.h.shared.virtualizers.borrow().iter().position(|v| v.measure_sizes).expect("the card list");
    let list = f.h.virtualizer(i);
    let _ = f.h.world.enter(|| (list.mount_item)(0));
    f.h.flush();
    let live = f.live();
    assert!(live.contains("Ada / name"), "{live}");
    assert!(!live.contains("Ada / role"), "the empty cell is not drawn: {live}");
}

#[test]
fn a_wide_screen_draws_the_grid() {
    let f = mount(DESKTOP);
    assert_eq!((f.lists(), f.grids()), (0, 1), "the grid, no card list");
}

#[test]
fn crossing_the_width_switches_form() {
    let f = mount(PHONE);
    assert_eq!((f.lists(), f.grids()), (1, 0));
    f.resize(DESKTOP);
    assert_eq!(f.grids(), 1, "widening builds the grid");
    f.resize(PHONE);
    assert_eq!(f.lists(), 2, "narrowing builds the cards again");
    f.resize(DESKTOP);
    assert_eq!(f.grids(), 2, "and the grid again, from the same props");
}

#[test]
fn narrow_card_reads_row_opacity_reactively() {
    let alpha = std::cell::Cell::new(None);
    let f = mount_with(PHONE, |rows| {
        let value = signal(0.25);
        alpha.set(Some(value));
        rows.row_opacity(move |i| if i == 1 { value.get() } else { 1.0 })
    });
    let applied = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = applied.clone();
    f.h.set_style_line(move |node, rules| {
        if let Some(value) = rules.opacity.as_ref() {
            seen.borrow_mut().push((node, *value.value()));
        }
        String::new()
    });
    let i = f.h.shared.virtualizers.borrow().iter().position(|v| v.measure_sizes).unwrap();
    let list = f.h.virtualizer(i);
    let _ = f.h.world.enter(|| (list.mount_item)(1));
    f.h.flush();
    let node = applied.borrow().iter().find(|(_, a)| *a == 0.25).unwrap().0;
    f.h.world.enter(|| alpha.get().unwrap().set(0.75));
    f.h.flush();
    assert!(applied.borrow().contains(&(node, 0.75)));
}
