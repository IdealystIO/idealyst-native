//! Navigation — Breadcrumbs, Tabs, Pagination, Menu, List.
//!
//! Each `pub fn` returns the page **body only** — a column of demo
//! `Section`s. The central page frame renders the title, lead, group
//! overline, status badge, and the `Usage` panel, so these bodies never
//! render their own title/lead/scroll wrapper.

use std::rc::Rc;

use runtime_core::primitives::portal::AnchorTarget;
use runtime_core::{rx, signal, ui, Element, IntoElement, PressableHandle, Ref, Signal};
use icons_lucide::{CHEVRON_RIGHT, COPY, PENCIL, SHARE_2, TRASH_2};
use idea_ui::{
    tone, typography_kind, variant, Avatar, AvatarSize, Breadcrumbs, Button, Crumb, Field, Icon, List,
    ListItem, Menu, MenuEntry, MenuItem, MenuLabel, MenuSeparator, Pagination, Stack, StackAxis,
    StackGap, StackPadding, SubMenu, SubMenuSlot, Tab, TabIndicator, Tabs, Tag, Typography,
};

use crate::pages::body;
use crate::shell::{Callout, CodePanel, DemoSurface, Prop, PropsTable, Section, H3, P};

/// Icon size for menu/list leading glyphs.
const ROW_ICON_PX: f32 = 18.0;
/// Trailing chevron glyph size on list rows.
const CHEVRON_PX: f32 = 16.0;

// =============================================================================
// Breadcrumbs
// =============================================================================

pub fn breadcrumbs() -> Element {
    let noop: Rc<dyn Fn()> = Rc::new(|| {});

    body(vec![
        ui! {
            Section(title = "Default".to_string()) {
                P(content = "A root-first trail. Earlier crumbs built with `Crumb::linked` \
                    are clickable; the last crumb renders as the current page (emphasized, \
                    not clickable).".to_string())
                DemoSurface {
                    Breadcrumbs(items = vec![
                        Crumb::linked("Home", noop.clone()),
                        Crumb::linked("Library", noop.clone()),
                        Crumb::new("Settings"),
                    ])
                }
                CodePanel(src = r##"Breadcrumbs(items = vec![
    Crumb::linked("Home", go_home),
    Crumb::linked("Library", go_library),
    Crumb::new("Settings"), // current page — not linked
])"##.to_string())
            }
        },
        ui! {
            Section(title = "Overflow".to_string()) {
                P(content = "A deep trail wraps within its row; the separator glyph is \
                    configurable via the `separator` prop.".to_string())
                DemoSurface {
                    Breadcrumbs(
                        separator = "›".to_string(),
                        items = vec![
                            Crumb::linked("Workspace", noop.clone()),
                            Crumb::linked("Projects", noop.clone()),
                            Crumb::linked("Idealyst", noop.clone()),
                            Crumb::linked("crates", noop.clone()),
                            Crumb::linked("idea-ui", noop.clone()),
                            Crumb::new("breadcrumbs.rs"),
                        ],
                    )
                }
            }
        },
        ui! {
            Section(title = "Icon separator".to_string()) {
                P(content = "Pass `separator_icon` to draw an icon between crumbs instead of \
                    a text glyph — both forms are supported (the glyph is the fallback when \
                    no icon is set). Linked crumbs show a pointer cursor on hover.".to_string())
                DemoSurface {
                    Breadcrumbs(
                        separator_icon = Some(CHEVRON_RIGHT),
                        items = vec![
                            Crumb::linked("Home", noop.clone()),
                            Crumb::linked("Components", noop.clone()),
                            Crumb::new("Breadcrumbs"),
                        ],
                    )
                }
                CodePanel(src = r##"Breadcrumbs(
    separator_icon = Some(icons_lucide::CHEVRON_RIGHT),
    items = vec![
        Crumb::linked("Home", go_home),
        Crumb::linked("Components", go_components),
        Crumb::new("Breadcrumbs"),
    ],
)"##.to_string())
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "items",          ty: "Vec<Crumb>",       desc: "Trail in order. Crumb::new(label) is plain; Crumb::linked(label, on_press) is clickable. The last crumb always renders as the current page." },
                    Prop { name: "separator",      ty: "String",           desc: "Glyph drawn between crumbs. Default: \"/\". Ignored when separator_icon is set." },
                    Prop { name: "separator_icon", ty: "Option<IconData>", desc: "Icon drawn between crumbs instead of the glyph. None falls back to separator." },
                ])
            }
        },
    ])
}

