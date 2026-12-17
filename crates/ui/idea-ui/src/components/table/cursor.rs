//! The table's current cell, spreadsheet-style (`Table(cells = Some(…))`):
//! a click selects a cell, the keyboard moves the selection, and Enter, F2,
//! a second click or typing edits it through the column's editor.
//!
//! The pieces:
//!
//! - [`TableCells`] — what the app hands the table: the [`CurrentCell`]
//!   signal it owns, and per column an editor, a clear and an activate.
//! - [`CellGrid`] — how the cursor sees a table's rows and columns, so the
//!   built table and the virtualized one share [`step`] and [`Cursor`].
//! - [`Cursor`] — the controller: presses, keys, edits, the reveal.
//! - [`cursor_layer`] — what a cell draws while it is current: the ring,
//!   or the editor over the cell's content.
//!
//! Keys come through the app-level `on_key`, since a table cell is not a
//! focusable node. They count only while the table is ENGAGED — the last
//! pointer press landed inside it (or on one of its cells), which a table
//! rebuilt over the same current-cell signal inherits — and, while a
//! cell is merely selected, only while no text field holds the keyboard:
//! otherwise arrows pressed in a search box elsewhere would move the table.
//!
//! Leaving the table clears a selected cell, as a spreadsheet's click away
//! does ([`TableCells::clear_on_leave`], on by default): a mouse press
//! outside the table's frame and Escape on the selected cell both set the
//! current cell to `None`. The press clears only once it has been handled
//! (after its release and the click it makes), so a toolbar button outside
//! the table still reads the cell it acts on. An open editor is never
//! cleared this way: Escape closes it first, and a press outside is the
//! editor's own (a pick from its menu).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_core::scheduling::ScheduledTask;
use runtime_core::{
    memo, text_entry_focused, ui, AppKeyEvent, AppPointerEvent, Element, KeyEvent, KeyOutcome, KeyPhase,
    PointerOutcome, PointerPhase,
    Ref, Signal, StyleApplication, ViewHandle, WheelDefault,
};

use super::styles::{TableCursor, TableSlotStyles, TableStyles};
use super::{ColumnId, RowId};

/// One cell of a table: its row and its column.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CellRef {
    pub row: RowId,
    pub column: ColumnId,
}

impl CellRef {
    pub fn new(row: impl Into<RowId>, column: impl Into<ColumnId>) -> Self {
        CellRef { row: row.into(), column: column.into() }
    }
}

/// The table's current cell, and whether it is being edited — the value of
/// the signal an app hands [`TableCells::new`]. Keyed by row id and column
/// id, so it survives the rows being reloaded or rebuilt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentCell {
    pub cell: CellRef,
    /// The column's editor is open in the cell.
    pub editing: bool,
}

impl CurrentCell {
    /// `cell`, selected.
    pub fn selected(cell: CellRef) -> Self {
        CurrentCell { cell, editing: false }
    }

    /// `cell`, with its editor open.
    pub fn editing(cell: CellRef) -> Self {
        CurrentCell { cell, editing: true }
    }
}

/// Where Enter leaves the selection after it saves an edit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnterMove {
    /// The cell below, as Google Sheets and Excel do.
    #[default]
    Down,
    /// The cell that was edited, as Airtable does.
    Stay,
}

/// A column's editor: builds what the cell shows while it is edited.
pub type CellEditor = Rc<dyn Fn(&CellEdit) -> Element>;

/// What a column's editor is handed when its cell opens — see
/// [`TableCells::editor`].
#[derive(Clone)]
pub struct CellEdit {
    row: RowId,
    column: ColumnId,
    index: Option<usize>,
    seed: Option<String>,
    cursor: Weak<Cursor>,
}

impl CellEdit {
    /// The edited row.
    pub fn row(&self) -> &RowId {
        &self.row
    }

    /// The edited column.
    pub fn column(&self) -> &ColumnId {
        &self.column
    }

    /// The row's index, in a virtualized table (`VirtualRows`); `None` in a
    /// built one, where rows are known by id.
    pub fn index(&self) -> Option<usize> {
        self.index
    }

    /// The character typed to open the editor, which REPLACES the value:
    /// start the editor's text with it. `None` when it opened on Enter, F2
    /// or a click, which keep the value.
    pub fn seed(&self) -> Option<&str> {
        self.seed.as_deref()
    }

    /// The table calls `save` when the reader saves — Enter, Tab or
    /// Shift-Tab — and leaves the editor only when it returns `true`; a
    /// value that does not validate returns `false` and the editor stays
    /// open. Writing the value to the server is the app's; the table only
    /// asks.
    ///
    /// An editor that registers no save (a menu of choices, a calendar)
    /// keeps Enter and Tab for itself, and calls [`finish`](Self::finish)
    /// once the value is picked.
    pub fn on_save(&self, save: impl Fn() -> bool + 'static) {
        if let Some(c) = self.cursor.upgrade() {
            *c.save.borrow_mut() = Some(Rc::new(save));
        }
    }

