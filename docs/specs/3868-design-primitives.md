# Primitives-first design tool and declarative components

| | |
|---|---|
| Status | Implementing (phase 0 and most of phase 1 landed; section 12.0 lists what) |
| Version | 0.18.3 |
| Author | Design primitives architecture session (Opus), 2026-12-22 |
| LumiTask | Feature project [#3868](https://lumitask.app/lumi/idealyst/p/3868), one task per work package (section 12). Framework bugs it depends on: #3857, #3860, #3861, #3866 (section 11.5) |
| Supersedes | The model parts of [website-builder.md](website-builder.md) 0.3.1 (section 11 says which work packages carry over) |
| Design | Section 5.15, UI-1 to UI-14, approved (D-58); built by WP-ST1 to WP-ST5 and WP-X9 (12.2c). UI-15 is pending design. [Mockups](https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt) |

This is an architecture spec. It leads with the model and the spike
evidence; the work breakdown (section 12) uses the tech-spec layout.
Nicho answered the 0.1.0 questions on 2026-12-22 (D-10 to D-20,
section 13). Decisions and deviations agreed while the work packages
ran are D-21 to D-35. Nicho settled Q-10 on 2026-12-23 (D-36 to
D-40): props stay honest Rust types, `Reactive<T>` becomes a `Copy`
handle, and declarative bodies use typed combinators instead of
`.get()` (9.2). WP-V1 to WP-V3 carry it out, and all three are done (D-41
records the types V1 built). `ui!` accepts G-3's
field holes since 2026-12-23. Gaps found during implementation
are listed in section 10.4.

On 2026-12-24 Nicho set the component contract (D-42 to D-49, LumiTask
#4066): every component has props, events, slots and elements; events are
typed outputs and their declarative handlers are data, which closes
Q-11; declarative files are ordinary `.rs` modules. Sections 5.12 to
5.14, 8.6 and 9.6 describe it, and WP-X1 to WP-X10 (12.2b) build it.
Nicho answered Q-12 to Q-18 the same day (D-50 to D-57, section 13).
The design JSON format is to be retired in favour of declarative `.rs`
modules, as a direction with no work package yet (D-54, Q-19).

On 2026-12-29 Nicho approved the studio design (5.15, D-58) and settled
its questions (D-59 to D-62). Section 12.2c holds its work packages.

On 2026-12-31 Nicho asked for the studio to draw a project's hand-written
components, compiled in, wherever a declarative component places one.
Section 8.7 describes it and 12.2e holds its work packages (D-89 to D-95,
LumiTask #4364).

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
3. A **declarative component** is typed props, events and slots
   (the contract every component has, 5.12), plus sheets and a body
   of primitives and components with bindings, conditions, repeats and
   handlers that are data. In pass 1 it is a pure function of its props
   and slots.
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
| `test_id` | text | generated from the node id, as today (`design-live` tags each node); the one authored value is `{"prop": <an optional text prop>}`, the id a component's caller gives (D-67) |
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
| `fill_region` / `region_outlet` (marker-typed regions, today `fill_slot` / `slot_outlet`, D-43) | not in the model | they are app-wide composition by Rust type, not UI passed to a component |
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
| Event handlers that return a value | an action can't answer | none; events return nothing and outcomes come back as props (D-45) |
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
with modes. A `line_height` token such as `type-body-line` is in points,
like every `line_height`, so this example's 22 is about 1.45 × its 15pt
body size; a multiplier like 1.45 would draw wrapped lines on top of each
other.

```json
{
  "format": 3,
  "kind": "theme",
  "name": "brand",
  "tokens": {
    "spacing-xs": {"px": 4}, "spacing-sm": {"px": 8}, "spacing-md": {"px": 12},
    "spacing-lg": {"px": 16}, "spacing-xl": {"px": 24},
    "radius-sm": {"px": 4}, "radius-md": {"px": 8}, "radius-pill": {"full": true},
    "type-body-size": {"px": 15}, "type-heading-size": {"px": 28}, "type-body-line": {"number": 22}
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

**Preview.** The studio footer has a mode `Select` (System, Light, Dark,
Light + dark, then any other mode by name; UI-6) and a theme picker when
the app has several themes. "Light + dark" doubles the frames, and the
width choices multiply with it (UI-3, UI-5). A mode or theme switch is
`update_tokens` in each frame, so it keeps state and scroll.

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

Where a project has Rust, a component's source is its `.rs` file and
design tools patch it (D-53, 9.6); the JSON below is then the lowered
form of that file. A JSON definition file is a source only in a project
with no Rust, and the format is to be retired (D-54, Q-19).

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
  types). In the contract (5.12) `slot` and `children` are slots,
  `event` is an event and the rest are props; the file keeps them in one
  `"props"` list. Every type is one the framework's props can take, and each
  maps to a Rust type in codegen (`String`, `bool`, `f32`, a generated
  enum, `IconData`, `ImageSource`, `Vec<…>`, `Slot`, `Children`,
  `Event<…>`, `ToneRef`; 5.13 and 5.14 for the event and slot types).
- **Event names and arguments** (D-45). An event is named as the caller
  binds it, with `on_` (`on_change`), so format 3's names don't change.
  `"args": ["x", "y"]` beside the type names its arguments for the
  catalog, docs and design tools; the check wants one name per argument
  when it is given, and warns when an event with several arguments has
  none. A definition whose event name lacks `on_` still loads, with a
  warning. An argument may be a record, like a list's items.
- **Choices must be enumerable** (D-18). A data definition lists its
  keys inline. A Rust prop's choice type must be an enum that derives
  `PropControl` (the existing derive, `crates/runtime/macros/src/lib.rs:103`,
  already on most idea-ui enums), a `component_styles!` axis type, or one
  of the framework's unit-only enums (D-79); the catalog reads the keys
  from it. Any other enum prop is refused with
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
- **Slots that receive data** (D-43, WP-X5). A slot may declare the
  values it hands to its fill:
  `{"name": "row", "type": {"slot": [{"record": {…}}]}, "args": ["contact"], "optional": true}`.
  A plain `"slot"` is the same with no arguments. The body places it with
  `{"slot": "row", "args": [{"item": "contact"}]}`, and the caller fills
  it with `"slots": {"row": {"args": ["contact"], "nodes": [nodes…]}}`,
  whose nodes read the values as they read a loop item
  (`{"item": "contact", "field": "name"}`). The caller picks the names;
  they are positional. A list of nodes is the fill of a slot with no
  arguments, as before, and a fill that ignores its arguments may use it.
- A list of records that each hold their own UI (Accordion's
  `{title, body: Element}`) is still not data. One `body` slot that
  receives the item covers the case where every item is drawn alike.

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
- Any own slot of any component can be restyled, so a definition says
  nothing about it (D-66). In Rust the same thing is the component's
  `styles` prop: `#[prop(static)] styles: BadgeSlotStyles`, applied as
  `.overridden(styles.<slot>.as_ref())` on every binding of an own slot.
  Codegen writes both for each definition with sheets, and the lowering
  reads both as nothing. The caller's half, `styles =
  BadgeSlotStyles::default().root(…)` on a use, doesn't lower to
  `restyle` yet, and codegen refuses a `restyle` (D-68).

### 5.5 Body nodes

| Node | Shape |
|---|---|
| primitive | `{"id", "c": "view", "props": {…}, "children": [...]}` |
| component | `{"id", "c": "app::Badge", "props": {…}, "children": [...], "slots": {"leading": [...]}, "restyle": {…}}` |
| native component | the same shape plus `"native": true`: a catalogued Rust component that isn't declarative, placed as an opaque box with typed props (D-16, 8.2) |
| slot | `{"id", "slot": "leading"}`, with `"args": [expr…]` when the slot receives data (5.3) |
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

**Namespaces** (D-63, built by WP-X11). The first segment of a component
path (a node's `c`, a sheet path, a `call` path) is its namespace. `app`
is this project; every other namespace is a crate the app depends on,
under the name the app's `Cargo.toml` gives it, spelled as Rust spells it
(`idea_ui::Button`; a renamed dependency uses its new name). The studio
and MCP may show it as `idea-ui`. Every lookup resolves the full path: a
bare name means only the project's own component, and a path that could
mean two components is an error that names both.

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
| `{"call": "app::format::money", "args": [expr…]}` | the result of a marked function that returns a value, such as a formatter (D-55, 8.6; WP-X6b) |

`select`'s condition is a bool expression; `then` and `else` have one
type, which is the result's. It is reactive like every expression: it
re-evaluates when a prop it reads changes.

No arithmetic, comparison or built-in formatting in pass 1. They belong
to the expression language that pass 2 opens (5.9). The one call is a
marked value function (D-55): its arguments are expressions, its result
has a type the format has, and it re-runs when an argument changes. A
one-segment path is a function of the definition's own functions file,
as for an action (5.7). A host without the function draws the value
unset, with a note (8.6).

### 5.7 Events and actions

A handler is data, never a closure (D-46): an event on a node takes one
action, or a short list run in order. 5.13 has the Rust spellings.

| Action | Shape | Pass 1 |
|---|---|---|
| emit | `{"emit": "on_change", "args": [expr…]}`: forward to the component's own event, with its payload built here | yes |
| navigate | `{"navigate": "route_id"}` or `"back"` | yes |
| open URL | `{"open_url": expr}` | yes (the `link` primitive covers most cases) |
| call | `{"call": "app::actions::save_profile", "args": [...]}`: a Rust function its author marked callable (`#[declarative_fn]`, D-49). A one-segment path is a function of the definition's own functions file | yes; runs wherever the function is linked, else a no-op with a note (8.6) |
| registered action | `{"action": "toast.show", "args": [...]}`: the same call by a dotted name an SDK chose (`#[declarative_fn(name = "toast.show")]`), listed in `uses` | yes |
| set, toggle, push… | `{"set": "open", "to": expr}` | **pass 2** (needs state; D-56) |

`call` replaces 0.5.0's `{"slot_fn": "save_profile"}`, whose name used
"slot" for something that isn't UI. Released design files have it, so
the parser reads `slot_fn` as `call` and everything writes `call`.

`args` read the event's own payload with `{"arg": 0}` (and
`{"arg": 0, "field": "id"}` when it is a record), plus props and loop
items. An action returns nothing (D-45), and there are no conditions or
nested lists: a handler that needs a decision calls a function.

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
  `{"action": "camera.capture"}` with its argument types, by marking
  a function (`#[declarative_fn]`, 8.6); a definition lists it in `uses`.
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
- every slot placed is declared; `children` placed at most once; a slot
  is placed and filled with as many arguments as it declares;
- every token, sheet and action exists; a called function is one the
  catalog lists as `#[declarative_fn]`, with matching argument types; a
  handler calls a function that returns nothing, and an expression one
  whose return type fits the place (D-55)
  (a one-segment name is not checked, since codegen writes its stub);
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

### 5.12 The four-part component contract (D-42)

Every component, declarative or not, has four parts:

| Part | Direction | What it is | Rust |
|---|---|---|---|
| **Props** | in | data, style overrides included (`styles = …`) | `label: String`, `checked: bool`, `items: Vec<T>` |
| **Events** | out | named, typed outputs the component emits | `change: Event<bool>` |
| **Slots** | in | UI passed in, which may receive data from the component | `leading: Slot`, `row: Slot<Contact>`, `children: Children` |
| **Elements** | | what it renders | the returned `Element` |

Local state, refs, effects and timers are implementation, not contract.
A contract made of data and named outputs can be saved, diffed, sent
over the wire and edited by a design tool.

`#[method]` stays a Rust-only escape hatch outside the contract, "at
least for now" (D-44). A component with one is `handle` in its verdict,
as today.

**Classification.** The catalog names the part of every parameter, for
hand-written components too, from its type as written:

| Type | Part |
|---|---|
| a value, `Option`, `Vec`, map, `Reactive<T>`, `ReadSignal<T>`, `<Name>SlotStyles` | prop |
| `Signal<T>` | prop, marked two-way (refused in pass 1, `needs_signals`) |
| `Event<…>`; `Rc<dyn Fn(…)>` or `Handler<…>` that returns nothing, optional or not | event |
| `Slot`, `Slot<T>`, `OptionalSlot`, `Element`, `Option<Element>`, `Vec<Element>`, `Children`; `Rc<dyn Fn(…) -> Element>`, optional or not | slot |
| a function returning any other value, `WriteSignal`, `Ref`, `Bound` | outside the contract |

A callback that borrows its payload (`Rc<dyn Fn(&KeyEvent)>`) is an
event in the catalog and still `borrowed_event` for the declarative
layer. A newtype around a builder (`ModalContent`) reads as a prop,
because only its name is visible; where the crate was scanned with
previews, its control (`element`) corrects that to slot.

**"Slot" has one meaning: UI passed into a component** (D-43). Two older
uses change or get qualified:
- `fill_slot` / `slot_outlet` (docs/component-patterns.md §8) publish UI
  into a place an ancestor owns. They become `fill_region`,
  `fill_region_at`, `region_outlet`, `region_is_filled` and the marker
  trait `Region`; the old names stay as deprecated aliases until the next
  major (D-50).
- The named styled parts of `component_styles!` (`slot root { … }`,
  `SlotStyle`, `SlotOverride`) keep their names. Docs always call them
  **style slots**.

### 5.13 Events in Rust (D-45, D-46)

**Declaring and emitting.**

```rust
#[component]
pub fn Checkbox(
    checked: bool,
    #[prop(updates = checked)] change: Event<bool>,          // bound as on_change
    #[prop(args(x, y))] dragged: Event<(f32, f32)>,          // bound as on_dragged
    #[prop(required)] submit: Event<CheckForm>,              // a call without on_submit doesn't compile
) -> Element { … change.emit(true); … }
```

- **One payload type.** `Event<()>` has none (`e.emit(())`), and a tuple
  carries several. `#[prop(args(x, y))]` names a tuple's fields, or a
  single payload, for the catalog, the docs, the Robot tools and design
  tools. It changes no type. `Event` always has its type argument, so an
  app's own data type named `Event` is untouched.
- **The caller binds `on_<name>`.** For inline props the macro names the
  props-struct field `on_change`, and the body keeps `change`. A
  parameter that already starts with `on_` keeps its name and is not
  doubled. Use that spelling when the short name is taken (`open: bool`
  with `on_open: Event<()>`) or is a Rust keyword (`on_move`). In an
  explicit `#[props]` struct the field is written as the caller binds it
  (`pub on_change: Event<bool>`).
- **Unset by default.** An event nobody binds is unset: `emit` does
  nothing and `is_set()` is false. `#[prop(required)]` makes an unbound
  event a compile error. Draw a control that exists only for an event
  under `if remove.is_set()`, as the
  idealyst-components skill's rule for optional callbacks says.
- **Nothing comes back** (Nicho). A handler returns nothing, and a
  pending, failed or async outcome is props the parent sets, as below.
- **No implicit bubbling.** An event reaches the component's direct
  caller only. To pass it further up, a component declares its own event
  and forwards to it. (Pointer and key routing between primitives is a
  separate thing and doesn't change.)
- **`Event<T>` is a `Copy` handle**, like `Reactive<T>` (D-37, D-41): an
  optional `Stored<Rc<dyn Fn(T)>>` owned by the scope that bound it, the
  caller's. It can be used in any number of closures. Emitting after the
  caller is gone panics like any stale handle.

**Binding, in any component.** All of these fill an `Event<T>`:

| Caller writes | |
|---|---|
| `on_change = move \|v\| …` | a closure literal, made with `handle` as today |
| `on_dragged = move \|x, y\| …` or `move \|(x, y)\| …` | a tuple's fields one by one, or as one value; the macro picks by the closure's arity |
| `on_change = move \|\| …` | ignores the payload |
| `on_change = cb` | an `Rc<dyn Fn(T)>`, or an `Option` of one |
| `on_change = change` | the component's own event of the same type |
| `on_change = handler!(…)` | a handler written as data (below) |

The other direction works too: an `Event<T>` fills an existing
`Rc<dyn Fn(T)>` or `Option<Rc<dyn Fn(T)>>` prop, and a primitive's
handler (`pressable(on_click = remove)`). An unset event leaves an
optional handler unattached.

**Handlers as data.** Nicho: "For events, if we can make a system
that's declarative - that would be ideal." In a declarative body a
handler is one of these, never a closure:

| Handler | Rust | JSON |
|---|---|---|
| forward to the component's own event | `on_click = remove` | `{"emit": "on_remove"}`, payload passed through |
| forward with a mapped payload | `on_click = change(checked.not())` | `{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}` |
| use the incoming payload | `on_change = rename(id, payload)` | `"args": [{"prop": "id"}, {"arg": 0}]` |
| call a marked function | `on_click = save(form_id)` | `{"call": "app::actions::save", …}` |
| navigate, open a URL | `on_click = navigate("settings")`, `open_url(url)` | `{"navigate": …}`, `{"open_url": …}` |
| a registered action | `on_click = action::toast::show("Saved")` | `{"action": "toast.show", …}` |
| a sequence | `on_click = [save(form_id), close]` | a list |
| set or toggle own state | `on_click = open.toggle()`, `on_change = query.set(payload)` | pass 2 (`{"toggle"}`, `{"set"}`); the spelling is reserved now (D-56) |

- An argument is a value expression the subset allows (9.2), or
  `payload`, `payload.0`, `payload.1` (tuple fields) or `payload.<field>`
  (a record). An argument doesn't mix the two.
- Value arguments are handles made while the component builds and read
  when the event fires, so nothing calls `.get()` and no reactive value
  is created inside a handler (D-39).
- A called function must be marked `#[declarative_fn]`. An unmarked one
  is refused (`function_not_declarative`). A handler calls a function
  that returns nothing; one that returns a value belongs in an expression
  (D-55).
- These spellings are the `handler!` macro's grammar. Plain Rust may
  write `on_click = handler!(change(checked.not()))`;
  `#[component(declarative)]` puts the `handler!` around each event value
  itself. That is the one place it adds something to what the author
  wrote (D-46).
- 0.5.0's one-call closures (`move || on_change(expr)`) still lower to
  the same data, because released components may use them. Docs and
  codegen write the forms above.

**The parent's loop: emit, busy, result.** The component emits
`submit(form)`; the parent runs the work and passes `busy` and `error`
back as props. `mutation` already does this, so no helper is added:

```rust
let save = mutation(|form: SignupForm| async move { api::sign_up(form).await })
    .concurrency(Concurrency::IgnoreWhileBusy);
let (run, busy, failed) = (save.clone(), save.clone(), save);
ui! {
    SignupForm(
        on_submit = move |form| run.trigger(form),
        busy = rx!(busy.loading()),
        error = rx!(failed.error().map(|e| e.to_string())),
    )
}
```

`resource` fits a load that follows its inputs, and `async_reducer` an
action that also folds its result into a store. WP-X2 documents the
loop in docs/component-patterns.md.

### 5.14 Slots in Rust (D-43)

```rust
#[component]
pub fn ContactList(
    contacts: Vec<Contact>,
    header: Slot,                                         // no data
    #[prop(required, args(contact))] row: Slot<Contact>,  // receives one contact
    children: Children,
) -> Element {
    ui! {
        view {
            if header.is_set() { header }
            for contact in contacts, key = contact.id { row.build(contact) }
            children
        }
    }
}

ui! {
    ContactList(contacts = contacts) {
        slot header { Heading(text = "Team") }
        slot row(contact) { text { contact.name } }
        text { "Everything else is children." }
    }
}
```

- **`Slot<T>`** (`T = ()`) is a `Copy` handle over a builder,
  `Rc<dyn Fn(T) -> Element>`, so the component may build it on demand and
  more than once. It is unset by default, with `is_set()` and
  `#[prop(required)]` as events have. Placing an unset slot draws
  nothing. Several values are a tuple, named by `#[prop(args(a, b))]`.
- **`Children`** is an alias of `Vec<Element>`, the default slot.
- **`slot name { … }` and `slot name(arg) { … }`** fill a slot from a
  component's children block. The rest of the block is `children`. They
  are allowed only directly inside a component's block, once per name;
  a condition goes inside the fill. `slot` is only special when a name
  follows it, so `slot(…)` and a value called `slot` still parse as
  today.
- **Existing slot props keep working** and take the same syntax:
  `Element`, `Option<Element>`, `Rc<dyn Fn() -> Element>`, and newtypes
  with `From<closure>` (idea-ui-layout's `Slot` and `OptionalSlot`,
  idea-ui's `ModalContent`). `leading = ui! { … }` and
  `body = move || ui! { … }` keep working too.
- `jsx!` fills slots as props; it gains no new form.
- **Name collision.** The framework exports a trait named `Slot` today,
  the region marker, and a trait and a type can't share a name. Until the
  next major version removes the deprecated trait, the new type is
  imported as `idealyst::slot::Slot` (D-51).

### 5.15 The studio

The studio is the web page `design-mcp serve` prints. An agent edits the
design through the tools; a person watches it here, tries it, and hands
work back. **The studio never edits a design.** The one thing it writes is
an uploaded image. Its settings (props, mode, theme, width) change the
drawing only and are never saved into a file.

Mockups: [Design studio mockups][m], private to Nicho until he shares it.
They were drawn as format 3 screens in a scratch project. Each item below
stands without them; where they differ, this text wins.

[m]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt

**Rules for every item**
- The studio is an idea-ui app on the kit's Workbench shape
  (`idea-ui-layout/RULES.md`), in idea-theme's light mode always, so a
  dark design is never confused with the studio around it.
- All words are fields of `DesignLabels` or `AssetsLabels`. The copy below
  is the defaults. `{x}` is filled in.
- Controls are the kit's `Sm` size with a mouse and grow to 44 px targets
  on touch, as the kit does already.
- Icons are lucide names. An icon-only button has the tooltip given as its
  accessible label too.
- Colour never carries a state alone: each dot has a label for assistive
  technology and each error has a word.
- "Phone", "tablet" and "desktop" in *Responsive* are the studio's own
  width: under 768, 768 to 1023, and 1024 up.
- Items marked **needs S-n** use data the page doesn't get today. The
  table at the end of this section lists it, with what to show without it.
- D-59 to D-62 (section 13) settle the choices that go past layout.

**Kept per project in the browser:** width choice, Follow edits, which
panes are open, and the revisions last seen (UI-2). **Kept while the page
is open:** mode, theme, and each component's props, slots and events.
Nothing kept is needed to work: with storage refused, the defaults apply.

#### UI-1 The studio's frame

- **Serves:** D-34, WP-F; 8.5's live studio row. Mockup: [UI-1][m1].
- **Layout:** no header bar, so frames get the full height.
  1. `SplitView(mode = Nav)`, 240 wide, `surface`: the file side
     (UI-2, UI-12).
  2. The stage, `background`: frames (UI-3) or a state (UI-4), with the
     footer (UI-5, UI-6) under it on `surface`.
  3. `SplitView(mode = Inspector)`, 320 wide, `surface`: the settings
     pane. Each pane meets the stage at a 1 px `border` rule, and the
     footer's rule runs the stage's full width.
- **The settings pane**, top to bottom: a head that doesn't scroll, a
  scrolling body, and the event log (UI-9) fixed at the foot.
  - Head: the definition's name (`body-lg`, semibold) with
    **Copy for your agent** at its end; its `doc` in muted `caption`, if
    it has one; its place in muted mono `overline`; then a full-width
    `SegmentedControl` **Props | Theme** (UI-7, UI-10).
- **Actions:**
  - `panel-left` at the footer's start shows and hides the file side.
    Tooltip "Show files" / "Hide files".
  - `panel-right` at its end does the same for the settings. Tooltip "Show
    settings" / "Hide settings".
  - A button is filled (`surface-alt`) while its pane is open.
- **States:** the settings pane and its button are absent when nothing is
  open, when a theme or token file is open (UI-11), and for a file that
  can't be read. The last tab chosen stays chosen across files.
- **Responsive:**
  - Desktop: all three side by side.
  - Tablet: files beside the stage; settings are closed at first and open
    *over* the stage from the right, with the kit's ✕ (`Close settings`).
    Frames don't resize when it opens.
  - Phone: one at a time. The page opens on the files. Picking one shows
    the drawing; `panel-left` goes back to the files; `panel-right` opens
    the settings full screen (`InspectorPhone::Swap`), ✕ returns. The
    browser's back button goes to the file open before, as today.

#### UI-2 File list

- **Serves:** WP-F, WP-X8a, WP-X9; D-53, D-86. Mockup: [UI-2][m2].
- **Layout:** in the file side:
  1. A full-width `SegmentedControl` **Files | Images**.
  2. The filter `Field`, placeholder "Find a design", with `search`, or ✕
     once it has text. It doesn't take over Ctrl/Cmd-F.
  3. Groups, in this order, each shown only when it has rows: **Apps**,
     **Screens**, **Components**, one group per **dependency crate**
     (below), **Themes**. Rows sort by name. In Themes the token set comes
     first.
  4. Fixed at the foot: **Follow edits** and its `Switch` (UI-14).
- **A row** is a 28 px `ListItem`: the definition's `name` (needs S-1;
  until then the file name without its suffix), one line, cut with an
  ellipsis. Its tooltip is the path. A name used twice in a group is shown
  with its folder: `settings/Row`. The open row is semibold on
  `surface-alt`, with no accent colour and nothing added before its name.
- **Marks** go at the end of a row, one at most, the first that applies:

| Mark | When | Tooltip |
|---|---|---|
| `Tag` "Can't read", danger | not valid JSON or Rust; the row shows the file name | the parser's first line |
| `Tag` "Format {n}", neutral | a design in format 1 or 2 | "The design tools read format 3 only" |
| `Tag` "Error", danger | its last check has an error (needs S-1) | "{n} error(s)" |
| `Tag` "JSON", warning | a JSON definition in a project whose components are Rust (D-53) | "This project's components are Rust. Generate this one, then delete the JSON file." |
| 7 px primary dot | its revision is newer than when it was last open here | "Changed since you opened it" |

- **Dependency crates** (D-86, needs S-9): a group for each crate the
  project's designs can name that has components, in name order. The crates
  are the direct dependencies in its `Cargo.toml`; with no Cargo project
  they are the ones the stock preview links: `idea_ui`, `idea_ui_layout` and
  `idea_ui_nav`.
  - *Heading:* the name a placement uses, so a dependency renamed in
    `Cargo.toml` shows its new name, then its count and a chevron. Its
    tooltip is the package and version. Groups start closed; a click opens
    or closes one, and the browser remembers it. While the filter has text,
    a group with a match is open.
  - *Rows* are the crate's public components, read only. A row's identity
    and hash is the path that places it, `#idea_ui::Divider`; its tooltip
    adds the file and line. A component private to its crate isn't listed,
    since nothing outside can place it.
  - *A component with no declarative definition* has a neutral `Tag`
    "Rust", tooltip "Written in Rust, so its parts can't be opened here".
    "Error" goes on a declarative one whose definition can't be read.
  - *Opened,* it is a component like any other: frames, props (UI-7), slots
    and events (UI-8), modes, themes and the event log. A Rust one draws
    itself where the renderer links it, and otherwise as UI-13's labelled
    box. Its props are the ones whose type the format has; the rest are
    listed by name in one muted line, "Set in Rust: `on_layout`, `source`".
  - *Placing one:* **Copy for your agent** gives its path (UI-14), which is
    what a design's `component` takes.
  - These rows are not the project's designs: they don't end the *Empty
    project* state, whose text then stands above the groups, and Follow
    edits never opens one. Editing a path dependency redraws an open one.
- **Actions:** a row opens the file and puts its path in the URL's hash.
  The filter matches name and path, ignoring case, and hides empty groups.
  Up and Down move between rows; Enter opens. Escape clears the filter.
- **States:**
  - *Loading* (no list yet): `ListStates` loading rows.
  - *Empty project:* no filter field. "No designs yet" / "Ask your agent
    to design a screen or a component. It shows here as soon as the file
    is written." Token and theme files alone don't count as empty.
  - *No match:* "No design matches “{query}”", button **Clear search**.
  - *Server not reached, no list yet:* "Can't reach the preview server" /
    "It runs with your agent's session. This page reconnects by itself.",
    button **Try again**. Once a list has arrived it stays, and only the
    footer says so (UI-5).
  - *Over 500 files* (the server's limit): a muted last line, "Showing the
    first 500 files."
- **Responsive:** phone rows are 44 px with `chevron-right` after the mark.

#### UI-3 Frames

- **Serves:** D-34, T-7; 4.2's preview. Mockup: [UI-3][m3].
- **Layout:** the stage's centred frames, 16 apart, 12 from its edges. All
  frames share one scale, so sizes can be compared: the largest that fits
  every frame's width, never over 100%. Height fills the stage; content
  taller than its frame scrolls inside it.
- **Caption** above each frame, muted `overline`, one line:
  `Phone · 390 · 50%`. The mode joins it only in "Light + dark":
  `Phone · light · 390 · 50%`. A frame drawn under 140 px wide says only
  `Phone`.
- **Widths:** Phone 390, Desktop 1280. Fit is the stage's own width at
  100%, captioned `Fit · 812`.
- **Light + dark:** with **Both**, two rows, light above dark, each half
  the height. With one width, two frames side by side, or stacked when the
  stage is under 600 wide.
- **What a frame draws:**
  - A screen or app edge to edge, on the theme's page colour in that
    frame's mode, so a screen that paints no page of its own still reads
    in dark and high-contrast modes (D-65). An app draws the route picked
    in the footer; following a link in either frame moves both and the
    picker, `back` included.
  - A component in a *seat*: 24 px of padding on the theme's background, at
    the top left, taking the width it is given.
- **Updating:** a save redraws in place. Scroll offset, props and slots
  stay; a prop that was removed or changed type drops its set value.
- **States:** UI-4.
- **Responsive:** on phone the default width is Fit, and Both stacks its
  frames, phone first, each scaled to the screen's width.

#### UI-4 Stage states

- **Serves:** WP-F, WP-X9; 5.11's checks. Mockup: [UI-4][m4].
- Full-stage states are a `StateMessage`: icon, title, body (300 px at
  most), one button at most. The footer stays.

| State | Icon | Title | Body | Button |
|---|---|---|---|---|
| Nothing open | `mouse-pointer-click` | Pick a design | Choose one from the list. It redraws each time your agent saves it. | |
| Empty project | `shapes` | Nothing to draw yet | Ask your agent: “Design a settings screen.” It opens here by itself. | |
| Opening, after 300 ms | `Spinner` | Opening {name} | | |
| Format 1 or 2 | `file-clock` | {name} is a format {n} design | The design tools read format 3 only. Ask your agent to make it again with design_new. | Copy for your agent |
| File removed | `file-x` | {name} was deleted or moved | {path} is gone. Pick another design. | |
| Renderer missing or won't start | `monitor-x` | The preview can't start | the server's message | Try again |

- **Never drawn** (the first load has errors): an `Alert`, danger, 480 wide
  at most, centred. Title "{name} can't be drawn yet". Nothing is behind it.
- **Last good save** (it drew, then a save had errors): the frames stay at
  45% opacity and still work, and the same `Alert` lies over the stage's
  foot, 16 from its edges and 720 wide at most. Title "Showing the last
  good save". The next good save removes it.
- **The error `Alert`'s body,** in both:
  - Errors only (needs S-4), three at most, then "and {n} more". Each is
    its place in mono (`panel › go.on_click`, or `src/ui/panel.rs:41:17`)
    over its message.
  - **Copy for your agent**. **Open {name}** when the error is in another
    file. At the end, muted: "{n} warnings", when there are any, with the
    list as its tooltip.
  - An error in the token set or theme reads the same, and
    **Open {theme}** opens it.
- **Draws nothing:** when every frame's root is zero high or has no
  visible content (needs S-6), one line under the frames: "{name} draws
  nothing with these props." and **Turn samples on**, or no button if
  samples are on.
- **Disconnected:** the last drawing stays and still works. The footer
  carries the message (UI-5). On reconnecting, everything reloads once and
  props are sent again.
- **A URL whose hash names a missing file** shows *File removed*. It never
  opens another file instead, whatever Follow edits says.

#### UI-5 Footer: widths, screens and status

- **Serves:** D-34, WP-F. Mockup: [UI-5][m5].
- **Layout:** `Toolbar`, 42 high.
  - Start: `panel-left`; `SegmentedControl` **Both | Phone | Desktop | Fit
    | Custom**; with Custom, an 84 px number `Field` ending in "px".
  - End: status; route `Select`; mode and theme (UI-6); `panel-right`.
- **Actions:**
  - Custom takes 240 to 3840, starts at the last width used (768 at
    first), and applies on Enter or on leaving the field. A value outside
    is moved to the nearest limit.
  - The route `Select` lists the app's routes as "{label} · {path}".
- **States:**
  - Route picker: only for an app with two or more routes.
  - Disconnected: `Tag`, warning, "Disconnected · retrying". Tooltip: "The
    preview server stopped answering. It runs with your agent's session."
    It appears after 2 s without a connection, so a restart doesn't flash.
  - A theme or token file: the widths and pickers give way to "A theme has
    no frames. Open a design to see it in use."
- **Responsive:** when start and end don't fit on one row, the pickers and
  status wrap to a second row and share its width. Nothing is ever cut off
  or scrolled sideways. On phone the pickers have no captions, only icons
  and values.

#### UI-6 Mode switch and theme picker

- **Serves:** 4.2 (modes, selection), 4.3, D-34. Mockup: [UI-6][m5].
- **Mode** is a 134 px `Select` with `sun-moon`. It replaces the segments,
  which can't hold named modes. Its options, in order:
  1. **System**, **Light**, **Dark**, **Light + dark**. System and Light +
     dark appear only when the theme has both schemes; Light and Dark only
     when it has that scheme's mode. ("Both" already means both widths.)
  2. Under a rule, every other mode by its own name: `high_contrast`.
- **Theme** is a 128 px `Select` with `palette`, listing the offered
  themes by name with the default first, then alphabetically. Tooltip: the
  full name.
- **Actions:** either redraws the frames without reloading them, so props
  and scroll stay. Neither changes the project's default. The footer's
  theme, the Theme tab (UI-10) and the choices of every `tone` prop always
  follow the *picked* theme.
- **States:**
  - Opening a project: its default theme; System if offered, else the
    theme's default mode.
  - One theme: no theme picker. One mode: no mode picker.
  - The picked theme lacks the current mode: System if offered, else that
    theme's default mode.
  - The picked theme is deleted: the project's default.
  - Many themes: the menu scrolls after ten rows and typing jumps to a
    name.
  - A theme with errors stays in the list; picking it keeps the last good
    drawing under UI-4's `Alert`.
- **Responsive:** UI-5.

#### UI-7 Props

- **Serves:** D-15, D-34, T-7; 5.2. Mockup: [UI-7][m7].
- **Layout:** the Props tab's body: the heading **Props** with, at its end,
  the `Switch` **Samples** and **Reset all**; then the props in the
  definition's order; then UI-8's sections.
- **A prop** is its name as declared (`remove_label`), its state at the
  end of that line, its control, and its doc in muted `overline`. The state
  is **Reset** when the person set it, "Sample" when it holds one, and
  otherwise nothing.

| Type | Control |
|---|---|
| `text` | `Field`; it grows to five lines when the value has a line break |
| `bool` | `Switch` on the name's own line; doc below |
| `number` | number `Field` with the prop's `min`, `max` and whole-number step |
| `choice` | full-width segments when there are at most 4 keys and 24 characters in all; else `Select` |
| `tone` | `Select` of the picked theme's tones; segments by the same rule |
| `icon` | `Autocomplete` of lucide names, showing each icon; other text is allowed |
| `image` | `Autocomplete` of the project's images (UI-12); any path or `https://` address is allowed |
| `token` | `Select` of the tokens of that kind |
| `record` | its fields as props, indented 8 under the name |
| `list` | "{name} · {n} items", then an item each: a bordered row "{i} · {first text field}" that opens to its fields, with ✕ (`Remove item {i}`); then **Add item**. One item is open at a time |
| `list` or `record` inside a list item | read only: "{n} items", or its fields in one line |

- **Optional props** show "Unset" as their placeholder, and **Reset**
  returns them to it. An optional `bool` is a `Select`: Unset, On, Off.
- **`updates` pairs:** the prop an event reports shows "Follows
  {event}". Using the component in a frame sets the prop, which redraws
  every frame and shows **Reset**, exactly as if it had been typed.
- **Samples** (D-59), on at first:
  - They fill only what would otherwise draw nothing: a `text` with an
    empty default, a list with an empty default, and required props with no
    default. A set value always wins. Optional props, props an event
    `updates`, and `label` props with a default that isn't empty are
    never sampled; an empty default is sampled whatever the prop is called
    (D-64).
  - Values are made from names, so they need no data: a text is its prop's
    name in words ("Remove label"); a number is 1, within its limits; a
    choice or tone is the first; an icon is `lucide::star`; an image is the
    project's first, or a grey box; a list has three items, whose texts are
    "{Field name} {i}" and whose `id` or `key` is "{i}".
  - Samples aren't kept, and **Copy for your agent** leaves them out.
- **Actions:** each change redraws as it is made, typing included. A
  number that isn't one, or is out of limits, keeps the last good value and
  the `Field` shows the reason: "Between 0 and 100", "Not a number",
  "Whole numbers only". **Reset all** clears set props, slots and events
  and leaves Samples as it is; it is disabled with nothing set.
- **States:**
  - *A component with no props, slots or events:* "No props to set" /
    "This component draws the same wherever it is placed. Its look still
    follows the theme." No Samples, no Reset all.
  - *No props, but slots or events:* only those sections.
  - *A screen:* "A screen takes no props" / "Open a component it places to
    try that component's props." *An app:* the same with "An app". Then
    **Placed here**.
  - *Placed here* lists the project components the open file places, once
    each, by name; a row opens it. It follows the props for a component
    too. Hand-written Rust carries the tag "Rust" (UI-13).
  - *A type this studio doesn't know:* the value as muted mono text, "Can't
    be set here".
  - *Last good save:* controls belong to the definition being drawn, and
    still work.
- **Responsive:** same content; full width on phone.

#### UI-8 Slots and the events a component sends

- **Serves:** D-42, D-43, D-45, D-60; 5.3, 5.13, 5.14; WP-X3 to WP-X5.
  Needs S-5. Events come first; slot placeholders follow WP-X5 (D-60,
  WP-ST5). Mockup: [UI-7][m7].
- **Slots** follows the props under a rule, when the definition has any:
  - Named as declared, `children` last. A slot that takes data shows its
    arguments: `row(contact)`.
  - Segments **Empty | Placeholder**. Optional slots start Empty,
    `children` starts Placeholder. A required slot has the one segment
    Placeholder and the line "Required, so it is always filled."
  - A slot placed inside a repeat adds "Drawn once per {item}."
  - **The placeholder** is a dashed box, 1 px `border-strong`, radius 6,
    at least 40 high and as wide as its place allows, with the slot's name
    centred. With arguments it adds the first text one: `row · Name 1`. It
    uses the studio's fixed greys, so it never looks like design.
  - The studio offers no other fill. To see real content, the agent places
    the component in a screen.
- **Events it sends** follows, when there are any: the event as its caller
  binds it with its argument names or types, `on_change(text)`, its doc,
  and a `Switch`.
  - On means a listener is bound, off means unset, as `is_set(on_x)` reads
    it (5.7). All start on.
  - An optional event adds "Optional. Off draws it with nobody listening."
    A required event has no switch.
- **Actions:** each redraws the frames and counts as set for **Reset all**.
- **States:** neither section shows when empty. Without S-5 both sections
  are left out, not disabled.

#### UI-9 Event log

- **Serves:** D-34, T-7; 8.6 (what doesn't run). Mockup: [UI-7][m7].
- **Layout:** at the settings pane's foot, under both tabs: the heading
  **Events** with **Clear** at its end, then lines newest first in mono
  `overline`. It is as tall as its lines up to six, then scrolls. It keeps
  the newest 100, as today.
- **A line** is `on_change("2")`, with literals as the format's values
  read. Then, muted:
  - `→ active` when the event updated a prop;
  - "not run here" for a call the interpreter can't make (needs S-7):
    `save("a1")`. Tooltip: "This calls your app's Rust. The preview only
    records it.";
  - `×18` at the end when the same line repeats with nothing between.
  - A long line is cut; its tooltip is the whole of it.
- **States:** empty, "Use the component in a frame. Each event it sends
  shows here."; for a screen or app, "Use the screen in a frame. Each
  action it runs shows here." Opening another file empties it; a save
  doesn't. It is absent for a component that sends no events and runs no
  calls.
- **Actions:** **Clear** empties it. Lines from both frames share it.

#### UI-10 Theme tab

- **Serves:** 4.2, 4.3, G-8's token groups. Needs S-3. Mockup:
  [UI-10][m3].
- **Layout:** the settings pane's second tab, the picked theme's values:
  - Head: the theme's name; "Extends {base} · follows the system", or
    "Light only", "Dark only", "Light and dark"; and **Copy** at its end.
  - One group per token group, in the token set's order, headed by its
    name. Rows are 26 px: a sample, the token's runtime name in mono
    (`color-text-muted`), its value at the end.
- **Samples and values:**

| Kind | Sample | Value |
|---|---|---|
| `color` | a 16 px swatch per scheme mode, light then dark; the group's heading ends "light · dark" | the hex in the mode being drawn; light's in "Light + dark" |
| `length` in a group named for spacing | a bar that long, 40 at most | `12` |
| `length` in a group named for radius | a 26×18 box with that corner | `8`, or `full` |
| `length` or `number` in `type` | "Aa" at that size, 28 at most; none for a number | `15`, `1.45` |
| any other | none | as written |

  - A colour with alpha sits on a checkerboard.
  - A derived value adds its formula on a second line, muted:
    `mix(color-text, color-surface, 85%)`.
  - A value that changed while the page was open has the primary dot and
    "was #3355FF" on the second line. Opening the page again clears it.
- **Tone groups** (4.3) come last: "Intent · {n} tones", then a row a tone
  with its first three swatches, its name and "{n} tokens". It opens to its
  tokens.
- **Actions:** a row copies a reference for the agent (UI-14): `brand ›
  color-primary = #0E7490 (light)`. A toast says "Copied color-primary".
  Nothing here can be edited.
- **States:**
  - *Theme with errors:* the last good values under an `Alert`, "Showing
    the last good save", with UI-4's body.
  - *No token set:* "No theme yet" / "Ask your agent to add tokens and a
    theme. Designs draw with the starter theme until then."
  - *Over 60 tokens:* a `Field` "Find a token" above the groups.
- **Responsive:** same content on phone.

#### UI-11 Theme and token files

- **Serves:** 4.2, 4.3. Needs S-2 and S-3. Mockup: [UI-11][m11].
- **Layout:** opening a row under Themes draws a page across the stage, on
  `surface`, 24 from its edges and scrolling:
  1. The name, with a `Tag` "Default" for the project's default theme, and
     **Copy for your agent** at the end; "Light and dark, follows the
     system · {n} tokens, {n} tones"; the path.
  2. Colour groups as a grid of 214 px cards: a 56 px swatch split by
     mode, the name, the hexes, and a formula if it has one. More than two
     modes: one part and one hex each.
  3. The other groups as columns of UI-10's rows, 360 wide at least.
  4. Tone groups, two columns.
- **The token set's page** has the same shape with the default theme's
  values and the line "The names every theme gives a value to." A token
  whose value is missing from a theme says "Not set in {theme}", in danger.
- **Actions:** clicking a value copies it as UI-10 does.
- **States:** never drawn and last good save as UI-4. A theme has no
  settings pane and no frames; the footer says so (UI-5). Opening one
  doesn't change the picked theme.
- **Responsive:** two cards a row on phone, and one column of rows.

#### UI-12 Images

- **Serves:** website-builder.md's UI-4 for format 3, whose empty,
  uploading, failed and many-images states these are. Mockup:
  [UI-12][m12].
- **Layout:** the file side's **Images** tab: "assets/" with **Add image**
  (`plus`, soft) at its end; the drop zone, 64 high and dashed, "Drop
  images here"; then the images, newest first.
- **An image** is a 48 px thumbnail on a checkerboard, its name in mono,
  "1600×900 · 245 KB" (no size in pixels when it has none), and "Used by
  Home", "Used by {n} designs" or "Not used yet", from the `references`
  the server sends already. Below: **Copy for your agent**, and an icon
  button `link`, tooltip "Copy path". Either becomes `check` and "Copied"
  for 2 s.
- **Actions:**
  - **Add image** opens the file picker, several at once. Dropping files
    anywhere on the studio adds them too and opens this tab.
  - "Used by Home" opens Home. With several, a menu lists them.
  - Uploads go one at a time to `POST /assets`; the new image comes first
    and isn't placed anywhere.
- **States:**
  - *Empty:* "No images yet" / "Drop one above or add it, then copy it for
    your agent to place."
  - *Dragging over:* the zone grows to 220, solid primary-soft, "Release to
    add {n} images" ("Release to add 1 image").
  - *Uploading:* "Adding hero.jpg · 2 of 3" and a `Progress` bar. The rest
    keeps working.
  - *Refused:* an `Alert`, danger, per file, "{file} wasn't added", with a
    ✕ and the reason. The other files still upload.

| Server says | Reason shown |
|---|---|
| 415 | It isn't an image. Use png, jpg, webp, gif, svg, avif or ico. |
| 413 | It's over 20 MB. |
| 400 | Its name can't be used. Rename it and try again. |
| 403 | This page is out of date. Reload it and try again. |
| no answer | The preview server didn't answer. Try again when it's back. |

  - *Many (over 20):* the filter `Field` "Find an image".
  - *Thumbnail won't load:* the `image-off` icon in its place.
- **Responsive:** on phone, dropping isn't offered: no zone, and **Add
  image** is full width.

#### UI-13 When the source is Rust

- **Serves:** D-47, D-53; 9.6; WP-X8a, WP-X8b, WP-X9. Mockup: [UI-13][m13].
- Everything above holds. These are the only differences:
  - **Rows are components, not files.** Each `#[component(declarative)]`
    in the project is a row under Components, or Screens when the app file
    routes to it. A file with three gives three rows. Private ones are
    listed. Ordinary components aren't. (A dependency's components are
    listed differently, in UI-2's crate groups.)
  - **A row's identity** is path and name: the hash is
    `#src/ui/badge.rs::Badge`, its tooltip `src/ui/badge.rs:12`. Renaming a
    component removes one row and adds another.
  - **Two of one name** show their module: `settings::Row`.
  - **Places are `path:line`** in the pane's head, and `path:line:col` in
    errors, whose message is the lowering's refusal (9.2) word for word.
  - **A file that doesn't parse** keeps its rows, each with "Error", and
    their last good drawing. If it never parsed, it is one row with the
    file name and "Can't read".
  - **No compiler runs.** A save shows as fast as a JSON one, and an error
    that only `cargo` would find isn't shown here.
  - **Hand-written Rust** a design places draws as itself when the frame's
    renderer has it in its native node catalog (8.7), and otherwise as the
    native node box: UI-8's dashed box, at its own size props if it has
    any, else 70 high, with its path, `app::SalesChart`, over "This node is
    native and not in the native node catalog." (D-91, WP-X12). It carries
    "Rust" under **Placed here**, and its row there does nothing. What the
    studio offers beside the box is UI-15's.
  - **Token sets and themes** are still JSON until WP-X8c (9.7), so UI-10
    and UI-11 are unchanged. A `#[derive(Tokens)]` struct isn't listed.
  - **A JSON definition left behind** is listed, drawn, and tagged "JSON".
    If a Rust component has its name, the Rust one is drawn wherever the
    name is placed.
- **An empty Rust project** says what UI-2's empty state says.

#### UI-14 Working with the agent

- **Serves:** section 1's agent-driven design; WP-X9. Mockup: [UI-14][m1].
- **Copy for your agent** puts text on the clipboard that the design tools
  take as it is. It is the same button everywhere: outlined, `copy`, then
  `check` and "Copied" for 2 s.

| From | Text |
|---|---|
| The settings head | `design/badge.component.json › Badge`, or `src/ui/badge.rs › Badge` |
| …for a dependency's component | the path that places it: `idea_ui::Divider` |
| …with props set | the same, then ` with {"label":{"text":"Overdue"},"tone":{"tone":"danger"}}`: the set props only, as `design_preview`'s `state` takes them |
| …in a theme or mode other than the default | then ` in night_shift, dark` |
| An error | the reference, then each error on its own line as `place: message` |
| Format 1 or 2 | the path, then `is format 2; make it again with design_new` |
| A token | `design/themes/brand.theme.json › color-primary = #0E7490 (light)` |
| An image | `/assets/hero.jpg (1600×900)` |

  - *Clipboard refused:* a toast, "Couldn't copy. Select it here:", with
    the text in a read-only `Field`.
- **Follow edits**, on at first. Tooltip: "Opens each design as your agent
  writes it."
  - Writing a screen, component or app opens it. In an open app, writing a
    screen it routes to moves to that route instead.
  - Writing a component the open design places redraws it and stays.
  - Writing a token set or theme redraws and stays, always.
  - Several files at once: an app first, then a screen, then a component;
    the first by name.
  - The stage doesn't move while a control in the settings pane has focus
    or a frame is being used (input in the last 5 s). The row's dot shows
    the change instead.
  - When it does move, a toast says "Opened {name}" with **Go back**, which
    returns and turns Follow edits off.
  - Off: nothing moves; dots mark what changed.
- **Two people or tabs** are independent. Nothing here is shared.

#### UI-15 The project's own components

- **Serves:** UC-1, UC-3 to UC-6, UC-8; 8.7; D-89 to D-91. Built by
  WP-X14.
- **Pending design.** WP-X14 doesn't start until this item is filled. The
  design has to cover:
  - *No build yet:* a design that needs the project renderer shows its
    native node boxes, and the studio offers **Build** once, away from the
    boxes, saying that the first build takes minutes and disk space.
  - *Building,* the first time and later: the drawing on screen stays and
    works. A later build is quieter than the first.
  - *Behind:* hand-written Rust changed and the new build isn't ready.
  - *Failed:* up to three compiler errors with their places, **Copy for
    your agent** (UI-14) and **Try again**, over a drawing that still works.
  - *Can't be built here:* the reason and what would fix it.
  - *A component that stopped with an error,* boxed, with **Try again**.
  - *An older copy inside:* "SalesChart still shows the old Badge", with
    **Rebuild** (BR-12).
  - *The native node catalog,* readable before anything is placed: which
    hand-written components draw as themselves and which as a box, the
    project's own included. UI-2 lists a dependency's Rust components, and
    UI-13 leaves the project's own out of the list.

#### What the studio needs from the server and renderer

| ID | Data | Used by | Without it |
|---|---|---|---|
| S-1 | on each list entry: `name`, `format`, `errors` (count), `revision` | UI-2 marks and names, "Format n" | file names; no Error tag; the dot from `written` only |
| S-2 | token and theme files in the list, each with its own problems | UI-2, UI-11 | Themes group from the open file's upload |
| S-3 | every offered theme's resolved values per mode, with `derive` formula and which theme set it | UI-10, UI-11, `tone` choices | values resolved in the page from the uploaded tokens and themes |
| S-4 | problems as records: `severity`, `rule`, `file`, `node` or `line`/`col`, `message` | UI-4, UI-14 | today's text, keeping lines that aren't `warning` |
| S-5 | renderer: `control` takes `{"slots": {name: "empty" \| "placeholder"}}` and `{"events": {name: bool}}` | UI-8 | both sections left out |
| S-6 | renderer: after drawing, whether the root has visible content | UI-4 "draws nothing" | the line isn't shown |
| S-7 | interpreter notes sent to the page as events are | UI-9 "not run here" | only events are logged |
| S-8 | the root component's seat (24 px) in the renderer, off for `design_preview` | UI-3 | components sit at the edge |
| S-9 | the dependency crates: the name a placement uses, package, version, and each public component's path, name, whether it is declarative, `file:line` and `errors`; and an upload for `idea_ui::Divider` as for a file | UI-2's crate groups | no crate groups |
| S-10 | the native node catalog of each renderer the studio can use, by the path a placement uses, and which renderer a design draws with | UI-15; UI-2's and **Placed here**'s "Rust" tags | the box alone says it, after the fact |
| S-11 | the project renderer's state (API-5) and a way to ask for a build | UI-15 | no **Build**; boxes only |

WP-ST1 builds these (D-61; the slot half of S-5 is WP-ST5), except S-9,
which is WP-X8a's, S-10, which is WP-X12's, and S-11, which is WP-X13's. Every
"without it" column is a complete studio, which is what a UI item shows
when the data is absent.

[m1]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-1
[m2]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-2
[m3]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-3
[m4]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-4
[m5]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-5
[m7]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-7
[m11]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-11
[m12]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-12
[m13]: https://claude.ai/artifact/RXdJ47HGou1fhTAhJtZvxt#ui-13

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
  a function, or a method that isn't a combinator, other than a marked
  value function, 9.2; a `.get()` or an operator on a handle is
  `reactive_read` there too), `choice_not_enumerable` (D-18),
  `animation` (an animation beyond transitions and presence, D-17),
  and, from WP-V3, `reactive_read` (a `.get()`, an operator or any
  method other than a combinator on a prop handle, D-39) and
  `set_once_reactive` (a prop handle passed to a set-once primitive
  setter, D-38), and, from WP-X4, `function_not_declarative` (a handler
  or expression that calls a function without `#[declarative_fn]`, D-46,
  D-49, D-55).
- **The contract** (5.12): beside the verdict, the catalog names every
  parameter's part, with an event's payload types and argument names.
  MCP `describe` groups a component's parameters as props, events,
  slots and "outside the contract", for every component (WP-X7).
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
  capabilities (11.4). A host whose native node catalog lacks the
  component draws the native node box (8.7).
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
  uses the injected navigator as today, and `call` and registered
  actions run the function from the runtime registry (8.6), or note its
  path in a host that doesn't link it.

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
| Live studio, for a design that places the project's hand-written components | the project renderer: the same renderer compiled with the project linked (8.7, WP-X13) | the same upload and revisions; a wrapper edit compiles nothing |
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

### 8.6 The runtime registry, and hot reload (D-49)

A declarative file may use Rust: a hand-written component of the same
crate, a library's component, a function for a handler. In a running app
that code is already compiled in, and the interpreter reaches it by path.

**Components** need nothing new to register. In a build with the
`design-live` feature every `#[component]` already registers its
`PreviewFn` under `(module_path, name)`
(`crates/runtime/vocabulary/src/previews.rs`), libraries included: an
`inventory` entry natively, an exported function named in the app's table
on wasm. That is the registry; there is no second one. WP-X6a and WP-X6b
close what it lacks (the first two points are WP-X6a's, D-92):
- a native component's event passes its payload to the definition's
  actions (today a preview handler takes no arguments and the
  interpreter notes it, `crates/design/live/src/v3/native.rs`);
- a bound `Reactive<T>` prop follows its value through `Fill::Bound`
  instead of rebuilding the component on each change, which loses its
  state;
- a slot that receives data gets it;
- a path that matches two components of one crate is an error naming
  both. A re-exported path (`idea_ui::Button`) resolves by crate and name,
  as today.

**Functions** need an opt-in marker, so an app doesn't expose every fn:

```rust
/// Save the profile form.
#[declarative_fn]
pub fn save_profile(id: String, name: String) { … }

#[declarative_fn(name = "toast.show")]      // an SDK's dotted action name
pub fn show(message: String) { … }
```

- The function is emitted unchanged. It is not generic, and its
  arguments are types the format has. It returns nothing (an **action**,
  called by a handler) or one value of a type the format has (a **value
  function**, called by an expression, D-55). Anything else is a compile
  error on the marker. WP-X4 builds the action shape and WP-X6b adds the
  value shape.
- A value function has no side effects: it runs again whenever an
  argument changes. The marker can't check that; its doc says so.
- The marker adds a module of the function's name, as `#[robot_fn]` and
  `#[host_fn]` do, with the constant a declarative body checks. So one
  function carries only one of the three markers.
- It registers a `DeclarativeFn { module_path, name, action, call }`
  beside the previews (same feature, same wasm table, a new
  `functions` list) and a catalog `DeclarativeFnEntry` with its doc,
  argument names and types. The catalog entry is what lets the check and
  the tools know a function without running it.
- A plain Rust crate (chrono, a formatter) is not callable from a
  declarative file. Wrap what is needed in a marked function.

**What a host without the code does.** A missing action does nothing and
a missing value function's result is unset, each with a note. Outside a
build a tool knows a Rust
component from the catalog and draws the native node box, or uses a
renderer built with the project (8.5, 8.7). A library whose own
components are declarative is drawn in full: its source is found through
cargo metadata and read like the project's (9.6).

**Hot reload.** With the registry, a save that changes only declarative
items is a **definition patch**: `idealyst dev` lowers the file and sends
the definitions, and the app draws each changed component with the
interpreter in place of its compiled body, with the same props. No
compiler runs. A save that uses a component or function the running
binary doesn't have falls back to today's tiers (docs/hot-reload.md), and
so does one that changes a component's parameters. After that rebuild the
new name is in the registry. WP-X10 builds this tier; production builds
have neither the registry nor the interpreter.

### 8.7 The project's own components in the studio

**The question** (Nicho, 2026-12-31): "is it possible to compile a preview
that gives access to 'system' non-declarative components? E.g if I wrap a
non declarative component with a declarative implementation, can we render
it properly as it stands (understanding we couldn't run it without a
recompiled preview version)".

**The answer.** Yes: compile the studio's renderer with the project linked.
The wrapper stays data, so editing it compiles nothing. Only hand-written
Rust compiles, when it changes.

**Words.** A **native node** is a placement with `"native": true`: a
component written in ordinary Rust, not a declarative one. It has nothing
to do with iOS or macOS. A **wrapper** is a declarative component that
places one. The **stock renderer** is the web app the studio's frames show
today, shipped with design-mcp and built once for everybody. The **project
renderer** is that same app compiled with one project's crate linked. The
studio's own page (file list, settings) is not rebuilt: it draws none of
these components.

**The native node catalog** is the set of components a renderer can build
from data: every `PreviewFn` compiled into it, which is what
`runtime_core::previews::preview_fns()` lists (8.6). It belongs to one
binary, so each surface has its own:

| Surface | Its catalog | Handlers |
|---|---|---|
| Studio, stock renderer | idea-ui, idea-ui-layout, idea-ui-nav (`preview/src/web.rs`) | run |
| Studio, project renderer | those, the project's crate, and every crate the project's Rust uses | run |
| `design_preview` | the stock renderer's | run, though nothing presses them |
| `design_preview --project-host` | as the project renderer's, compiled natively | none: a still picture |
| An app that links design-live | what the app links | run |

Not in any catalog: a generic component (no single type to build, so
`#[component]` registers nothing), and a crate that no Rust in the project
names, since rustc doesn't link it.

**What happens today** (read from the code, 2026-12-31):
- `native::build` (`live/src/v3/native.rs`) looks the path up in the
  catalog. If it is missing it draws the text `⟨app::SalesChart⟩` and adds
  a note with the reason. The studio never shows that note: `web.rs` sends
  it an empty `notes` list. Only `--project-host` prints it.
- The studio always uses the stock renderer (`DesignService::stock`), so
  every hand-written project component is that text.
- `--project-host` rebuilds when any `.rs` file under the project's `src/`
  has a newer modification time (`host.rs`, `newest_source`). A wrapper
  edit therefore rebuilds it for nothing, and an edit in another crate of
  the workspace, or in `Cargo.toml`, doesn't rebuild it at all. It also
  copies the project's `Cargo.lock` only once, so it keeps old versions
  after the project updates.
- Two things are lost between a native node and its wrapper: an event's
  payload, and the component's state when a bound value changes. WP-X6a
  fixes both (8.6).

**Business rules.** (Numbered from BR-8: 11.1's BR-7 and DB-6 are
website-builder's.)

- **BR-8** On every surface above, a native node that the renderer's
  catalog has MUST draw as itself. On a live surface its own handlers,
  signals, timers and animations MUST run. What crosses to the wrapper (an
  event's payload, a bound value that changes) works from WP-X6a.
- **BR-9** A native node that the catalog lacks MUST draw the **native node
  box**: a dashed box holding its path and, under it, "This node is native
  and not in the native node catalog." It MUST NOT draw nothing, and MUST
  NOT stop the rest of the design from drawing. There is one box, in
  design-live, for every surface. An app that links design-live MUST be able
  to replace the sentence.
- **BR-10** Every surface MUST be able to list its catalog. The list MUST
  come from what the binary links, never from what the source says it could.
- **BR-11** A change to declarative items alone MUST NOT start a compiler on
  any preview surface, `--project-host` included.
- **BR-12** The studio MUST NOT pass an old drawing off as current. When
  hand-written Rust has changed since the project renderer was built, it says
  so until the new one is up. When a hand-written component compiled in an
  older copy of a declarative one, it says which.
- **BR-13** The first build for a project MUST wait for a click (D-90).
  Later builds start by themselves, and only while an open studio page shows
  a design that needs the project renderer. One build runs at a time, at low
  priority. "First" means no finished build is on disk, so deleting `target`
  asks again.
- **BR-14** A project that doesn't compile, can't compile for the web, or
  has a component that panics MUST leave the studio working. The last good
  project renderer stays, else the stock one with boxes.
- **BR-15** The project renderer's page MUST have the stock renderer's
  content policy: nothing is fetched from outside the page's own origin
  except images over https.

**Use cases.**

- **UC-1 See a hand-written component inside a wrapper.** `app::SalesPanel`
  is declarative and places `app::SalesChart`, which is Rust. A person opens
  SalesPanel. The panel draws, with a box where the chart goes, and the
  studio offers **Build**. They press it. The drawing stays usable while
  cargo runs. The frames then reload with the chart in place, with the same
  props, route, theme and mode, and hovering or pressing the chart works.
  - *Clicked twice, or in two tabs:* one build; both tabs follow it.
  - *`idealyst` isn't on PATH, or the web target isn't installed:* UI-15's
    "can't be built here", with the command that fixes it.
- **UC-2 Edit the wrapper.** An agent changes SalesPanel's padding, its
  sheet, its text, the props it gives the chart, or adds a second chart. The
  studio redraws within about half a second, as it does today, and no
  compiler runs. The chart keeps its state unless its own props changed (and
  then too, from WP-X6a).
- **UC-3 Edit the hand-written component.** An agent changes SalesChart's
  body. The old drawing stays, marked behind, while the build runs. Then
  the frames reload: props, route, theme and mode are kept, and state inside
  components starts over. A save during the build starts one more when it
  ends.
- **UC-4 The Rust doesn't compile.** The studio shows the errors with their
  places. The last good renderer keeps drawing, and wrapper edits still show.
  The next save that changes hand-written Rust tries again.
- **UC-5 A node that isn't in the catalog.** A design places a generic
  component, or one from a crate no Rust in the project uses. It draws as the
  box, before and after a build. No build starts over and over for it.
- **UC-6 Know in advance.** A person, or an agent through `vocabulary`, sees
  which hand-written components draw as themselves and which as a box, before
  placing one.
- **UC-7 Preview with the project host.** An agent edits a wrapper and calls
  `design_preview --project-host`. The running host draws it at once. After
  an edit to hand-written Rust, in any crate of the workspace, it rebuilds
  first and says so.
- **UC-8 A hand-written component panics,** for example because it reads a
  context that only the running app provides. Its frame reloads once with
  that component boxed and the panic's message in the box. The rest draws.
  **Try again** unboxes it.

**What compiles, and when.**

| The save changes | Studio | `--project-host` |
|---|---|---|
| a `design/*.json` file | redraw | redraw |
| a wrapper: its body, props, sheets, `#[theme]` values | redraw | redraw |
| a new declarative `.rs` file, and its `mod` line | redraw | redraw |
| comments, formatting, docs | nothing | nothing |
| a hand-written component, function or type | build, then reload | build |
| the same, in a workspace or path crate the project uses | build, then reload | build |
| `Cargo.toml` or `Cargo.lock` | build, then reload | build |
| a choice enum, record or sheet that hand-written Rust also names | build, then reload | build |
| a declarative component that hand-written Rust places | redraw; the copy inside that Rust is old until the next build, and the studio says so | the same |
| a file Rust includes by macro (`include_str!`), or a build script's input | nothing: **Rebuild** | nothing |

**The rule behind the table** (D-93). A project's *compiled text* is what a
build would see, without what the interpreter draws from data. Two saves with
the same compiled text need no build between them. For the project's crate
and each workspace or path crate it uses, it is the tokens of every `.rs`
file reached by `mod` lines, minus:
1. `#[component(declarative)]` and `#[theme]` fns, whole;
2. a `component_styles!`, a `stylesheet!`, or a type deriving `PropControl`,
   `IdealystSchema` or `Tokens`, when no remaining item in any of these
   crates mentions its name or a name its expansion declares;
3. comments and doc attributes;
4. a `mod x;` line with no attributes (the module's own text counts
   instead), and the `use` lines of a file with no remaining items.

An item only a test build has (`#[cfg(test)]`) is left out as well. In rule
2, the bare name in `component_styles! { pub Badge<…> … }` is the sheet's own
and mentions nothing, and a name brought in by `use … as` counts under both.

A mention is an identifier match, inside macros too. It never resolves
names, so a mistake costs a build that wasn't needed and never a drawing
that is quietly old. A file that doesn't parse keeps its last text: nothing
builds until it parses. The digest is that text's hash together with those
of the crates' `Cargo.toml` files and the `Cargo.lock`.

This also explains the known gap in the table. A hand-written component that
places a declarative one calls its compiled copy. Rebuilding on each edit of
that declarative component would break BR-11 for exactly the shared
components people edit most, so the studio names the old copy instead (it
knows which declarative items changed since the build, and which of them the
compiled text mentions). WP-X10 closes the gap.

**The project renderer.** design-mcp writes a crate and builds it with the
project's own CLI:
- *Crate:* `<target>/idealyst/<package>/design/studio/`, package
  `<package>-design-studio`, its own workspace. It depends on the project,
  design-preview and `idealyst`, resolved as the preview host's are
  (`Project::dep`). Its `lib.rs` names the project's crate so it links, runs
  the project's theme install and then gives design-preview's app. The
  design's theme installs over that one, as in the host. Its `main.rs` is
  `idealyst::entry!`. When the project's own `main.rs` uses `entry!`, its
  `register_scene_extensions` is passed on, so its custom primitives draw.
- *Build:* `idealyst build --web`, a debug build without splitting or debug
  info, at `nice -n 19`. That command writes the table that puts each
  component into the wasm catalog, so nothing new registers components.
- *Serving:* a finished build is staged under an id made from its digest,
  then switched to in one rename. The last two are kept.
- *Which designs use it:* one that reaches a native node the stock catalog
  lacks. All others keep the stock renderer, which is smaller and already
  built.
- *Protocol:* the renderer comes from the project's framework version and the
  studio from design-mcp's, so the two can differ. The renderer says which
  protocol it speaks. On a mismatch the studio says which side to update and
  keeps the stock renderer.

**What it costs.** Measured in WP-X13 (2026-12-31) on a two-component app
that uses idea-ui, against a checkout of the framework:
- *A first build:* 89 to 96 s (444 CPU-seconds) and 1.5 GB of web target
  directory. It compiles the framework for the web with the preview builders
  on. No other build of the project shares those features, so it can't reuse
  one.
- *A build after a one-line change:* 5.2 to 7.4 s with the machine
  loaded, and 2.7 s from the save to the renderer being ready with it idle.
  One that doesn't compile says so after 1.2 s. CrewForge's
  own web rebuild takes 23 s (`docs/hot-reload.md`), so expect that order of
  time in a large project.
- *The module:* 17.8 MB (3.7 MB gzipped), with 143 previews. Each frame loads
  all of it. CrewForge's unsplit debug module is 79 MB, and **Both** with
  **Light + dark** shows four frames.
- *Deciding whether to build:* 10 to 45 ms a save in a project of 823
  source files.

**API.**

- **API-1** `runtime_macros_parse::compiled_text(files, manifests) ->
  CompiledText` (new, pure: text in, text out).
  `CompiledText { digest, data: BTreeMap<String, String>, mentions:
  BTreeSet<String> }`: the digest above, each left-out item's name with its
  own hash, and the identifiers the compiled text mentions. Serves BR-11,
  BR-12; UC-2, UC-3, UC-7.
  - `placed_by: BTreeMap<String, BTreeSet<String>>`: each declarative
    component that hand-written components place, with those components. One
    counts when its body, or a function it calls in the same file, has the
    name before `(` or `{`, or after `<`. `mentions` alone can't say which
    component holds the old copy (BR-12).
  - The files come from `catalog_scan::plan::Graph`, which gains `local`
    (each local crate of the build: its directory, package and root file) and
    `workspace` (the workspace's `Cargo.toml` and `Cargo.lock`).
- **API-2** `design_source::Snapshot::compiled: CompiledText` (new field).
  The reader already follows every local crate's `mod` lines and stamps the
  files, so it feeds API-1. `Host::ensure` compares this in place of
  `newest_source`, which goes. Serves BR-11; UC-7.
- **API-3** design-live (additive): `v3::native_nodes() -> Vec<String>`
  lists the catalog. `Host::native_box: Option<Rc<dyn Fn(&NativeBox) ->
  String>>` replaces the sentence, where `NativeBox { path, why }` and `why`
  is `NotInCatalog` or `Failed(String)`. `Host::boxed: BTreeMap<String,
  String>` forces a path to the box with a failure message. The default
  sentence for `Failed` is "This node is native and stopped with an error:
  {message}". Serves BR-9, BR-10; UC-5, UC-6, UC-8.
- **API-4** The renderer: `design_preview::app_with(install: fn())` (new) is
  what a project renderer calls. A frame's request gains `"boxed"`, and its
  `design_ready` metadata gains `"protocol"` (a number in
  `design_model::stock`) and `"natives"`. Before it builds a native node it
  tells `frame.js` the path, so an error report can carry `"native"`. It
  learns the path from design-live's `Host::on_native: Option<Rc<dyn
  Fn(Option<&str>)>>` (new), told the native node being built, told it again
  as the node mounts, and after each the one around it. A component's own
  effects and reactive text first run as it mounts. Serves BR-8, BR-14; UC-1, UC-8.
- **API-5** The live server. The `renderer` event's first form, `{"state":
  "none", "natives": {"stock": […], "project": []}}`, is WP-X12's (S-10):
  until WP-X13 every design draws with the stock renderer. WP-X13 extends
  that shape with the rest.
  - `/live/project` gains a `renderer` event: `{"state": "none" | "building"
    | "ready" | "behind" | "failed" | "unavailable", "id", "first", "error",
    "problems", "old_inside": [{"component", "holds"}], "natives": {"stock":
    […], "project": […]}}`. `problems` are records as S-4's.
  - `POST /renderer/build` starts a build, or answers with the one running.
    It takes the upload token and the `Origin` check that `POST /assets`
    has (403 otherwise). A folder that isn't a Cargo project gets 400.
  - `GET /renderer/<id>/…` serves a build's files. An unknown id is 404.
    `render.html` is put together as it is served, from the page the build
    wrote and `mcp/page/`'s head and script, so an old build has the policy
    of the server that serves it.
  - The upload's `crates` names the project's own crate too, as `app`. A
    renderer that links it finds `app::SalesChart` by that.
  - A `revision` event's data gains `"renderer": "stock" | "project"`.
  Serves BR-10, BR-12 to BR-15; UC-1, UC-3, UC-4, UC-6.
- **API-6** `vocabulary` with kind `component` marks each native component
  "draws" or "box" for the preview in use. Serves UC-6.

**Reused as they are:** the upload (`source3`), `revise` and `control`, the
`PreviewFn` registry and its wasm table, `design-source`'s file watching.
**Left alone:** design-host's protocol, the studio's page build, and
`design_preview` without `--project-host`.

**Security and privacy.** The project's code runs in the person's browser on
a page from 127.0.0.1. It could read the studio's upload token, since the
frame shares the page's origin. That gives it nothing new: the build already
runs the project's build scripts and macros on the same machine. BR-15 keeps
it from calling servers, so a component that fetches shows its loading or
error state. From WP-X6b, a marked function the renderer links really runs
when a design calls it, inside those limits.

**Rollout.** design-preview is not published today. A project on the registry
needs it there, so the release that carries WP-X13 publishes it for the first
time. Nothing changes for a project that never presses **Build**, except the
box's text and fewer host rebuilds.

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
- `DeclarativeFnEntry { module_path, name, action, doc, args }`, to which
  WP-X6b adds `returns` (none for an action, D-55): a
  `#[declarative_fn]` (8.6, WP-X4).
- `DeclarativeCallsEntry { module_path, name, calls }` (WP-X4): the
  functions and actions a component's handlers call, as the source spells
  them. Only for a component that lowers and calls something. The catalog
  resolves them against `DeclarativeFnEntry` to give a component that isn't
  opted in its `function_not_declarative` verdict, which a macro can't.
- The part of each parameter (5.12) needs no entry: it is computed from
  the recorded type strings when the catalog is served. Argument names
  (`#[prop(args(…))]`) come with the definition for a declarative
  component, and in an `EventArgsEntry { module_path, name, prop, args }`
  for any other (WP-X7).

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
    remove: Event<()>,          // the caller binds on_remove
    #[prop(default = "Remove")] remove_label: String,
) -> Element {
    ui! {
        view(style = BadgeStyles::root().set(tone)) {
            if let Some(icon) = icon { icon(data = icon, size = 14.0) }
            text(style = BadgeStyles::label()) { label }
            if remove.is_set() {
                pressable(on_click = remove, a11y_label = remove_label, style = BadgeStyles::close()) {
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
  one the wrap rule skips (handlers, `Element`, `Vec`, maps; the
  `NOT_WRAPPED` list in `crates/runtime/macros-declarative/src/props.rs`), and
  `#[prop(reactive)]` forces the wrap;
- the body is pure `let` bindings followed by one `ui!` call, and no
  builder code (D-10). A `let` is allowed when its value is built only
  from props, literals, other pure `let`s and combinators (D-39), or,
  over `#[prop(static)]` values, the closed operators and `if`/`else`
  expressions; it lowers by substitution at each use, and `.select(…)`
  or an `if` value becomes `{"select": [cond, then, else]}`. A `let`
  that calls any other function or method (`x.to_string()`, `theme()`,
  `signal(…)`) is refused (`impure_let`); a call to a marked value
  function is allowed (D-55), as are `let mut`, patterns
  other than a plain name, and arithmetic or comparison (pass 2);
- nodes are manifest primitives with tags and declarative components;
- prop values are literals, prop handles, item reads, combinators,
  calls to marked value functions, f-string templates or sheet chains;
- a value function (D-55, WP-X6b) is applied to one handle with
  `price.map(money)`, and to `#[prop(static)]` values and literals with a
  plain call, `money(price)`; both lower to `{"call": …}`. `.map` takes a
  marked function's path, never a closure. The spelling for several
  handle arguments is WP-X6b's first deliverable, reviewed by the manager;
- an event is bound to a handler that is data (5.13): the component's
  own event, a call form, or a list of them. Event parameters are
  `Event<T>`, or an existing `Rc<dyn Fn(…)>` callback, which lowers the
  same way and takes the same handler spellings, so a migrated component
  keeps its props (D-13). One-call closures (`move || on_change(expr)`)
  still lower, for components written before 0.6.0;
- slot parameters are `Slot<T>`, `Children`, or the existing `Element`
  forms (5.14); a body places one by its bare name, or with
  `row.build(args)` when it receives data;
- no `.get()`, operator or other method on a prop handle except the
  combinators and, from WP-X6b, `.map(marked_fn)` (`reactive_read`, D-39,
  D-55);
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
and `{"arg"}` is a handler's `payload` (5.13). A combinator's receiver is a
handle; on `#[prop(static)]` values the plain Rust operators and `if`
expressions are the spelling, and lower to the same JSON. A combinator
makes a derived handle owned by the scope it runs in. The receiver must be the handle, so an expression that starts with a plain
value and has a handle after it (`{"eq": [{"text": "a"}, {"prop": "x"}]}`)
is refused by codegen, which asks for the prop first (D-39). More than two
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
  emits a reactive `switch` when the scrutinee is a name `#[component]`
  knows is a handle, and a plain Rust `match` otherwise. Those names are
  the component's wrapped props (the D-36 wrap rule above,
  `#[prop(reactive)]` included) and parameters typed `Reactive<…>`; a
  `let` annotated `Reactive<…>`, or bound to another handle, to a
  combinator (or `.map`) called on one, or to a constructor such as
  `Reactive::Static(…)`; and the `x` of an `if let Some(x)` on a handle,
  inside its arm. Rebinding a name any other way makes it plain. A
  combinator's call as the scrutinee is still followed by its type.
  Outside a `#[component]`, and on a field, a bare `match` on a handle
  doesn't compile (E0308): write `match e.get()` (D-39). Arms are unit choice variants and
  `_`, no guards (3.4). WP-V3 makes this dispatch.
- `if let Some(x) = opt` with `opt: Reactive<Option<T>>`: the same
  names count as handles as for `match`; elsewhere, write
  `if let Some(x) = opt.get()`, where `x` is the value and the arm is
  rebuilt when it changes. On a handle the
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
  `x` is the row's value, a `T`, as the reactive `for` gives it today, so
  an item or field that isn't `Copy` is read as `x.id.clone()`, which
  lowers like `x.id` (D-39).

**The probe cases** (WP-H's P1 to P14, the spellings the subset must
take) under this model:

| Case | Spelling | Outcome |
|---|---|---|
| P1 | `if let Some(icon) = icon { icon(data = icon, size = 14.0) }` | compiles (handle binding; `icon`'s `data` takes `impl IntoValue<IconData>`, D-38) |
| P1b | `if icon.is_some() { … }` | combinator (`.is_some()`) |
| P2 | `if compact { … } else { … }` | compiles |
| P2 | `if !compact && checked { … }` | combinator: `if compact.not().and(checked)`; the operator form is `reactive_read` |
| P3 | `match size { ProbeSize::Sm => …, _ => {} }` | compiles (type-directed `switch`) |
| P4 | `if remove.is_set() { pressable(on_click = remove) … }`; the old `if let Some(on_remove) = on_remove { … }` on a callback prop | compiles (WP-X2, WP-X4) |
| P4b | `pressable(on_click = remove)` with an unset event | compiles; an unset event leaves the handler unattached (WP-X2) |
| P5 | `on_click = change(checked.not())` | compiles (the call form, WP-X4) |
| P6 | `for item in items, key = item { text { item } }` | compiles (static over a plain `Vec`; reactive over a `#[prop(reactive)]` list, D-40) |
| P7 | `style = ProbeStyles::root().active(active == tab.id)` | combinator: `.active(active.eq(tab.id))`, with WP-V3's per-axis setter; `==` is `reactive_read` |
| P7 | `on_click = select(tab.id)` | compiles (the call form, WP-X4) |
| P8 | `view(style = ProbeStyles::root().tone(tone))` | compiles once WP-V3 adds per-axis setters |
| P9 | `if let Some(leading) = leading { leading } children` | compiles (a slot) |
| P10 | `text { label } text { "Hi {label}" }` | compiles (handles in text and f-string holes; reading `label` twice is fine, D-37) |
| P11 | `P9(leading = ui! { text { "x" } }) { P10(label = "y") }` | compiles |
| P12 | `icon(data = icons_lucide::X, size = size)` | compiles once `size` takes `impl IntoValue<f32>` (WP-V2) |
| P12 | `text(max_lines = lines)` | refusal, unchanged by this model: `max_lines` is a style property (`StyleRules::max_lines`), not a `text` prop, so it goes in a sheet arm picked by an axis |
| P13 | `.tone(if compact { ProbeTone::Danger } else { ProbeTone::Neutral })` | combinator: `.tone(compact.select(ProbeTone::Danger, ProbeTone::Neutral))` |
| P14 | `Button(label = "x", tone = tone)` with `tone: ToneRef` | compiles (a handle into a component prop) |

P4, P4b, P5 and P7's `on_click` are every case that passes or calls an
event. They were blocked by Q-11, which D-45 and D-46 close. Until WP-X4
lands, a definition with an event lowers and round-trips but its
generated module doesn't compile (G-12's remainder).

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
round-trip but don't compile until WP-V3 lands, and a definition with
an event not until WP-X4 does (9.2, G-12). From WP-X4 codegen writes
`change: Event<bool>` for `on_change`, or `on_change: Event<bool>` when
`change` is another parameter or a Rust keyword (5.13), and handlers in
the call form; a called function's stub carries `#[declarative_fn]`. From
WP-X5 it writes `Slot<…>` and `Children` for slots.
App and navigator modules for a format-3 app aren't
generated yet (G-10).
A definition with sheets also gets `#[prop(static)] styles:
<Name>SlotStyles` and `.overridden(styles.<slot>.as_ref())` on every
style binding (D-66), so a prop named `styles` beside sheets is refused.
A `test_id` read from an optional text prop is written `test_id =
test_id`, and its prop `#[prop(static)] test_id: Option<String>` (D-67).
That prop is a plain `String` in the body, so codegen refuses a second
read of it, and any read inside a node that changes, instead of writing
a module rustc rejects.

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
| `leading: Slot`; `Option<Element>` | `"slot"`, optional |
| `#[prop(required)] leading: Slot`; `Element` | `"slot"` |
| `#[prop(args(contact))] row: Slot<Contact>` | `{"slot": [{"record": {…}}]}`, `"args": ["contact"]`, optional (WP-X5) |
| `Children`, `Vec<Element>` | `"children"` |
| `change: Event<bool>`; `on_change: Option<Rc<dyn Fn(bool)>>` | `"name": "on_change"`, `{"event": ["bool"]}`, optional |
| `#[prop(required)] change: Event<bool>`; `on_change: Rc<dyn Fn(bool)>` | the same, not optional |
| `#[prop(args(x, y))] dragged: Event<(f32, f32)>` | `"name": "on_dragged"`, `{"event": ["number", "number"]}`, `"args": ["x", "y"]` |
| `submit: Event<SignupForm>` (a struct deriving `IdealystSchema`) | `{"event": [{"record": {…}}]}` |
| `#[prop(updates = checked)]` | `"updates": "checked"` |
| `#[prop(label)]` | `"label": true` |
| `#[prop(static)] styles: BadgeSlotStyles` on `Badge` | nothing: every own slot can be restyled (5.4, D-66) |
| `#[prop(static)] test_id: Option<&'static str>` | `{"name": "test_id", "type": "text", "optional": true}`, an ordinary prop |

**Body.**

| Rust (`ui!`) | JSON |
|---|---|
| `view(…) { … }` | `{"id", "c": "view", "props", "children"}` |
| a declarative component | `{"c": "app::Badge", …}` |
| a Rust component that isn't declarative | the same node with `"native": true` (opaque, D-16) |
| `children` | `{"slot": "children"}` |
| a slot prop | `{"slot": "leading"}` |
| `row.build(contact)` | `{"slot": "row", "args": [{"item": "contact"}]}` |
| `slot footer { … }`, `slot row(c) { … }` in a component's block | `"slots": {"footer": […], "row": {"args": ["c"], "nodes": […]}}` |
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
| `SafeAreaSides::BOTTOM`, `AccessibilityTraits::SELECTED` (a flag constant, or a `\|` of them) | `{"list": [{"choice": "BOTTOM"}]}`; `ALL`, `HORIZONTAL` and `VERTICAL` are their sides, `NONE` is refused (D-79) |
| a prop | `{"prop": …}` |
| a loop item's field | `{"item": …, "field": …}` |
| an f-string | `{"template": […]}` |
| `.not()`, `.and(b)`, `.or(b)` on a handle; `!`, `&&`, `\|\|` on `#[prop(static)]` values (D-39) | `not` / `and` / `or` |
| `.eq(b)`, `.ne(b)` on a handle; `==`, `!=` on static values | `eq` / `ne` |
| `.is_some()`, `.is_empty()`; `.is_set()` on an event or a slot | `is_set` / `is_empty` |
| `c.select(t, e)` on a handle; an `if` value on static values | `select` |
| a pure `let` | substituted at each use |
| `let pad = compact.select(8.0, 12.0);` | `{"select": [{"prop": "compact"}, {"number": 8}, {"number": 12}]}` at each use of `pad` |

No arithmetic or comparison in pass 1.

**Events** (D-46; 5.13 has the full list). With `change: Event<bool>`
and `remove: Event<()>`:

| Rust | JSON |
|---|---|
| `on_click = remove` | `{"emit": "on_remove"}` |
| `on_click = change(checked.not())` | `{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}` |
| `on_change = change(payload)` | `"args": [{"arg": 0}]` |
| `on_dragged = moved(payload.1, payload.0)` | `"args": [{"arg": 1}, {"arg": 0}]` |
| `on_submit = picked(payload.id)` | `"args": [{"arg": 0, "field": "id"}]` |
| `navigate("x")` | `{"navigate": "x"}` |
| `open_url(u)` | `{"open_url": …}` |
| `action::toast::show(m)` | `{"action": "toast.show", …}` |
| `save_profile(id)`, a `#[declarative_fn]` | `{"call": "app::actions::save_profile", …}`; the macro writes the name as spelled and the catalog resolves its path |
| `price.map(money)` or `money(price)` in an expression, a value `#[declarative_fn]` (D-55, WP-X6b) | `{"call": "app::format::money", "args": [{"prop": "price"}]}` |
| `[save_profile(id), remove]` | a list |
| the same forms as a one-call closure (`move \|\| on_change(expr)`) | the same JSON; accepted for older code |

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
| `.overridden(styles.root.as_ref())` on that binding | nothing (D-66) |
| `vh`, `vw`, `dvh` lengths and `display: none` (#3866, #3860, landed) | model values (3.5) |

**Tokens and themes.**

| Rust | JSON |
|---|---|
| `#[derive(Tokens)]` struct | `tokens.json` groups |
| `#[tokens(tones)] intent: ToneGroup<Intent>` | a theme tone group `intent` whose `tokens` are `Intent`'s (4.3, D-28) |
| `#[tokens(default)]` | the starting mode's fn, when it is a `#[theme]` (9.7) |
| light and dark values | `"modes"`, overriding only what differs |
| idea-theme `extend` | `"extends": "base"` plus keys under each group (4.3) |
| Rust-computed shades | `"derive": {"intent.*.hover-bg": "mix(intent.*.solid-bg, black, 10%)"}` (4.3) |

**Refused**, each a compile error with its reason: `signal()`, `Signal`
or `Ref` props (pass 2); `bind` handles and builder chains; `let`s that
call functions or methods; handlers that return values; a closure that
does more than one call; a handler call to a function without
`#[declarative_fn]` (`function_not_declarative`, from WP-X4); enum props without `PropControl`; generics; animation beyond
transitions and presence (D-17); primitives without `ui!` tags
(phase 0); a style binding to a styles type whose sheets aren't data
(`sheet_not_data`, through the `DeclarativeSheets` marker, D-31); a
choice variant with no snake key (D-25); a declared `styles` that a
binding of an own slot doesn't apply, or applies to another slot, and any
other use of `styles` (`sheet_not_data`, D-66); `styles = …` on a use of a
component (D-68); from WP-V3, a `.get()`,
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
listed (events, D-45, change no setter: `ui!` adapts an `Event` or a
`handler!` value to the closure a handler setter takes); neither are `virtualizer` and `virtual_grid`, which have no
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
| common | `test_id` (an id, or an `Option` of one) | set-once | generated from the node id, or the caller's (3.3) |

### 9.6 Declarative files are Rust modules (D-47)

Where a project has Rust, this file is the component's source: design
tools patch it, and no JSON copy is kept (D-53). JSON definitions are for
projects with no Rust, and `design_generate` turns one into a `.rs` file
once, after which the `.rs` file is the source. The JSON source format is
to be retired (D-54); when, and what projects with no Rust use then, is
Q-19.

There is no file format of our own for declarative code. A declarative
file is an ordinary `.rs` module whose items all stay in the subset. It is
a normal `mod`; it uses its siblings, the crate's Rust and libraries with
plain `use`; it holds any number of items, public and private.
rust-analyzer, rustfmt and exact error positions work as they do
everywhere.

**What such a file may hold:**
- `use` lines (globs too) and `mod` lines;
- `#[component(declarative)]` fns;
- `component_styles!` and `stylesheet!` whose sheets are data (D-31);
- choice enums deriving `PropControl`, and record structs deriving
  `IdealystSchema` with fields the format has;
- `#[derive(Tokens)]` structs, and `#[theme]` fns, which hold a theme's
  values (9.7, WP-X8c);
- doc comments, and ordinary comments.

No `#[cfg]` on an item: a tool reading the file can't know which side is
live.

**The marker is per item.** Stable Rust has no custom inner attribute, so
a file can't mark itself. `#[component(declarative)]` refuses inside its
own item, and a file is declarative when all its items are. A project says
which files must be, in `idealyst-lint.toml`:

```toml
declarative = ["src/ui/**"]
```

and the lint rule `declarative-file` (an error) reports any item in them
outside the list above. A declarative component may also sit in an
ordinary file; only the promise about the rest of the file is missing.

**Reading, outside a build** (WP-X8a, D-80). One library, `design-source`,
reads a project for design-mcp, the dev server and any editor plugin, so a
file reads the same everywhere. It never compiles the project.
- **What it reads.** `cargo metadata`, with dependencies, gives the
  project's crate and every crate it depends on, with their source folders,
  features and renames. (`--no-deps` would leave out the libraries.) It
  runs again only when a `Cargo.toml` or the `Cargo.lock` changes.
- **Which crates** (D-81). Every crate in the resolved graph that could hold
  a declarative component, whatever its source: a workspace member, a path
  or git dependency, or a registry crate in cargo's own source folder, at
  any depth. A crate that doesn't reach the component macros
  (`runtime-macros`) is skipped without opening it, and one whose files
  never say `declarative` is searched as text and not expanded, except
  where a definition places its components. What a crate gave is cached by
  the hash of its files, so a save rereads only the crate it is in.
- **Finding them.** `vocabulary` with kind `declarative` lists every
  declarative component found: its path, crate and version, `file:line` and
  the first line of its doc, grouped by crate, with `filter` as for the
  other kinds. A crate the project depends on only through another has no
  name in the project (5.5): its components are listed, marked "add
  `<crate>` to Cargo.toml to place it".
- **How.** `catalog-scan` follows the `mod` lines, runs the macros' own
  expansion on each item, and resolves imports and component names across
  crates. The catalog turns the result into definitions, exactly as
  `declarative_definition` does for a compiled catalog. There is no second
  lowering. A crate the full catalog scan refuses, for a token theme or an
  entry registered by hand, still gives its definitions: the reader skips
  that item only.
- **Props left out** (D-88). A placement may leave out what a Rust call may.
  A data prop of a Rust component with no default that isn't
  `#[prop(required)]` has its type's `Default` as one: empty text, `false`,
  0, an empty list, `ToneRef`'s `primary`, a sheet axis's or a
  `#[derive(PropControl)]` enum's `#[default]`, a framework enum's own. A
  type whose default only code knows (a struct, a hand-written `Default`)
  adds none, and the check asks for the prop (`missing-prop`).
- **Names.** A definition is keyed as a design names it (5.5): `app::Badge`
  for the project's, `idea_ui::Divider` for a library's, under the name the
  project's `Cargo.toml` gives the crate, and by its full path where a crate
  has two of the name. The components inside a definition's body are
  renamed the same way.
- **Everything else.** A component that isn't declarative is known by its
  path and props, so placing it with `"native": true` checks. The stock
  renderer draws it if it links it, and as the labelled placeholder if not.
  `#[declarative_fn]` functions are known with their argument types.
- **A file that doesn't parse** keeps the definitions it last gave, and the
  check names the file and line. One bad item costs only itself.
- **No Cargo project.** The stock vocabulary carries the kit's definitions,
  read by the same library when the release is packaged, so a folder with
  only design files still draws `idea_ui::Divider` from its definition. In a
  Cargo project the library's own source wins, at the version the project
  uses.

**Tokens in a definition read from Rust.** Its sheets name the tokens of the
Rust theme they were written against, which the design project's token set
may not have. The compiler has already checked those names, so the design
check doesn't refuse them. A token's value is, in order:
1. the design theme's, when it has a token of that name and kind;
2. the default of the library that declares it, at the library theme's
   starting mode in every mode of the design's (D-84). It is read from the
   crate's own `#[theme]` fns (9.7, WP-X8c); until then, and for a crate
   without them, from the design data it ships (`design/tokens.json` and
   `design/themes/`, as idea-theme does). The check warns
   (`library-token`), naming the tokens;
3. none: the check warns (`unread-token`) and the property draws as the
   zero of its kind. This is a theme written as ordinary Rust.

The project's own JSON definitions still see only the project's token set:
the fallback never makes a token usable in them. Tone groups follow the same
order.

**Writing back.** A design tool that edits a declarative file must
**patch the source by span**, never regenerate the file. Generation would
drop comments, blank lines, item order and formatting, which codegen
doesn't carry (9.3, guarantee 2). For each edit op (5.11):
1. find the smallest piece of source the op changes: a prop's value, a
   node, a rule, a parameter;
2. spell only the new piece, with codegen's own writers, indented to fit;
3. splice it in and leave every other byte alone. Comment lines directly
   above a node or an item belong to it, and move or go with it;
4. lower the result, and accept it only if it equals the op applied to
   the original's lowering. Otherwise nothing is written and the op is
   named.

Rule 4 needs codegen's spellings to lower back exactly (T-4) and to
compile, so write-back waits for G-12 to close (WP-V3, WP-X4).

**Node ids** in a source file come from position (5.1), so inserting a
node renumbers the ones after it. A write-back returns the new ids with
its result, and a tool that keeps an id across an edit maps it through
that.

**Costs**, accepted with the decision: Rust is noisier than a format of
our own; the marker is per item; and write-back is harder than writing
JSON.

### 9.7 Declarative themes (D-85)

A theme's values are data-only Rust too: one fn per mode, marked
`#[theme]`, that returns a `#[derive(Tokens)]` struct. The app installs
what the fn returns, as today. The design tools read the same fn from
source, by the path 9.6 describes, so any dependency's theme shows in every
mode it has, with no compile.

```rust
#[theme(name = "acme", mode = "light", scheme = "light")]
pub fn acme_light() -> AppTokens {
    AppTokens {
        color: AppTokensColor {
            background: Color("#F7F8FA".into()),
            border: Color("#DADDE3".into()),
            border_strong: derived!(mix(color.border, black, 10%)),
        },
        spacing: SPACING,
        radius: AppTokensRadius { sm: Length::Px(4.0), pill: Length::Full },
    }
}

#[theme(name = "acme", mode = "dark", scheme = "dark")]
pub fn acme_dark() -> AppTokens {
    let light = acme_light();
    AppTokens {
        color: AppTokensColor {
            background: Color("#0F1115".into()),
            border: Color("#2A2F38".into()),
            ..light.color
        },
        ..light
    }
}
```

**The attribute.** `name` is the theme's, and fns in one crate with the same
name are its modes. `mode` is the mode's. `scheme` is `"light"`, `"dark"` or
absent (4.2). `default_mode` may be given on one of them; absent, 4.2's rule
applies. The macro checks the body against the list below and otherwise
leaves the fn as written, so a theme costs nothing at run time. The return
type must be the crate's own token set or a dependency's.

**What the body may hold.** Anything else is refused at its place, with the
reason, as a component's body is (9.2).
- A struct literal of a token set or of one of its namespaces, with every
  field given or taken from `..` a base.
- A value: `Color("#…".into())` or an `rgba(…)` string, `Length::Px`,
  `Length::Pct` and `Length::Full`, a number, a token newtype around one of
  those, and `.into()` on a literal. idea-theme's `tok("color-x", "#…")` is
  its literal when the name is the field's own token, and a formula naming
  the other token when it isn't.
- `derived!(…)`, a formula (below).
- A `const` of the crate or a dependency whose value is one of these, with
  `.clone()` allowed, and a `let`, both substituted (9.2's rule).
- A call to a `#[theme]` fn with no arguments, as a base.
- A call to a private fn in the same file whose body is itself such a value:
  its arguments are substituted. This is for idea-theme's rows of six
  colours, which are `macro_rules!` today; a macro call is refused.
- `ToneGroup` with literal keys (4.3).
- A field marked `#[tokens(skip)]` may hold any expression: it isn't a token
  (idea-theme's `font`).

**Formulas.** A formula is evaluated when the theme installs, after every
base and override, so a theme that recolours `border` moves
`border_strong` with it; 4.3's `derive` means the same. A value computed in
the constructor couldn't do that. So a field that may hold one has the type
`Derived<Color>`: a value of its own, or a formula from `derived!`. A value
set directly wins. `derived!` takes 4.3's five functions, token names as
sheets write them (`color.border`), `self.` for a sibling in the same tone,
and colour literals, and refuses anything else at compile time. The
accessor is still a `Color` token's. `computed(name: Color = "…")` on a
token struct (a token with no field) accepts the same formulas beside a fn
path, for idea-theme's soft hover and pressed steps.

One implementation evaluates them. 4.3's integer arithmetic moves from
`design_model::v3::derive` to `runtime-shared`, on `Srgb8` as D-22 says, and
design-model calls it there.

**What it lowers to.** The token set comes from the struct: its fields with
`prefix`, `rename`, `as`, `flatten`, `computed` and `skip` applied, exactly
as the derive names them. The theme comes from its fns:

| Rust | JSON |
|---|---|
| a value equal in every mode | the theme's `tokens` |
| a value that differs | `modes.<mode>.tokens` |
| `..other_theme_light()`, where that fn is another theme's | `"extends"`, and only the fields given. Each mode must take the base's mode of the same name, else its values are written out |
| `..acme_light()` in the same theme | nothing: equal values go to `tokens` |
| `derived!(mix(color.border, black, 10%))` | `"derive": {"color-border-strong": "mix(color-border, black, 10%)"}`. A formula must be the same in every mode, or be a value in some |
| the same `self.` formula in every member of a tone group | one `derive` entry with `*` |
| `#[tokens(tones)] intent: ToneGroup<Intent>` | the tone group `intent` (9.4) |
| `#[tokens(tones)]` on a namespace whose fields all have one type | a tone group with those fields as members (idea-theme's `Intents` and `Palette`). The struct and its accessors don't change |
| `#[tokens(tones, also = "intent")]` | the members of `intent` too, each token a formula naming that member's own (idea-theme's `palette`, 4.3) |

**Names.** A design names a Rust theme as it names a component:
`app::acme`, `idea_theme::idea`. The app file's `themes` and a theme's
`extends` take that beside a file path. It is read only until WP-X9 edits
`.rs` files.

**The reverse.** `design_generate` writes this form in place of today's
constructors (9.3): shared values once, `..` for a mode and for `extends`,
and `derived!` for a formula. The round trip compares meaning, as for
components. A formula in `derive` makes its field `Derived<…>`.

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
WP-L1, seven small components of idea-ui-layout, goes first and proves
the check (D-70). Which component can move, and why the others can't, is
in [declarative-migration-catalog.md](../declarative-migration-catalog.md).

**The rule, applied per component.** A component migrates when all of
these hold; otherwise its file is left as it was and it goes on the gap
list (10.3) with the reason:
1. Its source is rewritten in the subset (9.2) with
   `#[component(declarative)]`, and every prop keeps its name, type,
   default and doc, in the source and in MCP `describe` (#4280).
2. **Props unchanged:** every caller in the workspace compiles with no
   edit outside the component's own file (`cargo check` of idea-ui, its
   dependants in the workspace and the examples that use it).
   Existing callback and `Element` props keep their types too: they are
   already events and slots in the contract (5.12), and a rewritten body
   binds them with the handler forms of 5.13. Moving idea-ui's public
   props to `Event<T>` and `Slot` is a breaking change for callers that
   name the types, so it isn't part of this migration (D-48).
3. **Look unchanged** (D-17): before rewriting, the WP commits a
   snapshot of the component's SSR output for each of its preview
   states, with class names replaced by their rule text so the premint
   hash doesn't matter. After the rewrite the snapshot is identical. The
   text leaves out two things that draw nothing: a rule with no
   declarations, and a `<div>` with nothing on it but `display: contents`
   (D-71). For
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
| WP-L1 | in `crates/ui/idea-ui-layout/src/`: FieldGrid, FieldGridRow, Toolbar, DialogFooter, SheetHeading, BadgeDot, BadgeCount | none: no `styles` prop, tone or state |
| WP-L2 | in `crates/ui/idea-ui-layout/src/`: FlowStepRow, MenuHeading, LiveMenuLabel | StateMessage, HelpHint and CrumbChevron stay Rust: their glyph colour is code |
| WP-U1 | `stack`, `center`, `spacer`, `divider`; `card` after WP-Y2 | Card's tone tint. `grid`, `surface`, `typography` and `list` stay Rust: gap rows |
| WP-U2 | `spinner`, `link`; `avatar` after WP-Y2; `tag` and `chip` after WP-Y2 and a data form of `Adornment` | `link` names an action by a live label too (D-87). `Adornment` as data changes a public type, so it needs a decision (rule 1). `alert`, `progress`, `skeleton`, `icon`, `image` and `breadcrumbs` stay Rust: gap rows. `pop_in` isn't a component |
| WP-U3 | none today: `button`, `icon_button`, `segmented_control`, `radio`, `pagination` and `slider` stay Rust | WP-Y2 gives Button and IconButton their fills, but `bind_to` is a public `Ref` prop; Radio and Pagination take a `Signal`; Slider handles a drag; SegmentedControl's options hold `Adornment` |
| WP-U4 | none today: `modal`, `textarea` and `toast` stay Rust | Modal's sheet sizing and slide; toast timers |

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
| Collapsible, Accordion | uncontrolled; Measured height tween; Accordion's per-item element bodies | signals; a `body` slot that receives the item (WP-X5), where every item is drawn alike; declarative animation | 2, later |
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
| G-1 | `flat_list` has no row template in format 3. Its natural shape is a slot that receives the row (5.3), once WP-X5 lands | the interpreter draws a `flat_list` empty with a note (3.2) | WP-E |
| G-2 | image `srcset` is opaque (`code_expression`) in the manifest | the model names one image in `src`; responsive sources are out | WP-J; the manifest row landed with #3859 (cc88954d0) |
| G-3 | **Closed** (d20519e84, fixture b8b8e7472, and the `ui!` change of 2026-12-23): codegen writes a template hole that reads a field (`{"item": "tab", "field": "label"}`) as `"{tab.label}"`, the lowering reads it back, and `ui!`/`jsx!` f-strings accept a one-field hole (Nicho approved 2026-12-23; deeper paths, indexing and calls stay refused). Pinned by `fstring_field_hole_reads_one_field` (macros-expand) and `tests/text_fstring_field_holes.rs` (runtime-vocabulary) | none left for G-3; the generated module still doesn't compile for G-12's reasons | WP-H |
| G-4 | codegen refuses a literal image, colour or token value in a body (the lowering has no Rust spelling for them) | an `image` with a literal `src`, an `icon` with a literal `color` | WP-H |
| G-5 | codegen refuses a single record prop (the lowering reads only a list of records) and a non-empty list or record default. WP-X4 and WP-X5 add records as event payloads and slot arguments, not as props | | WP-H |
| G-6 | codegen refuses a token prop: no `Token<T>` Rust type exists | 5.2's `token` type is data-only | WP-H |
| G-7 | **Closed** (b687e064f, fixture b8b8e7472): codegen refused names that are Rust keywords, including token groups such as `type`. It now writes them as raw fields (`r#type`, 4.2); `self`, `Self`, `super` and `crate` are still refused by name | was: 4.2's example and `design_new`'s starter token set have a `type` group, so a starter project's token module didn't generate | WP-H |
| G-8 | **Closed** by WP-X4 (#4080; 479ed573a). format 3's `ProjectScope` lists no registered actions | every `{"action": …}` in a project definition is refused as unknown until an action registry feeds the scope. WP-X4 closes it with the catalog's `DeclarativeFnEntry` | WP-G |
| G-9 | **Closed** (74a285c28, #3902): the catalog's primitive table lacked text styled runs, view `container`, and text_input `placeholder_color` and `content_sensitivity`, so the manifest did too. It now lists every inline prop (`regression_3902_catalog_props_match_the_inline_prop_surface`); styled runs are listed as not data until #3920 (3.2) | was: those props in 3.2 weren't in the model | WP-A |
| G-10 | no app or navigator module codegen for a format-3 app | `design_generate` writes definitions and tokens, not the app | WP-H |
| G-11 | codegen refuses a number prop's `min`/`max`: `#[prop]` has no range | | WP-H |
| G-12 | **Closed** by WP-X4 (#4080; c448152c6: the `generated-v3` gate is gone and every fixture definition compiles). the generated definition modules don't compile (9.2). Q-10 is decided (D-36 to D-40): WP-V1 to WP-V3 make event-free definitions compile. Q-11 is decided (D-45, D-46): WP-X4 does the ones with events | `design_generate check=true`, WP-K's "generated crate compiles", and write-back to source (9.6) | WP-H; WP-V3 closed it for event-free definitions (`generated_definition_modules_compile` runs, `design_generate check=true` passes on the four event-free ones; 81cdafa7c); WP-X4 closes the remainder |
| G-13 | a theme's values have no declarative Rust form: codegen writes constructor fns with derived values as literals, and nothing lowers them back, so `extends` and `derive` are lost | a theme can't live in a declarative file (9.6); it stayed JSON or ordinary Rust. Closed by WP-X8c (D-85, 9.7) | 0.6.0 |
| G-14 | an expression can't call a Rust function, so a declarative file can't use a formatter (`money(price)`) | Decided by D-55, built by WP-X6b; until then the caller passes formatted text | 0.6.0 |
| G-15 | the static site export has no host op or tool for format 3: `export_site_v3` exists as a library function (`host/src/site.rs`), but the `export_site` protocol op took format 2 only and goes with it (WP-Z) | exporting a format-3 app's pages from the tools | WP-Z survey |
| G-16 | the stock renderer registers no icon choices (`previews::set_icon_choices`), so an icon given to a native component's icon prop matches none and isn't drawn, with no note. Format 3 never had them: only the format-2 path registered any | `{"icon": …}` on a native component such as `idea_ui::Button`, in the stock preview; the `icon` primitive isn't affected | WP-Z review |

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
the demo library. WP-Z (12.2d, D-69) does this. Format 1 goes with
format 2; the tools already refuse both. What format 2 had and format 3
doesn't yet is recorded as gaps, not kept: app and navigator codegen
(G-10) and a host op for the static site export (G-15). State, resources
and server functions are pass 2 (12.3).

### 11.4 SDK capabilities, later

A future want, sketched only: someone compiles a local copy of the
design tool with SDKs that add platform capabilities.
- **Primitives and components from an SDK** register through the scene
  Registry as today (`docs/runtime-extensions.md`), plus a manifest
  fragment (the SDK's catalog entries) so the model knows their props.
  They are native components in the model: placeable, with typed props,
  drawn through their previews.
- **Actions** are the SDK's `#[declarative_fn(name = "camera.capture")]`
  functions (8.6). **Expression operators** register in the operator
  registry (5.9) with argument and result types.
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

### 12.0 Progress (2026-12-29)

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
| WP-H | done (#3882); round trip passes; generated definition modules compile for event-free definitions since WP-V3, the rest waits on WP-X4 (G-12) | 3fca9bec3 |
| WP-T | done (#3886) | 771eaaccb |
| WP-F | done (#3878) | 5290321e2 |
| WP-S | done (#3885): idea-theme's token set, theme and tone groups as data, and `over()` in `derive.rs` (D-21); T-11's data half passes, its render half (a registered tone renders a migrated component) waits on WP-U | 7a249eb07 |
| design-host `render` on format 3 | done (#3910), outside the original WPs (D-34) | fc9ef6e6c |
| G-3 (codegen and lowering half), G-7 (10.4) | done; fixture cases in the format-3 round trip | d20519e84, b687e064f, b8b8e7472 |
| G-9 (10.4) | done (#3902) | 74a285c28 |
| WP-Y2 (#3908) | added in 0.3.0; not started | |
| WP-Z (#4278) | done (added in 0.8.0); [reviewed](reviews/3868-wp-z.md): rework in WP-R13. Deviations: D-72 to D-75 | 34f4e345d, e9ddccbbc, 9c2311f0a |
| WP-R13 (#4300) | done (added in 0.9.1): the WP-Z review findings fixed | 25d228ea9 |
| WP-V1 (#3942) | done; reviewed ready (added in 0.4.0, D-37) | b1ed158c9, 97296e180 |
| WP-V2 (#3943) | done, with review fixes and rework (added in 0.4.0, D-38) | be61d8051, c6752a13c, 7c16ef65b, 03e9744bf; 6fdb87ef4, 7be8a9ab7, b9603164f, 0db3a8e76, e1eeeee8a; 85acdf196, e425326a9 |
| WP-R1 (#3990) | done (added in 0.5.0); signal handles made invariant too (#4067) | db69e2f27, 76ed796d0, 258c2ba94, 7b573f7d9, ae56d4259, 785f4a87d; f4dc6adca |
| WP-R2 (#4029) | done (added in 0.5.0) | 85acdf196 |
| WP-R3 (#4030) | done (added in 0.5.0) | e425326a9, f2ece4f4b, 871b90bce |
| WP-V3 (#3909) | done (added in 0.4.0): event-free definitions compile; deviations recorded as the 0.6.2 rules (13); reviewed: rework in WP-R4 | c9bc82790, 838292dd8, 81cdafa7c |
| WP-L1 (#4246) | done (added in 0.9.0, D-70). Deviations: it adds a crate outside idea-ui, and the snapshot harness moves here from WP-U1; the check also compares Chromium pictures drawn by the web backend (Nicho, 2026-12-30). Prop docs of inline props weren't in the catalog, fixed in #4280 | 55d7c681c, a114fcf29, a58b3ad12, fc025512a |
| WP-L2 (#4290) | done (added in 0.10.0, D-76): FlowStepRow, MenuHeading, LiveMenuLabel. StateMessage, HelpHint and CrumbChevron stay Rust (gap rows). BottomInset moved after #4242 | 95f576531, 405db04ad |
| WP-U1 (#3887) | center, spacer, divider done. stack stays Rust (D-77); card waits for WP-Y2 | da4f381dc |
| WP-U2 (#3888) | spinner done (D-78). link done (D-87); avatar, tag and chip wait for WP-Y2 | da4f381dc |
| WP-K, WP-L, WP-U3, WP-U4 | not started; WP-U3 and WP-U4 have no component that can move today (10.2) | |
| WP-X1 (#4077) | done: regions, with deprecated slot names; reviewed ready | a4b4d7d81 |
| WP-X2 (#4078) | done: `Event<T>`, `handler!`, preview control and remote codec; reviewed: rework in WP-R5 | 26bc1580e, dd7c1062c, 2a39c83ea |
| WP-X4 (#4080) | done: declarative events, `#[declarative_fn]`, `DeclarativeFnEntry`; closes G-8 and G-12; adds `DeclarativeCallsEntry` (9.1); reviewed: rework in WP-R6 | 5f1a49f6d, 7ca9b2a76, 479ed573a, c448152c6 |
| WP-R4 (#4119) | done (added in 0.6.3): `#[component]` names the handles, each arm is emitted once (D-39's third rule) | 15f6910a7 |
| WP-R5 (#4126) | done (added in 0.6.3): a required event a bundle doesn't send fails the component; only the framework's `handler!` is read as one | 7d6106a04 |
| WP-R6 (#4120, #4121, #4122) | done (added in 0.6.3). Deviations: a choice or record list passed to a child is refused (`shared-type`), not shared, in two cases: two sheets each pick an arm with it (a `component_styles!` axis type can't convert to another), and the two sides' keys differ or are reordered; matching it and passing literals is the way round both | 4a9fbaf35, 4a02d20ae |
| WP-X3 (#4079) | done: `Slot<T>`, `Children`, `slot name(arg) { … }` fills; T-21 passes; a declarative body lowers only fills with no data | 5eb9dfa75 |
| WP-X5 to WP-X7, WP-X9, WP-X10 | added in 0.6.0 (12.2b); LumiTask #4081 to #4083, #4085, #4086; not started. WP-X6 is split into WP-X6a (#4372) and WP-X6b (#4082) (D-92) | |
| WP-X6a | split from WP-X6 in 0.18.0 (12.2b); LumiTask #4372; done 2026-12-31 in 83c2339a6 (T-36 passes); [reviewed](reviews/3868-live-project-stage.md). WP-R14 (#4393) is left | |
| WP-X12 | added in 0.18.0 (12.2e); LumiTask #4369; done 2026-12-31 in 67a716111 (T-31 passes); [reviewed](reviews/3868-live-project-stage.md) | |
| WP-X13 | added in 0.18.0 (12.2e); LumiTask #4370; done 2026-12-31 in 33c257130, 84c6fa4f6, 1d88e681c, 10d6235c8 and 0cf7246c7 (T-32 to T-34 pass); [reviewed](reviews/3868-live-project-stage.md), where T-35 was written and passes | |
| WP-X14 | added in 0.18.0 (12.2e); LumiTask #4371; not started. It waits for UI-15's design | |
| WP-X8a (#4084, #4317) | done 2026-12-30 | e27bf4973, ccb262120, c6833e31a, e18104c0b, 79fb5aa5b |
| WP-X8b (#4084) | split from WP-X8 in 0.12.0 (D-80); waits for WP-X5 | |
| WP-X8c (#4320) | done 2026-12-30; closes G-13. Beyond 9.7's list, `.tone(…)` on another theme's group is data too. Generating a theme that extends a Rust one writes its values out, and a design whose only theme is Rust, with no theme file, gets no token module. Past Owns: `design/{preview,host,fixture}` and `runtime/core`'s exports. Release together: runtime-shared, runtime-macros-declarative, runtime-macros-expand, runtime-macros, runtime-vocabulary, runtime-core, mcp-catalog, catalog-scan, design-model, design-source, design-codegen, design-mcp, design-preview, design-host, idea-theme, idea-ui-layout | a6e9db2d3 |
| WP-X11 (#4155) | done 2026-12-29 | 33976bb42 |
| WP-ST1 (#4149) | done | 5d7863884, 289da2dab |
| WP-ST2 (#4150) | done | ce51ce799 |
| WP-ST3 (#4151) | done. Deviations, agreed with the manager: `SelectOption` gained `icon` in idea-ui, so the icon search can draw each icon (past the WP's Owns). Also past Owns: the studio's `icons-lucide` takes `registry` (every icon name, a larger wasm) | 51d8d31e0, 98f36ecc7 |
| WP-ST4 (#4152) | done. Deviations, each agreed with the manager: the token set's entry in the project stream gains `groups` (its file order) and each listed image gains `modified`, so UI-10's order and UI-12's newest first can be served (both in design-mcp, past the WP's Owns); the drop zone says "Release to add" with no number, since a file drag carries no count (#4163); a value copies in UI-14's form, `<theme file> › <token> = <value> (<mode>)`, not UI-10's `brand › …`, and both Copy buttons copy the file's path | 9c8d38d7d, 66474fd5d |
| WP-R7 (#4188) | done (added in 0.7.2). Deviations, agreed with the manager: idea-ui's `Select` gains `leading_icon` and `SelectOption::rule_before` (an explicit divider, not an empty group name), and idea-ui-layout's `bare` Nav split drops its padding; "Light + dark" copies as `light and dark` (UI-14 didn't say) | d270643cd, cef12b752, 4793a7534, b5be0e58c |
| WP-R8 (#4193) | done (added in 0.7.2). The studio page holds the route and back stack and tells every frame; `design_preview`, with no page, navigates its own frame. Paper is the `color-background` token; a token set without it leaves the frame clear, and a design with no theme keeps the renderer's `#f7f8fb`. Browser checks are WP-R11's | c0de06dd4 |
| WP-R9 (#4189) | done (added in 0.7.2). The theme's entry carries `has_errors`, so the "{name} has errors" label needs no count; an image's Copy buttons sit under the whole row | d7d8ad369 |
| WP-R10 (#4190) | done (added in 0.7.2). A record type's fields keep their declared order (`PropType::Record` is an ordered map, a breaking change in design-model) and the upload carries `field_order`. Still open: a record written through a `design_edit` op loses its order (#4203) | 66a07537c, 3796d6f3c |
| WP-R11 (#4194) | done (added in 0.7.2): four Chromium tests on format 3 (redraw in place and the last good save; images with thumbnail and swatch positions; a link moves every frame, with the paper colour per mode; no footer overlap at 1440, 820, 700 and 390) | 068fcb6bf |
| WP-R12 (#4191) | done (added in 0.7.2). The project's own namespace is only `app`: `my_app::Card` is refused with "use app::Card" (breaking for design-mcp) | 873a5850c, 742038dba |
| Fixes after the studio rework (#4203, #4204, #4205, #4210) | done, outside the WPs. `design_edit` keeps the order of the objects it is sent (design-mcp turns on serde_json `preserve_order`, which also reaches idealyst-cli). Without `--project-host`, `design_generate` reads `#[declarative_fn]` number types from the project's `src/`; a function that is re-exported or written by a macro is missed and gets a float literal | 99526b1c8, 0f48b435d, ca9eeb62e, dcd673c6a |
| `styles` and an optional `test_id` in a declarative component (#4238, #4239) | done, outside the WPs (D-66 to D-68). Every generated component with sheets changes: regenerate. Codegen can't yet pass a component's own `test_id` on to another component's (a fixed prop counts as one only when a primitive reads it) | 488a2d325 |
| WP-ST5 (#4153) | added in 0.7.1; not started (after WP-X5) | |
| WP-ST6 (#4154) | added in 0.7.1; not started, not scheduled (D-62) | |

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
| WP-R1 (#3990) | Stored-value hardening, from WP-V1's review: a hot patch that changes a function-local type's layout must not reuse the old slab; `Stored<T>` made invariant; decoding a `Reactive` inside data must not take a new slot each time; a once-per-site debug warning and a lint for a `Reactive` made in an effect body (ownership stays as `signal()`'s); Android world-id reuse during thread teardown. **Done** (12.0) | `crates/runtime/world/`, `crates/runtime/vocabulary/src/remote/mod.rs`, the lint | M | WP-V1 | tests for the layout-changing hot patch, the `Stored` coercion, the decode slot counts and the warning |
| WP-R2 (#4029) | Live `icon` `data` swaps the glyph on macOS, iOS and Android, keeping colour, size and stroke progress (9.5, D-38). **Done** (85acdf196) | the three backends' icon and `newcore.rs` files, `coverage.toml`, `docs/primitives.md` | S | WP-V2 | T-17, the `icon` `data` row |
| WP-R3 (#4030) | Live a11y state that clears (Android `DISABLED`, iOS `isAccessibilityElement`) and T-17's missing read-backs. **Done** (e425326a9; tests f2ece4f4b, 871b90bce) | Android and iOS `a11y.rs`, the backends' live-setter tests | S–M | WP-V2 | T-17, the a11y rows |
| WP-R4 (#4119) | `ui!`'s type-directed `match` and `if let` stop moving locals out of an enclosing closure (9.2, D-39). Today both halves are emitted, and the live half's `move` closure makes any closure around the `ui!` take every local the arms name by value, for plain values too. **Done** (15f6910a7): `#[component]` passes `ui!` the names that are handles, and `__Scrut` is gone. Nested bare `match`/`if let` stop doubling the type-checking per level, and an unused binding in an arm warns again | `crates/runtime/macros-expand/src/ui.rs`, `__Scrut` in `crates/runtime/vocabulary/src/glue.rs`, their tests, `CHANGELOG.md` | M | WP-V3 | a regression test with #4119's four closure shapes; T-18 still passes; 12 nested levels check in time that isn't exponential |
| WP-R5 (#4126) | A `#[prop(required)]` event that a remote bundle doesn't send fails the component with the same error line as any other required prop (D-45, 5.13). `ui!`/`jsx!` take only the framework's `handler!` (D-46), not every macro of that name. `docs/remote-components.md` covers `Event`, whose shape differs from a callback's | the event parts of `crates/runtime/macros-expand/src/{inline_props,handler}.rs`, the decode in `crates/runtime/vocabulary/src/remote/`, `tests/remote_events.rs`, `docs/remote-components.md`, `CHANGELOG.md` | S | WP-X2 | `remote_events.rs` covers a missing required event, a missing optional one and a required one sent unset; an app's own `my::handler!` works in `ui!` |
| WP-R6 (#4120, #4121, #4122) | Generated modules compile where the check is clean, and the catalog resolves calls by import (D-46, D-49, G-12): one type for a record list or choice passed to a child's matching prop, or a refusal; integer arguments of a `#[declarative_fn]`; renamed imports and same-named functions. Also: a data prop named `on_*` gets a message that says so, and a native component's event with several arguments isn't read as one payload | `crates/design/codegen/src/v3/`, `crates/design/model/src/v3/check/`, `crates/design/fixture/`, `crates/mcp/catalog/src/declarative.rs`, `crates/mcp/catalog-scan/`, the function entry's emit | M | WP-X4 | the fixture passes a record list and a choice to a child and calls integer and float functions with literals and `integer` props; a catalog-scan test covers #4122's cases |
| WP-V3 (#3909) | Declarative components compile under D-36 to D-40, events excepted (WP-X4). The combinators on `Reactive` (D-39's table) and their lowering; the lowering's `is_none` arm removed; `ui!`'s type-directed `match` on a `Reactive<E>`, `if let Some(x)` on a `Reactive<Option<T>>` with an arm-scoped handle binding, and `Reactive` in the reactive `for` impls (9.2); per-axis setters on `SlotStyle` from `component_styles!` (on/off axes take a bool source); the refusal kinds `reactive_read` and `set_once_reactive` (7), the latter from a set-once table in `macros-declarative` tied to WP-V2's catalog flags by a test; codegen writing combinators and `#[prop(reactive)]` on list props (D-40); 9.2's Badge and Chip compiling. Nothing that passes or calls an event prop: D-45 and D-46 answer how, and WP-X2 and WP-X4 build it after this WP, since they change the same files | `crates/runtime/macros-declarative/`, `crates/runtime/macros-expand/src/{ui.rs,component_styles.rs}`, `crates/runtime/vocabulary/src/slot_style.rs`, the control-flow helpers in `crates/runtime/vocabulary/src/glue.rs` (`__SwitchOn`, `__IfLetArm`, the reactive `for` impls), the combinators beside `Reactive` (WP-V1's file), `crates/design/codegen/src/v3/`, `crates/design/fixture/`, `crates/mcp/catalog/` (reason kinds), `docs/reactivity.md` | M | WP-V1, WP-V2 | T-18; G-12 closed for event-free definitions: WP-H's ignored `generated_definition_modules_compile` runs (events excluded) and `design_generate check=true` passes on the demo's event-free definitions |
| WP-K | Demo project and library (10.1), acceptance tests | new `examples/design-demo-library/` | M | WP-E, WP-F, WP-H, WP-V3 and WP-X4 (for "the generated crate compiles") | T-1 to T-8 on the demo |
| WP-L | Docs (AGENTS.md §2): design README, the design guide, the idealyst-components skill on declarative components, `let` rules and the mapping (9.4), events and handlers included (5.13) | `crates/design/README.md`, `docs/design-live.md`, the design guide, `.claude/skills/idealyst-components/` | S–M | WP-K | an audit of the touched docs finds no format-2 instructions left |

**WP-V1 to WP-V3** (added in 0.4.0): about 8–11 working days for one
worker in order, plus review; V2 is most of it (every live setter on
every backend). All three are done (12.0).

**WP-R1 to WP-R3** (added in 0.5.0) are rework from the WP-V1 and
WP-V2 reviews. They are unrelated to WP-R (token sets).

**WP-R4 to WP-R6** (added in 0.6.3) are rework from the reviews of
WP-V3, WP-X1, WP-X2 and WP-X4. R4 and R5 come before the release that
ships those four.

**Total, phase 0 + phase 1:** about 50 working days single-threaded.
Two tracks run side by side after WP-B: the run-time track (R, C, D, E,
F, G) and the export track (I, Y, J, H), so with two implementers it is
roughly 6 weeks of calendar time.

### 12.2a Phase 1b: idea-ui migration and the gap list

Section 10.2 has the rule and the batches. WP-L1 lands first because
it adds the snapshot harness; WP-U1 to WP-U4 then own disjoint
component files and can run side by side. #4238 and #4239 (`styles` and
an optional `test_id`, D-66 and D-67) come before all four.

| WP | What | Owns | Size | Depends on | Done when |
|---|---|---|---|---|---|
| WP-S | idea-theme as data: its token set, theme (light and dark) and tone groups `intent` and `palette` (4.3, D-29), with `derive` formulas reproducing every Rust-computed shade, adding `over` for the soft hover and pressed fills (D-21); registered Rust tones install their tone tokens under both group names | `crates/ui/idea-theme/` (a data export module and the registry's install), new `crates/ui/idea-theme/design/` data files; may touch `crates/design/model/src/v3/derive.rs` to add `over` | M | WP-R, WP-D, WP-Y | T-11 |
| WP-T | The gap list (10.3): `idealyst catalog gaps --crate <name>` and `docs/declarative-gaps.md`, seeded with 10.3's rows and every "not attempted" component | new `crates/tools/cli/src/cmd/catalog_gaps.rs`, its registration in `cmd/mod.rs` and `main.rs`, new `docs/declarative-gaps.md` | S–M | WP-I | T-13 |
| WP-L1 (#4246) | Migrate seven idea-ui-layout components (10.2) and add the snapshot harness | those component files, new `crates/dev/ssr-snapshot/`, new `crates/ui/idea-ui-layout/tests/declarative_snapshots.rs` and its directory, new `crates/backend/web/src/declarative_pixel_tests.rs`, `scripts/wasm-test-headless.*` | S | WP-I, WP-J, WP-Y, WP-X11 | T-12 for each of the seven |
| WP-L2 (#4290) | Migrate the other Easy idea-ui-layout components (10.2) | `flow.rs`, `overlay/action_menu.rs`, their snapshots, the pixel states | S | WP-L1 | T-12 for each migrated component; gap rows for the rest |
| WP-U1 | Migrate the layout batch (10.2) | those component files, new `crates/ui/idea-ui/tests/declarative_snapshots.rs` and its directory | M | WP-L1, WP-S, #4238, #4239; WP-Y2 for `card` | T-12 for each migrated component; gap rows for the rest |
| WP-U2 | Migrate the display batch | those component files, their snapshot files | M | WP-L1, WP-0b, #3857, #4238, #4239; #4242 for `link`; WP-Y2 for `avatar`, `tag` and `chip`; `Adornment` as data for `tag` and `chip` | as WP-U1 |
| WP-U3 | Migrate the pressable-controls batch. Today: gap rows only | those component files, their snapshot files | S for the rows | WP-L1, #4238, #4239, WP-Y2 (`button`'s tone × variant), and a decision on `bind_to` and `Signal` props | as WP-U1 |
| WP-U4 | Migrate the overlay and text-entry batch. Today: gap rows only | those component files, their snapshot files | S for the rows | WP-L1, #3857, #4238, #4239 | as WP-U1 |

**Total:** about 15–18 working days. A component that fails the rule
costs little: its rewrite is dropped and a gap row is written.

### 12.2b Phase 1c: the contract, events and declarative files

Added in 0.6.0 for D-42 to D-49. Sized for a routine implementer (Claude
Sonnet) working from this spec, except WP-X10.

#### WP-X1: rename the region mechanism

- **Implements:** D-43 (the rename half), D-48, T-19
- **Owns:** `crates/runtime/vocabulary/src/slots.rs` (becomes
  `regions.rs`), its export in `glue.rs`,
  `crates/runtime/vocabulary/tests/slots.rs`,
  `docs/component-patterns.md` §8, `CHANGELOG.md`
- **Depends on:** none (names: D-50)
- **Size:** S
- **Done when:** the new names work; the old ones compile with a
  deprecation warning naming the new one; §8 says "region" throughout
- **Notes:** apps write `impl Slot for Marker {}`, so the old name must
  stay a trait they can implement. `#[deprecated]` does nothing on a
  `pub use`, so keep a real `#[deprecated] pub trait Slot: 'static {}`
  with `impl<T: Slot> Region for T {}`, and deprecated wrapper functions.
  The deprecated names go at the next major (D-50,
  D-51), and the change-log line says so.

#### WP-X2: `Event<T>` in Rust

- **Implements:** D-45, the `handler!` half of D-46, T-20; 5.13
- **Owns:** new `crates/runtime/vocabulary/src/event.rs`; the prop
  handling in `crates/runtime/macros-expand/src/{inline_props,props_attr,ui,jsx}.rs`; new `handler!` in `crates/runtime/macros/`; the
  `PropControl` and remote-codec impls for `Event`;
  `docs/component-patterns.md` §5
- **Depends on:** WP-V3 (same macro files)
- **Size:** M
- **Done when:** T-20; every binding in 5.13's table compiles; no
  existing callback prop needs an edit
- **Notes:** argument names are spelled `#[prop(args(x, y))]` beside the
  prop, never inside the type (D-57). `From<Rc<dyn Fn(T)>> for Option<Event<T>>` is illegal under
  the orphan rule, so `Event` holds its own unset state and its prop is
  never an `Option`. Follow `__ClosureSlot` and `__ViaHandler` for the
  autoref dispatch, and leave the primitives' `impl Fn` setters alone:
  changing them breaks closure inference. The wrap rule's `NOT_WRAPPED` list
  matches by spelled name, so skip `Event` only when it has a type
  argument.

#### WP-X3: `Slot<T>`, `Children` and slot fills

- **Implements:** D-43 (the type and syntax half), T-21; 5.14
- **Owns:** new `crates/runtime/vocabulary/src/slot.rs`; the
  `UiNode::Component` children parse in `crates/runtime/macros-parse/`
  and every match on it (`body.rs`, `ui.rs`, `ui_overlay.rs`,
  `describe.rs`, `split.rs`, `number.rs`); the overlay's descriptor if a
  fill needs one; `docs/component-patterns.md` §5
- **Depends on:** WP-X1, WP-X2
- **Size:** M
- **Done when:** T-21; a fill edits in place under hot reload, or falls
  back to a rebuild, never to a wrong tree
- **Notes:** `slot` is contextual (`slot` + identifier + `{` or `(`).
  Existing `Element` and builder-newtype props take the same syntax. The
  new type is exported at `idealyst::slot::Slot` only; it moves to the
  plain export when the deprecated trait goes at the next major (D-51).

#### WP-X4: declarative events and callable functions

- **Implements:** D-46, D-49 (the marker half), T-22; 5.2, 5.7, 5.13,
  9.2 to 9.4; closes G-8 and the rest of G-12
- **Owns:** `crates/runtime/macros-declarative/` (actions, props); the
  event parts of `crates/design/model/src/v3/`,
  `crates/design/live/src/v3/` and `crates/design/codegen/src/v3/`;
  `crates/design/fixture/`; new `#[declarative_fn]` in
  `crates/runtime/macros/`; `DeclarativeFnEntry` in `crates/mcp/catalog/`
  and `catalog-scan/`; design-mcp's scope wiring for it
- **Depends on:** WP-V3, WP-X2
- **Size:** L
- **Done when:** T-22; `generated_definition_modules_compile` runs with
  no event exclusion; the released format-3 files with `slot_fn` still
  load
- **Notes:** WP-K waits for this. An unmarked function is refused by a
  constant in the marker's module, as `DeclarativeChoice` refuses an enum
  (D-31), since a macro can't see the function's attributes. Functions run
  in the interpreter only from WP-X6b; here a `call` is noted. Value
  functions and the `call` expression are WP-X6b's (D-55). Reserve the
  state actions' spellings (`open.toggle()`, `query.set(payload)`,
  `{"toggle"}`, `{"set"}`): the lowering, `handler!` and the check refuse
  them with "needs declarative signals (pass 2)", never as an unknown
  function (D-56).

#### WP-X5: declarative slots that receive data

- **Implements:** the declarative half of D-43, T-23; 5.3, 5.5, 9.4
- **Owns:** the slot parts of the crates WP-X4 lists
- **Depends on:** WP-X3, WP-X4
- **Size:** M
- **Done when:** T-23
- **Notes:** the values of a fill are read as loop items are
  (`{"item"}`); reuse that scope instead of adding one. G-1's
  `flat_list` template is a separate task that follows this shape.

WP-X6 (#4082) is two packages since 0.18.0 (D-92). Native nodes don't need
slots with data, so their half doesn't wait for WP-X5.

#### WP-X6a: native nodes work inside a wrapper

- **Implements:** the first two points of 8.6's **Components** list; BR-8's
  second half, T-36
- **Owns:** `crates/runtime/vocabulary/src/previews.rs`, the preview emit in
  `crates/runtime/macros-expand/`, `crates/design/live/src/v3/native.rs`,
  `docs/design-live.md`
- **Depends on:** WP-X12 (same file). Not WP-X5
- **Size:** M
- **Done when:** T-36, natively and on wasm
- **Notes:**
  - *Payloads.* `HandlerResolver` gives an `Rc<dyn Fn()>`, and the handler
    impls in `previews.rs` are generic over arguments that are only
    `'static`, so they can't turn one into a value. The macro's preview emit
    knows each field's type: probe there for the payload's `PropControl`, as
    `__probe` does for props, and pass `&[ControlValue]` to the resolver. A
    payload type with no control passes nothing and is noted, as today.
    Changing `HandlerResolver` breaks its public type.
  - *Bound values.* `Fill::Bound` exists, but `Preview::new_state` returns
    `None` for a `Reactive` prop ("only follows"). It needs a state it can
    follow that is written from a `ControlValue`. Bound `Reactive` props then
    go in as fills, outside `native::build`'s `dyn_keyed`, and only
    `#[prop(static)]` ones still rebuild.
  - Drop the "passes no arguments here" note and the README's "The drawing
    passes none either way" with it.

#### WP-X6b: the runtime registry

- **Implements:** D-49, D-55, T-24; the rest of 8.6, the `call` expression of
  5.6, 9.2 and 9.4; closes G-14
- **Owns:** `crates/runtime/vocabulary/src/{previews.rs,remote/table.rs}`,
  the preview emit in `crates/runtime/macros-expand/`,
  `crates/design/live/src/v3/native.rs`, `docs/design-live.md`; for value
  functions, `#[declarative_fn]` in `crates/runtime/macros/`,
  `crates/runtime/macros-declarative/`, the expression parts of
  `crates/design/{model,live,codegen}/src/v3/`, `crates/design/fixture/`,
  `DeclarativeFnEntry` in `crates/mcp/catalog/` and `catalog-scan/`
- **Depends on:** WP-X4, WP-X5, WP-X6a
- **Size:** M
- **Done when:** T-24, natively and on wasm
- **Notes:** extend `PreviewFn`'s table; don't add a second registry. A
  crate that nothing in the app names isn't linked, so its entries are
  missing: that is the "falls back to a rebuild" case, never a crash.
  `Reactive::map` already exists; the lowering accepts it only with a
  marked function's path (9.2). Settle the several-argument spelling
  before building it. A slot that receives data reaches a native component
  here, not in WP-X6a.

#### WP-X7: the contract in the catalog, MCP and lint

- **Implements:** D-42 (classification), D-48 and D-52 (lints), T-25;
  5.12, 9.6
- **Owns:** a new `contract` module and `EventArgsEntry` in
  `crates/mcp/catalog/`, `describe`/`list` in the MCP server, new rules in
  `crates/tools/lint/`, their config keys and docs
- **Depends on:** WP-X2, WP-X3
- **Size:** M
- **Done when:** T-25
- **Notes:** `callback-prop`, `element-prop` and `event-name-prefix` are
  `warn` by default in every project, existing ones included, with no
  config needed (D-52). Nothing stops compiling, but the migration cost is
  real: crewforge-rs has about 926 callback props, each of which warns,
  and idea-ui's own callback and `Element` props warn too (10.2 keeps
  their types). So every message names the fix and what callers keep:

| Rule | The message says |
|---|---|
| `callback-prop` | declare `name: Event<T>` and call `name.emit(value)`; callers keep writing `on_<name> = …` |
| `element-prop` | declare `name: Slot` (`Slot<T>` when the builder takes data); callers may keep `name = …` or write `slot name { … }` |
| `event-name-prefix` | rename `on_x` to `x`; callers keep writing `on_x = …` |

  The rules and what they must not report:

| Rule | Reports | Leaves alone |
|---|---|---|
| `callback-prop` | a component parameter typed `Rc<dyn Fn(…)>` or `Handler<…>` that returns nothing: use `Event<T>` | functions that return a value (labels, filters, key outcomes); payloads that borrow |
| `element-prop` | a parameter typed `Element`, `Option<Element>` or `Rc<dyn Fn(…) -> Element>`: use `Slot` | `Vec<Element>` named `children`; newtypes |
| `event-name-prefix` | an `Event` parameter named `on_x` where `x` would do | when `x` is another parameter or a keyword; `#[props]` struct fields |
| `declarative-file` | an item outside 9.6's list in a file matched by `declarative = […]` | files not matched |

#### WP-X8a: `design-source`, reading `.rs` (#4084, #4317)

Split from WP-X8 by D-80 and built ahead of WP-X5.

- **Implements:** D-80, D-81, D-86, T-29; the reading half of 9.6; 8.6's "a
  library whose own components are declarative is drawn in full"; UI-2's
  dependency crates with S-9. Fixes #4317
- **Owns:** new `crates/design/source/`; `crates/mcp/catalog-scan/` (a scan
  that skips what it can't read, and the `cargo metadata` plan, moved from
  `crates/tools/cli/src/cmd/scan_plan.rs` so both use it);
  `crates/design/model/src/` (`vocab.rs`, the token rule in `v3/check.rs`);
  `crates/design/mcp/src/`; `crates/design/live/src/v3/`,
  `crates/design/preview/src/` (the upload's definitions, tokens and
  placeholders; the stock vocabulary's generator); component placement in
  `crates/design/codegen/src/v3/`; `crates/design/studio/src/` (UI-2's
  crate groups); `crates/design/README.md`
- **Depends on:** WP-X4. Not WP-X5: a component whose slot takes data is
  refused by the lowering today and stays native until then
- **Size:** L
- **Done when:** T-29
- **Not in it:** editing a `.rs` file (WP-X8b, WP-X9); studio rows for the
  project's own Rust components and the restyled placeholder (UI-13, WP-X9); reading a Rust
  theme's values (WP-X8c); patching a running app (WP-X10)
- **Notes:** `design_check`, `vocabulary`, `design_preview` and the live
  preview take the definitions; `Catalogued` gains them beside `natives`.
  A declarative component still placed with `"native": true` stays valid
  and draws through its compiled preview. The live preview watches the
  `.rs` files it read, workspace members and path dependencies only, since
  a registry crate doesn't change. `shared_types` looks definitions up by
  bare name: keep a library's out of it. `design_generate` writes a placed
  library component as its import with its props; a literal choice needs the
  prop's Rust type, which the reader has and the format doesn't keep.

#### WP-X8b: `design-source`, patching `.rs`

- **Implements:** D-47, T-26; the writing half of 9.6
- **Owns:** `crates/design/source/`; codegen's piece writers made public;
  spans in `crates/runtime/macros-parse/`
- **Depends on:** WP-X8a, WP-X5
- **Size:** M
- **Done when:** T-26
- **Notes:** `syn` needs `proc-macro2`'s `span-locations` for byte
  ranges, as macros-parse has. `UiNode::Component` has no end span today;
  add one. One op at a time; an op that isn't supported yet is refused by
  name.

#### WP-X8c: declarative themes

- **Implements:** D-85, T-30; 9.7; closes G-13
- **Owns:** `crates/runtime/macros-expand/src/tokens_derive.rs`, a new
  `theme.rs` beside it and its entry in `crates/runtime/macros/`; the
  formula arithmetic in `crates/runtime/shared/src/`, with
  `crates/design/model/src/v3/derive.rs` calling it; `Derived` and
  `derived!` in `crates/runtime/vocabulary/src/tokens.rs`;
  `crates/mcp/catalog/` and `crates/mcp/catalog-scan/` (the theme entry);
  `crates/design/source/`; theme names in `crates/design/model/src/v3/`
  and `crates/design/mcp/src/`; `crates/design/codegen/src/v3/tokens.rs`;
  `crates/ui/idea-theme/src/`, `crates/ui/idea-ui-layout/src/theme.rs`;
  `crates/design/README.md` and the design and theme guides
- **Depends on:** WP-X8a. Not WP-X5 or WP-X8b
- **Size:** L (3–4 days), one worker. It can stop after idea-theme reads
  from source and land codegen second
- **Done when:** T-30
- **Not in it:** editing a Rust theme from the studio or `design_edit`
  (WP-X9); retiring the JSON theme file (Q-19); the app file's Rust form
- **Notes:** additive for apps: `light_theme()`, `dark_theme()`,
  `IdeaThemeDefaults` and `LayoutTheme::standard()` keep their names and
  types, and an app's own constructors keep working unmarked. idea-theme's
  `intent_colors!` and `palette_colors!` become private fns, without the
  token name: `canonicalize_colors` already names a colour by its field.
  `#[theme]` also goes on an associated fn (`LayoutTheme::standard`).
  `catalog-scan` refuses `#[derive(Tokens)]` with `default` today because it
  can't evaluate the values; a `#[theme]` default is what it can. Once
  idea-theme reads from source, `design_data.rs` and `design/*.json` stay
  only as the comparison in T-30, and are then deleted with their tests.
  Themes go in the catalog as data from the macro, not by running the fn, so
  the compiled catalog and the reader agree.

#### WP-X9: design tools edit `.rs` components

- **Implements:** D-47 and D-53 in design-mcp, UI-13 (D-61), T-28
- **Owns:** `crates/design/mcp/src/` (project loading, get, edit, check,
  generate, the studio's file watcher), the design guide; for UI-13, the
  Rust rows in `crates/design/studio/src/`
- **Depends on:** WP-X8b; WP-ST2 and WP-ST3 for UI-13
- **Size:** L
- **Done when:** T-28; and UI-13, each by a test: one row per declarative
  component with a `path.rs::Name` identity, two of one name shown with
  their module; places as `path:line[:col]` with the lowering's refusal
  word for word; a file that stops parsing keeps its rows and last good
  drawing; hand-written Rust carries its tag under **Placed here**; a JSON
  definition left behind is listed, drawn and tagged "JSON", and the Rust
  one wins by name
- **Notes:** in a project with Rust, the `.rs` file is the source: get,
  edit, check and preview work on it, and no JSON definition is written
  beside it (D-53). JSON definitions stay only for projects with no Rust,
  where `design_generate` turns one into a `.rs` file once. Don't add new
  uses of the JSON source format (D-54); retiring it is not in this WP.
  No compiler runs on a save (UI-13). The native node box is WP-X12's: keep
  its text and look. WP-X13 also edits `crates/design/mcp/src/`, so the two
  don't run at once; WP-X13 goes first, since this one waits for WP-X8b.

#### WP-X10: definition patches in hot reload

- **Implements:** D-49 (the hot-reload half), T-27; 8.6
- **Owns:** `crates/dev/overlay/src/decide.rs`, the dev server's and
  client's new message, the override point in the component expansion,
  `docs/hot-reload.md`
- **Depends on:** WP-X6a, WP-X6b, WP-X8a, WP-X13 (its rule for what a save
  changes, 8.7)
- **Size:** L
- **Done when:** T-27
- **Notes:** decide "only declarative items changed" with API-1, not with a
  second rule. Once a mounted component can swap its compiled body for the
  interpreter's, give the project renderer the same patches: a declarative
  component that hand-written Rust places then updates too, which closes
  8.7's one known gap (BR-12). The only WP here that needs a strong model. Its first
  deliverable is a one-page design of the override point (how a mounted
  instance swaps its compiled body for the interpreter's, and what
  happens to its handles), reviewed by the manager before the rest. It
  changes no production build.

#### WP-X11: component namespaces

- **Implements:** D-63; 5.5's namespace rule
- **Owns:** the component-path lookups in
  `crates/design/model/src/{v3/check.rs,v3/shared.rs,vocab.rs}`,
  `crates/design/codegen/src/v3/`, `crates/design/live/src/v3/native.rs`,
  `crates/design/mcp/src/`, `crates/mcp/catalog/src/declarative.rs`,
  `crates/mcp/catalog-scan/`, and `list`/`vocabulary` in the MCP server
  and design-mcp
- **Depends on:** WP-R6
- **Size:** M
- **Done when:** tests named for each case: an `app::Card` that places
  `idea_ui::Card` isn't a recursive component; `component_named` picks the
  component by full path when two crates have the name; a path through a
  renamed dependency resolves under its new name, and the old name doesn't;
  a bare name finds only the project's component; a path that could mean two
  components is an error naming both (today `native::find` returns nothing
  and draws a placeholder); generated Rust places two crates' `Card`s in one
  component and compiles; `list` and `vocabulary` group by namespace
- **Notes:** known last-segment lookups: the cycle check in
  `v3/check.rs` (`reaches_self`, `path.rsplit("::")`) and `component_named`
  in `catalog/src/declarative.rs`. Also check `Vocabulary::record`
  (`vocab.rs`), the native tag in `codegen/src/v3/component.rs` and the
  crate fallback in `live/src/v3/native.rs`; search for more (`rsplit("::")`
  and `strip_prefix("app::")`). Labels for people (`host/src/{v3,render}.rs`)
  and "did you mean" suggestions may keep the short name. Build on WP-R6
  (#4122): `catalog-scan/src/imports.rs` already follows `use` items and
  re-exports, and records a handler's call as its resolved full path
  (`RESOLVED_CALL`). Don't redo call resolution; reuse that resolver for
  component paths, and add the step it lacks, from a crate's own name to
  the name the app's `Cargo.toml` gives it (`cargo metadata`'s `rename`).
  The studio has no component picker today and 5.15 adds none; whatever
  lists components to a person groups them by namespace.

**Total:** about 26 to 35 working days single-threaded (WP-X1 to WP-X10),
plus 2 or 3 for WP-X11, plus review.
**Why it can't be one smaller piece:** the parts have hard order. X4
needs X2's type, X5 needs X3 and X4, and tools and hot reload need all of
them. It can be cut, and each cut leaves something whole:
1. **First: X1, X2, X4** (7 to 9 days). Events compile, G-12 closes and
   WP-K can finish.
2. **Then X3, X5, X7** (6 to 9 days). The full contract, seen in the
   catalog and steered by lint.
3. **Then X6b, X8b, X9, X10**, with X8a done first (D-80) (13 to 17 days,
   X6a included). Tools edit `.rs` files, and saves reload without a
   compiler. X6b and X8b can run side by side. X6a waits for none of this
   and runs with 12.2e (D-92).

### 12.2c The studio (5.15)

Added in 0.7.1 for D-58 to D-62. Sized for a routine implementer (Claude
Sonnet) working from this spec. ST1 first, then ST2; ST3 and ST4 can then
run side by side; ST5 waits for WP-X5. UI-13 is WP-X9's (12.2b). The bug
numbers below are the list in LumiTask #4147; its bug 12 (format-3 files
outside `design/` are listed but don't open) isn't covered by the design
and stays there. Each fix lands with a regression test named after the
bug, or a note on #4147 that a fresh build no longer shows it. The
design-mcp gaps in #4148 are separate and nothing here depends on them.

For every studio WP: the words are fields of `DesignLabels` or
`AssetsLabels` (5.15's rules); controls come from idea-ui and
idea-ui-layout; `crates/design/README.md`'s live preview section is
updated; **Done when** includes the crate's tests and
`cargo check -p design-studio --target wasm32-unknown-unknown`. The
Chromium tests in `mcp/src/live.rs` and `preview/tests/stock.rs` are the
reviewer's, but a WP that renames a label they press updates them.

**Total:** about 10 to 14 working days single-threaded (WP-ST1 to WP-ST5),
plus review and WP-X9's UI-13 part. It can't be much smaller: the design
replaces the studio's frame and adds a settings pane, two new pages and
eight kinds of data. It can be cut after ST2, leaving a whole studio with
today's props harness in the new pane.

#### WP-ST1: studio data from the server and renderer

- **Implements:** S-1, S-2, S-3, S-4, S-5 (events only), S-6, S-7, S-8;
  D-61
- **Owns:** `crates/design/mcp/src/{live.rs,format3.rs}`,
  `crates/design/preview/src/{v3.rs,v3/,web.rs}`,
  `crates/design/live/src/v3/{mod.rs,expr.rs}`; may touch
  `crates/design/studio/src/{logic.rs,bridge.rs}` only so today's studio
  keeps working
- **Depends on:** none (WP-F and WP-X4 are done)
- **Size:** L
- **Done when:** one host test per item. S-1: a list entry carries `name`,
  `format`, `errors` and `revision`, and `revision` changes on a save. S-2:
  token and theme files are listed with their own problems. S-3: an upload
  gives every offered theme's values per mode, a derived value's formula
  and the theme that set each. S-4: a warning and an error arrive as two
  records with `severity`, `rule`, `file`, `node` or `line`/`col`, and
  `message`. S-5: `control` with `{"events": {name: false}}` leaves that
  event unset (Badge's remove button appears when it is bound). S-6: a
  frame says whether its root drew visible content. S-7: a call the
  interpreter can't make reaches the page each time it runs. S-8: a
  component is drawn in a 24 px seat in the studio and not in
  `design_preview`
- **Notes:** add fields and events; don't change the shape of what the
  current studio reads until ST2 lands. `list_models` and `model_kind`
  list only screens, components and apps: listing themes and token sets
  must not make today's Follow edits open one (`logic.rs`'s `follow`).
  `format3::report` already has `Diagnostic`s before it joins them into
  text; send those for S-4 and keep the text. Theme values resolve with
  `design_model::v3::resolve`, not a second implementation. Controls go
  through `Frame::control`/`apply`. Interpreter `note()` drops repeats, so
  S-7 needs its own callback on `Host`, beside `on_emit`. WP-X6b also
  edits `live/src/v3/`: don't run the two at once.

#### WP-ST2: studio frame, file list, stage, footer and Follow edits

- **Implements:** UI-1, UI-2, UI-3, UI-4, UI-5, UI-6, UI-14; D-58; 5.15's
  rules and what is kept in the browser
- **Owns:** `crates/design/studio/src/`
- **Depends on:** WP-ST1
- **Size:** L
- **Done when:** host tests (`shell/layout_tests.rs`,
  `shell/route_tests.rs`, unit tests in `logic.rs`) cover: the three panes
  at desktop, tablet and phone widths, with a way back to the files on a
  phone; the footer wrapping with nothing cut off at 820 and 390; the row
  marks in their order; every UI-4 state; a hash naming a missing, theme or
  token file opening no other file; the mode `Select`'s options for a theme
  with one scheme, both, and a named mode; Follow edits holding still while
  a settings control has focus or a frame was used in the last 5 s, and
  **Go back** turning it off; width, panes and Follow edits read back from
  storage, and defaults when storage refuses
- **#4147:** fixes 1 (footer clips), 2 (no way back on a phone), 3
  (waiting text behind "Not drawn"), 4 (errors and warnings in one banner,
  with S-4), 7's mode half (the mode switch reads the picked theme), 8 (a
  URL jumping to the first app), 9 (format 1 or 2 advice and mark) and 11
  (the row's dot, the props panel under the file list, the footer rule)
- **Notes:** `SplitView` (`idea-ui-layout`) has the `Nav` and `Inspector`
  modes and `InspectorPhone::Swap`. Move today's props list and event log
  (`design3.rs`) into the new settings pane unchanged; WP-ST3 rebuilds
  them. Put the settings pane in its own module and the theme page in
  another, wired here, so ST3 and ST4 touch disjoint files. `Mode` and
  `widths` in `logic.rs` hold today's "Both"; "Both" means both widths from
  now on. **Copy for your agent** is one component here, used by ST3 and
  ST4.

#### WP-ST3: studio settings pane, props, events and event log

- **Implements:** UI-7, UI-8 (events), UI-9; D-59, D-60
- **Owns:** `crates/design/studio/src/{design3.rs,` the settings pane
  module WP-ST2 made`}`, the harness parts of `logic.rs`
- **Depends on:** WP-ST2
- **Size:** M
- **Done when:** host tests cover: a control per row of UI-7's type table;
  sample values by the rules of UI-7, a set value winning and samples left
  out of the copied reference; **Reset all**; an `updates` prop showing
  "Follows {event}"; an invalid number keeping the last good value; the
  events section binding and unbinding; the log's lines, repeat count,
  "not run here" and 100-line cap
- **#4147:** fixes 5 (empty defaults draw blank), 6 (root events always
  unset, with S-5), 7's tone half (tone choices from the picked theme, with
  S-3) and 10 (bool and choice docs dropped)
- **Notes:** `HarnessProp`, `PropsList`, `PropRow` and `EventLog` in
  `design3.rs` are what this grows from; values travel as
  `{"props": …}` controls and uploads are re-requested with them
  (`rerequest`). Build no slot controls (WP-ST5).

#### WP-ST4: studio Theme tab, theme and token pages, Images

- **Implements:** UI-10, UI-11, UI-12
- **Owns:** `crates/design/studio/src/{assets.rs,` the theme module WP-ST2
  made`}` and new files beside them
- **Depends on:** WP-ST2
- **Size:** M
- **Done when:** host tests cover: a sample and value per row of UI-10's
  kind table; the changed-value dot; tone groups; the token set page's "Not
  set in {theme}"; the Images list's order and "Used by" lines, the filter
  over 20, and each refusal reason in UI-12's table
- **#4147:** none
- **Notes:** values come from S-3, never resolved again in the page.
  Upload, token and drop handling already work in `assets.rs`; restyle
  them.

#### WP-ST5: studio slot placeholders

- **Implements:** UI-8 (slots), S-5 (slot fills); D-60
- **Owns:** the slot parts of `crates/design/preview/src/v3.rs`,
  `crates/design/live/src/v3/` and the settings pane in
  `crates/design/studio/src/`
- **Depends on:** WP-ST1, WP-ST3, WP-X5
- **Size:** S
- **Done when:** a host test fills a plain slot and one that takes data
  with the placeholder (`row · Name 1`), and empties an optional one; the
  Slots section shows the states of UI-8
- **#4147:** none
- **Notes:** `control` takes `{"slots": {name: "empty" | "placeholder"}}`.
  The placeholder uses the studio's fixed greys, never the design's theme.

#### WP-R7 to WP-R12: rework from the studio review

Added in 0.7.2, from the review of WP-ST1 to WP-ST4 and WP-X11 (verdict:
ready after rework). Finding numbers are the review's. R7, R9, R10 and
R12 own separate files and ran side by side; R8 follows R7; R11 goes last.

- **WP-R7** Studio frame, files and footer (M, #4188). Findings 4, 5, 7,
  11, 12, 16, 17, 19 (files and footer). UI-1, 2, 4, 5, 6, 14. Owns
  `studio/src/{files,footer,shell,settings,logic}.rs`. Done when: tests
  type three letters in the filter keeping focus, press Down after
  clicking a row, open a good file after a renderer error, copy an app's
  own name, and find no footer control overlapping another at 1440, 820,
  700 and 390.
- **WP-R8** A link moves every frame (S, #4193). Finding 6. UI-3, with
  D-65's paper. Owns `preview/src/{v3,web}.rs` and the page side of
  `studio/src/shell.rs`. Done when: a host test follows a link in one
  frame and finds the other frame and the route picker on the new screen,
  `back` included, and the paper matches the theme's page colour in
  light, dark and high-contrast modes.
- **WP-R9** Theme page and image thumbnails (M, #4189). Findings 2, 3, 8,
  13, 14, 19 (theme). UI-10, 11, 12. Owns
  `studio/src/{assets,theme_page,theme_data}.rs`. Done when: a thumbnail
  and an alpha swatch lie inside their row; `full` reads "full" with a
  round sample; "Not set in night" shows from an entry with errors; the
  alert has a line per error and **Open**.
- **WP-R10** Event log and record fields (S, #4190). Findings 10, 18, and
  D-64. UI-7, 9. Owns `studio/src/design3.rs`. Done when: the empty log's
  text lies inside the window at 1440x900 and 390x844, fields keep their
  declared order, and an empty `label` default draws a sample.
- **WP-R11** Chromium tests on format 3 (M, #4194). Finding 15. Owns the
  tests in `mcp/src/browser.rs`. Done when: both tests pass with
  `--ignored` against packaged assets, and one also checks finding 2's
  thumbnail position and finding 4's overlap.
- **WP-R12** One namespace for the project (S, #4191). Findings 9, 20.
  D-63. Owns `mcp/src/{format3,service}.rs`, `live/src/v3/native.rs`,
  `cli/src/cmd/scan_plan.rs`. Done when: `my_app::Card` is refused with
  "use app::Card", and list and vocabulary show the project once.

#### WP-ST6: point at a node and copy its reference

Not started and not scheduled (D-62).

- **Implements:** D-62. 5.15 has no UI item for it; a spec revision writes
  one before the WP starts
- **Owns:** to be set by that revision (the renderer and an overlay on the
  frames)
- **Depends on:** WP-X9, WP-ST2
- **Size:** M
- **Done when:** set by that revision
- **Notes:** every node's test id is its model id (`studio/src/lib.rs`).
  Node ids in Rust files come from position (9.6), so it follows WP-X9.

### 12.2d Removing formats 1 and 2 (11.3)

Added in 0.8.0 for D-69. One work package for one routine implementer
(Claude Sonnet) in one session; a strong model reviews it. Whole change:
about 7 hours of worker time plus review. It is one WP because the moves
and the deletions touch the same files and a split would rebuild the
same crates twice. Nothing here needs a compatibility window: format 1
and 2 were a prototype, the tools already refuse both, and no project
outside the repo has format-2 files (D-5, D-69).

#### WP-Z: remove formats 1 and 2 (#4278)

- **Implements:** 11.3, D-69, G-15 (recorded); closes #4147's bug 12.
- **Owns:** `crates/design/{model,codegen,rules,host,live,preview,mcp,fixture}/`
  (the format-2 parts named below), `crates/design/live/web/` (deleted),
  `crates/design/README.md`, `crates/design/mcp/Cargo.toml`, the
  workspace `Cargo.toml` (members and `[workspace.dependencies]`). May touch
  `crates/ui/idea-theme/tests/theme_data.rs` and
  `crates/runtime/macros-declarative/src/{tests.rs,sheet/tests.rs}` only
  to update a `Severity` import path, and `crates/tools/cli/src/cmd/design.rs`
  only if `Vocabulary`'s shape changes.
- **Depends on:** nothing.
- **Size:** L.
- **Done when:** no `"format": 1` or `"format": 2` file is left in the
  repo; `cargo test -p design-model -p design-codegen -p design-host
  -p design-live -p design-preview -p design-mcp -p design-fixture
  -p design-studio --no-fail-fast` passes, along with the crates in the
  "may touch" list; `cargo build -p idealyst-cli`; the ported tests below
  exist and pass; the studio's file list shows only files under
  `design/`, with a regression test.

**1. Move what format 3 borrows, first.** Format 3 uses these items from
format-2 modules. Keep them, in a module of their own or trimmed in
place, and keep the public paths other crates use working (a re-export
is fine):
- `Diagnostic`, `Severity`, `has_errors` (`model/src/check.rs`; used by
  `v3/check.rs:22`, `v3/theme.rs:41`, `preview/src/v3.rs:161`,
  `live/src/v3/mod.rs:160`, `live/src/v3/pages.rs:105`,
  `host/src/v3.rs:139`, idea-theme's `theme_data.rs:21` as
  `design_model::check::Severity`, macros-declarative's tests as
  `design_model::Severity`).
- `KIT`, `MAX_BYTES`, `MAX_NODES`, `MAX_DEPTH` (`model/src/stock.rs`;
  used by `v3/check.rs:23`, `live/src/lib.rs:56`, `mcp/src/service.rs:378,411`,
  `mcp/src/live.rs:658,701`, `mcp/src/browser.rs:39-48`,
  `preview/src/main.rs`). `preview/package.sh:8` reads `KIT` out of
  `stock.rs` by text: point it at the new home.
  `regression_4160_kit_matches_the_ui_release` (`preview/tests/stock.rs:97`)
  stays, moved if its file goes.
- `Navigator` and `Route` (`model/src/app.rs`; `v3/app.rs:24`
  re-exports `Navigator`; `host/src/site.rs:159-176` builds
  `app::Route`s for `export_site_v3`: give that loop its own route type).
- `snake_case` (`model/src/model.rs:374`; `mcp/src/format3.rs:885`,
  `mcp/src/service.rs:598`).
- `Vocabulary` and `FnSpec` (`model/src/vocab.rs`). Format 3 reads
  `project`, `components[].{path, fields[].name, fields[].type_name}`,
  `functions` and the icon list (`mcp/src/format3.rs:141-165`,
  `service.rs:369-395,530,855,1166,1384`, `live.rs:490`). Keep
  `host/src/{vocabulary,exports}.rs`, the host's `vocabulary` op and
  `preview/src/main.rs`, which build it. Drop what only format 2 reads
  (the `Tier::Kit` gating, `outside_kit`, token, slot and style specs)
  only where nothing above reads it.
- `host/src/render.rs`'s `RenderRequest`, `Rendered`, `OutlineEntry`,
  `RenderError`, `rendered_text`, used by `host/src/v3.rs:39`. Drop the
  format-2 `state: BTreeMap<String, design_model::Value>` field and
  `ThemeChoice::Probe`; the format-3 path only refuses them
  (`host/src/v3.rs:212-217`).

**2. Delete.**
- Model: `lower.rs`, `migrate.rs`, `ops.rs`, `scaffold.rs`, `spell.rs`,
  `value.rs`, and the rest of `model.rs`, `check.rs`, `stock.rs`,
  `app.rs` once step 1 is done.
- Codegen: the non-v3 `lib.rs` (`generate`, `FRAME`), `app.rs`, `frame.rs`,
  and the `FRAME` `build.rs` steps in `host/` and `preview/`.
- `crates/design/rules/` (never called by the tools), and the unused
  `design-rules` and `lint` dependencies in `mcp/Cargo.toml`.
- Host: `probe.rs`, `spell.rs`, `server_fns.rs`, the format-2 functions
  in `render.rs` (`render`, `render_route`, `ssr`, `culprit`), `site.rs`'s
  `StillScreens`, and the protocol ops `Render{model, frame}`, `Probe`,
  `Spell`, `ExportSite` (`protocol.rs:129-141`).
- Live: `DesignView`, `Palette`, `walk.rs`, `state.rs`, and the whole
  `crates/design/live/web/` crate.
- Preview: the format-2 half of `web.rs` (everything but `load_v3`'s
  path at `:196`).
- MCP: `design_preview`'s format-2 branch (`service.rs:1064-1143`),
  `stock_source`, `app()`, `screens()`, `load()` (`:417-465`),
  `snapshot`'s format-2 branch (`live.rs:450-465`), `starters.rs`,
  `project.rs::theme_install_gap`, the `try_legacy` flag and
  `theme=probe` (and their words in the tool descriptions and server
  instructions).
- Fixture: the 34 JSON files in `fixture/design/`, `src/{brand,charts,
  directory,fixed_tile,tiles}.rs` and `src/design/`, the `server` feature
  and the `design-rules` and `design-host` dev-dependencies. `src/action.rs`
  and `src/actions.rs` stay: format 3's `v3/src/design/row.rs` uses them.
- Tests that cover only format 2: `fixture/tests/{apps,primitives,proof,
  recipes,records,resources,server,input,invite,retry}.rs`,
  `model/tests/check.rs`, `rules/tests/rules.rs`, `host/tests/settings.rs`,
  `host/tests/fixtures/settings_kit.screen.json`, `live/tests/{live,gpu}.rs`,
  `preview/tests/stock.rs` (but its 4160 test, above), the format-2
  in-crate tests of the files deleted above, and `browser.rs`'s
  `web_upload_and_actions`.
- The studio keeps its "Format 1/2" refusal mark and its tests
  (`studio/src/logic.rs`, `shell/layout_tests.rs`): a person may still open
  an old file.

**3. Port before deleting.** These test behaviour that isn't format 2,
using format-2 data. Rewrite them on a format-3 screen and a replacement
for `live/web/tests/settings.vocabulary.json` (a small vocabulary fixture
under `mcp/tests/` or inline):
- `mcp/src/live.rs`: `serve_pushes_a_revision_when_the_screen_file_changes`,
  `serve_assembles_an_app_from_its_route_screens`,
  `serve_reports_bad_json_as_a_problem_and_keeps_serving`,
  `serve_refuses_paths_outside_the_project_and_foreign_hosts`,
  `s1_a_list_entry_carries_name_format_errors_and_revision` (keep a
  format-2 file in its temp project so the refusal mark stays covered),
  `project_stream_lists_designs_and_names_the_file_just_written`,
  `upload_with_the_token_stores_the_image_and_reports_it`,
  `upload_and_serving_stay_inside_assets`.
- `mcp/tests/design_stdio.rs:222`
  (`regression_broken_cargo_still_completes_the_handshake`): repoint it
  at a format-3 file.
- `fixture/tests/site.rs`'s cases (lang, title escaping, an interrupted
  export, a missing screen, the relative-folder refusal, 20 pages in under
  5 s) move to `export_site_v3` in `host/src/site.rs`'s tests.

**4. The studio's file list reads `design/` only.** `json_files`
(`mcp/src/live.rs:681`) walks the whole project, so files outside
`design/` (the old fixtures, any `.screen.json` in a crate) are listed
beside the project's own, while every tool reads only `design/`
(`format3.rs`'s `walk`). List from `design/` as the tools do. Regression
test: `regression_studio_lists_only_design_dir`, with a
`.screen.json` outside `design/` that must not be listed.

**Notes.**
- Published crates change their API: `design-model`, `design-codegen`,
  `design-host`, `design-live`, `design-preview` and `design-mcp` take a
  major bump at the next release, and `design-rules` and `design-live-web`
  are no longer published. Record that in the report; don't bump versions.
- `runtime-core`'s `design-live` feature and `previews::{Control,
  ControlValue}` are the runtime preview registry, used by format 3's
  native placements (`live/src/v3/native.rs:22`). They stay. Only
  `previews::set_icon_choices` loses its one caller (`web.rs:190`); leave
  it, and note in the report that stock frames give an icon-choice
  control no choices.
- `crates/tools/cli`'s `idealyst design vocabulary` returns a
  `Vocabulary`; keep it building.
- Update `crates/design/README.md` and the `design_preview` description
  (`service.rs:1059`), which still offers `theme=probe`.
- Delete in the order 1, 3, 2, 4, building after each, so a missing
  shared item shows up as a compile error, not a deleted test.

#### WP-R13: rework from the WP-Z review (#4300)

Added in 0.9.1. Finding numbers are [the review's](reviews/3868-wp-z.md).
It must land before the next design-mcp release.

- **Implements:** D-69, D-74, D-75. Fixes findings 1 to 5.
- **Owns:** `crates/design/preview/{src/web.rs,package.sh,stage.py}`,
  `crates/design/mcp/src/{live,browser,lib}.rs`, the doc comment in
  `crates/design/studio/src/lib.rs`, `CHANGELOG.md`,
  `.claude/skills/release/SKILL.md`, and the dead links in
  `docs/proposals/design-mcp.md`. If finding 3 turns out to be the menu
  dropping a press, stop and report it: that fix is outside this WP.
- **Depends on:** nothing.
- **Size:** S.
- **What:**
  - Name `idea_ui` and `idea_ui_layout` in `web.rs`, as design-host's
    `lib.rs` does.
  - Make packaging fail when `vocabulary.json` lists a component whose
    preview the renderer's wasm doesn't export, naming it.
  - Test the live server with an existing `"format": 3` file outside the
    project; the answer must be the refusal and nothing from the file.
  - Make the mode test independent of the machine's colour scheme (emulate
    light), and wait for the mode select to read the picked mode.
  - Write the CHANGELOG entry: the removed APIs by crate with their major
    bumps, the `design/`-only file list and the path fix.
  - Correct finding 5's references.
- **Done when:** `cargo test -p design-mcp -p design-preview` passes; the
  new path test fails with the refusal in `snapshot` taken out;
  `package.sh` succeeds, and fails with the `idea_ui_layout` line taken
  out; on that package `cargo test -p design-mcp -- --ignored` passes once,
  including a check that a native `idea_ui_layout` component draws its text
  and no placeholder.

### 12.2e The project's own components in the studio (8.7)

Added in 0.18.0 for D-89 to D-95 (#4364).

**Order.** WP-X12 comes first and stands alone. After it, WP-X13 and WP-X6a
(12.2b) can run side by side, since they own different files. WP-X14 waits
for WP-X13 and for UI-15's design. None of them waits for WP-X5, WP-X6b,
WP-X9 or WP-X10. One worker can take WP-X12 and WP-X13 in one session and
keep the warm build.

| | Needs | Gives |
|---|---|---|
| WP-X5 | nothing here | nothing here |
| WP-X6a | WP-X12 | events with values, and state kept, in both renderers |
| WP-X6b | WP-X5, WP-X6a | marked functions run in the project renderer, which links them; UI-9's "not run here" goes for those |
| WP-X9 | WP-X8b, and WP-X13 merged (same crate) | wrappers edited as `.rs` files; still no compile, by BR-11 |
| WP-X10 | WP-X6a, WP-X6b, WP-X13 | uses API-1 to decide a save; closes the old-copy gap |

**Total:** one S, one L and one M, plus review, and WP-X6a's M, which was
part of WP-X6's L. It can't be much smaller: the build, its triggers and the
page's states only make sense together. It can be cut after WP-X12 (the box
and the list) and after WP-X13 (everything works, with plain states).

#### WP-X12: the native node box and catalog

- **Implements:** BR-9, BR-10, API-3, API-6, S-10, D-91, T-31; UC-5, UC-6
  (through `vocabulary`), UI-13's box; API-5's `renderer` event in its first
  form, `state` `"none"` with `natives` (S-10)
- **Owns:** `crates/design/live/src/v3/{native.rs,mod.rs}` (`Host`'s new
  fields), `by_namespace` in `crates/design/mcp/src/rust.rs` and its caller
  in `service.rs`, the `/live/project` event in `mcp/src/live.rs`,
  `docs/design-live.md`, `crates/design/README.md`; the tests in
  `preview/src/v3/tests.rs` and `crates/design/host/`
- **Depends on:** none
- **Size:** S. Small enough to land and release before the rest
- **Done when:** T-31
- **Notes:**
  - The box is one function in `native.rs`, replacing the `ui! { view { text
    { label } } }` there. Its look is UI-13's: dashed, 1 px, radius 6, in
    fixed greys that read on light and dark, the path in mono over the
    sentence. It is at least 70 high, or the node's own width and height
    props. The text wraps, and its accessible name is both lines.
  - Keep the note, for `--project-host`'s output.
  - The check refuses an ambiguous path and the project's own crate name
    before anything draws, so the box needs no wording for them.
  - The stock catalog is `vocabulary.json`'s components. `stage.py` already
    fails a release whose renderer lacks one. A host's is its `vocabulary`
    op's. Give the paths as a placement spells them (D-63).
  - `live.rs`'s test for idea-ui-layout looks for `⟨`: look for the new
    sentence instead.

#### WP-X13: the project renderer

- **Implements:** BR-8 (in the studio), BR-11 to BR-15, API-1, API-2, API-4,
  API-5 (extending the `renderer` event WP-X12 sends), S-11, D-89, D-90,
  D-93, D-94, T-32 to T-35; UC-1 to UC-4, UC-7, UC-8
- **Owns:** new `crates/runtime/macros-parse/src/compiled_text.rs`;
  `crates/design/source/src/`; new `crates/design/mcp/src/renderer.rs`;
  `mcp/src/{project.rs,host.rs,live.rs,service.rs,rust.rs}`; new
  `crates/design/mcp/page/` (`frame.js`, moved from `preview/`, and
  `render-head.html`, the page head both renderers have);
  `crates/design/preview/` (`web.rs`, `lib.rs`, `v3.rs`, `stage.py`,
  `Cargo.toml`); the protocol number in `crates/design/model/src/stock.rs`;
  `crates/design/live/src/v3/{mod.rs,native.rs}` for `Host::on_native`;
  `crates/mcp/catalog-scan/src/plan.rs`; `crates/design/README.md`. May touch
  `crates/design/studio/src/` (`logic.rs`, `bridge.rs`, `shell.rs`,
  `stage.rs`, `labels.rs`, `assets.rs`, new `project_renderer.rs`) to load
  frames from the address the server gives, with plain text for the states
  and one plain button, which WP-X14 replaces
- **Depends on:** WP-X12
- **Size:** L
- **Done when:** T-32, T-33 and T-34. T-35 is the reviewer's
- **Notes:**
  - *First,* before the rest: build one project renderer by hand for a small
    project and record the first build's time and disk, a rebuild after a
    one-line change, and the module's size, in this section. Tell the manager
    if the first build passes 10 minutes or the directory 5 GB.
  - *Then* API-1 and the host's trigger. They stand alone and can be one
    commit. Reuse `shape.rs`'s and `additive.rs`'s token helpers. A
    `component_styles!`'s generated names come from the expansion
    `catalog_scan::read` already runs.
  - In `--project-host` mode the catalog comes from the compiled host, which
    a wrapper edit no longer refreshes. `Catalogued::with_source` already
    lays the source over it: test that a prop added to a wrapper checks.
  - Don't stop a running build when a newer save lands. Let it end, then
    build again if the digest moved, as the dev loop does: killing cargo can
    leave rustc running.
  - Compute the digest before the build and store it with the result. For a
    node the catalog lacks although the source has it, ask for one build per
    digest, never more (UC-5).
  - "While an open studio page shows a design that needs it" is an open
    `/live/events` stream whose last upload says `"renderer": "project"`.
  - The generated crate sits in the project's target directory, so cargo
    finds a `.cargo/config.toml` only above that. Copy the project's own
    when it isn't, or a registry framework doesn't resolve
    (`cargo_in`'s doc, `project.rs`). Copy `Cargo.lock` whenever the
    project's is newer, for the host too.
  - `render.html`'s policy and error hooks are written by `stage.py`. Put
    that text in one file both it and `renderer.rs` insert, so the two pages
    can't drift (BR-15). Read the catalog from the module's exports, as
    `stage.py`'s `exports` does.
  - Drop `publish = false` from design-preview and check that it packages.
    The release itself is Nicho's.
  - A project with no web target in `[package.metadata.idealyst.app]` still
    builds if its code compiles for wasm. Try it, and show the compiler's
    errors if not.
  - Builds of the framework in tests are too slow: test the lifecycle with a
    stand-in for the `idealyst` command.

#### WP-X14: the project's components in the studio's page

- **Implements:** UI-15; UC-1, UC-3, UC-4, UC-6 and UC-8 on screen
- **Owns:** `crates/design/studio/src/`; `crates/design/README.md`'s live
  preview section
- **Depends on:** WP-X13; UI-15 designed and approved
- **Size:** M
- **Done when:** a host test for each state UI-15 lists, and
  `cargo check -p design-studio --target wasm32-unknown-unknown`
- **Notes:** keep the old frames until the new ones report ready, then swap
  them, sending the same props, route, theme and mode. All words are fields
  of `DesignLabels`. WP-ST5 and WP-X9 edit the same crate: don't run them at
  once.

#### WP-R14: rework from the review of WP-X6a, WP-X12 and WP-X13 (#4393)

Added in 0.18.3. The finding is number 5 of
[the review](reviews/3868-live-project-stage.md). It doesn't hold back the
release.

- **Implements:** UC-2, for a node added above a hand-written component.
- **Owns:** `crates/design/live/src/v3/{mod.rs,build.rs}` and
  `crates/design/live/tests/native_wrapper.rs`; or, if the ids are made
  stable at their source, `crates/runtime/macros-declarative/src/body.rs`.
- **Depends on:** nothing. WP-X9 and WP-X10 read the same ids: don't run it
  beside them.
- **Size:** S.
- **What:** a Rust body's node ids are `n0`, `n1` and so on, counted from the
  top. Adding a node above a component moves every later id, so the component
  is taken for another and loses its state. Match a new revision's nodes to
  the last one's before drawing it: the same component or primitive in the
  same list, in order, longest common run first. Keep the ids the check and
  the studio's messages show as they are.
- **Done when:** a test places a text above a counter that shows 1, saves,
  and still reads 1, on the host and in headless wasm; T-35 has the same
  step; moving a node between two lists still rebuilds it.

### 12.3 Pass 2: declarative signals (separate, after phase 1)

| WP | What | Size |
|---|---|---|
| WP-M | `state` and `derived` in the format and check; set, toggle and list actions, joining 5.13's handler list, under the spellings reserved now (D-56) | M |
| WP-N | The expression language: arithmetic, comparison, formatting; the operator registry with SDK registration | L |
| WP-O | Interpreter: state as signals, derived as memos, actions that write | M |
| WP-P | Lowering and codegen: `let x = signal(lit)`, `memo`, and handlers that write state, spelled `open.toggle()` and `query.set(payload)` (5.13) | L |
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
  rewrite (10.2 rule 3, D-71). WP-L1 also compares Chromium pictures of
  its components on a desktop and a phone width, drawn by the web backend
  before and after. Integration + SSR snapshot.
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
  with `#[prop(reactive)]` re-renders its `for`. A plain `match` or
  `if let` inside a closure borrows and moves only what plain Rust would
  (`regression_a_plain_match_in_a_closure_does_not_move_its_locals`); a
  rebound prop name is plain; nesting them 12 deep grows the expansion
  linearly. The `match` and `if let` cases run inside a `#[component]`.
  Unit + trybuild.

- **T-19** Region rename (WP-X1): the region tests pass under the new
  names, and a marker written with the deprecated ones (`impl Slot for M`,
  `fill_slot`, `slot_outlet`) compiles and fills. Unit.
- **T-20** Events in Rust (WP-X2): each binding in 5.13's table delivers
  its payload, tuples both ways; an unset event emits nothing and leaves a
  primitive's optional handler unattached; an unbound
  `#[prop(required)]` event doesn't compile; `change` is bound as
  `on_change` and `on_change` isn't doubled; an emit after the caller's
  scope is gone panics as stale; an `Event` fills an `Rc<dyn Fn>` prop and
  the other way round. Unit + trybuild.
- **T-21** Slots in Rust (WP-X3): fills with and without data, beside
  plain children; one slot built twice; an unset slot draws nothing; the
  same syntax fills `Element`, `Option<Element>` and idea-ui-layout's
  `Slot`; two fills of one name don't compile; a value called `slot`
  still parses. Unit + trybuild.
- **T-22** Declarative events (WP-X4): each row of 5.13's handler table
  round-trips and compiles, for `Event` and for old callback props, and
  runs in the interpreter with its payload; the closure forms lower to the
  same JSON; `slot_fn` loads as `call`; an unmarked function fails with
  `function_not_declarative`; a marked function that returns a value fails
  on the marker (until WP-X6b, T-24); the reserved set and toggle spellings
  are refused as pass 2. Integration + trybuild.
- **T-23** Declarative slots with data (WP-X5): 5.14's ContactList
  round-trips, compiles, and draws the same from the interpreter and from
  its generated Rust; a fill with the wrong number of arguments is
  refused. Integration + SSR snapshot.
- **T-24** Runtime registry (WP-X6b; its native half is T-36): the
  interpreter runs a marked function with arguments; an unlinked one is
  noted; a release build without `design-live` has no registry
  entry. A value function (D-55) round-trips as `call` from `.map` and
  from a plain call, compiles, and re-runs when its argument changes; an
  unmarked one is refused, as is a value function in a handler.
  Integration + trybuild, native and headless wasm.
- **T-25** Contract and lints (WP-X7): every row of 5.12's classification
  table; `describe` groups them; each rule in WP-X7's table reports its
  left column and stays quiet on its right one; the three contract rules
  are `warn` with no config and each message names its fix (D-52). Unit.
- **T-26** Source tool (WP-X8b): each edit op on a commented,
  hand-formatted file changes only its own span (byte comparison of the
  rest); comments move and go with their node; the lowered result equals
  the op applied to the model. Unit.
- **T-27** Definition patch (WP-X10): a save inside a declarative body
  shows with no compiler run; one that adds a Rust reference missing from
  the registry, or changes a parameter, takes today's tiers; the
  component's props stay live across the patch. Integration.
- **T-28** design-mcp on `.rs` (WP-X9): get, edit, check and preview a
  component that lives in a `.rs` file, and a refused edit leaves the file
  untouched. Integration.
- **T-29** Reading `.rs` (WP-X8a), none of it with a build:
  1. every `#[component(declarative)]` in idea-ui and idea-ui-layout reads
     to a definition that passes the check, and equals the one the compiled
     catalog gives, defaults of props left out included (D-88);
  2. in a fixture project, references across four files, a library and a
     renamed dependency resolve;
  3. `regression_4317_a_library_declarative_component_places_without_native`:
     `design_check` accepts `idea_ui::Divider`, `vocabulary` says it is
     declarative, and a Rust component without `"native": true` is still
     refused with `not-declarative`;
  4. the upload carries a placed library component's definition with every
     definition it reaches, and the interpreter builds it (its instance
     count, not `render_filled`), with and without a Cargo project;
  5. an edit to a project's or path dependency's `.rs` file gives a new
     revision; one that doesn't parse gives a problem with its line, and the
     next good save draws;
  6. 9.6's token order: the project's value, the library's default, then
     `unread-token`; a JSON definition naming a library-only token is still
     `unknown-token`;
  7. a design that places a library component generates Rust that compiles;
  8. `vocabulary` kind `declarative` lists the declarative components of a
     direct, a path and a transitive dependency and of a crate in a registry
     source folder, each with its crate and `file:line`; a crate that
     doesn't reach the macros is never opened, and a second read with no
     change expands nothing;
  9. the studio lists a group per dependency crate under the name
     `Cargo.toml` gives it, with its declarative and Rust components and no
     private ones; `idea_ui::Divider` opened from its row has its props and
     draws from its definition; a Rust component's upload draws with its
     props set, and as the native node box where the renderer lacks it.
  Unit and integration.
- **T-30** Declarative themes (WP-X8c):
  1. idea-theme's `idea` theme read from source equals the shipped
     `design/tokens.json` and `idea.theme.json`, both modes, tone groups and
     formulas included, and resolves to what `light_theme()` and
     `dark_theme()` install, byte for byte;
  2. idea-ui-layout's theme reads with its `layout` prefix;
  3. in a fixture project, `idea_theme::idea` as the design's theme draws
     dark in dark mode with no build, and an app theme that extends it from
     Rust moves a derived shade with its base colour;
  4. each value outside 9.7's list is refused at its place, by a compile
     test, and the reader names the same place;
  5. `derived!` gives the same bytes in the app, the interpreter and the
     check for every formula 4.3 pins;
  6. every fixture theme, `extends`, tones and `derive` included, generates
     Rust that compiles and reads back to the same theme;
  7. an unmarked theme still installs as before, and a definition naming its
     tokens gets `unread-token`.
  Unit and integration.
- **T-31** The native node box (WP-X12): an unlinked native node shows its
  path and "This node is native and not in the native node catalog.", and
  the nodes beside it draw, in design-live, in a studio frame and in
  design-host's still page
  (`regression_4364_an_unlinked_native_node_says_why`). `Host::native_box`
  replaces the sentence. A path in `Host::boxed` draws the box with its
  message although it is linked. `native_nodes()` equals `preview_fns()`.
  `vocabulary` marks a kit component "draws" and a project one "box" with
  the stock renderer. Proves BR-9, BR-10. Unit and integration.
- **T-32** Compiled text (WP-X13), one case per row of 8.7's table: the
  digest stays for a wrapper's body, props, sheet and theme value, for a new
  declarative file with its `mod` line, and for comments; it moves for a
  hand-written body, a type both sides name, a name used only inside a
  macro, a path crate's file and a `Cargo.toml`. A file that doesn't parse
  keeps the digest. `data` and `mentions` name the declarative component that
  a hand-written one places. Proves BR-11, BR-12. Unit.
- **T-33** The preview host's trigger (WP-X13), with the build replaced by a
  counter: `regression_4364_a_wrapper_edit_does_not_rebuild_the_host`; an
  edit in a workspace crate does rebuild it; a prop added to a wrapper checks
  and draws without a rebuild; a newer `Cargo.lock` is copied. Proves BR-11,
  UC-7. Integration.
- **T-34** The build's life (WP-X13), with a stand-in `idealyst` command:
  no build before the first request, though a design needs one; two requests
  give one build; a change to hand-written Rust starts one only while a
  stream needs it; a save during a build gives exactly one more; a failure
  keeps the last id served and lists its errors; a missing command is
  `unavailable`; a node no build can add asks for one build, not a loop;
  `POST /renderer/build` without the token is 403; the page served has the
  stock policy. Proves BR-12 to BR-15. Integration.
- **T-35** The whole path (WP-X13), in Chromium on a fixture project whose
  declarative panel places a hand-written counter: the box first; after a
  build the counter draws and counts when pressed; a wrapper edit shows with
  the count kept and no build; an edit to the counter's Rust shows after one
  build, with the panel's props kept; a component that panics is boxed with
  its message and the rest draws. Proves BR-8, BR-14, UC-1 to UC-3, UC-8.
  End to end.
- **T-36** Native nodes in a wrapper (WP-X6a): a hand-written component's
  event gives its value (text, number, choice, two values) to `emit` and to
  an action's arguments; a bound `Reactive` prop changes and the component's
  own count survives; a `#[prop(static)]` one rebuilds; a payload type with
  no control passes nothing and is noted. Proves BR-8. Integration, native
  and headless wasm.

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
  - Extended by D-43: a fill may also be `{"args", "nodes"}`.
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
  - One addition since: the expansion puts `handler!` around event values
    (D-46). It rewrites no prop read.
  - `#[prop(required)]` makes a prop static, so codegen doesn't write it
    on a data prop whose Rust type has a `Default` (text, bool, number,
    list, tone, a sheet-axis choice): the prop stays a handle and starts
    from that default. The cost is rustc's error for a call that leaves
    the prop out, which the design check still reports. An icon, an image
    or a choice that isn't a sheet axis, with no default of its own, is
    generated `required` and static, and codegen refuses a live value
    passed into one, asking for a default. The format has no word for a
    data prop's `required`; the lowering records it for the catalog only
    (D-88).
    By: the manager, 2026-12-24 (WP-V3).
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
  `Reactive<Option<T>>` are spelled as plain `ui!` (9.2). A handler's
  arguments follow the same rules (D-46).
  - Two rules WP-V3 added. A loop item is the row's own value, so
    `tab.id.clone()` (on an item or one of its fields) lowers as the read
    `tab.id`, and codegen writes it for every item read whose type isn't
    `Copy`, outside f-string holes and plain comparisons. And a combinator
    is called on a handle, so `eq`, `ne`, `and` and `or` whose first
    operand is plain and a later one a handle has no spelling: codegen
    refuses it, saying to put the prop first, and never reorders it, so
    the round trip stays exact.
    By: the manager, 2026-12-24.
  - A third rule, from WP-R4 (#4119). `match` and `if let` on a handle
    go by the names `#[component]` knows, not by the scrutinee's type
    alone (9.2). Deciding by type meant emitting the arms twice, once in
    a `'static` `move` closure, and Rust counts that closure's captures
    even when it can't run, so a plain `match` inside a closure moved
    the locals its arms named, and each nesting level doubled the
    type-checking. `if c` and `for x in list` still go by type.
    By: Nicho, 2026-12-29.
  - By: Nicho, 2026-12-23 (no `.get()`, combinators); the list,
    the std-collision rule and the spellings by this spec, accepted by
    the manager.
- **D-40** List props stay under the existing wrap rule, which doesn't
  wrap `Vec`, so a hand-written `items: Vec<T>` is a static prop and a
  `for` over it a static loop. Codegen writes `#[prop(reactive)]` on
  every list prop, so a generated component re-renders its list when
  the caller's list changes, as the interpreter does; `for` over a
  `Reactive<Vec<T>>` is the keyed reactive `for` (WP-V3). A list prop is
  never also `#[prop(required)]`, which would make it static (D-36).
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

The component contract, set by Nicho on 2026-12-24 (LumiTask #4066).
Where Nicho gave a direction and this spec chose the details, "By" says
which is which.

- **D-42** Every component has four parts: **props** (data going in),
  **events** (data going back up), **slots** (UI passed in, which may
  receive data) and **elements** (what it renders). State, refs and
  effects are implementation. Style overrides are props. The catalog
  classifies every component's parameters this way (5.12).
  - By: Nicho, 2026-12-24; the classification table by this spec.
- **D-43** "Slot" means UI passed into a component. The Rust shapes are
  `Slot`, `Slot<T>` and `Children`, filled with `slot name { … }` or
  `slot name(arg) { … }` (5.14). The older `fill_slot`/`slot_outlet`
  mechanism is renamed to regions, with deprecated aliases;
  `component_styles!`' styled parts are called style slots. In the
  format, a slot may declare the data it hands to its fill (5.3).
  - By: Nicho, 2026-12-24 (the meaning, the rename, the shapes as
    proposed on #4066); region names are D-50, the type's path D-51.
- **D-44** `#[method]` stays a Rust-only escape hatch outside the
  contract, "at least for now". A declarative component can't have one.
  - By: Nicho, 2026-12-24.
- **D-45** (closes Q-11, with D-46) Props are data only, and events are
  named, typed outputs: `Event<T>` in the component, `.emit(…)` in its
  body, `on_<name>` at the caller. One payload type, a tuple for several
  values, with declared names that tools show. An event is optional
  unless `#[prop(required)]`. A handler returns nothing: pending, failed
  and async outcomes come back as props the parent sets. Nothing bubbles
  implicitly. Existing `on_*` callback props keep working and count as
  events. `mutation` already covers the emit, busy, error loop, so no
  helper is added (5.13).
  - By: Nicho, 2026-12-24 (the contract, payloads, no returns); binding
    rules, the unset default and `mutation` by this spec.
- **D-46** (closes Q-11, with D-45) In a declarative body a handler is
  data, never a closure: forward to an own event, with the payload mapped
  if needed; a call to a marked function; navigation, a URL or a
  registered action; a state action (pass 2); or a short list of these.
  Ordinary Rust still uses closures. In Rust they are written as calls
  (`on_click = change(checked.not())`), which the `handler!` macro turns
  into a real handler (5.7, 5.13).
  - By: Nicho, 2026-12-24: "For events, if we can make a system that's
    declarative - that would be ideal"; the forms as relayed by the
    manager; the spelling and `handler!` by this spec.
- **D-47** No custom file format. A declarative file is an ordinary `.rs`
  module limited to the subset, and the macro and lint reject anything
  outside it. Tools read it with `syn`, outside a build, and write back by
  patching spans (9.6). The known costs are accepted: a marker per item,
  Rust's noise, and harder write-back.
  - By: Nicho, 2026-12-24; the allowed items, the `declarative` paths and
    the write-back rules by this spec.
- **D-48** Existing code keeps compiling. Lint rules steer toward the
  contract: `callback-prop`, `element-prop`, `event-name-prefix`, plus
  `declarative-file` for D-47 (WP-X7).
  - By: Nicho, 2026-12-24; the default levels are D-52.
- **D-49** Compiled Rust is reachable from the interpreter by path,
  through the registry previews already use. Components register
  themselves, libraries included; functions only with
  `#[declarative_fn]`; plain crates are wrapped. An edit that needs
  something the running binary lacks costs one rebuild (8.6).
  - By: Nicho, 2026-12-24 (the registry and the opt-in, on #4066); the
    marker's name, and extending the preview registry instead of adding
    one, by this spec.

Nicho's answers to Q-12 to Q-18, 2026-12-24.

- **D-50** (was Q-12) `fill_slot` and `slot_outlet` become `fill_region`,
  `fill_region_at`, `region_outlet`, `region_is_filled` and the marker
  trait `Region`. The old names stay as deprecated aliases.
  - By: Nicho, 2026-12-24.
- **D-51** (was Q-13) The new slot type is `idealyst::slot::Slot` until the
  next major, when the old `Slot` trait goes.
  - By: Nicho, 2026-12-24.
- **D-52** (was Q-14) `callback-prop`, `element-prop` and
  `event-name-prefix` are `warn` everywhere. Nicho: "we will encourage
  projects to update". The cost is accepted: crewforge-rs alone has about
  926 callback props. Each message points at the fix (WP-X7).
  - By: Nicho, 2026-12-24; the message texts by this spec.
- **D-53** (was Q-15) The `.rs` file is the source and design tools patch
  it. JSON definitions are only for a project with no Rust, and
  `design_generate` turns one into a `.rs` file once.
  - By: Nicho, 2026-12-24.
- **D-54** Direction: the design JSON format is to be retired in favour of
  declarative `.rs` modules (the "IDL" idea, D-47). Nicho: "we will be
  moving away from JSON though". No work package in this phase does it;
  until one does, the format stays as specified here. How and when is
  Q-19.
  - By: Nicho, 2026-12-24.
- **D-55** (was Q-16) An expression may call a marked function that returns
  a value, built in WP-X6 (5.6, 8.6, 9.2).
  - By: Nicho, 2026-12-24; the marker, the refusals and the Rust spellings
    by this spec.
- **D-56** (was Q-17) The built-in set and toggle actions arrive in pass 2,
  and their spellings are reserved now (5.9, 5.13).
  - By: Nicho, 2026-12-24.
- **D-57** (was Q-18) A payload's names are declared beside the prop:
  `#[prop(args(x, y))] dragged: Event<(f32, f32)>`.
  - By: Nicho, 2026-12-24.

The studio design and its questions, 2026-12-29.

- **D-58** The studio design (5.15, 0.7.0, with its mockups) is approved
  as written, including what it changes for a person using the studio:
  props move to a right-hand pane; the mode switch becomes a `Select`,
  with "Light + dark" in place of "Both"; Follow edits moves to the file
  list, doesn't move the stage while the person is using it, and offers
  "Go back"; a bad URL no longer jumps to the first app; root components
  get 24 px of padding; the width, the open panes and Follow edits are kept
  in the browser. Section 4.2's "Preview" paragraph follows it.
  - By: Nicho, 2026-12-29.
- **D-59** (was Q-20) Sample values are on by default.
  - By: Nicho, 2026-12-29.
- **D-60** (was Q-21) The studio may fill slots with a placeholder and
  bind or unbind events. Event binding comes now; slot placeholders come
  after WP-X5.
  - By: Nicho, 2026-12-29.
- **D-61** (was Q-22) The studio UI and the server and renderer data (S-1
  to S-8) get their own work packages; UI-13 (Rust sources) goes into
  WP-X9. The UI is split by area into WP-ST2 to WP-ST4, with the slot
  placeholders (D-60) as WP-ST5.
  - By: manager, 2026-12-29.
- **D-62** (was Q-23) Pointing at a node in a frame to copy its reference
  comes later, as its own work package (WP-ST6): not started, not
  scheduled.
  - By: Nicho, 2026-12-29.

- **D-63** Component namespaces: the rule in 5.5. A component path's first
  segment is its namespace, `app` or a dependency crate as the app's
  `Cargo.toml` names it; every lookup resolves the full path; MCP's
  `list`/`vocabulary` and the studio's component picker group by
  namespace. WP-X11 builds it, before WP-U1, since idea-ui exporting
  declarative components is the case that needs it.
  - By: Nicho, 2026-12-29, relayed by the manager.
- **D-64** Samples fill an empty default whatever the prop is called, a
  `label` included (UI-7). A Badge whose `label` defaults to "" draws a
  sample with Samples on (#4147 bug 5).
  - By: Nicho, 2026-12-29, relayed by the manager.
- **D-65** A frame's paper is the theme's page colour in that frame's
  mode, not the renderer's fixed grey (UI-3), so white high-contrast text
  stays readable on a screen that paints no page of its own.
  - By: Nicho, 2026-12-29, relayed by the manager.
- **D-66** `styles` is not in the format. A caller may already restyle
  any own slot with `restyle`, so a definition has nothing to add; the
  Rust side declares `#[prop(static)] styles: <Name>SlotStyles` and
  applies it on every own binding. Codegen writes that for each definition
  with sheets, so a generated component takes overrides like any other. A
  declared `styles` that misses an own binding is refused, since the
  definition would promise a restyle the component drops (5.4, 9.3, 9.4).
  - By: the manager, 2026-12-30 (#4238).
- **D-67** A primitive's `test_id` takes one authored value,
  `{"prop": <optional text prop>}`. A literal stays refused: a component
  is placed more than once, and an id is its caller's to give. The preview
  keeps tagging nodes with their ids and ignores it (3.3).
  - By: the manager, 2026-12-30 (#4239).
- **D-68** `styles = BadgeSlotStyles::default().root(…)` on a use of a
  component stays refused in the lowering, and `restyle` in codegen, until
  one item does both directions together.
  - By: the manager, 2026-12-30. Tracked as #4277.
- **D-69** Formats 1 and 2 are removed: their files, tests and code
  paths, by WP-Z (12.2d). What format 3 borrows from those modules moves
  out first, and the tests of behaviour that isn't format 2 are ported to
  format-3 data. Nothing is kept for compatibility. Format-2-only
  capabilities become format-3 gaps instead (G-10, G-15).
  - By: Nicho, 2026-12-30: "If we don't need that format anymore, we
    should clear out the old tests/files - but if there's a reason to
    still support it (backwards compatibility is not a valid reason since
    this was prototypical from the start), then keep them." A survey found
    no format-3 feature that needs format-2 behaviour; Nicho chose a work
    package run by a worker.

**Questions.**

- ~~**Q-10**~~ Should `#[component(declarative)]` emit the reactive
  Rust from its lowered form? Closed by D-36 to D-40 (Nicho,
  2026-12-23): no emitted reactive code and no rewriting; handles,
  setters that take `impl IntoValue<T>`, and combinators. WP-V (#3909)
  became WP-V1 to WP-V3. The `ui!` field-hole question that rode with
  it was settled earlier (G-3 in 10.4).
- ~~**Q-11**~~ How does a declarative component pass or call an event in
  compiling Rust, and do events get a declarative structure? Closed by
  D-45 and D-46 (Nicho, 2026-12-24): typed `Event<T>` outputs, and
  handlers that are data. WP-X2 and WP-X4 build it.

- ~~**Q-12**~~ What do `fill_slot` and `slot_outlet` become? Closed by
  D-50.
- ~~**Q-13**~~ Where does the new `Slot` type live while the old trait
  exists? Closed by D-51.
- ~~**Q-14**~~ At what level do the three steering lints start? Closed by
  D-52.
- ~~**Q-15**~~ Where does a component live when a project has both forms?
  Closed by D-53.
- ~~**Q-16**~~ May an expression call a marked function that returns a
  value? Closed by D-55.
- ~~**Q-17**~~ When do the built-in state actions arrive? Closed by D-56.
- ~~**Q-18**~~ How are a payload's names declared? Closed by D-57.
- **Q-19** When and how is the design JSON format retired, and what
  replaces it for projects with no Rust (D-54)? JSON is today the source
  for definitions and screens in such projects, and for token sets, themes
  and the app file in every design project; themes get a Rust form with
  WP-X8c (9.7). The catalog and the dev server also pass the lowered JSON
  between programs, which this question may leave alone. Options for
  projects with no Rust: (a) plain `.rs` files that the tools read and
  patch without a build (9.6 reads a loose file and its siblings); (b)
  `design_new` creates a minimal crate, so library references resolve,
  which needs cargo installed; (c) they keep JSON indefinitely.
  - Pick: (a) for source files, after WP-X9 and WP-X8c have landed and a form
    for the app file is settled, in its own spec revision.
  - Owner: Nicho. Blocks: nothing in this phase.
- ~~**Q-20**~~ Does the studio fill empty props with sample values by
  default? Closed by D-59.
- ~~**Q-21**~~ May the studio fill slots with a placeholder and bind or
  unbind events? Closed by D-60.
- ~~**Q-22**~~ Which work package builds the studio design? Closed by
  D-61.
- ~~**Q-23**~~ Can a person point at a node in a frame and copy its
  reference? Closed by D-62.

### Decisions from the migration pilot

- **D-70** The migration starts with WP-L1: seven idea-ui-layout
  components with no `styles` prop, tone or state. idea-ui's own waited on
  #4238 and #4239, so the pilot proves the check first (10.2, 12.2a).
  - By: Nicho, 2026-12-30, with the check: snapshots, callers compiled
    unedited, and Chromium pictures.
- **D-71** A snapshot leaves out a rule with no declarations and a `<div>`
  whose only attribute is `style="display: contents"`. A style axis adds
  the first and a branch decided at build drops the second, and neither
  draws anything. A baseline is only ever written from the component before
  its rewrite.
  - By: the migration coordinator, 2026-12-30; the manager to confirm.

### Decisions from the WP-Z review

Accepted deviations of WP-Z (#4278). By: the WP-Z review, 2026-12-30; the
manager to confirm.

- **D-72** design-host's `ThemeChoice` and `RenderRequest::theme` are
  removed whole, not only `Probe`. With `Probe` gone the type had one
  value, and a format-3 render takes its theme and mode from the request.
- **D-73** The static export loop (`design_host::site::export_site` and
  `PageSource`) takes `v3::Route`, not a route type of its own. It has the
  fields the loop reads and is the only route type left.
- **D-74** design-live depends on neither idea-ui nor idea-ui-layout. A
  host that draws native components names their crates itself, as
  design-host does. The stock renderer must too (WP-R13).
- **D-75** The live server refuses a path outside `--project` before it
  opens the file, whatever the file holds.

### Decisions from the second migration batch

- **D-76** Nicho approved the second batch on 2026-12-30: WP-L2 (added
  here) and the Easy components of WP-U1 and WP-U2. He accepted an
  `idea-ui` major for it, since inline props stop `Center(CenterProps {
  .. })` and its siblings compiling (relayed by the manager: "an idea-ui
  major is fine, so move Center, Spacer, Divider and Spinner").
- **D-77** Stack stays Rust for now (Nicho, 2026-12-30): idea-ui's own
  test and the `idiomatic-components` guide call `Stack(StackProps { ..
  })`, and it has 671 call sites.
- **D-78** Two differences in the catalog's props are accepted (manager,
  2026-12-30): a live prop's type prints as `runtime_core::Reactive<T>`,
  the same type under its other path, and `SpinnerSize` derives
  `PropControl` to be a choice prop, so its preview keys are `Small` and
  `Large`. No saved design used them.

### Decisions from #4242

- **D-79** The framework's unit-only enums that idea-ui components take as
  props are choice types: `Breakpoint`, `ContentSensitivity`,
  `ElementAlign`, `ElementSide`, `FetchPriority`, `FontWeight`,
  `ImageLoading`, `KeyboardKind`, `LinkTarget`, `PressActivation`,
  `ReturnKey`, `Role` and `TextAlign`
  (`runtime_vocabulary::declarative` and `mcp_catalog::FRAMEWORK_CHOICES`).
  Flag constants are values: the list of their flags, which codegen already
  writes back as a `|`.
  - By: the #4242 implementer, 2026-12-30; the manager to confirm.

### Decisions from reading Rust sources

- **D-80** WP-X8 is split: WP-X8a reads `.rs` definitions and is built now,
  before WP-X5; WP-X8b writes edits back and waits for WP-X5. Nicho: "what
  I want to be able to do is run the preview/design tool from a project
  workspace. It should be able to parse declarative components without
  requiring a full compile."
  - By: Nicho, 2026-12-30, relayed by the manager; the split's boundaries by
    WP-X8a's worker.
- **D-81** The reader covers every crate in the project's resolved
  dependency graph, not only idea-ui and idea-ui-layout, and the tools can
  list what it found. Nicho: "I want to be able to find all declarative
  components for any dependency."
  - By: Nicho, 2026-12-30, relayed by the manager with the cost limits
    (only crates that could hold one, cached by file hash); the `vocabulary`
    kind by WP-X8a's worker.
- **D-82** Until WP-X9, when a project holds `app::Badge` both as JSON and
  as the Rust `design_generate` wrote from it, the JSON one is drawn and the
  check notes the duplicate. `design_edit` writes only JSON, so its edits
  would otherwise not show. From WP-X9 the Rust one is drawn (UI-13).
  - By: Nicho, 2026-12-30, relayed by the manager (was Q-25).
- **D-83** `design_check`, `design_preview` and the live preview open a
  project's Rust component directly, by UI-13's identity
  (`src/ui/badge.rs::Badge`), read only, in WP-X8a. The studio's rows stay
  WP-X9's.
  - By: Nicho, 2026-12-30, relayed by the manager (was Q-26).
- **D-84** A library definition's token that the design's theme lacks draws
  the library's starting value (light, for idea) in every mode, dark
  included, and the check warns with the tokens' names. An app that installs
  only its own theme draws the same, and so do the native components beside
  it. Rejected: the library theme's value for the mode showing, which
  differs from the app; and refusing until the project's theme extends the
  library's.
  - By: Nicho, 2026-12-30, relayed by the manager (was Q-24).

- **D-85** A theme gets a declarative form: its values are data-only Rust,
  lowered as declarative components are, so the reader takes any
  dependency's theme, dark mode included, from source (9.7). WP-X8c builds
  it after WP-X8a and closes G-13.
  - By: Nicho, 2026-12-30, relayed by the manager. The form (one marked fn
    per mode, formulas as values) is by WP-X8a's worker; Nicho confirmed it
    with the go for WP-X8c the same day.
- **D-86** The studio lists each dependency crate's components beside the
  project's own, read only, ready to open and to place in screens (UI-2).
  Rust-only ones are listed too, marked "Rust". Nicho: "The preview tool
  should be able to display components, and we should be able to create new
  components to build screens from."
  - By: Nicho, 2026-12-30, relayed by the manager, who put it in WP-X8a.
    That the groups cover direct dependencies only (a design can name no
    other), start closed and leave out private components by WP-X8a's
    worker.

- **D-87** `Link` is declarative with one accepted look change: an action
  with a live label is named by it (`aria-label`, updated with the label),
  as one with a static label is.
  - By: Nicho, 2026-12-30, relayed by the manager.
- **D-88** A design accepts what Rust accepts: a data prop of a Rust
  component with no default and no `#[prop(required)]` takes its type's
  `Default` (9.6). A design's own definitions keep D-36: a prop with no
  default there must be passed.
  - By: the manager, 2026-12-30, on a question from WP-X8a's worker: a bare
    `idea_ui::Divider` was `missing-prop`.
  - The lowering records `#[prop(required)]` on a data prop and the catalog
    each choice type's default, and
    `ResolvedCatalog::declarative_definition_with_defaults` fills them in, so
    the reader and the compiled catalog agree. Filling them in
    `design-source` alone was no smaller: a read can't tell a required prop
    from one left out. `declarative_definition` is unchanged, since a design
    file generated to Rust must read back equal (9.3). By WP-X8a's worker.

### Decisions on the project's own components (#4364)

- **D-89** The studio draws a project's hand-written components by compiling
  its renderer with the project linked (8.7). The declarative side stays
  data, so only hand-written Rust compiles.
  - By: Nicho, 2026-12-31. He asked whether we can "compile a preview that
    gives access to 'system' non-declarative components", chose the project
    renderer over streaming from a native host, and described it as "compile
    the studio with those native components handy".
- **D-90** The first build waits for a click. After that it rebuilds by
  itself when hand-written Rust changes, while an open design uses it.
  - By: Nicho, 2026-12-31, over building from the start and over a click each
    time.
- **D-91** A native node draws for real wherever the renderer has it, and
  otherwise as a box that says why. Nicho: "I'd like declarative components
  that use a native node to render the native node (and ideally
  functionality) IF it's supported. However if the native node doesn't exist
  in the catalog of 'native elements we can render', we should show a
  placeholder box basically saying 'this node is native and not in the
  native node catalog'". The box's text is the path, then "This node is
  native and not in the native node catalog."
  - By: Nicho, 2026-12-31, the rule relayed by the manager, the wording
    chosen in this session.
- **D-92** WP-X6 is split. WP-X6a makes a native node's events and bound
  props work and doesn't wait for WP-X5. WP-X6b is the rest. Earlier
  decisions that name WP-X6 mean WP-X6b where they speak of functions.
  - By: Nicho, 2026-12-31.
- **D-93** What needs a build is decided by comparing the project's compiled
  text (8.7), not file times, for the project renderer and the preview host
  alike. When in doubt it builds. The one exception is a declarative
  component that hand-written Rust places: the studio names the old copy
  instead of building.
  - By: this spec's author, 2026-12-31.
- **D-94** design-mcp builds the project renderer by running `idealyst build
  --web`, not by linking the web build. The project is already built with
  that command, it writes the component table a wasm module needs, and a
  separate process can run at low priority.
  - By: this spec's author, 2026-12-31.
- **D-95** 8.7 and 12.2e are approved, UI-15's design excepted: it is still
  to be made and approved. The approval covers D-93, D-94, BR-15 (the
  project's components can't call servers in the studio) and publishing
  design-preview for the first time with WP-X13's release.
  - By: Nicho, 2026-12-31, choosing "Approve" over allowing server calls and
    over approving only WP-X12.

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

- **A declarative file format of our own** (`.idl` files with an
  `import_idl!` macro). Rejected by D-47: it needs its own parser,
  resolver, build script and editor support, and Rust modules already
  have all of them.
- **Events that bubble** to any ancestor that listens. Rejected by D-45:
  the caller couldn't see from a component's contract what reaches it.
- **Handlers that return an outcome.** Rejected by D-45: a definition
  can't answer, and an async result comes too late for a return value.
- **Lowering closures as the way to write handlers.** It was 0.5.0's
  form. The closures needed `.get()` or clones to compile (Q-11), and
  they look as if any Rust were allowed in them. Kept only for reading
  older code.
- **A second registry for hot reload.** Rejected by D-49: previews
  already register every component by path, on both platforms.
- **A helper for the emit, busy, error loop.** `mutation` does it.
- **A `theme!` macro with every mode in one block**, for D-85. It would keep
  the JSON's shape, but it is a second notation for values that struct
  literals already spell, existing constructors couldn't be marked in place,
  and rust-analyzer couldn't check a field as it is typed.
- **Formulas as plain functions in the constructor** (`mix(&border, …)`),
  for D-85. The shade would be fixed when the base theme was built, so a
  theme that recolours the base would keep the old one.

- **Streaming the drawing from a native project host** to the studio's page,
  for D-89. Its rebuilds are native, and a project that doesn't compile for
  the web would work. But the protocol draws charts and canvas blank and
  virtualized lists empty, centres anchored menus and ignores a mode switch
  (`docs/hot-reload.md`, "Parity with local mode"), and code runs its native
  branch, not its web one. Those are the components people write by hand.
- **Redrawing the project host's still pages on each change,** for D-89. No
  handlers, no state, and one server render per keystroke in the settings.
- **Loading the project's crate into the stock renderer as a wasm side
  module,** for D-89. A side module links only against the exact build it was
  compiled with, and the stock renderer is a release build made elsewhere.
- **Drawing the studio's frames from a running `idealyst dev`,** for D-89.
  The studio would need a dev session, and a dev build doesn't link the
  interpreter until WP-X10. Worth another look then: one build could serve
  both.
- **Hot-patching hand-written Rust in the project renderer.** `idealyst dev`
  does it for apps. Left out: it needs the unstripped base build and a
  session that owns it. A later package can add it without changing 8.7.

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
- 0.6.0 (2026-12-24): Nicho's component contract, events and declarative
  files (LumiTask #4066), D-42 to D-49. Q-11 closed; Q-12 to Q-18 opened.
  - Added: the four-part contract and how parameters are classified
    (5.12); events and handlers in Rust (5.13); slots in Rust (5.14); the
    runtime registry and definition patches (8.6); declarative `.rs`
    modules, reading and write-back (9.6); slots that receive data and
    event argument names in the format (5.2, 5.3, 5.5);
    `DeclarativeFnEntry` and `EventArgsEntry` (9.1); the refusal
    `function_not_declarative` (7); WP-X1 to WP-X10 (12.2b) with T-19 to
    T-28; gaps G-13 and G-14; six rejected alternatives (14).
  - Changed: the `slot_fn` action is `call`, and the old key still loads
    (5.7); 9.2's Badge takes an `Event`, and its event cases compile from
    WP-X4; 9.4's events table is the call forms; G-8 and G-12 close with
    WP-X4; WP-K depends on WP-X4 instead of Q-11; WP-V3's scope is the
    same, and X2 to X4 follow it; pass 2's state actions are spelled as
    handlers (12.3); 12.0 shows WP-R1 done.
- 0.6.1 (2026-12-24): Nicho's answers to Q-12 to Q-18, folded in as D-50
  to D-53 and D-55 to D-57, and his direction that the design JSON format
  is to be retired (D-54). Q-19 opened.
  - Added: value functions, the `call` expression (5.6, 5.11, 8.6, 9.1,
    9.2, 9.4); the steering lints' messages and migration cost (WP-X7).
  - Changed: the three steering lints are `warn` everywhere, so WP-X7 no
    longer edits the `idealyst new` template; WP-X6 takes D-55, closes G-14
    and grows from M to L (phase 1c is 26 to 35 days); WP-X4 reserves the
    state actions; WP-X1, X2, X3, X7 and X9 no longer wait on a question;
    T-22, T-24 and T-25 cover the answers; 5.1 and 9.6 say which file is
    the source.
- 0.6.2 (2026-12-24): the rules WP-V3 needed and the manager approved.
  - Added: `.clone()` on a loop item lowers as the read, and a plain
    operand before a handle is refused by codegen (D-39, 9.2); codegen
    drops `#[prop(required)]` on data props whose type has a `Default`, so
    they stay handles (D-36, D-40).
- 0.6.3 (2026-12-29): the review of WP-V3, WP-X1, WP-X2 and WP-X4; no
  decisions.
  - Added: WP-R4 (#4119), WP-R5 (#4126) and WP-R6 (#4120, #4121, #4122)
    (12.0, 12.2); `DeclarativeCallsEntry` (9.1).
  - Changed: 7 says which refusal a `let` gets, as 9.2 already did.
- 0.6.4 (2026-12-29): WP-R4's approach, chosen by Nicho.
  - Changed: `match` and `if let` on a handle are reactive for the names
    `#[component]` knows are handles, and plain Rust elsewhere (9.2,
    D-39's third rule, T-18). WP-R4 done.
- 0.7.0 (2026-12-29): design filled by Claude Opus 5.6.
  - Added: 5.15, the studio (UI-1 to UI-14 and the data it needs, S-1 to
    S-8). Q-20 to Q-23 opened.
- 0.7.1 (2026-12-29): Nicho approved the studio design (D-58) and answered
  Q-20 to Q-23 (D-59 to D-62). Added 12.2c, WP-ST1 to WP-ST6 (#4149 to
  #4154). WP-X9 takes UI-13 and grows to L. Section 4.2's "Preview"
  paragraph matches UI-6. Component namespaces (D-63, 5.5) and WP-X11
  (#4155), which WP-U1 now depends on.
- 0.7.2 (2026-12-29): rework from the studio review. Added WP-R7 to
  WP-R12 (#4188 to #4191, #4193, #4194) to 12.2c and 12.0; D-64 (UI-7
  samples an empty `label`) and D-65 (UI-3 paper is the theme's page
  colour). 12.0 records R7, R9, R10 and R12's agreed deviations; #4203
  (op edits lose record order) is open.
- 0.7.3 (2026-12-30): `styles` and `test_id` in a declarative component
  (#4238, #4239), decided by the manager while they were built: D-66 to
  D-68. Changed 3.3, 5.4, 9.3, 9.4, 9.5 and 12.0 to match.
- 0.8.0 (2026-12-30): removing formats 1 and 2. Added D-69, G-15 and
  12.2d with WP-Z (#4278), which also makes the studio's file list read
  `design/` only (#4147's bug 12). 11.3 says what WP-Z removes and which
  gaps it leaves.
- 0.9.0 (2026-12-30): the migration pilot. Added WP-L1 (#4246), D-70 and
  D-71 (10.2 rule 3, T-12). WP-U1 to WP-U4 now list what can move and what
  each waits for: #4238 and #4239 for all four, WP-Y2 also for Card and
  Avatar, and `Adornment` as data for Tag and Chip. The rest of their
  components are gap rows, and `pop_in` is gone from WP-U2.
- 0.9.1 (2026-12-30): the [review of WP-Z](reviews/3868-wp-z.md). Added
  D-72 to D-75, G-16 and WP-R13 (#4300) in 12.2d; 12.0's WP-Z row no
  longer says the icon gap is new.
- 0.10.0 (2026-12-30): the second migration batch. Added WP-L2 (#4290) and
  D-76 to D-78; 12.0 records what WP-U1 and WP-U2 moved and what stays.
- 0.11.0 (2026-12-30): #4242. Added D-79; changed 5.2 and 9.4 to match.
- 0.12.0 (2026-12-30): WP-X8 split into WP-X8a (reading, now) and WP-X8b
  (writing back, after WP-X5) by D-80, and reading covers every dependency
  (D-81). 9.6 says how reading works and where a Rust definition's tokens
  come from; T-29 added and T-26 narrowed. D-82 to D-84 added.
- 0.13.0 (2026-12-30): themes get a declarative Rust form. Added 9.7, D-85,
  WP-X8c and T-30; G-13 is decided and closes with WP-X8c.
- 0.14.0 (2026-12-30): the studio lists dependency crates' components. Added
  D-86, S-9 and T-29's point 9; changed UI-2, UI-13, UI-14 and WP-X8a.
  Recorded Nicho's go for WP-X8c (D-85, 12.0).
- 0.14.1 (2026-12-30): #4242 is fixed. BottomInset is declarative; `link`
  is tried and stays Rust (10.2, 12.0).
- 0.15.0 (2026-12-30): `link` moved (D-87).
- 0.16.0 (2026-12-30): WP-X8a is done. Added D-88; changed 9.6, T-29's
  point 1 and 12.0 to match.
- 0.17.0 (2026-12-30): WP-X8c is done and G-13 closed; 12.0 records its
  deviations and the crates that release together.
- 0.18.0 (2026-12-31): the studio draws a project's hand-written components
  (#4364). Approved by Nicho the same day (D-95).
  - Added: 8.7 (the native node catalog and box, the project renderer, what
    compiles when; BR-8 to BR-15, UC-1 to UC-8, API-1 to API-6); UI-15,
    pending design; S-10 and S-11; WP-X12 to WP-X14 (12.2e); T-31 to T-36;
    D-89 to D-95; five rejected alternatives (14).
  - Changed: WP-X6 is split into WP-X6a and WP-X6b, and T-24 with it; WP-X9
    leaves the hand-written-Rust box to WP-X12; WP-X10 reuses WP-X13's rule
    for a save; UI-13's box text; 8.2, 8.5 and 8.6 name the box and the
    project renderer. The preview host stops rebuilding for wrapper edits
    (WP-X13).
- 0.18.1 (2026-12-31): a clarification, settled by the manager on 2026-12-31
  when WP-X12 asked how S-10 travels before WP-X13. API-5's `renderer` event
  starts in WP-X12 as `state` `"none"` with `natives`, and WP-X13 extends it.
- 0.18.2 (2026-12-31): clarifications, settled by the manager on 2026-12-31
  when WP-X13 asked. WP-X13's Owns gains the design-live, catalog-scan and
  studio files it needs; API-1 gains `placed_by` and the graph's local crates;
  API-4 gains `Host::on_native`. Recorded as built: `mcp/page/`, how the page
  is served, `app` in the upload's `crates`, what 8.7's rule 2 reads, and the
  measured cost. WP-X6a and WP-X13 are done (12.0).
- 0.18.3 (2026-12-31): WP-X6a, WP-X12 and WP-X13 are reviewed (12.0). API-4's
  `Host::on_native` is told a node as it mounts too, since a component's
  effects first run then. Added WP-R14 (12.2e).
