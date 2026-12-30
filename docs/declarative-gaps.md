# Declarative gap list

Every idea-ui component that stays Rust, why, and which extension of the
declarative model would let it move. The list decides what the model
learns next (docs/specs/3868-design-primitives.md §10.3).

The document has two parts:

- **The hand part** (this section and the next two): one row per
  component or family that stays Rust, with the extension that would move
  it and the pass that extension belongs to. A migration work package
  (WP-U1 to WP-U4) adds a row for each component it leaves in Rust.
- **The generated part** (between the `catalog gaps` markers at the end):
  every idea-ui component whose catalog verdict is "not declarative",
  grouped by reason kind. Don't edit it by hand. Regenerate it from the
  repository root after anything that can change a verdict: a component
  rewrite, or a change to the lowering in `crates/runtime/macros-declarative`.

  ```sh
  idealyst catalog gaps --crate idea-ui --doc docs/declarative-gaps.md crates/ui/idea-ui
  ```

  Without `--doc`, the command prints the same Markdown. Its verdicts
  are the ones MCP `describe` shows in `declarative_reasons`: the command
  reads the same catalog `idealyst mcp` serves. A CLI unit test
  (`declarative_gaps_doc_matches_the_idea_ui_catalog` in
  `crates/tools/cli/src/cmd/catalog_gaps.rs`) fails when the generated
  part no longer matches idea-ui's source.

[declarative-migration-catalog.md](declarative-migration-catalog.md) sorts
every component of the four kits into what can move now, what can after a
small fix, and what stays Rust.

Every idea-ui component is "not declarative" until the migration
rewrites it in the subset (§9.2). Most of today's reasons are the
source's shape (`shape`, `impure_let`, `builder_primitive`), which the
rewrite removes. The hand table below names the reasons a rewrite can't
remove.

## Components that stay Rust

| Component | Stays Rust because | Extension that would move it | Pass |
|---|---|---|---|
| Checkbox, Switch, Tabs | the value is a `Signal` prop, which they only read: the host holds it and gets `on_change`. A plain live prop would do, but it changes a public type (§10.2 rule 1) | a decision to change the prop's type, or `Signal` props as data; Checkbox and Switch also need tone fills (WP-Y2) and a touch floor as data | 1 or 2 |
| Collapsible, Accordion | a `Signal` prop, which Collapsible reads and Accordion writes; Measured height tween; Accordion's per-item element bodies | signals; list items with slots; declarative animation | 2, later |
| Field | `field_ref`, `on_key_down`, `on_paste`, `leading_when` closures | element handles as data; actions that return an outcome | 2 and later |
| Menu, SubMenu | `Ref` anchor from outside, press-drag, key registry, hover-intent timers | refs across definitions; timer and roving-focus primitives | 3 |
| Tooltip | hover state, delay timers, shared warm window | signals; timer primitive | 2, 3 |
| MenuItem, MenuLabel, MenuSeparator | they live in `menu.rs`, which is not attempted with Menu; MenuItem keeps local state (`lit`) | MenuItem: signals. MenuLabel, MenuSeparator: they share `MenuStyles`, which isn't data as a whole, so a per-slot sheet check or a sheet of their own | 2 |
| Popover | local state (`leaving`) for its exit; opens a picker sheet on phones | signals | 2 |
| HoverCard | hover-intent timers (`HoverIntent`), an anchor `Ref` it creates, long press to open | signals; timer and hover-intent primitives; element handles as data | 2, 3 |
| Select | local state (`open`, `sheet_open`) | signals | 2 |
| Autocomplete | local state (`query`, `filtered`, `highlight`, `open` and four more); a text field with Field's gaps | signals; Field's extensions | 2 and later |
| DatePicker, DateRangePicker, DateTimePicker | local state (`open`, `date_part`, `time_part`) and `effect!` | signals, with effects | 2 |
| DateInput, DateTimeInput, TimeInput | typed-value wiring over Field (parse as you type, a key handler, focus); local state in the first two (`open`, `date_part`, `time_part`) | Field's extensions; signals | 2 and later |
| Calendar, RangeCalendar | local state (`visible`, `pending`) and `effect!` | signals, with effects | 2 |
| Table family (`table/`: Table, TableRow, TableCell, TableFooter, TableCards, TableCardRow, TableCardItem, TableGroup, GroupToggle, ColumnResizeHandle, TablePager) | virtualized rows, drag to resize and reorder (`in_drag`), callbacks with arguments (`on_column_resize`, `on_reorder`), the pager's derived text (`rx!`) | signals; pointer-drag primitives; a virtualized list in the format. TableRow, TableCell, TableFooter and TableGroup restyle or patch cells that are already built, which has no data form | 3 |

These are listed in §10.2 too but aren't components, so they have no
verdict: `typed_field`, `picker_sheet`, `menu_panel`, `menu_keys`,
`press_drag` and `tone_slots`. Their limits show up in the components
that use them.

## Reading the generated part

A reason's kind is one of the catalog's closed list (§7). Here is what
each kind means and what removes it:

| Kind | Meaning | Removed by |
|---|---|---|
| `shape` | the body isn't `let`s then one `ui!` call, or the props are a struct | the migration rewrite |
| `impure_let` | a `let` that calls a function or method, or binds a pattern | the rewrite, when the value has a data form; otherwise one of the kinds below |
| `builder_primitive` | primitives built with builder calls (`view(kids).bind(…)`) | the rewrite |
| `reactive_read` | a prop read with `.get()`, or an operator or method on it (`!open`, `a == b`): a prop is a `Reactive` handle | the rewrite: the combinator the message names (`open.not()`, `a.eq(b)`) |
| `set_once_reactive` | a prop given to a primitive prop that is read once, at mount (`autofocus`) | marking the prop `#[prop(static)]` |
| `code_expression` | an expression the format has no form for | the rewrite; pass 2's expression language for the rest |
| `needs_signals` | local state, `effect!`, `rx!` or `memo` | pass 2 (declarative signals) |
| `handle` | an element handle (`bind`, a `Ref`) | element handles as data (pass 2 and later) |
| `borrowed_event`, `event_returns_value` | an event that borrows its payload or returns an outcome | actions that return an outcome (pass 2 and later) |
| `closure_child` | a closure that returns elements | the rewrite, or list items with slots |
| `sheet_not_data` | a style that isn't a sheet slot with axis bindings, or a sheet the lowering can't read | the rewrite for computed styles. A component's own `styles` prop is accepted when every binding of an own slot applies it (`.overridden(styles.root.as_ref())`); passing `styles = …` to another component waits on #4277 |
| `generic_type`, `choice_not_enumerable` | a list prop of a type the catalog can't describe, or a choice type without `PropControl` | deriving `IdealystSchema` or `PropControl` (D-18) |
| `unknown_primitive` | a `ui!` tag the format doesn't know | the framework manifest (WP-A) |
| `animation` | an animation beyond style transitions and `presence` (D-17) | declarative animation (a later pass) |

A kind shows only what the lowering could name, so the generated part can
understate a gap. Tooltip and HoverCard keep their hover state inside a
helper object (`TooltipIntent::new`, `HoverIntent::new`), which reports
as `impure_let` ("calls the function …, which is code") instead of
`needs_signals`. The hand table carries what the kinds miss.

## Generated from the catalog

<!-- catalog gaps: begin (generated by `idealyst catalog gaps`; edit outside these markers) -->

68 of 68 components in `idea_ui` are not declarative.

| Reason kind | Components |
|---|---|
| `shape` | 59 |
| `needs_signals` | 17 |
| `closure_child` | 1 |
| `code_expression` | 30 |
| `builder_primitive` | 7 |
| `sheet_not_data` | 12 |
| `impure_let` | 67 |

#### `shape`

