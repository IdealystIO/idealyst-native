# `table`

Cross-platform tabular layout — three primitives (`Table`, `TableRow`,
`TableCell`). On **web** they lower to real HTML `<table>` / `<tr>` /
`<th>` / `<td>` through scene-registry handlers, so the browser's native
table-layout algorithm handles cross-row column alignment for free. On
**native** they flatten into ONE shared-track CSS grid, which gives the
same column alignment.

```rust
use table::prelude::*;

// Register the web handlers once at app boot (native needs none):
// backend_web::newcore::start_in("#app", table::register, app);

ui! {
    Table {
        TableRow {
            TableCell(header = true) { text { "Prop".to_string() } }
            TableCell(header = true) { text { "Type".to_string() } }
            TableCell(header = true) { text { "Description".to_string() } }
        }
        for row in rows {
            TableRow {
                TableCell { text { row.name.to_string() } }
                TableCell { text { row.ty.to_string() } }
                TableCell { text { row.desc.to_string() } }
            }
        }
    }
}
```

## Per-platform behavior

| Target | Mechanism |
| --- | --- |
| Web (wasm32) | Real `<table>`/`<tr>`/`<th>`/`<td>` via scene-registry handlers. `border-collapse: collapse; width: 100%; table-layout: auto;` on the `<table>`; the browser sizes every column to fit its widest cell and applies that width to every row. A table's own `.with_style(...)` lands on a surface view around the `<table>`, not on the `<table>` (see Styling). |
| iOS / Android / macOS / terminal / gpu | Plain views built with the vocabulary glue's `view` builder: rows lower to an `Element::Fragment` (no box) and every cell parents directly under one `display: grid` node with `N` `auto` column tracks. Because the tracks are shared, column `i` is one width across every row. No per-backend handler registration needed. |

`runtime-layout` treats `auto` tracks as the `table-layout: auto`
signal — it measures each column's content, then short columns hug their
content while a text-heavy column absorbs the remaining width and wraps,
matching the browser. It follows the browser on cell sizing too: a cell
with a px `width` holds its column at that width (the spare width goes to
the other columns, so one unsized column among sized ones fills the rest),
and a cell `min_width` floors its column. On web, pair `width` with an
equal `max-width` — a browser treats a lone `width` on a cell as a floor.
idea-ui's `TableCell(width = …)` emits both.

## Why this is an SDK and not a core primitive

Web's `<table>` is a layout primitive with no native equivalent —
`UITableView` is a vertical list, Android `RecyclerView` the same, macOS
`NSTableView` is row-keyed. Putting a web-only-with-real-behavior
primitive in the framework would be a web capability wearing a
primitive's clothes. The SDK keeps that behavior pluggable: web wires up
a real `<table>` via scene-registry handlers, native composes a grid out
of the framework's own layout primitives.

## Structure

Four primitives, each its own scene payload type on web:

- [`Table`] — the outer container (`<table>` on web). Body rows are
  direct children of the table (the browser treats them as one implicit
  body). `scroll_x` wraps it in a horizontal scroller; `scroll_y` makes
  the rows scroll inside the table's own height (bound it with
  `max_height` / `height` on the table's style), and with both the table
  owns ONE two-axis scroller, so a header styled `position: Sticky` +
  `top: 0` pins while frozen columns pin sideways. `header_slot` /
  `footer_slot` draw content inside the styled surface, above and below
  the rows and OUTSIDE that scroller.
- [`TableRow`] — `<tr>` on web; on native a marker the table dissolves
  into the shared grid.
- [`TableCell`] — `<td>` (or `<th>` when `header = true`) on web, a grid
  item on native. `span: ColSpan` covers several columns —
  `ColSpan::Columns(n)` or `ColSpan::Rest` (to the end of the row,
  resolved against the widest row when the table is built). On web it is
  `colspan`; on native a multi-track grid placement, and every cell is
  then placed explicitly. A native spanning cell does not widen the
  columns it covers.
- [`TableFoot`] (`table_foot`) — a footer section holding rows: `<tfoot>`
  on web, announced as the footer; always rendered after the body rows,
  wherever it is written (native moves its rows to the end of the grid).

`TableProps::columns` is the table-level column model: column `i`'s
`ColumnSpec`, taking precedence over whatever that column's cells declare,
so one spec sizes the header and every body cell of the column.

## Theme-layer hooks

