# Declarative migration catalog

Which idea-ui components can move to `#[component(declarative)]`, which
need something first, and which stay Rust. It covers every
`#[component]` in `idea-ui`, `idea-ui-layout`, `idea-ui-nav` and
`idea-ui-mail`, read from source on 2026-12-30 at commit 417852e75.

It feeds the migration in
[the spec](specs/3868-design-primitives.md) (§10.2, WP-U1 to WP-U4). The
reasons idea-ui components stay Rust, and the model extension each one
waits for, are kept in [declarative-gaps.md](declarative-gaps.md).

## Result

| Crate | Easy | Medium | Stays Rust | Total |
|---|---|---|---|---|
| idea-ui | 6 | 7 | 55 | 68 |
| idea-ui-layout | 13 | 17 | 31 | 61 |
| idea-ui-nav | 0 | 0 | 4 | 4 |
| idea-ui-mail | 0 | 0 | 8 | 8 |
| **All** | **19** | **24** | **98** | **141** |

- **Easy:** only props, children and styles. The sheet is static or bound
  to axes, and nothing needs state, refs, timers or builder code.
- **Medium:** a known, bounded thing is missing: a sheet form, a lowering
  fix, a value function, or a prop type that has to become data.
- **Stays Rust:** a rewrite can't remove the gap.