    /// The table's editing keys for the editor's own text field: pass it as
    /// the field's `on_key_down`. Enter, Tab, Shift-Tab and Escape then
    /// save, move and cancel from inside the field. A text field on iOS and
    /// Android keeps its keys (Return included) from the app-level key
    /// listener the table otherwise hears them through, so an editor with a
    /// text field should always pass this. On the web and desktop the
    /// app-level listener hears the same press after the field: the table
    /// lets that copy pass, so one Enter saves once and moves once.
    ///
    /// ```ignore
    /// ui! { Field(value = text, autofocus = true, on_key_down = Some(edit.field_keys())) }
    /// ```
    pub fn field_keys(&self) -> Rc<dyn Fn(&KeyEvent) -> KeyOutcome> {
        if let Some(c) = self.cursor.upgrade() {
            c.field_keys.set(true);
        }
        let cursor = self.cursor.clone();
        Rc::new(move |ev: &KeyEvent| match cursor.upgrade() {
            Some(c) => {
                let out = c.edit_key(&ev.key, ev.shift, !ev.alt && !ev.ctrl && !ev.meta);
                if out == KeyOutcome::PreventDefault {
                    c.field_took(&ev.key);
                }
                out
            }
            None => KeyOutcome::Default,
        })
    }

    /// Close the editor, back to the cell selected — after the editor saved
    /// on its own (a pick from a menu).
    pub fn finish(&self) {
        if let Some(c) = self.cursor.upgrade() {
            c.leave_edit(&self.row, &self.column);
        }
    }

    /// Close the editor without saving, back to the cell selected.
    pub fn cancel(&self) {
        self.finish();
    }
}

/// A table's current cell and its editors — `Table(cells = Some(…))`. See
/// the module docs of `Table`, "The current cell".
///
/// ```ignore
/// let current = signal(None::<CurrentCell>);
/// Table(
///     cells = Some(
///         TableCells::new(current)
///             .editor("hours", move |edit| hours_editor(edit))
///             .on_clear("hours", move |row| clear_hours(row))
///             .on_activate("done", move |row| toggle_done(row)),
///     ),
///     …
/// )
/// ```
#[derive(Clone, runtime_core::Remote)]
pub struct TableCells {
    pub(super) current: Signal<Option<CurrentCell>>,
    pub(super) enter_moves: EnterMove,
    pub(super) editors: Vec<(ColumnId, CellEditor)>,
    pub(super) clears: Vec<(ColumnId, Rc<dyn Fn(&RowId)>)>,
    pub(super) activates: Vec<(ColumnId, Rc<dyn Fn(&RowId)>)>,
    pub(super) gate: Option<Rc<dyn Fn(&RowId, &ColumnId) -> bool>>,
    pub(super) skipped: Vec<ColumnId>,
    pub(super) clear_on_leave: bool,
    pub(super) ring: bool,
}

impl TableCells {
    /// The table's current cell lives in `current`: read it to know where
    /// the reader is, set it to move them. Make it where the table's rows
    /// are not rebuilt, so the cell stays current across a reload.
    pub fn new(current: Signal<Option<CurrentCell>>) -> Self {
        TableCells {
            current,
            enter_moves: EnterMove::Down,
            editors: Vec::new(),
            clears: Vec::new(),
            activates: Vec::new(),
            gate: None,
            skipped: Vec::new(),
            clear_on_leave: true,
            ring: true,
        }
    }

    /// Whether leaving the table clears a selected cell: a mouse press
    /// outside the table, or Escape on the selected cell, sets the current
    /// cell to `None`, as a click away does in a spreadsheet. Default
    /// `true`. Turn it off when something outside the table acts on the
    /// current cell over more than one press (a toolbar menu whose item
    /// edits the selected cell).
    ///
    /// The press clears once it has been handled, so a button outside the
    /// table still reads the cell from its `on_click`; and only if nothing
    /// moved the cell meanwhile. A finger tap outside the table does not
    /// clear it: there is no app-level touch listener to hear it.
    pub fn clear_on_leave(mut self, on: bool) -> Self {
        self.clear_on_leave = on;
        self
    }