// =============================================================================
// Tabs
// =============================================================================

pub fn tabs() -> Element {
    body(vec![
        tabs_underline_section(),
        tabs_pill_section(),
        tabs_padding_section(),
        tabs_props_section(),
    ])
}

fn tabs_underline_section() -> Element {
    let active = signal("overview".to_string());
    let on_change: Rc<dyn Fn(String)> = Rc::new(move |id| active.set(id));

    // The strip owns the active id; the caller swaps the panel with a `match`
    // on that same id inside `ui!`. A `String` can't be matched against
    // literals directly, so the arms compare in guards.
    let panel = ui! {
        match active.get() {
            id if id == "overview" => {
                Stack(gap = StackGap::Sm) {
                    H3(content = "Overview".to_string())
                    P(content = "The Overview panel is mounted whenever its id is active; \
                        switching tabs disposes this subtree and mounts a fresh one for the \
                        newly-active panel.".to_string())
                }
            }
            id if id == "activity" => {
                Stack(gap = StackGap::Sm) {
                    H3(content = "Activity".to_string())
                    P(content = "Because the panel is rebuilt on every tab change, signal \
                        subscriptions inside it release when the user switches away — no \
                        stale effects accumulate.".to_string())
                }
            }
            _ => {
                Stack(gap = StackGap::Sm) {
                    H3(content = "Settings".to_string())
                    P(content = "The strip doesn't dictate panel layout — each branch returns \
                        whatever primitive tree makes sense for that view.".to_string())
                }
            }
        }
    };

    ui! {
        Section(title = "Underline".to_string()) {
            P(content = "The default indicator — a 2px accent underline beneath the active \
                tab. Bind `active` to a Signal and wire `on_change` to set it.".to_string())
            DemoSurface {
                Tabs(
                    active = active,
                    on_change = on_change,
                    tabs = signal(vec![
                        Tab::new("overview", "Overview"),
                        Tab::new("activity", "Activity"),
                        Tab::new("settings", "Settings"),
                    ]),
                )
                panel
            }
            CodePanel(src = r##"let active = signal("overview".to_string());
let on_change: Rc<dyn Fn(String)> = Rc::new(move |id| active.set(id));

// Swap the panel with a `match` on the same id — a `String`, so the arms
// compare in guards.
let panel = ui! {
    match active.get() {
        id if id == "overview" => { /* Overview content */ }
        id if id == "activity" => { /* Activity content */ }
        _ => { /* Settings content */ }
    }
};

ui! {
    Tabs(
        active = active,                  // active tab's id (Reactive<String>)
        on_change = on_change,            // Fn(String) — the tapped id
        tabs = signal(vec![              // reactive, id-keyed list
            Tab::new("overview", "Overview"),
            Tab::new("activity", "Activity"),
            Tab::new("settings", "Settings"),
        ]),
    )
    panel
}"##.to_string())
        }
    }
}

fn tabs_pill_section() -> Element {
    let active = signal("list".to_string());
    let on_change: Rc<dyn Fn(String)> = Rc::new(move |id| active.set(id));

    ui! {
        Section(title = "Pill".to_string()) {
            P(content = "`TabIndicator::Dot` gives the compact switcher look — a leading \
                colored dot plus a chip background on the active tab.".to_string())
            DemoSurface {
                Tabs(
                    indicator = TabIndicator::Dot,
                    active = active,
                    on_change = on_change,
                    tabs = signal(vec![
                        Tab::new("list", "List"),
                        Tab::new("grid", "Grid"),
                        Tab::new("cards", "Cards"),
                    ]),
                )
            }
        }
    }
}

fn tabs_padding_section() -> Element {
    let active = signal("inbox".to_string());
    let on_change: Rc<dyn Fn(String)> = Rc::new(move |id| active.set(id));

    ui! {
        Section(title = "Padding".to_string()) {
            P(content = "`padding_horizontal` insets the tabs from the bar's ends while the \
                divider still runs the full width — so the first tab lines up with content \
                below it instead of the bar's edge. The inset scrolls with the tabs. It is \
                horizontal only, so the active underline stays on the divider.".to_string())
            DemoSurface {
                Tabs(
                    padding_horizontal = StackPadding::Lg,
                    active = active,
                    on_change = on_change,
                    tabs = signal(vec![
                        Tab::new("inbox", "Inbox"),
                        Tab::new("sent", "Sent"),
                        Tab::new("archive", "Archive"),
                    ]),
                )
            }
            CodePanel(src = r##"ui! {
    Tabs(
        padding_horizontal = StackPadding::Lg,  // None (default), Xs … Xl
        active = active,
        on_change = on_change,
        tabs = signal(vec![
            Tab::new("inbox", "Inbox"),
            Tab::new("sent", "Sent"),
            Tab::new("archive", "Archive"),
        ]),
    )
}"##.to_string())
        }
    }
}

fn tabs_props_section() -> Element {
    ui! {
        Section(title = "Props".to_string()) {
            PropsTable(rows = vec![
                Prop { name: "tabs",      ty: "Signal<Vec<Tab>>",   desc: "Reactive, id-keyed list. Tab::new(id, label); tabs reconcile by id so a surviving tab keeps its state. Wrap a fixed set in signal!." },
                Prop { name: "active",    ty: "Reactive<String>",   desc: "The active tab's id. Drives the strip highlight and is the caller's source of truth for panel swap." },
                Prop { name: "on_change", ty: "Rc<dyn Fn(String)>", desc: "Fires when the user taps a tab; receives the tapped tab's id." },
                Prop { name: "indicator", ty: "TabIndicator",       desc: "Underline (default) or Dot (compact dot + chip pill)." },
                Prop { name: "padding_horizontal", ty: "StackPadding", desc: "Insets the tabs from the bar's ends; the divider still spans the full width. None (default), Xs, Sm, Md, Lg, Xl." },
                Prop { name: "fill",      ty: "bool",               desc: "Take a row parent's leftover width. Default false: the bar sizes to its tabs, and a column stretches it across." },
                Prop { name: "Tab::test_id", ty: "fn(&'static str)", desc: "Robot / E2E id on that tab's pressable: Tab::new(id, label).test_id(\"…\")." },
            ])
            Callout(label = "Tabs vs Segmented Control".to_string()) {
                P(content = "Use Tabs when each option opens a distinct content surface. For \
                    flipping a single value across three or four options, reach for a \
                    Segmented Control instead.".to_string())
            }
        }
    }
}

// =============================================================================
// Pagination
// =============================================================================

pub fn pagination() -> Element {
    let page = signal(3usize);
    let on_page: Rc<dyn Fn(usize)> = Rc::new(move |p| page.set(p));

    body(vec![
        ui! {
            Section(title = "Windowed".to_string()) {
                P(content = "Controlled — `page` (1-based) is the source of truth; the chevrons \
                    and page buttons fire `on_change` with the requested page. For a large \
                    `total` the middle collapses to ellipses around the current page, with the \
                    first and last always shown. On a phone (below `Md`) every page number and \
                    stepper is a 44pt tap target and the cells touch, so the window narrows to the \
                    current page alone between first and last (‹ 1 … 10 … 20 ›, all pages up to five) \
                    and the row fits a 360pt phone. From `Md` up the cells are 32pt with a gap and \
                    the window shows a page either side of the current one. The current page tells \
                    assistive tech it is the current page (`aria-current=\"page\"` on the web, \
                    selected on native platforms), not only by its fill.".to_string())
                DemoSurface {
                    Pagination(page = page, total = 20usize, on_change = on_page)
                }
                CodePanel(src = r##"let page = signal(1usize);
ui! {
    Pagination(
        page = page,                       // Signal<usize>, 1-based
        total = 20usize,
        on_change = move |p: usize| page.set(p),
    )
}"##.to_string())
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "page",      ty: "Signal<usize>",     desc: "Current page, 1-based. The host owns the signal." },
                    Prop { name: "total",     ty: "usize",             desc: "Total number of pages (>= 1)." },
                    Prop { name: "on_change", ty: "Rc<dyn Fn(usize)>", desc: "Fires with the requested page when the user navigates." },
                    Prop { name: "previous_label", ty: "String", desc: "Accessible name of the ‹ stepper (screen readers, robot `label` queries). Default \"Previous page\"; pass a translation to localize." },
                    Prop { name: "next_label", ty: "String", desc: "Accessible name of the › stepper. Default \"Next page\"." },
                ])
            }
        },
    ])
}

