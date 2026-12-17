//! `Table(cells = …)` — the current cell, spreadsheet-style — on
//! `host-mock`, in the virtualized table and the built one: a press
//! selects, a second press edits, the keys move and edit, the editor's save
//! decides whether the edit closes, and the cell stays current across a
//! reload. LumiTask #287 (CrewForge: the first click on an editable cell
//! opened its editor).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{
    CellRef, ColumnId, ColumnPin, CurrentCell, EnterMove, RowId, Table, TableCell, TableCellProps, TableCells,
    TableColumn, TableGroup, TableGroupProps, TableProps, TableRow, TableRowProps, VirtualRows,
};
use runtime_core::primitives::virtual_grid::Scrollport;
use runtime_core::{signal, ui, AppKeyEvent, Element, KeyPhase, Signal, TouchEvent, TouchId, TouchPhase, TouchPoint};

/// What the app's handlers heard.
#[derive(Default)]
struct Heard {
    /// The seed each editor opened with.
    opened: RefCell<Vec<Option<String>>>,
    saves: Cell<usize>,
    /// What the editor's save answers.
    accept: Cell<bool>,
    clears: RefCell<Vec<String>>,
    activates: RefCell<Vec<String>>,
    clicks: RefCell<Vec<usize>>,
    /// The Notes editor's field key handler (`CellEdit::field_keys`).
    field: RefCell<Option<Rc<dyn Fn(&runtime_core::KeyEvent) -> runtime_core::KeyOutcome>>>,
    notes_saves: Cell<usize>,
}

fn cells(current: Signal<Option<CurrentCell>>, heard: &Rc<Heard>, enter: EnterMove) -> TableCells {
    let (a, b, c, d) = (heard.clone(), heard.clone(), heard.clone(), heard.clone());
    TableCells::new(current)
        // An editor whose text field hands the table its keys, as a field on
        // iOS and Android must: those keep Return from the app's listener.
        .editor("notes", move |edit| {
            *d.field.borrow_mut() = Some(edit.field_keys());
            let d = d.clone();
            edit.on_save(move || {
                d.notes_saves.set(d.notes_saves.get() + 1);
                true
            });
            ui! { text { "NOTES EDITOR" } }
        })
        .enter_moves(enter)
        .editor("hours", move |edit| {
            a.opened.borrow_mut().push(edit.seed().map(str::to_string));
            let a = a.clone();
            edit.on_save(move || {
                a.saves.set(a.saves.get() + 1);
                a.accept.get()
            });
            let label = format!("EDITOR {}", edit.seed().unwrap_or("-"));
            ui! { text { label } }
        })
        .on_clear("hours", move |row| b.clears.borrow_mut().push(row.as_str().to_string()))
        .on_activate("done", move |row| c.activates.borrow_mut().push(row.as_str().to_string()))
}

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name").label("Name").width(100.0).pinned(ColumnPin::Left),
        TableColumn::new("hours").label("Hours").width(100.0),
        TableColumn::new("notes").label("Notes").width(300.0),
        TableColumn::new("done").label("Done").width(300.0),
    ]
}

const NAME: usize = 0;
const HOURS: usize = 1;
const NOTES: usize = 2;
const DONE: usize = 3;

fn at(row: &str, column: &str) -> CellRef {
    CellRef::new(row, column)
}

fn tap_at(h: &host_mock::Harness, node: host_mock::Node, t_ms: u64) {
    let handler = h
        .shared
        .touch_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == node)
        .map(|(_, f)| f.clone())
        .expect("the cell takes touches");
    for (phase, dt) in [(TouchPhase::Began, 0), (TouchPhase::Ended, 30)] {
        let ev = TouchEvent {
            id: TouchId(1),
            phase,
            position: TouchPoint::new(10.0, 10.0),
            window_position: TouchPoint::new(10.0, 10.0),
            timestamp_ns: (t_ms + dt) * 1_000_000,
            force: None,
        };
        h.world.enter(|| {
            handler(&ev);
        });
        h.flush();
    }
}

fn key_with(h: &host_mock::Harness, key: &str, shift: bool) {
    let code = match key {
        k if k.chars().count() == 1 => format!("Key{}", k.to_uppercase()),
        k => k.to_string(),
    };
    let down = AppKeyEvent { shift, ..AppKeyEvent::down(key, code.as_str()) };
    let up = AppKeyEvent { phase: KeyPhase::Up, ..down.clone() };
    h.world.enter(|| {
        runtime_shared::key_input::deliver(&down);
        runtime_shared::key_input::deliver(&up);
    });
    h.flush();
}

fn key(h: &host_mock::Harness, key: &str) {
    key_with(h, key, false)
}

// ---- the virtualized table -------------------------------------------------

struct Virtual {
    h: host_mock::Harness,
    _realized: runtime_scene::Realized<host_mock::Node>,
    rows: Signal<Vec<String>>,
    current: Signal<Option<CurrentCell>>,
    heard: Rc<Heard>,
}

fn virtual_table(count: usize, enter: EnterMove) -> Virtual {
    virtual_table_with(count, enter, |c| c)
}

