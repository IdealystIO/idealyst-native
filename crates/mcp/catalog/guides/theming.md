+++
title = "Theming and Light/Dark Mode"
order = 45
tags = ["theme", "style", "dark-mode", "light-dark"]
+++

# Theming and Light/Dark Mode

Light/dark mode and app-wide reskins work the same way at every level of the
stack: install a **theme** (one plain struct of design tokens) once at startup,
swap it at runtime, and every styled surface re-resolves automatically. This is
NOT an idea-ui-only facility:

- **Any app** — including one built on bare `idealyst` primitives — themes
  through the `idea-theme` crate's generic runtime (`install_theme`,
  `set_theme`, `install_themes`) plus token-referencing `stylesheet!` rules.
  That path, with a complete light/dark example and the signal-driven swap
  pattern, is covered in the [[styling]] guide (and the `dark_mode_toggle`
  recipe — `describe(kind: "recipe", name: "dark_mode_toggle")`).
- **idea-ui apps** get a richer, typed layer on top: every idea-ui component
  reads its colors, spacing, radii, and type scale from an installed
  `IdeaTheme`. This guide covers that concrete API (`install_idea_theme`,
  `light_theme`, `dark_theme`, `app_theme!`, …). Customizing the look of the
  whole component set is done by installing a theme, not by styling components
  one by one.

## The theme is one struct

`IdeaThemeDefaults` holds every token idea-ui components consume, as public fields:

- `colors` — non-intent neutrals: `background`, `surface`, `surface_alt`,
  `control`, `text`, `text_muted`, `text_inverse`, `border`, `border_hover`,
  `border_strong`, `focus_ring`, `overlay`. Three of them are the surfaces:
  `surface` is the primary one (pages, cards, dialogs), `background` the
  secondary one (the ground behind it), and `control` the fill of what is
  set on a surface and is not coloured (a field, a select, an outlined
  button, a card), kept a step apart from `surface` so those read against
  it. `surface_alt` is a wash
  (hover, selection, a well), not a surface. Plus `table_header`, the one component-scoped
  color: the `Table` header band (`<th>` cells). It defaults to the
  `surface_alt` value, so the stock look is unchanged, but it exists as its own
  token so retinting table headers doesn't drag cards, field wells, and row
  hover along with it. The `Table` row tones are component-scoped too:
  `table_row_highlight`, `table_row_warning`, `table_row_danger` and a
  `_hover` variant of each (`color-table-row-warning-hover`, …), read by
  `TableRow(tone = …)`. They are opaque by contract — unlike the dark
  theme's translucent intent `soft_bg` slots — because a frozen column slides
  over the columns behind it; keep any override opaque.
  `table_surface` (`color-table-surface`) is a framed `Table`'s own fill: its
  frame, its frozen columns, its rows behind a drag, and its `TableCards`
  cards. It follows `surface` (a theme that recolours `surface` moves its
  tables with it) until you set it; set it to fill framed tables apart from
  the page (white tables on a grey page). A `Plain` table has no
  fill of its own and keeps `surface`. Row tones, the footer and hover still
  tint frozen cells over it.
- `intents` — the seven semantic palettes (`primary`, `secondary`, `neutral`,
  `success`, `danger`, `warning`, `info`), each an `IntentColors` with six slots
  (`solid_bg`, `solid_text`, `soft_bg`, `soft_text`, `fg`, `border`).
