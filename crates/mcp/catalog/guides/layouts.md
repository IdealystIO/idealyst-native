+++
title = "Screen Layouts: idea-ui-layout"
order = 47
tags = ["layout", "responsive", "screens", "idea-ui", "header", "toolbar", "sidebar", "sheet", "dialog", "list states", "empty state", "loading state", "error state", "no results", "retry"]
+++

# Screen Layouts: idea-ui-layout

idea-ui decides what a control looks like. `idea-ui-layout` decides how a
screen is put together at each width: you pick a layout, hand it content,
and it draws the phone, tablet and desktop form. A screen built this way
never reads the breakpoint and writes no breakpoint overlay for gutters,
stacking or column counts.

This guide is how to build with it. The rules each component enforces are
in `crates/ui/idea-ui-layout/RULES.md`, and a working app with one screen
per layout is `crates/ui/idea-ui-layout/examples/layout-demo` (run it with
`idealyst dev --web` from that folder).

## The widths

| | Phone (under 640) | Tablet (640 to 1023) | Desktop (1024 up) |
|---|---|---|---|
| Content | phone layout | desktop layout | desktop layout |
| Sidebar | drawer | drawer | pinned, collapsible |
| A pane beside the content | never | from the layout's own width | yes |
| Menus and popovers | bottom sheet | anchored | anchored |
| Form dialogs | bottom sheet | card | card |

A screen has two layouts, never three: a tablet is the desktop layout with
the sidebar off screen.

## Setup

```toml
[dependencies]
idea-ui = { workspace = true }
idea-ui-layout = { workspace = true }
icons-lucide = { workspace = true }
```

Install the idea theme as usual ([[theming]]). The kit's own tokens (the
page gutter) have defaults and need no install; see "Changing the gutter"
below to override them.

## Step 1: the app frame

One `AppFrame` wraps the whole app. It owns the sidebar: pinned on a
desktop, a drawer on a tablet and a phone.

Make one `SidebarState` and hand the same value to the frame, to every
`SidebarItem` and to every header's `SidebarToggle`. It is `Copy`.

```rust
use idea_ui_layout::{AppFrame, FrameSurface, SidebarCollapse, SidebarItem, SidebarState};

pub fn app() -> Element {
    install_idea_theme(light_theme());
    let sidebar = SidebarState::new(SidebarCollapse::Icons);
    let route = signal(Route::Projects);
    ui! {
        AppFrame(
            state = sidebar,
            surface = FrameSurface::Raised,
            sidebar = vec![ui! {
                Stack(gap = StackGap::Xs, padding = StackPadding::Sm) {
                    SidebarItem(
                        sidebar = sidebar,
                        icon = Some(FOLDER),
                        label = "Projects".to_string(),
                        active = rx!(route.get() == Route::Projects),
                        on_press = to_projects.clone(),
                    )
                    SidebarItem(
                        sidebar = sidebar,
                        icon = Some(USERS),
                        label = "Workers".to_string(),
                        active = rx!(route.get() == Route::Workers),
                        on_press = to_workers.clone(),
                    )
                }
            }],
        ) {
            // The screen on show: a navigator's outlet, or a `match` over
            // your own route signal.
            { nav.outlet }
        }
    }
}
```

On a tablet and a phone the drawer slides over the screen.
`drawer_motion = DrawerMotion::Push` (re-exported by `idea_ui_layout`) slides
the screen aside with the drawer instead, by the drawer's width and on the
same ease: the screen is moved, never laid out narrower, the scrim stays over
it, and a tap on it closes the drawer. Under reduce-motion a pushed screen
and drawer move at once. A pinned sidebar is unaffected.

Two choices are made here, once, for the whole app:

- **`surface`**: `FrameSurface::Flat` puts the sidebar and the screen on one
  surface with a rule between them. `Raised` puts the screen on a card and
  the sidebar on the ground behind it. The card is only drawn where the
  sidebar is pinned. It takes a signal if you want to switch it live.
- **`SidebarCollapse`**: what the pinned sidebar becomes when collapsed.
  `Off` (it does not collapse), `Hidden` (it goes away), or `Icons` (a rail
  of icons). On a tablet and a phone the sidebar is always a drawer with
  full labels; the rail is a desktop form only.