    /// Whether the table draws the current cell's look itself: a ring over
    /// the selected cell, and the ring and the table's fill behind an open
    /// editor. Default `true`. Turn it off when the app styles the cell
    /// through `body_cell`'s `cursor` axis ([`TableCursor`](super::styles::TableCursor)),
    /// a fill behind the value or an inset ring that composes with the
    /// row's hover, tone and frozen column:
    ///
    /// ```ignore
    /// TableStyles::restyle(|s| {
    ///     // Compounds: the row's resting `transparent`, its tone and a
    ///     // frozen column's surface sort after the `cursor` axis.
    ///     for hovered in [TableRowHovered::Off, TableRowHovered::On] {
    ///         s.body_cell().compound((TableCursor::Selected, hovered), |t| StyleRules {
    ///             background: Some(t.color.surface_alt()),
    ///             ..Default::default()
    ///         });
    ///     }
    /// });
    /// TableCells::new(current).ring(false)
    /// ```
    ///
    /// The editor still opens over the cell's content, now without a fill
    /// of its own: the cell's `editing` arm shows through around it, so
    /// give the editor an opaque control (a `Field`) or the arm a fill.
    pub fn ring(mut self, on: bool) -> Self {
        self.ring = on;
        self
    }

    /// Where Enter leaves the selection after saving an edit.
    pub fn enter_moves(mut self, to: EnterMove) -> Self {
        self.enter_moves = to;
        self
    }

    /// Make `column`'s cells editable: `editor` builds what the cell shows
    /// while it is edited, drawn over the cell's content. Give it the
    /// [`CellEdit`]'s save with [`CellEdit::on_save`].
    pub fn editor(mut self, column: impl Into<ColumnId>, editor: impl Fn(&CellEdit) -> Element + 'static) -> Self {
        self.editors.push((column.into(), Rc::new(editor)));
        self
    }

    /// Delete or Backspace on a selected cell of `column` calls `clear`
    /// with its row.
    pub fn on_clear(mut self, column: impl Into<ColumnId>, clear: impl Fn(&RowId) + 'static) -> Self {
        self.clears.push((column.into(), Rc::new(clear)));
        self
    }

    /// Space on a selected cell of `column` — and Enter, when the column has
    /// no editor — calls `activate` with its row: a checkbox's toggle.
    pub fn on_activate(mut self, column: impl Into<ColumnId>, activate: impl Fn(&RowId) + 'static) -> Self {
        self.activates.push((column.into(), Rc::new(activate)));
        self
    }

    /// Which cells of the editor columns open their editor: `gate` answers
    /// for one row's cell, read when an edit would open (Enter, F2, a typed
    /// character, a second press). A cell it refuses stays selectable and
    /// behaves as a cell of a column without an editor: Enter calls the
    /// column's `on_activate`, a typed character does nothing, and a press
    /// also runs the row's click. Without a gate every cell of an editor
    /// column opens. An editor already open stays open if the answer
    /// changes.
    ///
    /// ```ignore
    /// TableCells::new(current)
    ///     .editor("rate", rate_editor)
    ///     .editable(move |row, _column| can_edit.with(|ids| ids.contains(row)))
    /// ```
    pub fn editable(mut self, gate: impl Fn(&RowId, &ColumnId) -> bool + 'static) -> Self {
        self.gate = Some(Rc::new(gate));
        self
    }

    /// Keep `column` out of the current cell: arrows, Home / End and Tab
    /// pass over it, its cells draw no ring, and a press on one is the
    /// cell's and the row's own (a ⋯ menu, the row's click) without moving
    /// the current cell. For a label column beside the values, a filler,
    /// the row-actions column.
    pub fn skip_column(mut self, column: impl Into<ColumnId>) -> Self {
        self.skipped.push(column.into());
        self
    }

    /// Whether a cell of `column` can be current (not [`skip_column`](Self::skip_column)).
    pub(super) fn holds(&self, column: &ColumnId) -> bool {
        !self.skipped.contains(column)
    }

    fn editor_of(&self, column: &ColumnId) -> Option<CellEditor> {
        self.editors.iter().find(|(c, _)| c == column).map(|(_, e)| e.clone())
    }

    fn clear_of(&self, column: &ColumnId) -> Option<Rc<dyn Fn(&RowId)>> {
        self.clears.iter().find(|(c, _)| c == column).map(|(_, f)| f.clone())
    }

    fn activate_of(&self, column: &ColumnId) -> Option<Rc<dyn Fn(&RowId)>> {
        self.activates.iter().find(|(c, _)| c == column).map(|(_, f)| f.clone())
    }
}

/// How the cursor sees a table: its author columns in order, and its body
/// rows by index. Read untracked — the cursor asks from key handlers.
pub(super) trait CellGrid {
    /// The columns a cell can be current in, left to right.
    fn columns(&self) -> Vec<ColumnId>;
    fn len(&self) -> usize;
    /// Row `i`'s id, or `None` for a row that can't hold the cursor (a
    /// group's band, a row without an id).
    fn row_id(&self, i: usize) -> Option<RowId>;
    /// Whether row `i` is folded away (a collapsed group, `VirtualRows::hidden`).
    fn hidden(&self, _i: usize) -> bool {
        false
    }
    fn index_of(&self, id: &RowId) -> Option<usize> {
        (0..self.len()).find(|&i| self.row_id(i).as_ref() == Some(id))
    }
}

