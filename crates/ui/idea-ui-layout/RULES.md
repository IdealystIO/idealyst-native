# idea-ui-layout: the rules

These are the rules the kit is built to. Each has a name; the crate's
docs cite them as "rule `name`", and a review can too. Where a rule
names a component, that component is what enforces it.

The first rule governs the rest:

### layout
**A screen never reads the breakpoint. It picks a layout, hands it
content, and the layout decides what each width draws.**

- `current_breakpoint()` is read inside this kit. A screen calls it
  nowhere.
- A screen that needs something no layout gives is a reason to extend
  the layout, never to branch on the width inside the screen.
- A screen-local `breakpoint` overlay in a stylesheet is allowed for
  what is particular to that screen. Gutters, the gap between fields, a
  row that stacks, a column count and a button's width are not
  particular: they belong to the blocks below.
- `opens_on_phone()` is the one width question a screen may ask, for a
  value it picks ONCE as it opens (a canvas's starting zoom). It never
  chooses what to draw.

## The ladder

### ladder
**Two layouts of the content, three seats for the sidebar.**

| | Phone (`Xs`, under 640) | Tablet (`Sm`, `Md`, 640 to 1023) | Desktop (`Lg` up, 1024 and wider) |
|---|---|---|---|
| Content | phone layout | desktop layout | desktop layout |
| App sidebar | drawer | drawer | pinned |
| A pane beside the content | never | from the layout's own width | yes |
| Menus and popovers | bottom sheet | anchored | anchored |
| Form dialogs | bottom sheet | card | card |

- A screen changes at two widths, 640 and 1024. A tablet is the desktop
  layout with the sidebar off screen, so a screen has two layouts, never
  three.
- `Md` (768) is the width at which a second pane fits. It belongs to
  `SplitView` and `Flow`. Nothing else steps there.
- The sidebar's three seats are `AppFrame`'s.

### app-frame
**The app is a sidebar and a screen, and one switch says how the screen
sits against it.**

| `FrameSurface` | Desktop | Tablet, phone |
|---|---|---|
| `Flat` | sidebar and screen on one surface, a rule between them | the screen edge to edge; the sidebar a drawer |
| `Raised` | the screen on a card, the sidebar on the ground behind it | the same as `Flat`: no card |

- The rule runs the whole height of the sidebar, under the status bar and
  home indicator. While the sidebar is a drawer, both looks draw it.
- The card is drawn only while the sidebar is pinned. With the sidebar
  away there is nothing for the screen to be raised above.
- The look is the frame's, normally chosen once for the app. It can
  be live: a change restyles the frame and remounts nothing. No screen
  knows which it is in: a `Page` paints its own surface either way.
- A screen's header works the sidebar with `SidebarToggle`.

### sidebar
**The sidebar has two states, open and collapsed, and one list of
destinations for every width.**

| | Open | Collapsed |
|---|---|---|
| Desktop | pinned at full width | per `SidebarCollapse`: `Off` (it does not collapse), `Hidden` (gone), `Icons` (a rail of icons) |
| Tablet, phone | the drawer is over the screen, or beside the slid-aside screen with `DrawerMotion::Push` | the drawer is away |

- `drawer_motion` on the frame picks how the drawer meets the screen:
  `Overlay` (the default) covers it, `Push` slides it aside by the
  drawer's width, under the same scrim.
- The icon rail is a desktop form only. Below 1024 the sidebar is a
  drawer, and an open drawer is always the full sidebar with its
  labels.
- A destination is a `SidebarItem`: glyph and label when open, the
  glyph alone with the label as its tooltip in the rail. It is one row
  in both: collapsing narrows it, so the glyph holds its size and place
  and the label fades as the sidebar closes over it. Nothing is swapped
  or rebuilt.
- The sidebar's width and the screen's offset ease together. The
  sidebar clips what does not fit; its own content does not animate a
  width of its own.
- The sidebar's content is inset `sm` (8) from the sidebar's edges
  (`SIDEBAR_INSET`): that inset is what stands an item's glyph in the
  middle of the rail.
- A destination that has something waiting says so with the item's
  `count`: the number at the row's end, a dot on the glyph in the rail,
  in the count's tone. Nothing is drawn at zero. An app does not lay a
  badge of its own over an item.
- `SidebarToggle` is ☰ where the sidebar is a drawer and a collapse
  control where it is pinned. It is not drawn on a desktop whose
  sidebar does not collapse. Each form is named for what a press does:
  "Menu", "Collapse sidebar", "Expand sidebar", the desktop two with a
  tooltip.
- The app makes one `SidebarState` and hands it to the frame, the
  items and the toggles.
- A sidebar the reader sizes takes
  `resize = Some(SplitResize::new(width))` on the frame: the pinned
  sidebar's edge is the handle a resizable split has (`split`), held
  between `min` (200) and `max` (480, `SIDEBAR_RESIZE_MAX`) and leaving
  the screen `keep_other` (320). The app owns `width`, seeds it from what
  it saved and saves it in `on_end`. A drawer is not resized: it takes
  `sidebar_width`. A collapsed sidebar has no handle and leaves the width
  signal alone.
- `sidebar_width` may be a signal, for a width the app sets itself.

### gutter
**The page gutter is three theme tokens, one per form factor, and only
the kit applies it.**

`layout-gutter-phone` (16), `layout-gutter-tablet` (24, from 640) and
`layout-gutter-desktop` (32, from 1024), from the kit's own
`LayoutTheme`. The header, the toolbar row, the body and a pinned
action bar all read them, so a body's first text stands under the
title, and an app re-gutters every screen by installing a changed
`LayoutTheme` beside its idea theme. A screen adds no side padding of
its own. A body that must run edge to edge
passes `bleed = true` and lines its own first text up with the title.
The header's phone row has two tokens of its own,
`layout-header-phone-inset` (the phone gutter by default) and
`layout-header-phone-gap` (8): an app whose phone header starts and ends
with ghost glyph buttons sets the inset to the gutter less the glyph's
inset inside its button, so the glyphs stand on the body's edge.

### one-scroller
**A screen has one scroller, and its page variant says which.**

On a `Content` page the page scrolls and nothing inside it scrolls
vertically. On a `Table` page the table scrolls and the page does not.
On a `Blank` page the body brings its own. A pane beside scrolling
content pins under the header and scrolls itself only when it is taller
than the room left; it does not start a second page scroller.

### safe-areas
**Content runs under the bottom safe area, and comes to rest clear of
it.**

A scroller reaches the screen's bottom edge, so rows pass under the home
indicator as they move. What it scrolls ends with padding the height of
the inset, so the last row is never left under it. Nothing that is
pressed or read at rest sits in a safe area.

- `Page` takes the top and side safe areas, at every variant.
- A `Content` page pads the end of its own scroller.
- A `Table` or `Blank` body is bounded to the screen's bottom edge, and
  the scroller it brings ends with a `BottomInset`.
- A `SplitView`'s side region in a bounded body pads the end of its own
  scroller.
- A pinned `ActionBar` paints to the bottom edge and keeps its verbs
  above the inset.
- Sheets and dialogs are outside the page and carry their own.

### spacing-ladder
**A gap comes from the relationship between the things it separates. It
is never picked by eye.**

| Rung | Separates | Examples |
|---|---|---|
| `xs` | parts of ONE thing | a label and its value; a heading and its subtitle |
| `sm` | siblings in a group | buttons in a row; rows of a list; `LabelValue` rows |
| `md` | distinct things in one section | fields of a form; a section's heading and its body |
| `lg` | sections of a page | the children of a page's body |
| `xl` | page-level regions | only where a page has separate halves |

For every gap you type, name the rung. A raw pixel gap is a bug.

### groups
**A screen is groups of controls, and a group is a `Section`.**

A group is the set of fields that answer one question: roughly two to
six controls, with a name. A group that cannot be named is not one;
merge it or split it differently. The body of a `Content` page is a
`Stack(gap = StackGap::Lg)` of `Section`s. Cards do not nest, and a
table is already a frame.

A section's own verb ("Add", "Edit") is its heading's `action`, at the
heading's right end, level with the title.

### help-hint
**What a screen's structure cannot say goes in a `?` beside the name.**

A screen explains itself by its groups, titles and labels. For an idea
those cannot carry, a section or a fact takes a `hint`: a muted `?`
beside the title or label whose tooltip is the explanation, a sentence
or two. It is not for what a better title would say, and never the only
place a rule the user must follow is stated.

Built by `HelpHint`; `Section`, `SectionHeading` and `LabelValue` draw
it from their `hint`.

### theme-owns-look
**Sizes, shapes and colours are the theme's.**

A screen passes no size to make a control fit and sets no colour or
radius. Every measure in this kit that is not a style token is a named
constant with the reason beside it.

## Choosing a layout

Ask in order and stop at the first yes.

1. Is the screen a canvas being edited, with settings for what is
   selected? **Workbench**: a `Blank` page holding a
   `SplitView(mode = Inspector)`.
2. Is it a sequence of steps a person finishes? **`Flow`**.
3. Is it a set of destinations with one open (settings sections)?
   **`SplitView(mode = Nav)`**.
4. Is its main content one table of records? **A `Table` page**.
5. Does it lay itself out edge to edge by its own rules (a custom grid,
   a map, a board)? **A `Blank` page**.
6. Otherwise it is **a `Content` page**. A record's detail screen is
   one; if it carries a companion panel, the page holds a
   `SplitView(mode = Detail)`.

A record with tabs (a project, a worker) is not a layout of its own:
each tab is a screen, picks its layout from the same list, and mounts
its own `Page` (rule `header-per-screen`).

## Pages

A `Page` is the frame every screen stands in. Its variant decides three
things and nothing else.

| Variant | Scrolls | Body height | Gutter |
|---|---|---|---|
| `Content` | the page | its content's | all round |
| `Table` | the table inside | what the header leaves | sides only |
| `Blank` | whatever the body brings | what the header leaves | none |

### page-content
**A Content page scrolls as one column under a header that holds
still.**

Sections stack `lg` apart in the page gutter. On a phone it is the same
column; its blocks (`FieldGrid`, `LabelValue`, `StatGrid`) do their own
stacking. A table inside it is a section: it grows to its rows and has
no scroller of its own.

Once the body has scrolled, a rule fades in along the header block's
foot, the one a table's head row draws (`color.border`, 1 px, 250 ms),
so the header and the content passing under it do not run together. At
the top it fades out; a body that fits never shows it. The page draws it
from its own scroller; a screen wires nothing.

### page-table
**A Table page is a table that is the page: its toolbar is pinned and
only its rows scroll.**

The page mounts no scroller. The body is bounded to what the header and
toolbar leave, and the table in it owns the one scroller, so the search,
the filters and the column labels hold still. The body stands in the
side gutter with no inset above it (the toolbar row's padding is that
space) or below it (the table's own foot ends the page).

### page-blank
**A Blank page bounds its body to the window and decides nothing
else.**

No gutter and no scroller. For a body that owns its whole area: a
workbench, a `Flow`, a custom grid. A Blank body that cannot work at a
phone's width says so with a `StateMessage` rather than drawing a broken
canvas.

### header-holds-still
**The header is pinned, travels with its screen, and is charged to
every screenful.**

Each screen mounts its own header inside its own `Page`, so a
navigator's push carries the header with the screen. Only the body
scrolls under it. Anything pinned at the top must earn its height.

### header-per-screen
**A header belongs to the screen that shows it. The kit gives screens
the parts to build one; it holds none above them.**

`Page`, `PageHeader`, `Toolbar` and `ToolbarTabs` are components a
screen composes. There is no shell that owns a header for the screens
inside it, and no way for a screen to publish content into a header
further up.

- A tabbed record's tabs are screens. Each mounts its own `Page` with
  its own header and tab strip. They read as one record because they
  build that chrome from the same component (an app writes one
  `ProjectHeader`), and a tab is free to differ where it needs to: its
  own verbs, its own status.
- Switching tabs rebuilds the header. State that must outlive the
  switch (the open tab, a search term, a filter) is held above the
  tabs, not inside the header.
- What IS app-wide lives in `AppFrame`: the sidebar.

### header-nav
**The way back is the app's to choose; the kit's own is a back arrow on
iOS, on Android and in any phone-width window, and a trail from 640 up
on the web and the desktop.**

The header's `nav` slot takes any element. `HeaderWayBack` is the
kit's: a screen hands it both the ancestors and a pop, and it draws the
one that fits.

- Web, desktop, from 640 up: the ancestors as a trail before the title,
  each a link, and no arrow. A browser already has Back, and a trail
  names and links every level where an arrow is one anonymous step.
- iOS and Android at every width, and every platform below 640: a back
  arrow and the title, no trail. A trail costs the title its room, its
  links are below touch size, and folded into "…" it takes two presses
  to go back where the arrow takes one.
- With no pop to give the arrow, the trail is drawn instead.
- `HeaderTrail` folds its ancestors into one "…" on a phone, so the row
  stays one line. An app that wants a different answer to a trail that
  does not fit (first and last crumb, a wrapped trail, none at all)
  passes its own element to the slot.

Built by `HeaderWayBack`, or `HeaderTrail` / `HeaderBackButton` for one
form on every platform, in `PageHeader(nav = …)`.

### header-slots
**A header is slots, in a fixed order; a screen fills them and never
arranges them.**

| Slot | Holds | On a phone |
|---|---|---|
| `leading` | the app's way around: a `SidebarToggle` | drawn |
| `nav` | the way back (`header-nav`) | drawn; what it draws is its own |
| `title` / `title_content` | the page's name, or the app's own element for it | drawn; it truncates first, and takes the rest of the row when no verbs follow it |
| `menu` | what applies to the whole record | folded into the one ⋮ |
| `status` | the record's status | not drawn |
| `trailing` | something that is not a verb | not drawn |
| `actions` | the verbs | the primary's glyph; the rest folded |

### header-actions
**Primary actions go in the header: at most three, at most one
filled.**

The verb that adds to or acts on the page stands at the far end of the
title row. A fourth button means the screen has not decided what its
primary act is.

- Tablet, desktop: labelled buttons, the primary last.
- Phone: the primary as its glyph alone, filled by default. An app that
  wants it bare (a ghost glyph in the primary's tone, the same tap area)
  says so once, `install_layout_defaults(LayoutDefaults { phone_primary:
  PhonePrimary::Bare })`, not per screen; `PageHeader(phone_primary = …)`
  is for the one header that differs. A primary with no icon keeps its
  labelled button. Every other verb folds into
  ONE ⋮. The primary never folds. A verb the phone screen needs at a
  thumb's reach (Search) may stay as its glyph before the primary
  (`Action::keep_on_phone`, with an icon). The row holds two verb
  glyphs at most, the primary's counted, so the title keeps room: one
  kept verb beside a primary, two without one. Order: kept glyphs,
  primary, ⋮.
- A control the screen uses all the time, such as a panel's toggle, is
  a glyph at every width (`Action::glyph`, with an icon), before the
  labelled verbs from 640 up and first in a phone's kept glyphs. A
  toggle shows it is on (`Action::selected`): the glyph's selected fill,
  or a check on its row once it folds into a menu.
- The buttons keep their size; a title too long for the row truncates.
- A verb collapses to its glyph or moves into the menu whole. Its label
  is never shortened: a short label is a second piece of copy and reads
  as a different verb.

Built by `PageHeader(actions = …)`.

### record-menu
**What applies to the whole record is a ⋮ menu right after the title.**

Archive, Delete, "Save as template": never a button on one of the
record's tabs. The record's status follows the menu.

- Tablet, desktop: title, ⋮, status.
- Phone: the ⋮ moves to the row's far end and holds the folded verbs
  followed by the record's menu. Status is not drawn.

Built by `PageHeader(menu = …, status = …)`.

### toolbar-row
**One row under the header: navigation at the left, the controls that
scope the body at the right.**

Tabs at the left; search, filters, a date control, a view switch at the
right. The row is pinned with the header at every variant and holds
only what scopes the body. A verb that writes belongs in the header.

- One line while both ends fit.
- When the controls would leave the left end less than one tab and
  "N more" (200), they wrap to a line of their own under it, still at
  the right. The row decides that from the widths itself, so the same
  toolbar holds on a phone, in a narrow pane and in a wide window, and
  nothing is rebuilt when it happens.
- A third slot, `below`, is a line of its own for what fits no row at
  any width.

Built by `Toolbar(start = …, end = …, below = …)`, passed to
`Page(toolbar = …)`.

### screen-tabs
**Tabs are the standard for a record's screens, and they never scroll
sideways.**

As many pills as fit are drawn; the rest are under "N more" at the
row's end. When only one pill fits and the open tab is in the menu, the
button shows the open tab's name. On a phone the menu is an action
sheet.

Tabs switch views of ONE screen: Back leaves the screen, and the header
does not change between them.

Built by `ToolbarTabs`, in the toolbar's `start` slot.

### search-button
**Search is a glyph that opens its field; where nothing else stands at
the left, it is the field.**

- A magnifier at the toolbar's right end opens the field under it. A
  dot on the glyph says a term is in use while the field is closed.
  Enter and Escape close the field and keep the term.
- Ctrl-F (⌘F on a Mac) goes to the search while it is mounted: the
  glyph's field opens, the inline field takes focus, and the term in it
  is selected, so typing replaces it. It replaces the browser's find,
  which cannot see the rows a paged or virtualized list has not drawn.
  Where two searches are mounted at once, all but one pass
  `find_shortcut = false`.
- An app opens the glyph's field itself by passing it an `open` signal.
- A screen with no tabs puts the field itself at the left
  (`inline = true`). On a phone it takes the row.
- The field has a ✕ that clears the term while there is one.

Built by `ToolbarSearch`.

### filter-panel
**A control that opens a panel is one button with a count.**

From 640 up: glyph, label, and the count of what is on ("Filter · 2").
On a phone: the glyph alone, with a dot while anything is on. There is
no row of chips; the panel is where the filters are read and changed.

A control that stands beside the search glyph as its pair may be
`compact`: the glyph at every width, with the count as a number on its
corner and nothing at zero.

Built by `ToolbarButton`, opening an `AdaptivePopover` or a
`DrillSheet`.

## Layouts inside a page

### layout-split
**Two regions sit side by side from one width per mode, and each mode
has one narrow form.**

| Mode | For | Beside from | Below that |
|---|---|---|---|
| `Nav` | a list of destinations and the one that is open | `Md` | the list is the screen; opening a destination replaces it |
| `Detail` | a record and its companion panel | `Md` | the panel stacks under the record |
| `Inspector` | a canvas and the settings of what is selected | `Lg` | tablet: the pane overlays from the right while something is selected, with ✕. Phone: the pane docks under the canvas, or with `phone = InspectorPhone::Swap` takes the whole split while something is selected, with ✕ |

- Crossing a threshold restyles the two regions. It never remounts
  either, so a half-typed field survives a rotation.
- Nav's list is 240 wide; the second region of Detail and Inspector is
  320 unless the screen passes a width.
- Each Nav region stands off the rule between them. A screen whose list
  and destination bring their own padding and rules passes `bare = true`,
  and both meet the rule.
- A side region the reader sizes takes `resize = Some(SplitResize::new(width))`:
  while the regions sit beside each other the rule is a handle (an 8 px
  strip, the column-resize cursor, `Role::Separator`). Dragging it, its
  arrow keys once focused, or a double press (back to the starting width)
  set the app's width signal, held between `min` and `max` and leaving the
  other region `keep_other`. `on_end` reports once a drag or key step ends,
  so the app keeps the width there rather than on every move. Below the
  beside width there is no handle.
- An Inspector whose canvas lies on the ground (an editor's well) draws
  its pane as a `card`: filled, rounded and lifted, with a gap where the
  plain pane has its rule. The well is the screen's; the tablet overlay
  and the phone dock are unchanged.
- An Inspector whose canvas and pane each need the whole phone (a
  document, and every field it prints) passes
  `phone = InspectorPhone::Swap`: on a phone the canvas is the split
  until `open`, then the pane is, with ✕ when there is an `on_close`.
  The tablet and beside forms are unchanged. The screen's own control
  sets `open`; it never asks the width.
- No screen states a threshold of its own. `SplitMode::beside()` answers
  it for a decision a screen makes alongside its split, never for what
  to draw.

### layout-flow
**A Flow is one step at a time with its actions pinned at the bottom,
whether it is a screen or a dialog.**

- The step's content scrolls; the `ActionBar` (Back, Next or the final
  verb, `pinned = true`) does not, and folds under the keyboard rather
  than riding on it, in either host.
- From `Md` the step list is a column of its own beside the step, done
  steps leading back. It never moves with the step: it scrolls itself
  only when it is taller than the window. Below `Md` the list collapses
  to "Step 2 of 5 · Shifts" over a progress bar, which opens the list as
  a sheet.
- A row says its step's state: done (a check, its answer under the
  title), the one on show, or ahead (muted). An optional step carries
  the "Optional" tag.
- Steps ahead never respond to a press: a flow that saves on each Next
  would skip the write the step owes.
- A companion panel is a `Detail` split inside the step, and the step
  list then keeps its narrow form at every width.
- **In a dialog** (`host = FlowHost::Dialog { title, on_close }`, inside
  `Dialog(frame = DialogFrame::Bare)`): the dialog's head row names the
  walk, the step line names the step at every width (a card has no room
  for the list), and the step's verbs are the flow's own `ActionBar`. The
  title and verbs change with the step, so the dialog draws neither. No
  `header` and no companion.
- A flow with no steps draws no step line or list: a one-screen receipt
  or hold sits in the same frame as the walk it ends.

Not a Flow's: a step that is flagged as refused. A refusal shows as the
step's `notice`, on the step it opened.

## Blocks

Blocks go inside any layout. Each replaces a stylesheet overlay a
screen would otherwise write by hand.

### field-grid
**Fields sit in one, two or three columns on a wide screen and in one
on a phone.**

`FieldGrid(columns = 2_usize) { … }`, `md` apart both ways. A field
that must span the row is wrapped in `FieldGridRow`. Reading order is
source order at every width. The columns are always equal: a field
with fixed-width adornments (AM/PM chips, a unit suffix) fits the
column it is given and never widens it.

### label-value
**A read-only fact is its label and its value: beside each other when
wide, the label above the value on a phone.**

`LabelValue(label = …, value = …)`. The label is muted, in a fixed
column when beside. A list of them is a `Stack` with the `sm` gap. An
absent value reads `—`: not stated is not zero. A label that needs
explaining takes a `hint` (rule `help-hint`).

### stat-grid
**Figures sit four across when wide and two across on a phone.**

Fewer than a row's worth fill the row evenly. A fifth wraps to a second
row; more than eight is a table.

### action-bar
**A screen's closing actions sit right-aligned when wide; on a phone
they are full width and stacked, the primary first — or, for a walk,
one row.**

At most one primary and two others; a fourth goes in the header's ⋮.
`pinned = true` at the foot of a `Flow`, in a screen or a dialog, or a
decision screen; it stays
at the screen's foot while the keyboard is up, under it, and never rides
on the keyboard where it would read as the next field.
`phone = PhoneActions::Row` keeps a phone's verbs on one line, the
primary last with twice the width of each other: a walk's Back / Skip /
Next reads as a line, where a stack of three would take a fifth of the
screen.

## What a list shows when it has no rows

`ListStates` draws all four. A screen supplies the words and never
draws a state: not a spinner of its own while the list loads, not a
"nothing here" line, not an error message with a retry button. Every
word is the screen's (`blank`, `no_match`, `failed_title`,
`retry_label`), and a signal or `rx!` keeps it live, so a line can
name the team or quote the search. The toolbar stays in every one: a screen never hides its
search or filters because the list has nothing in it.

### blank-state
**Blank: no records exist.**

A glyph over a message, centred where the rows would be. If the
screen's own verb creates the first record, that verb stands under the
message as a filled button.

### empty-state
**Empty: the filters removed every record.**

The same shape with the search-✕ glyph. The toolbar above is the way
back; the one action it may carry (`no_match_action`) is the same way
back held where the reader is looking: "Clear search", "Clear filters".
Never an action that creates a record: that is the blank state's.

### loading-state
**Loading: a table keeps its header row and shows one spinner under it.**

`ListStates(loading_mode = ListLoading::Spinner)`: the header row
stays, with no body rows, and one large spinner sits just under it,
near the top however tall the page. `rows` is built during the load, so
it draws with no data. A list with no header row (cards, a feed) may
pass placeholder rows through `loading` instead, in the same row height
and phone form as the rows that will replace them; with neither, a
spinner is centred in the list's seat.

### failed-state
**Failed: the screen's title for the failure, the reason, and Retry.**

The title says what failed in the screen's words ("Couldn't load the
Ops team."); an empty reason leaves the title alone. Retry is outlined,
and `retry_label` words it ("Try again").

## Overlays

### overlays
**An overlay changes kind with the form factor. Its content and
handlers do not.**

| With a pointer | On a phone | Built by |
|---|---|---|
| anchored menu | action sheet | `ActionMenu`, `ActionMenuSurface` |
| anchored popover | bottom sheet with a title | `AdaptivePopover` |
| menu with submenus | sheet whose rows push panes | `DrillSheet` |
| top-anchored dialog card | bottom sheet | `Dialog` |

idea-ui's `Select`, `Autocomplete`, date pickers and `Popover` make the
same move on their own. `ToolbarSearch` does not: its field stays under
the glyph, where the list it narrows stays in view.

A panel anchored to a small trigger is not reachable with a thumb, and
it lands wherever the trigger happens to be. A sheet always arrives in
the same place, with room for full labels. A tablet keeps the anchored
form: it has the room, and its triggers are not under a thumb at the
bottom edge.

- A screen mounts the component once, ungated, and drives its `open`.
  The sheet form has to stay mounted to play its exit.
- A sheet has four kinds of row and only four: one that does
  something and closes (`SheetActionRow`), one that toggles something
  and stays (`SheetCheckRow`), one that picks one of a set
  (`SheetPickRow`), one that pushes a pane (`SheetPushRow`).
- One-of-a-set is a pick row, never a check row: a box on every row
  reads as if two could be ticked. The chosen row has a check at its
  end, and every row keeps the check's room so a pick moves nothing.
- Sheet rows are at least 48 tall and run edge to edge.

### menus
**A menu row that leads somewhere opens beside the menu with a pointer
and pushes on a phone.**

With a pointer a submenu flies out beside its list, which stays on
screen. On a phone the pane slides in over the rows, inside the sheet,
and back slides it out. A row of chips across a sheet is not the
phone form; a list of push rows with a summary is.

- The sheet keeps one height at every level, so its top edge and its foot
  stay where the thumb left them. A long level scrolls between them.
- Every level has a header row: a title, and at its end what acts on that
  level alone ("Clear"). A pane's starts with a back chevron that names
  the level it returns to.
- What applies to every level ("Apply") is in the foot, which does not
  move with them.

### dialogs
**A form dialog pins its title and its verbs; only the fields between
them scroll.**

- From `Sm` the card is anchored at the top, not centred: a form that
  grows as it is filled would otherwise re-centre and move the field
  being typed in.
- On a phone it is a bottom sheet. Cancel and the verb share one row in
  equal widths, the way out on the left, as an iOS alert has them. Three
  or more verbs stack at full width, the verb the dialog is for nearest
  the thumb.
- The ✕, the backdrop and Escape are the same close.
- A dialog of steps is `Dialog(frame = DialogFrame::Bare)` around a
  `Flow` hosted in it (rule `layout-flow`): the dialog draws only its
  surface and does not scroll its body, so the flow's title, step line
  and verbs stay put and its step scrolls.

Built by `Dialog` and `DialogFooter`; each footer button passes
`block = dialog_block()`.

## Phone

### phone
**A phone screen collapses rather than shrinks and stacks rather than
wraps.**

- Collapse, do not shrink: a header verb becomes its glyph or moves
  into the menu; it never gets a shorter label.
- Stack, do not wrap: a wrapping row lays out by label length, so it
  differs per record. The blocks stack by stylesheet, which restyles
  without rebuilding and so never closes an open menu.
- Titles give ground: anything sharing a row with a title lets the
  title truncate.
- A narrow form must be reachable. If an ancestor refuses the phone,
  a phone arm below it is dead code.
- Look at the picture. Clipping produces no error and no failed
  assertion; a phone layout is not finished until someone has looked at
  it at 390 wide.

## What the kit leaves to the app

- **What the sidebar holds**: the app's destinations, passed to
  `AppFrame(sidebar = …)`.
- **What goes before the title**: a back arrow, a `SidebarToggle`, a
  breadcrumb trail. `PageHeader(leading = …)` takes it; which one is
  right depends on the platform and the app's navigation.
- **The table itself and its paging**: `idea_ui::Table`. The kit gives
  it a seat (`Table` page) and its states (`ListStates`).
- **What a filter panel holds**: the app's rows, in the
  `AdaptivePopover` or `DrillSheet` a `ToolbarButton` opens.

## What a layout must hold to

For whoever adds to the kit:

- Every public component is declared with `#[component]`, its
  props documented and a `///` example on the function.
- Width changes are stylesheet overlays wherever both widths hold the
  same elements. A `ui!` `match` on the width is for the cases that
  hold different elements (a menu and a sheet), and it lives inside the
  kit.
- A layout adds no scroller beyond what its page variant says.
- A mount test per form, asserting the form (sheet or menu, scroller or
  none, restyled or remounted), in `tests/mount.rs`.