/// [`virtual_table`], with `more` adding to its `TableCells`.
fn virtual_table_with(count: usize, enter: EnterMove, more: impl FnOnce(TableCells) -> TableCells) -> Virtual {
    let h = host_mock::Harness::new();
    runtime_vocabulary::backend::install_env_services(&h.backend);
    let heard = Rc::new(Heard { accept: Cell::new(true), ..Default::default() });
    let made = Cell::new(None);
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows = signal((0..count).map(|i| format!("r{i}")).collect::<Vec<String>>());
        let current = signal(None::<CurrentCell>);
        made.set(Some((rows, current)));
        let clicks = heard.clone();
        Table(TableProps {
            columns: columns(),
            cells: Some(more(cells(current, &heard, enter))),
            virtualized: Some(
                VirtualRows::new(
                    move || rows.with(|r| r.len()),
                    move |i| RowId::from(rows.with(|r| r[i].clone())),
                    move |i, col: &ColumnId| {
                        let s = format!("{} / {}", rows.with(|r| r.get(i).cloned()).unwrap_or_default(), col.as_str());
                        ui! { text { s } }
                    },
                )
                .row_height(40.0)
                .on_row_click(move |i| clicks.clicks.borrow_mut().push(i)),
            ),
            ..Default::default()
        })
    });
    let realized = h.mount(tree);
    h.flush();
    let (rows, current) = made.take().unwrap();
    Virtual { h, _realized: realized, rows, current, heard }
}

impl Virtual {
    /// Mount body cell `(col, row)` the way the grid does.
    fn cell(&self, col: usize, row: usize) -> host_mock::Node {
        let mount = self.h.virtual_grid(0).mount_cell;
        let (node, _) = self.h.world.enter(|| mount(col, row + 1));
        self.h.flush();
        node
    }

    fn current(&self) -> Option<CurrentCell> {
        self.current.with_untracked(|c| c.clone())
    }

    fn grid_node(&self) -> host_mock::Node {
        *self
            .h
            .shared
            .kinds
            .borrow()
            .iter()
            .find(|(_, k)| k.starts_with("virtual_grid"))
            .expect("the table mounted a virtual_grid")
            .0
    }
}

#[test]
fn regression_the_first_press_on_an_editable_cell_selects_it_and_the_second_edits() {
    let t = virtual_table(5, EnterMove::Down);
    let cell = t.cell(HOURS, 2);
    tap_at(&t.h, cell, 0);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "hours"))));
    assert!(t.heard.opened.borrow().is_empty(), "the first press opens no editor");
    assert!(!t.h.live_tree(cell).contains("EDITOR"));
    tap_at(&t.h, cell, 1_000);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r2", "hours"))));
    assert_eq!(*t.heard.opened.borrow(), vec![None], "a press keeps the value");
    assert!(t.h.live_tree(cell).contains("EDITOR -"), "{}", t.h.live_tree(cell));
}

#[test]
fn a_press_on_an_editable_cell_never_opens_the_row_but_others_still_do() {
    let t = virtual_table(5, EnterMove::Down);
    tap_at(&t.h, t.cell(HOURS, 1), 0);
    assert!(t.heard.clicks.borrow().is_empty(), "the editable column's press is the cell's");
    tap_at(&t.h, t.cell(DONE, 3), 1_000);
    assert_eq!(*t.heard.clicks.borrow(), vec![3]);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r3", "done"))), "and it selects the cell");
}

#[test]
fn the_keys_move_the_current_cell() {
    let t = virtual_table(5, EnterMove::Down);
    tap_at(&t.h, t.cell(NAME, 0), 0);
    key(&t.h, "ArrowRight");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r0", "hours"))));
    key(&t.h, "ArrowDown");
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "hours"))));
    key(&t.h, "End");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "done"))));
    key(&t.h, "Tab");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r3", "name"))), "Tab wraps to the next row");
    key_with(&t.h, "Tab", true);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "done"))), "Shift-Tab wraps back");
    key(&t.h, "Home");
    key(&t.h, "ArrowUp");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "name"))));
}

#[test]
fn keys_count_only_once_a_press_lands_in_the_table() {
    let t = virtual_table(5, EnterMove::Down);
    t.h.world.enter(|| t.current.set(Some(CurrentCell::selected(at("r0", "name")))));
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r0", "name"))), "arrows elsewhere on the page");
    tap_at(&t.h, t.cell(NAME, 0), 0);
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "name"))));
}

#[test]
fn enter_and_f2_edit_and_typing_replaces_the_value() {
    let t = virtual_table(5, EnterMove::Down);
    let cell = t.cell(HOURS, 1);
    tap_at(&t.h, cell, 0);
    key(&t.h, "F2");
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "hours"))));
    key(&t.h, "Escape");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))), "Escape cancels");
    assert_eq!(t.heard.saves.get(), 0, "without saving");
    key(&t.h, "7");
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "hours"))));
    assert_eq!(*t.heard.opened.borrow(), vec![None, Some("7".to_string())]);
    assert!(t.h.live_tree(cell).contains("EDITOR 7"), "{}", t.h.live_tree(cell));
    // A cell with no editor: typing does nothing.
    key(&t.h, "Escape");
    key(&t.h, "End");
    key(&t.h, "x");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "done"))));
}

