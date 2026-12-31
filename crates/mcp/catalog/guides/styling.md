+++
title = "Styling and Theming"
order = 40
tags = ["style", "theme"]
+++

# Styling and Theming

Style in Idealyst is declared with the `stylesheet!` macro, theme-aware via **named tokens**, and applied to primitives via the `style` slot.

**Where the pieces live:** `stylesheet!` is re-exported from `idealyst` — no extra dependency. The theme runtime (`install_theme`, `set_theme`, `install_themes`) lives in the **`idea-theme` crate** (`idea_theme::install_theme`), NOT in `idealyst`. Add it the same way your project references `idealyst` (same git rev / path / workspace source):

```toml
[dependencies]
idea-theme = { git = "...", rev = "<same rev as idealyst>" }  # or path/workspace
```

`idea-theme` has no third-party dependencies — it depends only on `runtime-core` — so adding it never pulls anything new into the build.

## Anatomy of a stylesheet

```rust
use idealyst::{stylesheet, Color, Tokenized};

stylesheet! {
    pub PrimaryButton<()> {
        base(_theme) {
            padding: 8,
            border_radius: 6,
            background: Tokenized::token("color-accent", Color("#0d6efd".into())),
        }
        variant size {
            #[default]
            small(_theme) { padding: 4 }
            large(_theme) { padding: 12 }
        }
        transitions {
            background: 200ms EaseOut,
        }
        state pressed(_theme) {
            background: Color("#0a53be".into()), // a darker accent for the pressed state
        }
        state disabled(_theme) {
            opacity: 0.5,
        }
    }
}
```

Key parts:
- `base(_theme)` — the always-applied baseline.
- `variant <axis>` — N-way orthogonal options; one arm per value. `#[default]` marks the implicit choice.
- `transitions { property: <duration> <easing> }` — per-property animated transitions.
- `state <name>(_theme)` — overlay for one of the four interaction states: [[hovered]], [[pressed]], [[focused]], [[disabled]]. Other names are rejected at compile time.
- Property names are `StyleRules` fields (see the appendix) plus shorthands the macro fans out: `padding` / `padding_horizontal` / `padding_vertical` (same for `margin`), `border_radius`, `border_width`, `border_color`. Note the color field is `background` / `color` — there is no `background_color`.

**The `<…>` type parameter names the sheet's token vocabulary, and the arm binding hands it to the block.** With a design system installed, declare its theme type and reference tokens through the binding — the name is a path the compiler checks, not a string:

```rust
stylesheet! {
    pub Panel<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            padding: t.spacing.md(),
        }
    }
}
```

The binding is *not* the theme's values — a theme swap still flows through the token registry at resolve time, which is what keeps it one write per token rather than a re-mint. So `background: theme.colors.primary` does not compile: there are no value fields to read.

`<()>` declares no vocabulary. Such a sheet still references tokens by name with `Tokenized::token("name", fallback)` — the right form for app-defined tokens that no vocabulary describes (see the light/dark app below) — and conventionally writes its binding `_theme` / `_t`.

## Applying styles

Inside `ui!`, pass the generated builder to the `style` prop:

```rust
ui! {
    button(label = "Save", style = PrimaryButton().size(PrimaryButtonSize::Large))
}
```

The macro generates, for `pub PrimaryButton<()>`: the `PrimaryButton()` builder fn, one enum per variant axis (`PrimaryButtonSize` here, arms from the arm names), one setter per axis, and a `pub fn primary_button_style() -> Rc<StyleSheet>` accessor for the raw cached sheet. Per [[native_first_layout_for_web]], use stylesheet bindings for cross-platform chrome; the `.layout(...)` builder is a web-only escape hatch.

## Theming: tokens + `install_theme`

A stylesheet references theme values by **token name** (`Tokenized::token("color-accent", fallback)`). A theme is any struct implementing `idea_theme::ThemeTokens` — its `tokens()` method maps names to concrete values. `install_theme(theme)` installs those tokens; `set_theme(other)` swaps them, and **every styled primitive referencing a token re-resolves automatically** — no per-node wiring.

### Complete minimal light/dark app