// =============================================================================
// Menu
// =============================================================================

pub fn menu() -> Element {
    let open = signal(false);
    let trigger: Ref<PressableHandle> = Ref::new();
    let open_menu: Rc<dyn Fn()> = Rc::new(move || open.set(true));
    let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));
    let dismiss: Rc<dyn Fn()> = close.clone();

    let folders = vec![
        MenuEntry::new("Inbox", close.clone()),
        MenuEntry::new("Archive", close.clone()),
        MenuEntry::new("Spam", close.clone()),
    ];

    body(vec![
        ui! {
            Section(title = "Anchored menu".to_string()) {
                P(content = "An anchored command surface composed from MenuItem / MenuLabel / \
                    MenuSeparator / SubMenu. The host owns an open-state signal and gates \
                    mounting — the same shape as Popover. Items carry leading icons, trailing \
                    keyboard shortcuts, and a destructive row. With sheet_on_phone, below Sm the \
                    same rows open in a bottom sheet, and a SubMenu there opens its entries in a \
                    second sheet.".to_string())
                DemoSurface {
                    Button(
                        label = "Actions".to_string(),
                        on_click = open_menu,
                        tone = tone::Neutral,
                        variant = variant::Soft,
                        bind_to = Some(trigger),
                    )
                    if open.get() {
                        Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(dismiss.clone())) {
                            MenuLabel(text = "Edit")
                            MenuItem(
                                label = "Rename",
                                on_select = close.clone(),
                                leading = Some(menu_icon(PENCIL)),
                                trailing = Some(shortcut("⌘R")),
                            )
                            MenuItem(
                                label = "Duplicate",
                                on_select = close.clone(),
                                leading = Some(menu_icon(COPY)),
                                trailing = Some(shortcut("⌘D")),
                            )
                            MenuSeparator()
                            MenuLabel(text = "Organize")
                            SubMenu(label = "Move to…", items = folders.clone())
                            MenuItem(
                                label = "Share",
                                on_select = close.clone(),
                                leading = Some(menu_icon(SHARE_2)),
                            )
                            MenuItem(
                                label = "Publish (nothing to publish)",
                                on_select = close.clone(),
                                disabled = true,
                                test_id = Some("menu-publish"),
                            )
                            MenuSeparator()
                            MenuItem(
                                label = "Delete",
                                on_select = close.clone(),
                                leading = Some(menu_icon_tone(TRASH_2, tone::Danger.into())),
                                trailing = Some(shortcut("⌫")),
                            )
                        }
                    }
                }
                CodePanel(src = r##"let open = signal(false);
let trigger: Ref<PressableHandle> = Ref::new();
let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));

ui! {
    Button(label = "Actions".into(), on_click = move || open.set(true), bind_to = Some(trigger))
    if open.get() {
        Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(close.clone())) {
            MenuLabel(text = "Edit")
            MenuItem(label = "Rename", on_select = close.clone(), trailing = Some(shortcut))
            MenuSeparator()
            SubMenu(label = "Move to…", items = vec![
                MenuEntry::new("Inbox", close.clone()),
                MenuEntry::new("Archive", close.clone()),
            ])
            MenuItem(label = "Delete", on_select = close.clone()) // destructive
        }
    }
}"##.to_string())
            }
        },
        searchable_submenu(),
        capped_submenu(),
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "target",     ty: "Option<AnchorTarget>", desc: "Menu: element to anchor against — AnchorTarget::from(some_ref). Required for the anchored panel; the phone sheet ignores it." },
                    Prop { name: "sheet_on_phone", ty: "bool", desc: "Menu: below Sm, open the rows in a bottom sheet (header and footer pinned; a SubMenu opens its entries in a second sheet). Default false: the anchored panel at every width." },
                    Prop { name: "on_dismiss", ty: "Option<Rc<dyn Fn()>>", desc: "Menu: fires on click-outside / Escape; flip your open-state signal here." },
                    Prop { name: "children",   ty: "Vec<Element>",         desc: "Menu: rows — MenuItem / MenuLabel / MenuSeparator / SubMenu." },
                    Prop { name: "label",      ty: "Reactive<String>",     desc: "MenuItem: row label. Static or live." },
                    Prop { name: "on_select",  ty: "Rc<dyn Fn()>",         desc: "MenuItem: fires when the row is chosen. Typically also closes the menu." },
                    Prop { name: "leading",    ty: "Option<Element>",      desc: "MenuItem: optional leading element (icon, avatar)." },
                    Prop { name: "trailing",   ty: "Option<Element>",      desc: "MenuItem: optional trailing element (shortcut hint, badge), pushed right." },
                    Prop { name: "disabled",   ty: "Reactive<bool>",       desc: "MenuItem: dimmed, not lit by hover or a dragged press, not picked by a press, drag-release or the keyboard, and read as disabled. It keeps its place, so the menu doesn't shift." },
                    Prop { name: "header",     ty: "Option<Element>",      desc: "Menu: element pinned ABOVE the scrolling rows (a search field, a heading) — it stays put while the rows scroll." },
                    Prop { name: "footer",     ty: "Option<Element>",      desc: "Menu: element pinned BELOW the scrolling rows (a \"Clear\" / \"Add ‹query›\" action)." },
                    Prop { name: "items",      ty: "Reactive<Vec<MenuEntry>>", desc: "SubMenu: flyout contents as reconstructable data. A bare Vec is snapshotted per open; pass rx!(…) to filter the rows live." },
                    Prop { name: "header",     ty: "Option<SubMenuSlot>",  desc: "SubMenu: slot pinned above the flyout's rows, built per open with a SubMenuSlotCx (cx.dismiss closes the flyout)." },
                    Prop { name: "footer",     ty: "Option<SubMenuSlot>",  desc: "SubMenu: slot pinned below the flyout's rows. Same builder shape as header." },
                    Prop { name: "max_width",  ty: "Option<f32>",          desc: "Menu / SubMenu: caps the panel's width in pixels. Labels are one line, so a longer one ends in \"…\". None sizes the panel to its longest row." },
                    Prop { name: "MenuEntry::leading / ::trailing", ty: "impl Fn() -> Element", desc: "SubMenu entry: element before the label / pushed to the row's end (a status mark). A builder, run on each open." },
                    Prop { name: "test_id", ty: "Option<&'static str>", desc: "MenuItem: id on the row's pressable. SubMenu: id on the trigger row; each flyout row takes MenuEntry::test_id(\"…\")." },
                ])
            }
        },
    ])
}