`SidebarItem` draws icon and label when open and the icon alone, with the
label as its tooltip, in the rail. It is the same row in both forms: the
glyph stays where it is and the label fades as the sidebar narrows. Inset
the sidebar's content by `sm` (`StackPadding::Sm`, `SIDEBAR_INSET`) so the
glyphs stand in the middle of the rail. Give it a `count` for a destination
with something waiting: `count = Some(SidebarCount::new(open_tasks,
tone::Neutral))` (a signal, an `rx!` or a plain number) draws the number
at the row's end and a dot on the glyph in the rail, and nothing at zero.
The number is a soft `Tag`; `.variant(variant::Solid).size(TagSize::Sm)` on
the count makes it a small filled notification count. An item with no
`icon` draws its label's first letter in the glyph's seat, in the text
color an icon takes. In the drawer (on a phone) each item is at least a
44 pt tap target tall. Sidebar content of your own (a logo, a
footer) can read `sidebar.is_rail()` to adapt.

The sidebar is the app's navigation landmark (`Role::Navigation`, web
`role="navigation"`), so a screen reader can jump to it. The item whose
`active` is on is the current page to assistive tech (`CURRENT`, web
`aria-current="page"`): drive `active` from the route, as above, and
the mark follows it.

The frame does not avoid the soft keyboard; the app viewport never shrinks
for it. An app with text fields wraps the frame in a
`keyboard_avoiding_view`: `keyboard_avoiding_view { AppFrame(...) { ... } }`.

### A sidebar the reader resizes

`resize = Some(SplitResize::new(width))` makes the pinned sidebar's edge a
handle: drag it, use its arrow keys once Tab reaches it (Shift for larger
steps, Home and End for the ends), or double press it to go back to `reset_to`.
It is the same [`SplitResize`](#splitview) a
`SplitView` takes. The app owns `width`, seeds it from what it saved and
saves it in `on_end`, which fires once per drag or key step.

```rust
let width = signal(saved_sidebar_width.unwrap_or(SIDEBAR_WIDTH));
ui! {
    AppFrame(
        state = sidebar,
        sidebar = items,
        resize = Some(
            SplitResize::new(width)
                .reset_to(SIDEBAR_WIDTH)
                .on_end(move |w| save_sidebar_width(w)),
        ),
    ) {
        { nav.outlet }
    }
}
```

The width stays between `min` (200) and `max` (`SIDEBAR_RESIZE_MAX`, 480)
and leaves the screen `keep_other` (320). Only the pinned column is
resized: a drawer takes `sidebar_width` (`SIDEBAR_WIDTH`, 264), so a wide
saved width never covers a phone. A collapsed sidebar has no handle, and
its rail or hidden width never reaches the signal. The handle's accessible
name is the layout labels' `resize_sidebar`, or `SplitResize::label`.

`sidebar_width` also takes a signal or `rx!`, for a width the app changes
itself. A live width (`resize`, a signal, or a collapsing sidebar) is laid
out in Rust, so a server-rendered page paints its first frame for the
render's viewport until it hydrates.

## Step 2: choose a layout for the screen

Ask in order and stop at the first yes.

1. A canvas being edited, with settings for what is selected?
   **Workbench**: a `Blank` page holding `SplitView(mode = Inspector)`.
2. A sequence of steps a person finishes? **`Flow`**.
3. A set of destinations with one open (settings sections)?
   **`SplitView(mode = Nav)`**.
4. One table of records? **A `Table` page**.
5. Lays itself out edge to edge by its own rules (a board, a map)?
   **A `Blank` page**.
6. Otherwise **a `Content` page**. A record's detail screen is one; with a
   companion panel it holds a `SplitView(mode = Detail)`.

Every screen mounts its own `Page`, a tab of a tabbed record included,
so a navigator's push carries the header with the screen.

## A Content page

The page scrolls as one column under a pinned header. The body is a
`Stack` of `Section`s, `lg` apart. Once the body has scrolled, a soft rule
fades in along the header's foot (the rule a table's head row draws), and
fades out back at the top; the page draws it, so there is nothing to wire.

