# Primitives-first design tool and declarative components

| | |
|---|---|
| Status | Implementing (phase 0 and most of phase 1 landed; section 12.0 lists what) |
| Version | 0.5.0 |
| Author | Design primitives architecture session (Opus), 2026-12-22 |
| LumiTask | Feature project [#3868](https://lumitask.app/lumi/idealyst/p/3868), one task per work package (section 12). Framework bugs it depends on: #3857, #3860, #3861, #3866 (section 11.5) |
| Supersedes | The model parts of [website-builder.md](website-builder.md) 0.3.1 (section 11 says which work packages carry over) |
| Design | Pending design (studio panels: token sets, themes and modes, component props) |

This is an architecture spec. It leads with the model and the spike
evidence; the work breakdown (section 12) uses the tech-spec layout.
Nicho answered the 0.1.0 questions on 2026-12-22 (D-10 to D-20,
section 13). Decisions and deviations agreed while the work packages
ran are D-21 to D-35. Nicho settled Q-10 on 2026-12-23 (D-36 to
D-40): props stay honest Rust types, `Reactive<T>` becomes a `Copy`
handle, and declarative bodies use typed combinators instead of
`.get()` (9.2). WP-V1 to WP-V3 carry it out; V1 and V2 are done (D-41
records the types V1 built). Callbacks and declarative
actions wait for Nicho (Q-11). `ui!` accepts G-3's
field holes since 2026-12-23. Gaps found during implementation
are listed in section 10.4.

## 1 Summary

**What Nicho asked for.** "The whole thing should be based on
primitives from the getgo … ditch idea ui entirely and focus on a suite
of primitives, tokens, styles and themes: 1:1 with what the framework
does. The bigger want is that we should support componentification
using a declarative language that components can export to (another
function of the `#[component]` macro) … interpreted by the runtime (for
the preview app at least). This limits what a component can do, but that
makes sense for design based components." Later notes, relayed by the
manager on 2026-12-22, are recorded as D-1 to D-9, and his answers to
the 0.1.0 questions as D-10 to D-20 (section 13).

**The verdict from the spike.** The architecture holds for
presentational and controlled components, and does not hold yet for
anything that keeps its own state, owns an overlay anchored to another
element, or runs timers.
- Of 14 real idea-ui components, 3 fit pass 1 as they are, 8 fit with
  changes (one of them, Modal, unverified), and 3 don't fit until pass 2
  (declarative signals) or later (section 6).
- Every "fits with changes" component would become a **controlled**
  component (the caller passes `checked` and gets `on_change(!checked)`),
  or swap an animator for a style transition. Nicho accepts neither for
  idea-ui: migrated components keep their props and their look (D-13,
  D-17), so those components stay Rust until the model can express them
  as they are.
- A scratch `#[component(declarative)]` built on the real `ui!` parser
  lowered Stack, Tag, Tabs, Checkbox, a controlled Collapsible and a
  controlled Field to the draft format. It refused today's Stack source,
  a Tooltip with local state, a two-way `Signal` prop and a borrowed
  key-event handler, each with a reason. Out-of-subset code fails to
  compile (section 6.2).
- **The biggest finding is not about the format.** Almost none of
  today's idea-ui is written in `ui!`: Button is all builder code, and
  even Stack builds its style with `let` statements. So the macro export
  can't pick up idea-ui as it is. idea-ui's source is rewritten in the
  subset, keeping each component's props (D-13); pure `let` bindings
  over props are allowed so that rewrite stays close to today's code
  (D-10). A component that can't be expressed without changing its
  props or look stays Rust and goes on the declarative gap list
  (section 10.3), which drives the next extensions of the model.

**The proposal in five lines.**
1. The design model's vocabulary is the framework's own: its builtin
   primitives, style properties, states, breakpoints and token kinds,
   read from the framework (the catalog's primitive table and
   `style_property_kinds`) and pinned to it by tests.
2. A project declares its own **token set**, **themes** and **modes**
   (light and dark share the theme's tokens) as data. A theme can extend
   another and carries **tone groups** with derived shades (D-14). They
   map onto core's `install_tokens`, `ThemePalette` and
   `system_color_scheme`, with no idea-theme.
3. A **declarative component** is typed props, slots, sheets and a body
   of primitives and components with bindings, conditions, repeats and
   events as named actions. In pass 1 it is a pure function of its props.
4. The design-live walker becomes an **interpreter** for these
   definitions: preview, live studio, static publish (SSR), and later
   server-driven UI.
5. `#[component(declarative)]` lowers a strict `ui!` body to the format
   through the existing catalog path. The catalog reports, for every
   component, whether it is declarative and why not. design-codegen does
   the reverse, with a round-trip test.

**Goals.**
- A demo project with a small component library, built primitives-first
  in the declarative format and shown in the live preview, is the
  phase 1 acceptance target (section 10).
- Every primitive, prop, style property and token concept the framework
  has is either in the model 1:1 or listed as "not data", with the
  reason (section 3).
- Token sets, themes, and light and dark modes as data, 1:1 with core
  (section 4).
- The live studio layout (0b69941c4), images and upload (738040174) and
  the live preview keep working (section 11.2).
- idea-ui's components migrate to the declarative model with their props
  and look unchanged, except those the model can't express yet; those
  stay Rust and are listed, with reasons, on the declarative gap list
  (sections 10.2 and 10.3, D-13).

**Non-goals.**
- **Declarative signals in pass 1.** Nicho: "First pass no declarative
  signals, the implementation will take a bit of work." The format
  reserves room for them (section 5.9) and pass 2 is sized separately.
- **A full expression or action language.** Only the extension points
  are designed (section 5.9).
- **Migrating format-2 designs.** They are an unreleased prototype (D-5).
- **SDK capabilities (camera, location).** Section 11.4 sketches the
  hooks only.
- **Changing idea-ui's props or look to make a component fit.** A
  component that would need either stays Rust (D-13, D-17). Checkbox,
  Switch, Tabs and Collapsible stay Rust until pass 2.
- **Migrating idea-ui-layout, idea-ui-nav and idea-ui-mail.** Their
  components get catalog verdicts like everything else (section 7), but
  their migration is not in this spec's work packages.
- Visual drag-and-drop editing. The agent still edits; the person points
  and comments.

## 2 The architecture at a glance

```
 framework (Rust)                         design tool (data)
 ───────────────                          ─────────────────
 builtin primitives ──┐                   design/tokens.json      token set
 StyleRules + states ─┼─▶ framework  ──▶  design/themes/*.json    themes + modes
 token kinds ─────────┘   manifest        design/**/*.component.json   declarative components
                          (generated,     design/**/*.screen.json      screens (components with no props)
                          test-pinned)    design/*.app.json            routes, navigator, site
                                │
 #[component(declarative)] ──lower──▶ catalog DeclarativeEntry ─┐
 every #[component] ─────────lower──▶ catalog verdict (yes / no + why)
                                                                │
                     ┌───────────── interpreter (design-live) ◀─┘
                     │  preview iframe · live studio · SSR publish · server-driven UI (later)
                     └─ codegen (design-codegen) ──▶ #[component(declarative)] + ui! + component_styles! + #[derive(Tokens)]
```

Three rules hold the shape together:
- **One vocabulary.** The model never invents a primitive, prop or style
  property the framework lacks. When the model needs one, it lands in
  the framework first (§3 of AGENTS.md), and the manifest picks it up.
- **One lowering, two callers.** The function that turns `ui!` into the
  format is a plain library used by the macro (to refuse) and by the
  catalog scan (to export and classify), like `runtime-macros-parse`
  today.
- **Data at run time, Rust at build time.** The interpreter runs
  definitions in previews and publish. An app built for production runs
  the generated Rust, so the format costs a shipped app nothing.

## 3 The primitive model, 1:1 with the framework

### 3.1 Where the vocabulary comes from

Today there are three partial lists of primitives, and they disagree:
- `canonical_primitive` (`crates/runtime/macros-parse/src/primitives.rs:24-51`):
  18 lowercase `ui!` tags.
- The catalog's primitive table (`crates/mcp/catalog/src/primitives.rs`):
  23 entries, including `Pressable`, `TextArea`, `Portal`, `Repeat` and
  `Switch` (the reactive match), with props as name, type string and doc.
- The design model's `PRIMITIVES` (`crates/design/model/src/lib.rs:20`):
  `view`, `scroll_view`, `text`, `image`, `icon`.

The proposal makes one **framework manifest**, generated from the
catalog's primitive table and `style_property_kinds()`
(`crates/runtime/shared/src/style_properties.rs`), with three additions
the catalog lacks:
- each prop's **kind** (text, bool, number, choice with its variants,
  token-or-literal colour or length, icon, image source, event with its
  argument kinds, slot), instead of a type string;
- each enum's **variant list** and each struct value's **schema**
  (Shadow, Gradient, Transform, TrackSize, GridPlacement, Transition,
  FontScale, PresenceAnim);
- a **data/not-data** mark per prop, with the reason.

Tests pin it: every `canonical_primitive` tag is in the manifest; every
`StyleRules` field is in it (the existing coverage test on
`style_property_kinds` already does this for styles); and every
manifest primitive the model allows has a `ui!` tag. Finding F-1 (section
6.3) is the first gap this test would catch.

**As built (WP-A, 77ea551d9):** `crates/design/manifest`. Its feature
flags record framework pieces that may be missing, and all of them are
present now: `arm_breakpoints` (#3861, d84a10caa), `viewport_units`
(#3866, 73b048015), `display_none` (#3860, b95eae2f6) and
`object_position` (9a77992e6). The flags stay, so a model never holds a
shape the linked framework can't draw. The catalog's table lists every
inline prop of every primitive (74a285c28, #3902; G-9 closed), so the
manifest has view `container` and text_input `placeholder_color` and
`content_sensitivity`; text styled runs are listed as not data until
#3920.

### 3.2 Primitives

Kinds used below: **D** plain data; **E** event (a named action in the
model); **X** not data, with the reason in section 3.6. "Common" means
the props every glue-wrapped primitive takes (3.3).

| Primitive | `ui!` tag | Props in the model (D) | Events (E) | Not in the model (X) |
|---|---|---|---|---|
| `view` | yes | children, `safe_area`, `focusable`, `preserves_focus`, `container` (inline, `container = true\|false`, a bool literal; 74a285c28), common | `on_hover(bool)`, `on_focus(bool)`, `on_focus_change(bool)` | `on_touch`, `on_wheel`, `on_key_down`/`on_key_up`, `on_file_drop` (handlers that return an outcome), `on_text` (returns nothing, but borrows its `TextEvent`), `bind`, `on_mount` (an element handle) |
| `keyboard_avoiding_view` | yes | children, `behavior`, `animated`, `safe_area`, common | none | `bind` |
| `text` | yes | `content` (literal, prop read or template), `selectable`, common | none | styled runs (a `TextRun` list, `text(runs = …)` in `ui!` since 2026-12-23; not data until #3920's data form lands), `on_link` (returns a `LinkAction`), `bind` |
| `button` | yes | `label`, `disabled`, `leading_icon`, `trailing_icon`, common | `on_click` | structured `=> output` actions, `bind` |
| `pressable` | yes (F-1, #3857, f285e4836) | children, `disabled`, `a11y_state`, `preserves_focus`, `activation`, common | `on_click`, `on_hover(bool)`, `on_focus(bool)` | `bind` |
| `image` | yes | `src` (URL or `/assets/<name>`), `alt`, `loading` (`ImageLoading`), `fetch_priority` (`FetchPriority`), `intrinsic_size` (width and height before decode; all three from cc88954d0, #3859), common | `on_load(width, height)`, `on_error` | `asset` (a static Rust item; the model names the asset path instead), `bytes`, `srcset` (opaque, `code_expression`, G-2), `alt_reactive` closure, `bind` |
| `icon` | yes | `data` (an icon by catalog name, `lucide::x`), `color`, `stroke`, `animate`, `draw_in`, `size`, common | none | `.data(closure)`, `bind` |
| `text_input` | yes | `value`, `placeholder`, `placeholder_color`, `secure`, `keyboard`, `content_sensitivity`, `return_key`, `disabled`, `autofocus`, common | `on_change(text)`, `on_focus(bool)`, `on_blur` (always `Allow`) | `on_key_down`, `on_paste` (borrowed payloads), `bind` |
| `text_area` | yes (F-1, #3857, f285e4836) | `value`, `placeholder`, `placeholder_color`, `min_rows`, `max_rows`, `wrap`, `return_key`, `autofocus`, `disabled`, common | `on_change(text)`, `on_selection_change(start, end)` | `on_key_down`, `on_paste`, `bind` |
| `toggle` | yes | `value`, `disabled` | `on_change(bool)` | none |
| `slider` | yes | `value`, `min`, `max`, `step`, `disabled` | `on_change(number)` | none |
| `scroll_view` | yes | children, `horizontal`/`axis`, `safe_area`, `bounces`, `always_bounce`, `end_reached_threshold`, common | `on_scroll(x, y)`, `on_end_reached` | `bind` |
| `activity_indicator` | yes | `size`, `color`, common | none | `size_reactive` closure |
| `link` | yes | children, `external` or `url`, a **route by id** (the model's app routes) with an optional in-page `anchor` (href `path#name`), common | `on_activate` | `route: &Route<P>` and typed `params` (generic Rust values; the model names a route id and static params instead) |
| `flat_list` | yes | a **row template** over a list prop (`for` with a key; not in format 3 yet, so the interpreter draws a `flat_list` empty with a note, G-1), `gap`/`main_spacing`/`cross_spacing`, `overscan`, `axis`, `lanes`, `safe_area`, insets, thresholds, `anchor`, fixed row size | `on_scroll`, `on_end_reached`, `on_start_reached`, `on_at_end(bool)` | `key`/`size`/`render` closures over a generic `T` (become the template, its key expression and a fixed size), measured row sizes, `on_handle` |
| `overlay` | yes | children, `placement`, `backdrop`, `backdrop_style`, `trap_focus`, `click_through`, `layer`, `style` | `on_dismiss` | `on_handle` |
| `anchored_overlay` | yes | children, `side`, `align`, `offset`, `collision_insets`, `backdrop`, `backdrop_style`, `trap_focus`, `layer`, `style`, and `target` **as a node id in the same definition** | `on_dismiss` | `target` as a `Ref` from outside the definition (Menu's case, section 6) |
| `presence` | yes | one child, `present`, `enter`, `exit` (`PresenceAnim`), common except `bind` (`style` is accepted and ignored: presence has no box of its own) | none | `on_handle` |
| `graphics` | yes | none | none | the whole primitive: `on_ready` hands out a native GPU surface |
| `when` | yes | the model's `if` node (3.4) | | the closure form |
| `portal` | no tag | `target` viewport placement or named target, `trap_focus`, `layer` | `on_dismiss` | anchor by `Ref` |
| `virtualizer`, `virtual_grid` | no tag | grids as row/cell templates with fixed sizes, `frozen`, `overscan` | `on_scroll` | count/size/render closures, recycled render |
| `swap_navigator`, `stack_navigator`, `navigator_outlet` | no tag | the app model's `navigator`, routes and outlet (already in `app.json`) | | `.screen` render closures, `screen_behavior` |
| `lazy`, `repeat` | internal | none (a static `for` covers `repeat`) | | code-splitting futures |

Decisions this table implies:
- **Pass 1 allows all tagged primitives except `graphics`**, which
  includes `pressable` and `text_area` (their tags landed in f285e4836,
  #3857; F-1). A primitive
  without a `ui!` tag can't be in the model, because codegen must be
  able to write it back.
- **Element refs become node ids**, and only inside one definition.
  `anchored_overlay(target = "trigger")` names a node of the same
  component. That makes Popover-style components possible in pass 1
  when trigger and panel live in one definition.
- **Events whose handler returns a value** (`on_key_down` returns
  `KeyOutcome`, `on_blur` returns `BlurOutcome`) are not actions, since
  an action can't answer. They stay out until pass 2's action language
  can return an outcome.

### 3.3 Props every primitive shares

| Prop | Kind | In the model |
|---|---|---|
| `style` | a sheet slot with axis bindings (5.4), or none | yes |
| `test_id` | text | generated from the node id, as today (`design-live` tags each node) |
| `a11y_label`, `a11y_hint` | text | yes, and replaceable: a literal in a definition is a default the caller can override |
| `a11y_role` | choice over `Role` (Button … Region, 40 values) | yes |
| `a11y_hidden` | bool | yes |
| `a11y_traits` | set of choices over `AccessibilityTraits` (SELECTED … CURRENT) | yes |
| `live_region` | choice `Polite`/`Assertive` | yes |
| `accessibility.actions` | named handlers | events (E) |
| `bind`, `on_handle` | element handle | no (X) |

Not every primitive takes `bind` (74a285c28, `prim_surface` in
`macros-expand/src/ui.rs`): `toggle`, `slider`, `activity_indicator`,
`link`, `flat_list`, `graphics`, `presence` and the overlays don't. The
overlays, `presence` and `graphics` hand out their handle through
`on_handle` instead, chained after the call. The overlays take only
`style` of the props above. Either way the handle is X, so the model
is the same.

### 3.4 Structure: conditions, repeats, slots, fragments

| Framework | Model node | Notes |
|---|---|---|
| `if` / `when` (static or reactive) | `{"if": expr, "then": [...], "else": [...]}` | `if let Some(x) = slot` becomes an optional slot (5.3) |
| `match` / `switch` on a choice | `{"match": expr, "arms": {"Variant": [...], "_": [...]}}` | arms name choice keys; no guards |
| `for x in list, key = …` (keyed) | `{"for": expr, "as": "x", "key": expr, "body": [...]}` | the list is a list prop; the key is a field of the item |
| fragment | a list of nodes anywhere a node goes | no wrapper, as `ui!` flattens |
| `fill_slot` / `slot_outlet` (marker-typed slots) | not in the model | they are app-wide composition by Rust type, not a component's children |
| `dynamic(...)` holes | not in the model | arbitrary rebuild closures |

### 3.5 Styles

A model sheet is the data form of a `component_styles!` slot (or a
`stylesheet!`), with the same layers in the same order.

**Value forms**, 1:1 with `runtime_shared::style`:

| Framework type | Model value |
|---|---|
| `Tokenized<Color>` | `{"token": "color-surface"}` or `{"color": "#RRGGBB" \| "#RRGGBBAA" \| "rgba(…)" \| named}` |
| `Tokenized<Length>` | `{"token": "spacing-md"}`, `{"px": 12}`, `{"percent": 50}`, `{"auto": true}`, `{"full": true}`, `{"fit_content": true}`, and the viewport units #3866 added to `Length` (`{"vh": 100}`, `{"vw": 50}`, `{"dvh": 100}` and the rest of that set, named as the snake-case `Length` variants) |
| `Tokenized<f32>` | `{"token": …}` or `{"number": 0.5}` |
| plain `f32`/`i32`/`u32` (aspect ratio, z-index, max lines) | `{"number": n}` |
| `bool` (underline, strikethrough) | `{"bool": b}` |
| an enum of unit variants (table below) | `{"choice": "Variant"}`, the Rust variant name as written (`{"choice": "Row"}`) |
| an enum with payload variants (`Length`, `TrackSize`, `Easing`) | one key, the variant in snake case, holding its payload, `true` for a unit variant: `{"px": 12}`, `{"minmax": [a, b]}`, `{"ease_out": true}` |
| bit flags | `{"list": [{"choice": "TOP"}, …]}` |
| `Shadow`, `Gradient`, `Transform` list, `TrackSize` list, `GridPlacement`, `Transition`, `FontScale`, `transform_origin`, `FontFamily::System`/`Monospace` | the struct as JSON, with token-or-literal colours inside |

Framework enums keep their Rust variant names; only a component's own
choice props and axes use snake keys (D-25, 5.2). The forms are in
`crates/design/model/src/v3/value.rs`, checked against the manifest's
traced shapes, so a variant the framework adds is valid at once.

**Raw values are allowed** (D-11): every literal the framework takes is
a model value, as well as tokens. A token is a style variable, not the
only legal value. The design check doesn't refuse raw lengths or
colours. It runs the existing `theme-only` lint rule
(`crates/tools/lint/src/rules/theme_only.rs`) over model sheets, which
warns on a literal colour or a literal on a spacing or type-scale
property, the same advice hand-written Rust gets. It is a warning
only: format 3 has no `strict_theme` and no raw-value error. The
website-builder's D-16 refusal and its Q-14 are superseded.

**Properties.** All 116 `StyleRules` fields, by group. The model uses the
framework's names; the macro's shorthands (`padding`, `padding_horizontal`,
`margin…`, `border_radius`, `border_width`, `border_color`) are accepted
on input and stored expanded, as `stylesheet!` does.

| Group | Properties | Value |
|---|---|---|
| Colour and fill | `background`, `background_gradient`, `color`, `caret_color`, `opacity` | colour / gradient / number |
| Layout mode | `display` (Flex, Grid), `flex_direction`, `flex_wrap`, `justify_content`, `align_items`, `align_content`, `align_self` | choice |
| Flex sizing | `flex_grow`, `flex_shrink`, `flex_basis`, `gap`, `row_gap`, `column_gap` | number / length |
| Grid | `grid_template_columns` (TrackSize list), `grid_row`, `grid_column` (GridPlacement) | struct |
| Size | `width`, `height`, `min_width`, `min_height`, `max_width`, `max_height`, `aspect_ratio` | length / number |
| Spacing | `padding_top/right/bottom/left`, `margin_top/right/bottom/left` | length |
| Border | four `border_*_radius`, four `border_*_width`, four `border_*_color`, `border_style` (Solid, Dashed, Dotted) | length / number / colour / choice |
| Position | `position` (Relative, Absolute, Sticky), `top`, `right`, `bottom`, `left`, `z_index` | choice / length / number |
| Text | `font_family`, `font_size`, `font_weight` (Thin … Black), `font_style`, `line_height`, `letter_spacing`, `font_scale`, `text_align`, `text_transform`, `underline`, `strikethrough`, `max_lines`, `text_shadow` | mixed |
| Effects | `shadow`, `transform`, `transform_origin`, `object_fit` (Fill, Contain, Cover) | struct / choice |
| Scroll | `overflow`, `overscroll_behavior`, `scrollbar` | choice |
| Interaction | `cursor` (16 values), `user_select`, `pointer_events` | choice |
| Transitions | 35 `*_transition` fields | `{"duration_ms": n, "easing": {"ease_out": true}}` (`Easing` has a payload variant, `cubic_bezier`, so it takes the payload-enum form) |

Properties the framework doesn't have are not in the model either: no
keyframe animation, filter, outline, grid rows or areas, background
image, or white-space control. Three gaps were closed in the framework
first and the manifest has picked each up: `object_position`
(website-builder WP-25, 9a77992e6), `display: none` (#3860, b95eae2f6;
it replaces website-builder P2-4's `DisplayKind::None`), and viewport
lengths (#3866, 73b048015).

**Layers**, in the framework's precedence order (lowest first):

| Layer | Framework | Model sheet key |
|---|---|---|
| base | `base (t) {…}` | `"base"` |
| breakpoints | `breakpoint sm/md/lg/xl`, min-width, mobile-first | `"breakpoints": {"md": {…}}` |
| container queries | `container (min_width: 400px)`, web only today | `"containers": {"400": {…}}` |
| variant axes | `variant axis { #[default] a, b }` / `component_styles!` `axis` | `"axes": {"size": {"default": "md", "arms": {"sm": {…}}}}`; an arm may hold its own `"breakpoints"` (below). Axes merge **alphabetically by axis name**, as `StyleSheet` merges them, not in the order the file declares them: when two axes set one property, the later name wins (D-30) |
| states | `state hovered/focused/pressed/disabled` (fixed order; disabled suppresses the other three) | `"states": {"hovered": {…}}` |
| compounds | `compound (a: x, b: y)` | `"compounds": [{"when": {"a": "x", "b": "y"}, "rules": {…}}]` |
| per-instance overrides | `SlotOverride` / `styles` prop | the caller's `restyle` on a node (base and arms) |

States are automatic (`:hover` and friends on web, `StateBits` on
native); `disabled` follows the primitive's `disabled` prop. "Selected",
"active", "checked" and "invalid" are not states in the framework: they
are author axes driven by props, and so in the model (Tabs' `active`
axis in section 6).

**Breakpoints inside an axis arm.** Since #3861 (d84a10caa), a variant arm can
carry its own breakpoint blocks in Rust (`text_right(_t) { …;
breakpoint lg { … } }`), and SSR emits them as media-query CSS. The
model sheet allows the same shape, so an arm's rules can change with
width:

```json
"axes": { "side": { "default": "text_left", "arms": {
  "text_right": { "flex_direction": {"choice": "RowReverse"},
                  "breakpoints": { "lg": { "background_gradient": { … } } } } } } }
```

An arm's `"breakpoints"` key holds breakpoint name to rules, like the
sheet's own; the arm's rules apply first, then its breakpoints in
mobile-first order, all inside the arm's place in the layer order. The
check refuses a nested `"breakpoints"` inside an arm's breakpoint, and
refuses the key entirely when the manifest's `arm_breakpoints` flag is
off (a framework without #3861), so the model never holds a shape the
framework can't draw.

Breakpoint thresholds (`install_breakpoints`) are app-wide; the model's
app file may set them once.

### 3.6 What can't be data, and why

| Framework feature | Why not | What the model does instead |
|---|---|---|
| Element handles (`bind`, `on_handle`, `on_mount`, `Ref<…>` props) | a live platform node that exists only at run time | node ids for overlay anchors inside one definition; nothing else in pass 1 |
| Closures that return elements (`render`, `then`/`otherwise` thunks, navigator `.screen`) | `Element` is single-use; these are templates | the body tree is the template; `for` binds the item |
| Generic values (`flat_list` `T`, link `params: P`) | type-erased Rust types | list props of records the definition declares; route ids |
| Sheet parts as Rust expressions over `t` | arbitrary code | literal or token values only; the sheet lowering refuses expressions |
| `extend(fn)` hooks and idea-theme's open tone registry | Rust that loops over app-registered tones | a theme **tone group** (4.2) and a `tone` prop over it; sheets use **token templates** (`{"token": "intent-{tone}-solid-bg"}`), and the check proves every tone in the group defines every token the templates name (D-14). A template can be written in data today but not in Rust: no `component_styles!` form binds the tone inside an arm yet (D-27, WP-Y2) |
| `ComputedLayer`, `inline_with`, `StyleProp::Dynamic` | per-instance closures | an axis or an override bound to a prop |
| Reading a resolved style back (idea-ui tints native icons and spinners this way) | code that inspects a style | the icon's own sheet sets `color`; every backend honours it since WP-0b (F-3, D-35) |
| `AnimatedValue` animators bound to handles | imperative animation | style transitions and `presence` enter/exit, both data. Anything else keeps the component in Rust (D-17); declarative animation is a later pass (5.9) |
| Layout measurement (`on_layout`), timers, global key and pointer registries | imperative, stateful | pass 2 and later (section 12.3) |
| `graphics`, `lazy`, image `bytes`, `asset` items | platform surfaces, futures, binary, static Rust items | none; images by path or URL |
| Event handlers that return a value | an action can't answer | none in pass 1 |
| Computed tokens (radius pill, soft-bg hover) | derived by code from other tokens | a theme `derive` formula over a closed function set (4.2), or a plain value; `{"full": true}` for pill radius |

## 4 Tokens, themes and modes

### 4.1 What the framework does today (verified)

- **Core is token-only.** `install_tokens` and `update_tokens` take
  `TokenEntry{name, value}` with `TokenValue::{Color, Length, Number}`
  (`crates/runtime/shared/src/style.rs:4525-4580`). There are no shadow,
  font-weight, duration or typography tokens. Each token name is its own
  signal in `TOKEN_REGISTRY`; an equal value wakes nobody.
- **Web** writes tokens as CSS custom properties, and rules use
  `var(--name, fallback)`, so a theme switch is one write per changed
  token. **Native** re-applies each mounted styled node through the
  theme driver's cohorts (`crates/runtime/vocabulary/src/theme.rs:764`).
- **Typed vocabularies.** `#[derive(Tokens)]` (runtime-vocabulary, not
  idea-theme) turns a struct of groups into kebab names
  (`colors.surface_alt` renamed `color` → `color-surface-alt`) and a
  `TokenVocabulary`, so `stylesheet! { X<Theme> {…} }` writes
  `t.color.surface_alt` and gets a `Tokenized::Token{name, fallback}`.
  Name clashes are compile errors; `claim_token_names` panics at run time
  if two owners claim one name.
- **Modes already exist in core.** `ThemePalette{name, scheme, tokens}`
  is a named token set (`style.rs:4547`). `Tokens::follow_system(light,
  dark)` installs the one matching the OS, follows
  `system_color_scheme()` (a signal), and declares both as palettes, so
  a static page carries a `prefers-color-scheme` block for each and
  shows the right one with no script
  (`crates/runtime/vocabulary/src/tokens.rs:440-480`).
  `install_reactive(select)` switches by any signal.
- `color_scheme()` is a plain read of the OS preference;
  `system_color_scheme()` is the reactive one
  (`crates/runtime/shared/src/host.rs:285-300`).
- `install_theme`, `light_theme`, `dark_theme`, tones and `app_theme!`
  are idea-theme's layer on top. The model doesn't need them.

So the manager's summary was right except on two points: modes are
already a core feature (palettes plus `follow_system`), and a reactive
scheme signal exists.

### 4.2 The model

**Token set** (`design/tokens.json`), one per project. It names the
tokens and their kinds, grouped, and is what styles may reference.

```json
{
  "format": 3,
  "kind": "tokens",
  "name": "AppTokens",
  "groups": {
    "color":   { "background": "color", "surface": "color", "text": "color", "text_muted": "color",
                 "border": "color", "primary": "color", "on_primary": "color", "danger": "color" },
    "spacing": { "xs": "length", "sm": "length", "md": "length", "lg": "length", "xl": "length" },
    "radius":  { "sm": "length", "md": "length", "pill": "length" },
    "type":    { "body_size": "length", "heading_size": "length", "body_line": "number" }
  }
}
```

- A token's runtime name is `<group>-<token>` in kebab case
  (`color-text-muted`): exactly what `#[derive(Tokens)]` produces for a
  struct with these group fields, so styles reference
  `{"token": "color-text-muted"}` with no mapping table.
- Kinds are the framework's three: `color`, `length`, `number`.
- Codegen emits a `#[derive(Tokens)]` struct (with
  `#[tokens(default = …)]` from the default theme), so hand-written
  `stylesheet!`s use the same tokens through `t.color.text_muted`.
- **Keyword names (G-7, closed in b687e064f):** a group or token named
  after a Rust keyword, like this example's `type`, is a raw field,
  `pub r#type`. `#[derive(Tokens)]` drops the `r#` when it names the
  tokens (`type-body-size`, the model's name), sheets read
  `t.r#type.body_size()`, and the lowering strips the `r#` back. `gen`
  is raw too. `self`, `Self`, `super` and `crate` have no raw form and
  are refused by name. `design_new`'s starter token set (D-32), which is
  this example, generates a module that compiles
  (`g7_the_starter_token_set_generates_a_module_that_compiles`).

**Theme** (`design/themes/<name>.theme.json`): values for the token set,
with modes.

```json
{
  "format": 3,
  "kind": "theme",
  "name": "brand",
  "tokens": {
    "spacing-xs": {"px": 4}, "spacing-sm": {"px": 8}, "spacing-md": {"px": 12},
    "spacing-lg": {"px": 16}, "spacing-xl": {"px": 24},
    "radius-sm": {"px": 4}, "radius-md": {"px": 8}, "radius-pill": {"full": true},
    "type-body-size": {"px": 15}, "type-heading-size": {"px": 28}, "type-body-line": {"number": 1.45}
  },
  "modes": {
    "light": { "scheme": "light", "tokens": {
      "color-background": {"color": "#F7F8FA"}, "color-surface": {"color": "#FFFFFF"},
      "color-text": {"color": "#14161A"}, "color-text-muted": {"color": "#5B6270"},
      "color-border": {"color": "#DADDE3"}, "color-primary": {"color": "#3355FF"},
      "color-on-primary": {"color": "#FFFFFF"}, "color-danger": {"color": "#D12C3C"} } },
    "dark": { "scheme": "dark", "tokens": {
      "color-background": {"color": "#0F1115"}, "color-surface": {"color": "#171A20"},
      "color-text": {"color": "#ECEEF2"}, "color-text-muted": {"color": "#9AA1AE"},
      "color-border": {"color": "#2A2F38"}, "color-primary": {"color": "#7B93FF"},
      "color-on-primary": {"color": "#0F1115"}, "color-danger": {"color": "#FF6B78"} } }
  },
  "default_mode": "system"
}
```

- **Shared tokens are set once** on the theme. A mode overrides only what
  differs, usually colours. A mode may also override a shared token.
- **Modes are extensible**: `high_contrast` with `"scheme": null` is a
  palette reachable by explicit selection only, as `ThemePalette` allows.
- `default_mode`: `system` (follow the OS), or a mode name. `system`
  needs a mode with the light scheme and one with the dark scheme. When
  `default_mode` is absent, the theme starts in `system` if it has both
  schemes, else in its first mode (D-23).
- A theme has at least one mode; a theme with none is refused (D-23).
- Theme values are literals. A `{"token": …}` value is refused: one
  token computed from another is a `derive` (4.3, D-23).
- An app names its themes; one is the default. A screen or component
  never carries a theme of its own (the prototype's per-screen theme
  conflict check goes away). The format-3 app file is
  `design_model::v3::app` (D-32).
- Token sets and themes change through edit ops, as definitions do:
  `TokenSetOp` with `apply_token_set`, and `ThemeOp` with `apply_theme`
  (`crates/design/model/src/v3/theme.rs`), which design-mcp's
  `design_edit` uses (D-23).

**Checks**, as errors:
- every token in the set has a value in every mode (base plus override);
- every value has the token's kind, and is a literal;
- no theme or mode names a token outside the set;
- every `{"token": …}` in any sheet or prop names a token in the set,
  with the right kind for the property;
- token templates (`intent-{tone}-solid-bg`) resolve for every tone of
  the group the prop names (4.3);
- every `extends` chain ends, with no cycle, and every `derive` formula
  parses, uses only the closed functions and refers to tokens that exist
  (4.3).

**Runtime (interpreter and generated code, the same calls):**
1. Build `base ∪ mode` entries per mode as `ThemePalette`s and call
   `install_theme_palettes`.
2. Install the starting mode with `install_tokens`: the mode
   `system_color_scheme()` reports when `default_mode` is `system`.
3. Follow the scheme signal, or a studio or app switch, with
   `update_tokens`. Generated code uses `AppTokens::follow_system(light,
   dark)` or `install_reactive`, which do exactly this.
4. Static publish writes both palettes' `prefers-color-scheme` blocks, so
   a published page follows the reader's OS with no script.

As built (WP-D, `design_live::theme`): a colour token installs as the
resolved CSS string (`TokenValue::Color(Color("#RRGGBB"))`), since
`TokenValue::Color` takes a string and `derive` already gives
`#RRGGBB[AA]`. A switch writes only the tokens whose value changes.

**Preview.** The studio footer gains a mode switch (Light, Dark, Both
side by side, System) and a theme picker when the app has several
themes. "Both" doubles the frames; the existing view modes multiply
with it. A mode or theme switch is `update_tokens` in each frame, so it
keeps state and scroll.

**Relation to idea-theme.** None is required. A project that wants
idea-ui's look uses idea-theme's token set, theme and tone groups as
data (WP-S produces them from `IdeaThemeDefaults`), but nothing in the
tool assumes it. This replaces website-builder's D-16 and Q-13
assumption that model sheets use idea-theme's tokens (section 11.1).

### 4.3 Theme extension, tone groups and derived tokens

Decided by D-14. This is how idea-theme's open tones and Rust-computed
shades become data, which migrated idea-ui components need (section
10.2).

**`extends`.** A theme may name one other theme. It inherits that
theme's `tokens`, `modes`, `tones` and `derive`, and adds or overrides
keys in each. This is the data form of idea-theme's `extend`. Resolution
is base first, then each extension in order, key by key; a mode in the
extension overrides only the keys it sets. A tone group's `tokens` list
is the **union** of the base's and the extension's, so an extension can
add a token every tone must define but can't drop one components may
read (D-23). The check refuses a cycle, an unknown base, and a token the
base's token set doesn't have unless the extension's token set declares
it.

**Tone groups.** A theme's `tones` holds named groups. A group names the
tokens every tone in it must define, then the tones:

```json
{
  "format": 3, "kind": "theme", "name": "acme", "extends": "idea",
  "tones": {
    "intent": {
      "tokens": ["solid-bg", "solid-fg", "soft-bg", "soft-fg", "border", "hover-bg", "ghost-fg"],
      "members": {
        "brand": { "solid-bg": {"color": "#7A3CFF"}, "solid-fg": {"color": "#FFFFFF"},
                   "soft-bg": {"color": "#F0E8FF"}, "soft-fg": {"color": "#4B1FA8"},
                   "border": {"color": "#C9B0FF"}, "ghost-fg": {"color": "#5A2BD0"} }
      }
    }
  },
  "modes": { "dark": { "tones": { "intent": { "brand": { "solid-bg": {"color": "#9C6BFF"} } } } } },
  "derive": { "intent.*.hover-bg": "mix(intent.*.solid-bg, black, 10%)" }
}
```

- A tone token's runtime name is `<group>-<tone>-<token>`
  (`intent-brand-solid-bg`), installed like any other token, so sheets
  read it with `{"token": …}` or a template.
- Here `acme` extends `idea` (idea-theme as data), keeps its tones
  (primary, danger, …) and adds `brand`. Modes override tone values like
  any other token. A mode can't add a tone member: members are declared
  on the theme's `tones`, and a mode only overrides their values (D-23).
- **A component prop typed `{"tone": "intent"}`** (Rust: see 9.4)
  accepts any member of that group in the active theme, including tones
  an extension adds. Its sheet arms use templates such as
  `{"token": "intent-{tone}-solid-bg"}`, where `{tone}` is the prop's
  value. Templates work in data definitions and the interpreter; the
  Rust side (lowering from `component_styles!`, and codegen back to it)
  handles literal tone keys only until WP-Y2 adds a sheet form that
  binds the tone (D-27).
- **The completeness check** proves that every member of every group
  defines (directly, by `derive`, or by inheritance) every token in the
  group's `tokens` list, and that every token a component's templates
  name over that group is in the list. So any tone a theme defines works
  in every component that takes the group, which is what idea-theme's
  "all seven methods are required" rule enforces in Rust today.
- App-registered Rust tones (`register_tone`, `app_theme! { tones: […]
  }`) keep working with migrated components: a registered tone installs
  its tokens under the same names, so the templates resolve (WP-S).
- **idea-theme's groups** (WP-S, D-29) are `intent` (the seven intents,
  eight tokens each, including `soft-bg-hover` and `soft-bg-pressed`)
  and `palette` (the twelve hues, six tokens each), with token names as
  the Rust `#[derive(Tokens)]` set gives them. A registered tone
  installs under both groups (`intent-<key>-<token>` and
  `palette-<key>-<token>`), and each built-in intent also has
  `palette-<intent>-*` members, formulas naming its `intent` tokens, so
  a categorization template over `palette` reaches every tone.

**In Rust** (WP-Y, D-28), a `#[derive(Tokens)]` struct declares a tone
group as `#[tokens(tones)] intent: ToneGroup<Intent>`, where `Intent` is
a token struct of the group's tokens. A sheet reads a member with
`t.intent(tone).solid_bg()`, where `tone` is any `ToneKey` (`&str`,
`String`, `&T`, idea-theme's `ToneRef`). Names are
`<prefix-><path-to-group>-<key>-<token>`. When the key isn't a member,
the fallback is the default theme's member for that key, else the
group's first member, and a debug build warns once per unresolved
(group, key). Tone names are built at run time through an interner, so
they are not in the set's `NAMES`/`PATHS` tables, and
`claim_token_names` covers the static names only.

**`derive`.** A token or a tone token may be computed from others by a
formula, instead of Rust code. Keys name a token (`color-border-strong`)
or a tone token pattern (`intent.*.hover-bg`, where `*` stands for each
member of the group, also members an extension adds). Formulas are
strings in a closed function set:

| Function | Meaning |
|---|---|
| `mix(a, b, p%)` | `a` mixed with `b`, `p` percent of `b` |
| `alpha(a, p%)` | `a` with its alpha set to `p` percent |
| `lighten(a, p%)` | `mix(a, white, p%)` |
| `darken(a, p%)` | `mix(a, black, p%)` |
| `over(top, bottom)` | `top` laid over `bottom`: a straight-alpha source-over composite (D-21) |

- Arguments are token references (`color-surface`, or dotted
  `intent.*.solid-bg` inside a pattern), colour literals (`#RRGGBB`,
  `#RRGGBBAA`, `black`, `white`) or a nested call.
- The arithmetic is defined once, in `design_model::v3::derive`, on
  `Srgb8` (sRGB bytes), in integer maths with round-half-up, so the
  interpreter, generated Rust and the theme check agree to the byte
  (D-22). Percents keep three decimals. `mix`, `alpha`, `lighten` and
  `darken` work per channel, alpha included:
  `round_half_up(a × (100 − p)/100 + b × p/100)`. `over` keeps the
  bottom's colour in proportion to how much of it shows: with alphas
  `T` and `B` as bytes, alpha is `T + B·(255 − T)/255` and each channel
  `(top·T·255 + bottom·B·(255 − T)) / (255·T + B·(255 − T))`, both
  rounded half up. WP-R pins the first four with unit tests; WP-S pins
  `over` and idea-theme's 28 soft hover and pressed shades against it.
- A value set directly wins over a `derive` for the same key. Derived
  values are computed per mode, after `extends` and mode overrides are
  resolved, and installed as plain tokens: core and the backends never
  see a formula.
- No other functions in this spec. If idea-theme computes a shade the
  five can't reproduce exactly, WP-S stops and asks: adding a function
  is a spec change (a new D item), not an implementer's call. `over` is
  the one such addition so far (D-21): idea-theme's soft-fill hover and
  pressed shades are its overlay composited over the soft fill, which
  no `mix` reproduces when both colours are translucent.


## 5 The declarative component format

### 5.1 File shape

A definition is one JSON file, `*.component.json`. A screen is a
definition with `"kind": "screen"` and no props; an app file stays as
today (routes, navigator, site block) plus `tokens` and `themes`. The
format-3 app file is `design_model::v3::app` (`App`, `Route`,
`AppFiles`, `AppOp`): `tokens` names the token set file, `themes` lists
theme files, and `default_theme` names a theme (the first listed when
absent) (D-32).

```json
{
  "format": 3,
  "kind": "component",
  "name": "Badge",
  "doc": "A small status or count pill.",
  "props": [ … ],
  "sheets": { … },
  "body": [ … ],

  "state": [],        "derived": [],        "uses": []
}
```

`state` and `derived` are reserved for pass 2 and must be empty in
pass 1 (5.9). That includes screens: a screen has no state, set or
toggle in pass 1 (D-12), though format-2 screens had them. `uses` lists registered actions and SDK capabilities the
definition calls (5.7, 11.4); the check fills and verifies it.

Node ids: every node has an `id`, stable within the file and never
reused, as the format-2 model has. The spike output in section 6 omits
them for brevity; the macro lowering assigns them from the node's
position (`runtime-macros-parse`'s preorder numbering), so they are
stable for unchanged source.

### 5.2 Props

```json
"props": [
  { "name": "label",     "type": "text",                       "default": {"text": ""} },
  { "name": "size",      "type": {"choice": ["sm", "md", "lg"]}, "default": {"choice": "md"} },
  { "name": "tone",      "type": {"tone": "intent"},           "default": {"tone": "primary"} },
  { "name": "count",     "type": "number",   "optional": true },
  { "name": "icon",      "type": "icon",     "optional": true },
  { "name": "avatar",    "type": "image",    "optional": true },
  { "name": "items",     "type": {"list": {"record": {"id": "text", "label": "text"}}}, "default": {"list": []} },
  { "name": "leading",   "type": "slot",     "optional": true },
  { "name": "children",  "type": "children" },
  { "name": "checked",   "type": "bool",     "default": {"bool": false} },
  { "name": "on_change", "type": {"event": ["bool"]}, "updates": "checked" },
  { "name": "remove_label", "type": "text",  "default": {"text": "Remove"}, "label": true }
]
```

- **Types:** `text`, `bool`, `number` (optional `min`, `max`, `integer`),
  `choice` (its keys), `tone` (a theme tone group: any member of it, 4.3),
  `icon`, `image` (path or URL), `token` (a token of
  a given kind, so a caller can pass `color-primary`), `list` of a value
  type or a record, `record`, `slot`, `children`, `event` (argument
  types). Every type is one the framework's props can take, and each
  maps to a Rust type in codegen (`String`, `bool`, `f32`, a generated
  enum, `IconData`, `ImageSource`, `Vec<…>`, `Element`, `Vec<Element>`,
  `Rc<dyn Fn(…)>`, `ToneRef`).
- **Choices must be enumerable** (D-18). A data definition lists its
  keys inline. A Rust prop's choice type must be an enum that derives
  `PropControl` (the existing derive, `crates/runtime/macros/src/lib.rs:103`,
  already on most idea-ui enums) or a `component_styles!` axis type; the
  catalog reads the keys from it. Any other enum prop is refused with
  the reason `choice type not enumerable: derive PropControl`.
- **Choice keys are snake case** (D-25). A component's choice props and
  its sheet axes name their values in snake case: the type
  `{"choice": ["sm", "md", "lg"]}`, a value `{"choice": "md"}`, an axis
  arm `"text_right"`. A Rust variant's key is
  `design_manifest::choice_key(variant)` (`Md` → `md`, `TextRight` →
  `text_right`), and codegen writes a key back with `pascal_case`. A
  variant whose Pascal → snake → Pascal round trip isn't the identity
  (a leading lowercase letter, an underscore) has no key and is refused,
  so every key has exactly one Rust spelling. The lowering, the
  catalog's choice types and codegen all call these functions
  (`snake_case`, `pascal_case`, `choice_key` in `design_manifest`).
  Framework style enums and primitives' enum props are not component
  choices and keep their variant names (`{"choice": "Row"}`, `a11y_role`
  `{"choice": "Tab"}`, 3.5).
- **Defaults** are literals. `required` props have none. `optional`
  props are `Option<T>` and read as unset.
- **Every prop is reactive** at the call site, as `Reactive<T>` is in
  `#[component]`: the caller may bind it, and the definition reads it.
  In Rust the definition holds each prop as a `Reactive<T>` handle and
  passes it on as one, never reading its value (D-36, D-39, 9.2).
- **`label: true`** marks visible or accessibility text, so a catalog or
  lint can prove every string in a component is replaceable (AGENTS.md
  §9). A literal string in the body that is not a prop default is a
  check warning ("hard-coded text").
- **`updates`** on an event names the prop it reports a new value for
  (Checkbox's `on_change` reports `checked`). It is a hint, not state:
  the component still never writes anything. The preview harness uses it
  to hold the value for a placed component, and codegen documents it.
  It mirrors the `edits_through` convention the format-2 model already
  infers (`crates/design/model/src/vocab.rs:200`). Accepted for pass 1
  (D-15).

### 5.3 Slots

- `children` is the default slot; any `slot`-typed prop is a named slot.
- A caller fills named slots on the component node with
  `"slots": {"leading": [nodes…]}` and the default slot with
  `"children"` (D-24). Every key in `slots` must be a declared slot prop
  of the placed component; `"children"` is refused as a key (it goes in
  `children`), and a slot prop given under `props` is refused with a
  pointer to `slots`.
- A body places a slot with `{"slot": "leading"}`. An optional slot that
  is unset draws nothing; `{"if": {"is_set": {"prop": "leading"}}, …}`
  wraps extra structure around it.
- **Lazy slots** (Modal's `content`, built on each open) are a slot
  placed inside a `presence` or an `if`: the interpreter builds the
  caller's fill only when the branch mounts, so no separate type is
  needed.
- A slot can't take arguments in pass 1 (no render props). Lists of
  records with slots inside (Accordion's `{title, body: Element}`) wait
  for pass 2, because a slot per item needs per-item element fills.

### 5.4 Sheets

```json
"sheets": {
  "root": {
    "base": { "flex_direction": {"choice": "Row"}, "align_items": {"choice": "Center"},
              "gap": {"token": "spacing-xs"}, "padding_left": {"token": "spacing-sm"},
              "padding_right": {"token": "spacing-sm"}, "border_top_left_radius": {"token": "radius-pill"} },
    "axes": {
      "tone": { "default": "neutral", "arms": {
        "neutral": { "background": {"token": "color-surface"}, "color": {"token": "color-text"} },
        "primary": { "background": {"token": "color-primary"}, "color": {"token": "color-on-primary"} },
        "danger":  { "background": {"token": "color-danger"},  "color": {"token": "color-on-primary"} } } }
    },
    "states": { "hovered": { "opacity": {"number": 0.92} } },
    "breakpoints": { "md": { "padding_left": {"token": "spacing-md"} } },
    "transitions": { "background": {"duration_ms": 150, "easing": {"ease_out": true}} }
  }
}
```

- A node uses a sheet with `"style": {"sheet": "root", "axes": {"tone":
  {"prop": "tone"}}}`. Axis values are expressions (5.6), so an axis
  can follow a prop or a condition (`active == item.id`). An axis bound
  to a bool expression is an on/off axis: its arms are within `on` and
  `off`, and `on` is required (D-24).
- Axes merge alphabetically by name, as `StyleSheet` does (3.5, D-30).
- A sheet from another definition or from a Rust `component_styles!`
  is named by path (`"sheet": "idea_ui::ButtonStyles.root"`) when the
  catalog exported it as data.
- **A Rust component's own sheets** (D-30). The lowering of a
  `#[component(declarative)]` names a binding's sheet as
  `<Styles>.<slot>` (`"BadgeStyles.root"`), and `component_styles!`
  lowers apart, to a `DeclarativeSheetEntry`. A component's own sheets
  are the `component_styles!` named like it (`Badge` → `BadgeStyles`):
  attaching (`mcp_catalog::attach_sheets`) moves its bindings to the
  local name (`"root"`) and adds `"sheets"`. The catalog serves whole,
  attached definitions, with the vocabulary's token prefix applied to
  token names; codegen's round trip attaches the same way.
- A caller restyles an instance with `restyle` on the node (slot →
  layer → rules), the data form of `SlotOverride` with base and arms.

### 5.5 Body nodes

| Node | Shape |
|---|---|
| primitive | `{"id", "c": "view", "props": {…}, "children": [...]}` |
| component | `{"id", "c": "app::Badge", "props": {…}, "children": [...], "slots": {"leading": [...]}, "restyle": {…}}` |
| native component | the same shape plus `"native": true`: a catalogued Rust component that isn't declarative, placed as an opaque box with typed props (D-16, 8.2) |
| slot | `{"id", "slot": "leading"}` |
| if | `{"id", "if": expr, "then": [...], "else": [...]}` |
| match | `{"id", "match": expr, "arms": {"key": [...], "_": [...]}}` |
| for | `{"id", "for": expr, "as": "tab", "key": expr, "body": [...]}` |

A prop value in a node is a literal or an expression; an event prop is
an action (5.7). A primitive prop takes the same value forms as a sheet
(3.5, D-24): a struct or flags prop is the struct as JSON or
`{"list": [{"choice": …}]}`; a prop over a unit-only enum is a choice
expression (`{"choice": "Tab"}`, or a prop read of that choice); a prop
over an enum with payload variants takes `{"<snake_variant>": payload}`
(`Easing` as `{"ease_out": true}`).

### 5.6 Expressions (pass 1: closed)

| Form | Meaning |
|---|---|
| `{"text"}`, `{"number"}`, `{"bool"}`, `{"choice"}`, `{"icon"}`, `{"token"}` | literals |
| `{"prop": "label"}` | read a prop (reactive) |
| `{"item": "tab", "field": "id"}` | read the loop item, or one of its fields |
| `{"arg": 0}` | an event's argument, inside an action |
| `{"template": ["Hi ", {"prop": "name"}]}` | text with holes, the data form of `ui!` f-strings |
| `{"not": e}`, `{"and": [a, b]}`, `{"or": [a, b]}` | logic |
| `{"eq": [a, b]}`, `{"ne": [a, b]}` | equality of two values of one type |
| `{"is_set": e}`, `{"is_empty": e}` | optional set, list or text empty |
| `{"select": [cond, then, else]}` | a value chosen by a condition: the data form of an `if` expression, mostly from a `let` binding (9.2) |

`select`'s condition is a bool expression; `then` and `else` have one
type, which is the result's. It is reactive like every expression: it
re-evaluates when a prop it reads changes.

No arithmetic, comparison, formatting or function calls in pass 1. They
belong to the expression language that pass 2 opens (5.9).

### 5.7 Events and actions

An event prop on a node takes one action, or a list run in order.

| Action | Shape | Pass 1 |
|---|---|---|
| emit | `{"emit": "on_change", "args": [expr…]}`: call the component's own event prop | yes |
| navigate | `{"navigate": "route_id"}` or `"back"` | yes |
| open URL | `{"open_url": expr}` | yes (the `link` primitive covers most cases) |
| registered action | `{"action": "toast.show", "args": [...]}`: a named action from the action registry | yes, the registry is the extension point |
| slot function | `{"slot_fn": "save_profile", "args": [...]}`: a named hand-written Rust function, as today's slot handlers | yes in codegen; a no-op with a note in the preview |
| set, toggle, push… | `{"set": "open", "to": expr}` | **pass 2** (needs state) |

`emit` is what makes controlled components work: Checkbox's press is
`{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}`, and
Tabs' tab press is `{"emit": "on_change", "args": [{"item": "tab",
"field": "id"}]}`. Both are pure functions of props.

### 5.8 Local state: the argument, and the decision

The brief suggested a few bool, choice or number values with set and
toggle actions. The case for it: that alone unlocks Accordion,
uncontrolled Collapsible and Tabs, menus that open themselves, and
"Both" previews that respond to clicks with no harness. The case
against: it is declarative signals by another name. Its interpreter,
codegen and lowering are the same work as the general feature (signal
per value, writes from actions, re-render), and a half version would be
rebuilt when pass 2 adds lists, derived values and the expression
language.

**Decision (D-6, confirmed for screens by D-12):** pass 1 has no local
state, at any level. Components
are pure functions of props and slots; style states (hover, pressed,
focused, disabled) stay because they are style. Components that need
state are classified "needs declarative signals (pass 2)". The cost is
that a screen in the preview can't flip a Switch by itself; the preview
harness holds the values of `updates` pairs for placed components
(5.2), which covers the demo.

### 5.9 Extension points for pass 2 (reserved now, designed later)

- **`state`**: `[{ "id": "open", "type": "bool", "init": {"bool": false} }]`.
  Typed like props. The format-2 prototype's `StateDecl` is the shape.
- **`derived`**: `[{ "id": "count", "type": "number", "expr": {…} }]`.
- **Reads**: `{"state": "open"}` and `{"derived": "count"}` join the
  expression forms.
- **Actions**: `set`, `toggle`, `push`, `remove_at`, `set_at` join the
  action table.
- **The expression language is open by registry.** Operators are names
  (`not`, `eq`, …); pass 2 adds arithmetic and comparison, and an SDK
  can register more (`{"op": "date.format", "args": [...]}`), each with
  argument and result types the check reads from the manifest.
- **The action registry is open the same way.** An SDK registers
  `{"action": "camera.capture"}` with its argument types and event
  results; a definition lists it in `uses`.
- **Declarative animation** (a later pass, D-17). Pass 1 has style
  transitions and `presence` enter and exit only. A component whose
  animation needs more, such as Collapsible's measured-height tween,
  stays Rust. A declarative animation structure (keyframes, or a tween
  of a measured value bound to a prop) is a candidate for the pass after
  signals; it is not designed here, and the format reserves no key for
  it yet, because its shape depends on pass 2's state.

In pass 1 the check rejects non-empty `state`/`derived`, the reserved
read and action keys, and unregistered `op` or `action` names, each
with "needs declarative signals (pass 2)" or "unknown action". That is
the same "fail naming itself" rule the codebase uses for unmigrated
features.

### 5.10 A full example: Badge

```json
{
  "format": 3, "kind": "component", "name": "Badge",
  "doc": "A small status or count pill.",
  "props": [
    { "name": "label", "type": "text", "default": {"text": ""}, "label": true },
    { "name": "tone", "type": {"choice": ["neutral", "primary", "danger"]}, "default": {"choice": "neutral"} },
    { "name": "icon", "type": "icon", "optional": true },
    { "name": "on_remove", "type": {"event": []}, "optional": true },
    { "name": "remove_label", "type": "text", "default": {"text": "Remove"}, "label": true }
  ],
  "sheets": {
    "root":  { "base": { "flex_direction": {"choice": "Row"}, "align_items": {"choice": "Center"},
                         "gap": {"token": "spacing-xs"}, "padding_left": {"token": "spacing-sm"},
                         "padding_right": {"token": "spacing-sm"},
                         "border_top_left_radius": {"token": "radius-pill"}, "border_top_right_radius": {"token": "radius-pill"},
                         "border_bottom_left_radius": {"token": "radius-pill"}, "border_bottom_right_radius": {"token": "radius-pill"} },
               "axes": { "tone": { "default": "neutral", "arms": {
                 "neutral": { "background": {"token": "color-surface"}, "color": {"token": "color-text"} },
                 "primary": { "background": {"token": "color-primary"}, "color": {"token": "color-on-primary"} },
                 "danger":  { "background": {"token": "color-danger"},  "color": {"token": "color-on-primary"} } } } } },
    "label": { "base": { "font_size": {"token": "type-body-size"}, "font_weight": {"choice": "SemiBold"} } },
    "close": { "base": { "opacity": {"number": 0.65}, "cursor": {"choice": "Pointer"} },
               "states": { "hovered": { "opacity": {"number": 1} } } }
  },
  "body": [
    { "id": "root", "c": "view", "props": { "style": {"sheet": "root", "axes": {"tone": {"prop": "tone"}}} },
      "children": [
        { "id": "icon_if", "if": {"is_set": {"prop": "icon"}}, "then": [
          { "id": "icon", "c": "icon", "props": { "data": {"prop": "icon"}, "size": {"number": 14} } } ] },
        { "id": "label", "c": "text", "props": { "style": {"sheet": "label"}, "content": {"prop": "label"} } },
        { "id": "remove_if", "if": {"is_set": {"prop": "on_remove"}}, "then": [
          { "id": "remove", "c": "pressable",
            "props": { "style": {"sheet": "close"}, "a11y_label": {"prop": "remove_label"},
                       "on_click": {"emit": "on_remove"} },
            "children": [ { "id": "remove_icon", "c": "icon", "props": { "data": {"icon": "lucide::x"}, "size": {"number": 12} } } ] } ] }
      ] }
  ]
}
```

The same component as a strict Rust `#[component(declarative)]` is in
section 9.2, and the spike's machine output for idea-ui's Tag is in
section 6.2.

### 5.11 Checks

Layered like today's `check` (schema, bindings, theme), plus:
- every primitive and prop is in the manifest with a matching kind;
- every component path is a definition or a catalogued component
  (native, 11.4);
- every expression type-checks against prop types (an `eq` of a choice
  and a text is an error; an axis bound to a bool needs an on/off axis;
  a `select`'s branches share one type);
- every `tone` prop names a tone group the theme defines, and its
  templates pass the completeness check (4.3);
- raw lengths and colours pass; the `theme-only` lint rule reports them
  as warnings (3.5, D-11);
- every slot placed is declared; `children` placed at most once;
- every token, sheet and action exists;
- pass-1 limits: no `state`, `derived`, reserved reads or actions;
- the limits stay: `MAX_NODES` 2000, `MAX_DEPTH` 64, plus a cap on
  instance expansion depth (a component inside itself is an error).
- sheet refusals are a compile-time gate in Rust as well as a check
  over data: `component_styles!` implements the marker
  `runtime_vocabulary::declarative::DeclarativeSheets` only when every
  slot's rules are data, and `#[component(declarative)]` requires it of
  each styles type it binds, so a binding to a sheet that isn't data
  fails to compile with `sheet_not_data`. It works like
  `DeclarativeChoice` for choice props; both markers are always on, not
  behind a feature (D-31).

The theme-only predicates are a copy of the lint rule's, in
`crates/design/model/src/v3/theme_only.rs`, with comments in both
copies pointing at each other and one shared case table
(`theme_only_cases.txt`) that tests run against both (D-24).

**Edit ops** (`crates/design/model/src/v3/ops.rs`, D-24). Node ops
mirror format 2's: `insert`, `remove`, `move`, `wrap`, `set`, `unset`,
`rename`, `set_field`. A place names a parent's list: `children`,
`then`, `else`, `body`, `arm:<key>` or `slot:<name>`. The definition's
other parts change by whole value: `set_prop_decl`/`remove_prop_decl`,
`set_sheet`/`remove_sheet`, `set_restyle`. A batch is all-or-nothing:
on the first op that fails the definition is untouched and the error
names that op. Token sets and themes have their own ops (4.2).

## 6 The spike: evidence

### 6.1 Fourteen idea-ui components against pass 1

Read from source (`crates/ui/idea-ui/src/components/*`, and
idea-ui-layout's Dialog). "Pass 1" is the format above: pure functions
of props, no local state. "Fits with changes" means the component's
contract or look changes; the change is named.

| Component | Pass 1 verdict | What blocks it, or what changes | Lowered in the spike |
|---|---|---|---|
| **Stack** | fits | Nothing in the design. Today's source is refused only for its shape (props struct, `let` style builder) | yes (subset rewrite); today's source refused |
| **Card** | fits | The tone tint (`tint()` reads the theme in Rust) becomes token templates on a `tone` axis | no (same shape as Stack) |
| **Avatar** | fits | Image `src` by path or URL only (no bytes or asset item). Gains an `alt`/`a11y_label` prop it lacks today | no |
| **Badge** (idea-ui **Tag**; there is no Badge) | fits with changes | `leading: Adornment` (an enum holding closures) becomes a `leading` slot. The close button gains the accessible name it lacks (`remove_label`). Icon tint read-back becomes the icon sheet's `color` (F-3). Needs the `pressable` tag (F-1) | **yes** |
| **Button** | fits with changes | Written entirely as builder code today. Drops `bind_to` (element handle). Tone × variant fills from `extend` become token templates over a tone group (D-14). Spinner and icon tint read-back become sheet colours (F-3). Needs `pressable` (F-1) | no (shape matches Tag) |
| **Checkbox** | fits with changes | Controlled: `checked` + `on_change(!checked)`. Today's row tap via `on_touch(tap)` becomes a `pressable` around the row | **yes** |
| **Switch** | fits with changes | Controlled like Checkbox. The thumb's `AnimatedValue` tween becomes a `checked` axis with a `transform` transition (native transform transitions exist in the framework). `travel_for` sizes become arm values | no (same shape as Checkbox) |
| **Tabs** | fits with changes | Already controlled (`active` + `on_change(id)`). Needs list-of-record props, `eq` against the loop item, an event argument from the item, and the `active` axis instead of choosing a whole slot per state. The native label colour copy (`with_computed`) becomes the label sheet's own arms | **yes** |
| **Collapsible** | fits with changes, Snap only | Controlled form (`open: bool` + `on_change`) lowers; the chevron turn becomes a `transform` arm with a transition. The default Measured transition (measures content with `on_layout`, tweens max height) doesn't fit. A two-way `Signal<bool>` prop is refused | **yes** (controlled); Signal form refused |
| **Field** (text input) | fits with changes | Controlled `value` + `on_change(text)` lowers. Loses `field_ref` (focus handle), `on_key_down`, `on_paste`, `leading_when`/`trailing_when` closures; the `focused` signal for the ring becomes the input's own `focused` state. Adornments become slots | **yes** (controlled); key handler refused |
| **Modal / Dialog** | fits with changes, partly unverified | `open` prop + `presence` enter/exit + full-screen `overlay` + backdrop `on_dismiss` + content/header/footer slots is all data. Viewport and keyboard-inset sizing math becomes styles (percent widths, `safe_area`, `keyboard_avoiding_view`); the sheet presentation's exact slide distance is lost. Not lowered in the spike, so this row is the weakest | no |
| **Accordion** | **doesn't fit** (pass 2) | Writes into one index of `Vec<bool>`, makes a signal per item, and takes items holding element bodies | no |
| **Menu / SubMenu** | **doesn't fit** (pass 2 and later) | Anchored to a `Ref` passed in from outside; press-drag selection, a global keyboard registry, hover-intent timers and flyout levels. MenuItem, MenuLabel and MenuSeparator alone fit. A Popover whose trigger and panel are in one definition fits pass 1 | no |
| **Tooltip** | **doesn't fit** (pass 2 and later) | Hover state, delay timers, a warm window shared across tooltips, long press | refused, as expected |

**Counts:** 3 fit (Stack, Card, Avatar), 8 fit with changes (Badge,
Button, Checkbox, Switch, Tabs, Collapsible, Field, and Modal, which is
unverified), 3 don't fit (Accordion, Menu, Tooltip).

**What the answers change (D-13, D-17).** For idea-ui's own migration,
"with changes" is only allowed when the change is internal: the props
callers pass and the pixels they see stay the same. So:
- Checkbox, Switch, Tabs and Collapsible **stay Rust until pass 2**:
  going controlled would break callers' props (decided by D-13).
  Collapsible's Measured transition also keeps it Rust under D-17.
- Badge (Tag) and Button migrate if the `leading` adornment and the tone
  fills can keep their Rust prop types (the `Adornment` enum becomes a
  slot only if callers' code still compiles; tones keep `ToneRef`, 9.4).
  Their verdicts come from the migration WPs, not from this table.
- Field loses `field_ref`, `on_key_down` and `on_paste` in the subset,
  which are props callers use, so it stays Rust and goes on the gap list.
- Modal is decided by its migration WP: it migrates only if its sheet
  presentation keeps the same slide and sizing.
- The demo library (section 10.1) is new code, so its own Checkbox,
  Switch, Tabs and Collapsible are controlled and use transitions; they
  are not idea-ui's.

**What this says about the architecture.**
- The format and the subset are sound for **presentational and
  controlled** components, which is most of a design system's surface.
- The recurring blockers are not format problems but missing framework
  pieces or pass-2 features: a `pressable` tag, icon colour from style,
  local state, element refs across components, and imperative
  behaviours (measure, timers, key and pointer registries).
- None of today's idea-ui source lowers unchanged. The library has to
  be re-authored in the subset, which is a fair amount of work but
  mostly mechanical for the components that fit.

### 6.2 The macro prototype

Scratch crates under `/tmp/design-decl-spike` (deleted after the run):
- `decl-lower`: a library that takes a `#[component]` fn, parses its
  `ui!` body with the real `runtime-macros-parse` (path dependency), and
  lowers it to the draft format: props from the signature (kinds from
  types, defaults from `#[prop(default)]`), primitive and component
  nodes, `if`/`if let` optional slots, `match` on a choice, keyed `for`,
  templates from f-strings, the closed operators, sheets as
  `Sheet::slot().axis(expr)` chains, and events as `emit` or
  `action::name(…)`. About 520 lines.
- `decl-attr`: a proc-macro standing in for `#[component(declarative)]`.
  It emits the JSON on success and one `compile_error!` per refusal.
- 9 tests, all passing; a demo crate built twice.

Results:
- **Lowered:** Stack (subset), Tag, Tabs, Checkbox, Collapsible
  (controlled), Field (controlled).
- **Refused, with these messages:**
  - today's Stack source: `style: a let before ui! is code`, `the body
    must be exactly one ui! call` (0.1.0's rule; D-10 now allows pure
    `let`s, so Stack's style builder lowers if its `let`s are pure);
  - Tooltip: `open: local state: needs pass-2 declarative signals`;
  - Collapsible's `value: Signal<bool>`: `two-way state: a pass-2
    declarative signal`;
  - Field's `on_key_down`: `takes a borrowed event payload, which is not
    data`.
- **Compile failure works:** the demo crate with the Tooltip enabled
  fails with `` error: `Tooltip` is not declarative: open: local state:
  needs pass-2 declarative signals ``.
- **Tabs' repeat row**, as the spike emitted it:

```json
{"for":{"prop":"tabs"},"as":"tab","key":{"item":"tab","field":"id"},
 "body":[{"c":"pressable",
   "props":{"on_click":{"emit":"on_change","args":[{"item":"tab","field":"id"}]},
            "a11y_role":{"choice":"Tab"},
            "style":{"sheet":"TabsStyles.tab","axes":{"indicator":{"prop":"indicator"},
                     "active":{"eq":[{"prop":"active"},{"item":"tab","field":"id"}]}}}},
   "children":[{"match":{"prop":"indicator"},"arms":{"Dot":[{"c":"view","props":{"style":
                 {"sheet":"TabsStyles.dot","axes":{"active":{"eq":[{"prop":"active"},{"item":"tab","field":"id"}]}}}}}],"_":[]}},
               {"c":"text","props":{"style":{"sheet":"TabsStyles.label"},
                 "content":{"template":[{"item":"tab","field":"label"}]}}}]}]}
```

This is the spike's draft output, kept as evidence. Format 3 as built
writes the component choice arm as `"dot"` (snake keys, D-25) and the
attached sheet names as `"tab"`, `"dot"`, `"label"` (D-30); `a11y_role`
stays `{"choice":"Tab"}`, a framework enum.

What the spike did **not** cover:
- **Sheets.** The `stylesheet!`/`component_styles!` grammar lives in
  `runtime-macros-expand`, not the shared parser; lowering rule values
  (literals and `t.token` paths only) is phase 1 work (WP-J).
- **Choice keys.** At macro time `tone: Tone` is just a type name. The
  keys come from the type's catalog entry (axis types list their
  `BUILTINS`; enums derive their controls) at catalog time (D-18).
- **The interpreter and codegen** for the new format, and any
  performance number.
- **A shim:** `pressable` has no `ui!` tag, so the spike renamed it
  before parsing (F-1). A test pins that today's parser can't parse
  `pressable(on_click = f) { … }` at all.

### 6.3 Findings

- **F-1 `pressable` and `text_area` had no `ui!` tag. Fixed in
  f285e4836 (#3857).** They were builtin payloads in the catalog's
  primitive table, but `canonical_primitive` lacked them, so `ui!`
  couldn't write them and the parser failed on `pressable(…) { … }`.
  Both tags and their emitters landed together, with the test tying the
  catalog table to the tag table (`catalog_primitives_match_the_ui_tag_table`
  in `crates/mcp/catalog/src/primitives.rs`), which already covers
  `text_area`. That leaves WP-0a nothing for its tag and test.
- **F-2 idea-ui is mostly builder code.** Button, Switch, Checkbox,
  Tooltip and SubMenu build primitives in Rust, partly because `ui!`
  once dropped `on_hover`/`on_touch` on `view` (it accepts them now:
  `VIEW_BUILDER_PROPS`, `crates/runtime/macros-expand/src/ui.rs:1114`).
  The export can't reach these without re-authoring.
- **F-3 Icon and spinner colour is read back from resolved styles.
  Fixed in bfd791c29 (WP-0b, #3870; D-35).** Button, Tag, Checkbox and
  Collapsible resolve a style in Rust to tint native icons, because
  native icons didn't take colour from their own sheet. Every backend
  now follows one rule, `runtime_shared::glyph_tint`: an explicit
  `color` prop, else the `color` the node's own style sets, else the
  backend's default.
- **F-4 Accessibility and text gaps in today's components**, which the
  re-authored library fixes as it goes: Tag's close button has no name,
  Avatar has no label, Collapsible announces no expanded state, Tabs
  have no roles, `picker_sheet.rs:135` hard-codes "Close", and SubMenu
  and Checkbox draw glyphs as text.
- **F-5 Catalog prop data is thin for inline props.** The catalog keeps
  inline props as name and type string only; defaults, `required` and
  docs reach tooling only through a previews build's controls (section 9.1).

## 7 Declarative classification as a catalog feature

Nicho wants the result to be a standing feature: the catalog and MCP
report, for every component, whether it is declarative and why not.

- **Every `#[component]`**, opted in or not, goes through the same
  lowering during the catalog scan (`crates/mcp/catalog-scan` already
  runs the real expansion on each component, `lib.rs:651-698`). The
  scan records a verdict:

```json
{ "module_path": "idea_ui::components::tooltip", "name": "Tooltip",
  "declarative": false,
  "reasons": [
    { "at": "open", "kind": "needs_signals", "message": "local state: needs pass-2 declarative signals" },
    { "at": "anchor", "kind": "handle", "message": "`bind` hands out an element handle, which is not data" } ] }
```

- **Reason kinds** are a closed list, so the MCP can group them:
  `shape` (not one `ui!` call), `needs_signals`, `handle`,
  `closure_child`, `code_expression`, `event_returns_value`,
  `borrowed_event`, `generic_type`, `builder_primitive`,
  `sheet_not_data`, `unknown_primitive`, `impure_let` (a `let` that calls
  a function or method, 9.2), `choice_not_enumerable` (D-18),
  `animation` (an animation beyond transitions and presence, D-17),
  and, from WP-V3, `reactive_read` (a `.get()`, an operator or any
  method other than a combinator on a prop handle, D-39) and
  `set_once_reactive` (a prop handle passed to a set-once primitive
  setter, D-38).
- **Native.** A component whose verdict is no is still placeable in a
  design as a native component (D-16): an opaque node with its typed
  props, drawn through its compiled preview. The verdict says so
  (`"placement": "native"`).
- **The idealyst MCP** shows it in `describe` and `list` (`declarative:
  yes`, or `no` with reasons) and gains a filter (`list
  declarative=true`). design-mcp's `vocabulary` lists declarative
  components as placeable and the rest as native (11.4).
- **The opt-in attribute** is the hard gate: `#[component(declarative)]`
  fails to compile when the verdict is no. The scan is advisory for
  everything else.
- **`idealyst lint`** may suggest the attribute for components whose
  verdict is yes, so the library grows without anyone hunting for
  candidates.

## 8 The interpreter

### 8.1 Starting point

`crates/design/live` already draws a design model live: real signals,
closed actions, node-id test ids, a revision patched by node id
(`walk.rs`), a check before building, node and depth limits, and a
"still" mode the design host uses for SSR previews. It builds kit
components through each component's compiled preview
(`preview.render_filled(values, fills)`), and only 5 primitives, styled
by Rust sheets.

Keep: revision patching by node id, the check-first rule, limits,
test-id tagging, still mode, the `DesignView` component.
Replace: the component path and the primitive path.

### 8.2 Shape

- **Primitives:** one builder function per manifest primitive, taking
  the node's resolved props and a scope and returning an `Element`
  through the same glue builders `ui!` uses. 20-odd functions,
  hand-written and pinned by a test against the manifest.
- **Declarative components:** instanced by expanding the definition
  with a prop scope. Each instance gets one signal per bound prop
  (literal props take the constant path, no signal). Slots are fills
  built in the caller's scope, as `render_filled` does today.
- **Native components** (SDK set, project Rust components, and idea-ui
  components that stay Rust): through the existing previews registry and
  `render_filled`, unchanged (D-16). This is also the seam for
  capabilities (11.4). A host without the component's crate linked
  shows a labelled placeholder with its path.
- **Expressions** compile once per definition revision into closures
  over the scope's signals (`Fn() -> Value`), so a read is a signal
  read, not a tree walk.
- **Style axes** bound to expressions use the sheet builder's
  `IntoVariantSource` with `derived(…)`, so a sheet re-resolves only
  when its axis value changes.
- **Sheets** become runtime `StyleSheet`s once per definition revision:
  `StyleSheet::new().variant(…).compound(…)` with closures that return
  the stored `StyleRules`. Premint identity is a hash of the sheet's
  JSON, the same scheme `stylesheet!` uses with source text, so SSR
  emits classes and `@media` blocks.
- **Events** run their action: `emit` calls the caller's handler (an
  action list in the caller's definition, or the harness), `navigate`
  uses the injected navigator as today, registered actions look up the
  registry, and slot functions note their name in the preview.

### 8.3 Reactivity

Props are the only inputs in pass 1. A change to a parent's prop
re-runs only the expressions that read it: a text template rewrites its
text, an axis re-resolves its sheet, an `if` swaps a branch through the
same `when` machinery `ui!` uses, and a keyed `for` diffs by key. A new
revision of a definition rebuilds only the instances whose definition
changed (the walker's existing per-node rebuild, keyed by definition
hash).

### 8.4 Performance

- Per revision: compile each definition once (expressions, sheets,
  prop index), cached by definition hash.
- Per instance: create prop signals and call builders, which is what
  hand-written `ui!` does, plus one closure per bound expression.
- Goal: the demo library mounts within 2× of the same components
  generated as Rust, measured with PhaseTimer and debug-stats (AGENTS.md
  §6, T-6). No number is claimed until it is measured.
- **Measured (WP-E, 76c300807):** release build, instrumentation off,
  the showcase home screen mounted 50 times: Rust 6.5 ms, interpreted
  10.8 ms, **1.67×** with compiling included, and 9.9 ms (1.52×) with
  the revision already compiled. Two caveats: the Rust twin was
  hand-written against the showcase fixture, since neither the demo
  library (WP-K) nor compiling codegen output (WP-V3) existed; and the
  attribution came from macOS `sample`, because PhaseTimer is private to
  the web and wgpu backends. WP-K re-measures on the demo library.
- Production apps don't pay: they run generated Rust.

### 8.5 Where it runs

| Where | How | Notes |
|---|---|---|
| Stock preview (web) | the wasm stock renderer, one iframe per frame, as today; its format-3 path is `crates/design/preview/src/v3.rs` (WP-F, D-34) | definitions are data, so no registration is needed on wasm |
| Live studio | the same renderer, revisions pushed over the live server | keeps state where the model still declares the same prop values |
| Static publish (SSR) | still mode over `backend_ssr::render_document`: `design_live::v3::Pages` is the format-3 `PageSource`, and design-host's `export_site_v3` runs it through the same loop as `export_site` (D-33) | breakpoints and modes are CSS (`@media`, `prefers-color-scheme`), so pages need no script |
| Project preview (native) | a project host linking the interpreter plus the app's native components; design-host's `render` op takes a format-3 upload with route, mode, theme and props (`design_host::v3::render`, #3910, D-34) | `--project-host` as today |
| Server-driven UI (later) | an app links the interpreter and fetches definitions | see below |

**Server-driven UI compared with streaming remote components.**

| | Declarative definitions | Remote components (`crates/streaming`) |
|---|---|---|
| What ships | JSON, a few KB | a signed wasm bundle (147 KB measured for one counter) |
| What it can do | the closed vocabulary; pass 2 adds signals; SDK actions by registry | any Rust: closures, signals, host functions |
| Runs on | the interpreter, native speed per builder call | wasmi, 4–20× slower than native |
| Safety | nothing to execute, so no signing needed for integrity of code (still sign for authenticity) | Ed25519 signature over the bundle |
| Tooling | the design tool and agents edit it directly | a Rust toolchain per change |

They complement each other: definitions for design-level UI that changes
often, bundles for behaviour. This is the same split the streaming
README's dropped "model A" hit: data-described trees can't run `ui!`
code, so they need a closed vocabulary, which is exactly what this
format is.

## 9 Macro export and round trip

### 9.1 What the catalog already captures, and what it lacks

The export builds on the existing path: `#[component]` emits
`inventory::submit!` entries under the `catalog` feature; `catalog-scan`
reads them back from source by running the real expansion;
`idealyst catalog-json` merges the scan with a compiled extractor for
dependencies; the idealyst MCP serves the result; design-mcp's host
reads the in-process inventory.

| Data | Captured today | Where |
|---|---|---|
| Component name, module path, file, line, docs, composed components | yes | `ComponentEntry` (`crates/runtime/macros-expand/src/mcp_emit.rs:42-141`) |
| Prop names and type strings | yes | `ComponentEntry.params` |
| Prop docs for explicit props structs | yes | `PropsSchemaEntry` (`#[derive(IdealystSchema)]`) |
| Typed controls, defaults, choice keys | **only at run time**, in a previews build | `PreviewControlsEntry` |
| Style slots, axes, states, property names | yes | `ComponentStylesEntry`, `StylesheetEntry` |
| Style rule **values** | no | |
| Token names, kinds, default values | yes | `style_tokens` (`CatalogRow`) |
| Primitives and their props | yes, as type strings | `PrimitiveEntry` table |
| Style property kinds | yes | `style_properties` |
| The `ui!` body as data | no (the hot-reload `Descriptor` has a static half, built from source for the dev overlay, never into the catalog) | `runtime_template::Descriptor` |
| Inline-prop defaults, `required`, docs | no | |
| Whether a component is declarative | no | |

**What to add**, following the catalog's own version rule (a new entry
type per new kind of data, never a field on `ComponentEntry`, as
`preview_emit.rs` explains):
- `DeclarativeEntry { module_path, name, json }`: the lowered
  definition, for opted-in components.
- `DeclarativeVerdict { module_path, name, declarative, reasons }`: for
  every component (section 7).
- `DeclarativeSheetEntry { module_path, name, json }`: lowered
  `component_styles!`/`stylesheet!` sheets whose rules are all data.
- Inline-prop defaults and `required` inside the definition's `props`.

Each new type is added to `mcp-catalog` (type, `collect!`,
`CatalogParts` field, `to_json`/`from_json`) **and** to catalog-scan's
`SCANNED`, `CATALOG_TYPES` and `add_submission`. Otherwise the scanner
refuses every crate that uses the attribute and compiles it instead
(a trap the scan's allowlists set on purpose).

**Cost.** The entries are emitted only with the `catalog` feature, so a
normal build pays nothing. The hot-reload work measured 1.4 s per
rebuild for a static per-site descriptor in every build
(`crates/runtime/template/src/lib.rs:11-33`); keeping the JSON
catalog-only avoids that. The refusal check itself runs in every build
of an opted-in component, but it walks a tree the macro has already
parsed (`mcp_emit::capture_if_ui_or_jsx`).

### 9.2 The subset, as Rust

```rust
/// A small status or count pill.
#[component(declarative)]
pub fn Badge(
    #[prop(default = "")] label: String,
    #[prop(default = BadgeTone::Neutral)] tone: BadgeTone,
    icon: Option<IconData>,
    on_remove: Option<Rc<dyn Fn()>>,
    #[prop(default = "Remove")] remove_label: String,
) -> Element {
    ui! {
        view(style = BadgeStyles::root().set(tone)) {
            if let Some(icon) = icon { icon(data = icon, size = 14.0) }
            text(style = BadgeStyles::label()) { label }
            // Passing an event prop: its compiling spelling is Q-11.
            if on_remove.is_some() {
                pressable(on_click = on_remove, a11y_label = remove_label, style = BadgeStyles::close()) {
                    icon(data = icons_lucide::X, size = 12.0)
                }
            }
        }
    }
}
```

The rules, each a refusal reason when broken:
- inline props only; types from 5.2; no `Signal`, `Ref` or handlers
  returning values or taking borrowed payloads. The existing per-prop
  rules decide each prop's Rust type, unchanged (D-36): a prop is a
  `Reactive<T>` handle unless it is `#[prop(static)]` or its type is
  one the wrap rule skips (handlers, `Element`, `Vec`, maps; the `SKIP`
  list in `crates/runtime/macros-expand/src/props_attr.rs`), and
  `#[prop(reactive)]` forces the wrap;
- the body is pure `let` bindings followed by one `ui!` call, and no
  builder code (D-10). A `let` is allowed when its value is built only
  from props, literals, other pure `let`s and combinators (D-39), or,
  over `#[prop(static)]` values, the closed operators and `if`/`else`
  expressions; it lowers by substitution at each use, and `.select(…)`
  or an `if` value becomes `{"select": [cond, then, else]}`. A `let`
  that calls any other function or method (`x.to_string()`, `theme()`,
  `signal(…)`) is refused (`impure_let`), as are `let mut`, patterns
  other than a plain name, and arithmetic or comparison (pass 2);
- nodes are manifest primitives with tags and declarative components;
- prop values are literals, prop handles, item reads, combinators,
  f-string templates, sheet chains, or one-call closures (`move ||
  on_change(expr)`, `move |v| on_change(v)`, `move ||
  action::name(args)`). The lowering reads the closures today; how they
  are spelled in compiling Rust is open (Q-11);
- no `.get()`, operator or other method on a prop handle except the
  combinators (`reactive_read`, D-39);
- a prop handle passed to a set-once primitive setter is refused
  (`set_once_reactive`, D-38): mark that prop `#[prop(static)]`;
- no `.method()` chains on nodes, no `=>` outputs, no `bind`;
- enum props derive `PropControl` or are `component_styles!` axis types
  (D-18);
- a style binding is a sheet slot call followed by axis bindings, and
  the styles type's sheets are data (the `DeclarativeSheets` gate,
  D-31). Three spellings bind an axis and lower to the same JSON
  (D-26): `.set(v)` (`SlotStyle::set`), whose axis comes from `v`'s
  type by `component_styles!`'s `<Name><PascalAxis>` naming rule
  (`tone: BadgeTone` → axis `tone`), so `v` must be a literal path, a
  prop declared with that type, or a `let` or select of those;
  `.raw("tone", "danger")`, the axis and key as string literals; and
  `.tone(v)`, a per-axis setter. `component_styles!` generates no
  per-axis setters today; WP-V3 adds one per axis on `SlotStyle`,
  taking what `.set` takes for that axis's type, and for an on/off
  axis (D-24's bool axis) any bool source (`root().active(checked)`,
  `root().active(active.eq(tab.id))`). Until WP-V3 lands, write
  `.set(v)`.

**How the subset compiles (D-36 to D-40; WP-V1 to WP-V3).**
0.2.1 said "the subset is also valid `ui!`, so the component still
compiles and runs as ordinary Rust". WP-H found that false: inline
props are `Reactive<T>`, so `!checked`, `a == b`, `opt.is_some()`,
`if let Some(x) = opt`, `match size { … }`, a plain-value primitive
setter (`icon(size = size)`), a prop read twice (the first use moved
it), an `Rc<dyn Fn()>` prop passed as a handler, and
`BadgeStyles::root().tone(tone)` were type errors. Nicho chose the
model on 2026-12-23:

- **Honest types, no rewriting.** There is no rerun of the component
  function on a change (Dioxus) and no macro that rewrites plain names
  into reactive reads (Solid): "a Signal being a signal", "Reactive
  being reactive". `#[component(declarative)]` defines a component
  exactly as `#[component]` does, and adds the lowering and its
  refusals (D-36).
- **Props are `Copy` handles.** `Reactive<T>` becomes a `{id,
  generation}` arena handle like `Signal` (WP-V1, D-37), so a prop can
  be read any number of times. It belongs to the scope that created
  it, and a read after that scope is gone panics like a stale `Signal`.
- **Handles flow; values are never read.** "In declarative mode you
  can't call `.get()` to make some form of expression out of it."
  A prop handle goes, as it is, into `if`, `match`, `for` and text
  holes (which subscribe to it), into a component prop, into a sheet
  axis, and into a primitive setter that takes `impl IntoValue<T>`
  (WP-V2, D-38): `if checked`, `root().active(checked)`,
  `icon(size = size)`.
- **Expressions are combinators** (D-39): methods on `Reactive` that
  return a `Reactive`, one per format-3 expression form (5.6), nothing
  more.

| Format 3 (5.6) | Rust, on a handle `a` | Types |
|---|---|---|
| `{"not": a}` | `a.not()` | `Reactive<bool>` → `Reactive<bool>` |
| `{"and": [a, b]}` | `a.and(b)` | `Reactive<bool>`, `b: impl IntoValue<bool>` → `Reactive<bool>` |
| `{"or": [a, b]}` | `a.or(b)` | as `and` |
| `{"eq": [a, b]}` | `a.eq(b)` | `Reactive<T: PartialEq>`, `b: impl IntoValue<T>` → `Reactive<bool>` |
| `{"ne": [a, b]}` | `a.ne(b)` | as `eq` |
| `{"is_set": a}` | `a.is_some()` | `Reactive<Option<T>>` → `Reactive<bool>` |
| `{"is_empty": a}` | `a.is_empty()` | `Reactive<String>` or `Reactive<Vec<T>>` → `Reactive<bool>` |
| `{"select": [a, t, e]}` | `a.select(t, e)` | `Reactive<bool>`, `t, e: impl IntoValue<T>` → `Reactive<T>` |

The other forms need no combinator: a literal is a plain value (every
operand is `impl IntoValue<T>`), `{"prop"}` is the handle itself,
`{"item"}` and its `"field"` are the loop item and plain field access
on it, `{"template"}` is a `ui!` f-string, whose holes take handles,
and `{"arg"}` belongs to events (Q-11). A combinator's receiver is a
handle; on `#[prop(static)]` values the plain Rust operators and `if`
expressions are the spelling, and lower to the same JSON. A combinator
makes a derived handle owned by the scope it runs in. More than two
operands chain: `a.and(b).and(c)`. `.is_none()` is not a combinator
(no such form): write `.is_some().not()`; WP-V3 removes the lowering's
`is_none` arm.

Names and std: `Reactive` implements neither `std::ops::Not` nor
`PartialEq`/`Eq`, so each form has one spelling and `a == b` can never
compile into a comparison of two handles' ids. `.not()`, `.eq()` and
`.ne()` are inherent methods; inherent methods win method resolution
over trait methods, and `std::ops::Not` isn't in the prelude, so they
always mean the combinator. They carry
`#[allow(clippy::should_implement_trait)]` with that reason. `and`,
`or`, `select`, `is_some` and `is_empty` meet no prelude trait.

Control flow on a handle, spelled as plain `ui!`:
- `if c { … } else { … }` with `c: Reactive<bool>`, a combinator's
  result included, as today (`ReactiveCond`).
- `match e { Size::Sm => …, _ => … }` with `e: Reactive<E>`: `ui!`
  picks a reactive `switch` or a plain `match` from the scrutinee's
  type (autoref specialization, as `__SwitchOn` and `ReactiveCond`
  already do), not from its spelling. Arms are unit choice variants and
  `_`, no guards (3.4). WP-V3 makes this dispatch.
- `if let Some(x) = opt` with `opt: Reactive<Option<T>>`: the
  condition is `is_set(opt)`, and `x` is a `Reactive<T>` handle that
  reads `opt`'s inner value (the lowering already reads `x` as `opt`).
  The arm is rebuilt only when `opt` goes from `None` to `Some` or
  back, not when the inner value changes. `x` belongs to the arm's
  scope: it is created when the arm mounts on `Some` and freed on
  `Some` → `None`, so a copy kept outside the arm is a stale handle and
  panics when read (D-37). On a slot (`Option<Element>`, which isn't
  wrapped) `x` is the element, as today. Any other pattern stays
  `code_expression`.
- `for x in list, key = x.id { … }`: over a handle (a
  `#[prop(reactive)] items: Vec<T>`, which codegen writes for every
  list prop, D-40) it is the keyed reactive `for`; WP-V3 adds
  `Reactive` to its impls. Over a plain `Vec` prop it is a static loop.
  `x` is the row's value, a `T`, as the reactive `for` gives it today.

**The probe cases** (WP-H's P1 to P14, the spellings the subset must
take) under this model:

| Case | Spelling | Outcome |
|---|---|---|
| P1 | `if let Some(icon) = icon { icon(data = icon, size = 14.0) }` | compiles (handle binding; `icon`'s `data` takes `impl IntoValue<IconData>`, D-38) |
| P1b | `if icon.is_some() { … }` | combinator (`.is_some()`) |
| P2 | `if compact { … } else { … }` | compiles |
| P2 | `if !compact && checked { … }` | combinator: `if compact.not().and(checked)`; the operator form is `reactive_read` |
| P3 | `match size { ProbeSize::Sm => …, _ => {} }` | compiles (type-directed `switch`) |
| P4 | `if let Some(on_remove) = on_remove { pressable(on_click = on_remove) … }` | blocked by Q-11 |
| P4b | `pressable(on_click = on_remove)` with an optional event | blocked by Q-11 |
| P5 | `on_click = move \|\| on_change(!checked)` | blocked by Q-11 |
| P6 | `for item in items, key = item { text { item } }` | compiles (static over a plain `Vec`; reactive over a `#[prop(reactive)]` list, D-40) |
| P7 | `style = ProbeStyles::root().active(active == tab.id)` | combinator: `.active(active.eq(tab.id))`, with WP-V3's per-axis setter; `==` is `reactive_read` |
| P7 | `on_click = move \|\| on_select(tab.id)` | blocked by Q-11 |
| P8 | `view(style = ProbeStyles::root().tone(tone))` | compiles once WP-V3 adds per-axis setters |
| P9 | `if let Some(leading) = leading { leading } children` | compiles (a slot) |
| P10 | `text { label } text { "Hi {label}" }` | compiles (handles in text and f-string holes; reading `label` twice is fine, D-37) |
| P11 | `P9(leading = ui! { text { "x" } }) { P10(label = "y") }` | compiles |
| P12 | `icon(data = icons_lucide::X, size = size)` | compiles once `size` takes `impl IntoValue<f32>` (WP-V2) |
| P12 | `text(max_lines = lines)` | refusal, unchanged by this model: `max_lines` is a style property (`StyleRules::max_lines`), not a `text` prop, so it goes in a sheet arm picked by an axis |
| P13 | `.tone(if compact { ProbeTone::Danger } else { ProbeTone::Neutral })` | combinator: `.tone(compact.select(ProbeTone::Danger, ProbeTone::Neutral))` |
| P14 | `Button(label = "x", tone = tone)` with `tone: ToneRef` | compiles (a handle into a component prop) |

The rows blocked by Q-11 are every case that passes or calls an event
prop. Until Nicho answers Q-11, a definition with an event lowers and
round-trips but its generated module doesn't compile (G-12's remainder).

A `let` example, and what it lowers to:

```rust
#[component(declarative)]
pub fn Chip(#[prop(default = false)] compact: bool, label: String) -> Element {
    let size = compact.select(ChipSize::Sm, ChipSize::Md);
    ui! { view(style = ChipStyles::root().set(size)) { text { label } } }
}
```

```json
{"c": "view", "props": {"style": {"sheet": "root", "axes": {"size":
  {"select": [{"prop": "compact"}, {"choice": "sm"}, {"choice": "md"}]}}}},
 "children": [{"c": "text", "props": {"content": {"prop": "label"}}}]}
```

Substitution means the JSON has no `let`: codegen writes the `select`
back inline (`compact.select(ChipSize::Sm, ChipSize::Md)`), so the
round trip compares meaning, as rule 2 below already allows.

### 9.3 The reverse, and the round trip

`crates/design/codegen` already turns a model into `#[component]` +
`ui!` deterministically, pinned by a golden test
(`crates/design/fixture/tests/proof.rs`). For format 3 it emits:
- a `#[component(declarative)]` fn per definition, in the subset above;
- a `component_styles!` per definition's sheets;
- the `#[derive(Tokens)]` struct and theme constructors per token set
  and theme;
- generated choice enums for inline choice types.

Literal spelling no longer needs the preview host's `Speller`: every
value in the format has one Rust spelling (literals, `Enum::Variant`,
an icon constant, a token accessor).

**As built (WP-H, 3fca9bec3; `crates/design/codegen/src/v3/`).** A
value with no spelling the lowering reads back is refused with a
message naming it, never written in a form that would come back
different. The refusals that are gaps rather than pass-2 limits are
G-4 to G-6 and G-11 (section 10.4): a literal image, colour or token
in a body, a single record prop, a token prop, a number prop's
`min`/`max`, and tone templates in sheets (D-27). A template hole that
reads a field (`{"item": "tab", "field": "label"}`, Tabs' label) is
written `"{tab.label}"` since d20519e84 and round-trips; `ui!` accepts
one-field holes since 2026-12-23, so the text compiles (G-3 closed).
Rust-keyword names are raw fields since b687e064f (G-7). A style
binding is written `.set(e)` when `e` has the axis type, else
`.tone(e)` (WP-V3's per-axis setter). Expressions over prop handles
are written as combinators (`checked.not()`, `active.eq(tab.id)`,
`compact.select(a, b)`, D-39), and list props get `#[prop(reactive)]`
(D-40). The token module compiles today; the definition modules
round-trip but don't compile until WP-V1 to WP-V3 land, and a
definition with an event prop not until Q-11 is answered (9.2, G-12).
App and navigator modules for a format-3 app aren't
generated yet (G-10).

**The guarantee:**
1. For any definition D that passes the check:
   `lower(codegen(D)) == D`, exactly, after normalising node ids.
   Tested on every fixture and the whole demo library (T-4).
2. For Rust source S that lowers: `lower(codegen(lower(S))) ==
   lower(S)`. Codegen does not reproduce S's text (comments, formatting,
   prop order), only its meaning.
3. Because generated code carries `#[component(declarative)]`, a hand
   edit that leaves the subset fails to compile instead of silently
   breaking the round trip.

### 9.4 Rust to JSON, the full mapping

Approved by Nicho on 2026-12-22. Authors write normal Rust;
`#[component(declarative)]` checks the subset and records the data form
in the catalog. Nobody writes JSON in Rust.

**Component.**

| Rust | JSON |
|---|---|
| `///` doc comment | `"doc"` |
| `#[component(declarative)]` | `"format": 3, "kind": "component"` |
| fn name | `"name"` |
| parameters | `"props"` |
| the `ui!` body (after `let` substitution) | `"body"` |

**Props.**

| Rust | JSON |
|---|---|
| `label: String` | `{"name": "label", "type": "text"}` |
| `#[prop(default = "Remove")] remove_label: String` | `"default": {"text": "Remove"}` |
| `checked: bool` | `"type": "bool"` |
| `count: f32` / `i32` | `"type": "number"` (`"integer": true` for integer types) |
| `Option<T>` | `"optional": true` |
| `size: Size` where `Size` derives `PropControl` | `"type": {"choice": ["sm", "md", "lg"]}` (snake keys by `choice_key`, D-25) |
| `tone: ToneRef` (Rust spelling of the overview's `Tone<"intent">`, D-20) | `"type": {"tone": "intent"}`: any tone the theme's `intent` group defines |
| `#[prop(tone_group = "category")] tone: ToneRef` | `"type": {"tone": "category"}` |
| `IconData` | `"icon"` |
| `ImageSource` | `"image"` |
| `Token<Color>` | `{"token": "color"}` (no `Token<T>` type exists yet, so the lowering can't read one and codegen refuses a token prop, G-6) |
| `Vec<TabItem>` (a plain struct of these types) | `{"list": {"record": {…}}}` |
| `Option<Element>` | `"slot"`, optional |
| `Children` | `"children"` |
| `Option<Rc<dyn Fn(bool)>>` | `{"event": ["bool"]}`, optional |
| `#[prop(updates = checked)]` | `"updates": "checked"` |
| `#[prop(label)]` | `"label": true` |

**Body.**

| Rust (`ui!`) | JSON |
|---|---|
| `view(…) { … }` | `{"id", "c": "view", "props", "children"}` |
| a declarative component | `{"c": "app::Badge", …}` |
| a Rust component that isn't declarative | the same node with `"native": true` (opaque, D-16) |
| `children` | `{"slot": "children"}` |
| a slot prop | `{"slot": "leading"}` |
| `if … { } else { }` | `{"if", "then", "else"}` |
| `x.is_some()` | `{"is_set": …}` |
| `match` on a choice | `{"match", "arms", "_"}` |
| `for x in list, key = …` | `{"for", "as", "key", "body"}` |
| adjacent nodes | a list |

**Values.**

| Rust | JSON |
|---|---|
| literals | `{"text"}` / `{"number"}` / `{"bool"}` |
| `Size::Md` (a component's choice type) | `{"choice": "md"}` (D-25) |
| `FlexDirection::Row`, `Role::Tab` (framework enums) | `{"choice": "Row"}`, `{"choice": "Tab"}` |
| `Easing::EaseOut` (an enum with payload variants) | `{"ease_out": true}` |
| `icons_lucide::X` | `{"icon": "lucide::x"}` |
| a prop | `{"prop": …}` |
| a loop item's field | `{"item": …, "field": …}` |
| an f-string | `{"template": […]}` |
| `.not()`, `.and(b)`, `.or(b)` on a handle; `!`, `&&`, `\|\|` on `#[prop(static)]` values (D-39) | `not` / `and` / `or` |
| `.eq(b)`, `.ne(b)` on a handle; `==`, `!=` on static values | `eq` / `ne` |
| `.is_some()`, `.is_empty()` | `is_set` / `is_empty` |
| `c.select(t, e)` on a handle; an `if` value on static values | `select` |
| a pure `let` | substituted at each use |
| `let pad = compact.select(8.0, 12.0);` | `{"select": [{"prop": "compact"}, {"number": 8}, {"number": 12}]}` at each use of `pad` |

No arithmetic or comparison in pass 1.

**Events.** The lowering reads these spellings today. Which of them
compile, and whether events get a declarative structure instead, is
Q-11; until it is answered a definition with an event doesn't compile
(9.2).

| Rust | JSON |
|---|---|
| `on_click = on_remove` | `{"emit": "on_remove"}` |
| `move \|\| on_change(!checked)` | `{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}` |
| `move \|v\| on_change(v)` | `"args": [{"arg": 0}]` |
| `navigate("x")` | `{"navigate": "x"}` |
| `open_url(u)` | `{"open_url": …}` |
| `action::toast_show(m)` | `{"action": "toast.show", …}` |
| a hand-written fn | `{"slot_fn": …}` (a no-op in the preview) |

**Styles** (`stylesheet!` and `component_styles!` become `"sheets"`).

| Rust | JSON |
|---|---|
| `root(t) { … }` | `"root": {"base": {…}}` |
| `t.space.md()` | `{"token": "space-md"}` (shorthands expanded) |
| `12.px()` | `{"px": 12}` (raw values allowed, D-11) |
| `rgb(…)` | `{"color": "#…"}` |
| `pct`, `auto`, `full` | `{"percent"}`, `{"auto"}`, `{"full"}` |
| enum values | `{"choice": "Row"}` (variant name); payload enums `{"<snake_variant>": …}` (3.5) |
| a variant arm `text_right(t) { … }` | arm key `"text_right"` |
| `hovered`, `pressed`, `focused`, `disabled` | `"states"` |
| `breakpoint md` | `"breakpoints"` |
| a breakpoint inside a variant arm (#3861) | `"breakpoints"` inside that arm (3.5) |
| a variant axis | `"axes"` |
| `compound` | `"compounds"` |
| `*_transition` | `"transitions"` |
| `t.intent("primary").solid_bg()` (a literal key) | `{"token": "intent-primary-solid-bg"}` (WP-Y accessor, WP-J lowering) |
| a tone bound to a prop inside an arm | `{"token": "intent-{tone}-solid-bg"}`, once WP-Y2 adds the sheet form (D-27); a non-literal key is `sheet_not_data` today |
| node style `BadgeStyles::root().set(tone)`, `.raw("tone", "danger")` or `.tone(tone)` | `{"sheet": "root", "axes": {"tone": {"prop": "tone"}}}` after attaching (D-26, D-30); `.raw` gives `{"choice": "danger"}` |
| `vh`, `vw`, `dvh` lengths and `display: none` (#3866, #3860, landed) | model values (3.5) |

**Tokens and themes.**

| Rust | JSON |
|---|---|
| `#[derive(Tokens)]` struct | `tokens.json` groups |
| `#[tokens(tones)] intent: ToneGroup<Intent>` | a theme tone group `intent` whose `tokens` are `Intent`'s (4.3, D-28) |
| `#[tokens(default)]` | the theme's `"tokens"` (shared by all modes) |
| light and dark values | `"modes"`, overriding only what differs |
| idea-theme `extend` | `"extends": "base"` plus keys under each group (4.3) |
| Rust-computed shades | `"derive": {"intent.*.hover-bg": "mix(intent.*.solid-bg, black, 10%)"}` (4.3) |

**Refused**, each a compile error with its reason: `signal()`, `Signal`
or `Ref` props (pass 2); `bind` handles and builder chains; `let`s that
call functions or methods; handlers that return values or do more than
one call; enum props without `PropControl`; generics; animation beyond
transitions and presence (D-17); primitives without `ui!` tags
(phase 0); a style binding to a styles type whose sheets aren't data
(`sheet_not_data`, through the `DeclarativeSheets` marker, D-31); a
choice variant with no snake key (D-25); from WP-V3, a `.get()`,
operator or non-combinator method on a prop handle (`reactive_read`,
D-39) and a prop handle passed to a set-once setter
(`set_once_reactive`, D-38).

### 9.5 Primitive setters: live or set-once (D-38, WP-V2)

Every `glue.rs` setter (`crates/runtime/vocabulary/src/glue.rs`) that
takes a plain type today, listed by its `ui!` prop. **Live**: WP-V2
moves it to `impl IntoValue<T>` (a plain value, a `Reactive`, a
signal) with a live update path on every backend, and plain values
keep compiling. **Set-once**: it stays plain, its doc says "set once at
mount", and inside `#[component(declarative)]` a prop handle passed to
it is refused (`set_once_reactive`) with a message asking for
`#[prop(static)]` on that prop. Setters that take `impl IntoValue`,
`impl Into<Reactive<…>>`, a style, a handler or a handle today are not
listed; neither are `virtualizer` and `virtual_grid`, which have no
`ui!` tag (3.2).

"A live update path on every backend" has the one exception D-38
names: where a backend ignores a prop at creation, its update op is a
documented no-op. WP-V2 added 15 update ops. They are trait methods in
`runtime-vocabulary` (`crates/runtime/vocabulary/src/caps/`), not in
`runtime-shared`, and each defaults to `unimplemented!`:

| Trait (`caps/` module) | Ops |
|---|---|
| `InputOps` (`input.rs`) | `set_preserves_focus` |
| `PressableOps` (`input.rs`) | `set_pressable_activation` |
| `TextOps` (`text.rs`) | `set_text_selectable` |
| `ButtonOps` (`text.rs`) | `update_button_icons` |
| `LinkOps` (`media.rs`) | `update_link_new_tab` |
| `PortalOps` (`nav_overlay.rs`) | `update_portal_target`, `update_portal_trap_focus` |
| `ScrollOps` (`scroll.rs`) | `update_scroll_end_threshold` |
| `SafeAreaOps` (`scroll.rs`) | `update_keyboard_avoiding` |
| `VirtualizerOps` (`scroll.rs`) | `update_virtualizer_layout`, `update_virtualizer_start_threshold` |
| `TextInputOps` (`widgets.rs`) | `update_text_area_placeholder`, `update_text_area_layout` |
| `SliderOps` (`widgets.rs`) | `update_slider_range` |
| `ActivityIndicatorOps` (`widgets.rs`) | `update_activity_indicator_color` |

| Primitive | `ui!` prop (today's type) | Class | Why set-once, or the note |
|---|---|---|---|
| `view` | `safe_area` (`SafeAreaSides`) | live | |
| `view` | `preserves_focus` (`bool`) | live | |
| `view` | `anchor` (`impl Into<String>`) | set-once | the in-page anchor's name, registered at mount |
| `view` | `container` (no argument; `container = true\|false` literal) | set-once | descendants' container queries resolve against it from mount |
| `keyboard_avoiding_view` | `behavior` (`KeyboardAvoidBehavior`) | live | |
| `keyboard_avoiding_view` | `animated` (`bool`) | live | |
| `keyboard_avoiding_view` | `safe_area` | live | |
| `text` | `selectable` (`bool`) | live | |
| `button` | `leading_icon`, `trailing_icon` (`IconData`) | live | |
| `icon` | `data` (constructor argument, `IconData`) | live | `data_dyn` exists in the builder |
| `icon` | `size` (`f32`) | live | today mints a square sheet per size; the live path swaps sheets |
| `icon` | `draw_in` (`u32`, `Easing`), `animate` (`StrokeAnimation`) | set-once | a mount animation; `stroke` is the live progress |
| `image` | `loading` (`ImageLoading`), `fetch_priority` (`FetchPriority`) | set-once | read when the request starts |
| `slider` | `min`, `max` (builder `range(min, max)`), `step` (`f32`) | live | `range` takes two `impl IntoValue<f32>` |
| `text_input` | `placeholder` (`String`) | live | `placeholder_dyn` exists |
| `text_input` | `autofocus` (`bool`) | set-once | focus is taken at mount |
| `scroll_view` | `horizontal` (`bool`), `axis` (`ScrollAxis`) | set-once | the scroller's axis is fixed at creation |
| `scroll_view` | `safe_area`, `bounces`, `always_bounce` (`bool`), `end_reached_threshold` (`f32`) | live | |
| `activity_indicator` | `size` (`ActivityIndicatorSize`) | live | `size_dyn` exists; `size_reactive` stays for closures |
| `activity_indicator` | `color` (`Color`) | live | `color_dyn` exists |
| `link` | `target` (`LinkTarget`) | live | |
| `link` | `anchor` (`impl Into<String>`) | live | part of the href, which is already live through `url` |
| `overlay` | `placement` (`ViewportPlacement`), `backdrop` (`BackdropMode`), `trap_focus`, `click_through` (`bool`) | live | |
| `overlay` | `layer` (`PortalLayer`) | set-once | the layer the portal mounts into |
| `anchored_overlay` | `target` (constructor argument, `AnchorTarget`) | set-once | the anchor node, bound at mount |
| `anchored_overlay` | `side` (`ElementSide`), `align` (`ElementAlign`), `offset` (`f32`), `collision_insets` (`EdgeInsets`), `backdrop`, `trap_focus` | live | |
| `anchored_overlay` | `layer` | set-once | as `overlay` |
| `presence` | `enter`, `exit` (`PresenceAnim`) | live | read when a transition starts |
| `flat_list` | `safe_area`, `overscan` (`f32`), `lanes` (`Lanes`), `gap` (`f32`), `main_spacing`, `cross_spacing` (builder `spacing(main, cross)`), `end_reached_threshold`, `start_reached_threshold` (`f32`) | live | `spacing` takes two `impl IntoValue<f32>` |
| `flat_list` | `axis` (`Axis`) | set-once | as `scroll_view` |
| `flat_list` | `anchor` (`ListAnchor`) | set-once | which end the list holds is chosen at creation |
| `text_area` | `placeholder` (`String`), `min_rows`, `max_rows` (`u32`), `wrap` (`bool`) | live | |
| `text_area` | `code_mode` (no argument), `autofocus` (`bool`) | set-once | `autofocus` as `text_input` |
| `pressable` | `preserves_focus` (`bool`), `activation` (`PressActivation`) | live | |
| common | `a11y_label`, `a11y_hint` (`impl Into<String>`), `a11y_role` (`Role`), `a11y_heading_level` (`u8`), `a11y_hidden` (`bool`), `a11y_traits` (`AccessibilityTraits`), `live_region` (`LiveRegionPriority`), `accessibility` (`AccessibilityProps`) | live | 3.3's model props; `accessibility`'s action handlers stay events |
| common | `test_id` | set-once | generated from the node id (3.3) |

## 10 Acceptance and idea-ui migration

### 10.1 Phase 1 acceptance: the demo library

A demo project (`examples/design-demo-library`, new) defines a small
component library primitives-first, as declarative definitions, with
its own token set and one theme with light and dark modes. It is shown
in the live preview, and every component round-trips through codegen.
The demo is still phase 1's acceptance target (D-7). Its components are
new code modelled on idea-ui's ("From" below), so they are free to be
controlled and to use transitions; idea-ui's own migration is section
10.2.

| Component | From | What it shows |
|---|---|---|
| Text | new | text with a `variant` axis (body, muted, caption) and templates |
| Heading | new | `level` choice to size and weight arms |
| Stack | idea-ui Stack | axes from props, children slot |
| Card | idea-ui Card | tone token templates, children, `elevated` arm with shadow |
| Badge | idea-ui Tag | optional icon, optional event, replaceable labels |
| Avatar | idea-ui Avatar | image or initials by `if`, sizes |
| Button | idea-ui Button | tone × variant × size, hover and pressed states, transitions, disabled, loading spinner |
| Divider | new | the smallest definition |
| Checkbox | idea-ui Checkbox | controlled, `updates` pairing, computed event argument |
| Switch | idea-ui Switch | controlled, thumb by axis + transform transition |
| Tabs | idea-ui Tabs | list of records, `eq` against the item, event argument from the item |
| Field | idea-ui Field | controlled text input, label, help and error |
| Collapsible | idea-ui Collapsible | controlled, Snap transition, chevron transform |

Plus one showcase screen that places each component in a few states,
and one with a two-column layout that changes at `md`. Pass 2 adds
Accordion and Tooltip to the same library.

**Acceptance (T-1 to T-8):**
- every definition passes the check and draws in the stock preview at
  phone and desktop width, in light, dark and Both;
- placed controlled components respond in the preview through the
  harness's `updates` pairing;
- every definition round-trips (`lower(codegen(D)) == D`);
- the generated crate compiles and its tests pass, with no idea-ui or
  idea-theme dependency;
- the catalog lists each component as declarative, and lists the idea-ui
  components with their verdicts;
- a static publish of the showcase follows the OS mode with no script.

### 10.2 idea-ui migration

Decided by D-13: idea-ui's components move to the declarative model,
keeping their props, unless a component can't be expressed. This runs
after phase 1's export and run-time tracks (WP-I, WP-J, WP-Y, WP-S),
in batches (WP-U1 to WP-U4), each one implementer session or two.

**The rule, applied per component.** A component migrates when all of
these hold; otherwise its file is left as it was and it goes on the gap
list (10.3) with the reason:
1. Its source is rewritten in the subset (9.2) with
   `#[component(declarative)]`, and every prop keeps its name, type,
   default and doc.
2. **Props unchanged:** every caller in the workspace compiles with no
   edit outside the component's own file (`cargo check` of idea-ui, its
   dependants in the workspace and the examples that use it).
3. **Look unchanged** (D-17): before rewriting, the WP commits a
   snapshot of the component's SSR output for each of its preview
   states, with class names replaced by their rule text so the premint
   hash doesn't matter. After the rewrite the snapshot is identical. For
   native behaviour that SSR can't show (icon tint, transforms), the
   closest headless test is used and named in the report (AGENTS.md §8).
4. Animations are style transitions or `presence` only (D-17).
5. Tones keep working for app-registered tones (4.3, WP-S).

Accessibility and replaceable-text gaps (F-4) are fixed in the same
rewrite only where that adds a prop with a default and changes no
pixel; otherwise they are noted for a separate change.

**Batches** (files under `crates/ui/idea-ui/src/components/`):

| WP | Components | Expected trouble |
|---|---|---|
| WP-U1 | `stack`, `center`, `spacer`, `divider`, `grid`, `surface`, `card`, `typography`, `list` | `let` style builders (now allowed), Card's tone tint |
| WP-U2 | `avatar`, `tag`, `chip`, `alert`, `progress`, `skeleton`, `spinner`, `icon`, `image`, `link`, `breadcrumbs`, `pop_in` | `Adornment` and other closure-holding prop types, icon tint (F-3) |
| WP-U3 | `button`, `icon_button`, `segmented_control`, `radio`, `pagination`, `slider` | builder code, tone × variant fills, `bind_to` |
| WP-U4 | `modal`, `textarea`, `toast` | Modal's sheet sizing and slide; toast timers |

**Not attempted in this spec** (they go straight onto the gap list from
their catalog verdicts, WP-T): `checkbox`, `switch`, `tabs` and
`collapsible` (with Accordion), decided Rust until pass 2 by D-13;
`field`, `menu`, `menu_panel`, `tooltip`, `popover`, `hover_card`,
`select`, `autocomplete`, `date_picker`, `date_input`, `time_input`,
`calendar`, `picker_sheet`, `typed_field` and `table/`, whose spike or
catalog evidence shows state, element refs, timers or borrowed key
handlers. The helpers `menu_keys`, `press_drag` and `tone_slots` are not
components.

### 10.3 The declarative gap list

A standing document, `docs/declarative-gaps.md` (new, WP-T): every
component that stays Rust, why, and what model extension would let it
move. It is how the gaps drive the next passes.
- **Generated part:** a table from the catalog verdicts (section 7) for
  idea-ui, grouped by reason kind, written between markers by
  `idealyst catalog gaps --crate idea-ui` (new subcommand, WP-T).
- **Hand part:** per gap, the proposed extension and the pass it belongs
  to. The migration WPs add a row for each component they leave in
  Rust.

Seeded from the spike and the answers:

| Component | Stays Rust because | Extension that would move it | Pass |
|---|---|---|---|
| Checkbox, Switch, Tabs | uncontrolled today; going controlled breaks callers' props (D-13) | declarative signals (`state`, `set`, `toggle`) | 2 |
| Collapsible, Accordion | uncontrolled; Measured height tween; Accordion's per-item element bodies | signals; list items with slots; declarative animation | 2, later |
| Field | `field_ref`, `on_key_down`, `on_paste`, `leading_when` closures | element handles as data; actions that return an outcome | 2 and later |
| Menu, SubMenu | `Ref` anchor from outside, press-drag, key registry, hover-intent timers | refs across definitions; timer and roving-focus primitives | 3 |
| Tooltip | hover state, delay timers, shared warm window | signals; timer primitive | 2, 3 |
| Button, Tag (tone × variant) | tone fills come from `extend` hooks; no `component_styles!` form binds a tone inside an arm, so a tone template can't be written in Rust | WP-Y2's tone-binding sheet form (D-27) | 1 |

### 10.4 Open gaps found during implementation

Gaps the work packages found and left, each refused or flagged by name
where it bites, none silently wrong. IDs are stable like the others in
this spec. Each needs a WP or a D item before it is closed.

| ID | Gap | Where it bites | Found by |
|---|---|---|---|
| G-1 | `flat_list` has no row template in format 3 | the interpreter draws a `flat_list` empty with a note (3.2) | WP-E |
| G-2 | image `srcset` is opaque (`code_expression`) in the manifest | the model names one image in `src`; responsive sources are out | WP-J; the manifest row landed with #3859 (cc88954d0) |
| G-3 | **Closed** (d20519e84, fixture b8b8e7472, and the `ui!` change of 2026-12-23): codegen writes a template hole that reads a field (`{"item": "tab", "field": "label"}`) as `"{tab.label}"`, the lowering reads it back, and `ui!`/`jsx!` f-strings accept a one-field hole (Nicho approved 2026-12-23; deeper paths, indexing and calls stay refused). Pinned by `fstring_field_hole_reads_one_field` (macros-expand) and `tests/text_fstring_field_holes.rs` (runtime-vocabulary) | none left for G-3; the generated module still doesn't compile for G-12's reasons | WP-H |
| G-4 | codegen refuses a literal image, colour or token value in a body (the lowering has no Rust spelling for them) | an `image` with a literal `src`, an `icon` with a literal `color` | WP-H |
| G-5 | codegen refuses a single record prop (the lowering reads only a list of records) and a non-empty list or record default | | WP-H |
| G-6 | codegen refuses a token prop: no `Token<T>` Rust type exists | 5.2's `token` type is data-only | WP-H |
| G-7 | **Closed** (b687e064f, fixture b8b8e7472): codegen refused names that are Rust keywords, including token groups such as `type`. It now writes them as raw fields (`r#type`, 4.2); `self`, `Self`, `super` and `crate` are still refused by name | was: 4.2's example and `design_new`'s starter token set have a `type` group, so a starter project's token module didn't generate | WP-H |
| G-8 | format 3's `ProjectScope` lists no registered actions | every `{"action": …}` in a project definition is refused as unknown until an action registry feeds the scope | WP-G |
| G-9 | **Closed** (74a285c28, #3902): the catalog's primitive table lacked text styled runs, view `container`, and text_input `placeholder_color` and `content_sensitivity`, so the manifest did too. It now lists every inline prop (`regression_3902_catalog_props_match_the_inline_prop_surface`); styled runs are listed as not data until #3920 (3.2) | was: those props in 3.2 weren't in the model | WP-A |
| G-10 | no app or navigator module codegen for a format-3 app | `design_generate` writes definitions and tokens, not the app | WP-H |
| G-11 | codegen refuses a number prop's `min`/`max`: `#[prop]` has no range | | WP-H |
| G-12 | the generated definition modules don't compile (9.2). Q-10 is decided (D-36 to D-40): WP-V1 to WP-V3 make event-free definitions compile; a definition with an event prop waits on Q-11 | `design_generate check=true` and WP-K's "generated crate compiles" | WP-H; WP-V3 closes it, Q-11 the remainder |

## 11 Impact

### 11.1 The website-builder plan (draft 0.3.1)

Nicho's decisions D-7 to D-16 there still stand where they're about
sites; the model parts change. Work packages by fate:

| WP | Title | Fate |
|---|---|---|
| WP-1 | Site model format and checks | **Carries over**, written against format 3's app file |
| WP-2 | Stock theme lowering shared between wasm and native | **Changes**: becomes theme and mode installation from token sets (this spec's WP-D); no idea-theme lowering |
| WP-3 | Stock icon choices bug | **Drops** with the kit tier, unless the bug is in the icon catalog itself (check before closing) |
| WP-4 | idea-ui additions for sites | **Drops**. Same-tab links (D-12) are the `link` primitive with a route id; responsive grid columns are breakpoint arms |
| WP-5 | idea-ui-layout `Band`, background images | **Changes**: Band becomes a declarative component (an absolutely positioned image layer, scrim and centred column), which D-15 already planned for primitives |
| WP-6 | Stock site host and `export_site` | **Carries over**. Skeleton landed (2f23568c4): `export_site`, per-route render behind a `PageSource` seam, BR-7 swap, report. The format-3 `PageSource` landed with WP-E (76c300807): `design_live::v3::Pages`, exported by design-host's `export_site_v3` through the same loop (D-33). The rest waits on WP-1, WP-2, WP-18 and WP-20 or their replacements here |
| WP-7 | Framework head tags and document options | **Done** (0d71ad2b8), framework |
| WP-8 | design-mcp `design_publish`, `design_asset`, site tools | **Carries over**; the asset parts already landed |
| WP-9 | Live preview and `design_preview` for sites | **Carries over**; the image parts already landed |
| WP-10 | Site guide and docs | **Changes**: written for primitives and declarative components |
| WP-11 | Section recipes visual check | **Changes**: recipes become declarative components in a site library |
| WP-12 | The Rust path: codegen for sites and layout components | **Changes**: folds into format-3 codegen (WP-H) |
| WP-13 to WP-17 | SDK set: `sdks` field, audit, preview linking, packaging, sample data | **Carry over, later**: SDK components are native components (11.4); they don't block phase 1 |
| WP-18 | Layout component | **Changes**: a layout is a declarative component with a `page` slot; `instantiate` is the interpreter's instancing. DB-6's outlet node becomes a slot |
| WP-19, WP-20, WP-22 | Model sheets, their rendering, their codegen | **Replaced** by this spec's sheets (5.4), WP-C and WP-H, with the full style vocabulary |
| WP-21 | `link` primitive and the primitives scaffold | **Replaced** by the manifest (every tagged primitive) and a primitives scaffold in WP-G |
| WP-23 | Studio image upload | **Done** (738040174); keeps working |
| WP-24 | A site without idea-ui, end to end | **Changes**: every site is without idea-ui now; it becomes a site built from the demo library |
| WP-25 | Framework `object_position` style | **Done** (9a77992e6), framework; the manifest picks it up |

Decisions there that change:
- **D-14** ("must not assume idea-ui") is now the base rule, not a track.
- **D-16** (model sheets take tokens, choices, unitless numbers,
  percentages and `vh`, no raw pixels or colours) and **Q-14** are
  superseded by D-11 here: raw values are allowed, with the `theme-only`
  lint as a warning. `vh` stays: the framework gains viewport units
  through #3866, and the manifest picks them up.
- **Q-13** (whether using idea-theme's tokens forces idea-ui) goes away:
  the project declares its own token set (section 4).
- **D-10** (no idea-ui-site crate) holds, and is simpler: sections are
  declarative components in the project.

Order (D-19): the model-touching website WPs wait until this spec's
phase 1 lands. The framework and publishing WPs ran first: WP-7
(0d71ad2b8), WP-25 (9a77992e6) and WP-6's skeleton (2f23568c4) have
landed, not yet pushed.

### 11.2 What must keep working

- **Live studio layout** (0b69941c4): the file list, full-height renders
  and footer controls are independent of the model format. The footer
  gains the mode switch and theme picker (WP-F).
- **Images** (738040174): asset serving under `/assets/`, the upload
  route and token, the Images panel and `design_asset` stay. Two
  format-dependent parts move to format 3: the walker's image drawing
  (now the `image` primitive builder) and `design_asset`'s "nodes that
  use it" scan, which reads `src` props.
- **Live preview**: the server, events, follow-edits, error banner and
  "last good drawing" behaviour stay; only what a revision contains
  changes.
- Each WP that touches these runs their existing tests.

### 11.3 Format-2 designs

No migration (D-5). Format 2 and its kit tier, the previews-based kit
walker path and `ControlValue` lowering are removed when phase 1's
interpreter lands. The fixture designs under `crates/design/fixture`
are rewritten in format 3 or deleted, with the golden test moving to
the demo library.

### 11.4 SDK capabilities, later

A future want, sketched only: someone compiles a local copy of the
design tool with SDKs that add platform capabilities.
- **Primitives and components from an SDK** register through the scene
  Registry as today (`docs/runtime-extensions.md`), plus a manifest
  fragment (the SDK's catalog entries) so the model knows their props.
  They are native components in the model: placeable, with typed props,
  drawn through their previews.
- **Actions and expression operators** register in the action and
  operator registries (5.9) with argument and result types, from the
  SDK's catalog entries.
- **Capabilities** are declared: a definition lists what it `uses`
  (`camera.capture`), the check refuses an unknown one, and a host
  without the SDK shows a labelled placeholder with the capability name.
- The local build links the SDKs into its preview host the way
  `--project-host` links a project today.

### 11.5 Framework bugs this spec depends on

Filed on 2026-12-22 from the moran-site rebuild and fixed in separate
worker batches, so they are not work packages here. Each WP that needs
one lists it under "Depends on".

| Bug | What | Where it lands in this spec |
|---|---|---|
| [#3857](https://lumitask.app/lumi/idealyst/t/3857) | `pressable` has no `ui!` tag | finding F-1, phase 0; WP-0a, WP-A and every interactive component wait on it |
| [#3860](https://lumitask.app/lumi/idealyst/t/3860) | `display: none` | a style value (3.5); the manifest picks it up |
| [#3861](https://lumitask.app/lumi/idealyst/t/3861) | breakpoints nested inside variant arms | the sheet data form allows `"breakpoints"` inside an axis arm (3.5); WP-B, WP-C and WP-J |
| [#3866](https://lumitask.app/lumi/idealyst/t/3866) | viewport units (`vh`, `vw`, `dvh` …) | length values (3.5); the manifest picks them up |

## 12 Work breakdown

Sizes: S about a day, M 2–3 days, L 4–5 days, for one implementer. WP
letters avoid clashing with website-builder's numbers. Each WP is a task
in LumiTask project #3868, titled by its ID. "Owns" names the files a WP
may change; two WPs that run at the same time own disjoint files. Every
WP updates the docs that describe what it changes (AGENTS.md §2) and
runs the existing tests of the crates it touches.

### 12.0 Progress (2026-12-24)

| WP | State | Commit |
|---|---|---|
| WP-0a | nothing left: the `pressable` and `text_area` tags and the tie test landed with #3857 | f285e4836 |
| WP-0b | done (#3870) | bfd791c29 |
| WP-A | done (#3871) | 77ea551d9 |
| WP-B | done (#3872) | ab6b077e3 |
| WP-R | done (#3873) | 083fdcd3b |
| WP-Y | done (#3874) | b31efbc3f |
| WP-C | done (#3875) | 39f88c0eb |
| WP-D | done (#3876) | 5af8a90bd |
| WP-E | done (#3877) | 76c300807 |
| WP-G | done (#3879) | 224bb8806 |
| WP-I | done (#3880) | 5997321a8 |
| WP-J | done (#3881) | 6ee626a4b |
| WP-H | done (#3882); round trip passes, generated definition modules don't compile yet (G-12) | 3fca9bec3 |
| WP-T | done (#3886) | 771eaaccb |
| WP-F | done (#3878) | 5290321e2 |
| WP-S | done (#3885): idea-theme's token set, theme and tone groups as data, and `over()` in `derive.rs` (D-21); T-11's data half passes, its render half (a registered tone renders a migrated component) waits on WP-U | 7a249eb07 |
| design-host `render` on format 3 | done (#3910), outside the original WPs (D-34) | fc9ef6e6c |
| G-3 (codegen and lowering half), G-7 (10.4) | done; fixture cases in the format-3 round trip | d20519e84, b687e064f, b8b8e7472 |
| G-9 (10.4) | done (#3902) | 74a285c28 |
| WP-Y2 (#3908) | added in 0.3.0; not started | |
| WP-V1 (#3942) | done; reviewed ready (added in 0.4.0, D-37) | b1ed158c9, 97296e180 |
| WP-V2 (#3943) | done, with review fixes and rework (added in 0.4.0, D-38) | be61d8051, c6752a13c, 7c16ef65b, 03e9744bf; 6fdb87ef4, 7be8a9ab7, b9603164f, 0db3a8e76, e1eeeee8a; 85acdf196, e425326a9 |
| WP-R1 (#3990) | open (added in 0.5.0) | |
| WP-R2 (#4029) | done (added in 0.5.0) | 85acdf196 |
| WP-R3 (#4030) | done (added in 0.5.0) | e425326a9, f2ece4f4b, 871b90bce |
| WP-V3 (#3909) | added in 0.4.0 (replaces 0.3.0's WP-V placeholder); not started | |
| WP-K, WP-L, WP-U1 to WP-U4 | not started | |

### 12.1 Phase 0: framework gaps (before phase 1, small)

`pressable`'s tag is #3857, outside this project (11.5).

| WP | What | Owns | Size | Depends on | Done when |
|---|---|---|---|---|---|
| WP-0a | `text_area` `ui!` tag and emitter (F-1). Extend the catalog-table-to-tag test #3857 adds so it covers `text_area`; if #3857 landed without that test, add it | `crates/runtime/macros-parse/src/primitives.rs`, the `ui!` emitter in `crates/runtime/macros-expand/src/ui.rs`, `crates/mcp/catalog/src/primitives.rs` (test only) | S | #3857 | the tie test passes; `text_area(value = v, on_change = f)` compiles in a `ui!` test |
| WP-0b | Icon and spinner colour from their own style on every backend (F-3). Verify per backend first and report which already honour it. **Done** (bfd791c29): the D-35 contract | the icon and activity-indicator paths of each backend crate | S–M | none | a per-backend unit test sets `color` in the icon's sheet and reads it back from the platform view; idea-ui's tint read-back still passes |

### 12.2 Phase 1 (pass 1): reach the demo library

| WP | What | Owns | Size | Depends on | Done when |
|---|---|---|---|---|---|
| WP-A | Framework manifest (3.1): typed primitives, style values with enum lists and struct schemas, token kinds, a flag per framework feature that may be missing (arm breakpoints, viewport units, `display: none`; all present now); generated from the catalog and `style_property_kinds`, test-pinned | new `crates/design/manifest/` | M | WP-0a, #3857 | T-1 |
| WP-B | Format 3 definitions: props (incl. `choice`, `tone`), slots (filled through a node's `"slots"` map), sheets (incl. arm breakpoints, gated by the manifest flag), nodes (incl. `native`), expressions (incl. `select`), actions, reserved pass-2 keys; check (5.11, with the `theme-only` warning over sheets) and edit ops (5.11, D-24) | new modules under `crates/design/model/src/v3/` except `theme.rs` and `derive.rs` | L | WP-A | T-2 |
| WP-R | Format 3 token sets and themes: modes, `extends`, tone groups, `derive` (parser and the functions, on `Srgb8` in `design_model::v3::derive`, not on `runtime_shared::color::Rgba`, D-22), their checks and the theme rules of D-23, `ThemeOp`/`TokenSetOp` (4.2, 4.3). WP-S adds the fifth function, `over` (D-21) | `crates/design/model/src/v3/{theme.rs,derive.rs}` | M | WP-B | T-10 |
| WP-Y | Tone-templated token references for Rust sheets: `#[derive(Tokens)]` gains tone groups (`#[tokens(tones)] field: ToneGroup<Shape>`, D-28), so `t.intent(tone).solid_bg()` in `stylesheet!`/`component_styles!` yields the token `intent-<key>-solid-bg` for any `ToneKey` | `crates/runtime/vocabulary/src/tokens.rs`, the `Tokens` derive in `crates/runtime/macros/`, its tests | S–M | none | T-15 (run-time half) |
| WP-Y2 (#3908) | A framework sheet form that binds a tone prop's value inside an arm (for example an open axis arm, `variant tone { _(t, tone) { … } }`), its run-time resolution, WP-J's lowering of it to a `{tone}` template, and WP-H's codegen writing it back (D-27). Its exact syntax is the WP's first deliverable, reviewed by the manager before the rest | `crates/runtime/macros-expand/src/component_styles.rs` (and `stylesheet!` if it takes the form), the sheet module of `crates/runtime/macros-declarative/`, `crates/design/codegen/src/v3/{value.rs,sheets.rs}` | S–M | WP-J, WP-H | T-15 (template half) |
| WP-C | Sheets at run time: JSON sheet to `StyleSheet`, arm breakpoints (#3861), premint identity, SSR head CSS | new `crates/design/live/src/sheet.rs` | M | WP-B (#3861 for arm breakpoints) | T-14, and an SSR snapshot of the Badge sheet |
| WP-D | Tokens, themes and modes at run time: resolve `extends` and `derive` per mode, palettes, install, follow the scheme, switch | new `crates/design/live/src/theme.rs` | M | WP-R | T-5 |
| WP-E | Interpreter: primitive builders, instancing with prop signals, compiled expressions (incl. `select`), actions, native placements (D-16), revision patching, still mode; a format-3 `PageSource` for website-builder's `export_site` (`design_live::v3::Pages`, and `export_site_v3` in design-host's `site.rs`, D-33) | `crates/design/live/src/` except `sheet.rs` and `theme.rs`; may touch `crates/design/host/src/site.rs` for `export_site_v3` | L | WP-B, WP-C, WP-D | T-6, T-8 |
| WP-F | Studio: mode switch and theme picker in the footer, prop harness with `updates` pairing, event log; the stock renderer's format-3 path; the MCP side of #3910 (drop `design_preview`'s `--project-host` refusal for format 3, wire the request, README and tool wording) (D-34) | `crates/design/studio/`, `crates/design/mcp/src/live.rs`, `crates/design/preview/` (new `src/v3.rs` and `src/v3/`, and its `lib.rs`, `web.rs`, `Cargo.toml`) | M | WP-E, #3910 | T-7 |
| WP-G | design-mcp on format 3: `design_new` (with a starter token set and a light/dark theme)/`get`/`edit`/`check`/`vocabulary`/`guide`, primitives scaffold, remove the kit tier, refuse format-2 files by name, the format-3 app file (D-32) | `crates/design/mcp/src/` except `live.rs`; `crates/design/model/src/v3/app.rs` | M | WP-B, WP-R | the design-mcp tests, rewritten for format 3, pass |
| WP-I | Lowering library (9.2, 9.4: pure `let` substitution, `select`, `PropControl` choices, `ToneRef` tones, native verdicts) + `#[component(declarative)]` + catalog `DeclarativeEntry`/`DeclarativeVerdict` + catalog-scan allowlists + MCP `describe`/`list` fields | new `crates/runtime/macros-declarative/`, `crates/runtime/macros-expand/src/mcp_emit.rs`, `crates/mcp/catalog/`, `crates/mcp/catalog-scan/` | L | WP-A | T-3, T-9 (lowering half) |
| WP-J | Sheet lowering from `component_styles!`/`stylesheet!` (`DeclarativeSheetEntry`), incl. arm breakpoints and literal tone keys (templates wait for WP-Y2, D-27); the `DeclarativeSheets` gate (D-31); snake choice keys (D-25); the three binding spellings (D-26); attaching sheets to their component (D-30) | the sheet module of `crates/runtime/macros-declarative/` | M | WP-I, WP-Y | T-3 (sheet refusals), T-14 (lowering half), T-15 (lowering half, literal keys) |
| WP-H | Codegen: definitions to `#[component(declarative)]` + `component_styles!`, `select` written back inline, token sets and themes to `#[derive(Tokens)]` and theme constructors; round-trip test. Refusals and open gaps in 9.3 and 10.4 | `crates/design/codegen/`, `crates/design/fixture/` | L | WP-B, WP-R, WP-I | T-4, T-9 (round-trip half); the generated modules compiling is WP-V3's (G-12) |
| WP-V1 (#3942) | `Reactive<T>` becomes a `Copy` `{id, generation}` arena handle like `Signal` (D-37). `Reactive::Static(v)` and `Reactive::Dynamic(rc)` stay as constructor functions, so construction compiles unchanged; matching on the variants goes away (about 144 framework sites; CrewForge's 2 are reported, not touched). A handle belongs to the scope that created it and a stale read panics like a stale `Signal`. No `PartialEq`, `Eq` or `std::ops::Not` impl on `Reactive` (D-39). Docs: `docs/reactivity.md` and the idealyst-reactivity skill. **Done** (b1ed158c9, 97296e180; reviewed ready). The type is split from owned data as D-41 says | `crates/runtime/vocabulary/src/glue.rs` (the type), `crates/runtime/world/src/` (`Stored<T>`), and every framework site that matches on the variants | M | none | T-16 |
| WP-V2 (#3943) | The plain-typed primitive setters of 9.5's table: each **live** one takes `impl IntoValue<T>` with a live update path on every backend, plain values still compiling; each **set-once** one stays plain, says "set once at mount" in its doc, and is flagged `set_once` in the catalog's primitive table and the manifest (D-38). Notes: copy an existing live setter end to end (`scroll_padding_top`: glue, builder, prim, handler, remote codec, dev wire, each backend); route to an existing `_dyn` builder form where 9.5 names one; new update messages bump the remote codec and dev wire protocol numbers. Natural split if the manager wants two workers: the vocabulary, wire, web and SSR part first, then the native and GPU backends in parallel, each owning its own backend crates. **Done** (be61d8051, c6752a13c, 7c16ef65b, 03e9744bf; review fixes 6fdb87ef4, 7be8a9ab7, b9603164f, 0db3a8e76, e1eeeee8a; rework 85acdf196, e425326a9) | `crates/runtime/vocabulary/src/{glue.rs,caps/ (update ops),builders/,prims/,handlers/,remote/}`, `crates/runtime/shared` (value types), `crates/backend/*`, `crates/gpu-backend/*`, `crates/dev/{wire,server,client,host-mock}`, `crates/mcp/catalog/src/primitives.rs`, `crates/design/manifest/` (the `set_once` flag) | L | WP-V1 | T-17 |
| WP-R1 (#3990) | Stored-value hardening, from WP-V1's review: a hot patch that changes a function-local type's layout must not reuse the old slab; `Stored<T>` made invariant; decoding a `Reactive` inside data must not take a new slot each time; a once-per-site debug warning and a lint for a `Reactive` made in an effect body (ownership stays as `signal()`'s); Android world-id reuse during thread teardown. **Open** | `crates/runtime/world/`, `crates/runtime/vocabulary/src/remote/mod.rs`, the lint | M | WP-V1 | tests for the layout-changing hot patch, the `Stored` coercion, the decode slot counts and the warning |
| WP-R2 (#4029) | Live `icon` `data` swaps the glyph on macOS, iOS and Android, keeping colour, size and stroke progress (9.5, D-38). **Done** (85acdf196) | the three backends' icon and `newcore.rs` files, `coverage.toml`, `docs/primitives.md` | S | WP-V2 | T-17, the `icon` `data` row |
| WP-R3 (#4030) | Live a11y state that clears (Android `DISABLED`, iOS `isAccessibilityElement`) and T-17's missing read-backs. **Done** (e425326a9; tests f2ece4f4b, 871b90bce) | Android and iOS `a11y.rs`, the backends' live-setter tests | S–M | WP-V2 | T-17, the a11y rows |
| WP-V3 (#3909) | Declarative components compile under D-36 to D-40, events excepted (Q-11). The combinators on `Reactive` (D-39's table) and their lowering; the lowering's `is_none` arm removed; `ui!`'s type-directed `match` on a `Reactive<E>`, `if let Some(x)` on a `Reactive<Option<T>>` with an arm-scoped handle binding, and `Reactive` in the reactive `for` impls (9.2); per-axis setters on `SlotStyle` from `component_styles!` (on/off axes take a bool source); the refusal kinds `reactive_read` and `set_once_reactive` (7), the latter from a set-once table in `macros-declarative` tied to WP-V2's catalog flags by a test; codegen writing combinators and `#[prop(reactive)]` on list props (D-40); 9.2's Badge and Chip compiling. Nothing that passes or calls an event prop: that waits on Q-11 | `crates/runtime/macros-declarative/`, `crates/runtime/macros-expand/src/{ui.rs,component_styles.rs}`, `crates/runtime/vocabulary/src/slot_style.rs`, the control-flow helpers in `crates/runtime/vocabulary/src/glue.rs` (`__SwitchOn`, `__IfLetArm`, the reactive `for` impls), the combinators beside `Reactive` (WP-V1's file), `crates/design/codegen/src/v3/`, `crates/design/fixture/`, `crates/mcp/catalog/` (reason kinds), `docs/reactivity.md` | M | WP-V1, WP-V2 | T-18; G-12 closed for event-free definitions: WP-H's ignored `generated_definition_modules_compile` runs (events excluded) and `design_generate check=true` passes on the demo's event-free definitions |
| WP-K | Demo project and library (10.1), acceptance tests | new `examples/design-demo-library/` | M | WP-E, WP-F, WP-H, WP-V3 and Q-11 (for "the generated crate compiles") | T-1 to T-8 on the demo |
| WP-L | Docs (AGENTS.md §2): design README, the design guide, the idealyst-components skill on declarative components, `let` rules and the mapping (9.4) | `crates/design/README.md`, `docs/design-live.md`, the design guide, `.claude/skills/idealyst-components/` | S–M | WP-K | an audit of the touched docs finds no format-2 instructions left |

**WP-V1 to WP-V3** (added in 0.4.0): about 8–11 working days for one
worker in order, plus review; V2 is most of it (every live setter on
every backend). WP-V1 and WP-V2 are done (12.0).

**WP-R1 to WP-R3** (added in 0.5.0) are rework from the WP-V1 and
WP-V2 reviews. They are unrelated to WP-R (token sets).

**Total, phase 0 + phase 1:** about 50 working days single-threaded.
Two tracks run side by side after WP-B: the run-time track (R, C, D, E,
F, G) and the export track (I, Y, J, H), so with two implementers it is
roughly 6 weeks of calendar time.

### 12.2a Phase 1b: idea-ui migration and the gap list

Section 10.2 has the rule and the batches. WP-U1 lands first because
it adds the snapshot harness; WP-U2 to WP-U4 then own disjoint
component files and can run side by side.

| WP | What | Owns | Size | Depends on | Done when |
|---|---|---|---|---|---|
| WP-S | idea-theme as data: its token set, theme (light and dark) and tone groups `intent` and `palette` (4.3, D-29), with `derive` formulas reproducing every Rust-computed shade, adding `over` for the soft hover and pressed fills (D-21); registered Rust tones install their tone tokens under both group names | `crates/ui/idea-theme/` (a data export module and the registry's install), new `crates/ui/idea-theme/design/` data files; may touch `crates/design/model/src/v3/derive.rs` to add `over` | M | WP-R, WP-D, WP-Y | T-11 |
| WP-T | The gap list (10.3): `idealyst catalog gaps --crate <name>` and `docs/declarative-gaps.md`, seeded with 10.3's rows and every "not attempted" component | new `crates/tools/cli/src/cmd/catalog_gaps.rs`, its registration in `cmd/mod.rs` and `main.rs`, new `docs/declarative-gaps.md` | S–M | WP-I | T-13 |
| WP-U1 | Migrate the layout and text batch (10.2) and add the snapshot harness | those component files, new `crates/ui/idea-ui/tests/declarative_snapshots/` | M | WP-I, WP-J, WP-Y, WP-S | T-12 for each migrated component; gap rows for the rest |
| WP-U2 | Migrate the display batch | those component files, their snapshot files | M | WP-U1, WP-0b, #3857; WP-Y2 for `tag` | as WP-U1 |
| WP-U3 | Migrate the pressable-controls batch | those component files, their snapshot files | L | WP-U1, WP-0b, #3857, WP-Y2 (`button`'s tone × variant) | as WP-U1 |
| WP-U4 | Migrate the overlay and text-entry batch | those component files, their snapshot files | M | WP-U1, #3857 | as WP-U1 |

**Total:** about 15–18 working days. A component that fails the rule
costs little: its rewrite is dropped and a gap row is written.

### 12.3 Pass 2: declarative signals (separate, after phase 1)

| WP | What | Size |
|---|---|---|
| WP-M | `state` and `derived` in the format and check; set, toggle and list actions | M |
| WP-N | The expression language: arithmetic, comparison, formatting; the operator registry with SDK registration | L |
| WP-O | Interpreter: state as signals, derived as memos, actions that write | M |
| WP-P | Lowering and codegen: `let x = signal(lit)`, `memo`, closures that set | L |
| WP-Q | Library: Accordion, uncontrolled Collapsible and Tabs and a self-opening Popover in the demo; idea-ui's Checkbox, Switch, Tabs and Snap-mode Collapsible migrated with their props kept (10.2's rule) | M |

About 18–22 days. These WPs are sized, not specified: pass 2 gets its
own spec revision before any of them starts, so their LumiTask tasks are
placeholders. Declarative animation (5.9) is a later pass again. Menu and Tooltip need more than signals: element
refs across components, timers, and keyboard and pointer behaviours as
framework primitives (a roving-focus list, a hover-intent region). That
is a pass 3, not sized here.

### 12.4 Critical tests

- **T-1** The manifest covers every `canonical_primitive` tag and every
  `StyleRules` field; every allowed primitive has a tag. Unit.
- **T-2** Check rejects each pass-1 violation with its reason
  (state, derived, unknown action, bad token, unresolved template,
  missing mode value). Unit.
- **T-3** Each refusal kind in section 7 has a macro test that fails to
  compile with its message (trybuild-style) and a scan test that
  records the verdict. Integration.
- **T-4** Round trip: `lower(codegen(D)) == D` for every fixture and
  demo definition. Integration.
- **T-5** A mode switch changes only colour tokens and keeps state and
  scroll in the preview; both palettes appear in SSR output. Integration
  + SSR snapshot.
- **T-6** Demo library mount time against its generated Rust, with
  PhaseTimer, instrumentation off for the reported number. Benchmark.
  First measured by WP-E on the showcase fixture against a hand-written
  twin: 1.67× (8.4); WP-K re-measures on the demo library.
- **T-7** Studio layout, image upload and live-follow tests still pass.
- **T-8** Static publish of the showcase contains all text before
  script and both mode palettes. SSR snapshot.
- **T-9** `let` and `select` (D-10). A component with pure `let`s
  (a plain value, an `if` value, a `let` over another `let`) lowers to
  `select` and substituted values; `x.to_string()`, `theme()` and
  `let mut` in a `let` are refused with `impure_let`; codegen writes the
  `select` back inline and the round trip holds. Unit + trybuild.
- **T-10** Themes (D-14). Each derive function, `over` included
  (D-21), gives the expected bytes on fixed inputs (incl. alpha and
  round-half-up); an extension adds a
  tone that a component's `tone` prop accepts and whose templates
  resolve; a tone missing one group token, an `extends` cycle and an
  unknown function are each refused with their reason. Unit.
- **T-11** idea-theme as data equals Rust. For light and dark, every
  token and tone token from WP-S's data, resolved through `extends` and
  `derive`, equals the value idea-theme's Rust installs; an app tone
  registered with `register_tone` renders a migrated tone-taking
  component with that tone's colours. Integration.
- **T-12** Migration keeps props and look (D-13, D-17), per migrated
  component: every caller compiles unchanged, and the normalised SSR
  snapshot of each preview state equals the one committed before the
  rewrite. Integration + SSR snapshot.
- **T-13** Gap list. `idealyst catalog gaps --crate idea-ui` lists every
  idea-ui component whose verdict is no, with a reason kind, and the
  generated part of `docs/declarative-gaps.md` equals its output.
  Integration.
- **T-14** Breakpoints inside an axis arm (#3861). A sheet with an arm
  holding `"breakpoints": {"lg": …}` lowers from Rust, draws, and its
  SSR CSS has the arm's rule inside `@media (min-width: …)`; nesting a
  `"breakpoints"` inside an arm's breakpoint is refused; before #3861
  lands the key is refused with the manifest's reason. Unit + SSR
  snapshot.
- **T-15** Tone templates, in three halves. Run time (WP-Y):
  `t.intent(tone).solid_bg()` yields `intent-primary-solid-bg` for
  primary and the registered key for an app tone, and an unknown key
  falls back as D-28 says, warning once. Lowering (WP-J): a literal key,
  `t.intent("primary").solid_bg()`, lowers to `{"token":
  "intent-primary-solid-bg"}`, and a non-literal key is `sheet_not_data`.
  Templates (WP-Y2): the tone-binding sheet form lowers to `{"token":
  "intent-{tone}-solid-bg"}`, draws with the prop's tone, and codegen
  writes it back. Unit.
- **T-16** `Reactive` handle (WP-V1, D-37): a `Reactive<T>` is `Copy`
  and a prop is read twice without a clone; `Reactive::Static(v)` and
  `Reactive::Dynamic(rc)` still construct; a read after the owning
  scope is gone panics with the stale-handle message, as a `Signal`'s
  does. Unit.
- **T-17** Live setters (WP-V2, D-38): for each live row of 9.5, on
  each backend, a test sets the prop from a signal, changes the signal
  after mount and reads the new value back from the platform view (or
  the SSR or wire output); a plain value still compiles; each set-once
  setter is flagged in the catalog and the manifest. A documented no-op
  (D-38) has no value to read back. Unit per backend.
- **T-18** Declarative spellings (WP-V3, D-39, D-40): each combinator
  lowers to its 5.6 form and its value follows its operands; `.get()`,
  `!x`, `a == b` and `.is_none()` on a handle each fail with
  `reactive_read` naming the combinator, and a handle into
  `autofocus` fails with `set_once_reactive` asking for
  `#[prop(static)]` (trybuild); `match` on a `Reactive<E>` switches
  arms when the value changes; `if let Some(x)` on a
  `Reactive<Option<T>>` keeps its arm across inner-value changes and
  rebuilds on `None`; a copy of `x` kept outside the arm panics as stale
  once the option goes `None`
  (`if_let_binding_outlives_arm_is_stale`); a per-axis setter takes a
  handle and an on/off axis takes a bool source; a list prop generated
  with `#[prop(reactive)]` re-renders its `for`. Unit + trybuild.

## 13 Decisions and questions

- **D-1** Primitives first. The model's base is the framework's builtin
  primitives, style system and tokens, 1:1; idea-ui returns only as
  declarative components.
  - By: Nicho (brief).
- **D-2** `#[component(declarative)]` is opt-in and fails to compile
  when the component isn't strict.
  - By: Nicho, relayed by the manager, 2026-12-22.
- **D-3** The export builds on the catalog extraction (catalog-json,
  catalog_wrapper, catalog-scan, the MCP catalog), not a new pipeline.
  - By: Nicho: "catalog for MCP is almost a declarative export of
    components. We just want to go a step further - make the exports
    reasonable."
- **D-4** The declarative verdict per component, with reasons, is a
  standing catalog and MCP feature.
  - By: Nicho, relayed by the manager.
- **D-5** No format-2 migration; existing designs are an unreleased
  prototype.
  - By: Nicho, relayed by the manager.
- **D-6** Pass 1 has no declarative signals, and so no local state at
  any level; the format leaves room for signals and for an
  SDK-extensible expression and action language.
  - By: Nicho: "First pass no declarative signals, the implementation
    will take a bit of work"; and earlier, "declarative signals is
    valid, and eventually we will want to provide 'declarative' actions
    through a syntax language that can be provided by an SDK addition".
- **D-7** Phase 1's acceptance target is a demo project defining a
  small component library in the declarative format, shown in the live
  preview.
  - By: Nicho, relayed by the manager.
- **D-8** Tokens, themes and light/dark modes are project data, 1:1 with
  core (`install_tokens`, palettes, the scheme signal), with no
  idea-theme dependency.
  - By: Nicho's question, relayed by the manager; shape by the author.
- **D-9** SDK capabilities come later, through registration hooks for a
  locally compiled design tool; a short section only.
  - By: Nicho, relayed by the manager.

Nicho's answers to the 0.1.0 questions, relayed by the manager on
2026-12-22. They replace Q-1 to Q-9, which are closed.

- **D-10** Simple, pure `let` bindings computed from props are allowed
  in a declarative body, which loosens "exactly one `ui!` call". They
  lower by substitution, with a `select` expression
  (`{"select": [cond, then, else]}`) for `if` values. A `let` that calls
  a function or a method is refused (9.2, 9.4).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-11** (was Q-1) Sheets allow everything the framework allows: raw
  lengths and colours as well as tokens. Nicho: "tokens are basically a
  style variable". The `strict_theme` error is dropped. The author keeps
  the existing `theme-only` lint rule over model sheets as a warning
  only, so raw values stay visible without being refused (3.5).
  - By: Nicho, 2026-12-22, relayed by the manager; the lint choice by
    the author.
- **D-12** (was Q-2) Screens have no state in pass 1.
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-13** (was Q-4) idea-ui's components migrate to the declarative
  model, keeping their props ("hopefully with little to no changes"),
  unless a component can't be expressed. Those stay Rust and form the
  gap list that drives extending the model (10.2, 10.3). Checkbox,
  Switch, Tabs and Collapsible stay Rust until declarative signals
  (pass 2), because going controlled would break callers' props. The
  demo project is still phase 1's acceptance (D-7); the migration is its
  own work packages (12.2a).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-14** (was Q-5) Tones are theme token groups, as proposed. A theme
  can `extends` another to add or override tokens and tones (the data
  form of idea-theme's `extend`); Rust-computed shades become `derive`
  formulas over a closed function set (`mix`, `alpha`, `lighten`,
  `darken`); a prop typed `{"tone": "intent"}` accepts any key of the
  theme's group; the check proves every tone defines every token the
  components use (4.3).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-15** (was Q-3) The `updates` pairing is in pass 1, as a hint the
  preview harness uses (5.2).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-16** (was Q-6) Catalogued Rust components may be placed in
  designs as opaque nodes, marked native (5.5, 7, 8.2).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-17** (was Q-8) No visual changes are accepted. Animations
  expressible as style transitions and `presence` stay; anything else
  (such as a measured-height animation) keeps that component in Rust. A
  declarative animation structure is a candidate for a later pass (5.9).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-18** (was Q-7) Choice props need an enumerable type: an enum that
  derives `PropControl` (it exists, `crates/runtime/macros/src/lib.rs:103`,
  and about 24 idea-ui enums use it) or a style axis. Data definitions
  list their choices inline. Anything else is refused with a reason
  (5.2).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-19** (was Q-9) Website-builder order as recommended: its
  model-touching WPs wait for this phase 1; WP-7 (0d71ad2b8), WP-25
  (9a77992e6) and WP-6's skeleton (2f23568c4) ran first and have landed
  (not pushed).
  - By: Nicho, 2026-12-22, relayed by the manager.
- **D-20** A tone prop's Rust type stays idea-theme's `ToneRef`, so
  migrated components keep their props; it lowers to `{"tone":
  "intent"}`, and `#[prop(tone_group = "…")]` names another group. The
  overview's `Tone<"intent">` was notation: Rust has no string generic
  parameters.
  - By: the author, following D-13 and D-14.

Decisions and deviations agreed while the work packages ran, recorded
in 0.3.0. "The manager" is the design-primitives manager session
(f8f45101), answering a worker's question under the tech-spec rule for
small changes inside the feature's scope.

- **D-21** `derive` gains a fifth function, `over(top, bottom)`: a
  straight-alpha source-over composite, with the integer arithmetic in
  4.3. idea-theme's soft-fill hover and pressed shades are its hover or
  pressed overlay laid over the soft fill (`composite_over` in Rust),
  which `mix` can't reproduce when both are translucent, so WP-S
  couldn't make T-11 byte-exact with four functions. Written
  `over(alpha(<overlay>, p%), intent.*.soft-bg)`.
  - By: the manager, for WP-S (being added by WP-S).
- **D-22** The `derive` arithmetic lives in `design_model::v3::derive`
  on `Srgb8`, in integer maths with round-half-up, not on
  `runtime_shared::color::Rgba` as 0.2.1 said. The design model is a
  data crate and can't take the run time as a dependency; codegen writes
  derived values as literals and design-live installs the resulting
  `#RRGGBB[AA]` strings, so one definition still serves all three.
  - By: the manager (option A), for WP-R.
- **D-23** Theme rules (4.2, 4.3): an extension's tone-group `tokens`
  list is unioned with its base's; a theme with no modes is refused;
  without `default_mode` a theme starts in `system` when it has a light
  and a dark mode, else in its first mode, and `system` requires both;
  a mode can't add a tone member; theme values are literals, so a
  token reference must be a `derive`. Token sets and themes have edit
  ops, `TokenSetOp`/`apply_token_set` and `ThemeOp`/`apply_theme`,
  because design-mcp edits themes.
  - By: WP-R's worker, reported and accepted by the manager.
- **D-24** Format-3 definition details (WP-B): named slots are filled
  with `"slots": {name: [nodes]}` on the component node, keyed by
  declared slot props only, never `"children"` (5.3); a bool-bound axis
  takes arms within `on`/`off` and must have `on`; struct and flags
  primitive props take the sheet value forms; unit-only enum props are
  choice expressions; enums with payload variants (`Easing`) take
  `{"<snake_variant>": payload}`; edit ops mirror format 2's node ops
  plus whole-value set and remove for prop declarations, sheets and
  restyles, applied all-or-nothing (5.11); the `theme-only` predicates
  are copied into the design model with cross-comments and one shared
  case table run against both copies. Minor additions in the same
  change: `a11y_heading_level` and `a11y_actions` among the common
  props, `image` `on_load` arguments, `on_blur` as an event,
  `Literal::Color`, and a `doc` field on prop declarations.
  - By: the manager (named slots, theme-only copy, ops: option A each);
    the rest by WP-B's worker, reported and accepted.
- **D-25** Choice keys are snake case for a component's choice props
  and axes (`{"choice": "md"}`, arm `"sm"`, default
  `{"choice": "neutral"}`), derived and written back through
  `design_manifest::{snake_case, pascal_case, choice_key}`; a variant
  whose Pascal → snake → Pascal round trip isn't the identity is
  refused. Framework style enums and primitives' enum props keep their
  variant names (`{"choice": "Row"}`, `a11y_role` `{"choice": "Tab"}`).
  Snake keys are what `component_styles!` arms and the runtime's
  `define("…")` already use, so a Rust enum and a sheet axis name a
  value the same way.
  - By: the manager, for WP-J.
- **D-26** A style binding is written `BadgeStyles::root().set(tone)`,
  the axis read from the value's type by `component_styles!`'s
  `<Name><PascalAxis>` rule; `.raw("axis", "key")` and a per-axis
  setter `.tone(v)` lower to the same JSON. 0.2.1's `.tone(v)` doesn't
  compile today: `component_styles!` generates no per-axis setters on
  `SlotStyle`; WP-V3 adds them (9.2, D-39).
  - By: the manager (answer A), for WP-J.
- **D-27** Tone templates can't come from Rust yet. A sheet rule block
  binds only `t`, so `t.intent(tone)` in a compilable
  `component_styles!` needs a literal key (or an `extend` hook, which is
  Rust and refused). WP-J lowers literal tone keys only, WP-H refuses
  `{tone}` templates, and WP-Y2 (#3908) adds a framework sheet form that
  binds the tone inside an arm. Data definitions and the interpreter
  take templates today. Until WP-Y2 lands, Button and Tag's tone ×
  variant migration (WP-U2, WP-U3) is blocked.
  - By: the manager (Q1 A), on WP-J's finding.
- **D-28** WP-Y's shape: `#[tokens(tones)] field: ToneGroup<Shape>`;
  `t.<group>(tone: impl ToneKey)`, where `ToneKey` is implemented for
  `str`, `String`, `&T` and idea-theme's `ToneRef`; names
  `<prefix-><path-to-group>-<key>-<token>`; the fallback for an unknown
  key is the default theme's member, else the group's first member,
  with a debug warning once per unresolved (group, key); tone names are
  interned at run time and not in `NAMES`/`PATHS`; `claim_token_names`
  covers static names only.
  - By: WP-Y's worker, reported and accepted by the manager.
- **D-29** idea-theme's tone groups as data (WP-S, 7a249eb07):
  `intent` (seven members, eight tokens, including `soft-bg-hover` and
  `soft-bg-pressed`) and `palette` (twelve hues, six tokens), named as
  the Rust `#[derive(Tokens)]` set names them. A registered tone
  installs under both groups, and each built-in intent also has
  `palette-<intent>-*` members whose values are formulas naming its
  `intent` tokens.
  - By: the manager, for WP-S.
- **D-30** Sheet axes merge alphabetically by axis name, which is
  `StyleSheet`'s order, not in the order a file declares them; the
  model's docs, the interpreter and generated Rust agree. A Rust
  component's own sheets are its `component_styles!` named
  `<Name>Styles`, joined into its definition by attaching (5.4); the
  catalog serves whole definitions with the vocabulary's token prefix
  applied.
  - By: WP-C's worker (the framework rule, reported) and WP-J's worker
    (attaching), accepted by the manager.
- **D-31** Sheet refusals are a compile-time gate in Rust, like choice
  props: `component_styles!` implements the marker `DeclarativeSheets`
  only when its sheets are data, and `#[component(declarative)]`
  requires it of every styles type it binds. Both markers,
  `DeclarativeSheets` and `DeclarativeChoice`, live in
  `runtime_vocabulary::declarative` and are always on.
  - By: WP-J's worker, approved by the manager.
- **D-32** design-mcp on format 3 (WP-G): the format-3 app file is
  `design_model::v3::app` (`App`, `Route`, `AppFiles`, `AppOp`); a
  definition checked in a project with several themes and no app sees
  only the tone groups and members every theme defines (the
  intersection), so a definition that passes resolves under each;
  `design_new` writes a starter token set (4.2's example) and a
  light/dark theme into an empty project; `design_new`, `design_edit`,
  `design_check` and `design_get` refuse a format-2 file by name (D-5).
  - By: the manager (Q1 B for the app file), for WP-G.
- **D-33** Format-3 static publish (WP-E): `design_live::v3::Pages` is
  the format-3 `PageSource`, and design-host's `export_site_v3` runs it
  through the same loop as `export_site`, so WP-E touched design-host's
  `site.rs` outside its Owns.
  - By: the manager (option A), for WP-E.
- **D-34** design-host's `render` op takes format 3 (#3910,
  fc9ef6e6c), drawing with the interpreter's still mode over SSR. WP-F
  adds the format-3 path to the stock renderer in
  `crates/design/preview` (`v3.rs`), which no WP owned before, and takes
  over the MCP side of #3910.
  - By: the manager.
- **D-35** Glyph tint contract (WP-0b, bfd791c29): an `icon` or
  `activity_indicator` paints the explicit `color` prop, else the
  `color` its own style sets, else the backend's default, and a style
  change that drops the colour brings the default back
  (`runtime_shared::glyph_tint`). Windows' indeterminate indicator is a
  marquee bar whose visual-styles theme ignores a bar colour, so while a
  colour is set the bar's theme is switched off (a flatter classic bar)
  and restored when the colour goes. macOS tints its spinner with a
  `CIFalseColor` content filter on the indicator's layer.
  - By: WP-0b's worker, accepted by the manager. Still owed: one macOS
    visual check of a tinted spinner in a front window. Linux was built and
    tested under GTK 4.18 on 2026-12-23; its spinner retint fix is #3931.

- **D-36** (was Q-10) Declarative components keep honest Rust types.
  There is no Dioxus-style rerun of the component function and no
  Solid-style macro that rewrites plain names into reactive reads.
  Nicho wants "a Signal being a signal", "Reactive being reactive".
  `#[component(declarative)]` does not change the component definition
  system: it expands as `#[component]` does, plus the lowering and its
  refusals. The per-prop rules (reactive-by-default props,
  `#[prop(static)]`, `#[prop(reactive)]`) apply unchanged. `ui!`'s
  control flow picks reactive or static from a value's type, never from
  a name (9.2).
  - By: Nicho, 2026-12-23, relayed by the manager.
- **D-37** `Reactive<T>` becomes a `Copy` `{id, generation}` arena
  handle, like `Signal` (WP-V1, #3942). `Reactive::Static(v)` and
  `Reactive::Dynamic(rc)` stay as constructor functions, so existing
  construction compiles; matching on the variants goes away. A handle
  belongs to the scope that created it, and a stale read panics like a
  stale `Signal`. So the binding `x` of `if let Some(x) = opt` on a
  `Reactive<Option<T>>` is a handle that belongs to the arm's scope:
  made when the arm mounts on `Some`, freed on `Some` → `None`; a copy
  kept outside the arm panics as stale when read (T-18).
  - By: Nicho, 2026-12-23 (the handle); the manager (the arm-scoped
    binding).
- **D-38** The plain-typed primitive setters move to `impl
  IntoValue<T>`, with a live update path on every backend; plain values
  keep compiling. The ones where a live change makes no sense
  (`autofocus`, `horizontal` and the others marked set-once in 9.5)
  stay plain and are marked set-once. Passing a reactive prop to one
  inside `#[component(declarative)]` is the refusal `set_once_reactive`,
  whose message asks for `#[prop(static)]` on that prop. 9.5 classifies
  every setter (WP-V2, #3943).
  - By: Nicho, 2026-12-23 (the rule); the classification by this spec,
    accepted by the manager.
  - A backend that ignores a prop when it creates the node makes that
    prop's update op a documented no-op, matching creation: a change
    does what mounting with the new value would do. The no-op is listed
    in `docs/primitives.md` ("Live and set-once props") and the
    CHANGELOG, never as a `coverage.toml` gap, which means an update
    that is still owed. A prop that creation does draw is not covered:
    it needs a real update (live `icon` `data`, WP-R2).
  - By (the backend no-op rule): the brief for the 0.5.0 update.
- **D-39** "In declarative mode you can't call `.get()` to make some
  form of expression out of it." Props flow as handles (`if checked`,
  `root().active(checked)`, `icon(size = size)`), and the expressions
  the format needs come from typed combinators on `Reactive` that
  return `Reactive` and map 1:1 to format-3 expressions: `not`, `and`,
  `or`, `eq`, `ne`, `is_some` (`is_set`), `is_empty`, `select`, one per
  form and nothing more (9.2's table). `Reactive` implements neither
  `std::ops::Not` nor `PartialEq`, so `.not()`, `.eq()` and `.ne()` are
  the only meaning of those names on a handle and `a == b` can't
  compare handle ids. A `.get()`, an operator or any other method on a
  prop handle in a declarative body is the new refusal `reactive_read`,
  naming the combinator to use; operators on `#[prop(static)]` values
  stay plain Rust. `match` on a `Reactive<E>` and `if let Some(x)` on a
  `Reactive<Option<T>>` are spelled as plain `ui!` (9.2).
  - By: Nicho, 2026-12-23 (no `.get()`, combinators); the list,
    the std-collision rule and the spellings by this spec, accepted by
    the manager.
- **D-40** List props stay under the existing wrap rule, which doesn't
  wrap `Vec`, so a hand-written `items: Vec<T>` is a static prop and a
  `for` over it a static loop. Codegen writes `#[prop(reactive)]` on
  every list prop, so a generated component re-renders its list when
  the caller's list changes, as the interpreter does; `for` over a
  `Reactive<Vec<T>>` is the keyed reactive `for` (WP-V3).
  - By: the manager, 2026-12-23.

- **D-41** A prop value has two types, both in
  `crates/runtime/vocabulary/src/glue.rs` (both re-exported by
  `runtime-core`).
  - `Reactive<T>` is the handle: `Copy` for every `T`, `(world, slot,
    generation)`, owned by the scope that made it (D-37). It holds no
    value itself. Its slot is a `runtime_world::Stored<LiveValue<T>>`;
    `Stored<T>` (`crates/runtime/world/src/lib.rs`) is a fixed value in
    a per-type slab of the world's arena, behind a `Copy` handle, with
    no `PartialEq` bound. Reading the slot subscribes nothing;
    reactivity comes from the signals the stored closure reads. An
    author meets `Reactive<T>` as the type of a `#[component]` data
    prop. Making a `Reactive` with no world entered panics
    (`idealyst[created-outside-build]`). `Stored<T>` is the storage, and
    component code doesn't name it.
  - `LiveValue<T>` is the same choice as owned data: an enum,
    `Static(T)` or `Dynamic(Rc<dyn Fn() -> T>)`, `Clone`, with no world
    or scope of its own. `rx!(expr)` returns one, so `rx!` works in a
    handler or a fetch continuation, outside a build. An author meets it
    there, in data structs (`SelectOption`, `Tab`, `MenuEntry` labels,
    which are often built in a handler or kept in a signal longer than
    one build), and in `prop.live()`, which copies a handle's contents
    out to `match` on. It converts into a `Reactive` with `.into()`,
    owned by the scope current then; there is deliberately no
    `From<Reactive<T>>`, which would hide a handle's lifetime inside
    data. A closure inside a `LiveValue` can still capture scope-owned
    handles, and those still go stale with their scope.
  - `runtime_shared` keeps its own `Reactive<T>` enum on the legacy
    arena (`reactive_value.rs`). It is not the props type.
  - By: WP-V1's implementation (b1ed158c9), reviewed ready; recorded in
    0.5.0.

**Open question.**

- ~~**Q-10**~~ Should `#[component(declarative)]` emit the reactive
  Rust from its lowered form? Closed by D-36 to D-40 (Nicho,
  2026-12-23): no emitted reactive code and no rewriting; handles,
  setters that take `impl IntoValue<T>`, and combinators. WP-V (#3909)
  became WP-V1 to WP-V3. The `ui!` field-hole question that rode with
  it was settled earlier (G-3 in 10.4).
- **Q-11** Callbacks and declarative actions. How a declarative
  component passes or calls an event prop in compiling Rust
  (`on_click = on_remove`, calling an optional event, `move ||
  on_change(checked.not())`), and whether events get a declarative
  structure instead of closures, is not designed. Nicho will discuss
  it; he may want a declarative structure, and long term "a very
  limited amount of functions: e.g. update a signal, start/stop
  animations". This spec proposes no design.
  - Owner: Nicho. Blocks: the probe cases P4, P4b, P5 and P7's
    `on_click` (9.2); compiling any definition with an event prop
    (G-12's remainder), so WP-K's "generated crate compiles" for the
    demo's event-bearing definitions; the event half of WP-V3's scope.

## 14 Alternatives considered

- **Keep idea-ui as the base and add primitives beside it**
  (website-builder 0.3.0's track C). Rejected by D-1: two vocabularies,
  and the design tool would keep assuming a kit.
- **Small local state in pass 1** (bool, choice and number with set and
  toggle). Rejected by D-6; argued in 5.8.
- **Export from the hot-reload `Descriptor`.** It already serialises a
  `ui!` site, but only its static half: every dynamic expression is an
  opaque slot of source text. The declarative lowering needs those
  expressions understood (prop reads, operators, events), so it walks
  the AST itself, using the same parser.
- **Emit the JSON into every build.** Rejected on the hot-reload
  measurement (1.4 s per rebuild for per-site statics); catalog-only.
- **Ship components as remote wasm bundles only.** Arbitrary Rust, but a
  toolchain per edit, 4–20× slower execution, and nothing an agent or
  the studio can edit as data (8.5).
- **A design-only expression language now.** Deferred to pass 2 by D-6;
  the operator and action registries keep the door open.
- **Keep idea-ui as Rust and grow a separate declarative library** (the
  0.1.0 recommendation for Q-4). Rejected by D-13: two libraries with
  one look would drift; migrating with props kept gives Rust users the
  same API and the design tool the same components.
- **Make Checkbox, Switch and Tabs controlled to migrate them in pass 1.**
  Rejected by D-13: it breaks callers' props.
- **Closed tone lists per component** (Q-5's alternative). Rejected by
  D-14: a theme's tone groups keep idea-theme's open tones as data.
- **Rerun the component function on every change** (Dioxus), or **a
  macro that rewrites plain names into reactive reads** (Solid), so
  `!checked` and `icon(size = size)` compile as written. Rejected by
  D-36: a prop's Rust type would no longer say what it is. Also
  rejected with Q-10: authors writing `.get()` and closures that the
  lowering reads back (D-39 forbids `.get()` in a declarative body), and
  static props (they can't follow the caller).

## Changelog

- 0.1.0 (2026-12-22): first draft. Architecture, the 1:1 primitive and
  style model, tokens/themes/modes, the declarative format with pass-2
  extension points, the 14-component spike and the scratch macro
  prototype, catalog classification, interpreter, round trip, demo
  library acceptance, website-builder impact, phases and sizes. Folds in
  Nicho's notes relayed by the manager (D-2 to D-9).
- 0.2.0 (2026-12-22): Nicho's answers folded in as D-10 to D-20; Q-1 to
  Q-9 closed. File renamed from `design-primitives-architecture.md` for
  LumiTask project #3868.
  - Added: pure `let` bindings and the `select` expression (D-10, 9.2,
    5.6); the full Rust-to-JSON mapping (9.4); theme `extends`, tone
    groups and `derive` (4.3, D-14); native placements (D-16); enumerable
    choice types (D-18); breakpoints inside axis arms (#3861) and the
    framework bugs this depends on (11.5); idea-ui migration and the
    declarative gap list (10.2, 10.3); WP-R, WP-Y, WP-S, WP-T, WP-U1 to
    WP-U4; T-9 to T-15.
  - Changed: raw lengths and colours are allowed, with the `theme-only`
    lint as a warning and no `strict_theme` error (D-11); viewport units
    and `display: none` come from #3866 and #3860; Checkbox, Switch, Tabs
    and Collapsible stay Rust until pass 2 (D-13); animations beyond
    transitions and presence keep a component in Rust, and declarative
    animation is a later pass (D-17); section 10 split into the demo
    acceptance, the migration and the gap list; section 12 gives each WP
    its owned files and done-when tests; WP-0a shrinks to `text_area`
    since `pressable` is #3857.
  - Website-builder status: WP-7 and WP-25 done, WP-6's skeleton landed
    (D-19).
- 0.2.1 (2026-12-22): the `pressable` and `text_area` `ui!` tags landed in
  f285e4836 (#3857); 3.2 and F-1 (6.3) updated.
- 0.3.0 (2026-12-22): decisions and deviations agreed while phase 0 and
  most of phase 1 landed, folded in as D-21 to D-35, with Q-10 open.
  Status moves to Implementing; section 12.0 lists what landed.
  - Added: `over` as the fifth `derive` function (D-21); the theme rules
    (D-23); WP-B's format details, edit ops and the named `slots` map
    (D-24, 5.3, 5.11); snake choice keys (D-25); the three style-binding
    spellings (D-26); WP-Y's tone-group shape (D-28) and idea-theme's
    `intent` and `palette` groups (D-29); attaching a component's own
    sheets (D-30); the `DeclarativeSheets` compile gate (D-31); the
    format-3 app file and design-mcp's behaviour (D-32); format-3
    static publish (D-33) and project-host render (D-34); the glyph
    tint contract (D-35); WP-Y2 (#3908) and WP-V (#3909) in section 12;
    the open gaps G-1 to G-12 (10.4); T-6's first measurement (1.67×).
  - Changed: `derive` arithmetic lives in `design_model::v3::derive`
    on `Srgb8`, not on `Rgba` (D-22, WP-R row); axes merge
    alphabetically (3.5, D-30); tone templates come from Rust only
    after WP-Y2, and WP-J and WP-H handle literal tone keys (D-27, T-15
    split in three); every choice example in 3.5, 5.4, 9.2 and 9.4
    (component choices snake, framework enums by variant name, payload
    enums as `{"ease_out": true}`); 9.2's Badge and Chip bind with
    `.set(…)`; 9.2's promise that the subset compiles as ordinary Rust
    is withdrawn and replaced by the problem statement for Q-10; the
    manifest's feature flags (arm breakpoints, viewport units,
    `display: none`) are present; F-3 is fixed; WP-E, WP-F, WP-G, WP-J,
    WP-H, WP-K, WP-S and WP-U2/U3 rows updated for what they own and
    wait on.
- 0.3.1 (2026-12-22): progress and gaps after WP-S and #3902; no
  decisions.
  - 12.0: WP-F done (5290321e2, was shown in progress); WP-S done
    (7a249eb07, T-11's data half; its render half waits on WP-U); G-3,
    G-7 and G-9 fixes listed; D-29 marked landed.
  - 10.4: G-3 partly closed (codegen and lowering; `ui!` field holes
    open for Nicho with Q-10, noted under Q-10); G-7 and G-9 closed;
    G-2's #3859 landed (cc88954d0), `srcset` still opaque. 3.1, 4.2
    and 9.3 reworded to match.
  - 3.2: view `container` is inline (`container = true|false`); `on_text`
    returns nothing but borrows its event; text styled runs are not data
    until #3920; `presence` accepts `style` and ignores it, and takes no
    `bind`. 3.3: which primitives take no `bind`.
- 0.3.2 (2026-12-23): `ui!` accepts one-field f-string holes
  (`{item.field}`, Nicho's decision), which closes G-3; the field-hole
  note under Q-10 is removed.
  - 3.2: `text`'s styled runs have a `ui!` spelling, `text(runs = …)`;
    they stay not data until #3920's data form.
- 0.4.0 (2026-12-23): Nicho settled Q-10 (D-36 to D-40); Q-11 opened
  for callbacks and declarative actions; WP-V replaced by WP-V1 to
  WP-V3.
  - Added: honest prop types, with no rerun and no name rewriting
    (D-36); `Reactive<T>` as a `Copy` scope-owned handle, and the
    arm-scoped `if let` binding (D-37); live and set-once primitive
    setters and 9.5's classification of every `glue.rs` setter (D-38);
    no `.get()` in declarative bodies, the combinators (one per 5.6
    form), how they avoid `std::ops::Not` and `PartialEq`, and the
    `match`/`if let`/`for` spellings on handles (D-39, 9.2); list props
    generated with `#[prop(reactive)]` (D-40); the refusal kinds
    `reactive_read` and `set_once_reactive` (7); the probe cases P1 to
    P14 and their outcomes (9.2); WP-V1 (#3942, in progress), WP-V2
    (#3943) and WP-V3 (#3909) with their tests T-16 to T-18; Q-11; two
    rejected alternatives (14).
  - Changed: 9.2's "does not yet compile" text becomes how the subset
    compiles; Badge binds `if let Some(icon)` and Chip's `let` uses
    `.select`; 9.3 and 9.4 write combinators on handles; G-12 closes
    with WP-V3 except for definitions with events (Q-11); WP-H's and
    WP-K's rows, 12.0, D-26 and 8.4 point at WP-V3. 3.2's `image` row
    gains `loading`, `fetch_priority` and `intrinsic_size`
    (cc88954d0).
- 0.5.0 (2026-12-24): brought up to what WP-V1 and WP-V2 built.
  - Added: D-41 (`Reactive<T>` the handle and `LiveValue<T>` the owned
    data `rx!` returns); D-38's no-op rule for backends; 9.5's list of
    the 15 update ops; WP-R1 (#3990, open), WP-R2 (#4029) and WP-R3
    (#4030).
  - Changed: WP-V1's and WP-V2's rows and 12.0 show them done; WP-V1's
    row names `glue.rs` for the type; the update ops are in
    `runtime-vocabulary`'s `caps/`, not `runtime-shared`; T-17 excludes
    documented no-ops. Q-11 stays open.
