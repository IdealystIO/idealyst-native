//! Real-browser layout of idea-ui tables (the `table` SDK's web
//! lowering): what only a browser's table and grid sizing can show. Run
//! as `tests.rs`'s module docs describe (`cargo test --target
//! wasm32-unknown-unknown` with a CHROMEDRIVER that matches Chrome).

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;
use web_glue::JsCast;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

fn harness() -> (Rc<RefCell<WebBackend>>, Rc<Registry<WebBackend>>, World) {
    let document = web_glue::dom::window().unwrap().document().unwrap();
    if let Some(prior) = document.get_element_by_id("app") {
        prior.remove();
    }
    let app = document.create_element("div").unwrap();
    app.set_id("app");
    document.body().unwrap().append_child(&app).unwrap();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    table::register(&mut registry);
    (backend, Rc::new(registry), World::new())
}

/// Let layout, `ResizeObserver` deliveries and the work they schedule run.
/// The harness boots no dispatch hook, so the signal writes a layout
/// callback stages are committed here.
async fn settle(world: &World) {
    for _ in 0..6 {
        world.flush();
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 20)
                .unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }
}

/// A `width`-px host under `#app` holding the realized tree.
fn mount_in(width: f32, root: web_glue::dom::Node) -> web_glue::dom::Element {
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let host = doc.create_element("div").unwrap();
    host.set_attribute("style", &format!("width:{width}px;display:flex;flex-direction:column"))
        .unwrap();
    host.append_child(&root).unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&host).unwrap();
    host
}

fn width_of(el: &web_glue::dom::Element) -> f64 {
    el.get_bounding_client_rect().width()
}

const LONG_NAME: &str =
    "Shotcrete crew lead, night shift, north decline, ventilation raise and refuge bay";

fn text_cell(header: bool, text: &str) -> runtime_scene::Element {
    idea_ui::TableCell(idea_ui::TableCellProps {
        header,
        text: runtime_vocabulary::glue::Reactive::Static(Some(text.to_string())),
        ..Default::default()
    })
}

fn crew_table(scroll_x: bool) -> runtime_scene::Element {
    use idea_ui::{Table, TableColumn, TableProps, TableRow, TableRowProps};
    let row = |header: bool, cells: [&str; 4]| {
        TableRow(TableRowProps {
            children: cells.iter().map(|t| text_cell(header, t)).collect(),
            ..Default::default()
        })
    };
    Table(TableProps {
        scroll_x,
        columns: vec![
            TableColumn::new("name").fill().truncate().min_width(120.0),
            TableColumn::new("role").width(180.0),
            TableColumn::new("start").width(168.0),
            TableColumn::new("end").width(168.0),
        ],
        children: vec![
            row(true, ["Name", "Role", "Start", "End"]),
            row(false, [LONG_NAME, "Lead", "06:00", "18:00"]),
        ],
        ..Default::default()
    })
}