/// A muted menu/list leading icon.
fn menu_icon(data: runtime_core::IconData) -> Element {
    ui! { Icon(data = data, size = ROW_ICON_PX) }
}

/// A toned menu/list leading icon (e.g. the destructive Delete row).
fn menu_icon_tone(data: runtime_core::IconData, t: idea_ui::ToneRef) -> Element {
    ui! { Icon(data = data, size = ROW_ICON_PX, tone = Some(t)) }
}

/// The folder list the searchable-submenu demo filters.
const DEMO_FOLDERS: &[&str] =
    &["Inbox", "Archive", "Spam", "Drafts", "Receipts", "Travel", "Design review"];

/// The demo's live flyout rows: every folder whose name contains the query,
/// each wired to close the menu on pick. Takes the open-state signal (`Copy`)
/// rather than a handler `Rc` so it can be called from inside `rx!` — the
/// row list is rebuilt on every keystroke, and a captured `Rc` couldn't be
/// moved into that closure from the enclosing reactive scope.
fn folder_entries(query: &str, open: Signal<bool>) -> Vec<MenuEntry> {
    let q = query.to_lowercase();
    DEMO_FOLDERS
        .iter()
        .filter(|name| name.to_lowercase().contains(&q))
        .map(|name| MenuEntry::new(*name, Rc::new(move || open.set(false)) as Rc<dyn Fn()>))
        .collect()
}