/// One move of the current cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Left,
    Right,
    Up,
    Down,
    /// The row's first column.
    Home,
    /// The row's last column.
    End,
    /// Tab: right, wrapping to the next row's first column.
    Next,
    /// Shift-Tab: left, wrapping to the previous row's last column.
    Prev,
}

/// Where `step` takes the current cell from `from`, or `None` at the edge.
/// Rows that can't hold the cursor (no id, folded away) are passed over. A
/// column that is no longer in the table starts the move at the first.
pub(super) fn step(grid: &dyn CellGrid, from: &CellRef, step: Step) -> Option<CellRef> {
    let cols = grid.columns();
    if cols.is_empty() {
        return None;
    }
    let row = grid.index_of(&from.row)?;
    let col = cols.iter().position(|c| *c == from.column).unwrap_or(0);
    let usable = |i: usize| (!grid.hidden(i)).then(|| grid.row_id(i)).flatten();
    let below = |from: usize| (from + 1..grid.len()).find_map(|i| usable(i));
    let above = |from: usize| (0..from).rev().find_map(|i| usable(i));
    let at = |row: RowId, c: usize| Some(CellRef { row, column: cols[c].clone() });
    match step {
        Step::Left => (col > 0).then(|| at(from.row.clone(), col - 1)).flatten(),
        Step::Right => (col + 1 < cols.len()).then(|| at(from.row.clone(), col + 1)).flatten(),
        Step::Home => at(from.row.clone(), 0),
        Step::End => at(from.row.clone(), cols.len() - 1),
        Step::Up => above(row).and_then(|r| at(r, col)),
        Step::Down => below(row).and_then(|r| at(r, col)),
        Step::Next if col + 1 < cols.len() => at(from.row.clone(), col + 1),
        Step::Next => below(row).and_then(|r| at(r, 0)),
        Step::Prev if col > 0 => at(from.row.clone(), col - 1),
        Step::Prev => above(row).and_then(|r| at(r, cols.len() - 1)),
    }
}

/// The scroll offset that shows `[start, start + len)` (content px) in a
/// port `port` long whose first `lead` px and last `trail` px are covered
/// by frozen panes (a header, frozen columns), moving `offset` as little as
/// it takes. Never below 0.
pub(super) fn reveal_span(offset: f32, start: f32, len: f32, port: f32, lead: f32, trail: f32) -> f32 {
    let next = if start < offset + lead {
        start - lead
    } else if start + len > offset + port - trail {
        // Longer than the open part: show its start.
        (start + len - port + trail).min(start - lead)
    } else {
        offset
    };
    next.max(0.0)
}

/// What a cell draws for the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellMode {
    Off,
    Selected,
    Editing,
}

/// The `body_cell` `cursor` arm a cell in `mode` takes.
pub(super) fn cell_axis(mode: CellMode) -> TableCursor {
    match mode {
        CellMode::Off => TableCursor::Off,
        CellMode::Selected => TableCursor::Selected,
        CellMode::Editing => TableCursor::Editing,
    }
}

impl CellMode {
    pub(super) fn of(current: &Option<CurrentCell>, row: &RowId, column: &ColumnId) -> CellMode {
        match current {
            Some(c) if c.cell.row == *row && c.cell.column == *column => {
                if c.editing {
                    CellMode::Editing
                } else {
                    CellMode::Selected
                }
            }
            _ => CellMode::Off,
        }
    }
}

runtime_tls::thread_local! {
    /// The current-cell signal of the table the last press landed in: its
    /// keys count, every other table's don't. Keyed by the signal, not by
    /// a `Cursor`, because a table rebuilt over a surviving current cell (a
    /// reload under an app that keeps `current` above the rebuild) makes a
    /// new cursor, and the reader's last press is still in that table: a
    /// flag on the cursor started the rebuilt table deaf to Enter and typing
    /// until the next press (#3214). One slot: a press lands in at most one
    /// table.
    static KEYS_OWNER: Cell<Option<Signal<Option<CurrentCell>>>> = const { Cell::new(None) };
}