```rust
use idea_theme::{install_theme, set_theme, ThemeTokens, TokenEntry, TokenValue};
use idealyst::{signal, stylesheet, ui, Color, Element, Tokenized};

// 1. The theme is ONE struct. Fields are whatever your design needs.
#[derive(Clone, Copy)]
struct AppTheme {
    surface: &'static str,
    text: &'static str,
}

impl ThemeTokens for AppTheme {
    fn tokens(&self) -> Vec<TokenEntry> {
        vec![
            TokenEntry { name: "app-surface", value: TokenValue::Color(self.surface.into()) },
            TokenEntry { name: "app-text", value: TokenValue::Color(self.text.into()) },
        ]
    }
}

const LIGHT: AppTheme = AppTheme { surface: "#ffffff", text: "#111827" };
const DARK: AppTheme = AppTheme { surface: "#0b1220", text: "#e5e7eb" };

// 2. Stylesheets consume tokens BY NAME. The fallback is used only
//    when no token with that name has been installed.
stylesheet! {
    pub Panel<()> {
        base(_t) {
            background: Tokenized::token("app-surface", Color("#ffffff".into())),
            color: Tokenized::token("app-text", Color("#111827".into())),
            padding: 16,
        }
    }
}

// 3. Install once at startup, BEFORE the first render.
//    Swap at any time with set_theme — every token-referencing
//    style in the app re-resolves in place.
pub fn app() -> Element {
    install_theme(LIGHT);
    let dark = signal(false);
    ui! {
        view(style = Panel()) {
            text { "Hello" }
            toggle(
                value = dark,
                on_change = move |v| {
                    dark.set(v);
                    set_theme(if v { DARK } else { LIGHT });
                },
            )
        }
    }
}
```

This exact pattern is available as a compile-checked recipe: `describe(kind: "recipe", name: "dark_mode_toggle")`.

For a fully signal-driven variant selection (no explicit `set_theme` calls), `idea_theme::install_themes(active, &[("light", LIGHT), ("dark", DARK)])` takes a `Signal<String>` naming the active variant and swaps automatically whenever the signal changes.

> **Anti-pattern — do NOT hand-roll per-node theme switching.** Don't define a palette struct and branch per node with `if dark.get() { palette.dark_bg } else { palette.light_bg }` inside style closures, and don't rebuild `StyleRules` per node per theme. Declare colors as token references in `stylesheet!` (typed via the block binding when a design system is installed, `Tokenized::token` for app-defined names) and swap the whole theme with `set_theme` / `install_themes` — one call re-flows every styled primitive, stays cache-friendly (theme swap changes token values, not class identities), and keeps the theme a single source of truth. For idea-ui apps the equivalents are `install_idea_theme` / `set_idea_theme` / `install_idea_theme_reactive` — see [[theming]].

**When is `install_theme` required?** For bare `stylesheet!` usage it's required only when styles reference tokens you expect a theme to supply (otherwise fallbacks apply). idea-ui **components** require `install_idea_theme(...)` before the first render — they read the active theme and panic without one (see [[theming]]).

## Component styles: slots, restyles, open variants

A component library declares each component's styled sections once with
`component_styles!` — named **slots**, each a `stylesheet!` body, plus
component-level variant axes. An app then restyles any slot app-wide at boot
(`ButtonStyles::restyle(|s| s.root().base(…))`), adds its own variant value
(`ButtonVariant::define("raised")` plus a restyle arm), changes an axis default,
or overrides a slot on one element through the component's `styles` prop.
Restyles compose into the slot sheets, so they premint. idea-ui is built this
way; see [[design-systems]].

## Reactive styles from signals

The `style` slot accepts anything implementing `IntoStyleSource`. The accepted forms, from most to least common:

1. **Generated builder, static variants** — `style = PrimaryButton().size(PrimaryButtonSize::Large)`. Resolved once; cheapest.
2. **Generated builder, signal-driven variants** — the blessed reactive form. Every variant setter also accepts a `Signal<E>` (or `derived(move || ...)`) of its enum: `style = NavStyle().active(is_active)` restyles the node whenever the signal changes, without touching the sheet.
3. **`Rc<StyleSheet>`** — e.g. the generated `primary_button_style()`. Static; resolves once and memoizes.
4. **Closure `Fn() -> StyleApplication`** — fully reactive: re-runs whenever any signal it reads changes, e.g. `style = move || StyleApplication::new(some_sheet()).with("size", if big.get() { "large" } else { "small" })`. Use when variant enums can't express the logic; prefer form 2 where they can.