/// A `SubMenu` whose header pins a search field over a live `items` list.
/// A SubMenu of long names held to a width, each row carrying a status
/// tag at its end — the CrewForge automation-filter shape.
fn capped_submenu() -> Element {
    let open = signal(false);
    let trigger: Ref<PressableHandle> = Ref::new();
    let open_menu: Rc<dyn Fn()> = Rc::new(move || open.set(true));
    let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));

    let rules: [(&'static str, bool); 4] = [
        ("When MG-05 Non-Routine Hazardous Task Authorisation is completed, generate MG-05 permit", true),
        ("Daily pre-start checklist reminder", true),
        ("When a gas test reads above the limit, notify the shift supervisor and safety officer", false),
        ("Weekly crew hours summary", true),
    ];
    let picked: Vec<Signal<bool>> = rules.iter().map(|_| signal(false)).collect();
    let items: Vec<MenuEntry> = rules
        .iter()
        .zip(picked.iter().copied())
        .map(|((name, active), on)| {
            let active = *active;
            MenuEntry::checkable(*name, on, Rc::new(move || on.set(!on.get())))
                .trailing(move || status_tag(active))
        })
        .collect();

    ui! {
        Section(title = "Width-capped submenu".to_string()) {
            P(content = "`max_width` caps a Menu or SubMenu panel; menu labels are one line, so \
                a longer one ends in \"…\". `MenuEntry::trailing` (and `::leading`) put an \
                element on a data-driven row, matching MenuItem's slots — here each rule's \
                on/off state. They are builders because the flyout rebuilds its rows on every \
                open.".to_string())
            DemoSurface {
                Button(
                    label = "Filter".to_string(),
                    on_click = open_menu,
                    tone = tone::Neutral,
                    variant = variant::Soft,
                    bind_to = Some(trigger),
                )
                if open.get() {
                    Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(close.clone())) {
                        SubMenu(label = "Automation", items = items.clone(), max_width = Some(280.0))
                    }
                }
            }
            CodePanel(src = r##"let items: Vec<MenuEntry> = rules.iter().map(|rule| {
    let active = rule.active;
    MenuEntry::checkable(rule.name.clone(), rule.picked, toggle(rule))
        .trailing(move || status_tag(active))
}).collect();

ui! {
    Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(close)) {
        SubMenu(label = "Automation", items = items, max_width = Some(280.0))
    }
}"##.to_string())
        }
    }
}

