# Primitives-first design tool and declarative components

| | |
|---|---|
| Status | Draft (architecture proposal and spike; no production code) |
| Version | 0.1.0 |
| Author | Design primitives architecture session (Opus), 2026-12-22 |
| LumiTask | None given. Create a feature project on approval and rename this file `NNNN-design-primitives.md` |
| Supersedes | The model parts of [website-builder.md](website-builder.md) 0.3.0 (section 11 says which work packages carry over) |
| Design | Pending design (studio panels: token sets, themes and modes, component props) |

This is an architecture proposal first and a spec second. It leads with
the model and the spike evidence; the work breakdown (section 12) uses
the tech-spec layout so the phases can become work packages once Nicho
answers the questions in section 13.

## 1 Summary

**What Nicho asked for.** "The whole thing should be based on
primitives from the getgo … ditch idea ui entirely and focus on a suite
of primitives, tokens, styles and themes: 1:1 with what the framework
does. The bigger want is that we should support componentification
using a declarative language that components can export to (another
function of the `#[component]` macro) … interpreted by the runtime (for
the preview app at least). This limits what a component can do, but that
makes sense for design based components." Later notes, relayed by the
manager on 2026-12-22, are recorded as D-1 to D-9 (section 13).

**The verdict from the spike.** The architecture holds for
presentational and controlled components, and does not hold yet for
anything that keeps its own state, owns an overlay anchored to another
element, or runs timers.
- Of 14 real idea-ui components, 3 fit pass 1 as they are, 8 fit with
  changes (one of them, Modal, unverified), and 3 don't fit until pass 2
  (declarative signals) or later (section 6).
- Every "fits with changes" component becomes a **controlled** component
  (the caller passes `checked` and gets `on_change(!checked)`), or swaps
  an animator for a style transition.
- A scratch `#[component(declarative)]` built on the real `ui!` parser
  lowered Stack, Tag, Tabs, Checkbox, a controlled Collapsible and a
  controlled Field to the draft format. It refused today's Stack source,
  a Tooltip with local state, a two-way `Signal` prop and a borrowed
  key-event handler, each with a reason. Out-of-subset code fails to
  compile (section 6.2).
- **The biggest finding is not about the format.** Almost none of
  today's idea-ui is written in `ui!`: Button is all builder code, and
  even Stack builds its style with `let` statements. So the macro export
  can't pick up idea-ui as it is. The declarative library must be newly
  authored (section 13, Q-4).

**The proposal in five lines.**
1. The design model's vocabulary is the framework's own: its builtin
   primitives, style properties, states, breakpoints and token kinds,
   read from the framework (the catalog's primitive table and
   `style_property_kinds`) and pinned to it by tests.
