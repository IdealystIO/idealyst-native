//! idea-ui as a remote component library. Each area of `spike-ideaui` is
//! mounted from its bundle — every idea-ui component in it an import of the
//! app's copy — and compared against the same tree rendered in-process:
//! the tree, the handle methods the components called (an anchored overlay
//! measuring its trigger through a `Ref` the bundle handed a `Button`), and
//! the tree again after the same interaction.

use host_mock::{pump, Harness};
use runtime_core::{ui, Element};
use stream_spike::IDEA_UI_WASM;

/// The tree as node kinds (and text) in order: no node ids, and no
/// `anchor`s — a remote mount adds anchors where the bundle's tree has
/// reactive holes, which is structure, not output.
fn shape(h: &Harness) -> Vec<String> {
    h.live_roots()
        .into_iter()
        .flat_map(|root| h.live_tree(root).lines().map(str::to_string).collect::<Vec<_>>())
        .map(|line| {
            let line = line.trim_start();
            line.split_once(' ').map_or(line, |(_, kind)| kind).to_string()
        })
        .filter(|kind| kind != "anchor")
        .collect()
}

/// `line` without node ids (`rect n12` → `rect`).
fn without_ids(line: String) -> String {
    line.split(' ').filter(|w| !(w.starts_with('n') && w[1..].parse::<u32>().is_ok())).collect::<Vec<_>>().join(" ")
}

/// Handle method calls, without node ids.
fn handle_calls() -> Vec<String> {
    host_mock::take_handle_log().into_iter().map(without_ids).collect()
}

#[derive(Debug, PartialEq)]
struct Run {
    mounted: Vec<String>,
    calls: Vec<String>,
    /// What the press did to the backend (style updates included), and the
    /// tree after it.
    pressed: Vec<String>,
    after: Vec<String>,
}

/// Mount `tree` with idea-ui's theme installed, as an app does; then press
/// what shows `press` (if any).
fn run(tree: impl FnOnce() -> Element, press: Option<&str>) -> Run {
    let h = Harness::new();
    h.world.enter(|| idea_ui::install_idea_theme(idea_ui::light_theme()));
    handle_calls();
    let realized = h.mount(h.world.enter(tree));
    h.flush();
    let mounted = shape(&h);
    let calls = handle_calls();
    h.take_log();
    if let Some(label) = press {
        h.press_labelled(label);
        h.flush();
    }
    // Sheet registration is a cache, not output: a sheet that crosses is
    // rebuilt app-side as a new object (the same rules), so a branch the
    // bundle builds registers it where native code reuses its static one.
    let pressed: Vec<String> =
        h.take_log().into_iter().filter(|l| !l.starts_with("register_stylesheet")).map(without_ids).collect();
    let after = shape(&h);
    drop(realized);
    h.flush();
    h.forget_handlers();
    Run { mounted, calls, pressed, after }
}