/// CrewForge (2026-10-21): in a `scroll_x` table a `fill` column sized to
/// its whole one-line content — the measured grid template was `434.516px
/// 180px 168px 168px 40px` on a 945px parent, so the table overflowed and
/// truncation never happened. The `<table>` took `width: max-content`, and
/// a `1fr` track's max-content contribution is its content. The fill
/// column now takes what the scroller leaves and truncates; with the
/// table wider than its fixed columns plus the fill floor it does not
/// overflow at all.
#[wasm_bindgen_test]
async fn regression_fill_column_in_a_scroll_x_table_takes_the_rest_and_truncates() {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        realize(&backend, &registry, view().child(crew_table(true)).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = mount_in(945.0, root);
    settle(&world).await;
    let table = host.query_selector("table").unwrap().expect("a <table>");
    assert!(
        width_of(&table) <= 945.5,
        "the table fits its 945px scroller: {} wide, columns `{}`",
        width_of(&table),
        web_glue::dom::window()
            .unwrap()
            .get_computed_style(&table)
            .unwrap()
            .unwrap()
            .get_property_value("grid-template-columns")
            .unwrap()
    );
    // The text inside the name cell is clipped to the cell: its full
    // line is wider than the box it is drawn in.
    let name: web_glue::dom::HtmlElement = host
        .query_selector("td")
        .unwrap()
        .expect("the first body cell")
        .first_element_child()
        .expect("the cell's text")
        .unchecked_into();
    assert!(
        name.scroll_width() > name.client_width(),
        "the long name is cut short ({} of {})",
        name.client_width(),
        name.scroll_width()
    );
    drop(realized);
}

/// The phone case: the fixed columns alone overflow a 390px scroller, so
/// the table scrolls, and the fill column sits at its `min_width` floor
/// rather than at its content's width.
#[wasm_bindgen_test]
async fn regression_fill_column_in_a_narrow_scroll_x_table_drops_to_its_floor() {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        realize(&backend, &registry, view().child(crew_table(true)).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = mount_in(390.0, root);
    settle(&world).await;
    let table = host.query_selector("table").unwrap().expect("a <table>");
    let name = host.query_selector("td").unwrap().expect("the first body cell");
    assert!(width_of(&table) > 390.0, "the fixed columns overflow, so it scrolls");
    assert!(
        width_of(&name) <= 120.5,
        "the fill column sits at its floor: {} wide",
        width_of(&name)
    );
    drop(realized);
}

/// A crew table that scrolls on both axes: a frozen name column, three
/// wide ones and a frozen actions column, under a header, in a 300px-tall
/// 600px-wide host.
fn scrolling_crew(scroll_x: bool) -> runtime_scene::Element {
    use idea_ui::{ColumnPin, Table, TableColumn, TableProps, TableRow, TableRowProps};
    let row = |header: bool, cells: [&str; 5]| {
        TableRow(TableRowProps {
            children: cells.iter().map(|t| text_cell(header, t)).collect(),
            ..Default::default()
        })
    };
    let mut rows = vec![row(true, ["Name", "Role", "Shift", "Heading", ""])];
    for i in 0..30 {
        rows.push(row(false, ["Ana Moreno", "Shotcrete lead", "Night", &format!("North decline {i}"), "…"]));
    }
    Table(TableProps {
        scroll_x,
        scroll_y: true,
        max_height: Some(300.0),
        columns: vec![
            TableColumn::new("name").width(160.0).pinned(ColumnPin::Left),
            TableColumn::new("role").width(220.0),
            TableColumn::new("shift"),
            TableColumn::new("heading").width(240.0),
            TableColumn::actions("menu"),
        ],
        children: rows,
        ..Default::default()
    })
}

fn rect(el: &web_glue::dom::Element) -> web_glue::dom::DomRect {
    el.get_bounding_client_rect()
}

/// CrewForge (want_9f817d95): in a `scroll_y` table the vertical
/// scrollbar ran the table's full height beside the pinned header — the
/// header was a sticky row INSIDE the rows' scroller. The header now lays
/// out above the scroller, which starts where the header ends; the header
/// keeps the body's column tracks (every header cell starts at its
/// column's x) and follows the body's horizontal scroll, its frozen
/// columns pinned like the body's.
#[wasm_bindgen_test]
async fn regression_scroll_y_scrollbar_runs_under_the_header() {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        realize(&backend, &registry, view().child(scrolling_crew(true)).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = mount_in(600.0, root);
    settle(&world).await;

    let frame = host.query_selector("[role=table]").unwrap().expect("the split table's frame");
    let tables = frame.query_selector_all("table").unwrap();
    assert_eq!(tables.length(), 2, "a head table and a body table");
    let head_table: web_glue::dom::Element = tables.item(0).unwrap().unchecked_into();
    let body_table: web_glue::dom::Element = tables.item(1).unwrap().unchecked_into();
    assert!(head_table.query_selector("thead").unwrap().is_some(), "the header rows sit in a <thead>");

    // The rows' scroller begins under the header.
    let scroller = body_table.parent_element().expect("the body table's scroller");
    let body_scroll: web_glue::dom::HtmlElement = scroller.clone().unchecked_into();
    assert!(body_scroll.scroll_height() > body_scroll.client_height(), "the rows overflow and scroll");
    let head_bottom = rect(&head_table).bottom();
    assert!(
        rect(&scroller).top() >= head_bottom - 0.5,
        "the scroller (and its scrollbar) starts under the header: scroller top {} vs header bottom {}",
        rect(&scroller).top(),
        head_bottom
    );

    // Same column tracks: each header cell starts where its column's
    // first body cell does.
    let heads = head_table.query_selector_all("th").unwrap();
    let first_row = body_table.query_selector_all("tr:not([aria-hidden]) td").unwrap();
    for i in 0..heads.length() {
        let th: web_glue::dom::Element = heads.item(i).unwrap().unchecked_into();
        let td: web_glue::dom::Element = first_row.item(i).unwrap().unchecked_into();
        assert!(
            (rect(&th).left() - rect(&td).left()).abs() < 1.0 && (rect(&th).width() - rect(&td).width()).abs() < 1.0,
            "column {i}: header {}+{} vs body {}+{}",
            rect(&th).left(),
            rect(&th).width(),
            rect(&td).left(),
            rect(&td).width()
        );
    }

    // Horizontal sync: scroll the rows sideways and the header follows;
    // the frozen name column stays put in both.
    let name_th: web_glue::dom::Element = heads.item(0).unwrap().unchecked_into();
    let role_th: web_glue::dom::Element = heads.item(1).unwrap().unchecked_into();
    let role_td: web_glue::dom::Element = first_row.item(1).unwrap().unchecked_into();
    let name_x = rect(&name_th).left();
    body_scroll.set_scroll_left(120);
    settle(&world).await;
    assert!(
        (rect(&role_th).left() - rect(&role_td).left()).abs() < 1.0,
        "the header followed the rows: {} vs {}",
        rect(&role_th).left(),
        rect(&role_td).left()
    );
    assert!((rect(&name_th).left() - name_x).abs() < 0.5, "the frozen header cell stayed put");
    drop(realized);
}

/// Regression (CrewForge, ~30 specs): a virtualized idea-ui `Table` read as
/// a flat `list > generic > generic "Copper Creek Mine"`: `getByRole('row')`
/// counted 0 and `getByRole('cell', { name })` found nothing, where the
/// non-virtual Table is a real `<table>`. It is now a `table` whose mounted
/// rows are `row` elements holding all their cells, the pinned ones
/// included, with `columnheader` cells in the header row.
#[wasm_bindgen_test]
async fn regression_virtualized_table_exposes_rows_and_cells() {
    use idea_ui::components::table::{ColumnId, ColumnPin, RowId, Table, TableColumn, TableProps, VirtualRows};

    let (backend, registry, world) = harness();
    crate::newcore::set_mounted_world_for_tests(Some(world.clone()));
    let sites = ["Copper Creek Mine", "Iron Ridge", "Silver Flats"];
    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        let table = Table(TableProps {
            columns: vec![
                TableColumn::new("name").label("Name").width(200.0).pinned(ColumnPin::Left),
                TableColumn::new("status").label("Status").width(160.0),
                TableColumn::new("owner").label("Owner").width(160.0),
            ],
            virtualized: Some(VirtualRows::new(
                move || 30,
                move |i| RowId::from(format!("r{i}")),
                move |i, col: &ColumnId| {
                    let s = match col.as_str() {
                        "name" => sites[i % 3].to_string(),
                        other => format!("{other} {i}"),
                    };
                    runtime_vocabulary::builders::text().content(s).build()
                },
            )),
            max_height: Some(300.0),
            ..Default::default()
        });
        realize(&backend, &registry, view().child(table).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = mount_in(1440.0, root);
    settle(&world).await;

    let all = |el: &web_glue::dom::Element, sel: &str| -> Vec<web_glue::dom::Element> {
        let list = el.query_selector_all(sel).unwrap();
        (0..list.length()).filter_map(|i| list.item(i)).map(|n| n.unchecked_into()).collect()
    };
    let grid = host.query_selector("[role=table]").unwrap().expect("the grid is a table");
    assert_eq!(grid.get_attribute("aria-rowcount").as_deref(), Some("31"), "30 rows and the header");
    let rows = all(&grid, "[role=row]");
    assert!(rows.len() > 2, "rows are mounted: {}", rows.len());

    let heads: Vec<String> =
        all(&rows[0], "[role=columnheader]").iter().map(|h| h.text_content().unwrap_or_default()).collect();
    assert_eq!(heads, ["Name", "Status", "Owner"], "the header row's column headers, in order");

    let copper = all(&grid, "[role=cell]")
        .into_iter()
        .find(|c| c.text_content().as_deref() == Some("Copper Creek Mine"))
        .expect("getByRole('cell', { name: 'Copper Creek Mine' })");
    let row = copper.closest("[role=row]").unwrap().expect("the cell is in a row");
    let text = row.text_content().unwrap_or_default();
    assert!(text.contains("status 0") && text.contains("owner 0"), "its row holds the whole row: {text:?}");
    crate::newcore::set_mounted_world_for_tests(None);
    drop(realized);
}

/// REGRESSION (CrewForge: 10 round trips between two virtualized-Table
/// screens kept +35,600 DOM nodes and +56,400 listeners; the page stalled
/// near 100k nodes): leaving a screen freed none of its elements. Each grid
/// cell container and row owns listeners whose closures hold a handle to
/// the element itself, so the element, its listeners and the JS handle
/// table kept each other alive for the life of the page. The scene tells
/// the host when a subtree is discarded, and the web backend now drops
/// those closures then: after any number of visits to the table screen
/// and to a form screen, the handle table and the closure registry are the
/// size they were after the first.
#[wasm_bindgen_test]
async fn regression_leaving_a_virtualized_table_screen_frees_its_cells() {
    use idea_ui::components::table::{ColumnId, ColumnPin, RowId, Table, TableColumn, TableProps, VirtualRows};
    use runtime_world::signal;
    if crate::tests::skip_in_webkit(crate::tests::NEEDS_WINDOW_GC) {
        return;
    }

    let (backend, registry, world) = harness();
    crate::newcore::set_mounted_world_for_tests(Some(world.clone()));
    let table_screen = || {
        Table(TableProps {
            columns: vec![
                TableColumn::new("name").label("Name").width(200.0).pinned(ColumnPin::Left),
                TableColumn::new("status").label("Status").width(160.0),
                TableColumn::new("owner").label("Owner").width(160.0),
            ],
            virtualized: Some(
                VirtualRows::new(
                    move || 200,
                    move |i| RowId::from(format!("r{i}")),
                    move |i, col: &ColumnId| {
                        runtime_vocabulary::builders::text().content(format!("{} {i}", col.as_str())).build()
                    },
                )
                .on_row_click(|_| {}),
            ),
            max_height: Some(300.0),
            ..Default::default()
        })
    };
    let (on_table, realized) = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        let on_table = signal(true);
        let tree = view()
            .child(runtime_scene::dyn_element(move || {
                if on_table.get() {
                    table_screen()
                } else {
                    // The other screen is a form: the report's form
                    // screens kept ~370 nodes per visit the same way.
                    view()
                        .child(idea_ui::Button(&idea_ui::ButtonProps::default()))
                        .child(idea_ui::Field(&idea_ui::FieldProps::default()))
                        .child(idea_ui::Switch(&idea_ui::SwitchProps::default()))
                        .child(idea_ui::Checkbox(&idea_ui::CheckboxProps::default()))
                        .build()
                }
            }))
            .build();
        (on_table, realize(&backend, &registry, tree))
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = mount_in(1440.0, root);
    settle(&world).await;
    let cells = |host: &web_glue::dom::Element| host.query_selector_all("[role=cell]").unwrap().length();
    assert!(cells(&host) > 6, "the table's cells are mounted: {}", cells(&host));

    let round_trip = |world: &World| {
        let world = world.clone();
        async move {
            world.enter(|| on_table.set(false));
            settle(&world).await;
            world.enter(|| on_table.set(true));
            settle(&world).await;
        }
    };
    // The first trip loads what is created once (shims, style rules).
    round_trip(&world).await;
    assert!(cells(&host) > 6, "back on the table");
    // Earlier tests' dropped elements are freed by GC finalizers, which
    // must not land between the two reads (`collect_earlier_garbage`).
    crate::tests::collect_earlier_garbage().await;
    let (handles, closures) = (web_glue::JsValue::live_count(), web_glue::Closure::live_count());
    for _ in 0..4 {
        round_trip(&world).await;
    }
    assert!(cells(&host) > 6, "back on the table");
    assert_eq!(web_glue::Closure::live_count(), closures, "four more visits left listener closures registered");
    assert_eq!(web_glue::JsValue::live_count(), handles, "four more visits left element handles in the table");

    crate::newcore::set_mounted_world_for_tests(None);
    drop(realized);
}

/// REGRESSION (CrewForge want_09fc1ffc: on backend-web 10.3.3 a page
/// running the app directly still kept ~3,000 DOM nodes per round trip
/// between two virtualized-Table screens, after a forced GC): in a robot
/// build every primitive root went into the backend's
/// `introspection_roots`, a strong JS `Set` nothing removed from. Each
/// member pinned its element, and through parent links the whole left
/// screen: a plain screen kept all of its elements, a virtualized Table
/// ~70 per visit. The roots are a `WeakSet` now; this leaves screens of
/// a disposing swap navigator and checks a garbage collection takes
/// every element of them.
///
/// Needs `window.gc`: `webdriver.json` beside the manifest starts Chrome
/// with `--js-flags=--expose-gc`. A Chrome without it fails the test
/// rather than passing it unchecked; WebKit, which has no way to expose
/// one, skips it ([`crate::tests::skip_in_webkit`]).
#[cfg(feature = "robot")]
#[wasm_bindgen_test]
async fn regression_a_left_screen_is_garbage_collected_in_a_robot_build() {
    use idea_ui::components::table::{ColumnId, ColumnPin, RowId, Table, TableColumn, TableProps, VirtualRows};
    use runtime_shared::primitives::navigator::Route;
    use runtime_vocabulary::builders::{navigator_outlet, swap_navigator, text};
    use runtime_vocabulary::prims::{MountPolicy, NavHandle};
    if crate::tests::skip_in_webkit(crate::tests::NEEDS_WINDOW_GC) {
        return;
    }

    const HOME: Route<()> = Route::new("home", "/");
    const PLAIN: Route<()> = Route::new("plain", "/plain");
    const TABLE: Route<()> = Route::new("table", "/table");

    let (backend, registry, world) = harness();
    crate::newcore::set_mounted_world_for_tests(Some(world.clone()));
    let handle_slot: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
    let slot = handle_slot.clone();
    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        let tree = swap_navigator(&HOME)
            .screen(HOME, |_| view().child(text().content("home")).build())
            .screen(PLAIN, |_| view().child(view().child(text().content("plain")).build()).build())
            .screen(TABLE, |_| {
                view().child(Table(TableProps {
                    columns: vec![
                        TableColumn::new("name").label("Name").width(200.0).pinned(ColumnPin::Left),
                        TableColumn::new("status").label("Status").width(160.0),
                    ],
                    virtualized: Some(
                        VirtualRows::new(
                            move || 200,
                            move |i| RowId::from(format!("r{i}")),
                            move |i, col: &ColumnId| text().content(format!("{} {i}", col.as_str())).build(),
                        )
                        .on_row_click(|_| {}),
                    ),
                    max_height: Some(300.0),
                    ..Default::default()
                }))
                .build()
            })
            .mount_policy(MountPolicy::LazyDisposing)
            .layout(|| view().child(navigator_outlet()).build())
            .on_handle(move |h| *slot.borrow_mut() = Some(h))
            .build();
        realize(&backend, &registry, tree)
    });
    let handle = handle_slot.borrow_mut().take().expect("on_handle filled at mount");
    let host = mount_in(800.0, realized.collect_nodes().pop().expect("one root"));
    settle(&world).await;

    // A weak reference to every element on screen before leaving it.
    let note = web_glue::js::Function::new_with_args(
        "host",
        "(window.__leftScreen = window.__leftScreen || []);\
         for (const el of host.querySelectorAll('*')) window.__leftScreen.push(new WeakRef(el));",
    );
    for _ in 0..3 {
        for route in [&PLAIN, &TABLE] {
            world.enter(|| handle.select(route, ()));
            settle(&world).await;
            if route.name() == TABLE.name() {
                let cells = host.query_selector_all("[role=cell]").unwrap().length();
                assert!(cells > 0, "the table's cells are mounted before it is left");
            }
            let _ = note.call1(&web_glue::JsValue::NULL, host.as_ref());
            world.enter(|| handle.select(&HOME, ()));
            settle(&world).await;
        }
    }

    let collect = web_glue::js::Function::new_no_args(
        "if (typeof gc !== 'function') throw new Error('window.gc is missing: run Chrome with --js-flags=--expose-gc (webdriver.json)');\
         const turn = () => new Promise(r => setTimeout(r, 0));\
         return (async () => { await turn(); await gc(); await turn(); await gc();\
           const refs = window.__leftScreen; delete window.__leftScreen;\
           return [refs.length, refs.filter(w => { const e = w.deref(); return e && !e.isConnected; }).length]; })();",
    );
    let promise: web_glue::js::Promise =
        collect.call0(&web_glue::JsValue::NULL).expect("window.gc").unchecked_into();
    let counts: web_glue::js::Array = web_glue::JsFuture::new(&promise).await.expect("collected").unchecked_into();
    let (noted, kept) = (counts.get(0).as_f64().unwrap(), counts.get(1).as_f64().unwrap());
    assert_eq!(kept, 0.0, "{kept} of {noted} elements of left screens survived a garbage collection");

    crate::newcore::set_mounted_world_for_tests(None);
    drop(realized);
}

/// The CrewForge repro's columns: a fill column, then two fixed ones, over
/// three rows, in each layout mode the plain (non-virtualized) table has.
fn fill_and_fixed(fill: bool, scroll_x: bool, scroll_y: bool) -> runtime_scene::Element {
    use idea_ui::{Table, TableColumn, TableProps, TableRow, TableRowProps};
    let row = |header: bool, cells: [&str; 3]| {
        TableRow(TableRowProps {
            children: cells.iter().map(|t| text_cell(header, t)).collect(),
            ..Default::default()
        })
    };
    let first = if fill { TableColumn::new("name").fill().min_width(180.0) } else { TableColumn::new("name").width(180.0) };
    Table(TableProps {
        scroll_x,
        scroll_y,
        columns: vec![first, TableColumn::new("status").width(180.0), TableColumn::new("due").width(220.0)],
        children: vec![
            row(true, ["Name", "Status", "Due"]),
            row(false, ["US Customs Invoice (USMCA)", "Draft", "Dec 4"]),
            row(false, ["Bill of lading", "Sent", "Dec 9"]),
            row(false, ["Packing list", "Signed", "Dec 12"]),
        ],
        ..Default::default()
    })
}

/// Every header cell's left edge and width against its column's first
/// body cell, as `(column, head, body)` for each mismatch.
fn header_body_mismatches(host: &web_glue::dom::Element) -> Vec<String> {
    let heads = host.query_selector_all("th").unwrap();
    let body = host.query_selector_all("tr:not([aria-hidden]) td").unwrap();
    let mut out = Vec::new();
    for i in 0..heads.length() {
        let th: web_glue::dom::Element = heads.item(i).unwrap().unchecked_into();
        let td: web_glue::dom::Element = body.item(i).unwrap().unchecked_into();
        let (h, b) = (rect(&th), rect(&td));
        if (h.left() - b.left()).abs() >= 1.0 || (h.width() - b.width()).abs() >= 1.0 {
            out.push(format!("column {i}: header {}+{} vs body {}+{}", h.left(), h.width(), b.left(), b.width()));
        }
    }
    out
}

/// CrewForge (idea-ui 24.4.0): in a `scroll_y` table the header (a grid of
/// its own above the rows' scroller, its tracks held to the body's measured
/// widths) did not take the body's column widths. The body stretches fixed
/// columns to the table's width when they sum to less than it, and each
/// header cell kept its column's spec `width` / `max-width`, so a 180px
/// header cell sat in a 446px track — its band, divider and any right- or
/// centre-aligned label left of the column. At 1440px, in every plain
/// layout mode, with a fill column and without, each header cell has its
/// column's left edge and width.
#[wasm_bindgen_test]
async fn regression_header_shares_fill_and_stretched_column_widths_with_the_body() {
    let mut failures = Vec::new();
    for fill in [true, false] {
        for (scroll_x, scroll_y) in [(false, false), (true, false), (false, true), (true, true)] {
            let (backend, registry, world) = harness();
            let realized = world.enter(|| {
                idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
                realize(&backend, &registry, view().child(fill_and_fixed(fill, scroll_x, scroll_y)).build())
            });
            let root = realized.collect_nodes().pop().expect("one root");
            let host = mount_in(1440.0, root);
            settle(&world).await;
            for m in header_body_mismatches(&host) {
                failures.push(format!("fill={fill} scroll_x={scroll_x} scroll_y={scroll_y}: {m}"));
            }
            drop(realized);
        }
    }
    assert!(failures.is_empty(), "header and body disagree:\n{}", failures.join("\n"));
}