/// A rule's on/off mark for a menu row's trailing slot.
fn status_tag(active: bool) -> Element {
    let (label, t): (&str, idea_ui::ToneRef) =
        if active { ("On", tone::Success.into()) } else { ("Off", tone::Neutral.into()) };
    ui! { Tag(label = label.to_string(), tone = t, variant = variant::Soft) }
}

fn searchable_submenu() -> Element {
    let open = signal(false);
    let query = signal(String::new());
    let trigger: Ref<PressableHandle> = Ref::new();
    let open_menu: Rc<dyn Fn()> = Rc::new(move || open.set(true));
    let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));

    ui! {
        Section(title = "Searchable submenu".to_string()) {
            P(content = "A SubMenu takes the same pinned slots as Menu, as BUILDERS — its \
                flyout is constructed fresh on every open. The header holds the search field; \
                the caller owns the query signal and hands the survivors back through a live \
                items (rx!), so a keystroke re-renders the rows alone and the field keeps its \
                caret. A flyout carrying a slot latches once the pointer has been inside it, \
                so drifting off the panel can't close the box you are typing in — it closes \
                on a pick, on Escape or an outside click, or when another submenu opens.".to_string())
            DemoSurface {
                Button(
                    label = "Organize".to_string(),
                    on_click = open_menu,
                    tone = tone::Neutral,
                    variant = variant::Soft,
                    bind_to = Some(trigger),
                )
                if open.get() {
                    Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(close.clone())) {
                        MenuLabel(text = "Organize")
                        SubMenu(
                            label = "Move to…",
                            header = Some(SubMenuSlot::new(move |_cx| {
                                // The caller owns the query: `Field` reports
                                // edits, it never writes the signal itself —
                                // and that write is what re-renders `items`.
                                // Built inside the slot because the handler
                                // `Rc` can't be moved in from the enclosing
                                // reactive scope (the signal, being `Copy`,
                                // can).
                                let on_change: Rc<dyn Fn(String)> =
                                    Rc::new(move |v: String| query.set(v));
                                ui! {
                                    Field(
                                        value = query,
                                        on_change = on_change,
                                        placeholder = Some("Filter folders…".to_string()),
                                    )
                                }
                            })),
                            items = rx!(folder_entries(&query.get(), open)),
                        )
                    }
                }
            }
            CodePanel(src = r##"let query = signal(String::new());

ui! {
    Menu(target = Some(AnchorTarget::from(trigger)), on_dismiss = Some(close.clone())) {
        SubMenu(
            label = "Move to…",
            // Built fresh on every flyout open; `cx.dismiss` closes it. The
            // handler is built HERE because an `Rc` can't be moved into the
            // builder from the enclosing reactive scope — `query` (a `Copy`
            // signal) can.
            header = Some(SubMenuSlot::new(move |_cx| {
                let on_change: Rc<dyn Fn(String)> = Rc::new(move |v| query.set(v));
                ui! {
                    Field(
                        value = query,
                        on_change = on_change,
                        placeholder = Some("Filter folders…".to_string()),
                    )
                }
            })),
            // LIVE: read inside the flyout, so a keystroke re-renders the
            // rows without rebuilding the panel the field sits on.
            items = rx!(folder_entries(&query.get(), open)),
        )
    }
}"##.to_string())
        }
    }
}