A theme layer post-processes built rows and cells before the table is
built (a table's body runs after its children). Besides the style helpers
(`map_cell_style`, `map_cell_application`, `set_cell_interaction`,
`bind_row`, `bind_cell`), it can:

- carry a row's settings to the table: `set_row_data` / `row_data`;
- add cells the author never wrote (a selection column, a drag grip):
  `visit_rows_mut` + `row_cells_mut`, with `is_footer` and `cell_span` to
  tell the rows and columns apart;
- add an overlay to a built cell (a resize handle) with
  `push_cell_content`, and re-style what a cell already holds with
  `visit_cell_content`;
- report a cell's hover without replacing its touch handler:
  `set_cell_hover` (it composes with a hover reporter already there).

## Styling

`.with_style(...)` is provided on each of these constructors' builder
return values. Attach a style to a cell by calling it on the
constructor's return value (use the raw-expression child syntax inside
`ui!` because the macro doesn't auto-chain methods onto user-component
tags):

```rust
ui! {
    TableRow {
        { table_cell(TableCellProps { /* … */ ..Default::default() })
            .with_style(MyCellStyle()) }
    }
}
```

Put borders on the **cell**, not on an inner wrapper view —
`border-collapse: collapse` on the `<table>` merges adjacent cell borders
into one continuous boundary.

A style on the table itself goes on a surface view wrapped around the
`<table>` (around the scroller in `scroll_x` / `scroll_y` mode), never on the
`<table>` node. Browsers ignore `border-radius` on a table with collapsed
borders, so a rounded frame on the `<table>` drew square corners. Native
styles an outer view around its grid, so the frame lands on the same node
on every backend. To keep cell backgrounds inside rounded corners, give
the frame `overflow: hidden`.

## Rows from a reactive `for` or `if`

A table's rows can come from a keyed `for` over a signal or an `if` /
`match` that reads one, mixed with written rows:

```rust
ui! {
    Table {
        TableRow { TableCell(header = true) { text { "Name" } } }
        for id in ids, key = id.clone() {
            TableRow { TableCell { text { id.clone() } } }
        }
    }
}
```

Such a region builds its rows after the table, so the table lowers each
row as the region builds it, the way it lowered the written rows: on web
a grid-column table (a `flex` or `max_width` column) makes the row
`display: contents` and gives it and its cells their roles; on native the
row becomes its cells, and every cell of a table with a region is placed
by column only, its row left to grid auto-placement. A `ColSpan::Rest`
cell in a region row spans the columns the table has.

A row with a bound handle or a row style (`bind_row`, a style on the
row) is placed on an explicit grid row, which a region's rows have none
of, so a table that mixes the two panics at build with a message saying
so. Rebuild the table when the list changes instead: read the signal in a
`match` outside the table and write the rows with a plain `for`.

A `for` over a range or a `Vec` (no signal) is written out at build like
any other rows, cells too: `for c in 0..n { TableCell { … } }` inside a
`TableRow` gives `n` cells.

## Registration

`table::register(&mut registry)` is the one-line bootstrap call. On web it
installs the nine mount handlers (table, row, cell, the head, body, foot
and group sections, the frame and the cell clip); on every native target
the table lowers to plain grid views and needs none.

Forgetting it on web panics when the first table realizes, and the panic
quotes the call to add: ``call `table::register(registry)` in the
registration function the app passes at boot``.

To ship those handlers in a lazy chunk instead, call `table::defer(&mut
registry)` at boot and `table::register_from_chunk::<MyBackend>()` from
inside a `#[component(lazy)]` body. Both are required — deferring without
a chunk that registers leaves every table permanently invisible.

[`Table`]: src/lib.rs
[`TableRow`]: src/lib.rs
[`TableCell`]: src/lib.rs
[`TableFoot`]: src/lib.rs

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet. Tick each
item as you exercise it.

**Automated**
- [ ] `cargo build -p table --target wasm32-unknown-unknown` — web target

**Rendering / behavior**

Rows and cells should align into a coherent grid; `header = true` cells read as
headers; borders on cells merge cleanly under `border-collapse`.

- [ ] **Web** — inspect the DOM for a real `<table>`/`<tr>`/`<th>`/`<td>`; the
  browser's `table-layout: auto` sizes each column to its widest cell and applies
  that width across every row; `border-collapse: collapse` merges adjacent cell
  borders.
- [ ] **iOS** — ⚠️ not yet device-confirmed. Plain `view`/Taffy tree: cells flatten
  into one `display: grid` with `N` `auto` tracks. Confirm column `i` is the same
  width in every row and that short columns hug their content while the text column
  absorbs the slack; `header` has no visual effect unless styled.
- [ ] **Android** — ⚠️ not yet device-confirmed. Same shared-track grid as iOS.
- [ ] **macOS / terminal / gpu** — same grid lowering (no per-backend handler);
  verify rows/cells lay out (⚠️ not yet device-confirmed where applicable).
