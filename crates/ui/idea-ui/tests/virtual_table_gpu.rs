//! `Table(virtualized = …)` on the GPU engine, mounted and painted
//! offscreen (`Screenshotter`, no window): the table's `virtual_grid` runs
//! on the engine's own grid (`render_wgpu`'s `virtual_grid` module), so it
//! windows its rows, keeps its header and pinned columns frozen, and
//! scrolls. Skips without a wgpu adapter.
#![cfg(all(feature = "table", not(target_arch = "wasm32")))]

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{ColumnId, ColumnPin, RowId, Table, TableColumn, TableProps, VirtualRows};
use render_wgpu::headless::Screenshotter;
use render_wgpu::{NodeKind, WgpuNode};
#[allow(unused_imports)]
use runtime_core::{text, ui};
use runtime_vocabulary::caps::IntrospectionOps;

const ROWS: usize = 1000;

fn texts(n: &WgpuNode, out: &mut Vec<(String, WgpuNode)>) {
    if let NodeKind::Text { content } = &n.borrow().kind {
        out.push((content.clone(), n.clone()));
    }
    for c in n.borrow().children.clone() {
        texts(&c, out);
    }
}

fn find_grid(n: &WgpuNode) -> Option<WgpuNode> {
    let is_grid = matches!(n.borrow().kind, NodeKind::ScrollView { .. })
        && n.borrow().children.first().is_some_and(|c| matches!(c.borrow().kind, NodeKind::VirtualGrid { .. }));
    if is_grid {
        return Some(n.clone());
    }
    let children = n.borrow().children.clone();
    children.iter().find_map(find_grid)
}

/// REGRESSION: every virtualized Table on the GPU host drew a red
/// `External "virtual_grid (this backend has no two-axis grid engine)" not
/// registered on wgpu` text instead of its rows.
#[test]
fn regression_virtualized_table_on_gpu_drew_a_placeholder_instead_of_rows() {
    let Ok(mut shot) = Screenshotter::new(480, 240) else {
        eprintln!("skipping the GPU virtual table test without an adapter");
        return;
    };
    let app = render_wgpu::newcore::start(
        shot.backend(),
        |_| {},
        || {
            install_idea_theme(light_theme());
            let columns = vec![
                TableColumn::new("name").label("Name").width(160.0).pinned(ColumnPin::Left),
                TableColumn::new("email").label("Email").width(200.0),
                TableColumn::new("role").label("Role").width(200.0),
                TableColumn::new("team").label("Team").width(200.0),
            ];
            let rows = VirtualRows::new(
                || ROWS,
                |i| RowId::from(i.to_string()),
                |i, col: &ColumnId| {
                    let s = format!("row {i} / {}", col.as_str());
                    ui! { text { s } }
                },
            );
            Table(TableProps { columns, virtualized: Some(rows), ..Default::default() })
        },
    );
    let frame = |shot: &mut Screenshotter| {
        for _ in 0..3 {
            app.world().flush();
            shot.capture_rgba();
        }
    };
    frame(&mut shot);

    let backend = shot.backend();
    let all = || {
        let mut out = Vec::new();
        texts(&backend.borrow().root().expect("mounted"), &mut out);
        out
    };
    let shown: Vec<String> = all().into_iter().map(|(s, _)| s).collect();
    assert!(
        !shown.iter().any(|s| s.contains("not registered") || s.contains("not implemented")),
        "no placeholder: {shown:?}"
    );
    assert!(shown.iter().any(|s| s == "row 0 / name"), "the first row is mounted: {shown:?}");
    assert!(shown.iter().any(|s| s == "Name"), "the header is mounted");
    assert!(!shown.iter().any(|s| s == "row 500 / name"), "rows far below are not mounted");
    let mounted = shown.iter().filter(|s| s.starts_with("row ")).count();
    assert!(mounted < 200, "only the window is mounted, got {mounted} cells");

    // Scroll far down and sideways, as the wheel would.
    let grid = find_grid(&backend.borrow().root().expect("mounted")).expect("the table's grid");
    if let NodeKind::ScrollView { offset_x, offset_y, .. } = &mut grid.borrow_mut().kind {
        *offset_x = 200.0;
        *offset_y = 10_000.0;
    }
    frame(&mut shot);
    let grid_top = backend.borrow().absolute_frame(&grid).expect("laid out").y;
    let grid_left = backend.borrow().absolute_frame(&grid).expect("laid out").x;
    let now = all();
    let at = |label: &str| {
        let node = now.iter().find(|(s, _)| s == label).map(|(_, n)| n.clone());
        node.and_then(|n| backend.borrow().absolute_frame(&n))
    };
    assert!(at("row 0 / name").is_none(), "row 0 scrolled away");
    let header = at("Name").expect("the frozen header is still mounted");
    assert!(header.y - grid_top < 40.0, "the header is held at the top, at {} (grid at {grid_top})", header.y);
    let body: Vec<&String> = now.iter().map(|(s, _)| s).filter(|s| s.ends_with("/ name")).collect();
    assert!(!body.is_empty(), "the pinned column has cells beside the rows in view");
    let pinned = at(body[0]).expect("laid out");
    assert!(pinned.x - grid_left < 40.0, "the pinned column is held at the left, at {}", pinned.x);
}