/// The controller — see the module docs. One per table.
pub(super) struct Cursor {
    cells: TableCells,
    grid: Rc<dyn CellGrid>,
    /// The character that opened the editor, for its [`CellEdit::seed`].
    seed: RefCell<Option<String>>,
    /// The open editor's save ([`CellEdit::on_save`]).
    save: RefCell<Option<Rc<dyn Fn() -> bool>>>,
    /// The open editor's field hands the table its keys
    /// ([`CellEdit::field_keys`]); the app-level listener stands down.
    field_keys: Cell<bool>,
    /// The key the editor's field just acted on. On the web and desktop the
    /// app-level listener hears that same press next (a field's handler
    /// runs first and the app's still hear the key); by then the edit has
    /// closed, so without this Enter would reopen the editor and Tab move
    /// twice. Cleared by that copy, or on the next task where the
    /// app-level listener never hears a field's keys (iOS, Android).
    taken: RefCell<Option<(String, Option<ScheduledTask>)>>,
    /// Scrolls a cell into view; set by the table once it can measure.
    reveal: RefCell<Option<Rc<dyn Fn(&CellRef)>>>,
    /// The table's frame, for telling a press inside the table from one
    /// outside it.
    pub(super) frame: Ref<ViewHandle>,
    /// The selected cell a primary press outside the table found, which
    /// that press clears once it is over ([`TableCells::clear_on_leave`]).
    leaving: RefCell<Option<CurrentCell>>,
    /// The deferred clear of [`Self::leaving`], run after the release's
    /// whole dispatch.
    leave_task: RefCell<Option<ScheduledTask>>,
}

impl Cursor {
    pub(super) fn new(cells: TableCells, grid: Rc<dyn CellGrid>) -> Rc<Self> {
        Rc::new(Cursor {
            cells,
            grid,
            seed: RefCell::new(None),
            save: RefCell::new(None),
            field_keys: Cell::new(false),
            taken: RefCell::new(None),
            reveal: RefCell::new(None),
            frame: Ref::new(),
            leaving: RefCell::new(None),
            leave_task: RefCell::new(None),
        })
    }

    /// Whether the last press landed in this table, so its keys count.
    fn engaged(&self) -> bool {
        KEYS_OWNER.with(|o| o.get() == Some(self.cells.current))
    }

    /// A press landed in this table (`true`) or outside it (`false`).
    fn engage(&self, inside: bool) {
        KEYS_OWNER.with(|o| {
            if inside {
                o.set(Some(self.cells.current));
            } else if o.get() == Some(self.cells.current) {
                o.set(None);
            }
        });
    }

    /// Listen to the app's keys and presses while the calling component
    /// lives. Weak: the listeners live in the component's scope, which the
    /// table's cells (holding the cursor) also live in.
    pub(super) fn listen(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        runtime_core::on_key(move |ev| weak.upgrade().map_or(KeyOutcome::Default, |c| c.key(ev)));
        let weak = Rc::downgrade(self);
        runtime_core::on_pointer_with(WheelDefault::Passive, move |ev| {
            if let Some(c) = weak.upgrade() {
                c.pointer(&c, ev);
            }
            PointerOutcome::Default
        });
    }

    pub(super) fn set_reveal(&self, reveal: Rc<dyn Fn(&CellRef)>) {
        *self.reveal.borrow_mut() = Some(reveal);
    }

    /// Whether `row`'s cell of `column` opens an editor: the column has
    /// one and the app's gate ([`TableCells::editable`]) lets it. Untracked:
    /// asked from presses and keys.
    pub(super) fn editable(&self, row: &RowId, column: &ColumnId) -> bool {
        self.cells.editor_of(column).is_some()
            && self.cells.gate.as_ref().is_none_or(|gate| runtime_core::untrack(|| gate(row, column)))
    }

    /// Whether a cell of `column` can be current ([`TableCells::skip_column`]).
    pub(super) fn holds(&self, column: &ColumnId) -> bool {
        self.cells.holds(column)
    }

    /// The cell's mode, tracked.
    pub(super) fn mode(&self, row: &RowId, column: &ColumnId) -> CellMode {
        self.cells.current.with(|c| CellMode::of(c, row, column))
    }

    /// A press on `cell`: the first selects it, a press on the selected
    /// cell edits it (so a double-click edits too). A press elsewhere while
    /// editing saves first, and stays put when the save refuses.
    pub(super) fn press(&self, cell: CellRef) {
        self.engage(true);
        // A press on a cell is inside the table, whatever the frame said.
        self.leaving.borrow_mut().take();
        match self.cells.current.peek() {
            Some(c) if c.cell == cell => {
                if !c.editing && self.editable(&cell.row, &cell.column) {
                    self.begin_edit(None);
                }
            }
            Some(c) if c.editing => {
                if self.commit() {
                    self.select(cell);
                }
            }
            _ => self.select(cell),
        }
    }

    fn select(&self, cell: CellRef) {
        self.clear_edit();
        self.cells.current.set(Some(CurrentCell::selected(cell)));
    }

    fn clear_edit(&self) {
        self.seed.borrow_mut().take();
        self.save.borrow_mut().take();
        self.field_keys.set(false);
    }