```rust
use idea_ui_layout::{Action, FieldGrid, FieldGridRow, LabelValue, Page, PageHeader, Section, SidebarToggle, StatGrid};

#[component]
fn WorkerScreen(#[prop(static)] sidebar: SidebarState, worker: Signal<Worker>) -> Element {
    let editing = signal(false);
    ui! {
        Page(
            header = ui! {
                PageHeader(
                    title = rx!(worker.get().name),
                    leading = Some(ui! { SidebarToggle(sidebar = sidebar) }),
                    actions = vec![Action::new("Edit worker", open_edit.clone()).icon(PENCIL).primary()],
                    menu = vec![Action::new("Archive", archive.clone()).icon(ARCHIVE)],
                )
            },
            body = ui! {
                Stack(gap = StackGap::Lg) {
                    StatGrid {
                        // Each child is one tile: your own component, or a Card.
                        Card { Typography(content = "Hours".to_string(), muted = true) Typography(content = hours, kind = typography_kind::H2) }
                        Card { Typography(content = "Shifts".to_string(), muted = true) Typography(content = shifts, kind = typography_kind::H2) }
                    }
                    Section(title = "Employment".to_string()) {
                        Stack(gap = StackGap::Sm) {
                            LabelValue(label = "Hired".to_string(), value = rx!(worker.get().hired_on))
                            LabelValue(label = "Position".to_string(), value = rx!(worker.get().position))
                        }
                    }
                    Section(title = "Contact".to_string()) {
                        FieldGrid(columns = 2_usize) {
                            Field(label = Some("First name".to_string()), value = first)
                            Field(label = Some("Last name".to_string()), value = last)
                            FieldGridRow { Field(label = Some("Notes".to_string()), value = notes) }
                        }
                    }
                }
            },
        ) {
            // The page's children are its dialogs and sheets, mounted beside
            // the frame so nothing the body rebuilds can tear one down.
            EditWorkerDialog(open = editing)
        }
    }
}
```

On a phone the header's primary is its glyph alone, in a filled button. An
app that wants it bare (a ghost glyph in the primary's tone, the same tap
area) calls
`install_layout_defaults(LayoutDefaults { phone_primary: PhonePrimary::Bare })`
once at boot; `PageHeader(phone_primary = Some(PhonePrimary::Filled))`
overrides it for one header. From 640 up the primary is a labelled button.

What the blocks do for you:

| Block | Wide | Phone |
|---|---|---|
| `FieldGrid(columns = 1..=3)` | that many columns | one column |
| `LabelValue` | label beside value; `hint` puts a `?` with a tooltip beside the label | label above value |
| `StatGrid` | four across | two across |
| `ActionBar` | right-aligned row, primary last; Tab goes left to right | full-width, stacked, primary first; Tab goes top to bottom |
| `Section` | a heading and its body, spaced; `hint` is a `?` with a tooltip beside the title, `action` a verb at the heading's right end | the same |

Add no side padding of your own: `Page` applies the gutter. A body that
must run edge to edge passes `bleed = true`.

## A Table page

The page mounts no scroller. The body is bounded to what the header and
toolbar leave, and the table inside owns the one scroller, so the toolbar
and the column labels hold still.

```rust
use idea_ui_layout::{Action, Blank, BottomInset, ListPhase, ListStates, Page, PageVariant, Toolbar, ToolbarButton, ToolbarSearch};

ui! {
    Page(
        variant = PageVariant::Table,
        header = ui! { PageHeader(title = "Headings".to_string(), actions = vec![add_heading.clone()]) },
        toolbar = Some(ui! {
            Toolbar(
                start = Some(ui! { ToolbarSearch(value = search, inline = true, placeholder = "Search headings".to_string()) }),
                end = Some(ui! {
                    ToolbarButton(
                        label = "Filter".to_string(),
                        icon = Some(LIST_FILTER),
                        count = rx!(filters.get().len()),
                        on_press = open_filters.clone(),
                        bind_to = Some(filter_button),
                    )
                }),
            )
        }),
        body = ui! {
            ListStates(
                phase = rx!(load.get()),
                is_empty = rx!(rows.get().is_empty()),
                narrowed = rx!(!search.get().is_empty() || !filters.get().is_empty()),
                blank = Blank::new("No headings yet").action(add_heading.clone()),
                no_match = rx!(format!("No headings match “{}”.", search.get())),
                no_match_action = Some(Action::new("Clear search", clear_search.clone())),
                failed_title = "Couldn't load the headings".to_string(),
                on_retry = Some(reload.clone()),
                retry_label = "Try again".to_string(),
                rows = move || ui! {
                    scroll_view(style = Rows()) {
                        // your table, or rows
                        BottomInset()
                    }
                },
            )
        },
    )
}
```

- **`ListStates`** draws the four things a list shows when it has no rows:
  the loading state, the error state (failed, with a retry button), the
  empty state of a list with no records (blank; offers the action that
  adds the first) and the no-results state (the search or filters removed
  everything; at most a "Clear search" action, since the toolbar is the
  way back). Use it for any list that loads or can be searched, `Table`,
  `List`, `flat_list` or a `for` of rows alike, rather than drawing
  spinners and "nothing here" lines by hand. You supply the words, and
  every line takes a signal or `rx!`, so it can name the team or quote
  the search: `Blank::new(rx!(format!("No one in {} yet.", team.get())))`.
