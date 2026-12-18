//! The table's recyclable cell renderer on its own: mounted straight into
//! the frame with a position signal standing in for the grid's rebind, so
//! one cell's row-opacity paint is checked through the actual view and
//! shader. The whole virtualized table on the GPU engine's grid is
//! `virtual_table_gpu.rs`.
#![cfg(all(feature = "table", not(target_arch = "wasm32")))]

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{RowId, Table, TableColumn, TableProps, VirtualRows};
use render_wgpu::headless::Screenshotter;
use runtime_core::{
    signal, ui, Color, Easing, Element, Length, Signal, StyleRules, Tokenized, Transition,
};
use runtime_vocabulary::prims::{PrimCell, VirtualGridPrim};

fn mount_cell(el: &mut Element, at: Signal<(usize, usize)>) -> bool {
    match el {
        Element::Owned { element, .. } => mount_cell(element, at),
        Element::Item { data, .. } if data.is::<PrimCell<VirtualGridPrim>>() => {
            let grid = data
                .downcast_ref::<PrimCell<VirtualGridPrim>>()
                .unwrap()
                .take();
            let recycle = grid.recycle.unwrap();
            assert_eq!((recycle.reuse_class)(0, 1), (recycle.reuse_class)(0, 61));
            *el = (recycle.render)(at.read_only());
            true
        }
        Element::Item { children, .. } | Element::Fragment(children) => {
            children.iter_mut().any(|child| mount_cell(child, at))
        }
        _ => false,
    }
}

#[test]
fn recycled_cell_paints_its_new_rows_opacity() {
    let Ok(mut shot) = Screenshotter::new(160, 64) else {
        eprintln!("skipping virtual row pixel test without an adapter");
        return;
    };
    let slot = std::cell::Cell::new(None);
    let app = render_wgpu::newcore::start(
        shot.backend(),
        |_| {},
        || {
            install_idea_theme(light_theme());
            let position = signal((0, 1));
            slot.set(Some(position));
            let rows = VirtualRows::reusing(
                || 100,
                |i| RowId::from(i.to_string()),
                |_, _| {
                    let style = StyleRules {
                        width: Some(Tokenized::Literal(Length::Px(40.0))),
                        height: Some(Tokenized::Literal(Length::Px(16.0))),
                        background: Some(Tokenized::Literal(Color("#ff0000".into()))),
                        ..Default::default()
                    };
                    ui! { view(style = style) }
                },
            )
            .row_opacity(|i| if i == 0 { 0.25 } else { 1.0 })
            .row_opacity_transition(Transition::new(0, Easing::Linear));
            let mut table = Table(TableProps {
                columns: vec![TableColumn::new("status").width(160.0)],
                virtualized: Some(rows),
                ..Default::default()
            });
            assert!(mount_cell(&mut table, position));
            table
        },
    );
    let red_pixels = |rgba: Vec<u8>| {
        rgba.chunks_exact(4)
            .filter(|p| p[0] > 245 && p[1] < 10 && p[2] < 10 && p[3] > 245)
            .count()
    };
    assert_eq!(red_pixels(shot.capture_rgba()), 0);
    app.world().enter(|| slot.get().unwrap().set((0, 61)));
    app.world().flush();
    assert!(red_pixels(shot.capture_rgba()) > 100);
}