#[test]
fn enter_saves_and_moves_down_unless_the_save_refuses() {
    let t = virtual_table(5, EnterMove::Down);
    tap_at(&t.h, t.cell(HOURS, 1), 0);
    key(&t.h, "Enter");
    t.heard.accept.set(false);
    key(&t.h, "Enter");
    assert_eq!(t.heard.saves.get(), 1);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "hours"))), "a refused save stays open");
    t.heard.accept.set(true);
    key(&t.h, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "hours"))), "saved, and down a row");
    // The grid mounts the cells in view; the editor opens in its cell.
    t.cell(HOURS, 2);
    key(&t.h, "Enter");
    key(&t.h, "Tab");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "notes"))), "Tab saves and goes right");
}

#[test]
fn enter_can_leave_the_selection_where_it_was() {
    let t = virtual_table(5, EnterMove::Stay);
    tap_at(&t.h, t.cell(HOURS, 1), 0);
    key(&t.h, "Enter");
    key(&t.h, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))));
}

#[test]
fn delete_clears_and_space_activates_through_the_app() {
    let t = virtual_table(5, EnterMove::Down);
    tap_at(&t.h, t.cell(HOURS, 3), 0);
    key(&t.h, "Delete");
    key(&t.h, "ArrowRight");
    key(&t.h, "ArrowRight");
    key(&t.h, " ");
    key(&t.h, "Enter");
    assert_eq!(*t.heard.clears.borrow(), vec!["r3"]);
    assert_eq!(*t.heard.activates.borrow(), vec!["r3", "r3"], "Space, and Enter on a column with no editor");
}

#[test]
fn the_current_cell_follows_its_row_across_a_reload() {
    let t = virtual_table(5, EnterMove::Down);
    tap_at(&t.h, t.cell(NAME, 2), 0);
    // A save reloads the rows: a new row lands on top.
    t.h.world.enter(|| t.rows.update(|r| std::iter::once("new".to_string()).chain(r.iter().cloned()).collect()));
    t.h.flush();
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "name"))));
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r3", "name"))), "moves from where r2 is now");
}

#[test]
fn moving_scrolls_the_current_cell_into_view_past_the_frozen_panes() {
    let t = virtual_table(20, EnterMove::Down);
    host_mock::set_virtual_grid_scrollport(t.grid_node(), Scrollport::overlay(400.0, 200.0));
    t.h.flush();
    tap_at(&t.h, t.cell(NAME, 0), 0);
    host_mock::take_handle_log();
    // 200px tall with a 40px header: rows 0–3 show; row 5 needs 80px.
    for _ in 0..5 {
        key(&t.h, "ArrowDown");
    }
    let log = host_mock::take_handle_log();
    assert!(log.iter().any(|l| l.starts_with("scroll_to 0 80 ")), "{log:?}");
    // Sideways, past the frozen name column: notes (200..500) and done
    // (500..800) in a 400px port.
    key(&t.h, "ArrowRight");
    key(&t.h, "ArrowRight");
    key(&t.h, "ArrowRight");
    let log = host_mock::take_handle_log();
    assert!(log.iter().any(|l| l.starts_with("scroll_to 400 ")), "{log:?}");
}

// ---- the built table -------------------------------------------------------

fn body(id: &str, texts: &[&str]) -> Element {
    TableRow(TableRowProps {
        id: Some(RowId::from(id)),
        children: texts
            .iter()
            .map(|t| {
                TableCell(TableCellProps { text: runtime_core::Reactive::Static(Some(t.to_string())), ..Default::default() })
            })
            .collect(),
        ..Default::default()
    })
}

fn head() -> Element {
    TableRow(TableRowProps {
        children: ["Name", "Hours", "Notes", "Done"]
            .iter()
            .map(|t| {
                TableCell(TableCellProps {
                    header: true,
                    text: runtime_core::Reactive::Static(Some(t.to_string())),
                    ..Default::default()
                })
            })
            .collect(),
        ..Default::default()
    })
}

struct Built {
    h: host_mock::Harness,
    _realized: runtime_scene::Realized<host_mock::Node>,
    current: Signal<Option<CurrentCell>>,
    collapsed: Signal<bool>,
    heard: Rc<Heard>,
}

fn built_table() -> Built {
    built_table_with(|c| c)
}