- **`phase`** is a `ListPhase` (`Loading`, `Failed(reason)`, `Ready`). From
  a `resource`: `phase = rx!(ListPhase::of(members.loading(), members.error()))`
  (an empty reason draws the failed title alone).
- **`narrowed`** is what tells blank from empty. Pass whether any search or
  filter is on.
- **`rows`** is a builder. It runs when the list goes from having no rows
  to having some, not on every change to the rows.
- **Your scroller** must be bounded by the page, not by its content:
  `flex_grow: 1`, `flex_shrink: 1`, `min_height: 0`.
- **`BottomInset()`** goes last inside it. See "Safe areas".

The table itself is still `idea_ui::Table`; the kit gives it a seat and its
states.

## A Blank page

Bounded to the window, and nothing else decided: no gutter, no scroller.
The body owns its whole area.

```rust
ui! {
    Page(
        variant = PageVariant::Blank,
        header = ui! { PageHeader(title = "Crew board".to_string()) },
        body = ui! { CrewBoard() },
    )
}
```

A Blank body that cannot work at a phone's width says so with a
`StateMessage` rather than drawing a broken canvas.

## SplitView

Two regions side by side from one width per mode, with one narrow form
each. Crossing the width restyles the regions and remounts neither, so a
half-typed field survives a rotation.

| Mode | For | Beside from | Below that |
|---|---|---|---|
| `Nav` | a list of destinations and the open one | 768 | the list is the screen; opening a destination replaces it |
| `Detail` | a record and a companion panel | 768 | the panel stacks under the record |
| `Inspector` | a canvas and settings for the selection | 1024 | tablet: the pane overlays with ✕. Phone: it docks under the canvas, or swaps with it (`phone = InspectorPhone::Swap`) |

An Inspector whose canvas lies on the ground (an editor's well) passes
`card = true`: beside the canvas the pane is a card, filled, rounded and
lifted, with a gap in place of its rule. The well's fill and padding are
yours. `HelpHint(text = …)` is the `?` on its own, for a place of your own.

An Inspector whose canvas and pane each need the whole phone passes
`phone = InspectorPhone::Swap`: on a phone the canvas fills the split
while `open` is false and the pane fills it while `open` is true, with ✕
for `on_close`. Drive `open` from the screen's own control (a Page |
Fields toggle); never from the width.