/// A muted right-pushed keyboard-shortcut hint.
fn shortcut(text: &str) -> Element {
    let text = text.to_string();
    ui! { Typography(content = text, muted = true) }
}

// =============================================================================
// List
// =============================================================================

pub fn list() -> Element {
    let noop: Rc<dyn Fn()> = Rc::new(|| {});

    body(vec![
        ui! {
            Section(title = "Rows".to_string()) {
                P(content = "`List` draws the bordered surface and a hairline divider between \
                    consecutive rows. Each `ListItem` is a row with optional leading and \
                    trailing content; passing `on_press` makes the whole row clickable with a \
                    hover highlight, and on a phone (below `Md`) at least a 44pt tap target tall. \
                    A row without `on_press` keeps its natural height.".to_string())
                DemoSurface {
                    List {
                        person_row("Ada Lovelace", "ada@idealyst.dev", "AL", tone::Indigo.into(), noop.clone())
                        person_row("Grace Hopper", "grace@idealyst.dev", "GH", tone::Teal.into(), noop.clone())
                        person_row("Alan Turing", "alan@idealyst.dev", "AT", tone::Amber.into(), noop.clone())
                    }
                }
                CodePanel(src = r##"List {
    ListItem(
        label = "Ada Lovelace",
        leading = Some(ui! { Avatar(initials = "AL", tone = tone::Indigo) }),
        trailing = Some(ui! { Icon(data = icons_lucide::CHEVRON_RIGHT, size = 16.0) }),
        on_press = Some(on_open),
    )
    // …more rows; List inserts the dividers
}"##.to_string())
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                P(content = "`List` is the container; each row is a `ListItem`, clickable only \
                    when `on_press` is Some.".to_string())
                PropsTable(rows = vec![
                    Prop { name: "label",    ty: "Reactive<String>",     desc: "ListItem: row label. Static or live." },
                    Prop { name: "on_press", ty: "Option<Rc<dyn Fn()>>", desc: "ListItem: when Some, the row is clickable (hover highlight + handler) and at least 44pt tall on a phone." },
                    Prop { name: "leading",  ty: "Option<Element>",      desc: "ListItem: optional leading element (icon, avatar)." },
                    Prop { name: "trailing", ty: "Option<Element>",      desc: "ListItem: optional trailing element (badge, chevron), pushed right." },
                    Prop { name: "active",   ty: "bool",                 desc: "ListItem: render the row in its highlighted/selected state." },
                    Prop { name: "test_id", ty: "Option<&'static str>", desc: "ListItem: id on the row — the pressable with on_press, the plain view without." },
                ])
            }
        },
    ])
}

/// One contact row: leading avatar (initials) + title/subtitle stack +
/// trailing chevron, the whole row tappable. The `ListItem` label slot
/// holds a two-line title/subtitle stack so the row reads as a contact.
fn person_row(
    name: &str,
    email: &str,
    initials: &str,
    color: idea_ui::ToneRef,
    on_press: Rc<dyn Fn()>,
) -> Element {
    let avatar = ui! {
        Avatar(initials = initials.to_string(), tone = color, size = AvatarSize::Md)
    };
    let title = name.to_string();
    let subtitle = email.to_string();
    let leading = ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            avatar
            Stack(gap = StackGap::Xs) {
                Typography(content = title, kind = typography_kind::Body)
                Typography(content = subtitle, muted = true)
            }
        }
    };
    let chevron = ui! { Icon(data = icons_lucide::CHEVRON_RIGHT, size = CHEVRON_PX) };
    ui! {
        ListItem(
            label = "".to_string(),
            leading = Some(leading.into_element()),
            trailing = Some(chevron),
            on_press = Some(on_press),
        )
    }
}
