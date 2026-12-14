//! `CellEdit::field_keys` where the app-level key listener never hears the
//! field's keys (iOS, Android): the table lets the listener's copy of a key
//! the field took pass (LumiTask #3120), and that must end with the press.
//! Its own binary: it installs a scheduler (process-wide, first call wins),
//! which `table_current_cell`'s tests run without.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{
    CellRef, ColumnId, CurrentCell, EnterMove, RowId, Table, TableCells, TableColumn, TableProps, VirtualRows,
};
use runtime_core::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_core::{
    signal, ui, AppKeyEvent, KeyEvent, KeyOutcome, KeyPhase, Signal, TouchEvent, TouchId, TouchPhase, TouchPoint,
};

type Queued = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

thread_local! {
    static TIMERS: RefCell<Vec<Queued>> = const { RefCell::new(Vec::new()) };
}

/// Queues `after_ms` until [`next_task`] runs it, like a browser's
/// `setTimeout(0)` after the event's dispatch.
struct QueueScheduler;

struct QueuedHandle(Queued);

impl ScheduleHandle for QueuedHandle {
    fn cancel(&mut self) {
        self.0.borrow_mut().take();
    }
}

impl Scheduler for QueueScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce()>) {
        f();
    }
    fn after_animation_frame(&self, _f: Box<dyn FnOnce()>) -> Box<dyn ScheduleHandle> {
        Box::new(QueuedHandle(Rc::new(RefCell::new(None))))
    }
    fn after_ms(&self, _delay_ms: i32, f: Box<dyn FnOnce()>) -> Box<dyn ScheduleHandle> {
        let slot: Queued = Rc::new(RefCell::new(Some(f)));
        TIMERS.with(|q| q.borrow_mut().push(slot.clone()));
        Box::new(QueuedHandle(slot))
    }
    fn raf_loop(&self, _f: Box<dyn FnMut()>) -> Box<dyn ScheduleHandle> {
        Box::new(QueuedHandle(Rc::new(RefCell::new(None))))
    }
}

fn next_task(h: &host_mock::Harness) {
    let tasks: Vec<Queued> = TIMERS.with(|q| std::mem::take(&mut *q.borrow_mut()));
    h.world.enter(|| {
        for slot in tasks {
            let f = slot.borrow_mut().take();
            if let Some(f) = f {
                f();
            }
        }
    });
    h.flush();
}

#[test]
fn a_key_the_field_took_stops_counting_once_its_press_is_over() {
    install_scheduler(Box::new(QueueScheduler));
    let h = host_mock::Harness::new();
    let field: Rc<RefCell<Option<Rc<dyn Fn(&KeyEvent) -> KeyOutcome>>>> = Rc::default();
    let saves = Rc::new(Cell::new(0));
    let made = Cell::new(None);
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        let current: Signal<Option<CurrentCell>> = signal(None);
        made.set(Some(current));
        let (field, saves) = (field.clone(), saves.clone());
        let cells = TableCells::new(current).enter_moves(EnterMove::Stay).editor("v", move |edit| {
            *field.borrow_mut() = Some(edit.field_keys());
            let saves = saves.clone();
            edit.on_save(move || {
                saves.set(saves.get() + 1);
                true
            });
            ui! { text { "EDITOR" } }
        });
        Table(TableProps {
            columns: vec![TableColumn::new("v").label("V").width(100.0)],
            cells: Some(cells),
            virtualized: Some(
                VirtualRows::new(|| 3, |i| RowId::from(format!("r{i}")), |_, _: &ColumnId| ui! { text { "x" } })
                    .row_height(40.0),
            ),
            ..Default::default()
        })
    });
    let _realized = h.mount(tree);
    h.flush();
    let current = made.take().unwrap();
    let now = || current.with_untracked(|c| c.clone());

    // Mount row 1's cell and press it twice: selected, then editing.
    let mount = h.virtual_grid(0).mount_cell;
    let (cell, _) = h.world.enter(|| mount(0, 2));
    h.flush();
    let handler = h
        .shared
        .touch_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == cell)
        .map(|(_, f)| f.clone())
        .expect("the cell takes touches");
    for t_ms in [0u64, 1_000] {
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
    assert_eq!(now(), Some(CurrentCell::editing(CellRef::new("r1", "v"))));

    // Return in the field, which the app-level listener never hears.
    let field_keys = field.borrow().clone().expect("the editor took the field keys");
    let ev = KeyEvent { key: "Enter".into(), ..Default::default() };
    h.world.enter(|| {
        field_keys(&ev);
    });
    h.flush();
    assert_eq!(saves.get(), 1);
    assert_eq!(now(), Some(CurrentCell::selected(CellRef::new("r1", "v"))));
    next_task(&h);

    // A later Enter on the selected cell is the reader's: it edits.
    let down = AppKeyEvent::down("Enter", "Enter");
    let up = AppKeyEvent { phase: KeyPhase::Up, ..down.clone() };
    h.world.enter(|| {
        runtime_shared::key_input::deliver(&down);
        runtime_shared::key_input::deliver(&up);
    });
    h.flush();
    assert_eq!(now(), Some(CurrentCell::editing(CellRef::new("r1", "v"))), "the next Enter is not swallowed");
}