    /// Open the current cell's editor, `seed` replacing its value.
    fn begin_edit(&self, seed: Option<String>) -> bool {
        let Some(c) = self.cells.current.peek() else { return false };
        if c.editing || !self.editable(&c.cell.row, &c.cell.column) {
            return false;
        }
        self.save.borrow_mut().take();
        self.field_keys.set(false);
        *self.seed.borrow_mut() = seed;
        self.cells.current.set(Some(CurrentCell::editing(c.cell)));
        true
    }

    /// Ask the editor to save; on `true` (or with no save registered) the
    /// cell goes back to selected. Returns whether it did.
    fn commit(&self) -> bool {
        // Cloned out: the save may write signals that rebuild the table.
        let save = self.save.borrow().clone();
        if !save.is_none_or(|save| save()) {
            return false;
        }
        if let Some(c) = self.cells.current.peek().filter(|c| c.editing) {
            self.select(c.cell);
        }
        true
    }

    /// Back to selected, if `row`/`column` is still the cell being edited.
    fn leave_edit(&self, row: &RowId, column: &ColumnId) {
        let current = self.cells.current.peek();
        if let Some(c) = current.filter(|c| c.editing && c.cell.row == *row && c.cell.column == *column) {
            self.select(c.cell);
        }
    }

    fn go(&self, from: &CellRef, s: Step) -> bool {
        let Some(next) = step(&*self.grid, from, s) else { return false };
        self.select(next.clone());
        let reveal = self.reveal.borrow().clone();
        if let Some(reveal) = reveal {
            reveal(&next);
        }
        true
    }

    fn pointer(&self, this: &Rc<Self>, ev: &AppPointerEvent) {
        match ev.phase {
            PointerPhase::Up => {
                if self.leaving.borrow().is_some() {
                    self.leave_after_press(this);
                }
                return;
            }
            PointerPhase::Down => {}
            _ => return,
        }
        let current = self.cells.current.peek();
        if current.as_ref().is_some_and(|c| c.editing) {
            return;
        }
        let (ox, oy) = runtime_core::pointer_root_origin();
        let (x, y) = (ev.x + ox, ev.y + oy);
        let inside = self.frame.with(|h| h.absolute_frame()).flatten().is_some_and(|r| {
            x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height
        });
        self.engage(inside);
        let leaves = !inside && self.cells.clear_on_leave && ev.button == Some(runtime_core::MouseButton::Primary);
        *self.leaving.borrow_mut() = if leaves { current } else { None };
    }

    /// Clear the cell a press outside the table left, once that press is
    /// over: on the next task, so the click its release makes (a toolbar
    /// button reading the current cell) runs first. Without a scheduler (a
    /// test host) it clears at once. Kept only if nothing moved the cell
    /// since the press went down.
    fn leave_after_press(&self, this: &Rc<Self>) {
        if !runtime_core::scheduling::is_scheduler_installed() {
            self.leave();
            return;
        }
        let weak = Rc::downgrade(this);
        let task = runtime_core::scheduling::after_ms(0, move || {
            if let Some(c) = weak.upgrade() {
                c.leave();
            }
        });
        // The old task drops (cancels) outside the borrow.
        let old = self.leave_task.replace(Some(task));
        drop(old);
    }

    fn leave(&self) {
        let Some(left) = self.leaving.borrow_mut().take() else { return };
        if self.cells.current.peek().as_ref() == Some(&left) {
            self.clear_edit();
            self.cells.current.set(None);
        }
    }

    /// The editor's field acted on `key`: the app-level copy of the same
    /// press is the field's, not the table's. A timer clears it where that
    /// copy never comes: it fires after the whole dispatch of the press
    /// (a microtask would not, since the web runs those between one
    /// listener and the next). Without a scheduler (a test host) the copy
    /// consumes it.
    fn field_took(self: &Rc<Self>, key: &str) {
        let task = runtime_core::scheduling::is_scheduler_installed().then(|| {
            let weak = Rc::downgrade(self);
            runtime_core::scheduling::after_ms(0, move || {
                if let Some(c) = weak.upgrade() {
                    c.taken.borrow_mut().take();
                }
            })
        });
        // The old timer drops (cancels) outside the borrow.
        let old = self.taken.replace(Some((key.to_string(), task)));
        drop(old);
    }