/// The area from the bundle renders, calls and responds exactly as it does
/// in-process — and shows `shows` (so an empty render can't pass).
fn same_as_native(remote: impl FnOnce() -> Element, native: impl FnOnce() -> Element, shows: &str, press: Option<&str>) {
    pump::install_executor();
    pump::install_scheduler();
    let _remote = remote_host::remote::install(IDEA_UI_WASM).expect("the bundle loads");
    let from_bundle = run(remote, press);
    let in_process = run(native, press);
    let failed: Vec<&String> = from_bundle.mounted.iter().filter(|l| l.contains('⚠')).collect();
    assert!(failed.is_empty(), "the remote area failed:\n{}", failed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
    assert!(
        from_bundle.mounted.iter().any(|l| l.contains(shows)),
        "the area doesn't show {shows:?}:\n{:#?}",
        from_bundle.mounted
    );
    assert_eq!(from_bundle.mounted, in_process.mounted, "remote and in-process trees differ");
    assert_eq!(from_bundle.calls, in_process.calls, "remote and in-process handle calls differ");
    if press.is_some() {
        assert!(!from_bundle.pressed.is_empty(), "the press reached nothing");
    }
    assert_eq!(from_bundle.pressed, in_process.pressed, "the press did different things to the backend");
    assert_eq!(from_bundle.after, in_process.after, "after the press, remote and in-process trees differ");
    assert_eq!(runtime_vocabulary::remote::host::live_trees(), 0, "the remote tree was torn down");
    assert_eq!(runtime_vocabulary::remote::handles::held_handles(), 0, "no handle outlives the tree");
}

#[test]
fn layout() {
    same_as_native(|| ui! { spike_ideaui::LayoutArea() }, spike_ideaui::layout_demo, "on a surface", None);
}

#[test]
fn text_and_status() {
    same_as_native(|| ui! { spike_ideaui::StatusArea() }, spike_ideaui::status_demo, "Unsaved changes", None);
}

#[test]
fn actions() {
    same_as_native(|| ui! { spike_ideaui::ActionsArea() }, spike_ideaui::actions_demo, "pressed 0", Some("Primary"));
}

#[test]
fn forms() {
    same_as_native(|| ui! { spike_ideaui::FormsArea() }, spike_ideaui::forms_demo, "Wi-Fi", Some("Grid"));
}

#[test]
fn dates() {
    same_as_native(|| ui! { spike_ideaui::DatesArea() }, spike_ideaui::dates_demo, "October 2026", None);
}

#[test]
fn navigation() {
    same_as_native(|| ui! { spike_ideaui::NavigationArea() }, spike_ideaui::navigation_demo, "Home", Some("Two"));
}

#[test]
fn overlays() {
    same_as_native(|| ui! { spike_ideaui::OverlaysArea() }, spike_ideaui::overlays_demo, "in a popover", Some("Menu"));
}

#[test]
fn data() {
    same_as_native(|| ui! { spike_ideaui::DataArea() }, spike_ideaui::data_demo, "Admin", Some("Second"));
}



/// The resolved background of every node a theme restyles: at mount, then
/// after the app swaps to the dark theme.
fn themed(tree: impl FnOnce() -> Element) -> (Vec<String>, Vec<String>) {
    let h = Harness::new();
    h.set_style_line(|_, s| format!("bg={:?}", s.background.as_ref().map(|b| b.resolve())));
    h.world.enter(|| idea_ui::install_idea_theme(idea_ui::light_theme()));
    let realized = h.mount(h.world.enter(tree));
    h.flush();
    let styles = |h: &Harness| h.take_log().into_iter().filter(|l| l.starts_with("bg=")).collect::<Vec<_>>();
    let light = styles(&h);
    h.world.enter(|| idea_ui::set_idea_theme(idea_ui::dark_theme()));
    h.flush();
    let dark = styles(&h);
    drop(realized);
    h.flush();
    h.forget_handlers();
    (light, dark)
}

/// Remote code's own `stylesheet!` over idea's tokens (`t.color.background()`,
/// `t.intent.primary.solid_bg()`), on plain primitives — no idea-ui
/// component: the sheet runs in the bundle, the token NAMES cross, and the
/// app resolves them against its installed theme, following a swap.
#[test]
fn a_bundles_own_stylesheet_uses_the_apps_theme_tokens() {
    pump::install_executor();
    pump::install_scheduler();
    let _remote = remote_host::remote::install(IDEA_UI_WASM).expect("the bundle loads");
    let (light, dark) = themed(|| ui! { spike_ideaui::ThemedArea() });
    let (native_light, native_dark) = themed(spike_ideaui::themed_demo);
    assert!(!light.is_empty(), "the bundle's sheets styled nothing");
    assert_eq!(light, native_light, "remote and in-process styles differ (light)");
    assert_eq!(dark, native_dark, "remote and in-process styles differ after the swap");
    assert!(dark.iter().all(|d| !light.contains(d)), "the swap didn't restyle the bundle's nodes: {light:?} → {dark:?}");
    assert_eq!(runtime_vocabulary::remote::host::live_trees(), 0);
}

/// idea-ui props KNOWN not to cross from a bundle yet, as (component path
/// under `idea_ui::components::`, type). Each fails only when a bundle sets
/// it — the app's default stands in otherwise. Render slots built from a
/// context the app makes (`SubMenuSlot`, `AutocompleteSlot`), shared models
/// (`Rc<DateLabels>`, the table's column/row model), animation drivers and
/// `FontFamily` (it holds `&'static` typeface tables) have no encoding.
/// Every `*SlotStyles` (per-instance slot overrides) is in the same state:
/// a bundle restyles through its own `stylesheet!`s instead. Fixing one
/// means deleting its line here; ADDING one is a decision, not a test fix.
///
/// The model-driven `Table` is one such decision: its virtualized rows
/// (`virtualized: VirtualRows`, `cells: TableCells`), its scroller, row
/// drag and phone cards are all driven by the column model
/// (`columns: Vec<TableColumn>`), which can't cross, and their callbacks
/// borrow ids (`Fn(&ColumnId)`) or build elements per cell. A crossing for
/// any one of them alone would carry nothing a bundle could use, so the
/// whole group stays app-side: a bundle builds a `Table` from `TableRow` /
/// `TableCell` children, which cross (the `data` area).
const KNOWN_UNCROSSABLE: &[(&str, &str)] = &[
    ("autocomplete::Autocomplete", "alloc::rc::Rc<dyn core::ops::function::Fn(idea_ui::components::autocomplete::AutocompleteSlotCx) -> runtime_scene::element::Element>"),
    ("calendar::Calendar", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("calendar::RangeCalendar", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("date_input::DateInput", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("date_input::DateTimeInput", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("date_picker::DatePicker", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("date_picker::DateRangePicker", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("date_picker::DateTimePicker", "core::option::Option<alloc::rc::Rc<idea_ui::date::DateLabels>>"),
    ("menu::SubMenu", "alloc::rc::Rc<dyn core::ops::function::Fn(idea_ui::components::menu::SubMenuSlotCx) -> runtime_scene::element::Element>"),
    ("modal::Modal", "core::option::Option<runtime_vocabulary::glue::animation::AnimatedValue<f32>>"),
    ("table::Table", "runtime_vocabulary::glue::Reactive<idea_ui::components::table::TableInset>"),
    ("table::Table", "alloc::vec::Vec<idea_ui::components::table::columns::TableColumn>"),
    ("table::Table", "core::option::Option<runtime_world::Signal<alloc::collections::btree::map::BTreeMap<idea_ui::components::table::columns::ColumnId, f32>>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(idea_ui::components::table::columns::ColumnId, core::option::Option<f32>)>>"),
    ("table::Table", "core::option::Option<runtime_world::Signal<alloc::collections::btree::set::BTreeSet<idea_ui::components::table::rows::RowId>>>"),
    ("table::Table", "core::option::Option<idea_ui::components::table::TableEmpty>"),
    ("table::TableCell", "table::ColSpan"),
    ("table::TableRow", "core::option::Option<idea_ui::components::table::rows::RowId>"),
    ("table::cards::TableCardItem", "alloc::rc::Rc<idea_ui::components::table::cards::CardsModel>"),
    ("table::cards::TableCards", "alloc::vec::Vec<idea_ui::components::table::columns::TableColumn>"),
    ("table::cards::TableCards", "alloc::rc::Rc<dyn core::ops::function::Fn(usize) -> idea_ui::components::table::rows::RowId>"),
    ("table::cards::TableCards", "alloc::rc::Rc<dyn core::ops::function::Fn(usize, &'_ idea_ui::components::table::columns::ColumnId) -> runtime_scene::element::Element>"),
    ("table::cards::TableCards", "core::option::Option<runtime_world::Signal<alloc::collections::btree::set::BTreeSet<idea_ui::components::table::rows::RowId>>>"),
    ("table::columns::ColumnResizeHandle", "idea_ui::components::table::columns::TableColumn"),
    ("table::columns::ColumnResizeHandle", "runtime_world::Signal<alloc::collections::btree::map::BTreeMap<idea_ui::components::table::columns::ColumnId, f32>>"),
    ("table::columns::ColumnResizeHandle", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(idea_ui::components::table::columns::ColumnId, core::option::Option<f32>)>>"),
    ("table::group::TableGroup", "core::option::Option<idea_ui::components::table::rows::RowId>"),
    // The model-driven Table (see above): virtualized rows, current cell,
    // scroller, row drag, phone cards.
    ("table::Table", "alloc::rc::Rc<idea_ui::components::table::scroller::TableScrollerInner>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(idea_ui::components::table::columns::ColumnId, usize)>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::rows::RowId) -> alloc::string::String>>"),
    ("table::Table", "core::option::Option<idea_ui::components::table::row_drag::RowDrag>"),
    ("table::Table", "alloc::rc::Rc<dyn core::ops::function::Fn() -> usize>"),
    ("table::Table", "alloc::rc::Rc<dyn core::ops::function::Fn(usize) -> idea_ui::components::table::rows::RowId>"),
    ("table::Table", "idea_ui::components::table::virtual_table::CellSource"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::columns::ColumnId) -> core::option::Option<idea_ui::components::table::SortState>>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::columns::ColumnId, idea_ui::components::table::SortState)>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::columns::ColumnId) -> core::option::Option<idea_ui::components::table::styles::TableSlotStyles>>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::columns::ColumnId) -> core::option::Option<runtime_scene::element::Element>>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(usize, &'_ idea_ui::components::table::columns::ColumnId) -> bool>>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(usize, &'_ idea_ui::components::table::columns::ColumnId) -> core::option::Option<alloc::string::String>>>"),
    ("table::Table", "runtime_world::Signal<core::option::Option<idea_ui::components::table::cursor::CurrentCell>>"),
    ("table::Table", "idea_ui::components::table::cursor::EnterMove"),
    ("table::Table", "alloc::vec::Vec<(idea_ui::components::table::columns::ColumnId, alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::cursor::CellEdit) -> runtime_scene::element::Element>)>"),
    ("table::Table", "alloc::vec::Vec<(idea_ui::components::table::columns::ColumnId, alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::rows::RowId)>)>"),
    ("table::Table", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::rows::RowId, &'_ idea_ui::components::table::columns::ColumnId) -> bool>>"),
    ("table::Table", "alloc::vec::Vec<idea_ui::components::table::columns::ColumnId>"),
    ("table::Table", "core::option::Option<runtime_shared::breakpoint::Breakpoint>"),
    ("table::Table", "idea_ui::components::table::cards::CardPresentation"),
    ("table::cards::TableCardRow", "alloc::rc::Rc<idea_ui::components::table::cards::CardsModel>"),
    ("table::cards::TableCards", "idea_ui::components::table::cards::CardPresentation"),
    ("table::cards::TableCards", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(usize, &'_ idea_ui::components::table::columns::ColumnId) -> bool>>"),
    ("table::cards::TableCards", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(usize, &'_ idea_ui::components::table::columns::ColumnId) -> core::option::Option<alloc::string::String>>>"),
    ("table::cards::TableCards", "core::option::Option<alloc::rc::Rc<dyn core::ops::function::Fn(&'_ idea_ui::components::table::rows::RowId) -> alloc::string::String>>"),
    ("table::cards::TableCards", "alloc::rc::Rc<idea_ui::components::table::scroller::TableScrollerInner>"),
    ("typography::Typography", "runtime_vocabulary::glue::Reactive<core::option::Option<runtime_shared::style::FontFamily>>"),
];

/// Every idea-ui component's props cross from a bundle, but the known
/// list above — checked statically, prop type by prop type
/// (`#[derive(Remote)]` row items field by field), so a new prop type that
/// can't cross fails here rather than in the first bundle that sets it.
/// `test_id: Option<&'static str>` (on components and on the row items:
/// `Tab`, `MenuEntry`, `RadioOption`, …), `Image.src: ImageSource` and
/// `Typography.spans` each broke remote areas with no test naming the type.
#[test]
fn every_idea_ui_component_s_props_cross_from_a_bundle() {
    use runtime_vocabulary::remote::host::{app_component_names, uncrossable_app_props};
    const PREFIX: &str = "idea_ui::components::";
    let registered = app_component_names().into_iter().filter(|n| n.starts_with(PREFIX)).count();
    assert!(registered > 50, "only {registered} idea-ui components registered for bundles: the sweep would prove nothing");
    let mut found: Vec<(String, String)> = Vec::new();
    for (component, failures) in uncrossable_app_props() {
        let Some(component) = component.strip_prefix(PREFIX) else { continue };
        for failure in failures {
            // "`<type>` can't cross <how> (in <path>)"
            let ty = failure.split('`').nth(1).unwrap_or(&failure).to_string();
            if !ty.ends_with("SlotStyles") {
                found.push((component.to_string(), ty));
            }
        }
    }
    let known: Vec<(String, String)> = KNOWN_UNCROSSABLE.iter().map(|(c, t)| (c.to_string(), t.to_string())).collect();
    let new: Vec<String> = found.iter().filter(|f| !known.contains(f)).map(|(c, t)| format!("{c}: `{t}`")).collect();
    assert!(new.is_empty(), "idea-ui props that can't cross from a remote component:\n{}", new.join("\n"));
    let fixed: Vec<String> = known.iter().filter(|k| !found.contains(k)).map(|(c, t)| format!("{c}: `{t}`")).collect();
    assert!(fixed.is_empty(), "these cross now — drop them from KNOWN_UNCROSSABLE:\n{}", fixed.join("\n"));
}