| Component | Module | At | Reason |
|---|---|---|---|
| Alert | `components::alert` | `Alert` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = root_style) { view(st…` |
| Autocomplete | `components::autocomplete` | `Autocomplete` | a statement other than `let` before the `ui!` call: `crate::testing::loading(move \| \| loading.get())` |
| Autocomplete | `components::autocomplete` | `Autocomplete` | a statement other than `let` before the `ui!` call: `if!multi && !initial_query.is_empty() { known_label.set((val…` |
| Avatar | `components::avatar` | `Avatar` | the body must end in one `ui!` call: `if props.src.is_static() { if props.src.get().is_some() { bu…` |
| Avatar | `components::avatar` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Breadcrumbs | `components::breadcrumbs` | `Breadcrumbs` | a statement other than `let` before the `ui!` call: `for(i, crumb) in props.items.into_iter().enumerate() { let i…` |
| Breadcrumbs | `components::breadcrumbs` | `Breadcrumbs` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = row_style) { kids } }…` |
| Button | `components::button` | `Button` | a statement other than `let` before the `ui!` call: `crate::testing::loading(move \| \| loading.get())` |
| Button | `components::button` | `Button` | a statement other than `let` before the `ui!` call: `if let Some(r) = bind_to { bound = bound.bind(r); }` |
| Button | `components::button` | `Button` | a statement other than `let` before the `ui!` call: `if use_switch { let loading_s = loading_prop.clone(); let le…` |
| Button | `components::button` | `Button` | the body must end in one `ui!` call: `bound.into_element()` |
| Button | `components::button` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Calendar | `components::calendar` | `Calendar` | the body must end in one `ui!` call: `crate::testing::tag(calendar_view(Rc::new(core)), props.test…` |
| RangeCalendar | `components::calendar` | `RangeCalendar` | the body must end in one `ui!` call: `crate::testing::tag(calendar_view(Rc::new(core)), props.test…` |
| Card | `components::card` | `Card` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut child…` |
| Card | `components::card` | `Card` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = style) { children } }…` |
| Center | `components::center` | `Center` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut child…` |
| Checkbox | `components::checkbox` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Chip | `components::chip` | `Chip` | a statement other than `let` before the `ui!` call: `children.push(label_el)` |
| Chip | `components::chip` | `Chip` | the body must end in one `ui!` call: `match on_select { Some(cb) => { with_test_id!(pressable(chil…` |
| Chip | `components::chip` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Accordion | `components::collapsible` | `Accordion` | a statement other than `let` before the `ui!` call: `if current_len < n { open_state.modify(\| v \| v.resize(n, fal…` |
| Accordion | `components::collapsible` | `Accordion` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = container_style) { fo…` |
| DateInput | `components::date_input` | `DateInput` | a statement other than `let` before the `ui!` call: `if!props.picker.get() { return field; }` |
| DateTimeInput | `components::date_input` | `DateTimeInput` | a statement other than `let` before the `ui!` call: `if!props.picker.get() { return field; }` |
| Divider | `components::divider` | `Divider` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = style) {} }, props.te…` |
| Divider | `components::divider` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Field | `components::field` | `Field` | a statement other than `let` before the `ui!` call: `if let Some(field_ref) = props.field_ref.clone() { input = i…` |
| Field | `components::field` | `Field` | a statement other than `let` before the `ui!` call: `if let Some(name) = props.accessibility_label.clone().or_els…` |
| Field | `components::field` | `Field` | a statement other than `let` before the `ui!` call: `if let Some(on_key) = props.on_key_down.clone() { input = in…` |
| Field | `components::field` | `Field` | a statement other than `let` before the `ui!` call: `if let Some(on_paste) = props.on_paste.clone() { input = inp…` |
| Field | `components::field` | `Field` | a statement other than `let` before the `ui!` call: `input = with_test_id!(input, props.test_id)` |
| Field | `components::field` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| HoverCard | `components::hover_card` | `HoverCard` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut kids)…` |
| HoverCard | `components::hover_card` | `HoverCard` | a statement other than `let` before the `ui!` call: `intent.bind_disabled()` |
| HoverCard | `components::hover_card` | `HoverCard` | the body must end in one `ui!` call: `runtime_core::fragment(vec![anchor, card])` |
| Icon | `components::icon` | `Icon` | a statement other than `let` before the `ui!` call: `if has_tone { node = node.color(move \| \| { let theme_rc = id…` |
| Icon | `components::icon` | `Icon` | a statement other than `let` before the `ui!` call: `if!props.data.is_static() { let data = props.data.clone(); n…` |
| Icon | `components::icon` | `Icon` | the body must end in one `ui!` call: `crate::testing::tag(node.into_element(), props.test_id)` |
| Icon | `components::icon` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| IconButton | `components::icon_button` | `IconButton` | a statement other than `let` before the `ui!` call: `if let Some(name) = props.label.clone().or_else(\| \| props.to…` |
| IconButton | `components::icon_button` | `IconButton` | a statement other than `let` before the `ui!` call: `if let Some(r) = props.bind_to { bound = bound.bind(r); }` |
| IconButton | `components::icon_button` | `IconButton` | a statement other than `let` before the `ui!` call: `if!props.disabled.is_static() { let disabled = props.disable…` |
| IconButton | `components::icon_button` | `IconButton` | a statement other than `let` before the `ui!` call: `match props.selected.live() { LiveValue::Static(false) => {}…` |
| IconButton | `components::icon_button` | `IconButton` | the body must end in one `ui!` call: `match props.tooltip.clone() { Some(text) => ui! { Tooltip(te…` |
| IconButton | `components::icon_button` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `if let Some(cb) = props.on_error.clone() { img = img.on_erro…` |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `if let Some(cb) = props.on_load.clone() { img = img.on_load(…` |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `if props.alt.is_static() { if let Some(alt) = props.alt.get(…` |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `if props.fetch_priority! = FetchPriority::Auto { img = img.f…` |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `if props.loading! = ImageLoading::Eager { img = img.loading(…` |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `match props.intrinsic_size.live() { LiveValue::Static(None) …` |
| Image | `components::image` | `Image` | a statement other than `let` before the `ui!` call: `match props.srcset.live() { LiveValue::Static(None) => {} Li…` |
| Image | `components::image` | `Image` | the body must end in one `ui!` call: `img.into_element()` |
| Image | `components::image` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Link | `components::link` | `Link` | a statement other than `let` before the `ui!` call: `if let Some(on_press) = props.on_press.clone() { let node = …` |
| Link | `components::link` | `Link` | a statement other than `let` before the `ui!` call: `if!props.url.is_static() { let url = props.url.clone(); node…` |
| Link | `components::link` | `Link` | the body must end in one `ui!` call: `with_test_id!(node, props.test_id).into_element()` |
| Link | `components::link` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| List | `components::list` | `List` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut items…` |
| List | `components::list` | `List` | a statement other than `let` before the `ui!` call: `for(i, item) in items.into_iter().enumerate() { if i > 0 { k…` |
| ListItem | `components::list` | `ListItem` | a statement other than `let` before the `ui!` call: `if let Some(l) = props.leading { kids.push(l); }` |
| ListItem | `components::list` | `ListItem` | a statement other than `let` before the `ui!` call: `if let Some(tr) = props.trailing { kids.push(spacer()); kids…` |
| ListItem | `components::list` | `ListItem` | a statement other than `let` before the `ui!` call: `kids.push(runtime_core::text(props.label).with_style(ListIte…` |
| ListItem | `components::list` | `ListItem` | the body must end in one `ui!` call: `match props.on_press { Some(cb) => with_test_id!(runtime_cor…` |
| Menu | `components::menu` | `Menu` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut conte…` |
| Menu | `components::menu` | `Menu` | a statement other than `let` before the `ui!` call: `if let Some(d) = on_dismiss.clone() { bound = bound.on_dismi…` |
| Menu | `components::menu` | `Menu` | a statement other than `let` before the `ui!` call: `if super::picker_sheet::SheetChoice::new(props.sheet_on_phon…` |
| Menu | `components::menu` | `Menu` | a statement other than `let` before the `ui!` call: `runtime_core::mark_overlay()` |
| Menu | `components::menu` | `Menu` | the body must end in one `ui!` call: `with_test_id!(runtime_core::view(vec![catcher, anchored]), t…` |
| MenuItem | `components::menu` | `MenuItem` | a statement other than `let` before the `ui!` call: `crate::components::menu_keys::key_row(move \| \| rect(), lit, …` |
| MenuItem | `components::menu` | `MenuItem` | a statement other than `let` before the `ui!` call: `if let Some(l) = props.leading { kids.push(l); }` |
| MenuItem | `components::menu` | `MenuItem` | a statement other than `let` before the `ui!` call: `if let Some(tr) = props.trailing { kids.push(grow()); kids.p…` |
| MenuItem | `components::menu` | `MenuItem` | a statement other than `let` before the `ui!` call: `kids.push(menu_label(props.label, &props.styles))` |
| MenuItem | `components::menu` | `MenuItem` | a statement other than `let` before the `ui!` call: `{ let rect = rect.clone(); follow_press(move \| \| rect(), lit…` |
| MenuItem | `components::menu` | `MenuItem` | the body must end in one `ui!` call: `with_test_id!(runtime_core::pressable(kids, move \|\| (on_sele…` |
| SubMenu | `components::menu` | `SubMenu` | a statement other than `let` before the `ui!` call: `{ let close = close.clone(); runtime_core::hold_on_exit(0, m…` |
| Modal | `components::modal` | `Modal` | a statement other than `let` before the `ui!` call: `runtime_core::mark_overlay()` |
| Popover | `components::popover` | `Popover` | a statement other than `let` before the `ui!` call: `crate::components::pop_in::pop_in(pop_layer)` |
| Popover | `components::popover` | `Popover` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut conte…` |
| Popover | `components::popover` | `Popover` | a statement other than `let` before the `ui!` call: `if super::picker_sheet::SheetChoice::new(props.sheet_on_phon…` |
| Popover | `components::popover` | `Popover` | a statement other than `let` before the `ui!` call: `runtime_core::hold_on_exit(0, move \| \| leaving.set(true))` |
| Popover | `components::popover` | `Popover` | a statement other than `let` before the `ui!` call: `runtime_core::mark_overlay()` |
| Popover | `components::popover` | `Popover` | the body must end in one `ui!` call: `with_test_id!(runtime_core::view(vec![catcher, anchored]), t…` |
| Progress | `components::progress` | `Progress` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = track_style) { fill }…` |
| Progress | `components::progress` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Radio | `components::radio` | `Radio` | the body must end in one `ui!` call: `radio_row(move \| \| selected.get(), label, a11y_label, props.…` |
| Radio | `components::radio` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| RadioGroup | `components::radio` | `RadioGroup` | the body must end in one `ui!` call: `crate::testing::tag(runtime_core::ui! { view(style = group_s…` |
| SegmentedControl | `components::segmented_control` | `SegmentedControl` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = track_style) { for op…` |
| Select | `components::select` | `Select` | a statement other than `let` before the `ui!` call: `if props.leading_icon.is_some() { label_style = label_style.…` |
| Skeleton | `components::skeleton` | `Skeleton` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = style) {} }, props.te…` |
| Skeleton | `components::skeleton` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Slider | `components::slider` | `Slider` | a statement other than `let` before the `ui!` call: `if leading_icon.is_none() && trailing_icon.is_none() { retur…` |
| Slider | `components::slider` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Spacer | `components::spacer` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Spinner | `components::spinner` | `Spinner` | an item declared inside the body; the body is pure `let`s and one `ui!` call |
| Spinner | `components::spinner` | `Spinner` | the body must end in one `ui!` call: `crate::testing::tag(spinner.with_style(SpinnerStyles::root()…` |
| Spinner | `components::spinner` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Stack | `components::stack` | `Stack` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut child…` |
| Surface | `components::surface` | `Surface` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut child…` |
| Switch | `components::switch` | `Switch` | a statement other than `let` before the `ui!` call: `av.bind(thumb_ref, AnimProp::TranslateX)` |
| Switch | `components::switch` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Table | `components::table` | `Table` | a `assert!` statement; the body is pure `let`s and one `ui!` call |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `crate::testing::loading(move \| \| loading.get())` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut child…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `for child in & children { table::visit_rows(child, \| row \| s…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `for meta in metas.iter().flatten() { if let Some(band) = &me…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some((greorder, _)) = &group_reorder { let mut row_i …` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some((scroller, _, body)) = port.as_ref().filter(\| _ …` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some(below) = props.cards_below { match props.virtual…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some(empty) = props.empty.filter(\| _ \| !kinds.contain…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some(layer) = &cell_override { for child in & childre…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some(reorder) = &reorder { let(mut row_i, mut body_i)…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if let Some(rows) = props.virtualized.take() { return virtua…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if plain { for child in & children { table::visit_rows(child…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if props.footer_slot.is_none() { table::visit_last_rendered_…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if props.scroll_y { let mut row_i = 0usize; for child in & c…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if regions { assert_region_rows_supported(&[("on_reorder", p…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if regions { let frozen = edges.map(\| e \| (e, model.frozen_w…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if split_head > 0 { let rest = children.split_off(split_head…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if!lead.is_empty() { let visible: Rc < Vec < RowId > > = Rc:…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `if!model.is_empty() { let last_head = kinds.iter().rposition…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `sdk_columns.extend(model.specs())` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `{ let mut head_open = true; for child in & children { let fo…` |
| Table | `components::table` | `Table` | a statement other than `let` before the `ui!` call: `{ let mut row_i = 0usize; for child in & children { table::v…` |
| Table | `components::table` | `Table` | the body must end in one `ui!` call: `crate::testing::tag(surface, props.test_id)` |
| TableCell | `components::table` | `TableCell` | a statement other than `let` before the `ui!` call: `if let LiveValue::Dynamic(f) = tone.live() { table::map_cell…` |
| TableCell | `components::table` | `TableCell` | a statement other than `let` before the `ui!` call: `if let(true, Some(on_sort)) = (sortable, props.on_sort) { le…` |
| TableCell | `components::table` | `TableCell` | the body must end in one `ui!` call: `cell` |
| TableFooter | `components::table` | `TableFooter` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut rows)…` |
| TableFooter | `components::table` | `TableFooter` | a statement other than `let` before the `ui!` call: `for row in & rows { table::visit_row_cells(row, \| cell \| { t…` |
| TableFooter | `components::table` | `TableFooter` | the body must end in one `ui!` call: `sdk_foot(SdkTableFootProps { children: rows })` |
| TableRow | `components::table` | `TableRow` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut child…` |
| TableRow | `components::table` | `TableRow` | a statement other than `let` before the `ui!` call: `for cell in & children { rows::apply_row_tone(cell, &props.t…` |
| TableRow | `components::table` | `TableRow` | a statement other than `let` before the `ui!` call: `if let Some(r) = props.bind_to { table::bind_row(&row, move …` |
| TableRow | `components::table` | `TableRow` | a statement other than `let` before the `ui!` call: `if let(Some(id), Some(first)) = (props.test_id, children.fir…` |
| TableRow | `components::table` | `TableRow` | a statement other than `let` before the `ui!` call: `table::set_row_data(&row, Rc::new(RowMeta { explicit_test_id…` |
| TableRow | `components::table` | `TableRow` | the body must end in one `ui!` call: `row` |
| TableCardItem | `components::table::cards` | `TableCardItem` | the body must end in one `ui!` call: `with_row_press(card, on_tap, model.row_menu(i))` |
| TableCardItem | `components::table::cards` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| TableCardRow | `components::table::cards` | `TableCardRow` | the body must end in one `ui!` call: `with_row_press(row, press, model.row_menu(i))` |
| TableCardRow | `components::table::cards` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| TableCards | `components::table::cards` | `TableCards` | the body must end in one `ui!` call: `table_cards(props, None)` |
| TableCards | `components::table::cards` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| ColumnResizeHandle | `components::table::columns` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| GroupToggle | `components::table::group` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| TableGroup | `components::table::group` | `TableGroup` | a statement other than `let` before the `ui!` call: `RowMeta::update(&band, \| m \| m.band = Some(BandMeta { dragga…` |
| TableGroup | `components::table::group` | `TableGroup` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut rows)…` |
| TableGroup | `components::table::group` | `TableGroup` | a statement other than `let` before the `ui!` call: `for row in & rows { RowMeta::update(row, \| m \| { if m.group.…` |
| TableGroup | `components::table::group` | `TableGroup` | a statement other than `let` before the `ui!` call: `rows.insert(0, band)` |
| TableGroup | `components::table::group` | `TableGroup` | a statement other than `let` before the `ui!` call: `table::visit_row_cells(&band, \| cell \| { table::map_cell_app…` |
| TableGroup | `components::table::group` | `TableGroup` | the body must end in one `ui!` call: `table::table_group(table::TableGroupProps { children: rows, …` |
| TablePager | `components::table::pager` | `TablePager` | a statement other than `let` before the `ui!` call: `{ let page_size = page_size.clone(); let _ = runtime_core::e…` |
| TablePager | `components::table::pager` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Tabs | `components::tabs` | `Tabs` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = host_style(fill, &sty…` |
| Tag | `components::tag` | `Tag` | the body must end in one `ui!` call: `match pill_test_id { Some(id) => ui! { view(style = root_sty…` |
| Tag | `components::tag` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if let Some(field_ref) = props.field_ref { input = input.bin…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if let Some(name) = props.accessibility_label.clone().or_els…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if let Some(on_paste) = props.on_paste.clone() { input = inp…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if let Some(p) = props.placeholder.get() { input = input.pla…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if let Some(r) = max_rows_bound { input = input.max_rows(r);…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if let Some(r) = min_rows { input = input.min_rows(r); }` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `if!matches!(props.return_key.live(), LiveValue::Static(Retur…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `input = with_test_id!(input, props.test_id)` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `input_style = if tone_is_static { input_style.raw("tone", to…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `input_style = match(props.min_height.live(), props.width.liv…` |
| Textarea | `components::textarea` | `Textarea` | a statement other than `let` before the `ui!` call: `match(props.on_key_down.clone(), props.on_submit.clone()) { …` |
| Textarea | `components::textarea` | `Textarea` | the body must end in one `ui!` call: `match hears_focus { true => ui! { view(style = group_style, …` |
| Textarea | `components::textarea` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| StandardToast | `components::toast` | `StandardToast` | a statement other than `let` before the `ui!` call: `if let Some(v) = spec.variant { values = values.set(v); }` |
| StandardToast | `components::toast` | `StandardToast` | the body must end in one `ui!` call: `crate::testing::tag(ui! { view(style = banner_style) { view(…` |
| StandardToast | `components::toast` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| ToastCard | `components::toast` | `ToastCard` | the body must end in one `ui!` call: `with_test_id!(runtime_core::view(vec![card.into_element()]),…` |
| ToastCard | `components::toast` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| ToastHost | `components::toast` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |
| Tooltip | `components::tooltip` | `Tooltip` | a statement other than `let` before the `ui!` call: `for c in props.children { ChildList::append_to(c, &mut kids)…` |
| Tooltip | `components::tooltip` | `Tooltip` | the body must end in one `ui!` call: `runtime_core::fragment(vec![anchor, bubble])` |
| Typography | `components::typography` | `Typography` | the body must end in one `ui!` call: `match heading_level { Some(level) => styled.a11y_heading_lev…` |
| Typography | `components::typography` | `props` | an explicit props struct; declare the props as fn parameters (inline props) |

#### `needs_signals`

| Component | Module | At | Reason |
|---|---|---|---|
| Autocomplete | `components::autocomplete` | `cursor_engaged` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `filtered` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `highlight` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `known_label` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `open` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `query` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `sheet_mode` | local state: needs pass-2 declarative signals |
| Autocomplete | `components::autocomplete` | `show_clear` | local state: needs pass-2 declarative signals |
| Calendar | `components::calendar` | `Calendar` | `effect!`: needs pass-2 declarative signals |
| Calendar | `components::calendar` | `visible` | local state: needs pass-2 declarative signals |
| RangeCalendar | `components::calendar` | `RangeCalendar` | `effect!`: needs pass-2 declarative signals |
| RangeCalendar | `components::calendar` | `pending` | local state: needs pass-2 declarative signals |
| RangeCalendar | `components::calendar` | `visible` | local state: needs pass-2 declarative signals |
| DateInput | `components::date_input` | `open` | local state: needs pass-2 declarative signals |
| DateTimeInput | `components::date_input` | `DateTimeInput` | `effect!`: needs pass-2 declarative signals |
| DateTimeInput | `components::date_input` | `date_part` | local state: needs pass-2 declarative signals |
| DateTimeInput | `components::date_input` | `open` | local state: needs pass-2 declarative signals |
| DateTimeInput | `components::date_input` | `time_part` | local state: needs pass-2 declarative signals |
| DatePicker | `components::date_picker` | `open` | local state: needs pass-2 declarative signals |
| DateRangePicker | `components::date_picker` | `open` | local state: needs pass-2 declarative signals |
| DateTimePicker | `components::date_picker` | `DateTimePicker` | `effect!`: needs pass-2 declarative signals |
| DateTimePicker | `components::date_picker` | `date_part` | local state: needs pass-2 declarative signals |
| DateTimePicker | `components::date_picker` | `open` | local state: needs pass-2 declarative signals |
| DateTimePicker | `components::date_picker` | `time_part` | local state: needs pass-2 declarative signals |
| Field | `components::field` | `focused` | local state: needs pass-2 declarative signals |
| MenuItem | `components::menu` | `lit` | local state: needs pass-2 declarative signals |
| SubMenu | `components::menu` | `dragged_over` | local state: needs pass-2 declarative signals |
| SubMenu | `components::menu` | `flyout_over` | local state: needs pass-2 declarative signals |
| SubMenu | `components::menu` | `key_lit` | local state: needs pass-2 declarative signals |
| SubMenu | `components::menu` | `open` | local state: needs pass-2 declarative signals |
| Popover | `components::popover` | `leaving` | local state: needs pass-2 declarative signals |
| Select | `components::select` | `open` | local state: needs pass-2 declarative signals |
| Select | `components::select` | `sheet_open` | local state: needs pass-2 declarative signals |
| Switch | `components::switch` | `Switch` | `effect!`: needs pass-2 declarative signals |
| ColumnResizeHandle | `components::table::columns` | `in_drag` | local state: needs pass-2 declarative signals |
| TablePager | `components::table::pager` | `size_text` | local state: needs pass-2 declarative signals |
| TablePager | `components::table::pager` | `tail` | `rx!`: needs pass-2 declarative signals |
| Textarea | `components::textarea` | `group_focused` | local state: needs pass-2 declarative signals |

#### `closure_child`

| Component | Module | At | Reason |
|---|---|---|---|
| ToastCard | `components::toast` | `surface` | a closure that returns elements; write the elements in the `ui!` body |

#### `code_expression`

| Component | Module | At | Reason |
|---|---|---|---|
| Autocomplete | `components::autocomplete` | `child` | the Rust expression `build_panel()` as a child |
| Autocomplete | `components::autocomplete` | `child` | the Rust expression `{ build_sheet() }` as a child |
| Autocomplete | `components::autocomplete` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `trailing` | a `let` holding elements; place them in the `ui!` body |
| Autocomplete | `components::autocomplete` | `wrapper` | `wrapper` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Center | `components::center` | `children` | `children` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Checkbox | `components::checkbox` | `glyph` | a `let` holding elements; place them in the `ui!` body |
| Chip | `components::chip` | `label_el` | a `let` holding elements; place them in the `ui!` body |
| Collapsible | `components::collapsible` | `body` | `body` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Collapsible | `components::collapsible` | `header` | `header` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| DateInput | `components::date_input` | `field` | a `let` holding elements; place them in the `ui!` body |
| DateInput | `components::date_input` | `popup` | a `let` holding elements; place them in the `ui!` body |
| DateTimeInput | `components::date_input` | `field` | a `let` holding elements; place them in the `ui!` body |
| DateTimeInput | `components::date_input` | `popup` | a `let` holding elements; place them in the `ui!` body |
| DatePicker | `components::date_picker` | `child` | the Rust expression `build_popup()` as a child |
| DatePicker | `components::date_picker` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `trigger` | `trigger` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| DateRangePicker | `components::date_picker` | `child` | the Rust expression `build_popup()` as a child |
| DateRangePicker | `components::date_picker` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `trigger` | `trigger` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| DateTimePicker | `components::date_picker` | `child` | the Rust expression `build_popup()` as a child |
| DateTimePicker | `components::date_picker` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `trigger` | `trigger` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Field | `components::field` | `field_box` | `field_box` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Field | `components::field` | `help_node` | `help_node` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Field | `components::field` | `label_node` | `label_node` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| HoverCard | `components::hover_card` | `card` | a `let` holding elements; place them in the `ui!` body |
| List | `components::list` | `kids` | `kids` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| MenuLabel | `components::menu` | `text` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| SubMenu | `components::menu` | `child` | the Rust expression `build_flyout()` as a child |
| SubMenu | `components::menu` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| SubMenu | `components::menu` | `trigger` | `trigger` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Select | `components::select` | `child` | the Rust expression `{ build_sheet() }` as a child |
| Select | `components::select` | `child` | the Rust expression `{ menu_build(test_id, value, options, menu_on_change.clone()…` as a child |
| Select | `components::select` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `trigger` | `trigger` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Slider | `components::slider` | `child` | the Rust expression `mk_icon(d)` as a child |
| Slider | `components::slider` | `slider` | `slider` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Stack | `components::stack` | `children` | `children` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| Surface | `components::surface` | `children` | `children` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| TableCardItem | `components::table::cards` | `card` | a `let` holding elements; place them in the `ui!` body |
| TableCardRow | `components::table::cards` | `row` | a `let` holding elements; place them in the `ui!` body |
| ColumnResizeHandle | `components::table::columns` | `view` | a builder method chained on a node (`. on_touch (touch)`) |
| GroupToggle | `components::table::group` | `child` | the Rust expression `{ toggle_button(collapsed, false, &collapse) }` as a child |
| GroupToggle | `components::table::group` | `child` | the Rust expression `{ toggle_button(collapsed, true, &expand) }` as a child |
| GroupToggle | `components::table::group` | `if` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `band` | a `let` holding elements; place them in the `ui!` body |
| TablePager | `components::table::pager` | `Select.on_change` | the handler calls the method `.clone()`, which is code; a handler is an event (`remove`), a call (`change(checked.not())`, `save(id)`, `navigate("route")`, `open_url(url)`) or a list of these |
| TablePager | `components::table::pager` | `Select.options` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `Typography.content` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `if` | calls the function `picker_matters`, which is code |
| TablePager | `components::table::pager` | `match` | calls the function `pages_key`, which is code |
| TablePager | `components::table::pager` | `match` | the arm pattern `Some((pages, current, size))`; arms name one choice key each, or `_` |
| Tabs | `components::tabs` | `strip` | a `let` holding elements; place them in the `ui!` body |
| Tag | `components::tag` | `label_el` | a `let` holding elements; place them in the `ui!` body |
| TimeInput | `components::time_input` | `Field.error` | `wiring.error`: only a loop item's field can be read, or in a handler its payload's |
| TimeInput | `components::time_input` | `Field.help` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TimeInput | `components::time_input` | `Field.label` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TimeInput | `components::time_input` | `Field.on_change` | the handler `wiring.on_change`; a handler is an event (`remove`), a call (`change(checked.not())`, `save(id)`, `navigate("route")`, `open_url(url)`) or a list of these. an `on_` prop is read as an event's handler, so a data prop can't be named that way: rename it |
| TimeInput | `components::time_input` | `Field.on_focus_change` | `wiring.on_focus_change`: only a loop item's field can be read, or in a handler its payload's |
| TimeInput | `components::time_input` | `Field.on_key_down` | the handler `wiring.on_key_down`; a handler is an event (`remove`), a call (`change(checked.not())`, `save(id)`, `navigate("route")`, `open_url(url)`) or a list of these. an `on_` prop is read as an event's handler, so a data prop can't be named that way: rename it |
| TimeInput | `components::time_input` | `Field.size` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TimeInput | `components::time_input` | `Field.test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| TimeInput | `components::time_input` | `Field.value` | `wiring.text`: only a loop item's field can be read, or in a handler its payload's |
| TimeInput | `components::time_input` | `Field.width` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `positioner` | `positioner` as a child is a value, not a node; put text in a `text` node and elements in a slot prop |
| ToastHost | `components::toast` | `stack` | a `let` holding elements; place them in the `ui!` body |
| Tooltip | `components::tooltip` | `bubble` | a `let` holding elements; place them in the `ui!` body |

#### `builder_primitive`

| Component | Module | At | Reason |
|---|---|---|---|
| Checkbox | `components::checkbox` | `Checkbox` | builds primitives with builder calls; write the body as one `ui!` call |
| DateInput | `components::date_input` | `DateInput` | builds primitives with builder calls; write the body as one `ui!` call |
| DateTimeInput | `components::date_input` | `DateTimeInput` | builds primitives with builder calls; write the body as one `ui!` call |
| Grid | `components::grid` | `Grid` | builds primitives with builder calls; write the body as one `ui!` call |
| Modal | `components::modal` | `Modal` | builds primitives with builder calls; write the body as one `ui!` call |
| Pagination | `components::pagination` | `Pagination` | builds primitives with builder calls; write the body as one `ui!` call |
| Switch | `components::switch` | `Switch` | builds primitives with builder calls; write the body as one `ui!` call |

#### `sheet_not_data`

| Component | Module | At | Reason |
|---|---|---|---|
| Center | `components::center` | `view.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| Collapsible | `components::collapsible` | `view.style` | the style `container` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| Field | `components::field` | `view.style` | the style `group_style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| List | `components::list` | `view.style` | the style `root_style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| MenuLabel | `components::menu` | `text.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| MenuSeparator | `components::menu` | `view.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| Slider | `components::slider` | `view.style` | the style `row_style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| Spacer | `components::spacer` | `view.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| Stack | `components::stack` | `view.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| Surface | `components::surface` | `view.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| ColumnResizeHandle | `components::table::columns` | `view.style` | the style `style` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| TablePager | `components::table::pager` | `Select.styles` | the caller's side of `styles`, which has no lowering yet: a definition writes it as `"restyle"` on the node, and Rust's `styles = SelectSlotStyles::default()…` isn't read into that. Give `Select` a prop that selects an axis instead |
| TablePager | `components::table::pager` | `view.style` | the style `bar` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |
| TablePager | `components::table::pager` | `view.style` | the style `group()` is not a sheet slot with axis bindings (`Styles::slot().set(value)`) |

#### `impure_let`

| Component | Module | At | Reason |
|---|---|---|---|
| Alert | `components::alert` | `action_node` | `props.action`: only a loop item's field can be read, or in a handler its payload's |
| Alert | `components::alert` | `body_node` | calls the function `crate::components::optional_reactive_text`, which is code |
| Alert | `components::alert` | `close_node` | `match props.close { AlertClose::None => None, AlertClose::Button(on_press) => { let glyph_values = values.clone(); let glyph_styles = styles.clone(); let glyph = pill_icon(CLEAR_GLYPH, &(Rc::new(move \| \| AlertStyles::glyph().values(&glyph_values).overridden(glyph_styles.glyph.as_ref())) as Rc < dyn Fn() -> _ >),); Some(runtime_core::pressable(vec![glyph], move \| \| (on_press)()).with_style(AlertStyles::close().values(&values).overridden(styles.close.as_ref())).into_element(),) } AlertClose::Custom(el) => Some(el), }` is code the format has no form for |
| Alert | `components::alert` | `content_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Alert | `components::alert` | `icon_node` | `{ let values = values.clone(); let styles = styles.clone(); leading_icon(props.icon, &props.tone, Rc::new(move \| \| AlertStyles::icon().values(&values).overridden(styles.icon.as_ref())),) }` is code the format has no form for |
| Alert | `components::alert` | `main_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Alert | `components::alert` | `root_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Alert | `components::alert` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Alert | `components::alert` | `title` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Alert | `components::alert` | `title_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Alert | `components::alert` | `values` | calls the function `with_tone`, which is code |
| Autocomplete | `components::autocomplete` | `(sheet_header_slot, sheet_footer_slot)` | a `let` pattern other than a plain name |
| Autocomplete | `components::autocomplete` | `_sync` | calls the function `on_defer`, which is code |
| Autocomplete | `components::autocomplete` | `_sync_options` | calls the function `on_defer`, which is code |
| Autocomplete | `components::autocomplete` | `blur_commit_typed` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `blur_revert` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `build_panel` | a closure computing a value; pass the value, or a prop |
| Autocomplete | `components::autocomplete` | `build_rows` | a closure computing a value; pass the value, or a prop |
| Autocomplete | `components::autocomplete` | `build_sheet` | a closure computing a value; pass the value, or a prop |
| Autocomplete | `components::autocomplete` | `chevron` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `chevron_glyph` | calls the function `rotating_chevron`, which is code |
| Autocomplete | `components::autocomplete` | `clear` | calls the function `clear_action`, which is code |
| Autocomplete | `components::autocomplete` | `clear_styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `clearable` | `props.clearable`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `client_filter` | `props.filter`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `commit` | `{ let on_change = on_change.clone(); let on_selection_change = on_selection_change.clone(); Rc::new(move \| id: &str \| { let Some(o) = options.peek().iter().find(\| o \| o.id == id).cloned() else { return }; let Some(sel) = selection else { (on_change)(o.id.clone()); known_label.set((o.id.clone(), o.label.get())); query.set(o.label.get()); open.set(false); return; }; let next = toggled(&sel.get(), &o.id); sel.set(next.clone()); if let Some(cb) = &on_selection_change { (cb)(next); } }) }` is code the format has no form for |
| Autocomplete | `components::autocomplete` | `commit_typed` | `{ let on_change = on_change.clone(); Rc::new(move \| \| { let typed = query.peek().clone(); if typed == label_of(&value.peek()) { return; } let id = options.peek().iter().find(\| o \| o.label.get() == typed).map(\| o \| o.id.clone()).unwrap_or_else(\| \| typed.clone()); known_label.set((id.clone(), typed)); (on_change)(id); }) }` is code the format has no form for |
| Autocomplete | `components::autocomplete` | `cursor_id` | a closure computing a value; pass the value, or a prop |
| Autocomplete | `components::autocomplete` | `dismiss_commit_typed` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `dismiss_revert` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `empty_style` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `empty_text` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `field_type` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `footer_slot` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `free_text` | `props.allow_free_text`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `header_slot` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `in_sheet` | calls the function `Rc::new`, which is code |
| Autocomplete | `components::autocomplete` | `initial_query` | calls the function `String::new`, which is code |
| Autocomplete | `components::autocomplete` | `initial_query` | calls the function `label_of`, which is code |
| Autocomplete | `components::autocomplete` | `input` | calls the method `.autofocus()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `input` | calls the method `.on_key_down()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `input` | the macro `with_test_id!` is code |
| Autocomplete | `components::autocomplete` | `input_node` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `input_ref` | calls the function `Ref::new`, which is code |
| Autocomplete | `components::autocomplete` | `input_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `key_commit` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `key_commit_typed` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `key_revert` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `label_of` | a closure computing a value; pass the value, or a prop |
| Autocomplete | `components::autocomplete` | `loading` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `loading_text` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `max_width` | `props.max_width`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `menu_commit` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `menu_revert` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| Autocomplete | `components::autocomplete` | `on_query` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `on_selection_change` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `on_type` | calls the function `Rc::new`, which is code |
| Autocomplete | `components::autocomplete` | `open_menu` | calls the function `Rc::new`, which is code |
| Autocomplete | `components::autocomplete` | `options` | calls the function `live_options`, which is code |
| Autocomplete | `components::autocomplete` | `panel_revert` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `panel_rows` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `placeholder` | `match selection { None => props.placeholder.clone(), Some(sel) => { let base = props.placeholder.clone(); Reactive::derive(move \| \| selection_summary(&sel.get(), &options.get(), base.get())) } }` is code the format has no form for |
| Autocomplete | `components::autocomplete` | `revert` | calls the function `Rc::new`, which is code |
| Autocomplete | `components::autocomplete` | `selection` | `props.selection`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `sheet_choice` | calls the function `super::picker_sheet::SheetChoice::new`, which is code |
| Autocomplete | `components::autocomplete` | `sheet_dismiss` | calls the function `Rc::new`, which is code |
| Autocomplete | `components::autocomplete` | `sheet_placeholder` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `sheet_size` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `size` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `slot_in_sheet` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `slot_revert` | `{ let in_sheet = slot_in_sheet; let revert = menu_revert.clone(); Rc::new(move \| \| { sheet_mode.set(false); in_sheet.set(false); (revert)(); }) }` is code the format has no form for |
| Autocomplete | `components::autocomplete` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `trailing_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Autocomplete | `components::autocomplete` | `wrapper` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Autocomplete | `components::autocomplete` | `wrapper_ref` | calls the function `Ref::new`, which is code |
| Avatar | `components::avatar` | `build_image` | `{ let src = props.src.clone(); let container_style = container_style.clone(); let image_style = image_style.clone(); move \| \| { let source = src.get().expect("when(src.is_some) image branch"); let img = image_from(source).with_style(image_style()).into_element(); crate::testing::tag(ui! { view(style = container_style()) { img } }, test_id) } }` is code the format has no form for |
| Avatar | `components::avatar` | `build_initials` | `{ let container_style = container_style.clone(); let text_style = text_style.clone(); let initials = initials.clone(); move \| \| { let initials = initials.clone(); crate::testing::tag(ui! { view(style = container_style()) { text(style = text_style()) { initials } } }, test_id) } }` is code the format has no form for |
| Avatar | `components::avatar` | `container_style` | `{ let values = values.clone(); let styles = styles.clone(); move \| \| AvatarStyles::root().values(&values).overridden(styles.root.as_ref()) }` is code the format has no form for |
| Avatar | `components::avatar` | `image_style` | `{ let styles = styles.clone(); move \| \| AvatarStyles::image().values(&values).overridden(styles.image.as_ref()) }` is code the format has no form for |
| Avatar | `components::avatar` | `initials` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Avatar | `components::avatar` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Avatar | `components::avatar` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Avatar | `components::avatar` | `text_style` | `{ let values = values.clone(); let styles = styles.clone(); move \| \| AvatarStyles::initials().values(&values).overridden(styles.initials.as_ref()) }` is code the format has no form for |
| Avatar | `components::avatar` | `values` | calls the function `with_tone`, which is code |
| Breadcrumbs | `components::breadcrumbs` | `current_role` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Breadcrumbs | `components::breadcrumbs` | `mut kids` | a `let` pattern other than a plain name |
| Breadcrumbs | `components::breadcrumbs` | `n` | calls the method `.len()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Breadcrumbs | `components::breadcrumbs` | `row_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Breadcrumbs | `components::breadcrumbs` | `sep` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Breadcrumbs | `components::breadcrumbs` | `sep_icon` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `bind_to` | `props.bind_to`: only a loop item's field can be read, or in a handler its payload's |
| Button | `components::button` | `block_prop` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `bound` | `let mut`: a mutable binding is local state |
| Button | `components::button` | `build_pressable` | `{ let label = label.clone(); let on_click = on_click.clone(); let make_style = make_style.clone(); let leading_icon = leading_icon.clone(); let trailing_icon = trailing_icon.clone(); let values = values.clone(); let styles = styles.clone(); let test_id = props.test_id; let activation = props.activation; let accessibility_label = props.accessibility_label.clone(); move \| loading: bool, has_lead: bool, has_trail: bool, disabled: bool, block: bool \| { let row_layout = has_lead \|\| has_trail \|\| loading; let inert = disabled \|\| loading; let resolve_fg = { let make_style = make_style.clone(); let styles = styles.clone(); move \| \| { let app = make_style(row_layout, block, disabled).overridden(styles.root.as_ref()).into_style_application(); if app.attaches_preminted() { None } else { resolve_style(&app).color.clone() } } }; let fg = runtime_core::untrack(&resolve_fg); let icon_color_ovr = styles.icon.as_ref().and_then(\| o \| o.resolve(&VariantSet::default()).color.clone()); let icon_node = \| slot: &Reactive < Option < IconData > > \| -> Element { let mut el = icon(slot.get().expect("icon slot is Some in this arm")).with_style(ButtonStyles::icon().values(&values).overridden(styles.icon.as_ref())); if!slot.is_static() { let slot = slot.clone(); el = el.data(move \| \| slot.get().unwrap_or(EMPTY_ICON_DATA)); } if let Some(oc) = icon_color_ovr.clone() { return el.color(move \| \| oc.resolve()).into_element(); } match fg.clone() { Some(_) if style_is_reactive => { let resolve_fg = resolve_fg.clone(); el.color(move \| \| { resolve_fg().map(\| c \| c.resolve()).unwrap_or_else(\| \| Color("#000000".into())) }).into_element() } Some(c) => el.color(move \| \| c.resolve()).into_element(), None => el.into_element(), } }; let mut children: Vec < Element > = Vec::with_capacity(3); if loading { let ai = activity_indicator().size(ActivityIndicatorSize::Small); children.push(match fg.clone() { Some(c) => ai.color(c.resolve()).into_element(), None => ai.into_element(), }); } else if has_lead { children.push(icon_node(&leading_icon)); } let label_style = ButtonStyles::label().values(&values).overridden(styles.label.as_ref()); children.push(text(label.clone()).with_style(label_style).into_element()); if has_trail { children.push(icon_node(&trailing_icon)); } let on_click_for_p = on_click.clone(); let mut bound = runtime_core::pressable(children, move \| \| (on_click_for_p)()).activation(activation).with_style(make_style(row_layout, block, disabled).overridden(styles.root.as_ref())); if inert { bound = bound.disabled(true); } if let Some(name) = accessibility_label.clone() { bound = bound.a11y_label(name); } with_test_id!(bound, test_id) } }` is code the format has no form for |
| Button | `components::button` | `disabled_prop` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `label` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `leading_icon` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `loading` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `loading_prop` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `make_style` | `{ let values = values.clone(); move \| row_layout: bool, block: bool, disabled: bool \| { ButtonStyles::root().values(&values).set(if row_layout { ButtonLayout::Row } else { ButtonLayout::Column }).set(ButtonBlock::from(block)).set(ButtonDimmed::from(disabled)) } }` is code the format has no form for |
| Button | `components::button` | `on_click` | `{ let anchor = runtime_core::ScopeAlive::current(); let inner = props.on_click.clone(); Rc::new(move \| \| anchor.run_within(\| \| inner())) }` is code the format has no form for |
| Button | `components::button` | `structure_is_reactive` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `style_is_reactive` | calls the method `.is_reactive()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `tone` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `trailing_icon` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Button | `components::button` | `use_switch` | `structure_is_reactive && bind_to.is_none()` on plain values is plain Rust: write `structure_is_reactive && (!bind_to.is_some())` |
| Button | `components::button` | `values` | `{ let tone = tone.clone(); let v = ButtonStyles::values().set(props.variant.clone()).set(props.size.clone()).set(props.shape.clone()); match tone.live() { LiveValue::Static(t) => v.raw("tone", t.key()), live => v.raw_with("tone", move \| \| live.get().key()), } }` is code the format has no form for |
| Calendar | `components::calendar` | `core` | `CalendarCore { visible, min: props.min.clone(), max: props.max.clone(), is_date_disabled: props.is_date_disabled.clone(), first_weekday: props.first_weekday.get(), labels: props.labels.clone().unwrap_or_else(\| \| crate::labels::ui_labels().date.clone()), sel_of: Rc::new(move \| d \| { if value.get() == Some(d) { DaySel::On } else { DaySel::Off } }), on_pick: props.on_change.clone(), framed: props.framed.get(), styles: props.styles.clone(), }` is code the format has no form for |
| Calendar | `components::calendar` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| RangeCalendar | `components::calendar` | `core` | `CalendarCore { visible, min: props.min.clone(), max: props.max.clone(), is_date_disabled: props.is_date_disabled.clone(), first_weekday: props.first_weekday.get(), labels: props.labels.clone().unwrap_or_else(\| \| crate::labels::ui_labels().date.clone()), sel_of: Rc::new(move \| d \| { if let Some(s) = pending.get() { return if d == s { DaySel::On } else { DaySel::Off }; } match value.get() { Some((a, b)) if d == a \|\| d == b => DaySel::On, Some((a, b)) if a < d && d < b => DaySel::Mid, _ => DaySel::Off, } }), on_pick: Rc::new(move \| d \| match pending.peek() { None => pending.set(Some(d)), Some(s) => { pending.set(None); let(lo, hi) = if d < s { (d, s) } else { (s, d) }; (on_change)(lo, hi); } }), framed: props.framed.get(), styles: props.styles.clone(), }` is code the format has no form for |
| RangeCalendar | `components::calendar` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| RangeCalendar | `components::calendar` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Card | `components::card` | `mut children` | a `let` pattern other than a plain name |
| Card | `components::card` | `style` | `match props.tone.live() { LiveValue::Static(None) => style, LiveValue::Static(t) => style.inline(tint(t)), live => style.inline_with(move \| \| tint(live.get())), }` is code the format has no form for |
| Card | `components::card` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Card | `components::card` | `style` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Center | `components::center` | `mut children` | a `let` pattern other than a plain name |
| Center | `components::center` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `Some(label)` | a `let` pattern other than a plain name |
| Checkbox | `components::checkbox` | `box_el` | `match props.accessibility_label.clone().or_else(\| \| props.label.get()) { Some(text) => box_el.a11y_label(text), None => box_el, }` is code the format has no form for |
| Checkbox | `components::checkbox` | `box_el` | `match props.disabled.live() { LiveValue::Static(false) => box_el, LiveValue::Static(true) => box_el.disabled(true), live => box_el.disabled(move \| \| live.get()), }` is code the format has no form for |
| Checkbox | `components::checkbox` | `box_el` | calls the method `.a11y_state()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `box_el` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `box_el` | the macro `with_test_id!` is code |
| Checkbox | `components::checkbox` | `box_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `box_toggle` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `icon_data` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `label_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `mark` | `{ let values = values.clone(); let styles = styles.clone(); move \| \| -> Element { match icon_data.get() { Some(data) => { let slot = \| \| CheckboxStyles::mark_icon().values(&values).overridden(styles.mark_icon.as_ref()); checkmark_icon(data, slot(), slot()) } None => runtime_core::text(CHECK_GLYPH).with_style(CheckboxStyles::mark().values(&values).overridden(styles.mark.as_ref())).into_element(), } } }` is code the format has no form for |
| Checkbox | `components::checkbox` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `row_tap` | calls the function `tap`, which is code |
| Checkbox | `components::checkbox` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `toggle` | calls the function `Rc::new`, which is code |
| Checkbox | `components::checkbox` | `toggle_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Checkbox | `components::checkbox` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Checkbox | `components::checkbox` | `values` | calls the function `with_tone`, which is code |
| Chip | `components::chip` | `children` | `let mut`: a mutable binding is local state |
| Chip | `components::chip` | `label` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Chip | `components::chip` | `label_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Chip | `components::chip` | `on_select` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Chip | `components::chip` | `shown_variant` | `{ let selected = props.selected.clone(); let variant = props.variant.clone(); match(selected.live(), variant.live()) { (LiveValue::Static(sel), LiveValue::Static(v)) => { Reactive::Static(if sel { v } else { ChipVariant::Ghost }) }(sel, v) => Reactive::Dynamic(std::rc::Rc::new(move \| \| if sel.get() { v.get() } else { ChipVariant::Ghost })), } }` is code the format has no form for |
| Chip | `components::chip` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Chip | `components::chip` | `values` | calls the function `crate::components::tone_slots::with_tone`, which is code |
| Chip | `components::chip` | `values` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `container_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `current_len` | calls the method `.len()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `duration_ms` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `expand` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `item_styles` | calls the function `CollapsibleSlotStyles::default`, which is code |
| Accordion | `components::collapsible` | `items` | calls the method `.enumerate()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `look` | calls the function `CollapsibleLook::from`, which is code |
| Accordion | `components::collapsible` | `n` | calls the method `.len()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Accordion | `components::collapsible` | `on_change` | `props.on_change`: only a loop item's field can be read, or in a handler its payload's |
| Accordion | `components::collapsible` | `open_state` | `props.open`: only a loop item's field can be read, or in a handler its payload's |
| Accordion | `components::collapsible` | `render_item` | a closure computing a value; pass the value, or a prop |
| Accordion | `components::collapsible` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Accordion | `components::collapsible` | `transition` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Collapsible | `components::collapsible` | `body` | calls the function `collapsible_body`, which is code |
| Collapsible | `components::collapsible` | `container` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Collapsible | `components::collapsible` | `header` | calls the function `collapsible_header`, which is code |
| Collapsible | `components::collapsible` | `look` | calls the function `CollapsibleLook::from`, which is code |
| Collapsible | `components::collapsible` | `styles` | `props.styles`: only a loop item's field can be read, or in a handler its payload's |
| Collapsible | `components::collapsible` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| DateInput | `components::date_input` | `anchor_ref` | calls the function `Ref::new`, which is code |
| DateInput | `components::date_input` | `build_popup` | a closure computing a value; pass the value, or a prop |
| DateInput | `components::date_input` | `first_weekday` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `format` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `is_date_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `labels` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `max` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `min` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `names` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateInput | `components::date_input` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| DateInput | `components::date_input` | `placeholder` | `match props.placeholder.live() { LiveValue::Static(None) => Reactive::Static(Some(format)), _ => props.placeholder, }` is code the format has no form for |
| DateInput | `components::date_input` | `sheet_on_phone` | `props.sheet_on_phone`: only a loop item's field can be read, or in a handler its payload's |
| DateInput | `components::date_input` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| DateInput | `components::date_input` | `trailing` | calls the function `trailing_adornments`, which is code |
| DateInput | `components::date_input` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| DateInput | `components::date_input` | `wiring` | calls the function `typed_field_wiring`, which is code |
| DateTimeInput | `components::date_input` | `anchor_ref` | calls the function `Ref::new`, which is code |
| DateTimeInput | `components::date_input` | `build_popup` | a closure computing a value; pass the value, or a prop |
| DateTimeInput | `components::date_input` | `default_time` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `first_weekday` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `format` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `is_date_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `labels` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `max` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `min` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `names` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| DateTimeInput | `components::date_input` | `placeholder` | `match props.placeholder.live() { LiveValue::Static(None) => Reactive::Static(Some(format)), _ => props.placeholder, }` is code the format has no form for |
| DateTimeInput | `components::date_input` | `sheet_on_phone` | `props.sheet_on_phone`: only a loop item's field can be read, or in a handler its payload's |
| DateTimeInput | `components::date_input` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| DateTimeInput | `components::date_input` | `time_format` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimeInput | `components::date_input` | `trailing` | calls the function `trailing_adornments`, which is code |
| DateTimeInput | `components::date_input` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| DateTimeInput | `components::date_input` | `wiring` | calls the function `typed_field_wiring`, which is code |
| DatePicker | `components::date_picker` | `build_popup` | a closure computing a value; pass the value, or a prop |
| DatePicker | `components::date_picker` | `clearable` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `first_weekday` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `fmt` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `is_date_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `label_source` | a closure computing a value; pass the value, or a prop |
| DatePicker | `components::date_picker` | `labels` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `max` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `min` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `names` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| DatePicker | `components::date_picker` | `placeholder` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DatePicker | `components::date_picker` | `sheet_on_phone` | `props.sheet_on_phone`: only a loop item's field can be read, or in a handler its payload's |
| DatePicker | `components::date_picker` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| DatePicker | `components::date_picker` | `trigger` | calls the function `picker_trigger`, which is code |
| DatePicker | `components::date_picker` | `trigger_ref` | calls the function `Ref::new`, which is code |
| DatePicker | `components::date_picker` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| DateRangePicker | `components::date_picker` | `build_popup` | a closure computing a value; pass the value, or a prop |
| DateRangePicker | `components::date_picker` | `clearable` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `first_weekday` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `fmt` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `is_date_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `label_source` | a closure computing a value; pass the value, or a prop |
| DateRangePicker | `components::date_picker` | `labels` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `max` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `min` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `names` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| DateRangePicker | `components::date_picker` | `placeholder` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateRangePicker | `components::date_picker` | `sheet_on_phone` | `props.sheet_on_phone`: only a loop item's field can be read, or in a handler its payload's |
| DateRangePicker | `components::date_picker` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| DateRangePicker | `components::date_picker` | `trigger` | calls the function `picker_trigger`, which is code |
| DateRangePicker | `components::date_picker` | `trigger_ref` | calls the function `Ref::new`, which is code |
| DateRangePicker | `components::date_picker` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| DateTimePicker | `components::date_picker` | `build_popup` | a closure computing a value; pass the value, or a prop |
| DateTimePicker | `components::date_picker` | `clearable` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `default_time` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `first_weekday` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `fmt` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `is_date_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `label_source` | a closure computing a value; pass the value, or a prop |
| DateTimePicker | `components::date_picker` | `labels` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `max` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `min` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `names` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| DateTimePicker | `components::date_picker` | `placeholder` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `sheet_on_phone` | `props.sheet_on_phone`: only a loop item's field can be read, or in a handler its payload's |
| DateTimePicker | `components::date_picker` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| DateTimePicker | `components::date_picker` | `time_format` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| DateTimePicker | `components::date_picker` | `trigger` | calls the function `picker_trigger`, which is code |
| DateTimePicker | `components::date_picker` | `trigger_ref` | calls the function `Ref::new`, which is code |
| DateTimePicker | `components::date_picker` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Divider | `components::divider` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `error` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `field_box` | an `if` branch that is not one value |
| Field | `components::field` | `field_box` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `group_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `help_combined` | `match(props.error.live(), props.help.live()) { (LiveValue::Static(e), LiveValue::Static(h)) => Reactive::Static(e.or(h)), (e, h) => Reactive::Dynamic(Rc::new(move \| \| e.get().or_else(\| \| h.get()))), }` is code the format has no form for |
| Field | `components::field` | `help_node` | calls the function `crate::components::optional_reactive_text`, which is code |
| Field | `components::field` | `help_style` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `help_style` | calls the method `.raw()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `help_style` | calls the method `.raw_with()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `input` | `let mut`: a mutable binding is local state |
| Field | `components::field` | `input` | `match props.disabled.live() { LiveValue::Static(false) => input, LiveValue::Static(true) => input.disabled(true), live => input.disabled(move \| \| live.get()), }` is code the format has no form for |
| Field | `components::field` | `input` | calls the method `.on_focus()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `label_node` | calls the function `crate::components::field_label_line`, which is code |
| Field | `components::field` | `leading` | calls the function `shown_adornment`, which is code |
| Field | `components::field` | `make_input_style` | `{ let values = values.clone(); let styles = styles.clone(); let min_height = props.min_height.clone(); let width = props.width.clone(); let tone_key_for = tone_key_for.clone(); let text_align = props.text_align.clone(); move \| focused: Signal < bool > \| -> runtime_core::SlotStyle < FieldStyles > { let mut style = FieldStyles::input().values(&values).set(text_align.clone()).raw_with("tone", tone_key_for.clone()).set(derived(move \| \| FieldRing::from(focused.get()))); let dims = \| mh: Option < f32 >, w: Option < f32 > \| StyleRules { min_height: mh.map(\| h \| Tokenized::Literal(Length::Px(h))), width: w.map(\| w \| Tokenized::Literal(Length::Px(w))),..Default::default() }; if let(LiveValue::Static(mh), LiveValue::Static(w)) = (&min_height.live(), &width.live()) { if mh.is_some() \|\| w.is_some() { style = style.inline(dims(*mh, *w)); } } else { let(mh, w) = (min_height.clone(), width.clone()); style = style.inline_with(move \| \| dims(mh.get(), w.get())); } style.overridden(styles.input.as_ref()) } }` is code the format has no form for |
| Field | `components::field` | `notify_focus` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `secure` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `size` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Field | `components::field` | `tone_key_for` | `{ let tone = props.tone.clone(); let error = error.clone(); move \| \| field_tone_key(tone.get(), error.get().is_some()) }` is code the format has no form for |
| Field | `components::field` | `trailing` | calls the function `shown_adornment`, which is code |
| Field | `components::field` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Field | `components::field` | `values` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Grid | `components::grid` | `cols` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Grid | `components::grid` | `style` | `match cols.live() { LiveValue::Static(n) => style.inline(tracks(n)), live => style.inline_with(move \| \| tracks(live.get())), }` is code the format has no form for |
| Grid | `components::grid` | `style` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Grid | `components::grid` | `tracks` | a closure computing a value; pass the value, or a prop |
| HoverCard | `components::hover_card` | `(open, touch_open)` | a `let` pattern other than a plain name |
| HoverCard | `components::hover_card` | `(side, align, offset)` | a `let` pattern other than a plain name |
| HoverCard | `components::hover_card` | `anchor` | `{ let intent = intent.clone(); let focus_intent = intent.clone(); let wrapper = runtime_core::view(kids).bind(anchor_ref).on_hover(move \| entering \| intent.hover_trigger(entering)).on_focus(move \| focused \| focus_intent.focus_trigger(focused)).on_touch(move \| ev \| lp_handler(ev)); with_test_id!(wrapper, props.test_id).into_element() }` is code the format has no form for |
| HoverCard | `components::hover_card` | `anchor_ref` | calls the function `Ref::new`, which is code |
| HoverCard | `components::hover_card` | `card_test_id` | calls the method `.or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| HoverCard | `components::hover_card` | `content` | `props.content`: only a loop item's field can be read, or in a handler its payload's |
| HoverCard | `components::hover_card` | `dismiss` | `{ let intent = intent.clone(); Rc::new(move \| \| intent.close_now()) }` is code the format has no form for |
| HoverCard | `components::hover_card` | `intent` | calls the function `HoverIntent::new`, which is code |
| HoverCard | `components::hover_card` | `lp_handler` | `{ let intent = intent.clone(); long_press(LongPressRecognizer::default(), move \| \| { intent.open_by_touch() }) }` is code the format has no form for |
| HoverCard | `components::hover_card` | `mut kids` | a `let` pattern other than a plain name |
| HoverCard | `components::hover_card` | `on_card_focus` | `{ let intent = intent.clone(); move \| focused: bool \| intent.focus_card(focused) }` is code the format has no form for |
| HoverCard | `components::hover_card` | `on_card_hover` | `{ let intent = intent.clone(); move \| entering: bool \| intent.hover_card(entering) }` is code the format has no form for |
| HoverCard | `components::hover_card` | `styles` | `props.styles`: only a loop item's field can be read, or in a handler its payload's |
| Icon | `components::icon` | `(flip_x, flip_y, transition_ms)` | a `let` pattern other than a plain name |
| Icon | `components::icon` | `(size, rotate, scale)` | a `let` pattern other than a plain name |
| Icon | `components::icon` | `all_static` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Icon | `components::icon` | `explicit` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Icon | `components::icon` | `has_color` | the macro `matches!` is code |
| Icon | `components::icon` | `has_tone` | the macro `matches!` is code |
| Icon | `components::icon` | `layer` | a closure computing a value; pass the value, or a prop |
| Icon | `components::icon` | `node` | `let mut`: a mutable binding is local state |
| Icon | `components::icon` | `square` | a closure computing a value; pass the value, or a prop |
| Icon | `components::icon` | `style` | calls the method `.inline()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Icon | `components::icon` | `style` | calls the method `.inline_with()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Icon | `components::icon` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Icon | `components::icon` | `tone` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Icon | `components::icon` | `transform_live` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `_` | a `let` pattern other than a plain name |
| IconButton | `components::icon_button` | `bound` | `let mut`: a mutable binding is local state |
| IconButton | `components::icon_button` | `bound` | calls the method `.with_style()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `button` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `child` | `match icon_data { Some(data) => { let mut el = icon(data).with_style(icon_style); if!props.icon.is_static() { let slot = props.icon.clone(); el = el.data(move \| \| slot.get().unwrap_or(crate::components::button::EMPTY_ICON_DATA)); } if style_is_reactive { let fg_live = fg.clone(); match fg() { Some(_) => el.color(move \| \| { fg_live().map(\| c \| c.resolve()).unwrap_or_else(\| \| Color("#000000".into())) }).into_element(), None => el.into_element(), } } else { match fg() { Some(c) => el.color(move \| \| c.resolve()).into_element(), None => el.into_element(), } } } None => { let glyph_style = IconButtonStyles::glyph().values(&values); let glyph_style = match props.color.live() { LiveValue::Static(None) => glyph_style, LiveValue::Static(c) => glyph_style.inline(custom(None, None, c)), live => glyph_style.inline_with(move \| \| custom(None, None, live.get())), }; text(glyph).with_style(glyph_style.overridden(styles.glyph.as_ref())).into_element() } }` is code the format has no form for |
| IconButton | `components::icon_button` | `custom` | a closure computing a value; pass the value, or a prop |
| IconButton | `components::icon_button` | `fg` | `{ let make_style = make_style.clone(); move \| \| { let app = make_style().into_style_application(); if app.attaches_preminted() { None } else { resolve_style(&app).color.clone() } } }` is code the format has no form for |
| IconButton | `components::icon_button` | `glyph` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `icon_data` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `icon_style` | `{ let style = IconButtonStyles::icon().values(&values); let style = match size_px_snapshot { Some(s) => { let half = Tokenized::Literal(Length::Px((s * 0.5).round())); style.inline(StyleRules { width: Some(half.clone()), height: Some(half),..Default::default() }) } None => style, }; style.overridden(styles.icon.as_ref()) }` is code the format has no form for |
| IconButton | `components::icon_button` | `make_style` | `{ let values = values.clone(); let(size_px, radius, color) = (props.size_px.clone(), props.radius.clone(), props.color.clone()); let styles = styles.clone(); move \| \| { let style = IconButtonStyles::root().values(&values); let style = match(size_px.live(), radius.live(), color.live()) { (LiveValue::Static(None), LiveValue::Static(None), LiveValue::Static(None)) => style, (LiveValue::Static(s), LiveValue::Static(r), LiveValue::Static(c)) => style.inline(custom(s, r, c)), (s, r, c) => style.inline_with(move \| \| custom(s.get(), r.get(), c.get())), }; style.overridden(styles.root.as_ref()) } }` is code the format has no form for |
| IconButton | `components::icon_button` | `on_click` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `size_px_snapshot` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `size_snapshot` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `style_is_reactive` | calls the method `.is_reactive()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| IconButton | `components::icon_button` | `values` | calls the function `with_tone`, which is code |
| Image | `components::image` | `dims` | a closure computing a value; pass the value, or a prop |
| Image | `components::image` | `img` | `let mut`: a mutable binding is local state |
| Image | `components::image` | `style` | `match(props.width.live(), props.height.live()) { (LiveValue::Static(None), LiveValue::Static(None)) => style, (LiveValue::Static(w), LiveValue::Static(h)) => style.inline(dims(w, h)), (w, h) => style.inline_with(move \| \| dims(w.get(), h.get())), }` is code the format has no form for |
| Image | `components::image` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Image | `components::image` | `style` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Link | `components::link` | `action` | `props.on_press`: only a loop item's field can be read, or in a handler its payload's |
| Link | `components::link` | `node` | `let mut`: a mutable binding is local state |
| Link | `components::link` | `text` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| List | `components::list` | `mut items` | a `let` pattern other than a plain name |
| List | `components::list` | `mut kids` | a `let` pattern other than a plain name |
| List | `components::list` | `root_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ListItem | `components::list` | `active` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ListItem | `components::list` | `mut kids` | a `let` pattern other than a plain name |
| ListItem | `components::list` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Menu | `components::menu` | `anchored` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Menu | `components::menu` | `bound` | `let mut`: a mutable binding is local state |
| Menu | `components::menu` | `catcher` | calls the function `crate::components::popover::dismiss_catcher`, which is code |
| Menu | `components::menu` | `catcher` | calls the function `crate::testing::tag`, which is code |
| Menu | `components::menu` | `mut content` | a `let` pattern other than a plain name |
| Menu | `components::menu` | `on_dismiss` | `props.on_dismiss`: only a loop item's field can be read, or in a handler its payload's |
| Menu | `components::menu` | `target` | calls the method `.expect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Menu | `components::menu` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| MenuItem | `components::menu` | `active` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `blocked` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `dim` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `drag_off` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `leaving` | calls the function `crate::components::pop_in::leaving`, which is code |
| MenuItem | `components::menu` | `lit_off` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `mut kids` | a `let` pattern other than a plain name |
| MenuItem | `components::menu` | `on_select` | calls the function `Rc::new`, which is code |
| MenuItem | `components::menu` | `on_select` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuItem | `components::menu` | `rect` | calls the function `Rc::new`, which is code |
| MenuItem | `components::menu` | `row` | calls the function `Ref::new`, which is code |
| MenuItem | `components::menu` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuLabel | `components::menu` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| MenuSeparator | `components::menu` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| SubMenu | `components::menu` | `as_sheet` | calls the function `Rc::new`, which is code |
| SubMenu | `components::menu` | `build_flyout` | `{ let items = items.clone(); let header = header.clone(); let footer = footer.clone(); let close = close.clone(); let latch = latch.clone(); let open_now = open_now.clone(); let schedule_close = schedule_close.clone(); let label = props.label.clone(); let keys = keys.clone(); let back: Rc < dyn Fn() > = { let close = close.clone(); Rc::new(move \| \| { (close)(); key_lit.set(true); }) }; move \| \| { if as_sheet.get() { return submenu_sheet(test_id, label.clone(), &items, header.as_ref(), footer.as_ref(), close.clone(), &styles, &keys); } let panel = flyout_panel(test_id, &items, header.as_ref(), footer.as_ref(), max_width, close.clone(), &styles, &keys, back.clone(),); let on_enter = open_now.clone(); let on_leave = schedule_close.clone(); let latch = latch.clone(); let crossing: Rc < dyn Fn(bool) > = Rc::new(move \| entering \| { if entering { latch.engage(); on_enter(); } else { on_leave(); } }); let area: Ref < ViewHandle > = Ref::new(); follow_pointer_over(move \| \| area.with(\| h \| h.absolute_frame()).flatten(), flyout_over); { let crossing = crossing.clone(); let was_over = std::cell::Cell::new(false); runtime_core::effect!({ let over = flyout_over.get(); if was_over.replace(over) != over { crossing(over); } }); } let panel_view = runtime_core::view(vec![panel]).on_hover(move \| entering \| crossing(entering)).bind(area).into_element(); let dismiss = back.clone(); runtime_core::anchored_overlay(AnchorTarget::from(trigger_ref), vec![panel_view]).side(side).align(ElementAlign::Start).offset(2.0).backdrop(BackdropMode::None).trap_focus(false).on_dismiss(move \| \| (dismiss)()).into_element() } }` is code the format has no form for |
| SubMenu | `components::menu` | `chevron` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| SubMenu | `components::menu` | `close` | `{ let ct = close_task.clone(); let latch = latch.clone(); let keys = keys.clone(); Rc::new(move \| \| { if let Some(mut t) = ct.borrow_mut().take() { t.cancel(); } keys.pending.set(false); latch.reset(); release_flyout_level(level_id); flyout_over.set(false); open.set(false); }) }` is code the format has no form for |
| SubMenu | `components::menu` | `close_task` | calls the function `Rc::new`, which is code |
| SubMenu | `components::menu` | `footer` | `props.footer`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `header` | `props.header`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `items` | `props.items`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `keys` | calls the function `Rc::new`, which is code |
| SubMenu | `components::menu` | `label_node` | calls the function `menu_label`, which is code |
| SubMenu | `components::menu` | `latch` | calls the function `Rc::new`, which is code |
| SubMenu | `components::menu` | `level_id` | calls the function `next_submenu_id`, which is code |
| SubMenu | `components::menu` | `max_width` | `props.max_width`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `open_as` | `{ let ct = close_task.clone(); let close = close.clone(); let as_sheet = as_sheet.clone(); move \| sheet: bool \| { if let Some(mut t) = ct.borrow_mut().take() { t.cancel(); } as_sheet.set(sheet); claim_flyout_level(level_id, open, close.clone()); open.set(true); } }` is code the format has no form for |
| SubMenu | `components::menu` | `open_now` | `{ let open_as = open_as.clone(); move \| \| { if!menu_sheet_open() { open_as(false); } } }` is code the format has no form for |
| SubMenu | `components::menu` | `schedule_close` | `{ let ct = close_task.clone(); let latch = latch.clone(); let close = close.clone(); let as_sheet = as_sheet.clone(); move \| \| { if as_sheet.get() \|\| !latch.closes_on_hover_out() { return; } if let Some(mut t) = ct.borrow_mut().take() { t.cancel(); } let close = close.clone(); let task = after_ms(SUBMENU_HOVER_GRACE_MS, move \| \| { if!(dragged_over.get() \|\| flyout_over.get()) { (close)(); } }); *ct.borrow_mut() = Some(task); } }` is code the format has no form for |
| SubMenu | `components::menu` | `side` | `props.side`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `styles` | `props.styles`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| SubMenu | `components::menu` | `trigger` | `{ let open_now = open_now.clone(); let schedule_close = schedule_close.clone(); let press_open = { let open_as = open_as.clone(); move \| \| open_as(menu_sheet_open()) }; let row_handle: Ref < PressableHandle > = Ref::new(); { let open_as = open_as.clone(); let keys = keys.clone(); let key_open: Rc < dyn Fn() > = Rc::new(move \| \| { keys.pending.set(true); open_as(menu_sheet_open()); }); crate::components::menu_keys::key_submenu_row(move \| \| row_handle.with(\| h \| h.rect()), key_lit, key_open); } let released_here = Rc::new(std::cell::Cell::new(false)); { let open_now = open_now.clone(); let released_here = released_here.clone(); follow_press(move \| \| row_handle.with(\| h \| h.rect()), dragged_over, Rc::new(move \| \| { released_here.set(true); open_now(); }),); } { let open_now = open_now.clone(); let schedule_close = schedule_close.clone(); let was_over = std::cell::Cell::new(false); runtime_core::effect!({ let over = dragged_over.get(); if was_over.replace(over) != over { if over { open_now(); } else if!released_here.replace(false) { schedule_close(); } } }); } let row = runtime_core::pressable(vec![label_node, grow(), chevron], move \| \| press_open()); let row = with_test_id!(row, props.test_id).with_style(MenuStyles::item().set(Reactive::Dynamic(Rc::new(move \| \| MenuActive::from(open.get() \|\| key_lit.get())))).overridden(styles.item.as_ref()),).bind(row_handle).into_element(); runtime_core::view(vec![row]).on_hover(move \| entering \| { if entering { open_now(); } else { schedule_close(); } }).bind(trigger_ref).into_element() }` is code the format has no form for |
| SubMenu | `components::menu` | `trigger_ref` | calls the function `Ref::new`, which is code |
| Modal | `components::modal` | `accessibility_label` | `props.accessibility_label`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `build` | `{ let open = open.clone(); move \| \| build_overlay(ModalParts { test_id, header: header.build(), content: (content.0)(), footer: footer.build(), scrolls, fill, max_height: max_height.clone(), label: accessibility_label.get(), }, open.clone(), on_dismiss.clone(), on_backdrop_press.clone(), dismissable.get(), width.get(), presentation.get(), top_offset.clone(), styles.clone(), sheet_slide.clone(),) }` is code the format has no form for |
| Modal | `components::modal` | `content` | `props.content`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `dismissable` | `props.dismissable`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `exit_hold_ms` | `match & presentation.live() { LiveValue::Static(p) => exit_hold_ms(*p), LiveValue::Dynamic(_) => SHEET_EXIT_MS.max(EXIT_MS), }` is code the format has no form for |
| Modal | `components::modal` | `fill` | `props.fill`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `footer` | `props.footer`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `header` | `props.header`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `max_height` | `props.max_height`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `on_backdrop_press` | `props.on_backdrop_press`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `on_dismiss` | `props.on_dismiss`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `open` | `props.open`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `presentation` | `props.presentation`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `scrolls` | `props.scrolls`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `sheet_slide` | `props.sheet_slide`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `styles` | `props.styles`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `top_offset` | `props.top_offset`: only a loop item's field can be read, or in a handler its payload's |
| Modal | `components::modal` | `width` | `props.width`: only a loop item's field can be read, or in a handler its payload's |
| Pagination | `components::pagination` | `page` | `props.page`: only a loop item's field can be read, or in a handler its payload's |
| Pagination | `components::pagination` | `parts` | `RowParts { on_change: props.on_change.clone(), styles: props.styles.clone(), previous_label: props.previous_label.clone(), next_label: props.next_label.clone(), }` is code the format has no form for |
| Pagination | `components::pagination` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Pagination | `components::pagination` | `total` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Popover | `components::popover` | `Some(target)` | a `let` pattern other than a plain name |
| Popover | `components::popover` | `anchored` | `{ let mut a = runtime_core::anchored_overlay(target, vec![surface]).side(props.side.get()).align(props.align.get()).offset(props.offset.get()).backdrop(BackdropMode::None).trap_focus(false); if let Some(d) = dismiss { a = a.on_dismiss(move \| \| (d)()); } a.into_element() }` is code the format has no form for |
| Popover | `components::popover` | `bare` | `props.bare`: only a loop item's field can be read, or in a handler its payload's |
| Popover | `components::popover` | `bare_style` | a closure computing a value; pass the value, or a prop |
| Popover | `components::popover` | `catcher` | calls the function `crate::testing::tag`, which is code |
| Popover | `components::popover` | `dismiss` | `props.on_dismiss`: only a loop item's field can be read, or in a handler its payload's |
| Popover | `components::popover` | `layer_style` | a closure computing a value; pass the value, or a prop |
| Popover | `components::popover` | `min_width` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Popover | `components::popover` | `mut content` | a `let` pattern other than a plain name |
| Popover | `components::popover` | `pop_layer` | calls the function `Ref::new`, which is code |
| Popover | `components::popover` | `surface` | `{ ui! { view(style = layer_style, bind = pop_layer) { view(style = surface_style) { content } } } }` is code the format has no form for |
| Popover | `components::popover` | `surface` | an `if` branch that is not one value |
| Popover | `components::popover` | `surface` | calls the function `crate::testing::tag`, which is code |
| Popover | `components::popover` | `surface_override` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Popover | `components::popover` | `surface_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Popover | `components::popover` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Progress | `components::progress` | `build_for` | a closure computing a value; pass the value, or a prop |
| Progress | `components::progress` | `build_indeterminate` | `{ let values = values.clone(); let styles = styles.clone(); move \| \| -> Element { let fill_ref: Ref < ViewHandle > = Ref::new(); let fill_w: Signal < f32 > = signal(0.0); let av: AnimatedValue < f32 > = AnimatedValue::new(0.0); av.bind(fill_ref, AnimProp::TranslateX); let sub_holder: Rc < RefCell < Option < LayoutSubscription > > > = Rc::new(RefCell::new(None)); let holder_for_setup = sub_holder.clone(); let fill_ref_for_setup = fill_ref; let setup_task = runtime_core::after_animation_frame(move \| \| { let seed_w = fill_ref_for_setup.with(\| h \| h.rect().width).unwrap_or(0.0); if seed_w > 0.5 { fill_w.set(seed_w); } let sub_opt = fill_ref_for_setup.with(\| h \| { h.on_layout(move \| w, _h \| { if(fill_w.get() - w).abs() > 0.5 { fill_w.set(w); } }) }); if let Some(sub) = sub_opt { *holder_for_setup.borrow_mut() = Some(sub); } }); on_scope_drop(move \| \| { drop(setup_task); drop(sub_holder); }); let av_for_sweep = av.clone(); runtime_core::effect!({ let w = fill_w.get(); if w > 0.0 { let start = -w; let end = w / PROGRESS_SWEEP_FRACTION; let native = fill_ref.with(\| h \| { h.install_keyframe_animation(AnimProp::TranslateX, &[(0.0, start), (1.0, end)], SWEEP_MS as u32, true, false,) }).unwrap_or(false); if!native { av_for_sweep.set(start); av_for_sweep.animate(LoopFactory::new(SequenceFactory::new().then(TweenTo::new(end, Duration::from_millis(SWEEP_MS)).ease_in_out(),).then(TweenTo::new(start, Duration::ZERO)), Repeat::Forever,)); } } }); let style = ProgressStyles::fill().values(&values).set(ProgressMotion::Indeterminate).overridden(styles.fill.as_ref()); with_test_id!(runtime_core::view(Vec::new()), fill_id).with_style(style).bind(fill_ref).into_element() } }` is code the format has no form for |
| Progress | `components::progress` | `build_simulated` | `{ let build_valued_fill = build_valued_fill.clone(); move \| \| -> Element { let progress: Signal < f32 > = signal(0.0); schedule_sim_step(progress, Rc::new(Cell::new(SIM_JITTER_SEED))); build_valued_fill(Rc::new(move \| \| progress.get())) } }` is code the format has no form for |
| Progress | `components::progress` | `build_value` | `{ let build_valued_fill = build_valued_fill.clone(); let value = props.value.clone(); move \| \| -> Element { let value = value.clone(); build_valued_fill(Rc::new(move \| \| value.get())) } }` is code the format has no form for |
| Progress | `components::progress` | `build_valued_fill` | `{ let values = values.clone(); let styles = styles.clone(); move \| fraction_source: Rc < dyn Fn() -> f32 > \| -> Element { let style = ProgressStyles::fill().values(&values).set(ProgressMotion::Determinate).inline_with(move \| \| { let pct = runtime_core::num::clamp_f32(fraction_source(), 0.0, 1.0) * 100.0; StyleRules { width: Some(Tokenized::Literal(Length::pct(pct))),..Default::default() } }).overridden(styles.fill.as_ref()); with_test_id!(runtime_core::view(Vec::new()), fill_id).with_style(style).into_element() } }` is code the format has no form for |
| Progress | `components::progress` | `fill` | `{ let mode = props.mode.clone(); runtime_core::switch(move \| \| mode.get(), move \| &m \| build_for(m)) }` is code the format has no form for |
| Progress | `components::progress` | `fill` | calls the function `build_for`, which is code |
| Progress | `components::progress` | `fill` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Progress | `components::progress` | `fill_id` | calls the function `crate::testing::part`, which is code |
| Progress | `components::progress` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Progress | `components::progress` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Progress | `components::progress` | `track_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Progress | `components::progress` | `values` | calls the function `with_tone`, which is code |
| Radio | `components::radio` | `a11y_label` | calls the method `.or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Radio | `components::radio` | `label` | calls the function `crate::components::optional_reactive_text`, which is code |
| Radio | `components::radio` | `label_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Radio | `components::radio` | `selected` | `props.selected`: only a loop item's field can be read, or in a handler its payload's |
| Radio | `components::radio` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Radio | `components::radio` | `values` | calls the function `with_tone`, which is code |
| RadioGroup | `components::radio` | `disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| RadioGroup | `components::radio` | `group_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| RadioGroup | `components::radio` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| RadioGroup | `components::radio` | `option_row` | `{ let values = values.clone(); let styles = styles.clone(); move \| option: RadioOption \| -> Element { let id = option.id.clone(); let id_for_select = option.id; let on_change_for_row = on_change.clone(); let on_select: Rc < dyn Fn() > = Rc::new(move \| \| (on_change_for_row)(id_for_select.clone())); let a11y_label = option.label.get(); let test_id = crate::testing::keyed(option.test_id, "radio", &id); let label = runtime_core::text(option.label).with_style(RadioStyles::label().values(&values).overridden(styles.label.as_ref())).into_element(); radio_row(move \| \| value.get() == id, Some(label), Some(a11y_label), on_select, disabled.clone(), test_id, values.clone(), styles.clone(),) } }` is code the format has no form for |
| RadioGroup | `components::radio` | `options` | `props.options`: only a loop item's field can be read, or in a handler its payload's |
| RadioGroup | `components::radio` | `root` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| RadioGroup | `components::radio` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| RadioGroup | `components::radio` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| RadioGroup | `components::radio` | `values` | calls the function `with_tone`, which is code |
| SegmentedControl | `components::segmented_control` | `block` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| SegmentedControl | `components::segmented_control` | `on_change` | `props.on_change`: only a loop item's field can be read, or in a handler its payload's |
| SegmentedControl | `components::segmented_control` | `options` | `props.options`: only a loop item's field can be read, or in a handler its payload's |
| SegmentedControl | `components::segmented_control` | `root` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| SegmentedControl | `components::segmented_control` | `size` | `props.size`: only a loop item's field can be read, or in a handler its payload's |
| SegmentedControl | `components::segmented_control` | `styles` | `props.styles`: only a loop item's field can be read, or in a handler its payload's |
| SegmentedControl | `components::segmented_control` | `track_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| SegmentedControl | `components::segmented_control` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| SegmentedControl | `components::segmented_control` | `values` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `(sheet_close, sheet_styles)` | a `let` pattern other than a plain name |
| Select | `components::select` | `build_sheet` | a closure computing a value; pass the value, or a prop |
| Select | `components::select` | `chevron` | calls the function `rotating_chevron`, which is code |
| Select | `components::select` | `icon_data` | calls the method `.unwrap_or()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `label_child` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `label_placeholder` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `label_source` | a closure computing a value; pass the value, or a prop |
| Select | `components::select` | `label_style` | `let mut`: a mutable binding is local state |
| Select | `components::select` | `lead` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `max_width` | `props.max_width`: only a loop item's field can be read, or in a handler its payload's |
| Select | `components::select` | `menu_close` | calls the function `Rc::new`, which is code |
| Select | `components::select` | `menu_on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `on_change` | calls the function `super::anchor_to_component`, which is code |
| Select | `components::select` | `on_open` | calls the function `Rc::new`, which is code |
| Select | `components::select` | `options` | calls the function `live_options`, which is code |
| Select | `components::select` | `parts` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `placeholder` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `sheet_choice` | calls the function `super::picker_sheet::SheetChoice::new`, which is code |
| Select | `components::select` | `size` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Select | `components::select` | `trigger` | `match props.disabled.live() { LiveValue::Static(false) => trigger, LiveValue::Static(true) => trigger.disabled(true), live => { let close_on_disable = live.clone(); effect!({ if close_on_disable.get() { open.set(false); sheet_open.set(false); } }); trigger.disabled(move \| \| live.get()) } }` is code the format has no form for |
| Select | `components::select` | `trigger` | calls the method `.bind()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `trigger` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `trigger` | the macro `with_test_id!` is code |
| Select | `components::select` | `trigger_ref` | calls the function `Ref::new`, which is code |
| Select | `components::select` | `trigger_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Select | `components::select` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Skeleton | `components::skeleton` | `dims` | a closure computing a value; pass the value, or a prop |
| Skeleton | `components::skeleton` | `style` | `match(props.width.live(), props.height.live(), props.radius.live()) { (LiveValue::Static(w), LiveValue::Static(h), LiveValue::Static(r)) => style.inline(dims(w, h, r)), (w, h, r) => style.inline_with(move \| \| dims(w.get(), h.get(), r.get())), }` is code the format has no form for |
| Skeleton | `components::skeleton` | `style` | calls the function `SkeletonStyles::root`, which is code |
| Skeleton | `components::skeleton` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `(min, max, step)` | a `let` pattern other than a plain name |
| Slider | `components::slider` | `container_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `dia` | calls the function `thumb_diameter`, which is code |
| Slider | `components::slider` | `disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `fill` | `{ let value = value.clone(); let style = SliderStyles::fill().values(&values).inline_with(move \| \| { let pct = norm_pos(value.get(), min, max) * 100.0; StyleRules { width: Some(Tokenized::Literal(Length::pct(pct))),..Default::default() } }).overridden(styles.fill.as_ref()); runtime_core::view(Vec::new()).with_style(style).into_element() }` is code the format has no form for |
| Slider | `components::slider` | `has_thumb_icon` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `leading_icon` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `mk_icon` | a closure computing a value; pass the value, or a prop |
| Slider | `components::slider` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `row_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `size` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `slider` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `thumb` | `{ let value = value.clone(); let style = SliderStyles::thumb().values(&values).inline_with(move \| \| { let left = norm_pos(value.get(), min, max) * w - dia / 2.0; let(width, height) = if has_thumb_icon { (Some(Tokenized::Literal(Length::Px(dia))), Some(Tokenized::Literal(Length::Px(dia)))) } else { (None, None) }; StyleRules { left: Some(Tokenized::Literal(Length::Px(left))), width, height,..Default::default() } }).overridden(styles.thumb.as_ref()); runtime_core::view(thumb_kids).with_style(style).into_element() }` is code the format has no form for |
| Slider | `components::slider` | `thumb_kids` | an `if` branch that is not one value |
| Slider | `components::slider` | `thumb_kids` | calls the function `Vec::new`, which is code |
| Slider | `components::slider` | `track` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `trailing_icon` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `value` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Slider | `components::slider` | `values` | calls the function `with_tone`, which is code |
| Slider | `components::slider` | `w` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Spacer | `components::spacer` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Spinner | `components::spinner` | `spinner` | `{ let size = props.size.clone(); activity_indicator().size_reactive(move \| \| to_native(size.get())) }` is code the format has no form for |
| Spinner | `components::spinner` | `spinner` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Spinner | `components::spinner` | `spinner` | calls the method `.size()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Stack | `components::stack` | `mut children` | a `let` pattern other than a plain name |
| Stack | `components::stack` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Surface | `components::surface` | `grow_rules` | a closure computing a value; pass the value, or a prop |
| Surface | `components::surface` | `mut children` | a `let` pattern other than a plain name |
| Surface | `components::surface` | `style` | `match props.grow.live() { LiveValue::Static(g) if g > 0.0 => style.inline(grow_rules(g)), LiveValue::Static(_) => style, live => style.inline_with(move \| \| grow_rules(live.get())), }` is code the format has no form for |
| Surface | `components::surface` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Surface | `components::surface` | `style` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `Some(label)` | a `let` pattern other than a plain name |
| Switch | `components::switch` | `av` | calls the function `AnimatedValue::new`, which is code |
| Switch | `components::switch` | `label_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `row_tap` | calls the function `tap`, which is code |
| Switch | `components::switch` | `size` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Switch | `components::switch` | `thumb` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `thumb_kids` | `match props.icon.get() { Some(data) => vec![icon(data).with_style(SwitchStyles::thumb_icon().values(&values).overridden(styles.thumb_icon.as_ref())).color(\|\| tokens().color.text().resolve()).into_element()], None => Vec::new(), }` is code the format has no form for |
| Switch | `components::switch` | `thumb_ref` | calls the function `Ref::new`, which is code |
| Switch | `components::switch` | `toggle` | calls the function `Rc::new`, which is code |
| Switch | `components::switch` | `toggle_disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `track` | `match props.accessibility_label.clone().or_else(\| \| props.label.get()) { Some(name) => track.a11y_label(name), None => track, }` is code the format has no form for |
| Switch | `components::switch` | `track` | `match props.disabled.live() { LiveValue::Static(false) => track, LiveValue::Static(true) => track.disabled(true), live => track.disabled(move \| \| live.get()), }` is code the format has no form for |
| Switch | `components::switch` | `track` | calls the method `.a11y_state()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `track` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `track` | the macro `with_test_id!` is code |
| Switch | `components::switch` | `track_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `track_toggle` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Switch | `components::switch` | `travel` | calls the function `travel_for`, which is code |
| Switch | `components::switch` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Switch | `components::switch` | `values` | calls the function `with_tone`, which is code |
| Table | `components::table` | `band_lead_inset` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `band_trail_inset` | calls the function `Reactive::Static`, which is code |
| Table | `components::table` | `band_trail_inset` | calls the function `last_column_is_icon`, which is code |
| Table | `components::table` | `band_trail_inset` | calls the function `side_inset`, which is code |
| Table | `components::table` | `band_viewport` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `body` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `body` | calls the method `.map_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `body_override` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `cell_frames` | calls the function `Rc::default`, which is code |
| Table | `components::table` | `cell_override` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `children` | `let mut`: a mutable binding is local state |
| Table | `components::table` | `col_keys` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `column_reorder` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `cursor` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `drag_from_row` | `props.drag_from_row`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `edges` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `footer_slot` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `frame` | calls the method `.as_variant_str()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `grip_on_hover` | `props.grip_on_hover`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `group_count` | `let mut`: a mutable binding is local state |
| Table | `components::table` | `group_drag` | a closure computing a value; pass the value, or a prop |
| Table | `components::table` | `group_reorder` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `head_corner` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `head_override` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `head_scrolled` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `header_slot` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `inset_left` | calls the function `side_inset`, which is code |
| Table | `components::table` | `inset_right` | calls the function `side_inset`, which is code |
| Table | `components::table` | `last_head` | calls the method `.rposition()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `lead` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `lead_growth` | `match & lead_inset.live() { _ if lead.is_empty() => Reactive::Static(0.0), LiveValue::Static(TableInset::None) => Reactive::Static(0.0), LiveValue::Static(i @ TableInset::Px(_)) => Reactive::Static(added_column_growth(*i)), LiveValue::Static(i) => { let i = *i; Reactive::Dynamic(Rc::new(move \| \| added_column_growth(i))) } LiveValue::Dynamic(f) => { let f = f.clone(); Reactive::Dynamic(Rc::new(move \| \| added_column_growth(f()))) } }` is code the format has no form for |
| Table | `components::table` | `lead_inset` | calls the function `side_inset`, which is code |
| Table | `components::table` | `lead_offset` | a closure computing a value; pass the value, or a prop |
| Table | `components::table` | `lead_pin_width` | calls the function `Reactive::Static`, which is code |
| Table | `components::table` | `lead_pin_width` | calls the function `lead_offset`, which is code |
| Table | `components::table` | `lead_pinned` | `match props.columns.first() { Some(col) => col.pinned == Some(ColumnPin::Left), None => first_cell_pinned_left(&children), }` is code the format has no form for |
| Table | `components::table` | `lead_width` | a closure computing a value; pass the value, or a prop |
| Table | `components::table` | `live_slots` | the macro `matches!` is code |
| Table | `components::table` | `loading` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `model` | calls the function `Rc::new`, which is code |
| Table | `components::table` | `mut children` | a `let` pattern other than a plain name |
| Table | `components::table` | `mut groups` | a `let` pattern other than a plain name |
| Table | `components::table` | `mut kinds` | a `let` pattern other than a plain name |
| Table | `components::table` | `mut metas` | a `let` pattern other than a plain name |
| Table | `components::table` | `mut sdk_columns` | a `let` pattern other than a plain name |
| Table | `components::table` | `offset` | calls the function `Rc::default`, which is code |
| Table | `components::table` | `plain` | `props.variant`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `port` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `regions` | calls the function `table::has_region`, which is code |
| Table | `components::table` | `reorder` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `reveal` | calls the method `.cloned()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `scrolls` | `props.scroll_x`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `scrolls` | `props.scroll_y`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `select_row_label` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `selection` | `props.selection`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `slot_style` | `{ let(left, right) = (inset_left.clone(), inset_right.clone()); let slot_override = props.styles.frame_slot.clone(); move \| edge: &'static str \| { let(left, right) = (left.clone(), right.clone()); let slot_override = slot_override.clone(); move \| \| { let app = TableStyles::frame_slot().overridden(slot_override.as_ref()).into_style_application().with("edge", edge); right.get().apply(left.get().apply(app, InsetSide::Left), InsetSide::Right) } } }` is code the format has no form for |
| Table | `components::table` | `split_head` | `props.scroll_y`: only a loop item's field can be read, or in a handler its payload's |
| Table | `components::table` | `split_head` | calls the function `split_head_children`, which is code |
| Table | `components::table` | `style` | `match props.max_height.filter(\| _ \| props.scroll_y) { Some(h) => style.with_inline_merged(StyleRules { max_height: Some(Tokenized::Literal(Length::Px(h))),..Default::default() }), None => style, }` is code the format has no form for |
| Table | `components::table` | `style` | calls the method `.with()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `surface` | `match edges { Some(edges) => table.on_scroll_edges(move \| e \| edges.set(e)).into_element(), None => table.into_element(), }` is code the format has no form for |
| Table | `components::table` | `table` | `match band_viewport { Some(viewport) => table.on_viewport_width(move \| w \| viewport.set(Some(w))), None => table, }` is code the format has no form for |
| Table | `components::table` | `table` | `match cursor.as_ref() { Some(cursor) => table.bind_surface(cursor.frame), None => table, }` is code the format has no form for |
| Table | `components::table` | `table` | `match reveal { Some(cursor) => { let viewport: Ref < ViewHandle > = Ref::new(); let(scroll_x, scroll_y) = (props.scroll_x, props.scroll_y); cursor.set_reveal(Rc::new(move \| cell: &CellRef \| { let frames = cell_frames.borrow(); let Some((handle, pin)) = frames.cells.get(cell).cloned() else { return }; let(Some(c), Some(v)) = (handle.absolute_frame(), viewport.with(\| h \| h.absolute_frame()).flatten()) else { return; }; let(x, y) = offset.get(); let nx = if!scroll_x \|\| pin.is_some() { x } else { let pins = frames.pins.get(&cell.row).map(Vec::as_slice).unwrap_or_default(); let edge = \| side: ColumnPin \| { pins.iter().filter(\| (p, _) \| *p == side).filter_map(\| (_, h) \| h.absolute_frame()).map(\| r \| match side { ColumnPin::Left => r.x + r.width - v.x, ColumnPin::Right => v.x + v.width - r.x, }).fold(0.0_f32, f32::max) }; cursor::reveal_span(x, c.x - v.x + x, c.width, v.width, edge(ColumnPin::Left), edge(ColumnPin::Right)) }; let ny = if scroll_y { cursor::reveal_span(y, c.y - v.y + y, c.height, v.height, 0.0, 0.0) } else { y }; drop(frames); if(nx, ny) != (x, y) { body.with(\| h \| h.scroll_to(nx, ny)); } })); table.bind_viewport(viewport) } None => table, }` is code the format has no form for |
| Table | `components::table` | `table` | `match(port, head_scrolled, reveal.is_some()) { (None, None, false) => table, (port, head_scrolled, _) => { let offset = offset.clone(); table.bind_scroller(body, move \| offset_x, offset_y \| { offset.set((offset_x, offset_y)); if let Some((scroller, token, _)) = &port { scroller.record(*token, offset_x, offset_y); } if let Some(scrolled) = head_scrolled { scrolled.set(rows_scrolled_under_head(offset_y)); } }) } }` is code the format has no form for |
| Table | `components::table` | `table` | calls the method `.with_style()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Table | `components::table` | `widths` | calls the method `.unwrap_or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCell | `components::table` | `align` | calls the method `.as_variant_str()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCell | `components::table` | `app` | `{ let app = TableStyles::body_cell().overridden(props.styles.body_cell.as_ref()).into_style_application(); let app = select_cell_axes(app, pin_arm, align, truncate, padding); match & tone.live() { LiveValue::Static(CellTone::None) \| LiveValue::Dynamic(_) => app, LiveValue::Static(t) => app.with("text_tone", t.as_variant_str()), } }` is code the format has no form for |
| TableCell | `components::table` | `app` | an `if` branch that is not one value |
| TableCell | `components::table` | `bound` | calls the function `sdk_cell`, which is code |
| TableCell | `components::table` | `cell` | `match(props.width.live(), props.min_width.live()) { (LiveValue::Static(width), LiveValue::Static(min_width)) => { let app = match geometry(width, min_width) { Some(rules) => app.with_inline_merged(rules), None => app, }; bound.with_style(StyleProp::Sheet(Box::new(app))).into_element() }(width, min_width) => { let width = Rc::new(width); let min_width = Rc::new(min_width); let style = move \| \| -> StyleApplication { match geometry(width.get(), min_width.get()) { Some(rules) => app.clone().with_inline_merged(rules), None => app.clone(), } }; bound.with_style(StyleProp::SheetDynamic(Box::new(style))).into_element() } }` is code the format has no form for |
| TableCell | `components::table` | `cell_children` | `props.children`: only a loop item's field can be read, or in a handler its payload's |
| TableCell | `components::table` | `cell_children` | an `if` branch that is not one value |
| TableCell | `components::table` | `cell_children` | calls the function `cell_text_children`, which is code |
| TableCell | `components::table` | `column` | `{ let(width, min_width) = (props.width.clone(), props.min_width.clone()); let(max_width, flex) = (props.max_width, props.flex); let sized = !matches!(width.live(), LiveValue::Static(None)) \|\| !matches!(min_width.live(), LiveValue::Static(None)) \|\| max_width.is_some() \|\| flex.is_some(); sized.then(\| \| { table::ColumnSpec::live(move \| \| table::ColumnTrack { width: width.get(), min_width: min_width.get(), max_width, flex, }) }) }` is code the format has no form for |
| TableCell | `components::table` | `geometry` | a closure computing a value; pass the value, or a prop |
| TableCell | `components::table` | `header` | `props.header`: only a loop item's field can be read, or in a handler its payload's |
| TableCell | `components::table` | `padding` | calls the method `.as_variant_str()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCell | `components::table` | `pin_arm` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCell | `components::table` | `pin_offset` | `props.pin_offset`: only a loop item's field can be read, or in a handler its payload's |
| TableCell | `components::table` | `pinned` | `props.pinned`: only a loop item's field can be read, or in a handler its payload's |
| TableCell | `components::table` | `sort` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCell | `components::table` | `sortable` | the macro `matches!` is code |
| TableCell | `components::table` | `tone` | calls the function `Reactive::Static`, which is code |
| TableCell | `components::table` | `tone` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCell | `components::table` | `truncate` | `props.truncate`: only a loop item's field can be read, or in a handler its payload's |
| TableFooter | `components::table` | `mut rows` | a `let` pattern other than a plain name |
| TableRow | `components::table` | `children` | `match & interaction { Some(i) => children.into_iter().map(\| cell \| make_row_cell_interactive(cell, i.hovered, i.pressed, i.on_click.clone())).collect(), None => children, }` is code the format has no form for |
| TableRow | `components::table` | `children` | calls the function `runtime_core::expand_repeats`, which is code |
| TableRow | `components::table` | `interaction` | calls the method `.then()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableRow | `components::table` | `mut children` | a `let` pattern other than a plain name |
| TableRow | `components::table` | `on_click` | `props.on_row_click`: only a loop item's field can be read, or in a handler its payload's |
| TableRow | `components::table` | `row` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `(shown, more)` | a `let` pattern other than a plain name |
| TableCardItem | `components::table::cards` | `actions` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `card_style` | calls the method `.row_style()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `card_style` | calls the method `.set_axis()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `clickable` | `model.on_row_click`: only a loop item's field can be read, or in a handler its payload's |
| TableCardItem | `components::table::cards` | `detail_row` | `model.detail_row`: only a loop item's field can be read, or in a handler its payload's |
| TableCardItem | `components::table::cards` | `fields` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `fields_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `has_fields` | `shown` is not a prop, a `let` or a loop item of this component |
| TableCardItem | `components::table::cards` | `i` | `props.index`: only a loop item's field can be read, or in a handler its payload's |
| TableCardItem | `components::table::cards` | `model` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `more_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `on_tap` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `opposite` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `plan` | `&model.plan` is code the format has no form for |
| TableCardItem | `components::table::cards` | `select` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `styles` | `&model.styles` is code the format has no form for |
| TableCardItem | `components::table::cards` | `title` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `title_line_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `title_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardItem | `components::table::cards` | `trailing` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `(_, more)` | a `let` pattern other than a plain name |
| TableCardRow | `components::table::cards` | `actions` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `body_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `detail_row` | `model.detail_row`: only a loop item's field can be read, or in a handler its payload's |
| TableCardRow | `components::table::cards` | `i` | `props.index`: only a loop item's field can be read, or in a handler its payload's |
| TableCardRow | `components::table::cards` | `meta` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `meta_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `model` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `plan` | `&model.plan` is code the format has no form for |
| TableCardRow | `components::table::cards` | `press` | `match model.on_row_click.clone() { Some(cb) => Some(Rc::new(move \| \| cb(i))), None if more > 0 => Some(Rc::new(move \| \| detail_row.set(Some(i)))), None => None, }` is code the format has no form for |
| TableCardRow | `components::table::cards` | `row_style` | calls the method `.row_style()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `row_style` | calls the method `.set_axis()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `select` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `styles` | `&model.styles` is code the format has no form for |
| TableCardRow | `components::table::cards` | `title` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `title_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableCardRow | `components::table::cards` | `trailing` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ColumnResizeHandle | `components::table::columns` | `bounds` | calls the method `.drag_bounds()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ColumnResizeHandle | `components::table::columns` | `cell` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ColumnResizeHandle | `components::table::columns` | `column` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ColumnResizeHandle | `components::table::columns` | `dragged` | calls the function `Rc::new`, which is code |
| ColumnResizeHandle | `components::table::columns` | `heading_hovered` | `props.heading_hovered`: only a loop item's field can be read, or in a handler its payload's |
| ColumnResizeHandle | `components::table::columns` | `id` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ColumnResizeHandle | `components::table::columns` | `last_press_ns` | calls the function `Rc::new`, which is code |
| ColumnResizeHandle | `components::table::columns` | `moved` | calls the function `Rc::new`, which is code |
| ColumnResizeHandle | `components::table::columns` | `on_resize` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ColumnResizeHandle | `components::table::columns` | `restore` | calls the function `Rc::new`, which is code |
| ColumnResizeHandle | `components::table::columns` | `set_entry` | a closure computing a value; pass the value, or a prop |
| ColumnResizeHandle | `components::table::columns` | `spec_width` | `column.width`: only a loop item's field can be read, or in a handler its payload's |
| ColumnResizeHandle | `components::table::columns` | `start_w` | calls the function `Rc::new`, which is code |
| ColumnResizeHandle | `components::table::columns` | `start_x` | calls the function `Rc::new`, which is code |
| ColumnResizeHandle | `components::table::columns` | `style` | a closure computing a value; pass the value, or a prop |
| ColumnResizeHandle | `components::table::columns` | `touch` | a closure computing a value; pass the value, or a prop |
| ColumnResizeHandle | `components::table::columns` | `widths` | `props.widths`: only a loop item's field can be read, or in a handler its payload's |
| GroupToggle | `components::table::group` | `(expand, collapse)` | a `let` pattern other than a plain name |
| GroupToggle | `components::table::group` | `collapsed` | `props.collapsed`: only a loop item's field can be read, or in a handler its payload's |
| TableGroup | `components::table::group` | `(left_of, right_of)` | a `let` pattern other than a plain name |
| TableGroup | `components::table::group` | `band_lead` | calls the function `Rc::new`, which is code |
| TableGroup | `components::table::group` | `bar_of` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `bar_style` | a closure computing a value; pass the value, or a prop |
| TableGroup | `components::table::group` | `collapsed` | `props.collapsed`: only a loop item's field can be read, or in a handler its payload's |
| TableGroup | `components::table::group` | `indent` | calls the method `.then_some()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `label` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `lead` | `match props.header { Some(header) => header, None => band_title(title), }` is code the format has no form for |
| TableGroup | `components::table::group` | `lead_of` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `lead_style` | a closure computing a value; pass the value, or a prop |
| TableGroup | `components::table::group` | `left_edge` | a closure computing a value; pass the value, or a prop |
| TableGroup | `components::table::group` | `mut rows` | a `let` pattern other than a plain name |
| TableGroup | `components::table::group` | `right_edge` | a closure computing a value; pass the value, or a prop |
| TableGroup | `components::table::group` | `title` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `toggle` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `trail` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `trail_of` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TableGroup | `components::table::group` | `trail_style` | a closure computing a value; pass the value, or a prop |
| TablePager | `components::table::pager` | `(offset, page_size, total)` | a `let` pattern other than a plain name |
| TablePager | `components::table::pager` | `(previous_label, next_label)` | a `let` pattern other than a plain name |
| TablePager | `components::table::pager` | `bar` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `count` | `{ let(offset, page_size, total) = (offset.clone(), page_size.clone(), total.clone()); Rc::new(move \| \| pager_count_text(offset.get(), page_size.get(), total.get(), &noun)) }` is code the format has no form for |
| TablePager | `components::table::pager` | `group` | a closure computing a value; pass the value, or a prop |
| TablePager | `components::table::pager` | `group_override` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `lead` | `{ let count = count.clone(); rx!(count().0) }` is code the format has no form for |
| TablePager | `components::table::pager` | `noun` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `on_offset` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `on_page_size` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `on_size_text` | calls the function `Rc::new`, which is code |
| TablePager | `components::table::pager` | `pages_key` | a closure computing a value; pass the value, or a prop |
| TablePager | `components::table::pager` | `picker_matters` | `{ let total = total.clone(); move \| \| rows_picker_matters(&sizes, total.get()) }` is code the format has no form for |
| TablePager | `components::table::pager` | `size_options` | calls the method `.collect()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TablePager | `components::table::pager` | `sizes` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tabs | `components::tabs` | `active` | `props.active`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `fill` | `props.fill`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `indicator` | `props.indicator`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `on_change` | `props.on_change`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `pad` | `props.padding_horizontal`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `root` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `row_styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tabs | `components::tabs` | `rule_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tabs | `components::tabs` | `scroller` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tabs | `components::tabs` | `strip_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tabs | `components::tabs` | `styles` | `props.styles`: only a loop item's field can be read, or in a handler its payload's |
| Tabs | `components::tabs` | `tabs` | `props.tabs`: only a loop item's field can be read, or in a handler its payload's |
| Tag | `components::tag` | `close` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tag | `components::tag` | `label` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tag | `components::tag` | `label_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tag | `components::tag` | `leading` | `{ let icon_values = values.clone(); let icon_styles = styles.clone(); let button_values = values.clone(); let button_styles = styles.clone(); pill_adornment(&props.leading, &(Rc::new(move \| \| TagStyles::icon().values(&icon_values).overridden(icon_styles.icon.as_ref())) as Rc < dyn Fn() -> _ >), &(Rc::new(move \| \| TagStyles::close().values(&button_values).overridden(button_styles.close.as_ref())) as Rc < dyn Fn() -> _ >),) }` is code the format has no form for |
| Tag | `components::tag` | `pill_test_id` | `None`: leave an optional prop unset instead |
| Tag | `components::tag` | `pill_test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| Tag | `components::tag` | `root_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tag | `components::tag` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tag | `components::tag` | `values` | calls the function `with_tone`, which is code |
| Textarea | `components::textarea` | `(min_rows, max_rows_bound)` | a `let` pattern other than a plain name |
| Textarea | `components::textarea` | `dims` | a closure computing a value; pass the value, or a prop |
| Textarea | `components::textarea` | `error` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `explicit_tone` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `group_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `help_combined` | `match(props.error.live(), props.help.live()) { (LiveValue::Static(e), LiveValue::Static(h)) => Reactive::Static(e.or(h)), (e, h) => Reactive::Dynamic(Rc::new(move \| \| e.get().or_else(\| \| h.get()))), }` is code the format has no form for |
| Textarea | `components::textarea` | `help_node` | calls the function `crate::components::optional_reactive_text`, which is code |
| Textarea | `components::textarea` | `help_style` | calls the method `.raw()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `help_style` | calls the method `.raw_with()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `inline_focus` | the macro `matches!` is code |
| Textarea | `components::textarea` | `input` | `let mut`: a mutable binding is local state |
| Textarea | `components::textarea` | `input` | `match props.disabled.live() { LiveValue::Static(false) => input, LiveValue::Static(true) => input.disabled(true), live => input.disabled(move \| \| live.get()), }` is code the format has no form for |
| Textarea | `components::textarea` | `input_node` | `{ let focused = runtime_core::signal(false); let disabled = props.disabled.clone(); let shell_style = input_style.set(FieldAdorned::On).set(runtime_core::derived(move \| \| FieldRing::from(focused.get()))).set(runtime_core::derived(move \| \| FieldDimmed::from(disabled.get()))); let inner_appearance = match props.variant.live() { LiveValue::Static(a) => Reactive::Static(inner_input_appearance(a)), live => Reactive::Dynamic(Rc::new(move \| \| inner_input_appearance(live.get()))), }; let bare_style = FieldStyles::input().values(&values).set(inner_appearance).set(FieldPlacement::Shell).overridden(styles.input.as_ref()); let input_node = input.with_style(bare_style).into_element(); let edge = \| at: FieldEdge, items: Vec < Element > \| { (!items.is_empty()).then(\| \| { let style = FieldStyles::edge_adornment().values(&values).set(at).overridden(styles.edge_adornment.as_ref()); ui! { view(style = style) { items } } }) }; let leading = edge(FieldEdge::Leading, leading); let trailing = edge(FieldEdge::Trailing, trailing); ui! { view(style = shell_style, on_focus = move \| f: bool \| focused.set(f)) { leading input_node trailing } } }` is code the format has no form for |
| Textarea | `components::textarea` | `input_node` | an `if` branch that is not one value |
| Textarea | `components::textarea` | `input_style` | `let mut`: a mutable binding is local state |
| Textarea | `components::textarea` | `input_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `label_node` | calls the function `crate::components::field_label_line`, which is code |
| Textarea | `components::textarea` | `leading` | calls the function `render_adornment`, which is code |
| Textarea | `components::textarea` | `on_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `on_focus_change` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `size` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `tone_is_static` | calls the method `.is_static()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Textarea | `components::textarea` | `tone_is_static` | the macro `matches!` is code |
| Textarea | `components::textarea` | `tone_key_for` | `{ let explicit_tone = explicit_tone.clone(); let error = error.clone(); move \| \| field_tone_key(explicit_tone.get(), error.get().is_some()) }` is code the format has no form for |
| Textarea | `components::textarea` | `trailing` | calls the function `render_adornment`, which is code |
| Textarea | `components::textarea` | `value` | `props.value`: only a loop item's field can be read, or in a handler its payload's |
| Textarea | `components::textarea` | `values` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TimeInput | `components::time_input` | `format` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TimeInput | `components::time_input` | `leading` | calls the function `Adornment::Icon`, which is code |
| TimeInput | `components::time_input` | `leading` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| TimeInput | `components::time_input` | `placeholder` | `match props.placeholder.live() { LiveValue::Static(None) => Reactive::Static(Some(format)), _ => props.placeholder, }` is code the format has no form for |
| TimeInput | `components::time_input` | `wiring` | calls the function `typed_field_wiring`, which is code |
| StandardToast | `components::toast` | `action_node` | `match spec.action.clone() { None => None, Some(ToastAction::Element(build)) => Some(build()), Some(ToastAction::Button { label, on_press }) => { let label_style = slot(ToastStyles::action_label()).overridden(styles.action_label.as_ref()); let label_node = ui! { text(style = label_style) { label } }; let button = runtime_core::pressable(vec![label_node], move \| \| { on_press(); dismiss_toast(id); }).with_style(slot(ToastStyles::action()).overridden(styles.action.as_ref())); Some(with_test_id!(button, crate::testing::part(test_id, "action")).into_element()) } }` is code the format has no form for |
| StandardToast | `components::toast` | `banner_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `body_node` | calls the method `.map()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `close_node` | `match spec.close.clone() { ToastClose::Off => None, ToastClose::Auto => { let glyph_slot: Rc < dyn Fn() -> SlotStyle < ToastStyles > > = { let(slot, styles) = (slot.clone(), styles.clone()); Rc::new(move \| \| slot(ToastStyles::glyph()).overridden(styles.glyph.as_ref())) }; let glyph = pill_icon(CLEAR_GLYPH, &glyph_slot); let button = runtime_core::pressable(vec![glyph], move \| \| dismiss_toast(id)).with_style(slot(ToastStyles::close()).overridden(styles.close.as_ref())).a11y_label(crate::labels::ui_labels().dismiss.clone()); Some(with_test_id!(button, crate::testing::part(test_id, "close")).into_element()) } ToastClose::Custom(look) => { let button = runtime_core::pressable(vec![look()], move \| \| dismiss_toast(id)).a11y_label(crate::labels::ui_labels().dismiss.clone()); Some(with_test_id!(button, crate::testing::part(test_id, "close")).into_element()) } }` is code the format has no form for |
| StandardToast | `components::toast` | `icon_node` | calls the function `pill_icon`, which is code |
| StandardToast | `components::toast` | `icon_slot` | `{ let(slot, styles) = (slot.clone(), styles.clone()); Rc::new(move \| \| slot(ToastStyles::icon()).overridden(styles.icon.as_ref())) }` is code the format has no form for |
| StandardToast | `components::toast` | `id` | `spec.id`: only a loop item's field can be read, or in a handler its payload's |
| StandardToast | `components::toast` | `main_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `message` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `slot` | `{ let values = values.clone(); move \| s: SlotStyle < ToastStyles > \| s.values(&values) }` is code the format has no form for |
| StandardToast | `components::toast` | `spec` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| StandardToast | `components::toast` | `text_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `title_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| StandardToast | `components::toast` | `values` | `let mut`: a mutable binding is local state |
| ToastCard | `components::toast` | `card` | calls the method `.exit()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastCard | `components::toast` | `content` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastCard | `components::toast` | `entry` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastCard | `components::toast` | `host_variant` | `props.variant`: only a loop item's field can be read, or in a handler its payload's |
| ToastCard | `components::toast` | `id` | `entry.id`: only a loop item's field can be read, or in a handler its payload's |
| ToastCard | `components::toast` | `render` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastCard | `components::toast` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastCard | `components::toast` | `test_id` | `entry.test_id.or(props.test_id)` on plain values is plain Rust: write `entry.test_id \|\| props.test_id` |
| ToastHost | `components::toast` | `card_id` | calls the function `crate::testing::part`, which is code |
| ToastHost | `components::toast` | `gap` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `placement` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `positioner` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `positioner_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `q` | calls the function `queue`, which is code |
| ToastHost | `components::toast` | `render` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `stack_style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| ToastHost | `components::toast` | `test_id` | `props.test_id`: only a loop item's field can be read, or in a handler its payload's |
| ToastHost | `components::toast` | `variant` | `props.variant`: only a loop item's field can be read, or in a handler its payload's |
| ToastHost | `components::toast` | `viewport` | calls the method `.viewport()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `align` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `anchor` | calls the method `.into_element()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `anchor_ref` | calls the function `Ref::new`, which is code |
| Tooltip | `components::tooltip` | `disabled` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `intent` | calls the function `TooltipIntent::new`, which is code |
| Tooltip | `components::tooltip` | `lp_handler` | `{ let intent = intent.clone(); long_press(LongPressRecognizer::default(), move \| \| intent.long_press()) }` is code the format has no form for |
| Tooltip | `components::tooltip` | `mut kids` | a `let` pattern other than a plain name |
| Tooltip | `components::tooltip` | `offset` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `open` | `intent.open`: only a loop item's field can be read, or in a handler its payload's |
| Tooltip | `components::tooltip` | `panel` | calls the function `crate::testing::part`, which is code |
| Tooltip | `components::tooltip` | `side` | calls the method `.get()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `styles` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Tooltip | `components::tooltip` | `text` | `props.text`: only a loop item's field can be read, or in a handler its payload's |
| Typography | `components::typography` | `content` | calls the method `.clone()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Typography | `components::typography` | `heading_level` | calls the method `.or_else()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Typography | `components::typography` | `inline` | a closure computing a value; pass the value, or a prop |
| Typography | `components::typography` | `node` | `match props.spans.live() { LiveValue::Static(spans) if spans.is_empty() => text(content), LiveValue::Static(spans) => styled_text(spans_to_runs(&spans)), LiveValue::Dynamic(spans) => styled_text(move \| \| spans_to_runs(&spans())), }` is code the format has no form for |
| Typography | `components::typography` | `role` | `match props.a11y_role.get() { Some(r) => Some(r), None if props.kind.get().is_heading() => Some(Role::Header), None => None, }` is code the format has no form for |
| Typography | `components::typography` | `style` | `match tone_axis.live() { LiveValue::Static(key) => style.raw("tone", key), live => style.raw_with("tone", move \| \| live.get()), }` is code the format has no form for |
| Typography | `components::typography` | `style` | `match(props.font.live(), props.lines.live()) { (LiveValue::Static(None), LiveValue::Static(None)) => style, (LiveValue::Static(f), LiveValue::Static(l)) => style.inline(inline(f, l)), (f, l) => style.inline_with(move \| \| inline(f.get(), l.get())), }` is code the format has no form for |
| Typography | `components::typography` | `style` | calls the method `.overridden()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Typography | `components::typography` | `style` | calls the method `.set()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item |
| Typography | `components::typography` | `styled` | `match role { Some(r) => styled.a11y_role(r), None => styled, }` is code the format has no form for |
| Typography | `components::typography` | `styled` | the macro `with_test_id!` is code |
| Typography | `components::typography` | `tone_axis` | `{ let(tone, muted) = (props.tone.clone(), props.muted.clone()); let pick = \| t: Option < ToneRef >, m: bool \| -> &'static str { match(t, m) { (Some(t), _) => t.key(), (None, true) => "muted", (None, false) => "default", } }; match(tone.live(), muted.live()) { (LiveValue::Static(t), LiveValue::Static(m)) => Reactive::Static(pick(t, m)), (t, m) => Reactive::Dynamic(std::rc::Rc::new(move \| \| pick(t.get(), m.get()))), } }` is code the format has no form for |
<!-- catalog gaps: end -->