/// [`built_table`], with `more` adding to its `TableCells`.
fn built_table_with(more: impl FnOnce(TableCells) -> TableCells) -> Built {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    // The app-level pointer source, so a press outside the table reaches
    // its `on_pointer` listener (`mouse`).
    runtime_vocabulary::backend::install_env_services(&h.backend);
    let heard = Rc::new(Heard { accept: Cell::new(true), ..Default::default() });
    let made = Cell::new(None);
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        let current = signal(None::<CurrentCell>);
        let collapsed = signal(false);
        made.set(Some((current, collapsed)));
        Table(TableProps {
            columns: columns(),
            cells: Some(more(cells(current, &heard, EnterMove::Down))),
            children: vec![
                head(),
                body("a", &["alpha", "hours-a", "", ""]),
                TableGroup(TableGroupProps {
                    title: runtime_core::Reactive::Static("Folded".to_string()),
                    collapsed: Some(collapsed),
                    children: vec![body("b", &["bravo", "hours-b", "", ""])],
                    ..Default::default()
                }),
                body("c", &["charlie", "hours-c", "", ""]),
            ],
            ..Default::default()
        })
    });
    h.flush();
    let realized = h.mount(tree);
    h.flush();
    let (current, collapsed) = made.take().unwrap();
    Built { h, _realized: realized, current, collapsed, heard }
}

impl Built {
    fn current(&self) -> Option<CurrentCell> {
        self.current.with_untracked(|c| c.clone())
    }

    /// The body cells that take a press, by the text they show.
    fn cell(&self, text: &str) -> host_mock::Node {
        let nodes: Vec<host_mock::Node> = self.h.shared.touch_handlers.borrow().iter().map(|(n, _)| *n).collect();
        *nodes
            .iter()
            .find(|n| self.h.live_tree(**n).contains(text))
            .unwrap_or_else(|| panic!("no pressable cell shows {text:?}"))
    }
}

#[test]
fn a_built_table_selects_on_a_press_and_edits_on_the_next() {
    let t = built_table();
    let cell = t.cell("hours-a");
    tap_at(&t.h, cell, 0);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))));
    tap_at(&t.h, cell, 1_000);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("a", "hours"))));
    assert!(t.h.live_tree(cell).contains("EDITOR -"), "{}", t.h.live_tree(cell));
    key(&t.h, "Enter");
    assert_eq!(t.heard.saves.get(), 1);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("b", "hours"))), "down into the open group");
}

#[test]
fn a_built_table_passes_over_a_collapsed_groups_rows() {
    let t = built_table();
    tap_at(&t.h, t.cell("alpha"), 0);
    t.h.world.enter(|| t.collapsed.set(true));
    t.h.flush();
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("c", "name"))));
    key(&t.h, "ArrowUp");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "name"))));
}

/// The ring is a layer inside the cell: only the current cell holds one.
#[test]
fn only_the_current_cell_draws_the_ring() {
    let t = built_table();
    let rings: Rc<RefCell<HashMap<host_mock::Node, bool>>> = Rc::default();
    {
        let rings = rings.clone();
        t.h.set_style_line(move |node, rules| {
            let ring = rules.border_top_color.as_ref().and_then(|c| c.name()) == Some("color-focus-ring");
            rings.borrow_mut().insert(node, ring);
            format!("apply_style n{node}")
        });
    }
    let (a, c) = (t.cell("alpha"), t.cell("charlie"));
    let holds_ring = |cell: host_mock::Node| {
        fn walk(h: &host_mock::Harness, n: host_mock::Node, rings: &HashMap<host_mock::Node, bool>) -> bool {
            rings.get(&n).copied().unwrap_or(false) || h.children_of(n).into_iter().any(|c| walk(h, c, rings))
        }
        walk(&t.h, cell, &rings.borrow())
    };
    tap_at(&t.h, a, 0);
    assert!(holds_ring(a));
    assert!(!holds_ring(c));
    tap_at(&t.h, c, 1_000);
    assert!(!holds_ring(a), "the ring leaves the cell it was on");
    assert!(holds_ring(c));
}

fn field_key(t: &Virtual, key: &str) {
    let handler = t.heard.field.borrow().clone().expect("the editor took the field keys");
    let ev = runtime_core::KeyEvent {
        key: key.to_string(),
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
        selection_start: 0,
        selection_end: 0,
        ..Default::default()
    };
    t.h.world.enter(|| {
        handler(&ev);
    });
    t.h.flush();
}

/// iOS: Return pressed in the editor's text field never reached the
/// table's app-level key listener, so the edit could not be saved from the
/// keyboard. The field's own key handler now saves and moves.
#[test]
fn regression_return_in_the_editors_field_saves_without_the_app_listener() {
    let t = virtual_table(5, EnterMove::Down);
    let cell = t.cell(NOTES, 1);
    let below = t.cell(NOTES, 2);
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "notes"))));
    field_key(&t, "Enter");
    assert_eq!(t.heard.notes_saves.get(), 1);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "notes"))));
    // Escape from the field cancels. (A press reopens it: the field's Enter
    // ends with its task, which this test doesn't run; see
    // `a_key_the_field_took_stops_counting_once_its_press_is_over`.)
    tap_at(&t.h, below, 2_000);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r2", "notes"))));
    field_key(&t, "Escape");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "notes"))));
    assert_eq!(t.heard.notes_saves.get(), 1);
}