Note that **theme swaps never need a reactive style**: a static sheet whose values are token references re-resolves on `set_theme` anyway. Reach for forms 2/4 only when the *variant choice itself* is signal-driven (selection, active tab, validation state).

## Helpers

- [[parse]] — parse `#abc` / `rgba(…)` / named colors into `Rgba`.
- [[color_scheme]] — the platform light/dark default (useful for picking the initial theme).
- [[current_breakpoint]] — read the active responsive breakpoint.
- [[safe_area_insets]] — reactive per-side safe-area insets.
- [[keyboard_inset]] — reactive soft-keyboard coverage + its animation timing, for app code that reacts to the keyboard. To keep content clear of it, wrap it in [[keyboard_avoiding_view]] (the app root, plus each portal's content).

## Per-platform notes

- iOS clamps `cornerRadius` against the layer's smaller dimension (see [[ios_cornerradius_unclamped]]). Don't over-specify.
- Gradients (`background_gradient`) work on every backend; radial gradient radius is closest-side scaled (`1.0` = edge midpoint).

## Preminted styles (web bundle size)

`idealyst build --web --premint` emits stylesheet CSS at build time (a content-addressed `pkg/premint.<hash>.css`) and ships class references instead of running the style engine for them. What premints: every `stylesheet!`, every `component_styles!` slot (restyled ones included — the dump composes every linked component, rendered or not), every runtime-assembled sheet with a `premint_as` identity, and every plain `StyleSheet::r#static` (automatic — the class derives from the rules' content). Shadowed sheets premint (`shadow` = box, `text_shadow` = glyphs), and constant `Typeface` fonts premint with their `@font-face` rules emitted into the same asset. What stays on the live engine: `.override_*` values, `with_computed` layers, and closure-built sheets with no identity — run `--premint-report` to list every fall-through with the source line it was built at. Continuous per-instance values (a thumb `left`, a grid track list) ride `StyleApplication::with_inline`, which premints. The build step MOUNTS the app on every literal route to collect sheets — including `#[component(lazy)]` screens, whose bodies the dump resolves by pumping its executor to a fixed point per route (lazy bodies compile inline on native, so their styles mint like any other mount-time sheet); a sheet constructed on a path the dump never ran (an interaction-gated subtree, a parameterized route) gets no CSS, and at boot the bundle scans the loaded asset so such classes fall back to the engine instead of rendering unstyled. For the full size win, `--premint-only` compiles the style engine and the sheets' rule closures out of the wasm entirely (about a third of the raw wasm on the idea-ui docs catalog); a style that then needs the engine panics loudly, naming its source line. Theming still works: tokens are CSS variables, and a premint host driver delivers theme state without sheet registrations. Composes with `--ssg`/`--ssr`: the server binary builds with the same premint cfgs, stamps the same deterministic `iy-*` classes the hydrating client stamps, links `premint.css` from every rendered document, and arms the same minted-class guard — so hydration adopts cleanly. Details: `docs/styling.md` and [[migration-1-1-0-to-1-2-0]].

## Appendix: StyleRules properties

Every `stylesheet!` rule body sets fields of `idealyst::StyleRules`. All fields are optional. Values wrapped `Into::into(...)` — so `padding: 16` works for `Length` fields, `"#fff"` strings need `Color(...)`.

**Color + text**: `background`, `color`, `caret_color`, `font_size`.

**Display mode**: `display` (`DisplayKind::{Flex, Grid, None}` — Flex is the default; `None` removes the node from layout, input and the accessibility tree while it stays mounted, so `breakpoint sm { display: DisplayKind::None }` hides it per width, server-rendered pages included), `grid_template_columns` (`Vec<TrackSize>`; `TrackSize::{Auto, MinContent, MaxContent, Fr(f32), Px(f32), Minmax(..)}`).

**Flex container**: `flex_direction`, `flex_wrap`, `justify_content`, `align_items`, `align_content`, `gap`, `row_gap`, `column_gap`.

**Flex item**: `flex_grow`, `flex_shrink`, `flex_basis`, `align_self`.

**Sizing**: `width`, `height`, `min_width`, `min_height`, `max_width`, `max_height`, `aspect_ratio`.

**Lengths**: `Length::Px`, `Length::pct` (of the parent), `Auto`, `FitContent`, `Full` (pill radius), and the viewport units `Length::vw/vh/vmin/vmax/dvh/svh/lvh(f32)` (a percent of the window; `min_height: Length::vh(100.0)` is a full-screen hero). They work in every length property, in tokens and in breakpoint blocks. Web and SSR emit the CSS unit; native backends resolve it against the window and re-resolve on resize and rotation, where `dvh`/`svh`/`lvh` all equal `vh`. There is no `calc()`: for "the screen minus a bar", give the column `min_height: Length::vh(100.0)` and the content under the bar `flex_grow: 1`. The theme-only lint never flags a viewport unit as a magic size.

**Padding / margin** (per-side; shorthands `padding`, `padding_horizontal`, `padding_vertical` etc. fan out in the macro): `padding_top`, `padding_right`, `padding_bottom`, `padding_left`; `margin_top`, `margin_right`, `margin_bottom`, `margin_left`.

**Border** (shorthands `border_radius`, `border_width`, `border_color`): `border_top_left_radius`, `border_top_right_radius`, `border_bottom_left_radius`, `border_bottom_right_radius`; `border_top_width`/`_right_`/`_bottom_`/`_left_` (f32); `border_top_color`/`_right_`/`_bottom_`/`_left_`; `border_style` (`BorderStyle`, one value for all four sides — widths and colours stay per-side).

**Position**: `position` (`Position::{Relative, Absolute, Sticky}`), `top`, `right`, `bottom`, `left`.

`z_index` (`i32`) orders a node among its siblings: higher paints on top and takes the pointer where they overlap; ties keep tree order (the later sibling on top). It needs no `position`, and a node with one contains its subtree — a descendant's `z_index` never lifts it past its ancestor's siblings. Negative values count as `0`. `position: Sticky` without a `z_index` stacks at `1`.

`Position::Sticky` pins per axis, on all four edges: `top` / `bottom` pin vertically, `left` / `right` horizontally, and the axes are independent — a frozen table column is `position: Sticky, left: Px(0.0)` and still scrolls vertically with its row, and a `top` + `left` cell (a table's corner) pins both ways inside a two-axis `scroll_view(axis = ScrollAxis::Both)`. Sticky pins to the *nearest* enclosing `scroll_view` — so a header can only stick while its table scrolls sideways if one scroller owns both axes. On web an `overflow: Hidden` between the element and its scroller also counts (CSS makes it a scroll container), so keep clipping ancestors outside the scroller.

**Typography**: `font_family` (`FontFamily::System(String)`, a CSS-style stack; `FontFamily::Monospace`, the platform's fixed-pitch face; or a registered `Typeface`; `"system-ui, sans-serif"` coerces), `font_weight`, `font_style`, `line_height`, `letter_spacing`, `text_align`, `underline` (bool), `strikethrough` (bool), `text_transform`.

**Visual**: `opacity`, `overflow`, `overscroll_behavior`, `object_fit`, `object_position`, `shadow`, `background_gradient`, `transform` (`Vec<Transform>`), `transform_origin`.

`overscroll_behavior` (`OverscrollBehavior::{Auto, Contain, None}`) governs what a scroll gesture does when it runs out of content, and only means anything on a scrolling surface. `Contain` stops the gesture chaining outward — the declarative fix for a horizontal scroller whose left-edge swipe becomes the browser's "back". `None` also suppresses the platform's edge effect (web: no chaining; iOS: `bounces = false`; macOS: no elasticity; Android: `OVER_SCROLL_NEVER`). On Android, as on the web, a drag goes to the innermost scroller that can move that way; one already at its edge leaves it to the scroller around it unless it is `Contain` or `None`.

**Interaction**: `cursor` and `user_select` (desktop/web; touch backends no-op — to make a `text` selectable, including on Android and iOS, use `text(selectable = true)`), and `pointer_events` (every backend: `None` passes taps through to what is underneath).

**Tap area** (idea-ui's `Button`, `IconButton`, `Checkbox` indicator and `Radio` ring have a 44 pt one on phones, released from `Md` up; `idea_ui::touch::no_tap_area()` opts out, while `touch_target` grows the box instead): `hit_slop_top`, `hit_slop_right`, `hit_slop_bottom`, `hit_slop_left` and `min_hit_size` (`Length`s; shorthands `hit_slop`, `hit_slop_horizontal`, `hit_slop_vertical`) make a control's tap area reach past its box without changing layout, painting or scroll extents: a press that lands just outside the box goes to the nearest press owner (pressable, button, link, toggle, text field, view with `on_touch`) whose tap area covers it. Each side reaches by the larger of its `hit_slop_*` and half of what the box lacks of `min_hit_size`, at most 64 px; only `Px` counts. A view's own box beats another view's slop, a small button inside a pressable row beats the row, slop never reaches outside a clipping ancestor (`overflow: Hidden`, a scroller's viewport) or another layer (a popover), and it applies only where the owner at the press point inside the box is the view itself (something covering it blocks it). It does nothing on sliders, scrollers or embedded content. Web, iOS and Android act on these fields (on iOS the outermost framework hit test resolves it and UIKit delivers the touch to that view; the finger's own location is kept, and only a primary press, not hover or a secondary click, uses it; on Android the activity window decides once when a primary press begins and moves that pointer's coordinates into the control's box for the gesture, so pressed state, focus, long press and an ancestor scroller's interception work as on the box, `on_touch` handlers still hear the finger's own position, a scroll that starts in the reach follows the finger on any axis an ancestor can scroll, and a press the activity window never sees, a system dialog, uses boxes only). On web the press reaches the control as one on its box (a drag handle pressed in its slop by a finger inside a scroller can't stop the browser's scroll, so the scroll wins and the handle hears `Cancelled`; a browser without `@property`, Safari before 16.4 or Firefox before 128, uses boxes only).

Key enums (defaults marked):

- `Length`: `Px(f32)`, `Percent(f32)`, `Auto` — bare `16` / `16.0` coerce to `Px`; `Length::pct(50.0)` for percent.
- `FlexDirection`: **Column**, Row, ColumnReverse, RowReverse (column default, like React Native).
- `FlexWrap`: **NoWrap**, Wrap, WrapReverse.
- `JustifyContent`: **FlexStart**, FlexEnd, Center, SpaceBetween, SpaceAround, SpaceEvenly.
- `AlignItems`: FlexStart, FlexEnd, Center, **Stretch**, Baseline.
- `AlignContent`: **FlexStart**, FlexEnd, Center, Stretch, SpaceBetween, SpaceAround.
- `AlignSelf`: **Auto**, FlexStart, FlexEnd, Center, Stretch, Baseline.
- `FontWeight`: Thin, ExtraLight, Light, **Normal**, Medium, SemiBold, Bold, ExtraBold, Black.
- `FontStyle`: **Normal**, Italic.
- `TextAlign`: **Left**, Right, Center, Justify.
- `TextTransform`: **None**, Uppercase, Lowercase, Capitalize.
- `Overflow`: **Visible**, Hidden (no `Scroll` — scrolling needs the `scroll_view` primitive).
- `ObjectFit`: Fill, **Contain**, Cover (image primitive only).
- `ObjectPosition`: **Center**, Top, Bottom, Left, Right, TopLeft, TopRight, BottomLeft, BottomRight (image primitive only). Where the fitted image sits: under `Cover` it picks which edge is kept (`Top` keeps the top of a hero photo), under `Contain` where the letterbox gap goes; `Fill` ignores it. One-edge values centre the other axis, as CSS `object-position: top`. Every backend crops the same pixels.
- `Cursor`: **Auto**, Default, Pointer, Text, Wait, Progress, Help, NotAllowed, Move, Grab, Grabbing, Crosshair, ColResize, RowResize, EwResize, NsResize.
- `UserSelect`: **Auto**, None, Text, All.
- `PointerEvents`: **Auto**, None.
- `BorderStyle`: **Solid**, Dashed, Dotted. Draws nothing until a side has a width. Dash and dot lengths scale with the border width (a dash is 3× the width, a dot is one width round) and are the same on every backend.
- `Easing` (transitions): Linear, **Ease**, EaseIn, EaseOut, EaseInOut, CubicBezier(x1, y1, x2, y2). In a `transitions` block the last is `transform: 350ms cubic_bezier(0.32, 0.72, 0.0, 1.0)`; every backend that animates the property plays those exact points. That one is close to an iOS screen push.
- `Transform`: TranslateX(Length), TranslateY(Length), Scale(f32), ScaleXY { x, y }, Rotate(f32 deg), SkewX(f32), SkewY(f32).
