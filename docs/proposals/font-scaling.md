# Proposal: follow the OS text-size setting

> **Status:** proposed on 2026-12-10 (LumiTask #2835). Nicho answered the
> open questions on 2026-12-10 and took every recommendation: on by
> default, `max: 2.0` with no floor, the iOS curve per text style, and
> questions 3–5 left for later. Phases 1–3 and phase 4's web and GPU
> hosts are built; Windows and Linux wait for a test run (#3026). The user-facing description is
> [accessibility.md § Text size](../accessibility.md#text-size).
>
> **One change from §2 and §5 as built:** the effective size is applied
> once, in the vocabulary, at the style apply seam
> (`runtime_vocabulary::text_scaling`), not separately in each backend's
> text apply. The resolved rules still stay in authored px, a backend
> that scales text itself (web) opts out with
> `StyleOps::scales_text_itself`, and the platform curve still comes from
> the backend, as the `TextScaler` it reports. Each native backend then
> draws what it receives, so the clamp maths has one call site, not one
> per backend. A change re-applies through the cohort driver and the
> style effects subscribing to the text-scale signals directly, rather
> than through a theme version bump. Raw static rules that carry text
> join the cohort for this. A text node with no size, or no style at
> all, is scaled from the backend's unstyled size in the same place
> (`StyleOps::unstyled_font_size`), and styled runs scale there too, so
> Android's unstyled default became dp rather than sp.
>
> **Web, as built (Nicho, 2026-12-13):** not `rem` (§7): a `rem` can't be
> derived from a theme-token size, which is most of idea-ui's type
> ladder. Each px text length lowers to `calc(<px> * var(--iy-ts, 1))`,
> and the backend sets `--iy-ts` on the document from a `font-size:
> medium` probe, with the app's clamp already applied, so
> `set_text_scaling` is one variable write and nothing re-mints.

Phones, Windows and browsers let the user ask for bigger (or smaller)
text: Dynamic Type on iOS, Font size on Android, Text size on Windows, the
default font size in a browser. An idealyst app ignores that today on
iOS, ignores it for most text on Android, and ignores it on web. This
document proposes how the framework follows the setting, how an app and a
single text limit it, how a change at runtime reaches the screen, and how
each backend gets its numbers from the platform.

Nicho asked for something like React Native's min and max scale on text.
The direction filed on #2835 (follow the OS by default, scale through the
platform's own curve, an app-wide clamp, a per-text override, a reactive
scale, text only) is the starting point. This document keeps it, with
four changes found while checking it against the code:

1. **Line height and letter spacing scale with the font.** idea-ui states
   line heights in px (`body` is 22px over a 15px font), so scaling only
   `font_size` overlaps lines at large sizes.
2. **The scaling happens in the backend's text apply, not in style
   resolution.** Web gets its scaling from CSS (`rem`), so the resolved
   `StyleRules` must stay in authored px; one shared function does the
   clamp maths for every native backend.
3. **The per-text override is one style property, `font_scale`**, with
   `Max(f32)` and `Fixed`. React Native's `minimumFontScale` is a
   shrink-to-fit setting, not an accessibility floor, so there is no
   per-text minimum.
4. **iOS scales each size along the curve of its nearest Apple text
   style**, so a 34pt title grows less than 17pt body, as it does in
   Apple's apps and as Android 14 does by design.

Sources read: `crates/runtime/shared/src/style.rs` (`StyleRules`,
`Length`), `docs/styling.md` (variants and overrides),
`crates/backend/ios/core/src/{style.rs,font.rs,style_diff.rs}`,
`crates/backend/ios/mobile/src/imp/{app_state.rs,styled_text.rs}`,
`crates/backend/android/mobile/src/{lib.rs,imp/style.rs}`,
`crates/backend/android/mobile/runtime/kotlin/io/idealyst/runtime/{RustLabel.kt,RustCodeBlock.kt}`,
`crates/tools/run/android/templates/AndroidManifest.xml`,
`crates/css/src/lib.rs`, `crates/backend/macos/src/imp/text_style.rs`,
`crates/backend/windows/src/{lib.rs,font.rs}`,
`crates/gpu-backend/engine/src/style_convert.rs`,
`crates/gpu-backend/text/src/layout.rs`,
`crates/runtime/shared/src/{host.rs,app_state.rs,text_defaults.rs}`,
`crates/runtime/vocabulary/src/{app_input.rs,theme.rs,style_attach.rs,robot.rs}`,
and the idea-ui components that size text (`typography.rs`, `tabs.rs`,
`pagination.rs`, `calendar.rs`, `avatar.rs`, `table/`).

## 1. Today

There is no public API, and each backend does something different with
the same `font_size: 15.0`.

| Backend | How `font_size` reaches the view | Follows the OS? |
|---|---|---|
| iOS | `systemFontOfSize:weight:` or `fontWithName:size:` with the px value (`ios/core/src/style.rs`, `font.rs`). An unstyled label gets 17pt. | No. Dynamic Type is ignored everywhere. |
| Android | `setTextSize(COMPLEX_UNIT_DIP, size)` (`imp/style.rs`). An unstyled label keeps the `TextView` default, which is 14**sp**. `RustCodeBlock.setFontSizeSp` uses SP. | Only unstyled labels and code blocks. A screen with styled and unstyled text scales half of it. |
| Android, at runtime | The manifest lists `fontScale` under `configChanges`, so the Activity is not recreated. `notify_config_changed` schedules a layout pass and re-reads the color scheme, nothing else. | No. Even the SP text keeps its old pixels until the next restyle. |
| Web | `font-size: 15px` (`crates/css` `length_css`). | No. The browser's font-size setting moves `rem`, and nothing is in `rem`. |
| macOS | `NSFont` at the px value (`macos/src/imp/text_style.rs`). | There is no system setting to follow. |
| Windows | A GDI / DirectWrite font with `lfHeight = -size` (`windows/src/font.rs`). The default comes from `SPI_GETNONCLIENTMETRICS` at 96 DPI. | No (to verify: "Make text bigger" may already enlarge that default message font). |
| GPU engine | `style_convert` copies the px into the text layout (`gpu-backend/text`). | No. |

Line height (`line_height: Option<Tokenized<f32>>`) and letter spacing are
px on every backend.

The framework already follows two other OS settings live, and they are
the model for this one:

- **Reduce motion**: a backend calls
  `runtime_shared::app_state::report(AppStateChange::…)` from its platform
  callback, then flushes; `runtime_vocabulary::app_input::reduce_motion()`
  is a per-world `ReadSignal<bool>` seeded from the shared value and kept
  in step by an observer. The Robot's `set_appearance` holds it at a value
  for tests.
- **Color scheme**: `report_color_scheme` / `observe_color_scheme` /
  `force_color_scheme` in `runtime_shared::host`, mirrored per world by
  `system_color_scheme()`. iOS follows it with a zero-size observer view's
  `traitCollectionDidChange:`; Android from `notify_config_changed`.

And a theme swap already restyles every mounted node without rebuilding
anything: static styles are enrolled in a per-world **cohort** that one
driver re-applies (`style_attach.rs`, `theme.rs`), every style effect reads
the theme's version signal, the driver re-publishes the default text font,
and iOS's `layout_affecting_key` puts the resolved font size in the key so
a changed size re-measures. A text-scale change needs exactly that path.

## 2. The scaling model

### The scaler

The platform answers one question: *at the user's setting, how big is
text the app designed at `size`?* The answer is not always `size × k`.

| Platform | Setting | Curve |
|---|---|---|
| iOS | `UIApplication.preferredContentSizeCategory` (xS … xxxL, then five accessibility sizes); change notice `UIContentSizeCategoryDidChangeNotification`, or `traitCollectionDidChange:` | `UIFontMetrics(forTextStyle:)` `scaledValueForValue:compatibleWithTraitCollection:`. Each text style has its own curve: body goes 17 → 53pt at AX5 (about 3.1×), large title 34 → 60pt (about 1.8×). |
| Android | `Configuration.fontScale` (0.85–1.3 before 14, up to 2.0 on 14) | Before 14: linear, `sp × fontScale`. On 14+: nonlinear above about 1.0, small sizes grow more than large ones. `TypedValue.applyDimension(COMPLEX_UNIT_SP, …)` applies it; `FontScaleConverterFactory.forScale(f)` (API 34) gives the curve for any factor. |
| Web | The browser's default font size, as the root `font-size` (16px by default) | Linear in `rem`. |
| Windows | `UISettings.TextScaleFactor` (1.0–2.25), event `TextScaleFactorChanged` | Linear. |
| macOS | none for third-party apps | 1×. |
| Linux (GNOME) | `org.gnome.desktop.interface text-scaling-factor` | Linear. |

So the framework models the platform's answer as a function, the way
Flutter's `TextScaler` does:

```rust
/// The user's text-size setting as the platform applies it. Cheap to
/// clone; equal when the platform reports the same setting.
#[derive(Clone)]
pub struct TextScaler { /* factor + the platform's curve */ }

impl TextScaler {
    /// The platform's size for text designed at `size` px.
    pub fn scale(&self, size: f32) -> f32;
    /// The setting as one number (Android's `fontScale`, iOS body
    /// ratio, the browser's root size / 16): for display and logs,
    /// never for sizing text.
    pub fn factor(&self) -> f32;
    pub const NONE: TextScaler;   // scale(s) == s
    pub fn linear(factor: f32) -> TextScaler;
}
```

Each backend builds its `TextScaler` from the platform:

- **iOS**: map `size` to the nearest Apple text style at the default
  (Large) category: 11 caption2, 12 caption1, 13 footnote, 15
  subheadline, 16 callout, 17 body, 20 title3, 22 title2, 28 title1, 34
  largeTitle. Ask that style's `UIFontMetrics` to scale `size`. idea-ui's
  ladder lands near these sizes, so a heading grows the way a UIKit
  heading does. Memoize per size: an app uses a dozen sizes.
- **Android**: one JNI call per distinct size,
  `TypedValue.applyDimension(COMPLEX_UNIT_SP, size, metrics) / density`,
  memoized and dropped when the scale changes. That is the platform's own
  curve on every API level, including a future table change.
- **Web**: no scaler on the Rust side for sizing (CSS does it, see §7); the
  signal reports `linear(root px / 16)`.
- **Windows, Linux**: `linear(factor)`.
- **macOS, terminal, SSR, test hosts**: `TextScaler::NONE`.

### The clamp

A clamp is a bound on the **result**, relative to the designed size.
That is Flutter's `TextScaler.clamp`, and it works the same for a
nonlinear curve as for a linear one:

```
effective(size) = clamp(scaler.scale(size), size × min, size × max)
```

At Android 2.0, a 14px caption may scale to 28 and a 32px title to 44.
A `max` of 1.5 gives the caption 21 and the title 44 (it was already
under 48). The caption hits the cap, the title doesn't, and neither is
pushed onto a straight line.

`Fixed` text is `size`. One function in `runtime_shared` does this, used
by every native backend and the GPU engine, and it is the unit-tested
heart of the change (§8).

### What the result applies to

For one text node, with `f = effective(font_size) / font_size`:

- `font_size` → `effective(font_size)`.
- `line_height` (px) → `line_height × f`. Android 14 does the same for an
  sp line height; leading stays proportional to the glyphs.
- `letter_spacing` (px) → `letter_spacing × f`.
- Each styled-text run's own `font_size` gets its own `effective(run)`;
  runs inherit the node's `font_scale` override.

An unstyled text node scales its backend default size (iOS 17, Android's
14sp default, which already scales today) through the same function, so a
label with no style and a label with `font_size: 17` stay equal.

## 3. The app-wide setting

```rust
pub struct TextScaling {
    pub follow: bool,        // false: every text is Fixed
    pub min: Option<f32>,    // a floor on the result, × designed size
    pub max: Option<f32>,    // a ceiling on the result, × designed size
}

impl TextScaling {
    pub fn follow() -> Self;            // the default (see Q1, Q2)
    pub fn fixed() -> Self;             // ignore the OS setting
    pub fn min(self, m: f32) -> Self;
    pub fn max(self, m: f32) -> Self;
}

/// Set how this world's text follows the OS text size. Call it in the
/// root component, like `install_breakpoints`; calling it again later
/// restyles every text (an in-app "use system text size" switch).
pub fn set_text_scaling(scaling: TextScaling);
```

It lives in a per-world context beside the scale signal, so a second world
(an SSR request, a hosted window) has its own. Calling it at any time is
safe: the value is a signal and the restyle path below picks it up. It is
a runtime call rather than a field on the boot seam because an app may
want to change it from a settings screen, and the boot seam has no other
per-app styling knobs.

**Proposed defaults:** follow, no floor, `max: 2.0`.

- *Follow by default* is what Apple, Google and WCAG 1.4.4 (resize text to
  200%) ask for, and what an app gets on Android for every unstyled label
  already.
- *No floor*: a user who asked for smaller text gets it, as in every
  native app. React Native and Flutter have no floor either.
- *`max: 2.0`*: covers Android's whole range and WCAG's 200%; on iOS it
  stops body text at 34pt instead of 53pt at the largest accessibility
  size. An app that has checked its layouts at AX5 sets `.max(f32::INFINITY)`
  or leaves `max` out with `TextScaling { max: None, .. }`. This is Q2.

## 4. The per-text override

A style property, so idea-ui caps live in its stylesheets and an app can
restyle them once like any other property:

```rust
pub enum FontScale {
    /// Follow the app's scaling, but never past `m` × the designed size.
    Max(f32),
    /// Draw at the designed size whatever the OS setting.
    Fixed,
}

// StyleRules
pub font_scale: Option<FontScale>,   // None: the app's scaling
```

```rust
stylesheet! {
    tab_label(t) { font_size: t.typography.caption_size(), font_scale: FontScale::Max(1.3) }
    clock_face(t) { font_size: 64.0, font_scale: FontScale::Fixed }
}
```

**How it composes with the app clamp:** a text can only tighten it.
`Max(m)` gives `max = min(app.max, m)`; the app's floor still applies.
`Fixed` ignores both. A text cannot loosen the app's cap: an app that
chose 1.5 because its layouts break above that should not be overridden
by a component deep in a library.

The name follows the existing `font_*` fields and says what it limits.
It is a style property rather than a `text` prop because a cap belongs
with the size it caps, and because text inside a button or a tab is drawn
by the component's sheet, which an app restyles, not re-props.

On web `font_scale` lowers into the CSS of the same rule (§7). It is part
of `layout_affecting_key` (a cap changes the measured size).

### Where idea-ui caps

Most idea-ui components already size with `FitContent` and grow with
their text. The ones that don't are where the text sits in a box of fixed
height or in a fixed grid. Proposed:

| Component | Text | Cap | Why |
|---|---|---|---|
| `Tabs` (bottom bar style) | tab label | `Max(1.3)` | iOS and Android tab bars barely grow their labels; the bar's height is the screen's. |
| `Pagination` | page numbers | `Max(1.5)` | 32px fixed buttons. |
| `Calendar` | day numbers, weekday header | `Max(1.3)` | 36–40px cells in a 7-column grid. |
| `Avatar` | initials | `Fixed` | Sized to the circle, like an image. |
| `Tag`, `Chip` count/badge | count | `Max(1.5)` | Pills beside other text; they keep growing, slower. |
| `SegmentedControl` | segment label | `Max(1.5)` | UIKit caps its own segmented control. |
| `Table` (virtualized) | cells, header | `Max(1.5)` | Rows have a fixed `row_height` for virtualization. |
| `Typography`, `Button`, `Field`, `Select`, `Checkbox`, `Radio`, `Switch`, `Alert`, `Toast`, `Tooltip`, `Menu`, `List` | all | none | They grow with their text. |

Alongside the caps, phase 3 changes the fixed `height`s that hold text to
`min_height` where the component can grow (pagination buttons, calendar
cells at phone width), and lets `Table`'s default row height follow the
scaled body size.

## 5. The scale signal and runtime changes

```rust
/// The platform's text-size setting, followed live.
pub fn text_scale() -> ReadSignal<TextScaler>;
/// The app's scaling (set_text_scaling), followed live.
pub fn text_scaling() -> ReadSignal<TextScaling>;
/// What a text designed at `size` px draws at now, with the app's
/// scaling and an optional per-text cap: for text an app draws itself
/// (graphics, a canvas, a WebView it styles).
pub fn scaled_font_size(size: f32, cap: Option<FontScale>) -> f32;
```

Substrate, the same shape as the color scheme's:
`runtime_shared::host::{report_text_scale, observe_text_scale,
force_text_scale, text_scale}`, mirrored per world in
`runtime_vocabulary::app_input`, with a handler fallback for reads outside
`World::enter`. A backend reports once at boot and on each change, then
flushes.

**When it changes, nothing rebuilds.** The theme driver already re-applies
every enrolled static style and re-publishes the default text font when
the theme's version moves, and every dynamic style effect reads that
version unconditionally. The proposal folds the text scale and the app's
scaling into the same version bump (a change of either bumps it, in one
batch), so:

1. Each style effect re-runs and each cohort entry re-applies, against
   the same resolved `StyleRules` (a resolution-cache hit: the rules did
   not change).
2. The backend's text apply computes `effective(...)` with the new scaler
   and sets the new font, line height and spacing. Only text nodes do
   work; a view whose style has no text property returns early as today.
3. `layout_affecting_key` (and its equivalent on each backend) includes
   the **effective** font size, so every re-sized label is marked dirty
   and the next layout pass re-measures it. Boxes around it grow through
   ordinary flex layout.

Re-applying every style on a text-size change costs one theme swap. The
change is rare (the user visits Settings), so a narrower "text nodes only"
fan-out isn't worth a second registry.

The per-platform wiring:

- **iOS**: the existing appearance observer view's
  `traitCollectionDidChange:` also compares
  `preferredContentSizeCategory` and reports. (The trait fires for
  content size as well; `UIContentSizeCategoryDidChangeNotification` is
  the fallback if a test shows otherwise.)
- **Android**: `notify_config_changed` re-reads `Configuration.fontScale`
  (it already arrives there, `fontScale` is in `configChanges`), drops the
  memoized curve, reports. `RustLabel.Defaults` already keys its cache by
  font scale.
- **Web**: a hidden element sized `1rem` under a `ResizeObserver`: the
  browser setting moves the root size, the element resizes, the backend
  reports. No polling.
- **Windows**: `UISettings.TextScaleFactorChanged` (a WinRT event, posted
  back to the UI thread).

**The Robot** gets `set_text_scale(factor | null)`, like
`set_appearance`: it holds the scaler at a factor for a test and releases
it back to the platform. The backend builds the held scaler through its
platform curve (Android `FontScaleConverterFactory.forScale(f)`; iOS the
content size category nearest `f`; elsewhere linear), so a held 2.0 on
Android looks like the real setting. `get_app_state` reports the factor
and the app's scaling, and the snapshot's `font_size` reports the
effective size with the designed size beside it.

## 6. What doesn't scale

Only text: `font_size`, and with it the node's `line_height` and
`letter_spacing`. Padding, gaps, widths, heights, borders, radii, icons
and images stay in dp.

- **Icons** stay their size. A glyph beside text that should grow with it
  (a chevron in a list row) is the case Apple handles with SF Symbols'
  text styles; here an app passes `scaled_font_size(16.0, None)` to the
  icon's size, or an `override_*` in its sheet, from `text_scale()`.
- **Tokens** don't gain a "scales with text" flag in this proposal. A
  spacing token that should follow (vertical padding in a text-heavy row)
  is written as an override from the signal. If apps keep doing that, a
  token-level opt-in is the next proposal (Q4).
- **Platform-drawn text** (system alerts, the date picker's wheels, the
  keyboard, a WebView's page) follows the OS by itself, unclamped. The
  framework can't cap it and doesn't try.

## 7. Web, desktop and GPU hosts

**Web.** The CSS lowering (`crates/css`, shared by the browser, SSR and
premint) writes text sizes in `rem` instead of px, so the browser applies
its own setting with no script and no restyle:

```css
/* font_size: 15, line_height: 22, app max 2.0 */
font-size:   min(0.9375rem, 30px);
line-height: min(1.375rem, 44px);
/* font_scale: Fixed */
font-size: 15px;
/* app floor 1.0 */
font-size: clamp(15px, 0.9375rem, 30px);
```

The px bounds are the designed size × the clamp, so the CSS gives the
same result as the native function at the browser's linear curve. The
app's scaling changes the bound numbers, so `set_text_scaling` on web
re-mints the affected rules (a theme-swap-sized restyle, as on native).
The framework owns the root size (16px); an app stylesheet that sets
`html { font-size }` changes the base, which the docs will say.

Browser zoom (Ctrl/⌘ +) and the phone browsers' own text zoom (iOS
Safari's page text size, Chrome Android's text scaling) scale the whole
page or the text on top of this, and the app sees none of it; that is the
browser's job. Following iOS Dynamic Type inside Safari
(`font: -apple-system-body` on the root) is opt-in later work, Q5.

**macOS.** `TextScaler::NONE`. macOS has no system text size for
third-party apps, so nothing moves; the API still works (an app's own
"text size" setting can be built on `set_text_scaling` later, see Q3).

**Windows.** `linear(UISettings.TextScaleFactor)`, following the change
event. Phase 4 first checks whether the default message font from
`SPI_GETNONCLIENTMETRICS` already grows with "Make text bigger"; if it
does, the backend reads the base size and scales it once, so unstyled
text isn't scaled twice.

**Linux (GTK host and backend).** `linear(text-scaling-factor)` from
GSettings, following its change signal.

**GPU hosts.** The engine's `style_convert` calls the shared function with
the scaler its host installs: `ios-gpu` and `android-gpu` ask the same
platform APIs as the native backends, the winit hosts take their OS's
factor (Windows' factor, 1× on macOS), the terminal host is 1× (a cell is
a cell). The engine's text layout cache keys on the effective size, so a
change re-shapes.

**runtime-server.** Scaling happens in the client backend, so streamed
apps scale with no wire change. `text_scale()` on the sidecar is the boot
value until app-state facts cross the wire, as for the other app-state
signals.

## 8. Testing

**Unit (`runtime-shared`)** — the clamp function:

- linear scaler: follow, `max`, `min`, `Fixed`, and `Max(m)` tighter and
  looser than the app (looser must not loosen);
- a nonlinear test curve shaped like Android 14's (small sizes up more
  than large): the cap binds the small size and not the large one;
- `line_height` and `letter_spacing` ride the node's ratio; runs scale
  per run and inherit the node's cap;
- `TextScaler::NONE` is the identity.

**Host-mock (`mock-backend`)**:

- `regression_text_scale_change_restyles_without_rebuild`: mount a tree
  with static and reactive text styles and an unstyled text, report a new
  scale, flush; every text node is re-applied with the new effective size,
  the component build counter is unchanged, non-text nodes did no text
  work.
- `regression_text_scale_change_remeasures`: the layout pass after the
  report re-measures the changed labels and their parent's frame grows.
- `set_text_scaling` at runtime has the same effect; a second world keeps
  its own scaling.
- The theme cohort survives a lazy-disposing navigation for scale changes
  too (the chrome case from the theme bug, re-run with a scale report).
- Robot `set_text_scale` holds and releases; `get_app_state` reports it.

**Backend policy tests** (pure Rust, no device), one per backend:

- `regression_android_styled_text_follows_font_scale`: the size the
  Android apply sends is the scaled size in px, not `COMPLEX_UNIT_DIP` of
  the authored size; styled, unstyled and code-block text agree at 1.3.
- iOS: the size → text-style mapping and the memo.
- CSS: the lowering for follow, `Max`, `Fixed`, app floor and cap.

**Devices** (once per platform in phases 2 and 4, not looped):

- iOS Simulator: `xcrun simctl ui <device> content_size
  accessibility-extra-extra-extra-large` and back to `large`, with the
  app running; screenshot through the Robot at each step. Name the device
  on every call.
- Android emulator (pinned, not the kiosk tablet):
  `adb -s <emulator> shell settings put system font_scale 2.0`, then
  `1.0`; on an API 34+ image to see the nonlinear curve, and on an older
  one for linear.
- Web: change the browser's default font size, or set the root size from
  the Robot's `set_text_scale`; check the `ResizeObserver` report.
- The idea-ui catalog at 2.0 on a phone, looking for clipped text in the
  components the table in §4 lists, and in any it missed.

## 9. Phases

1. **Substrate.** `TextScaler`, the clamp function, `TextScaling`,
   `set_text_scaling`, `FontScale` and the `font_scale` style property
   (with its `stylesheet!` support), `report_text_scale` and friends, the
   per-world signals, the version bump into the theme driver, the Robot
   verb, the unit and host-mock tests, `docs/styling.md` and a new
   section in the accessibility docs.
2. **iOS and Android.** The scalers, the change wiring, the effective size
   in each text apply (labels, inputs, text areas, styled runs, code
   blocks), the default-size path for unstyled text, the layout keys; the
   DIP/SP fix (Android's styled text stops passing the authored size as
   DIP). Device checks.
3. **idea-ui.** The caps in §4, the fixed heights that become
   `min_height`, `Table`'s row height, a pass over the catalog at 2.0.
4. **Web, Windows, Linux, GPU hosts.** `rem` lowering and the observer,
   the Windows and GNOME factors, the GPU engine and its hosts.

Phases 2 and 4 touch backends other sessions are editing today
(`native-bugs` has iOS, Android and macOS; `layout-api` has the GPU
backend), so each phase starts once those land.

**Release.** Following the OS is a visible change for every shipped app on
iOS and web, and for styled text on Android. It adds API, so by the
semver rule it is a minor release, with a CHANGELOG line that says text
now follows the OS setting and how to opt out
(`set_text_scaling(TextScaling::fixed())`).

## 10. Open questions for Nicho

Answered on 2026-12-10: the recommendation on each.

1. **On by default, or opt-in?** *Recommended: on.* It is what the
   platforms and WCAG ask for, Android already does it for unstyled text,
   and `TextScaling::fixed()` is one line for an app that isn't ready.
   Opt-in would leave every app inaccessible until someone remembers.
2. **The default cap.** *Recommended: `max: 2.0`, no floor.* Covers
   Android's range and WCAG's 200%; stops iOS body text at 34pt instead of
   53pt at the largest accessibility size. The alternative is no cap
   (Apple's guidance, React Native's default) and relying on idea-ui's
   per-component caps; that is right once the catalog has been checked at
   AX5.
3. **An app-level multiplier** (an in-app "text size" slider on top of
   the OS setting, useful on macOS where there is none)? *Recommended:
   not now.* `set_text_scaling` is the place it would go
   (`TextScaling::follow().times(1.2)`); add it when an app asks.
4. **Spacing tokens that opt into scaling?** *Recommended: not now*; apps
   use `text_scale()` in an override. Revisit if the catalog pass in
   phase 3 keeps reaching for it.
5. **Web: follow iOS Dynamic Type inside Safari** (`-apple-system-body`
   as the root font) **and the proposed `text-scale` meta tag?**
   *Recommended: later, opt-in.* Both change what `1rem` is for the whole
   page and the meta tag is not shipped everywhere yet.
6. **iOS curve: per text style (proposed) or one body curve for every
   size?** *Recommended: per text style.* Headings grow less, matching
   UIKit apps and Android 14; one curve is simpler but makes large titles
   enormous.

## Comparison

**React Native.** `allowFontScaling` (default true) turns scaling off per
`Text`; `maxFontSizeMultiplier` caps it per `Text` (no app-wide setting
except by patching defaults); `minimumFontScale` is the iOS shrink-to-fit
floor for `adjustsFontSizeToFit`, not an accessibility setting. iOS scales
linearly from RN's own table of content-size multipliers; Android uses SP,
so it gets the 14+ curve. Here: `FontScale::Fixed` is
`allowFontScaling={false}`, `FontScale::Max(m)` is `maxFontSizeMultiplier`,
and `set_text_scaling` gives the app-wide cap RN lacks. iOS follows
Apple's per-style curve instead of a linear table.

**Flutter.** `MediaQuery.textScalerOf(context)` is a `TextScaler` with
`scale(fontSize)`; `TextScaler.clamp(minScaleFactor:, maxScaleFactor:)`
bounds the result, and `MediaQuery.withClampedTextScaling` applies a
clamp to a subtree. Since 3.16 the Android scaler follows the 14+
nonlinear curve. Here: `TextScaler` is the same idea and the clamp is the
same maths; the clamp is set per app and tightened per text style instead
of per subtree, because idealyst styles don't cascade on native.