/// On the web the field's handler AND the app-level listener both hear a
/// key: with the field wired, the listener stands down, so one Enter is
/// one save and one move.
#[test]
fn an_editor_wired_to_its_field_is_not_saved_twice_by_one_key() {
    let t = virtual_table(5, EnterMove::Down);
    let cell = t.cell(NOTES, 1);
    t.cell(NOTES, 2);
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    key(&t.h, "Enter");
    assert_eq!(t.heard.notes_saves.get(), 0, "the app listener leaves it to the field");
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "notes"))));
    field_key(&t, "Enter");
    assert_eq!(t.heard.notes_saves.get(), 1);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "notes"))));
}

/// LumiTask #3120 (CrewForge, web): the field's handler runs first and the
/// app-level listener hears the same keydown after it. Enter saved in the
/// field, the cell went back to selected, and the listener's copy of that
/// Enter reopened the editor (with `EnterMove::Down`, on the cell below).
#[test]
fn regression_enter_in_the_field_then_its_app_level_copy_saves_once_and_stays_closed() {
    let t = virtual_table(5, EnterMove::Down);
    let cell = t.cell(NOTES, 1);
    t.cell(NOTES, 2);
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "notes"))));
    // One press, in the web's order.
    field_key(&t, "Enter");
    key(&t.h, "Enter");
    assert_eq!(t.heard.notes_saves.get(), 1);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "notes"))), "saved, moved down, not reopened");
    // The next Enter is the reader's own: it edits the selected cell.
    key(&t.h, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r2", "notes"))));
}

/// The Tab shape of #3120: the field saved and moved right, then the
/// listener's copy of the same Tab moved again.
#[test]
fn regression_tab_in_the_field_then_its_app_level_copy_moves_once() {
    let t = virtual_table(5, EnterMove::Down);
    let cell = t.cell(NOTES, 1);
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    field_key(&t, "Tab");
    key(&t.h, "Tab");
    assert_eq!(t.heard.notes_saves.get(), 1);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "done"))), "one step right");
}

/// Where the app-level listener never hears the field's keys (iOS,
/// Android), the mark #3120 leaves for the listener's copy must end with
/// the press: the reader's next Enter edits.
#[test]
fn a_key_the_field_took_stops_counting_once_its_press_is_over() {
    host_mock::pump::install_scheduler();
    let t = virtual_table(5, EnterMove::Stay);
    let cell = t.cell(NOTES, 1);
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    field_key(&t, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "notes"))));
    t.h.world.enter(host_mock::pump::pump_timers);
    t.h.flush();
    key(&t.h, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r1", "notes"))), "the next Enter is not swallowed");
}

// ---- the per-cell editable gate (LumiTask #3117) ----------------------------

/// CrewForge: a unit's field its type doesn't let it override sits in the
/// same column as rows that can be edited. Nothing could keep one row's
/// cell from opening its editor.
#[test]
fn regression_a_cell_the_gate_refuses_never_opens_its_editor() {
    let t = virtual_table_with(5, EnterMove::Down, |c| c.editable(|row, _| row.as_str() != "r1"));
    let locked = t.cell(HOURS, 1);
    tap_at(&t.h, locked, 0);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))), "still selectable");
    assert_eq!(*t.heard.clicks.borrow(), vec![1], "a refused cell's press is the row's too");
    key(&t.h, "Enter");
    key(&t.h, "F2");
    key(&t.h, "5");
    tap_at(&t.h, locked, 1_000);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))));
    assert!(t.heard.opened.borrow().is_empty(), "no editor opened");
    // The row below is editable.
    key(&t.h, "ArrowDown");
    key(&t.h, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::editing(at("r2", "hours"))));
}

#[test]
fn a_built_table_asks_the_gate_too() {
    let t = built_table_with(|c| c.editable(|row, column| !(row.as_str() == "a" && column.as_str() == "hours")));
    let a = t.cell("hours-a");
    tap_at(&t.h, a, 0);
    tap_at(&t.h, a, 1_000);
    key(&t.h, "Enter");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "a's hours stay read-only");
    let c = t.cell("hours-c");
    tap_at(&t.h, c, 2_000);
    tap_at(&t.h, c, 3_000);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("c", "hours"))));
}

// ---- columns kept out of the current cell (LumiTask #3118) -----------------

/// CrewForge: in a label | value table, Tab from a value went to the next
/// row's label and Left selected the label.
#[test]
fn regression_a_skipped_column_is_passed_over_by_the_keys() {
    let t = virtual_table_with(5, EnterMove::Down, |c| c.skip_column("name").skip_column("done"));
    tap_at(&t.h, t.cell(HOURS, 1), 0);
    key(&t.h, "ArrowLeft");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))), "nothing left of hours");
    key(&t.h, "ArrowRight");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "notes"))));
    key(&t.h, "Tab");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r2", "hours"))), "Tab wraps past done and name");
    key_with(&t.h, "Tab", true);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "notes"))), "Shift-Tab back to the row above");
    key(&t.h, "Home");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))));
    key(&t.h, "End");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "notes"))));
}