    /// The table's keys — see the module docs.
    pub(super) fn key(&self, ev: &AppKeyEvent) -> KeyOutcome {
        if ev.phase == KeyPhase::Down {
            let taken = self.taken.borrow_mut().take();
            if taken.is_some_and(|(key, _)| key == ev.key) {
                // The field already handled this press and prevented it.
                return KeyOutcome::PreventDefault;
            }
        }
        if !ev.is_press() || !self.engaged() {
            return KeyOutcome::Default;
        }
        let Some(cur) = self.cells.current.peek() else { return KeyOutcome::Default };
        let key = ev.key.as_str();
        if cur.editing {
            // The editor's field hands the table these keys itself.
            if self.field_keys.get() {
                return KeyOutcome::Default;
            }
            return self.edit_key(key, ev.shift, !ev.alt && !ev.ctrl && !ev.meta);
        }
        if text_entry_focused() || ev.ctrl || ev.meta {
            return KeyOutcome::Default;
        }
        let moved = |s: Step| {
            self.go(&cur.cell, s);
            KeyOutcome::PreventDefault
        };
        let column = &cur.cell.column;
        match key {
            // Back to no cell, as in a spreadsheet. Only a selected cell:
            // Escape in an editor closes the editor (`edit_key`).
            "Escape" if self.cells.clear_on_leave => {
                self.clear_edit();
                self.cells.current.set(None);
                KeyOutcome::PreventDefault
            }
            "ArrowLeft" => moved(Step::Left),
            "ArrowRight" => moved(Step::Right),
            "ArrowUp" => moved(Step::Up),
            "ArrowDown" => moved(Step::Down),
            "Home" => moved(Step::Home),
            "End" => moved(Step::End),
            // Off the table's last cell, Tab goes on to the page's next stop.
            "Tab" => {
                if self.go(&cur.cell, if ev.shift { Step::Prev } else { Step::Next }) {
                    KeyOutcome::PreventDefault
                } else {
                    KeyOutcome::Default
                }
            }
            "Enter" | "F2" => {
                if !self.begin_edit(None) {
                    if let (Some(activate), "Enter") = (self.cells.activate_of(column), key) {
                        activate(&cur.cell.row);
                    }
                }
                KeyOutcome::PreventDefault
            }
            " " if self.cells.activate_of(column).is_some() => {
                if let Some(activate) = self.cells.activate_of(column) {
                    activate(&cur.cell.row);
                }
                KeyOutcome::PreventDefault
            }
            "Delete" | "Backspace" => match self.cells.clear_of(column) {
                Some(clear) => {
                    clear(&cur.cell.row);
                    KeyOutcome::PreventDefault
                }
                None => KeyOutcome::Default,
            },
            // A character starts editing, replacing the value with it.
            k if !ev.alt && k.chars().count() == 1 && self.begin_edit(Some(k.to_string())) => {
                KeyOutcome::PreventDefault
            }
            _ => KeyOutcome::Default,
        }
    }

    /// Enter, Tab and Escape while a cell is edited, from the app-level
    /// listener or the editor's field ([`CellEdit::field_keys`]).
    fn edit_key(&self, key: &str, shift: bool, plain: bool) -> KeyOutcome {
        let Some(cur) = self.cells.current.peek().filter(|c| c.editing) else { return KeyOutcome::Default };
        let owns_keys = self.save.borrow().is_some();
        match key {
            "Escape" => {
                self.leave_edit(&cur.cell.row, &cur.cell.column);
                KeyOutcome::PreventDefault
            }
            "Enter" if owns_keys && plain && !shift => {
                if self.commit() && self.cells.enter_moves == EnterMove::Down {
                    self.go(&cur.cell, Step::Down);
                }
                KeyOutcome::PreventDefault
            }
            "Tab" if owns_keys && plain => {
                if self.commit() {
                    self.go(&cur.cell, if shift { Step::Prev } else { Step::Next });
                }
                KeyOutcome::PreventDefault
            }
            _ => KeyOutcome::Default,
        }
    }

    /// The editor for `row`/`column`, built as the cell opens.
    fn editor(self: &Rc<Self>, row: RowId, column: &ColumnId, index: Option<usize>) -> Option<Element> {
        let editor = self.cells.editor_of(column)?;
        let edit = CellEdit {
            row,
            column: column.clone(),
            index,
            seed: self.seed.borrow().clone(),
            cursor: Rc::downgrade(self),
        };
        Some(editor(&edit))
    }
}