2. A project declares its own **token set**, **themes** and **modes**
   (light and dark share the theme's tokens) as data. They map onto
   core's `install_tokens`, `ThemePalette` and `system_color_scheme`,
   with no idea-theme.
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

**Non-goals.**
- **Declarative signals in pass 1.** Nicho: "First pass no declarative
  signals, the implementation will take a bit of work." The format
  reserves room for them (section 5.9) and pass 2 is sized separately.
- **A full expression or action language.** Only the extension points
  are designed (section 5.9).
- **Migrating format-2 designs.** They are an unreleased prototype (D-5).
- **SDK capabilities (camera, location).** Section 11.4 sketches the
  hooks only.
- **Re-authoring all of idea-ui.** The demo library is the first set;
  the rest moves when the catalog says it fits.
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

### 3.2 Primitives

Kinds used below: **D** plain data; **E** event (a named action in the
model); **X** not data, with the reason in section 3.6. "Common" means
the props every glue-wrapped primitive takes (3.3).

| Primitive | `ui!` tag | Props in the model (D) | Events (E) | Not in the model (X) |
|---|---|---|---|---|
| `view` | yes | children, `safe_area`, `focusable`, `preserves_focus`, `container` (chain today), common | `on_hover(bool)`, `on_focus(bool)`, `on_focus_change(bool)` | `on_touch`, `on_wheel`, `on_key_down`/`on_key_up`, `on_text`, `on_file_drop` (borrowed event payloads that return an outcome), `bind`, `on_mount` |
| `keyboard_avoiding_view` | yes | children, `behavior`, `animated`, `safe_area`, common | none | `bind` |
| `text` | yes | `content` (literal, prop read or template), `selectable`, styled runs (`TextRun` list, whose links open by default), common | none | `on_link` (returns a `LinkAction`), `bind` |
| `button` | yes | `label`, `disabled`, `leading_icon`, `trailing_icon`, common | `on_click` | structured `=> output` actions, `bind` |
| `pressable` | **no tag (F-1)** | children, `disabled`, `a11y_state`, `preserves_focus`, `activation`, common | `on_click`, `on_hover(bool)`, `on_focus(bool)` | `bind` |
| `image` | yes | `src` (URL or `/assets/<name>`), `alt`, common | `on_load(width, height)`, `on_error` | `asset` (a static Rust item; the model names the asset path instead), `bytes`, `alt_reactive` closure, `bind` |
| `icon` | yes | `data` (an icon by catalog name, `lucide::x`), `color`, `stroke`, `animate`, `draw_in`, `size`, common | none | `.data(closure)`, `bind` |
| `text_input` | yes | `value`, `placeholder`, `placeholder_color`, `secure`, `keyboard`, `content_sensitivity`, `return_key`, `disabled`, `autofocus`, common | `on_change(text)`, `on_focus(bool)`, `on_blur` (always `Allow`) | `on_key_down`, `on_paste` (borrowed payloads), `bind` |
| `text_area` | **no tag** | `value`, `placeholder`, `placeholder_color`, `min_rows`, `max_rows`, `wrap`, `return_key`, `autofocus`, `disabled`, common | `on_change(text)`, `on_selection_change(start, end)` | `on_key_down`, `on_paste`, `bind` |
| `toggle` | yes | `value`, `disabled` | `on_change(bool)` | none |
| `slider` | yes | `value`, `min`, `max`, `step`, `disabled` | `on_change(number)` | none |
| `scroll_view` | yes | children, `horizontal`/`axis`, `safe_area`, `bounces`, `always_bounce`, `end_reached_threshold`, common | `on_scroll(x, y)`, `on_end_reached` | `bind` |
| `activity_indicator` | yes | `size`, `color`, common | none | `size_reactive` closure |
| `link` | yes | children, `external` or `url`, a **route by id** (the model's app routes), common | `on_activate` | `route: &Route<P>` and typed `params` (generic Rust values; the model names a route id and static params instead) |
| `flat_list` | yes | a **row template** over a list prop (`for` with a key), `gap`/`main_spacing`/`cross_spacing`, `overscan`, `axis`, `lanes`, `safe_area`, insets, thresholds, `anchor`, fixed row size | `on_scroll`, `on_end_reached`, `on_start_reached`, `on_at_end(bool)` | `key`/`size`/`render` closures over a generic `T` (become the template, its key expression and a fixed size), measured row sizes, `on_handle` |
| `overlay` | yes | children, `placement`, `backdrop`, `backdrop_style`, `trap_focus`, `click_through`, `layer`, `style` | `on_dismiss` | `on_handle` |
| `anchored_overlay` | yes | children, `side`, `align`, `offset`, `collision_insets`, `backdrop`, `backdrop_style`, `trap_focus`, `layer`, `style`, and `target` **as a node id in the same definition** | `on_dismiss` | `target` as a `Ref` from outside the definition (Menu's case, section 6) |
| `presence` | yes | one child, `present`, `enter`, `exit` (`PresenceAnim`), common | none | `on_handle` |
| `graphics` | yes | none | none | the whole primitive: `on_ready` hands out a native GPU surface |
| `when` | yes | the model's `if` node (3.4) | | the closure form |
| `portal` | no tag | `target` viewport placement or named target, `trap_focus`, `layer` | `on_dismiss` | anchor by `Ref` |
| `virtualizer`, `virtual_grid` | no tag | grids as row/cell templates with fixed sizes, `frozen`, `overscan` | `on_scroll` | count/size/render closures, recycled render |
| `swap_navigator`, `stack_navigator`, `navigator_outlet` | no tag | the app model's `navigator`, routes and outlet (already in `app.json`) | | `.screen` render closures, `screen_behavior` |
| `lazy`, `repeat` | internal | none (a static `for` covers `repeat`) | | code-splitting futures |

Decisions this table implies:
- **Pass 1 allows all tagged primitives except `graphics`**, plus
  `pressable` and `text_area` once they have tags (F-1). A primitive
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
| `Tokenized<Length>` | `{"token": "spacing-md"}`, `{"px": 12}`, `{"percent": 50}`, `{"auto": true}`, `{"full": true}`, `{"fit_content": true}` |
| `Tokenized<f32>` | `{"token": …}` or `{"number": 0.5}` |
| plain `f32`/`i32`/`u32` (aspect ratio, z-index, max lines) | `{"number": n}` |
| `bool` (underline, strikethrough) | `{"bool": b}` |
| every enum (table below) | `{"choice": "Variant"}` |
| `Shadow`, `Gradient`, `Transform` list, `TrackSize` list, `GridPlacement`, `Transition`, `FontScale`, `transform_origin`, `FontFamily::System`/`Monospace` | the struct as JSON, with token-or-literal colours inside |

Whether literal pixels and colours are allowed at all is Q-1. The
framework allows them; the prototype's D-16 refused them.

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
| Transitions | 35 `*_transition` fields | `{"duration_ms": n, "easing": choice or cubic_bezier}` |

Properties the framework doesn't have are not in the model either: no
keyframe animation, filter, outline, `display: none`, grid rows or
areas, background image, or white-space control. Website-builder WP-25
(`object_position`) and P2-4 (`DisplayKind::None`) add two of these to
the framework first, and the manifest picks them up.

**Layers**, in the framework's precedence order (lowest first):

| Layer | Framework | Model sheet key |
|---|---|---|
| base | `base (t) {…}` | `"base"` |
| breakpoints | `breakpoint sm/md/lg/xl`, min-width, mobile-first | `"breakpoints": {"md": {…}}` |
| container queries | `container (min_width: 400px)`, web only today | `"containers": {"400": {…}}` |
| variant axes | `variant axis { #[default] a, b }` / `component_styles!` `axis` | `"axes": {"size": {"default": "md", "arms": {"sm": {…}}}}` |
| states | `state hovered/focused/pressed/disabled` (fixed order; disabled suppresses the other three) | `"states": {"hovered": {…}}` |
| compounds | `compound (a: x, b: y)` | `"compounds": [{"when": {"a": "x", "b": "y"}, "rules": {…}}]` |
| per-instance overrides | `SlotOverride` / `styles` prop | the caller's `restyle` on a node (base and arms) |

States are automatic (`:hover` and friends on web, `StateBits` on
native); `disabled` follows the primitive's `disabled` prop. "Selected",
"active", "checked" and "invalid" are not states in the framework: they
are author axes driven by props, and so in the model (Tabs' `active`
axis in section 6).

Breakpoint thresholds (`install_breakpoints`) are app-wide; the model's
app file may set them once.

### 3.6 What can't be data, and why

| Framework feature | Why not | What the model does instead |
|---|---|---|
| Element handles (`bind`, `on_handle`, `on_mount`, `Ref<…>` props) | a live platform node that exists only at run time | node ids for overlay anchors inside one definition; nothing else in pass 1 |
| Closures that return elements (`render`, `then`/`otherwise` thunks, navigator `.screen`) | `Element` is single-use; these are templates | the body tree is the template; `for` binds the item |
| Generic values (`flat_list` `T`, link `params: P`) | type-erased Rust types | list props of records the definition declares; route ids |
| Sheet parts as Rust expressions over `t` | arbitrary code | literal or token values only; the sheet lowering refuses expressions |
| `extend(fn)` hooks and idea-theme's open tone registry | Rust that loops over app-registered tones | a choice axis over token groups with **token templates**: `{"token": "intent-{tone}-solid-bg"}` resolves per arm, and the check proves each arm names a real token (Q-5) |
| `ComputedLayer`, `inline_with`, `StyleProp::Dynamic` | per-instance closures | an axis or an override bound to a prop |
| Reading a resolved style back (idea-ui tints native icons and spinners this way) | code that inspects a style | the icon's own sheet sets `color`; F-3 asks the framework to honour it on every backend |
| `AnimatedValue` animators bound to handles | imperative animation | style transitions and `presence` enter/exit, both data |
| Layout measurement (`on_layout`), timers, global key and pointer registries | imperative, stateful | pass 2 and later (section 12.3) |
| `graphics`, `lazy`, image `bytes`, `asset` items | platform surfaces, futures, binary, static Rust items | none; images by path or URL |
| Event handlers that return a value | an action can't answer | none in pass 1 |
| Computed tokens (radius pill, soft-bg hover) | derived by code from other tokens | the theme gives the value; `{"full": true}` for pill radius |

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
- `default_mode`: `system` (follow the OS), or a mode name.
- An app names its themes; one is the default. A screen or component
  never carries a theme of its own (the prototype's per-screen theme
  conflict check goes away).

**Checks**, as errors:
- every token in the set has a value in every mode (base plus override);
- every value has the token's kind;
- no theme or mode names a token outside the set;
- every `{"token": …}` in any sheet or prop names a token in the set,
  with the right kind for the property;
- token templates (`intent-{tone}-solid-bg`) resolve for every arm.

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

**Preview.** The studio footer gains a mode switch (Light, Dark, Both
side by side, System) and a theme picker when the app has several
themes. "Both" doubles the frames; the existing view modes multiply
with it. A mode or theme switch is `update_tokens` in each frame, so it
keeps state and scroll.

**Relation to idea-theme.** None is required. A project that wants
idea-ui's look can import idea-theme's token names as a token set
(generated from `IdeaThemeDefaults`), but nothing in the tool assumes it.
This replaces website-builder's D-16 and Q-13 assumption that model
sheets use idea-theme's tokens (section 11.1).

## 5 The declarative component format

### 5.1 File shape

A definition is one JSON file, `*.component.json`. A screen is a
definition with `"kind": "screen"` and no props; an app file stays as
today (routes, navigator, site block) plus `tokens` and `themes`.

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
pass 1 (5.9). `uses` lists registered actions and SDK capabilities the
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
  { "name": "tone",      "type": {"choice": ["neutral", "primary", "danger"]}, "default": {"choice": "neutral"} },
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
  `choice` (its keys), `icon`, `image` (path or URL), `token` (a token of
  a given kind, so a caller can pass `color-primary`), `list` of a value
  type or a record, `record`, `slot`, `children`, `event` (argument
  types). Every type is one the framework's props can take, and each
  maps to a Rust type in codegen (`String`, `bool`, `f32`, a generated
  enum, `IconData`, `ImageSource`, `Vec<…>`, `Element`, `Vec<Element>`,
  `Rc<dyn Fn(…)>`).
- **Defaults** are literals. `required` props have none. `optional`
  props are `Option<T>` and read as unset.
- **Every prop is reactive** at the call site, as `Reactive<T>` is in
  `#[component]`: the caller may bind it, and the definition reads it.
- **`label: true`** marks visible or accessibility text, so a catalog or
  lint can prove every string in a component is replaceable (AGENTS.md
  §9). A literal string in the body that is not a prop default is a
  check warning ("hard-coded text").
- **`updates`** on an event names the prop it reports a new value for
  (Checkbox's `on_change` reports `checked`). It is a hint, not state:
  the component still never writes anything. The preview harness uses it
  to hold the value for a placed component, and codegen documents it.
  It mirrors the `edits_through` convention the format-2 model already
  infers (`crates/design/model/src/vocab.rs:200`). Q-3.

### 5.3 Slots

- `children` is the default slot; any `slot`-typed prop is a named slot.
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
    "transitions": { "background": {"duration_ms": 150, "easing": {"choice": "EaseOut"}} }
  }
}
```

- A node uses a sheet with `"style": {"sheet": "root", "axes": {"tone":
  {"prop": "tone"}}}`. Axis values are expressions (5.6), so an axis
  can follow a prop or a condition (`active == item.id`).
- A sheet from another definition or from a Rust `component_styles!`
  is named by path (`"sheet": "idea_ui::ButtonStyles.root"`) when the
  catalog exported it as data.
- A caller restyles an instance with `restyle` on the node (slot →
  layer → rules), the data form of `SlotOverride` with base and arms.

### 5.5 Body nodes

| Node | Shape |
|---|---|
| primitive | `{"id", "c": "view", "props": {…}, "children": [...]}` |
| component | `{"id", "c": "app::Badge", "props": {…}, "children": [...], "restyle": {…}}` |
| slot | `{"id", "slot": "leading"}` |
| if | `{"id", "if": expr, "then": [...], "else": [...]}` |
| match | `{"id", "match": expr, "arms": {"key": [...], "_": [...]}}` |
| for | `{"id", "for": expr, "as": "tab", "key": expr, "body": [...]}` |

A prop value in a node is a literal or an expression; an event prop is
an action (5.7).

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

**Decision (D-6):** pass 1 has no local state, at any level. Components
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
  and a text is an error; an axis bound to a bool needs an on/off axis);
- every slot placed is declared; `children` placed at most once;
- every token, sheet and action exists;
- pass-1 limits: no `state`, `derived`, reserved reads or actions;
- the limits stay: `MAX_NODES` 2000, `MAX_DEPTH` 64, plus a cap on
  instance expansion depth (a component inside itself is an error).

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
| **Button** | fits with changes | Written entirely as builder code today. Drops `bind_to` (element handle). Tone × variant fills from `extend` become token templates (Q-5). Spinner and icon tint read-back become sheet colours (F-3). Needs `pressable` (F-1) | no (shape matches Tag) |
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
    must be exactly one ui! call`;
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

What the spike did **not** cover:
- **Sheets.** The `stylesheet!`/`component_styles!` grammar lives in
  `runtime-macros-expand`, not the shared parser; lowering rule values
  (literals and `t.token` paths only) is phase 1 work (WP-J).
- **Choice keys.** At macro time `tone: Tone` is just a type name. The
  keys come from the type's catalog entry (axis types list their
  `BUILTINS`; enums derive their controls) at catalog time (Q-7).
- **The interpreter and codegen** for the new format, and any
  performance number.
- **A shim:** `pressable` has no `ui!` tag, so the spike renamed it
  before parsing (F-1). A test pins that today's parser can't parse
  `pressable(on_click = f) { … }` at all.

### 6.3 Findings

- **F-1 `pressable` and `text_area` have no `ui!` tag.** They are
  builtin payloads in the catalog's primitive table, but
  `canonical_primitive` lacks them, so `ui!` can't write them and the
  parser fails on `pressable(…) { … }`. Every interactive component
  needs `pressable`. Fix in the framework: add both tags and their
  emitters, and a test tying the catalog table to the tag table. Size S–M.
- **F-2 idea-ui is mostly builder code.** Button, Switch, Checkbox,
  Tooltip and SubMenu build primitives in Rust, partly because `ui!`
  once dropped `on_hover`/`on_touch` on `view` (it accepts them now:
  `VIEW_BUILDER_PROPS`, `crates/runtime/macros-expand/src/ui.rs:1114`).
  The export can't reach these without re-authoring.
- **F-3 Icon and spinner colour is read back from resolved styles.**
  Button, Tag, Checkbox and Collapsible resolve a style in Rust to tint
  native icons, because native icons don't take colour from their own
  sheet. A declarative icon must take `color` from its sheet on every
  backend (AGENTS.md §7: fix the backend, not the call sites). Needs a
  per-backend check before sizing; estimated S–M.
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
  `sheet_not_data`, `unknown_primitive`.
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
- **Native components** (SDK set, project Rust components): through the
  existing previews registry and `render_filled`, unchanged. This is
  also the seam for capabilities (11.4).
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
- Production apps don't pay: they run generated Rust.

### 8.5 Where it runs

| Where | How | Notes |
|---|---|---|
| Stock preview (web) | the wasm stock renderer, one iframe per frame, as today | definitions are data, so no registration is needed on wasm |
| Live studio | the same renderer, revisions pushed over the live server | keeps state where the model still declares the same prop values |
| Static publish (SSR) | still mode over `backend_ssr::render_document`, as the design host does | breakpoints and modes are CSS (`@media`, `prefers-color-scheme`), so pages need no script |
| Project preview (native) | a project host linking the interpreter plus the app's native components | `--project-host` as today |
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
        view(style = BadgeStyles::root().tone(tone)) {
            if icon.is_some() { icon(data = icon, size = 14.0) }
            text(style = BadgeStyles::label()) { label }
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
  returning values or taking borrowed payloads;
- the body is exactly one `ui!` call: no `let`, no builder code;
- nodes are manifest primitives with tags and declarative components;
- prop values are literals, prop or item reads, the closed operators,
  f-string templates, sheet chains, or one-call closures (`move ||
  on_change(expr)`, `move |v| on_change(v)`, `move ||
  action::name(args)`);
- no `.method()` chains on nodes, no `=>` outputs, no `bind`.
- The subset is also valid `ui!`, so the component still compiles and
  runs as ordinary Rust. The export is extra.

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

## 10 Phase 1 acceptance: the demo library

A demo project (`examples/design-demo-library`, new) defines a small
component library primitives-first, as declarative definitions, with
its own token set and one theme with light and dark modes. It is shown
in the live preview, and every component round-trips through codegen.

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

## 11 Impact

### 11.1 The website-builder plan (draft 0.3.0)

Nicho's decisions D-7 to D-16 there still stand where they're about
sites; the model parts change. Work packages by fate:

| WP | Title | Fate |
|---|---|---|
| WP-1 | Site model format and checks | **Carries over**, written against format 3's app file |
| WP-2 | Stock theme lowering shared between wasm and native | **Changes**: becomes theme and mode installation from token sets (this spec's WP-D); no idea-theme lowering |
| WP-3 | Stock icon choices bug | **Drops** with the kit tier, unless the bug is in the icon catalog itself (check before closing) |
| WP-4 | idea-ui additions for sites | **Drops**. Same-tab links (D-12) are the `link` primitive with a route id; responsive grid columns are breakpoint arms |
| WP-5 | idea-ui-layout `Band`, background images | **Changes**: Band becomes a declarative component (an absolutely positioned image layer, scrim and centred column), which D-15 already planned for primitives |
| WP-6 | Stock site host and `export_site` | **Carries over**; it renders format-3 models through the interpreter's still mode |
| WP-7 | Framework head tags and document options | **Carries over** unchanged (framework) |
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
| WP-25 | Framework `object_position` style | **Carries over** unchanged (framework); the manifest picks it up |

Decisions there that change:
- **D-14** ("must not assume idea-ui") is now the base rule, not a track.
- **D-16** (model sheets take tokens, choices, unitless numbers,
  percentages and `vh`, no raw pixels or colours) is reopened by Q-1,
  since the framework takes literals. The `vh` unit doesn't exist in the
  framework, so 1:1 drops it unless the framework gains it.
- **Q-13** (whether using idea-theme's tokens forces idea-ui) goes away:
  the project declares its own token set (section 4).
- **D-10** (no idea-ui-site crate) holds, and is simpler: sections are
  declarative components in the project.

Recommended order: pause the model-touching website WPs until this
spec's phase 1 lands; the framework and publishing WPs (WP-6's host
skeleton, WP-7, WP-25) can run now (Q-9).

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

## 12 Work breakdown

Sizes: S about a day, M 2–3 days, L 4–5 days, for one implementer. WP
letters avoid clashing with website-builder's numbers.

### 12.1 Phase 0: framework gaps (before phase 1, small)

- **WP-0a `pressable` and `text_area` tags** (F-1), and a test tying
  the catalog primitive table to `canonical_primitive`. S–M.
- **WP-0b Icon and spinner colour from their own style on every
  backend** (F-3). Verify per backend first. S–M.

### 12.2 Phase 1 (pass 1): reach the demo library

| WP | What | Size | Depends on |
|---|---|---|---|
| WP-A | Framework manifest: typed primitives, style values with enum lists and struct schemas, token kinds; generated from the catalog and `style_property_kinds`, test-pinned | M | 0a |
| WP-B | Format 3 model crate: token sets, themes and modes, definitions (props, slots, sheets, nodes, expressions, actions, reserved pass-2 keys), check, ops | L | A |
| WP-C | Sheets at run time: JSON sheet to `StyleSheet`, premint identity, SSR head CSS | M | B |
| WP-D | Tokens, themes and modes at run time: palettes, install, follow the scheme, switch | M | B |
| WP-E | Interpreter: primitive builders, instancing with prop signals, compiled expressions, actions, revision patching, still mode | L | B, C, D |
| WP-F | Studio: mode switch and theme picker in the footer, prop harness with `updates` pairing, event log | M | E |
| WP-G | design-mcp on format 3: `design_new`/`edit`/`check`/`vocabulary`/`guide`, primitives scaffold, remove the kit tier | M | B |
| WP-H | Codegen: definitions to `#[component(declarative)]` + `component_styles!`, token sets to `#[derive(Tokens)]`, round-trip test | L | B, I |
| WP-I | Lowering library + `#[component(declarative)]` + catalog `DeclarativeEntry`/`DeclarativeVerdict` + catalog-scan allowlists + MCP `describe`/`list` fields | L | A |
| WP-J | Sheet lowering from `component_styles!`/`stylesheet!` (`DeclarativeSheetEntry`) | M | I |
| WP-K | Demo project and library (section 10), acceptance tests | M | E, F, H |
| WP-L | Docs (AGENTS.md §2): design README, the design guide, the idealyst-components skill on declarative components | S–M | K |

**Total, phase 0 + phase 1:** about 45 working days single-threaded.
Two tracks run side by side after WP-B: the run-time track (C, D, E, F,
G) and the export track (I, J, H), so with two implementers it is
roughly 5–6 weeks of calendar time.

### 12.3 Pass 2: declarative signals (separate, after phase 1)

| WP | What | Size |
|---|---|---|
| WP-M | `state` and `derived` in the format and check; set, toggle and list actions | M |
| WP-N | The expression language: arithmetic, comparison, formatting; the operator registry with SDK registration | L |
| WP-O | Interpreter: state as signals, derived as memos, actions that write | M |
| WP-P | Lowering and codegen: `let x = signal(lit)`, `memo`, closures that set | L |
| WP-Q | Library: Accordion, uncontrolled Collapsible and Tabs, a self-opening Popover | M |

About 18–22 days. Menu and Tooltip need more than signals: element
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
- **T-7** Studio layout, image upload and live-follow tests still pass.
- **T-8** Static publish of the showcase contains all text before
  script and both mode palettes. SSR snapshot.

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

Open questions for Nicho:
- **Q-1 Literal values in sheets.** The framework takes literal pixels
  and colours; the prototype refused them (website-builder D-16).
  Options: (a) allow everything the framework allows; (b) allow literal
  lengths and numbers, colours only as tokens; (c) tokens only.
  Recommendation: (b), with literal colours a warning that
  `strict_theme` turns into an error.
- **Q-2 Screens without state.** Format-2 screens have state, set and
  toggle, and they work in the live preview today. D-6 removes them
  until pass 2. Confirm, or keep screen-level state as a pass-1
  exception? Recommendation: confirm; the harness covers the demo.
- **Q-3 The `updates` pairing** (an event naming the prop it reports
  for): accept it in pass 1 as a hint the preview harness uses?
  Recommendation: yes; it is not state.
- **Q-4 idea-ui's fate.** Re-author idea-ui itself in the subset
  (Rust users lose features such as press-drag menus and open tone
  registries in the components that move), or keep idea-ui as Rust and
  grow a new declarative library from the demo, moving components when
  their verdict is yes? Recommendation: the second.
- **Q-5 Tones.** idea-ui's tones are an open, app-registered set computed
  in Rust. Declaratively a tone is a closed choice whose arms use token
  templates (`intent-{tone}-solid-bg`). Accept a closed tone list per
  component?
- **Q-6 Native components in designs.** Allow catalogued Rust components
  (SDK set, project components) as opaque placements in pass 1?
  Recommendation: yes, marked as native in the catalog verdict; the SDK
  set needs it.
- **Q-7 Choice prop types.** Require choice props to use a type the
  catalog can enumerate (a `component_styles!` axis or an enum that
  derives its controls), or let a definition declare inline choices
  only? Recommendation: both, inline for data definitions and an
  enumerable type for Rust.
- **Q-8 Animations.** Switch's thumb, Collapsible's chevron and Modal's
  fade and slide become style transitions and `presence` enter/exit.
  Measured height animation goes. Accept the look changes?
- **Q-9 Website builder order.** Pause its model-touching WPs until this
  phase 1 lands and let WP-6's host skeleton, WP-7 and WP-25 run now?
  Recommendation: yes.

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

## Changelog

- 0.1.0 (2026-12-22): first draft. Architecture, the 1:1 primitive and
  style model, tokens/themes/modes, the declarative format with pass-2
  extension points, the 14-component spike and the scratch macro
  prototype, catalog classification, interpreter, round trip, demo
  library acceptance, website-builder impact, phases and sizes. Folds in
  Nicho's notes relayed by the manager (D-2 to D-9).