#[test]
fn a_skipped_columns_cell_draws_no_ring_and_its_press_leaves_the_current_cell() {
    let t = virtual_table_with(5, EnterMove::Down, |c| c.skip_column("done"));
    tap_at(&t.h, t.cell(HOURS, 1), 0);
    let done = t.cell(DONE, 1);
    tap_at(&t.h, done, 1_000);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))), "the press is the row's");
    assert_eq!(*t.heard.clicks.borrow(), vec![1]);
    // Even set from the app, a skipped cell draws nothing.
    let resting = t.h.live_tree(done);
    t.h.world.enter(|| t.current.set(Some(CurrentCell::selected(at("r1", "done")))));
    t.h.flush();
    assert_eq!(t.h.live_tree(done), resting, "no ring layer");
    // And the next move starts from the first column the cursor holds.
    key(&t.h, "ArrowRight");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("r1", "hours"))));
}

#[test]
fn a_built_table_passes_over_a_skipped_column() {
    let t = built_table_with(|c| c.skip_column("name"));
    tap_at(&t.h, t.cell("hours-a"), 0);
    key(&t.h, "ArrowLeft");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))));
    key(&t.h, "Home");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "home is the first cursor column");
}

// ---- a table rebuilt over a surviving current cell (#3214) ----------------

struct Rebuilt {
    h: host_mock::Harness,
    _realized: runtime_scene::Realized<host_mock::Node>,
    current: Signal<Option<CurrentCell>>,
    /// Which data the table shows; changing it rebuilds the table.
    data: Signal<u32>,
    heard: Rc<Heard>,
}

/// A built table inside a reactive branch on `data`, its `TableCells` (and
/// so its current cell) made above the branch, as an app keeps the
/// reader's place across a reload.
fn rebuilt_table() -> Rebuilt {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    let heard = Rc::new(Heard { accept: Cell::new(true), ..Default::default() });
    let made = Cell::new(None);
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        let current = signal(None::<CurrentCell>);
        let data = signal(0u32);
        made.set(Some((current, data)));
        let cells = cells(current, &heard, EnterMove::Down);
        let table = move |v: u32| {
            let suffix = if v == 0 { "" } else { "'" };
            Table(TableProps {
                columns: columns(),
                cells: Some(cells.clone()),
                children: vec![
                    head(),
                    body("a", &[&format!("alpha{suffix}"), &format!("hours-a{suffix}"), "", ""]),
                    body("b", &[&format!("bravo{suffix}"), &format!("hours-b{suffix}"), "", ""]),
                    body("c", &[&format!("charlie{suffix}"), &format!("hours-c{suffix}"), "", ""]),
                ],
                ..Default::default()
            })
        };
        ui! {
            view {
                match data.get() {
                    v => { table(*v) }
                }
            }
        }
    });
    h.flush();
    let realized = h.mount(tree);
    h.flush();
    let (current, data) = made.take().unwrap();
    Rebuilt { h, _realized: realized, current, data, heard }
}

impl Rebuilt {
    fn current(&self) -> Option<CurrentCell> {
        self.current.with_untracked(|c| c.clone())
    }

    fn cell(&self, text: &str) -> host_mock::Node {
        let nodes: Vec<host_mock::Node> = self.h.shared.touch_handlers.borrow().iter().map(|(n, _)| *n).collect();
        *nodes
            .iter()
            .find(|n| self.h.live_tree(**n) == text || self.h.live_tree(**n).contains(&format!("\"{text}\"")))
            .unwrap_or_else(|| panic!("no pressable cell shows {text:?}"))
    }

    fn reload(&self) {
        self.h.world.enter(|| self.data.set(self.data.peek() + 1));
        self.h.flush();
    }
}

#[test]
fn regression_a_rebuilt_table_keeps_the_keys_of_its_surviving_current_cell() {
    let t = rebuilt_table();
    tap_at(&t.h, t.cell("hours-a"), 0);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))));
    t.reload();
    assert!(t.h.live_tree(t.cell("hours-a'")).contains("hours-a'"), "the table was rebuilt");
    key(&t.h, "Enter");
    assert_eq!(
        t.current(),
        Some(CurrentCell::editing(at("a", "hours"))),
        "Enter on the surviving current cell opens its editor without another press"
    );
    assert_eq!(t.heard.opened.borrow().len(), 1);
}

#[test]
fn regression_a_rebuilt_tables_old_cursor_stops_hearing_keys() {
    let t = rebuilt_table();
    tap_at(&t.h, t.cell("hours-a"), 0);
    t.reload();
    t.reload();
    // One cursor hears the key: the ring moves one row, not one per table
    // ever built.
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("b", "hours"))));
}

// ---- leaving the table (LumiTask #3637) -------------------------------------

/// Where the tables in these tests sit on screen.
const TABLE_RECT: runtime_core::ViewportRect = runtime_core::ViewportRect { x: 0.0, y: 0.0, width: 800.0, height: 400.0 };
const INSIDE: (f32, f32) = (200.0, 200.0);
const OUTSIDE: (f32, f32) = (200.0, 600.0);