The side region (Nav's list, Detail's panel, an Inspector's pane)
scrolls itself. A pane whose content fills its height or brings its own
scroller (a `webview`, a chat log) passes `side_scrolls = false`: the
region is then a plain column its content fills, at every width. `width`
is reactive, so one split can hold details at 320 and a preview at 600
(`width = rx!(if previewing.get() { Some(600.0) } else { None })`); a new
width restyles the pane and remounts nothing.

A side region the reader sizes (a preview they widen) passes `resize`: the
rule between the regions becomes a handle while they sit beside each
other. Dragging it, a double press (reset) and, once Tab focuses it, the
arrow keys (16 px, 64 with Shift; Home and End to the ends) set the width
through a signal you own, in place of `width`. It stays between `min`
(200) and `max`, and leaves the other region at least `keep_other` (320).
`on_end` hears the width once a drag or a key step is over: keep it
there. Below the beside width there is no handle.

```rust
let width = signal(saved_width.unwrap_or(600.0));
ui! {
    SplitView(
        mode = SplitMode::Detail,
        first = chat,
        second = preview,
        side_scrolls = false,
        resize = Some(
            SplitResize::new(width).min(360.0).keep_other(420.0).on_end(move |w| save_width(w)),
        ),
    )
}
```

Settings, in a scrolling page:

```rust
let frame = PageFrame::new();
ui! {
    Page(
        frame = Some(frame),
        header = header,
        body = ui! {
            SplitView(
                mode = SplitMode::Nav,
                first = sections,                       // the list
                second = section_body,                  // the open destination
                open = rx!(open_section.get().is_some()),
                frame = Some(frame),                    // pins the list under the header
                grow = true,
            )
        },
    )
}
```

Pass the same `PageFrame` to the `Page` and the `SplitView` when the split
sits in a `Content` page: the side region then pins under the header while
the page scrolls, instead of starting a second page scroller. Below 768,
give the reader a way back to the list by setting `open` false (a header
action, or your navigator's back).

A workbench, in a bounded page:

```rust
ui! {
    Page(
        variant = PageVariant::Blank,
        header = header,
        body = ui! {
            SplitView(
                mode = SplitMode::Inspector,
                first = canvas,
                second = inspector,
                open = rx!(selected.get().is_some()),   // tablet: shows the pane
                on_close = Some(clear_selection),       // tablet: the overlay's ✕
            )
        },
    )
}
```

## Flow

One step at a time, with its actions pinned at the foot. `Flow` mounts its
own `Page`, so it is the whole screen.

```rust
use idea_ui_layout::{Action, ActionBar, Flow, FlowStep};

ui! {
    Flow(
        header = ui! { PageHeader(title = "New project".to_string(), actions = vec![cancel.clone()]) },
        steps = rx!(vec![
            FlowStep::new("Basics").subtitle("What the project is called").status(basics_answer()),
            FlowStep::new("Shifts").subtitle("When the crews work"),
            FlowStep::new("Crew"),
        ]),
        current = rx!(step.get()),
        on_step = Some(jump_back),          // done steps only
        body = ui! { match step.get() { i => { StepBody(step = *i) } } },
        actions = ui! {
            ActionBar(
                primary = Some(Action::new("Next", next.clone())),
                secondary = vec![Action::new("Back", back.clone())],
                pinned = true,
            )
        },
    )
}
```

From 768 the step list is a column of its own beside the step: it never
moves with the step, and scrolls itself only when it is taller than the
window. Below it the list collapses to "Step 2 of 3 · Shifts" over a
progress bar, and pressing that opens the list as a sheet. Steps ahead
are muted and never respond to a press. `FlowStep::new("Crew").optional()`
tags a step "Optional" (`FlowLabels::optional` translates it).

The pinned `ActionBar` folds under the keyboard while it is up; the step
scrolls above it.

### A flow in a dialog

A walk that opens over the screen (a check-in, a quick setup) is the same
`Flow` with `host = FlowHost::Dialog { … }`, inside a bare `Dialog`:

```rust
use idea_ui_layout::{Dialog, DialogFrame, DialogPhone, Flow, FlowHost, PhoneActions};

ui! {
    Dialog(
        open = open,
        frame = DialogFrame::Bare,          // the surface only: the flow draws the rest
        phone = DialogPhone::FullScreen,
        on_close = close.clone(),           // the backdrop and Escape
        body = move || ui! {
            Flow(
                host = FlowHost::Dialog { title: "Check in".to_string(), on_close: close.clone() },
                steps = rx!(pages(walk)),
                current = rx!(walk.page.get()),
                on_step = Some(jump_back.clone()),
                notice = refusal(),         // a refused answer, on the step it opened
                body = ui! { match walk.page.get() { i => { WalkPage(page = *i) } } },
                actions = ui! {
                    ActionBar(
                        primary = Some(Action::new("Next", next.clone())),
                        secondary = vec![Action::new("Back", back.clone())],
                        pinned = true,
                        phone = PhoneActions::Row,
                    )
                },
            )
        },
    )
}
```

The dialog's head row (the walk's title and its ✕) is at the top, the step
line under it at every width, then the step scrolling and the verbs
pinned. Each screen of the walk returns its own `Flow`, so the title and
verbs change with it: nothing is lifted into the dialog. A flow with no
`steps` draws no line, for the receipt at the end or a hold.
`header` and `companion` belong to a screen and are not drawn here.

## The header

`PageHeader` is slots in a fixed order. You fill them; the header arranges
them for the width.

| Slot | Holds | On a phone |
|---|---|---|
| `leading` | the app's way around: `SidebarToggle` | drawn |
| `nav` | the way back | drawn; what it draws is its own |
| `title`, or `title_content` | the page's name, or your own element for it | drawn; truncates first |
| `menu` | what applies to the whole record | folded into the one ⋮ |
| `status` | the record's status | not drawn |
| `trailing` | something that is not a verb | not drawn |
| `actions` | the verbs | the primary's glyph; the rest folded |

**Actions.** At most three, at most one `primary()`. From 640 they are
labelled buttons. On a phone the primary is its glyph alone, and every
other verb folds into one ⋮ with the record's `menu`, which opens as an
action sheet. Give the primary an `icon` or it keeps its label on a phone.
`keep_on_phone()` keeps a verb with an icon as its glyph on a phone; the
row holds two glyphs, the primary's counted. A verb the screen uses all
the time, such as a panel's toggle, is `glyph()`: its glyph at every width,
before the labelled verbs. `selected(rx!(open.get()))` shows a toggle is on
(the glyph's selected fill, a check once it folds into the ⋮):

```rust
actions = vec![
    Action::new("Preview", toggle_preview).icon(PANEL_RIGHT).glyph().selected(rx!(preview.get())),
    Action::new("Details", toggle_details).icon(INFO).glyph().selected(rx!(details.get())),
],
```

**The way back.** The `nav` slot takes any element. The kit's own is
`HeaderWayBack`: hand it both the ancestors and a pop, and it draws a
back arrow on iOS and Android, and in a window under 640 wide anywhere,
and a linked trail from 640 up on the web and the desktop. With no pop
it draws the trail.

```rust
PageHeader(
    title = "Settings".to_string(),
    nav = Some(ui! {
        HeaderWayBack(
            crumbs = vec![Crumb::linked("Projects", to_projects), Crumb::linked("North Ramp", to_project)],
            on_back = Some(pop),
        )
    }),
)
```

`HeaderTrail` and `HeaderBackButton` are the two forms on their own, for
one form on every platform. `HeaderTrail` folds its ancestors into a "…"
menu on a phone; `fold_on_phone = false` turns that off. For anything else
(first and last crumb, the page named by the last crumb), pass your own
element to `nav` and `title_content`.

## The toolbar

`Toolbar` is the row under the header, passed to `Page(toolbar = …)`. It
holds only what scopes the body; a verb that writes belongs in the
header's actions.

| Slot | Holds |
|---|---|
| `start` | navigation: `ToolbarTabs`, or an inline `ToolbarSearch` where there are no tabs |
| `end` | controls: `ToolbarSearch`, `ToolbarButton`s, a date control, a view switch |
| `below` | a line of its own, for what fits no row at any width |

When the controls would leave `start` under 200 wide, they wrap to a line
of their own, still at the right. The row works this out from the actual
widths, so you write one toolbar for every size.

```rust
Toolbar(
    start = Some(ui! { ToolbarTabs(tabs = tabs, active = rx!(tab.get()), on_change = pick) }),
    end = Some(ui! {
        ToolbarSearch(value = search, placeholder = "Search this project".to_string())
        ToolbarButton(label = "Filter".to_string(), icon = Some(LIST_FILTER), count = rx!(filters_on()), on_press = open_filters)
    }),
)
```

- **`ToolbarTabs`** takes idea-ui `Tabs`' three props. It draws as many
  tabs as fit and puts the rest under "N more"; nothing scrolls sideways.
- **`ToolbarSearch`** is a magnifier that opens its field, with a dot while
  a term is set. `inline = true` is the field itself, for the `start` slot.
  It writes your `value` signal. Ctrl-F (⌘F on a Mac) goes to it while it is
  mounted, its term selected, in place of the browser's find; pass
  `find_shortcut = false` on all but one where two are mounted at once. Pass `open = Some(signal)` to
  open the glyph's field from your own code.
- **`ToolbarButton`** shows its label and count from 640 ("Filter · 2") and
  its glyph with a dot on a phone. `compact = true` is the glyph at every
  width with the count as a number on its corner. `bind_to` hands you the
  handle to anchor what it opens.

## A record with tabs

A record with several screens (a project, a worker) is not a special
layout. Each tab is a screen: it picks its own page variant and mounts
its own `Page`, header and toolbar. There is no shell holding one header
over the tabs, and a tab cannot publish content into a header above it.

The tabs read as one record because they build their chrome from the
same component. Write that component once:

```rust
/// One tab of a project, as a whole screen.
#[component]
fn ProjectTabScreen(tab: Signal<ProjectTab>, search: Signal<String>, #[prop(static)] open: ProjectTab) -> Element {
    ui! {
        Page(
            variant = open.variant(),                 // Content, Table or Blank, per tab
            header = ui! { PageHeader(title = rx!(project.get().name), actions = open.actions()) },
            toolbar = Some(ui! {
                Toolbar(
                    start = Some(ui! { ToolbarTabs(tabs = tabs, active = open.id(), on_change = pick) }),
                    end = Some(ui! { ToolbarSearch(value = search) }),
                )
            }),
            body = open.body(),
        )
    }
}
```

and switch on the open tab above it (or let a navigator do it, one route
per tab):

```rust
let tab = signal(ProjectTab::Overview);
let search = signal(String::new());   // held ABOVE the tabs
ui! {
    match tab.get() {
        open => { ProjectTabScreen(tab = tab, search = search, open = *open) }
    }
}
```

Two things follow from each tab owning its header:

- A tab can differ where it needs to: its own verbs in `actions`, its
  own status, a toolbar with different controls.
- Switching tabs rebuilds the header and toolbar. Anything that must
  survive the switch (the open tab, a search term, a filter) is a signal
  held above the tabs and passed in, as `search` is here. State created
  inside the header resets.

## Overlays

Each of these is anchored or centred with a pointer and a bottom sheet on
a phone. Same content and handlers; only the surface changes.

| With a pointer | On a phone | Component |
|---|---|---|
| anchored menu | action sheet | `ActionMenu`, `ActionMenuSurface` |
| popover | titled bottom sheet | `AdaptivePopover` |
| top-anchored dialog card | bottom sheet, or the whole screen | `Dialog` |

Mount each one once, ungated, and drive its `open` signal. Do not wrap
them in `if open.get() { … }`: the sheet form has to stay mounted to play
its exit. A `Page`'s children block is the place for them.

```rust
// A row's verbs behind a ⋮. Self-contained: it owns its open state.
ActionMenu(actions = vec![
    Action::new("Rename", rename).icon(PENCIL),
    Action::new("Delete", delete).icon(TRASH),
])

// A filter panel opened by a ToolbarButton.
AdaptivePopover(
    open = filters_open,
    target = Some(AnchorTarget::from(filter_button)),
    title = Some("Filter".to_string()),          // the sheet's heading
    content = move || ui! {
        Stack(gap = StackGap::Xs) {
            SheetCheckRow(label = "Day".to_string(), checked = rx!(day.get()), on_press = toggle_day.clone())
            SheetCheckRow(label = "Night".to_string(), checked = rx!(night.get()), on_press = toggle_night.clone())
        }
    },
)

// A form.
Dialog(
    open = editing,
    title = "Edit worker".to_string(),
    on_close = close.clone(),
    body = move || ui! { FieldGrid(columns = 2_usize) { /* fields */ } },
    footer = move || ui! {
        DialogFooter {
            Button(label = "Cancel", variant = variant::Ghost, block = dialog_block(), on_click = close.clone())
            Button(label = "Save", block = dialog_block(), on_click = save.clone())
        }
    },
)
```

- `content`, `body` and `footer` are builders (`move || ui! { … }`): they
  run on each open.
- Each button in a `DialogFooter` passes `block = dialog_block()`, which
  makes it fill in the sheet and label-wide in the card.
- List the footer's verbs way out first, verb last. On a phone one or two
  children share a row in equal widths (Cancel on the left); three or more
  stack at full width. From `Sm` it is a right-aligned row.
- The count is of the footer's children, so a conditional verb
  (`if can_delete { … }`) counts even while hidden and stacks the footer.
  A label too long for half a phone wraps inside its half.
- A long or multi-step form passes `phone = DialogPhone::FullScreen`: on a
  phone it takes the whole screen, with the title and ✕ (and back arrow)
  at the top, the body scrolling, and the footer on the bottom edge,
  sitting on the keyboard while it is up. From `Sm` it is the card as
  before. Never pick the form from the width yourself.
- Panes in a dialog (a settings dialog's categories beside the open one)
  take `height = DialogHeight::Fill`: the card is as tall as the window
  allows, up to `max_height`, and the whole screen on a phone. The body is
  not scrolled by the dialog; a `SplitView` in it fills the height, and
  each pane brings its own `scroll_view`. Never size the body from
  `viewport_size()` yourself.
- A form of several steps is a `Flow` in a bare dialog
  (`frame = DialogFrame::Bare`; see "A flow in a dialog"). A bare dialog
  draws only its surface and does not scroll its body.
- `ActionMenuSurface` is the menu without its trigger, for a right-click
  or a long press.
- `ActionMenu`'s ⋮ opens as the pointer goes down with a mouse, trackpad
  or pen (press, drag to an entry, release), and on release with a finger.
  `activation = Some(PressActivation::…)` picks one everywhere.
- A verb that opens a menu of verbs is `Action::menu("Add",
  vec![Action::new("Unit", add_unit), Action::new("Type", add_type)])`.
  Anywhere a verb is a button (a `PageHeader`'s actions or primary, an
  `ActionBar`) it opens its verbs under the button, as an action sheet on
  a phone. Folded into a ⋮, its verbs stand in its place. Do not anchor
  your own `Menu` to a header button: the header never hands out its
  buttons.
- Group a menu's verbs with `Action::separator()` (a rule) and
  `Action::section("Session", vec![…])` (a heading over its verbs). Where
  verbs are buttons, a separator is skipped and a section's verbs stand in
  its place.
- A verb that can't run now keeps its place: `.disabled(rx!(…))` dims its
  row (or button) and refuses the press, and `.busy(…)` spins at its end.
  Don't hide it, so the menu doesn't jump around.
- `Sheet` with `SheetActionRow` (does something and closes),
  `SheetCheckRow` (toggles and stays), `SheetPickRow` (one of a set: a
  check at the end of the chosen row) and `SheetPushRow` (pushes a pane)
  is for building your own.
- `DrillSheet` is a sheet with levels: a filter sheet, a menu with
  submenus. A push row calls `cx.push(i)`; pane `i` slides in over the
  root, and its back chevron (or the system Back) slides it out. The
  sheet itself slides up from the bottom edge and back down. With reduced
  motion the levels swap at once and the sheet fades in place.
  - The sheet keeps one height at every level, 74% of the window
    (`height_fraction`), and a long level scrolls inside it. A sheet
    whose levels are all short can hug them with
    `height = DrillHeight::Content`.
  - Each level has a header row. `title` and `action` are the root's,
    `pane_title` and `pane_action` a pane's. Don't draw a `SheetHeading`
    or a back button of your own.
  - `footer` is pinned under every level: a full-width "Apply".
  - The back chevron is labelled with `title`; `back_label` rewords it,
    and `LayoutLabels::back_to` is what a screen reader hears.

```rust
DrillSheet(
    open = rx!(open.get()),
    on_dismiss = close.clone(),
    level = level,
    title = "Filters".to_string(),
    action = move || ui! { Button(label = "Clear all", variant = variant::Ghost, size = size::Sm, on_click = clear_all.clone()) },
    root = Rc::new(move |cx| filter_rows(cx)),
    pane_title = Rc::new(move |i| FILTERS[i].to_string()),
    pane = Rc::new(move |i, cx| filter_choices(i, cx)),
    footer = move || ui! { Button(label = "Apply", block = true, on_click = apply.clone()) },
)
```

- A slot (`Sheet`'s `content`, `ListStates`' rows) takes a closure or
  a builder you already hold as `Rc<dyn Fn() -> Element>`.

## Safe areas

Content runs under the bottom safe area (the home indicator on an iPhone)
and comes to rest clear of it.

- `Page` takes the top and side safe areas. Take none yourself.
- `AppFrame`'s sidebar takes its own. Its colour runs under the status bar
  and the home indicator, in the drawer and pinned, and only its content is
  inset. Add no spacer to `sidebar`.
- A `Content` page pads the end of its own scroller. Nothing to do.
- In a `Table` or `Blank` page, your scroller reaches the screen's bottom
  edge. Put `BottomInset()` last inside it.
- A pinned `ActionBar` and a `SplitView`'s side pane pad themselves.

## Changing the gutter

The page gutter is three theme tokens from the kit's own `LayoutTheme`:
16 on a phone, 24 from 640, 32 from 1024. The header, toolbar, page body
and a pinned action bar all read them. To change them for the whole app,
install a changed theme after the idea theme:

```rust
use idea_ui_layout::LayoutTheme;
use idealyst::Tokens;

LayoutTheme::install(LayoutTheme::standard().with(|t| {
    t.gutter.tablet = 16.0.into();
    t.gutter.desktop = 24.0.into();
}));
```

A page header's phone row pads by `t.header.phone_inset` (the phone
gutter by default) and spaces its seats and verbs by `t.header.phone_gap`
(8). A header that begins with a ghost ☰ and ends with ghost glyphs can
set the inset to the gutter less the glyph's inset inside its button, so
the glyphs line up with the body's text. From 640 the row takes the
gutter and the theme's `sm` gap. When nothing follows the title on a
phone, the title's seat takes the rest of the row, so a `title_content`
(a date picker, a search) runs to the row's end.

## The one width question a screen may ask

`opens_on_phone()` reads the width once, untracked, for a value a screen
picks as it opens and the reader changes from there (a canvas's starting
zoom). It never chooses what to draw. If a screen needs to branch on the
width to draw something, that is a gap in a layout: extend the layout.

## Before you call a screen done

1. Does it mount exactly one `Page`?
2. Is the body's top level a handful of named `Section`s, not a flat column
   of controls?
3. Is every gap a spacing step you can name (`xs` within one thing, `sm`
   between siblings, `md` between fields, `lg` between sections)?
4. Is there one scroller, and is it the one the page variant says?
5. Does a `Table` or `Blank` body's scroller end with `BottomInset()`?
6. Are the dialogs and sheets mounted ungated in the page's children?
7. Did you look at it at 390, 820 and 1440 wide? Clipping produces no
   error and no failed test.