**The Easy components can move now, in both crates.** All 13 Easy and
Medium components of idea-ui have a `styles` prop and 8 have an optional
`test_id`. A declarative component takes both (#4238, #4239):

- `#[prop(static)] styles: StackSlotStyles`, applied on every binding of an
  own slot with `.overridden(styles.root.as_ref())`;
- `#[prop(static)] test_id: Option<&'static str>`, passed to a primitive as
  `test_id = test_id`.

One that passes `styles = …` to another component still can't move
(#4277).

## Batches

| Batch | What | Waits for |
|---|---|---|
| A | 13 Easy components of `idea-ui-layout` | done, but StateMessage, HelpHint and CrumbChevron stay Rust ([gaps](declarative-gaps.md)) |
| B | 6 Easy components of `idea-ui` | Center, Spacer, Divider, Spinner and Link are done; Stack stays Rust ([gaps](declarative-gaps.md)) |
| C | Medium: small lowering fixes and value functions | #4240, #4242, #4243, or a `declarative_fn` each |
| D | Medium in `idea-ui`: sheets that aren't data yet | WP-Y2 (#3908), a touch floor as data, or a per-slot sheet check |
| E | Medium: a prop or helper type has to change shape | a decision per component |

## The pilot (done)

All seven moved to declarative (#4246), and nothing about them changed.
DialogFooter went back to Rust with #4380: its phone form picks a row or a
column by how many children it has, and a declarative body has no child
count. The pilot's
server-rendered nodes and rules match the text saved before the rewrite,
Chromium draws the same pixels at 1280px and 390px, and every caller in
this workspace compiles unedited. The check is
`crates/ui/idea-ui-layout/tests/declarative_snapshots.rs`; copy it for the
next batch.

Ranked by size, use and how well a test can see a change.

| # | Component | Callers (sites) | Why it is here |
|---|---|---|---|
| 1 | FieldGrid | 9 | an axis and a breakpoint; `field_grid_layout.rs` already tests its layout |
| 2 | Toolbar | 7 | optional slots; `toolbar_layout.rs` already tests its layout |
| 3 | FieldGridRow | 3 | the smallest: children in one view |
| 4 | DialogFooter | 3 | children and one breakpoint |
| 5 | SheetHeading | 3 | a declarative component that draws a Rust one |
| 6 | BadgeDot | 1, private | a condition on a live bool |
| 7 | BadgeCount | private | a live number as text |

StateMessage (16 sites) and HelpHint come next. They're left out of the
pilot because their glyph colour moves into a sheet, which could change
the look for an app that restyles `Icon`.

The pilot proves the regression check, but it doesn't touch the most-used
components: Stack (671 sites), Divider, Spacer and Center, which should
follow it.

## The second batch (done)

Center, Spacer, Divider and Spinner of `idea-ui`, and FlowStepRow,
MenuHeading and LiveMenuLabel of `idea-ui-layout`, are declarative (#3887,
#3888, #4290). The check is the pilot's; `idea-ui` has its own copy in
`crates/ui/idea-ui/tests/declarative_snapshots.rs`, and the private rows are
checked beside their source. Stack, StateMessage, HelpHint and CrumbChevron
stay Rust for the reasons in [declarative-gaps.md](declarative-gaps.md),
whatever the table below says about them.

## Easy

Callers are "call sites / files" in this workspace, outside the
component's own file. "Struct call" means some caller writes
`Name(NameProps { .. })`. That stops compiling once the props are inline,
so it breaks the rule that callers compile unedited. "Type named" means another
file names the props type without calling that way. "Shape only" means the
rewrite removes every reason.

| Component | Crate | File | Batch | Callers | Reason kinds | What it is, and what to watch |
|---|---|---|---|---|---|---|
| StateMessage | idea-ui-layout | `blocks/state_message.rs` | A | 16 / 7 | `code_expression` | Text props, an optional glyph and one slot. **Look risk:** the glyph must become the `icon` primitive with its colour in the sheet, so an app that restyles `IconStyles` no longer reaches it. |
| FieldGrid | idea-ui-layout | `blocks/field_grid.rs` | A | 9 / 9 | shape only | Children in a grid; the column count picks one of three static sheets. The three sheets become a `cols` axis, picked with `if columns == ..`, with an `sm` breakpoint in its arms. |
| Toolbar | idea-ui-layout | `toolbar/mod.rs` | A | 7 / 6 | shape only | Three optional slots in static views. |
| FieldGridRow | idea-ui-layout | `blocks/field_grid.rs` | A | 3 / 4 | shape only | Only children in one static view. `GridPlacement::SPAN_ALL` is refused in a sheet; its value, `Lines(1, -1)`, is accepted. |
| DialogFooter | idea-ui-layout | `overlay/dialog_footer.rs` | A | 3 / 4 | `code_expression` | A row or a column by `children.len()` (#4380), which a declarative body can't express. |
| SheetHeading | idea-ui-layout | `overlay/rows.rs` | A | 3 / 3 | shape only | It passes one text prop to MenuLabel. |
| HelpHint | idea-ui-layout | `blocks/help_hint.rs` | A | 2 / 4 | shape only | A static glyph inside a Tooltip, with one text prop. **Look risk:** the glyph colour moves from a closure to a sheet, so the snapshot may differ. |
| BadgeDot (private) | idea-ui-layout | `toolbar/button.rs` | A | 1 / 1 | shape only | One bool prop shows or hides a static dot. A computed offset becomes the literal -2. |
| FlowStepRow (private) | idea-ui-layout | `flow.rs` | A | 0 / 0 | shape only | A done row is a pressable and the rest are a view, with size and state axes. Its body, FlowStepRowBody, is Medium. |
| BadgeCount (private) | idea-ui-layout | `toolbar/button.rs` | A | 0 / 0 | `needs_signals` | A number shown as text while it is not zero. `count > 0` becomes `count.ne(0)`; the count is unsigned. |
| MenuHeading (private) | idea-ui-layout | `overlay/action_menu.rs` | A | 0 / 0 | shape only | Only an optional text prop: `gate.get().is_some()` becomes `if let Some(source) = source`. Could draw MenuLabel itself and make LiveMenuLabel unnecessary. |
| LiveMenuLabel (private) | idea-ui-layout | `overlay/action_menu.rs` | A | 0 / 0 | `needs_signals` | One `rx!` with `unwrap_or_default`, which becomes `if let` / `else`. Its only caller already checks for `Some`. |
| CrumbChevron (private) | idea-ui-layout | `page/header.rs` | A | 0 / 0 | `code_expression` | One icon, no props. **Look risk:** the glyph colour moves from a closure to a sheet, so the snapshot may differ. |
| Stack | idea-ui | `components/stack.rs` | B | 671 / 163, struct call | shape only | Six axes on one data sheet, and `children`. Called by struct in `tests/guide_test_example.rs`. |
| Link | idea-ui | `components/link.rs` | B | 18 / 7 | done | Declarative. One accepted change: an action link with a live label is now named (`aria-label`, following the label). |
| Divider | idea-ui | `components/divider.rs` | B | 15 / 11 | shape only | One `axis` prop on one data sheet. The rewrite compiled as declarative without `styles` and `test_id`, which are accepted since. |
| Spinner | idea-ui | `components/spinner.rs` | B | 15 / 10 | `choice_not_enumerable` | `match size` over two `activity_indicator` nodes. **Behaviour risk:** a live `size` resizes in place today; a `match` rebuilds the node. |
| Spacer | idea-ui | `components/spacer.rs` | B | 14 / 13 | shape only | One static sheet, no other prop. The rewrite compiled as declarative without `styles`, which is accepted since. |
| Center | idea-ui | `components/center.rs` | B | 6 / 5 | shape only | One static sheet and `children`. The rewrite compiled as declarative without `styles`, which is accepted since. |

## Medium

| Component | Crate | File | Batch | Callers | Reason kinds | Needs | What it is, and what to watch |
|---|---|---|---|---|---|---|---|
| Section | idea-ui-layout | `blocks/section.rs` | C | 38 / 19, type named | `code_expression` | `H3` accepted as a literal (#4240). | Its `kind` prop defaults to `H3`; the body only passes props to SectionHeading. Easy once #4240 is fixed. |
| LabelValue | idea-ui-layout | `blocks/label_value.rs` | C | 15 / 7, struct call | `code_expression`, `sheet_not_data` | declarative_fn for blank text, called on a handle (WP-X6). | A live value that is blank after trimming reads as a dash. `hint` needs the same test. Called by struct in the web backend's `label_value_wrap_tests.rs`. |
| BottomInset | idea-ui-layout | `blocks/bottom_inset.rs` | C | 3 / 2 | done | none (#4242) | Declarative. Its `stylesheet!` became `component_styles!`: a body binds only sheet slots. |
| SheetActionRow | idea-ui-layout | `overlay/rows.rs` | C | 3 / 3 | `sheet_not_data` | a no-op handler default (#4243). | A pressable row with a slot, a label and a tone. Shares the `SheetRow` sheet with three other rows, so each needs its own; `min_height` is a constant there and becomes a literal. |
| SheetPickRow | idea-ui-layout | `overlay/rows.rs` | C | 3 / 4 | `sheet_not_data` | a no-op handler default (#4243). | A pressable row whose check shows while `selected`. Shares the `SheetRow` sheet with three other rows, so each needs its own; `min_height` is a constant there and becomes a literal. |
| DialogHeadRow (private) | idea-ui-layout | `overlay/dialog.rs` | C | 1 / 1 | `code_expression` | a `declarative_fn` for labels; #4240; #4243. | The back and close buttons take their names from `layout_labels()`. Also needs #4240 and #4243. |
| SheetPushRow | idea-ui-layout | `overlay/rows.rs` | C | 1 / 3 | `code_expression`, `sheet_not_data` | a no-op handler default (#4243). | Two texts and a chevron in a pressable row. Shares the `SheetRow` sheet with three other rows, so each needs its own; `min_height` is a constant there and becomes a literal. The chevron has CrumbChevron's look risk. |
| RowCount (private) | idea-ui-layout | `app_frame.rs` | C | 0 / 0 | `generic_type`, `code_expression` | WP-X6 `.map(fn)` on a handle, for `> 0` and the number as text. | It shows a Tag only while the live count is above zero and turns the number into the Tag's label. Private, so the rewrite can replace the SidebarCount prop with value, tone, variant and size. The count is i64 and may be negative, so `.ne(0)` does not replace `> 0`. |
| FlowStepRowBody (private) | idea-ui-layout | `flow.rs` | C | 0 / 0 | `code_expression` | declarative_fn for the number as text (or f-strings in a component prop). | The step number is turned into a String for Typography's content prop. f-strings lower only in `text`, not in a component prop. The check's token colour moves to a sheet on the `icon` primitive. |
| SectionHeading | idea-ui-layout | `blocks/section.rs` | C | 0 / 2 | `code_expression` | a `declarative_fn` for trimmed text; #4240. | Subtitle and hint are trimmed, and dropped when blank, by a Rust helper. Its `H3` default also needs #4240. |
| EntryMark (private) | idea-ui-layout | `overlay/action_menu.rs` | C | 0 / 0 | `needs_signals`, `code_expression` | declarative_fn for labels. | Only the spinner name, ui_labels().loading, is a call with no data form. Already inline props. rx!(on && !busy) is on.and(busy.not()); the activity_indicator builder has a ui! tag. |
| HeaderBackButton | idea-ui-layout | `page/header.rs` | C | 0 / 2 | `code_expression` | a `declarative_fn` for labels; #4243. | Its accessible name is `layout_labels().back`. Also needs #4243. |
| Card | idea-ui | `components/card.rs` | D | 136 / 53, struct call | `sheet_not_data` | WP-Y2. | `tint()` reads the tone from the theme and sets it inline; it becomes tone templates on a `tone` axis. Called by struct in mock-backend/tests/wire_card_overflow_repro.rs. |
| Tag | idea-ui | `components/tag.rs` | D | 103 / 36 | `sheet_not_data`, `choice_not_enumerable` | WP-Y2; a data form for `Adornment`. | Tone x variant fills come from `extend`, and `leading: Adornment` is an enum that holds closures and elements. Keeping `Adornment` as the prop type (rule 1) means the second need is a framework or type decision, not a rewrite. |
| Avatar | idea-ui | `components/avatar.rs` | D | 31 / 6 | `sheet_not_data` | WP-Y2. | The sheet is not data (two `extend` hooks for tone x variant); the image or initials choice is an `if let`. |
| ListItem | idea-ui | `components/list.rs` | D | 28 / 21 | `sheet_not_data` | the touch floor and the hover wash written in the sheet, or as data. | `extend(root_arms)` adds the hover wash and `touch_target_height`; the body itself fits. The touch floor follows `set_touch_target_release`, a boot-time setting a literal breakpoint would lose. |
| Chip | idea-ui | `components/chip.rs` | D | 18 / 9 | `sheet_not_data`, `choice_not_enumerable` | WP-Y2; a data form for `Adornment`. | As Tag; `selected` picks the variant. |
| MenuLabel | idea-ui | `components/menu.rs` | D | 10 / 7 | `sheet_not_data` | the sheet check per slot, or `MenuStyles` as data. | One text on `MenuStyles::label`. Its own slot is all data, but the check covers the whole `component_styles!` block, and the `item` slot has an `extend` hook and a constant. A separate sheet would change the public `MenuSlotStyles`, so a per-slot check is the safer fix. |
| MenuSeparator | idea-ui | `components/menu.rs` | D | 7 / 6 | `sheet_not_data` | as MenuLabel. | One view on `MenuStyles::separator`. As MenuLabel. |
| Sheet | idea-ui-layout | `overlay/mod.rs` | E | 10 / 8 | `closure_child` | one slot type; #4243. | `content` is this crate's own `Slot`, an `Rc<dyn Fn() -> Element>`. Moving to the runtime `Slot` needs a conversion for bare closures. Also needs #4243. |
| SheetCheckRow | idea-ui-layout | `overlay/rows.rs` | E | 5 / 4 | `unknown_primitive`, `sheet_not_data` | `menu_checkbox` as a component; #4243. | It calls the function `menu_checkbox(checked)`, which builds an element. Also needs #4243. Shares the `SheetRow` sheet with three other rows, so each needs its own; `min_height` is a constant there and becomes a literal. |
| FlowStepList (private) | idea-ui-layout | `flow.rs` | E | 0 / 0 | `code_expression` | a private row record (number, done, active, tag) built by its two Rust callers. | Each row uses its loop index for arithmetic and comparison (`row.0 + 1`, `row.0 < current`). Torn with rust: without moving that work to the callers it needs the pass 2 expression language. Callers are Flow and step_sheet, both Rust. The per-row jump becomes `if row.done` with on_step(index). |
| HeaderCrumb (private) | idea-ui-layout | `page/header.rs` | E | 0 / 0 | `generic_type`, `code_expression` | closure-holding prop type (Crumb, split into label and on_press). | Its one prop is a `Crumb` record with a live label and an optional handler. Private, so splitting the prop breaks no caller. |
| PhoneVerbs (private) | idea-ui-layout | `page/header.rs` | E | 0 / 0 | `generic_type` | closure-holding prop type (Action as a data record). | Every prop is an `Action` or a list of them. The weakest Medium: `Action` holds a handler, live bools and nested actions. |

## Stays Rust

These can't move with the declarative form as it is today. Most wait for
an extension that is already planned, so few are ruled out for good. Each
component is counted once, under its main blocker; many have several.

| Class | Count | Components | What would unlock it |
|---|---|---|---|
| Keeps its own state, or writes a `Signal` the caller passes | 21 | Breadcrumbs, Calendar, RangeCalendar, TablePager, GroupToggle, Select, DatePicker, DateTimePicker, DateRangePicker, DateInput, DateTimeInput, TimeInput, Autocomplete, SidebarToggle, SidebarItem, AppFrame, Flow, ListStates, AppShell, Drawer, TabBar | declarative signals (pass 2) |
| Is controlled, but takes its value or list as a `Signal`, which it only reads | 5 | Checkbox, Radio, RadioGroup, Tabs, Pagination | a plain live prop (`bool` for `Signal<bool>`), a public type change; then each one's other gaps |
| Needs hold of a real element: to focus it, anchor a popup to it, or handle its keys | 15 | Button, IconButton, Field, Textarea, Menu, MenuItem, SubMenu, Popover, Tooltip, HoverCard, ActionMenu, ActionMenuSurface, AdaptivePopover, ToolbarButton, ToolbarSearch | element handles as data; key actions that return an outcome (pass 2 and later) |
| Computes a style from a prop, such as a free width, a colour or a column count | 15 | Typography, Icon, Image, Grid, Surface, Skeleton, FlowLine, EmailBody (mail), EmailContainer (mail), Section (mail), Heading (mail), Text (mail), Button (mail), Divider (mail), Spacer (mail) | style values bound to a prop |
| Is driven by dragging, animation or measuring | 13 | Slider, Switch, Modal, Progress, Collapsible, Accordion, ColumnResizeHandle, ResizeHandle, SplitView, TabsFit, ToolbarTabs, Page, PinnedPane | drag, animation and measuring forms (pass 3 and later) |
| Takes closures that build elements, or records that hold handlers | 13 | SegmentedControl, Alert, StandardToast, ToastCard, ToastHost, VerbTrigger, ActionMenuRow, MenuEntry, DrillSheet, WideVerbs, HeaderKept, HeaderPrimary, StackHeader | slots that take data; actions as data |
| Places or restyles its children one by one, tables included | 10 | List, StatGrid, Table, TableRow, TableCell, TableFooter, TableGroup, TableCards, TableCardItem, TableCardRow | children as list items; table and virtualized-list primitives |
| Draws different elements by screen size or platform | 6 | PageHeader, HeaderWayBack, HeaderTrail, ActionBar, Dialog, RailDot | a viewport condition in the format |

The style-value class is Stays Rust because no rewrite avoids it. That gap
is the only one for Grid, FlowLine and six of the eight mail components.

### idea-ui

| Component | File | Callers | Reason kinds | Stays Rust because | Would need |
|---|---|---|---|---|---|
| Typography | `components/typography.rs` | 1482 / 207, type named | `sheet_not_data`, `code_expression` | `spans` draws styled runs, `font` and `lines` are inline style values, and `kind` picks the accessibility role and heading level by calling methods. | WP-Y2; styled runs as data (#3920); style values bound to a prop; value functions. |
| Button | `components/button.rs` | 409 / 122, type named | `handle`, `sheet_not_data`, `code_expression` | The public bind_to prop is an Option<Ref<PressableHandle>> that is bound on mount, and a Ref has no data form. | WP-Y2 for the tone x variant fills; element handles as data for bind_to; a native way for an icon to take the box colour; a handler that outlives a rebuilt arm. |
| TableCell | `components/table/mod.rs` | 340 / 28, struct call | `event_returns_value`, `borrowed_event`, `code_expression`, `unknown_primitive`, `sheet_not_data` | It builds the table SDK's cell with a live column spec and sets widths and pin offsets as inline rules. | table primitives in the format; inline style values; a tap on a cell as data. |
| Table | `components/table/mod.rs` | 166 / 35, struct call | `needs_signals`, `handle`, `event_returns_value`, `borrowed_event`, `closure_child`, `code_expression`, `unknown_primitive`, `sheet_not_data`, `generic_type` | It takes Signal props for widths and selection and rewrites its built rows before giving them to the table SDK. | declarative signals; pointer-drag primitives; a virtualized list in the format. |
| TableRow | `components/table/mod.rs` | 164 / 27, struct call | `handle`, `needs_signals`, `event_returns_value`, `borrowed_event`, `code_expression`, `unknown_primitive` | bind_to is a Ref prop, and the row patches hover, press and tone onto cells that are already built, sharing local signals. | element handles as data; declarative signals; row settings and hover as data in a table primitive. |
| Field | `components/field.rs` | 146 / 67, type named | `needs_signals`, `handle`, `event_returns_value`, `borrowed_event`, `closure_child`, `choice_not_enumerable`, `code_expression`, `sheet_not_data` | field_ref is a Ref prop and on_key_down borrows its event and returns an outcome. | element handles as data; actions that return an outcome; declarative signals; WP-Y2. |
| Icon | `components/icon.rs` | 126 / 55 | `sheet_not_data`, `code_expression` | Size, rotation, scale and flips become a computed transform, and the tint falls back through tone, colour and theme. | style values bound to a prop; a `Color` prop type. |
| IconButton | `components/icon_button.rs` | 79 / 30 | `handle`, `sheet_not_data`, `code_expression` | The public bind_to prop is an Option<Ref<PressableHandle>>. | element handles as data for bind_to; WP-Y2; inline style values (size_px, radius, color) with arithmetic; a native way for an icon to take the box colour. |
| List | `components/list.rs` | 67 / 32 | `code_expression` | It puts a divider between each pair of `children`; a slot can only be placed whole. | a "between children" form for a slot. |
| Switch | `components/switch.rs` | 47 / 26, type named | `needs_signals`, `handle`, `animation`, `event_returns_value`, `borrowed_event`, `code_expression`, `sheet_not_data` | The thumb slides on an AnimatedValue bound to a Ref and driven by an effect. | declarative signals for the Signal prop; declarative animation; a tap on a plain view as data; WP-Y2. |
| Tooltip | `components/tooltip.rs` | 44 / 17, type named | `needs_signals`, `handle`, `event_returns_value`, `borrowed_event`, `code_expression` | TooltipIntent::new holds the open signal, delay timers and a warm window shared by all tooltips. | declarative signals; a timer primitive; element handles as data. |
| MenuItem | `components/menu.rs` | 40 / 16 | `needs_signals`, `handle`, `code_expression`, `sheet_not_data` | The row keeps a local lit signal that press-drag and arrow keys set by reading its Ref's rect. | declarative signals; element handles as data; press-drag and roving-focus primitives. |
| Modal | `components/modal.rs` | 32 / 19, struct call | `animation`, `handle`, `needs_signals`, `closure_child`, `code_expression`, `sheet_not_data` | sheet_slide is a public AnimatedValue<f32> prop, and the fade and slide run on AnimatedValues bound to Refs, driven by an effect. | declarative animation (enter and exit driven by open); element handles as data; an animator as data for sheet_slide; viewport and safe-area sizes. |
| Checkbox | `components/checkbox.rs` | 31 / 15, type named | `needs_signals`, `event_returns_value`, `borrowed_event`, `sheet_not_data`, `code_expression` | `value` is a `Signal<bool>` prop, which the subset refuses though it is only read; the label toggles through a tap on a plain view; the tone fills come from an `extend` hook. | `value` as a plain live `bool` (a type change); a tap on a plain view as data; WP-Y2; a data form for the touch floor. |
| Select | `components/select.rs` | 31 / 22, type named | `needs_signals`, `handle`, `animation`, `code_expression`, `sheet_not_data` | open and sheet_open are local signals and the menu anchors to a Ref. | declarative signals; element handles as data; declarative rotation; a viewport condition. |
| Alert | `components/alert.rs` | 29 / 15 | `sheet_not_data`, `choice_not_enumerable`, `code_expression` | `close: AlertClose` carries an element or a closure in its variants, and `auto_glyph` picks an icon by calling a function on the tone key. | WP-Y2; data forms for `AlertIcon` and `AlertClose`; a tone to icon lookup. |
| Progress | `components/progress.rs` | 28 / 12 | `needs_signals`, `handle`, `animation` | Local signals, timers, a `Ref` and an `AnimatedValue` sweep; the fill width is `value * 100%`. | signals; timers; declarative animation; style values bound to a prop. |
| Menu | `components/menu.rs` | 28 / 16, type named | `handle`, `code_expression` | It anchors to target, an AnchorTarget made from a Ref owned by the caller. | refs across definitions; press-drag and roving-focus primitives; a viewport condition. |
| SegmentedControl | `components/segmented_control.rs` | 26 / 17 | `closure_child`, `choice_not_enumerable`, `sheet_not_data`, `code_expression` | Each SegmentOption carries leading and trailing Adornments, an enum whose variants hold data and closures that build elements. | list items with slots (Adornment as data); a data form for the touch floor; sheet lengths computed from tokens. |
| Tabs | `components/tabs.rs` | 24 / 17 | `needs_signals`, `sheet_not_data`, `code_expression` | tabs is a public Signal<Vec<Tab>> prop, which the subset refuses. | declarative signals for the Signal prop; a text node that takes its container's resolved style (or explicit label arms per state). |
| Autocomplete | `components/autocomplete.rs` | 21 / 12 | `needs_signals`, `handle`, `closure_child`, `event_returns_value`, `borrowed_event`, `code_expression`, `sheet_not_data` | It keeps the query, open state, highlight and more in local signals and binds the input and wrapper to Refs. | declarative signals; Field's extensions (element handles, key actions that return an outcome); a data form for the slot builders. |
| Textarea | `components/textarea.rs` | 21 / 10 | `needs_signals`, `handle`, `event_returns_value`, `borrowed_event`, `closure_child`, `choice_not_enumerable`, `code_expression`, `sheet_not_data` | field_ref is a Ref prop and on_key_down borrows its event and returns an outcome. | element handles as data; actions that return an outcome; declarative signals; inline style values; WP-Y2. |
| Skeleton | `components/skeleton.rs` | 16 / 6 | `sheet_not_data`, `choice_not_enumerable` | `width`, `height` and `radius` are free numbers set as an inline style, and `SkeletonWidth::Px(f32)` carries data. | style values bound to a prop. |
| Calendar | `components/calendar.rs` | 16 / 11 | `needs_signals`, `event_returns_value`, `code_expression` | The visible month is a local signal kept in step by an effect. | declarative signals with effects; actions that return an outcome; date arithmetic as value functions. |
| Collapsible | `components/collapsible.rs` | 16 / 9 | `needs_signals`, `handle`, `animation`, `code_expression` | The Measured transition tweens max_height from a measured content height, with Refs, an AnimatedValue and an effect. | declarative signals; declarative animation with a measured height; element handles as data. |
| SubMenu | `components/menu.rs` | 16 / 10 | `needs_signals`, `handle`, `closure_child`, `code_expression` | Hover intent keeps open in a local signal, anchors to a Ref it creates and closes on a timer. | declarative signals; timer, press-drag and roving-focus primitives; element handles as data. |
| TableGroup | `components/table/group.rs` | 16 / 6, struct call | `needs_signals`, `code_expression`, `unknown_primitive`, `sheet_not_data` | It writes group, indent and collapse settings onto its already built child rows, then hands them to the table SDK. | declarative signals; row settings passed as data to a virtualized or native table in the format. |
| TableCards | `components/table/cards.rs` | 15 / 6, type named | `needs_signals`, `closure_child`, `borrowed_event`, `event_returns_value`, `code_expression`, `unknown_primitive` | It keeps the row list and open detail row in local signals with an effect and windows them with flat_list. | declarative signals; a virtualized list in the format; slots that take data. |
| Pagination | `components/pagination.rs` | 14 / 9 | `needs_signals`, `code_expression`, `sheet_not_data` | page is a Signal<usize> prop, and the targets and page window are computed with arithmetic and a viewport read. | declarative signals for the Signal prop; arithmetic and list-building (or a value function returning the cells); a breakpoint condition; a data form for the touch floor. |
| ToastHost | `components/toast.rs` | 14 / 11 | `needs_signals`, `closure_child`, `code_expression`, `sheet_not_data` | It lists a world-global queue signal obtained in its body, not a prop. | a shared store as data for the queue; slots that take data (render); inline style values. |
| Popover | `components/popover.rs` | 13 / 12, type named | `needs_signals`, `handle`, `code_expression`, `sheet_not_data` | A local leaving signal turns hits off while it fades out, and target is an AnchorTarget from the caller's Ref. | declarative signals; refs across definitions; a viewport condition; inline style values. |
| Grid | `components/grid.rs` | 12 / 9 | `sheet_not_data` | `columns: u32` builds the track list in an inline style. | style values bound to a prop. |
| Slider | `components/slider.rs` | 12 / 6 | `event_returns_value`, `borrowed_event`, `code_expression`, `sheet_not_data` | Dragging is a hand-written on_touch handler that turns the pointer position into a value and returns a TouchResponse. | a pointer-drag primitive; arithmetic; inline style values; WP-Y2. |
| Image | `components/image.rs` | 11 / 7 | `sheet_not_data`, `code_expression`, `generic_type` | `width` and `height` are inline style values; `srcset`, `intrinsic_size` and the load event have no model form. | style values bound to a prop; `srcset` as data (G-2). |
| Radio | `components/radio.rs` | 11 / 8 | `needs_signals`, `event_returns_value`, `borrowed_event`, `sheet_not_data`, `code_expression` | selected is a public Signal<bool> prop, which the subset refuses. | declarative signals for the Signal prop; a tap on a plain view as data; WP-Y2; a data form for the touch floor. |
| RadioGroup | `components/radio.rs` | 10 / 8 | `needs_signals`, `event_returns_value`, `borrowed_event`, `sheet_not_data`, `code_expression` | value is a public Signal<String> prop, and every row has Radio's touch recognizer. | declarative signals for the Signal prop; a tap on a plain view as data; WP-Y2; a data form for the touch floor. |
| Surface | `components/surface.rs` | 9 / 8 | `sheet_not_data` | `grow: f32` sets four inline style values when it is above 0; the format has no style value from a prop and no comparison. | style values bound to a prop; a `>` comparison. |
| DateInput | `components/date_input.rs` | 9 / 8 | `needs_signals`, `handle`, `borrowed_event`, `event_returns_value`, `code_expression`, `closure_child` | The typed text is parsed and committed by typed_field_wiring, code with its own signals and an effect, and the calendar popup has a local open signal. | Field's extensions; declarative signals; value functions for parsing and date labels. |
| TimeInput | `components/time_input.rs` | 9 / 8 | `needs_signals`, `borrowed_event`, `event_returns_value`, `code_expression`, `choice_not_enumerable` | typed_field_wiring parses and formats the text through closures, with its own signals and an effect (time_input.rs:112). | Field's extensions; declarative signals; value functions for parsing and formatting. |
| Breadcrumbs | `components/breadcrumbs.rs` | 8 / 5 | `needs_signals`, `code_expression` | Each linked crumb keeps `hovered` and `focused` signals, and the last crumb is found by index. | signals; a last-item test in `for`. |
| TablePager | `components/table/pager.rs` | 7 / 6 | `needs_signals`, `code_expression` | It mirrors the page size into a local signal with an effect, derives its text with rx! and creates a page signal per rebuild. | declarative signals with effects; arithmetic or value functions of several arguments. |
| DateTimeInput | `components/date_input.rs` | 6 / 7 | `needs_signals`, `handle`, `borrowed_event`, `event_returns_value`, `code_expression`, `closure_child` | It holds open, date_part and time_part in local signals with an effect. | Field's extensions; declarative signals with effects; value functions for parsing and date labels. |
| DateTimePicker | `components/date_picker.rs` | 6 / 7 | `needs_signals`, `handle`, `event_returns_value`, `code_expression`, `closure_child` | It holds open, date_part and time_part in local signals with an effect. | declarative signals with effects; element handles as data; actions that return an outcome. |
| HoverCard | `components/hover_card.rs` | 6 / 5, type named | `needs_signals`, `handle`, `closure_child`, `event_returns_value`, `borrowed_event`, `code_expression` | HoverIntent::new holds the open signals and delay timers and the card anchors to a Ref. | declarative signals; timer and hover-intent primitives; element handles as data. |
| RangeCalendar | `components/calendar.rs` | 5 / 6 | `needs_signals`, `event_returns_value`, `code_expression` | The half-picked range and visible month are local signals with an effect. | declarative signals with effects; actions that return an outcome; date arithmetic as value functions. |
| DatePicker | `components/date_picker.rs` | 5 / 6 | `needs_signals`, `handle`, `event_returns_value`, `code_expression`, `closure_child` | The open state is a local signal and the popup anchors to a Ref it creates. | declarative signals; element handles as data; actions that return an outcome. |
| DateRangePicker | `components/date_picker.rs` | 5 / 6 | `needs_signals`, `handle`, `event_returns_value`, `code_expression`, `closure_child` | The open state is a local signal and the popup anchors to a Ref it creates. | declarative signals; element handles as data; actions that return an outcome. |
| TableFooter | `components/table/mod.rs` | 5 / 4, type named | `code_expression`, `unknown_primitive` | It restyles every already built cell with the foot section and renders the table SDK's footer, not a framework primitive. | a table footer primitive that passes its section down to its cells. |
| Accordion | `components/collapsible.rs` | 3 / 4 | `needs_signals`, `handle`, `animation`, `generic_type`, `code_expression` | It writes the host's open: Signal<Vec<bool>> itself on each press and keeps a local signal and effect per item. | declarative signals; list items with slots; declarative animation. |
| StandardToast | `components/toast.rs` | 2 / 3 | `closure_child`, `choice_not_enumerable`, `code_expression`, `sheet_not_data` | Its one data prop is a ToastSpec, whose action and close are enums that carry closures building elements. | a data form for toast actions and custom close looks (list items with slots); an app action for dismiss; WP-Y2; value functions for the tone glyph and labels. |
| ColumnResizeHandle (private) | `components/table/columns.rs` | 1 / 1 | `needs_signals`, `handle`, `event_returns_value`, `borrowed_event`, `code_expression` | The strip is a drag gesture with a local in_drag signal and a touch handler that computes widths. | pointer-drag primitives; declarative signals; element handles as data. |
| ToastCard | `components/toast.rs` | 0 / 1 | `closure_child`, `needs_signals`, `code_expression` | It draws whatever closure the entry holds or calls render(spec) to build it, and shows itself by reading the global queue signal. | a shared store as data for the queue; slots that take data (render); presence driven by a store value. |
| TableCardItem (private) | `components/table/cards.rs` | 0 / 0 | `closure_child`, `generic_type`, `needs_signals`, `event_returns_value`, `borrowed_event`, `code_expression` | Every cell is built by calling the shared model's closure, and the model prop is an Rc<CardsModel>. | slots that take data; declarative signals; a virtualized list in the format. |
| TableCardRow (private) | `components/table/cards.rs` | 0 / 0 | `closure_child`, `generic_type`, `needs_signals`, `event_returns_value`, `borrowed_event`, `code_expression` | Every cell is built by calling the shared model's closure, and the model prop is an Rc<CardsModel>. | slots that take data; declarative signals; a virtualized list in the format. |
| GroupToggle (private) | `components/table/group.rs` | 0 / 0 | `needs_signals`, `code_expression` | collapsed is a Signal<bool> prop that the press flips itself. | declarative signals (toggle a signal prop); value functions for the group labels. |

### idea-ui-layout

| Component | File | Callers | Reason kinds | Stays Rust because | Would need |
|---|---|---|---|---|---|
| PageHeader | `page/header.rs` | 63 / 38, struct call | `needs_signals`, `closure_child`, `code_expression`, `sheet_not_data` | It draws different elements on a phone from a viewport read, and splits its verbs with list functions. | a viewport condition; list filtering in the expression language; Action as data. |
| Page | `page/page.rs` | 45 / 39, type named | `handle`, `needs_signals`, `code_expression`, `sheet_not_data` | It binds Refs to measure the header and port heights and holds a `scrolled` signal. | element handles as data; layout measurement; signals. |
| SplitView | `split_view.rs` | 25 / 14 | `needs_signals`, `handle`, `sheet_not_data`, `generic_type`, `code_expression` | Both regions' rules are computed in closures from the live breakpoint, open, full and a measured width. | pass 2 signals; element handles as data; breakpoint reads as data; inline style values. |
| ListStates | `list_states.rs` | 19 / 15, type named | `needs_signals`, `closure_child`, `choice_not_enumerable`, `generic_type`, `code_expression` | A memo picks the state to draw, and rows and loading are closures that build elements. | pass 2 signals (memo); element-building closure props; enum variants with data. |
| SidebarItem | `app_frame.rs` | 17 / 12 | `needs_signals`, `code_expression`, `sheet_not_data`, `generic_type` | The press writes the drawer signal and the label fades on sidebar.is_rail(), a breakpoint and signal read. | pass 2 signals; breakpoint reads as data; inline style values. |
| Dialog | `overlay/dialog.rs` | 16 / 12, type named | `needs_signals`, `closure_child`, `code_expression` | The Modal presentation is an rx! over the viewport width. | a viewport condition as a value; per-open slots; derived text. |
| AppFrame | `app_frame.rs` | 14 / 13 | `needs_signals`, `handle`, `code_expression`, `sheet_not_data`, `generic_type` | It keeps local signals (measured width, dragging) and measures itself through an on_mount handle. | pass 2 signals; element handles as data; breakpoint reads as data. |
| ActionBar | `blocks/action_bar.rs` | 11 / 6 | `closure_child`, `sheet_not_data`, `generic_type`, `code_expression` | It rebuilds the verbs in the opposite order on a phone, from a live breakpoint read. | breakpoint reads as data; Action as data; element-building closure props. |
| ToolbarSearch | `toolbar/search.rs` | 11 / 6, type named | `needs_signals`, `handle`, `borrowed_event`, `event_returns_value`, `code_expression` | It holds Refs, a local open signal, an app key listener and an effect. | pass 2 signals; Field's gaps (field_ref, on_key_down, trailing_when); element handles as data. |
| SidebarToggle | `app_frame.rs` | 10 / 12, type named | `needs_signals`, `code_expression`, `generic_type` | Which button it draws comes from the live breakpoint and the collapsed signal inside SidebarState. | breakpoint reads as data; pass 2 signals with toggle. |
| ActionMenu | `overlay/action_menu.rs` | 10 / 6, type named | `needs_signals`, `handle`, `code_expression` | It owns its open state and a trigger Ref it anchors to. | declarative signals; an element handle as data (gaps doc: Menu row); viewport/pointer reads. |
| VerbTrigger (private) | `overlay/action_menu.rs` | 9 / 3 | `closure_child`, `needs_signals`, `handle` | Its `trigger` prop is a closure that builds the button from a VerbPress. | slots with arguments that can carry a handle; signals; refs. |
| Flow | `flow.rs` | 8 / 5 | `needs_signals`, `handle`, `closure_child`, `event_returns_value`, `sheet_not_data`, `choice_not_enumerable`, `code_expression` | It keeps a local sheet_open signal and derives the current step, count and progress in closures. | pass 2 signals and expression language; element handles as data; enum variants with data. |
| ToolbarButton | `toolbar/button.rs` | 5 / 5 | `handle`, `needs_signals`, `code_expression` | It takes a Ref to fill with the button handle and swaps form on a live phone check. | element handles as data; breakpoint reads as data. |
| StatGrid | `blocks/stat_grid.rs` | 4 / 6 | `code_expression` | It wraps each child in its own cell, and the format can only place children as a whole. | a `for` over children in the format (list items with slots). |
| ToolbarTabs | `toolbar/tabs.rs` | 4 / 5 | `needs_signals`, `handle`, `event_returns_value`, `code_expression` | It measures the row and holds the overflow in local signals. | pass 2 signals; element handles and layout measurement as data; timers. |
| HeaderWayBack | `page/header.rs` | 4 / 4 | `code_expression` | The form it draws comes from platform() and is_phone() through WayBack::resolve. | platform and viewport conditions. |
| ResizeHandle (private) | `split_resize.rs` | 2 / 2 | `needs_signals`, `handle`, `event_returns_value`, `borrowed_event`, `sheet_not_data`, `generic_type`, `code_expression` | It is a drag handle: local signals, an app key listener and a touch handler that returns a TouchResponse. | pointer-drag primitives; pass 2 signals; key handlers that return an outcome. |
| ActionMenuSurface | `overlay/action_menu.rs` | 2 / 4 | `needs_signals`, `handle`, `code_expression` | Its `open` prop is a Signal<bool> it writes, and it rebuilds every entry with a new closure run inside ScopeAlive. | declarative signals; AnchorTarget as data; list items with handlers that can be wrapped. |
| AdaptivePopover | `overlay/adaptive_popover.rs` | 2 / 4 | `needs_signals`, `handle`, `closure_child`, `code_expression` | It swaps Popover for Sheet on a viewport read and closes itself by writing its Signal prop. | declarative signals; AnchorTarget as data; a viewport condition; per-open content slots. |
| PinnedPane | `page/pinned_pane.rs` | 2 / 3 | `handle`, `needs_signals`, `sheet_not_data` | Its max height is computed live from the page frame, and `scroller` is a Ref prop it binds. | element handles as data; a style value computed from measured heights. |
| DrillSheet | `overlay/drill_sheet.rs` | 1 / 3 | `needs_signals`, `closure_child`, `event_returns_value`, `code_expression` | Its `level` prop is a Signal it writes, and root, pane, pane_title and pane_action are closures that build elements or return text. | declarative signals; slots with arguments that carry handlers; a label function on a level. |
| HeaderTrail | `page/header.rs` | 1 / 3 | `code_expression` | It picks the folded form with is_phone() and maps crumbs into Actions. | a viewport condition; mapping a list into another record type. |
| RailDot (private) | `app_frame.rs` | 0 / 0 | `generic_type`, `needs_signals`, `sheet_not_data` | It fades on sidebar.is_rail(), a breakpoint and signal read, and paints a tone fill as an inline rule. | breakpoint reads as data, plus WP-Y2 for the tone fill and WP-X6 for `> 0`. |
| FlowLine (private) | `flow.rs` | 0 / 0 | `event_returns_value`, `sheet_not_data` | The progress bar's width is a computed percentage from a closure that returns StyleRules. | inline style value (a percent width from a number prop). |
| TabsFit (private) | `toolbar/tabs.rs` | 0 / 0 | `needs_signals`, `handle`, `sheet_not_data`, `code_expression` | It binds a Ref to each pill, measures them and sets the row's width and height inline. | pass 2 signals; layout measurement as data; timers; inline style values. |
| ActionMenuRow (private) | `overlay/action_menu.rs` | 0 / 0 | `generic_type`, `code_expression` | It matches MenuRow, an enum whose variants carry an Action or a String. | choice variants with payload, or a plain row record in place of MenuRow. |
| MenuEntry (private) | `overlay/action_menu.rs` | 0 / 0 | `closure_child`, `needs_signals`, `code_expression` | It reads live busy/disabled values out of an Action and registers a testing::loading closure. | Action as data (handler and live bools in one record prop); a tone-ink sheet arm; a declarative form of testing::loading. |
| WideVerbs (private) | `page/header.rs` | 0 / 0 | `closure_child`, `generic_type` | It partitions the verbs and passes each VerbTrigger a closure that builds its button. | slots with arguments; list filtering; Action as data. |
| HeaderKept (private) | `page/header.rs` | 0 / 0 | `closure_child`, `generic_type` | It passes VerbTrigger a closure that builds the button. | slots with arguments; Action as data. |
| HeaderPrimary (private) | `page/header.rs` | 0 / 0 | `closure_child`, `generic_type` | Its button is built in a closure from a VerbPress that carries a Ref. | slots with arguments; Action as data. |

### idea-ui-nav

| Component | File | Callers | Reason kinds | Stays Rust because | Would need |
|---|---|---|---|---|---|
| AppShell | `app_shell.rs` | 8 / 9 | `needs_signals`, `sheet_not_data`, `code_expression` | Its sheets are built in Rust from width and pin_at, and it writes its Signal `is_open`. | declarative signals; sheets whose rules take a prop value; a breakpoint chosen by a prop. |
| StackHeader | `stack_header.rs` | 7 / 7, struct call | `closure_child`, `generic_type`, `code_expression` | It rebuilds the bar inside dynamic() from a StackHeaderState record. | record props with handlers and nested optional records, plus field reads on a prop. |
| TabBar | `tab_bar.rs` | 6 / 6, type named | `needs_signals`, `code_expression` | It takes a Signal route, creates a Signal of tabs, and finds the route by id in its handler. | declarative signals; mapping one list to another; a list lookup in a handler. |
| Drawer | `drawer.rs` | 3 / 4 | `needs_signals`, `sheet_not_data` | The panel sheet is computed from width and side (-width offset), and it writes its Signal `is_open`. | declarative signals; sheets whose rules take a prop value. |

### idea-ui-mail

| Component | File | Callers | Reason kinds | Stays Rust because | Would need |
|---|---|---|---|---|---|
| Text | `lib.rs` | 2 / 1 | `sheet_not_data`, `code_expression` | The line height is size * 1.5, arithmetic on a prop inside a style value. | inline style value, and arithmetic on a prop (pass 2 expressions, or a declarative_fn on a handle). |
| EmailBody | `lib.rs` | 1 / 1 | `sheet_not_data` | The canvas colour is a caller string put straight into a style rule. | inline style value (background). |
| EmailContainer | `lib.rs` | 1 / 1 | `sheet_not_data` | Colour, width and radius come from props into style rules. | inline style value (background, max_width, corner radii). |
| Section | `lib.rs` | 1 / 1 | `sheet_not_data` | Padding, gap and colour come from props into style rules. | inline style value (padding, gap, background). |
| Heading | `lib.rs` | 1 / 1 | `sheet_not_data`, `code_expression` | The line height is size * 1.25, arithmetic on a prop inside a style value. | inline style value, and arithmetic on a prop (pass 2 expressions, or a declarative_fn on a handle). |
| Button | `lib.rs` | 1 / 1 | `sheet_not_data` | Fill, label colour and radius come from props into style rules. | inline style value (background, color, radius). |
| Divider | `lib.rs` | 1 / 1 | `sheet_not_data` | Line colour and margins come from props into style rules. | inline style value (color, spacing). |
| Spacer | `lib.rs` | 0 / 0 | `sheet_not_data` | The height is a prop put into a style rule. | inline style value (size). |

## Where this differs from the spec's batches

- **WP-U1:** only Stack, Center, Spacer and Divider are Easy. Card needs
  WP-Y2 for its tone tint, a dependency the WP-U1 row doesn't have. Grid,
  Surface, Typography and List stay Rust.
- **WP-U2:** only Spinner and Link are Easy. Avatar needs WP-Y2 as well
  as Tag. Tag and Chip also need a data form for `Adornment`, which rule 1
  says must stay the prop's type. Alert, Progress, Skeleton, Icon, Image
  and Breadcrumbs stay Rust. `pop_in` isn't a component.
- **WP-U3:** all six stay Rust. WP-Y2 isn't enough for Button and
  IconButton: `bind_to` is a public `Ref` prop. Radio and Pagination take
  `Signal` props, Slider is a drag handler, and SegmentedControl's options
  hold `Adornment`.
- **WP-U4:** Modal, Textarea and the toasts stay Rust, each for several
  reasons.
- **`idea-ui-layout`** is in no batch, yet it holds the only components
  that can move today.

## Corrections for declarative-gaps.md

Its hand table should change in these places:

- **MenuLabel, MenuSeparator:** "a rewrite only" is wrong. They share
  `MenuStyles`, which isn't data as a whole.
- **Checkbox, Switch, Tabs, Collapsible:** "uncontrolled" is wrong. They
  hold no checked, active or open value: the host does, and gets
  `on_change`. The refused part is a prop typed `Signal`, which they only
  read. A plain live prop would do, but that changes a public type (rule
  1). Accordion does write its `Signal`.
- **TimeInput:** it has no `open`, `date_part` or `time_part`.
- **Popover, Select, MenuItem:** they need more than signals, as listed
  above.
- **TableFooter, TableRow, TableCell, TableGroup:** the family's reasons
  don't fit them. They restyle or patch cells that are already built.
- **The touch floor is a gap of its own.** `set_touch_target_release`
  sets its breakpoint at start-up, so WP-Y2 doesn't cover it.
- The components WP-U1 to WP-U4 leave in Rust still need their rows.

## How it was checked

- **Compiled in a scratch crate:** the batch A bodies, and Stack, Center,
  Spacer, Divider and Spinner without `styles` and `test_id`. Several used
  a shortened sheet or a stand-in child, so this shows that the shapes are
  accepted, not that the output is the same.
- **Compiled and refused:** a struct call to an inline-props component, `TypographyKind::H3`,
  `SafeAreaSides::BOTTOM` (accepted since #4242) and a no-op handler default.
- **Read from source only:** the other Medium rows and every Stays Rust
  row.
- **Not run for this catalog:** any snapshot, test or build of the real
  components. Each batch runs the regression check itself, as the pilot
  did.
- `idealyst catalog gaps` calls all of `idea-ui`, `idea-ui-nav` and
  `idea-ui-mail` "not declarative". It fails on `idea-ui-layout` (#4241),
  so those reason kinds come from the source.
- Caller counts come from a text scan, so treat them as close, not exact.