/// Put every node on the table's rect, so the table's frame reports it.
fn place_table(h: &host_mock::Harness) {
    let nodes: Vec<host_mock::Node> = h.shared.kinds.borrow().keys().copied().collect();
    for n in nodes {
        h.place(n, TABLE_RECT);
    }
}

/// An app-level mouse event, as the platform's pointer source sends it.
fn mouse(h: &host_mock::Harness, phase: runtime_core::PointerPhase, button: runtime_core::MouseButton, (x, y): (f32, f32)) {
    let sink = h.shared.pointer_sink.borrow().clone().expect("the table listens to the app's pointer");
    h.world.enter(|| sink.event(&runtime_core::AppPointerEvent { button: Some(button), ..runtime_core::AppPointerEvent::new(phase, x, y) }));
    h.flush();
}

/// A whole primary click at `at`: down and up, without running the task
/// after it.
fn click(h: &host_mock::Harness, at: (f32, f32)) {
    use runtime_core::{MouseButton, PointerPhase};
    mouse(h, PointerPhase::Down, MouseButton::Primary, at);
    mouse(h, PointerPhase::Up, MouseButton::Primary, at);
}

/// The task after the press's whole dispatch.
fn after_press(h: &host_mock::Harness) {
    h.world.enter(host_mock::pump::pump_timers);
    h.flush();
}

/// CrewForge #3637: once a cell was current, a press outside the table only
/// stopped its keys; the ring stayed on the cell for good. A press outside
/// now clears a selected cell, in the built table and the virtualized one,
/// once the press is over.
#[test]
fn regression_3637_a_press_outside_the_table_clears_the_selected_cell() {
    let t = built_table();
    place_table(&t.h);
    tap_at(&t.h, t.cell("hours-a"), 0);
    click(&t.h, OUTSIDE);
    assert_eq!(
        t.current(),
        Some(CurrentCell::selected(at("a", "hours"))),
        "still current while the press's click runs: a button outside the table reads it"
    );
    after_press(&t.h);
    assert_eq!(t.current(), None, "cleared once the press is over");

    host_mock::pump::install_scheduler();
    let v = virtual_table(5, EnterMove::Down);
    place_table(&v.h);
    tap_at(&v.h, v.cell(HOURS, 2), 0);
    click(&v.h, OUTSIDE);
    after_press(&v.h);
    assert_eq!(v.current(), None, "the virtualized table clears too");
}

#[test]
fn a_press_inside_the_table_or_with_another_button_keeps_the_cell() {
    let t = built_table();
    place_table(&t.h);
    tap_at(&t.h, t.cell("hours-a"), 0);
    click(&t.h, INSIDE);
    after_press(&t.h);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "a press inside the table");
    use runtime_core::{MouseButton, PointerPhase};
    mouse(&t.h, PointerPhase::Down, MouseButton::Secondary, OUTSIDE);
    mouse(&t.h, PointerPhase::Up, MouseButton::Secondary, OUTSIDE);
    after_press(&t.h);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "a right-click outside");
}

/// The app moved the cell while the press outside was down (a toolbar
/// button's own action): the press leaves the new cell alone.
#[test]
fn a_press_outside_leaves_a_cell_the_app_moved_meanwhile() {
    let t = built_table();
    place_table(&t.h);
    tap_at(&t.h, t.cell("hours-a"), 0);
    use runtime_core::{MouseButton, PointerPhase};
    mouse(&t.h, PointerPhase::Down, MouseButton::Primary, OUTSIDE);
    t.h.world.enter(|| t.current.set(Some(CurrentCell::selected(at("c", "hours")))));
    mouse(&t.h, PointerPhase::Up, MouseButton::Primary, OUTSIDE);
    after_press(&t.h);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("c", "hours"))));
}

#[test]
fn a_press_outside_leaves_an_open_editor_and_clear_on_leave_false_keeps_the_cell() {
    let t = built_table();
    place_table(&t.h);
    let cell = t.cell("hours-a");
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    click(&t.h, OUTSIDE);
    after_press(&t.h);
    assert_eq!(t.current(), Some(CurrentCell::editing(at("a", "hours"))), "the editor's press is its own");

    let t = built_table_with(|c| c.clear_on_leave(false));
    place_table(&t.h);
    tap_at(&t.h, t.cell("hours-a"), 0);
    click(&t.h, OUTSIDE);
    after_press(&t.h);
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "kept");
    key(&t.h, "Escape");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "Escape keeps it too");
}

/// CrewForge #3637: Escape on a selected cell did nothing (it only closed
/// an editor). It now takes the table back to no cell; in an editor it
/// still closes the editor first.
#[test]
fn regression_3637_escape_clears_a_selected_cell() {
    let t = built_table();
    let cell = t.cell("hours-a");
    tap_at(&t.h, cell, 0);
    tap_at(&t.h, cell, 1_000);
    key(&t.h, "Escape");
    assert_eq!(t.current(), Some(CurrentCell::selected(at("a", "hours"))), "the editor closes first");
    key(&t.h, "Escape");
    assert_eq!(t.current(), None, "then the selection clears");
    key(&t.h, "ArrowDown");
    assert_eq!(t.current(), None, "and the arrows have nothing to move");
}