/// The cursor's part of a cell of `column`, whose row `at` reads (its id,
/// and its index in a virtualized table; `None` for a row past the end):
/// nothing, the ring, or the ring with the editor over the cell's content.
/// The cell must be its containing block (the cell sheets' `anchor` arm, or
/// a grid-placed cell).
pub(super) fn cursor_layer(
    cursor: &Rc<Cursor>,
    column: ColumnId,
    at: impl Fn() -> Option<(RowId, Option<usize>)> + 'static,
    styles: &TableSlotStyles,
) -> Element {
    let at = Rc::new(at);
    let mode = {
        let (cursor, column, at) = (cursor.clone(), column.clone(), at.clone());
        memo(move || match at() {
            Some((row, _)) => cursor.mode(&row, &column),
            None => CellMode::Off,
        })
    };
    // `TableCells::ring(false)`: the app draws the current cell on the
    // cell (its `cursor` axis), so a selected cell needs no layer at all
    // and an editor's layer draws no ring or fill.
    let ring = cursor.cells.ring;
    let sheet = |arm: &'static str| -> StyleApplication {
        TableStyles::cell_cursor()
            .overridden(styles.cell_cursor.as_ref())
            .into_style_application()
            .with("mode", arm)
            .with("ring", if ring { "on" } else { "off" })
    };
    let (selected, editing) = (sheet("selected"), sheet("editing"));
    let cursor = cursor.clone();
    ui! {
        match mode.get() {
            CellMode::Selected if ring => { view(style = selected.clone()) {} }
            CellMode::Off | CellMode::Selected => {}
            CellMode::Editing => {
                view(style = editing.clone()) {
                    {
                        let at = runtime_core::untrack(|| at());
                        at.and_then(|(row, index)| cursor.editor(row, &column, index))
                            .unwrap_or_else(|| ui! { view() })
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rows {
        cols: Vec<&'static str>,
        rows: Vec<Option<&'static str>>,
        hidden: Vec<usize>,
    }

    impl CellGrid for Rows {
        fn columns(&self) -> Vec<ColumnId> {
            self.cols.iter().map(|c| ColumnId::new(*c)).collect()
        }
        fn len(&self) -> usize {
            self.rows.len()
        }
        fn row_id(&self, i: usize) -> Option<RowId> {
            self.rows[i].map(RowId::from)
        }
        fn hidden(&self, i: usize) -> bool {
            self.hidden.contains(&i)
        }
    }

    fn grid() -> Rows {
        Rows { cols: vec!["a", "b", "c"], rows: vec![Some("r0"), None, Some("r2"), Some("r3")], hidden: vec![2] }
    }

    fn at(r: &str, c: &str) -> CellRef {
        CellRef::new(r, c)
    }

    #[test]
    fn steps_move_within_the_row_and_stop_at_its_edges() {
        let g = grid();
        assert_eq!(step(&g, &at("r0", "a"), Step::Right), Some(at("r0", "b")));
        assert_eq!(step(&g, &at("r0", "a"), Step::Left), None);
        assert_eq!(step(&g, &at("r0", "c"), Step::Right), None);
        assert_eq!(step(&g, &at("r0", "b"), Step::Home), Some(at("r0", "a")));
        assert_eq!(step(&g, &at("r0", "b"), Step::End), Some(at("r0", "c")));
    }

    #[test]
    fn vertical_steps_pass_over_rows_without_ids_and_folded_rows() {
        let g = grid();
        // r1 has no id, r2 is folded away.
        assert_eq!(step(&g, &at("r0", "b"), Step::Down), Some(at("r3", "b")));
        assert_eq!(step(&g, &at("r3", "b"), Step::Up), Some(at("r0", "b")));
        assert_eq!(step(&g, &at("r3", "b"), Step::Down), None);
    }

    #[test]
    fn tab_wraps_to_the_next_row_and_shift_tab_back() {
        let g = grid();
        assert_eq!(step(&g, &at("r0", "c"), Step::Next), Some(at("r3", "a")));
        assert_eq!(step(&g, &at("r3", "a"), Step::Prev), Some(at("r0", "c")));
        assert_eq!(step(&g, &at("r3", "c"), Step::Next), None);
    }

    #[test]
    fn reveal_moves_only_as_far_as_the_span_needs() {
        // In view: stays.
        assert_eq!(reveal_span(100.0, 150.0, 40.0, 300.0, 40.0, 0.0), 100.0);
        // Under the frozen header: scrolls up to just below it.
        assert_eq!(reveal_span(100.0, 120.0, 40.0, 300.0, 40.0, 0.0), 80.0);
        // Below the port: scrolls down until its end shows.
        assert_eq!(reveal_span(100.0, 400.0, 40.0, 300.0, 40.0, 0.0), 140.0);
        // Behind the right frozen pane.
        assert_eq!(reveal_span(0.0, 500.0, 100.0, 600.0, 0.0, 80.0), 80.0);
        // Never before the start.
        assert_eq!(reveal_span(10.0, 0.0, 40.0, 300.0, 0.0, 0.0), 0.0);
    }

    #[test]
    fn a_vanished_row_has_nowhere_to_go_and_a_vanished_column_starts_at_the_first() {
        let g = grid();
        assert_eq!(step(&g, &at("gone", "a"), Step::Down), None);
        assert_eq!(step(&g, &at("r0", "gone"), Step::Right), Some(at("r0", "b")));
    }
}