- `palette` — twelve general-purpose hues with no semantic meaning (`red`,
  `orange`, `amber`, `yellow`, `lime`, `green`, `teal`, `cyan`, `blue`,
  `indigo`, `violet`, `pink`), each an `IntentColors` with the same six slots.
  For color that *categorizes* rather than means something — see
  [Palette hues](#palette-hues) below.
- `effects` — the colors of shadows, glows and the accent gradient: `shadow`
  (raised surfaces), `glow_<intent>` for each of the seven intents, and
  `gradient_start` / `gradient_mid` / `gradient_end` / `gradient_text`. See
  [Effects](#effects--glows-colored-shadows-the-accent-gradient).
- `spacing` — `xs`/`sm`/`md`/`lg`/`xl`/`xxl` (`f32`).
- `radius` — `sm`/`md`/`lg` (`f32`). There is no `pill` field: the
  `radius-pill` token is "fully round", resolved against each box.
- `typography` — per-variant font sizes (`body_size`, `h1_size`, …), all `f32`.
- `font` — the default body `FontFamily`.

`light_theme()` and `dark_theme()` each return a fully populated
`IdeaThemeDefaults` you can use as-is or as a starting point.

## Install a theme — required before render

A theme must be installed **once, before the first render**, even if it never
changes. Nothing renders correctly until it is.

```rust
use idea_ui::{install_idea_theme, light_theme};

install_idea_theme(light_theme());
```

Component styles need no separate install: each component composes its slot
sheets the first time it renders, against whatever theme is active. This one call
is the entire setup for an app that doesn't need custom modifiers.

## Tweak individual tokens

Mutate the fields you care about on a built-in theme, then install it. Color
fields are `Tokenized<Color>`; scales are plain `f32`.

```rust
use idea_ui::{install_idea_theme, light_theme, Tokenized};
use idealyst::Color;

let mut theme = light_theme();
theme.intents.primary.solid_bg = Tokenized::Literal(Color("#0066ff".into()));
theme.colors.table_header = Tokenized::Literal(Color("#e8edf5".into()));
theme.radius.md = 10.0;
theme.spacing.lg = 20.0;
theme.typography.body_size = 15.0;
install_idea_theme(theme);
```

Note: the string name in `Tokenized::token("…", …)` is **cosmetic**. Each field
is keyed by its own fixed canonical name (`intent-primary-solid-bg`,
`spacing-lg`, …) regardless of what you pass, in both directions:

- On install, the field's value is registered under the canonical name, so a
  typo'd token name can't silently no-op your change.
- On read, component sheets reference the canonical name, so a literal override
  still resolves through the token — on web it emits
  `var(--intent-primary-solid-bg, #0066ff)`, not a baked `#0066ff`.

The second half is what keeps a customized theme swappable at runtime: a color
baked as a literal into a component's class can never repaint, so the app would
paint the canvas dark while every button and heading kept its light color.
`Tokenized::Literal(...)` is therefore a complete override — you never need to
restate a token name to keep light/dark working.

## A fully custom theme

For a distinct brand you have two options.

**Bundle a base with `app_theme!`** — the simplest path. It wraps a base theme and
lets you attach custom modifier tones:

```rust
use idea_ui::app_theme;

app_theme! {
    pub BrandTheme {
        idea: IdeaThemeDefaults,
    }
}

install_idea_theme(BrandTheme { idea: my_customized_defaults });
```

**Implement `IdeaTheme` directly** on any `'static` struct when you want full
control over how tokens are produced. The trait's required getters are `colors`,
`intents`, `palette`, `effects`, `spacing`, `radius`, `typography`; `font_family`,
`hover_overlay`, `pressed_overlay` and `extension_tones` have defaults you can
override to ship a brand face, tuned state layers or app tones.

The state layers are what a clickable control shows under the pointer. A Ghost
or Outlined button paints `hover_overlay` / `pressed_overlay` over its
transparent rest; a Soft button on one of the seven intents steps its own wash
deeper, to `intent-<intent>-soft-bg-hover` / `-pressed`. Those are the intent's
`soft_bg` with the overlay laid over it, computed by the theme as it installs
(so they follow a light/dark swap and a tuned overlay); name them with
`canonical_color` in a restyle. Filled buttons, and a Soft button on a custom
tone, dim their opacity instead.

### Themes the design tools can draw with

`light_theme()` and `dark_theme()` are data the design tools read from source,
as `idea_theme::idea`. Write your own the same way, one `#[theme]` fn per mode
that takes the rest from idea's with `..`, and a design draws in it too, named
`app::acme`, with no build:

```rust
use idea_ui::{dark_theme, light_theme, IdeaThemeDefaults, IntentColors, Intents};
use idealyst::theme;

#[theme(name = "acme", mode = "light", scheme = "light")]
pub fn acme_light() -> IdeaThemeDefaults {
    let base = light_theme();
    IdeaThemeDefaults {
        intents: Intents {
            primary: IntentColors { solid_bg: "#0066ff".into(), ..base.intents.primary },
            ..base.intents
        },
        ..base
    }
}

#[theme(name = "acme", mode = "dark", scheme = "dark")]
pub fn acme_dark() -> IdeaThemeDefaults {
    let base = dark_theme();
    IdeaThemeDefaults {
        intents: Intents {
            primary: IntentColors { solid_bg: "#4d94ff".into(), ..base.intents.primary },
            ..base.intents
        },
        ..base
    }
}

install_idea_theme_schemes(acme_light(), acme_dark());
```

The fn's body is data: values, `const`s, `..` and `derived!(…)` (a colour made
from the theme's others when it installs). Arithmetic, `if` and `.with(…)` are
compile errors. The attribute changes nothing about how the theme installs.

## Light / dark and runtime swaps

Swap the active theme at any time with `set_idea_theme(...)`. For a toggle driven
by a signal, `install_idea_theme_reactive` re-runs its selector whenever a signal
it reads changes — no hand-rolled effect required:

```rust
use idea_ui::{dark_theme, install_idea_theme_reactive, light_theme};
use idealyst::signal;

let dark = signal(false);
install_idea_theme_reactive(move || if dark.get() { dark_theme() } else { light_theme() });
// flipping `dark` now re-themes the whole app.
```

Because component stylesheets read tokens through the installed theme, a swap
re-flows every styled surface automatically — there is no per-component wiring.
Do NOT hand-roll a palette struct with per-node `if dark {...}` color switching —
that forfeits the automatic re-flow and scatters the theme across call sites.
See [[color_scheme]] for the platform's light/dark default, useful for picking the
initial theme without a flash.

### Following the system: `Auto`

`install_idea_theme_schemes(light, dark)` installs a pair and starts the app in
`ColorScheme::Auto`: the member matching the OS is active, and when the OS
switches (the macOS sunset schedule, iOS Control Centre, Android's dark theme, a
browser following the OS) the other member takes over, with no reload. An
Appearance setting maps onto `set_idea_color_scheme`:

```rust
set_idea_color_scheme(ColorScheme::Auto);  // follow the OS, live
set_idea_color_scheme(ColorScheme::Dark);  // stay dark whatever the OS does
```

Installing a theme of your own (`install_idea_theme`, `set_idea_theme`,
`install_idea_theme_reactive`) ends the following. App-local colours layered on
the theme (tokens pushed with `update_tokens`) follow the same switch through
the `system_color_scheme()` signal:

```rust
effect!({
    let dark = system_color_scheme().get() == ColorScheme::Dark;
    update_tokens(&brand_tokens(dark));
});
```

Apps not using idea-ui components get the same swap semantics from the generic
layer directly: `idea_theme::set_theme(...)` for an event-driven swap, or
`idea_theme::install_themes(active, &[("light", LIGHT), ("dark", DARK)])` with a
`Signal<String>` for a fully signal-driven one. See [[styling]] and the
`dark_mode_toggle` recipe.

## Read the theme back — token editors and generated UI

Tokens are readable as well as writable, which is what a theme editor (or any
tool that generates one control per token) is built on.

`token_descriptors()` enumerates the vocabulary as data — every token with an
accessor, in declaration order:

```rust
use idea_theme::{token_descriptors, TokenKind};

for d in token_descriptors() {
    // d.name       "color-table-header"      — the registry key
    // d.path       "color.table_header"      — how a stylesheet! names it
    // d.namespace  "color"                   — the grouping to lay out by
    // d.field_path Some("colors.table_header") — the IdeaThemeDefaults field
    // d.kind       TokenKind::Color          — which control to render
}
```

`idealyst::token_value(name)` reads the value the app is CURRENTLY painting
(not the base palette's default), so a control seeds with the live theme:

```rust
use idealyst::{token_value, update_tokens, TokenEntry, TokenValue, Color};

let current = token_value("color-table-header");
update_tokens(&[TokenEntry {
    name: "color-table-header",
    value: TokenValue::Color(Color("#e8edf5".into())),
}]);
```

`update_tokens` is the live-edit path: only effects that read the tokens you
name re-run, so editing one token does not re-apply the whole tree.

Two caveats worth designing around:

- **`token_descriptors()` is the STATIC vocabulary** — it lists what has an
  accessor. Extension tokens (a `tone!`'s `tokens = [...]` block) reach the live
  world through their theme's `tokens()` and have no accessor to be described by.
  Pair the descriptors with `idealyst::token_names()`, which enumerates the
  live per-world table, to reach those too. They have no `field_path`, so
  generated source has to emit a token list for them rather than a field
  assignment.
- **Only tokenized values move.** Component sheets also carry hand-written
  literals (a `1.0` border width, a fixed `opacity`). Those are not tokens and
  will not respond to an edit — editing a theme is not editing every rule.

`field_path` is what makes "export this theme as source" mechanical: prepend a
binding and it is an assignable place expression.

```rust
let mut theme = light_theme();
theme.colors.table_header = Tokenized::Literal(Color("#e8edf5".into()));
install_idea_theme(theme);
```

`radius-pill` is the one token with `field_path: None` — "fully round" is a
property of the box, not a number a theme picks, so `Radius` has no field for it
and codegen must skip it.

### The ready-made editor

`idea-theme-editor` is that tool, built: a `ThemeEditor` component that renders
one control per token, commits each edit live, and carries the whole
import/export surface as plain methods.

```rust
use idea_theme_editor::{ThemeDraft, ThemeEditor};

#[component]
fn DevPanel() -> Element {
    // After install_idea_theme — `from_live` reads the token table.
    let draft = ThemeDraft::from_live();
    ui! { ThemeEditor(draft = draft) }
}
```

- `draft.to_json()` / `draft.load_json(&text)` — the save format, a flat
  `name → text` object covering every token (extension tokens included).
  A load is all-or-nothing: a file with one bad value applies nothing.
- `draft.to_rust()` — the EDITS as source, ready to paste.
- `draft.revert()` — back to the values the draft opened with.

It is a separate crate, not an idea-ui feature, so an app that doesn't want a
control panel in its bundle simply doesn't depend on it. The panel renders
controls only — file dialogs and clipboards belong to the app.

One sharp edge if you drive `ThemeDraft` yourself: signal writes stage until the
world flushes, so `entry.text.set(t)` followed by `draft.commit(name)` in the
same turn applies the text from *before* `t`. From an input handler use
`commit_text(name, &t)`, which takes the text you already have.

## Palette hues

Intents mean something (`danger` is "destructive"), and a theme may retint
them. Some components need color that means nothing: an avatar placeholder, a
tag a user colored, a badge per project. For those the theme carries a separate
`palette` block of twelve hues, reached as built-in tones:

```rust
use idea_ui::{tone, variant, Avatar, Tag};

ui! {
    Avatar(initials = "AL", tone = tone::Violet)
    Avatar(initials = "AL", tone = tone::Violet, variant = variant::Filled)
    Tag(label = "design", tone = tone::Teal)
}
```

Each hue has the same six slots as an intent. `solid_bg` + `solid_text` is a
filled background and its contrast color; `soft_bg` + `soft_text` is the tinted
pair. In both stock themes every hue's text slot is legible on its own
background (WCAG AA, pinned by a test), so `variant::Filled` and
`variant::Soft` are both safe for text on a hue. Because the palette is its
own block, retinting `danger` never recolors a red avatar.

`tone::palette_from_seed(s)` picks a hue from any string, the same hue every
time, on every platform and build. Use it for a stable per-user color:
`Avatar(initials = …, tone = tone::palette_from_seed(&user.id))`.
`tone::palette_hues()` lists the twelve in order.

**Which components take them.** The categorization components — `Avatar`,
`Tag` and `Chip` — have the hues in their default sheets. The other
tone components (`Button`, `Alert`, `Switch`, …) stay on the seven intents by
default, because each tone is pre-rendered into the shipped CSS for every
variant, and adding twelve hues to every component would add roughly 260 KB
(uncompressed) of CSS to every app. To use a hue on all of them, register it:
`idea_ui::register_tone(tone::Teal)` at boot (or list it in `app_theme! { tones: [...] }`)
— every tone-aware component then draws it. A tone nothing registered renders
that component's default appearance, and debug builds warn once.

Override a hue like any other field: `theme.palette.blue.solid_bg = …`. From a
`stylesheet!`, the tokens are `t.palette.<hue>.<slot>()` (token names
`palette-<hue>-<slot>`).

## Effects — glows, colored shadows, the accent gradient

`theme.effects` holds the colors of everything that glows or casts. Components
own the *geometry* (offset, blur, gradient angle) and take only the *colors*
from the theme, as tokens:

| Field | Token | Used by |
| --- | --- | --- |
| `shadow` | `effect-shadow` | The resting drop shadow of raised surfaces (`Card` `Elevated`) |
| `glow_primary` … `glow_info` | `effect-glow-<intent>` | The glow a Filled (or Gradient) `Button`/`IconButton` casts while hovered or pressed, by tone |
| `gradient_start`, `gradient_mid`, `gradient_end` | `effect-gradient-*` | The accent gradient: `variant::Gradient`, or your own sheets |
| `gradient_text` | `effect-gradient-text` | Text drawn on the gradient |

The stock themes set every glow **fully transparent**. The glow is still
declared on the components, so the stylesheet is identical across themes and
only the token value changes. A theme lights the glows by giving them a color:

```rust
let mut theme = dark_theme();
theme.effects.glow_primary = Color("rgba(255, 43, 214, 0.95)".into()).into();
theme.effects.shadow = Color("rgba(255, 43, 214, 0.28)".into()).into();
install_idea_theme(theme);
```

The glow fades in and out (`shadow_transition` on the button sheets). Only
Filled and Gradient surfaces glow: their opaque fill hides the shadow's
interior on every backend. The seven semantic tones map to their intent's glow;
the palette hues and custom tones cast none unless the tone overrides
`Tone::glow`.

**`variant::Gradient`** paints the accent gradient with `gradient_text` on top.
It is opt-in rather than built in, for the same CSS-size reason as the palette
hues. Add it to Button with a restyle at boot:

```rust
ButtonStyles::restyle(|s| s.tone_variant(ButtonVariant::Gradient, &variant::Gradient));
// …then: Button(label = "Launch".into(), variant = variant::Gradient, …)
```

From a `stylesheet!`, the tokens are `t.effect.<field>()`: a `Shadow` or
`GradientStop` color can be a token like any other color, and it follows a
theme swap.

```rust
shadow: Shadow { x: 0.0, y: 0.0, blur: 12.0, color: t.effect.glow_primary() },
```

Box shadows render on web, iOS, macOS, Android and the GPU backends. Android
draws an elevation shadow, which always falls downward, so a centered glow
there reads as a soft drop shadow. Windows and Linux draw none, so a glow
there is simply absent while every color still re-themes.

## Custom tones

The seven built-in intents cover most needs, but you can add your own semantic
palette (a "tone") with the `tone!` macro and list it in your theme:
`app_theme! { pub MyTheme { idea: IdeaThemeDefaults, tones: [Brand] } }`.
Installing that theme registers the tone, and that is all it takes:
`Button(tone = Brand)`, `Tag(tone = Brand)`, `Field(tone = Brand)` and every
other tone-aware component draw it, in every variant, and it premints with the
rest. An app without its own theme type registers the tone directly with
`idea_ui::register_tone(Brand)` at boot — `idea_ui` re-exports it, so no direct `idea-theme`
dependency is needed. Apps that only need to retune existing colors
never touch this — it's for adding *new* palettes, not editing existing ones.

## Restyling components and adding variants

The theme sets values; components are restyled through their slots. Every idea-ui
component declares its styled sections with `component_styles!` (`ButtonStyles`,
`FieldStyles`, `TableStyles`, …): restyle a slot app-wide at boot, add your own
variant value (`ButtonVariant::define("raised")` plus a restyle arm), change an
axis default (`FieldStyles::set_default(FieldAppearance::Contained)`), or override
a slot on one element through its `styles` prop. Restyles compose into the slot
sheets, so they premint, and installing or swapping a theme leaves them in place.
See [[design-systems]] for the whole surface and a full brand example.

## Reference theme tokens from your own stylesheet

The sections above customize the *theme*. This one is the other direction: you're
writing your **own** `stylesheet!` for an app-specific layout (a custom sidebar,
say) and you want it to track the installed theme's colors — no hardcoded palette.

**Name the token through the binding in your block header.** Declare the theme in
the sheet's `<…>` slot and the block's `(t)` is the token vocabulary — every token
is a path, not a string:

```rust
use idea_ui::IdeaThemeRef;

stylesheet! {
    Sidebar<IdeaThemeRef> {
        base(t) {
            background: t.color.surface(),
            border_color: t.color.border(),
            color: t.intent.primary.fg(),
            padding: t.spacing.lg(),
            border_radius: t.radius.md(),
        }
    }
}
```

**The accessor path is the token name**: `t.color.surface()` is `color-surface`,
`t.intent.primary.fg()` is `intent-primary-fg`, `t.spacing.lg()` is `spacing-lg`.
So the vocabulary is the token table — reach for autocomplete on `t.`, and a typo
(`t.color.surfaze()`) fails the build. That matters more than it sounds: a
misspelled *string* used to compile fine and render its fallback forever, which is
exactly what two sheets in this repo were doing before the typed path landed.

The reference itself is unchanged — each accessor returns the same
`Tokenized::Token { name, fallback }` a hand-written `Tokenized::token(…)` builds,
with the fallback pulled from idea-theme's base palette rather than restated by
you. At runtime the installed theme's value wins over the fallback, so a reskin (or
a light/dark swap) re-flows the stylesheet with zero changes to it. The theme stays
the single source of truth.

The namespaces are `t.color.*` (neutrals), `t.intent.<intent>.<slot>()` (the seven
intents × six slots), `t.palette.<hue>.<slot>()` (the twelve palette hues × the
same six slots), `t.spacing.*`, `t.radius.*`, and `t.typography.*_size()`.

**Don't guess a token — ask.** `list(kind: "token")` returns the whole vocabulary as data
(`name`, `path`, `accessor`, `value_type`, `default_value`); `describe(kind: "token")`
takes either spelling (`spacing-md` or `spacing.md`) and hands back the accessor
to write. `search` matches both spellings too, so a token you know by its old
string name resolves to its accessor. The same slice drives token completion in
the VS Code extension.

Outside a `stylesheet!` — component code assembling `StyleRules` by hand — call
`tokens()` for the same namespace:

```rust
use idea_ui::tokens;

let rules = StyleRules {
    gap: Some(tokens().spacing.sm()),
    background: Some(tokens().color.surface()),
    ..Default::default()
};
```

For a token name only known at runtime (author-supplied, read from data), the
string-driven `theme_color(name)` / `theme_length(name)` functions remain. They're
runtime-checked: an unknown name yields a transparent/0px fallback and warns in
debug builds.