// ---- the current cell on the cell's own styles (LumiTask #3643) ------------

const SELECTED_FILL: &str = "#123456";
const EDITING_FILL: &str = "#654321";

/// The app's look for the current cell, on `body_cell` through its
/// `cursor` axis: compounds with `row_hovered`, as the module docs say.
fn restyle_current_cell() {
    use idea_ui::{TableCursor, TableRowHovered, TableStyles};
    use runtime_core::{Color, StyleRules, Tokenized};
    TableStyles::restyle(|s| {
        for hovered in [TableRowHovered::Off, TableRowHovered::On] {
            for (state, fill) in [(TableCursor::Selected, SELECTED_FILL), (TableCursor::Editing, EDITING_FILL)] {
                s.body_cell().compound((state, hovered), |_| StyleRules {
                    background: Some(Tokenized::Literal(Color(fill.into()))),
                    ..Default::default()
                });
            }
        }
    });
}

type Applied = Rc<RefCell<HashMap<host_mock::Node, runtime_core::StyleRules>>>;

fn record_styles(h: &host_mock::Harness) -> Applied {
    let applied: Applied = Rc::default();
    let a = applied.clone();
    h.set_style_line(move |node, rules| {
        a.borrow_mut().insert(node, rules.clone());
        format!("apply_style n{node}")
    });
    applied
}

fn fill(applied: &Applied, node: host_mock::Node) -> Option<String> {
    applied.borrow().get(&node).and_then(|r| r.background.as_ref()).map(|c| c.resolve().0)
}

/// Whether `node` or anything under it last applied a style with a border.
fn draws_ring(h: &host_mock::Harness, applied: &Applied, node: host_mock::Node) -> bool {
    let ringed = |r: &runtime_core::StyleRules| r.border_top_color.as_ref().and_then(|c| c.name()) == Some("color-focus-ring")
        && r.border_top_width.as_ref().is_some_and(|w| w.resolve() > 0.0);
    applied.borrow().get(&node).is_some_and(ringed) || h.children_of(node).into_iter().any(|c| draws_ring(h, applied, c))
}

/// CrewForge #3643: an app could restyle only the `cell_cursor` layer over
/// the current cell, never the cell, so a selected fill sat over the value
/// as a wash and could not compose with the row's hover or tone. The cell
/// now carries `cursor: off | selected | editing`, and `ring(false)` turns
/// the table's own ring off.
#[test]
fn regression_3643_the_current_cell_carries_its_state_on_its_own_style() {
    // Restyled at boot, before the table builds, as an app does.
    let t = built_table_with(|c| {
        restyle_current_cell();
        c.ring(false)
    });
    let applied = record_styles(&t.h);
    let (a, c) = (t.cell("hours-a"), t.cell("hours-c"));
    tap_at(&t.h, a, 0);
    assert_eq!(fill(&applied, a).as_deref(), Some(SELECTED_FILL), "the selected cell's own fill");
    assert!(!draws_ring(&t.h, &applied, a), "ring(false): no ring layer");
    tap_at(&t.h, a, 1_000);
    assert_eq!(fill(&applied, a).as_deref(), Some(EDITING_FILL), "the editing arm");
    assert!(!draws_ring(&t.h, &applied, a), "the editor's layer draws no ring either");
    key(&t.h, "Escape");
    tap_at(&t.h, c, 2_000);
    assert_ne!(fill(&applied, a).as_deref(), Some(SELECTED_FILL), "the cell it left goes back");
    assert_eq!(fill(&applied, c).as_deref(), Some(SELECTED_FILL));
    t.h.world.enter(runtime_core::component_styles::__reset::<idea_ui::TableStyles>);
}

#[test]
fn regression_3643_a_virtualized_tables_current_cell_carries_its_state_too() {
    let t = virtual_table_with(5, EnterMove::Down, |c| {
        restyle_current_cell();
        c.ring(false)
    });
    let applied = record_styles(&t.h);
    let (here, below) = (t.cell(HOURS, 1), t.cell(HOURS, 2));
    tap_at(&t.h, here, 0);
    assert_eq!(fill(&applied, here).as_deref(), Some(SELECTED_FILL));
    assert!(!draws_ring(&t.h, &applied, here));
    key(&t.h, "ArrowDown");
    assert_ne!(fill(&applied, here).as_deref(), Some(SELECTED_FILL));
    assert_eq!(fill(&applied, below).as_deref(), Some(SELECTED_FILL));
    t.h.world.enter(runtime_core::component_styles::__reset::<idea_ui::TableStyles>);
}

/// Nothing changes for an app that doesn't opt in: the ring is the look,
/// and the cell's `cursor` arms are empty.
#[test]
fn the_ring_stays_the_default_look() {
    let t = built_table();
    let applied = record_styles(&t.h);
    let a = t.cell("hours-a");
    tap_at(&t.h, a, 0);
    assert!(draws_ring(&t.h, &applied, a));
    assert_ne!(fill(&applied, a).as_deref(), Some(SELECTED_FILL));
}
