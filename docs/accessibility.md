# Accessibility

The framework carries one cross-platform accessibility (a11y) model and
each backend maps it to its platform's native AX system — UIAccessibility
on iOS, NSAccessibility on macOS, `AccessibilityNodeInfo` on Android,
ARIA on web, a parallel semantics tree on the wgpu/GPU backend, no-op on
Roku.

This page is the author-facing guide: what you get for free, the data
model, and how to override it. For the per-platform mapping tables and
the design rationale, see
[`accessibility-design.md`](./accessibility-design.md). The backend
capability that carries a11y is `runtime_vocabulary::caps::A11yOps`
(`update_accessibility`, `announce_for_accessibility`,
`dump_accessibility_tree`), plus an `&AccessibilityProps` on every
`create_*`.

> **Status.** Shipped end-to-end on web, iOS, macOS, Android and the
> GPU backend (see [Per-platform realization](#per-platform-realization)
> for the partial and missing backends). Every primitive carries an
> `AccessibilityProps`, and the
> author-facing surface — granular `a11y_*` setters / `ui!` attributes, a
> whole-struct `accessibility` setter, and the `announce()` free function
> — is live on all primitives. See [Setting props](#setting-props).

---

## Accessible by default

Every primitive ships a default semantic role: `button` → button,
`text` → text, `image` → image, `slider` → slider, and so on
(`idealyst::accessibility::default_role`). For standard controls,
the platform derives the spoken label from the control's visible content
— a button announces its title, a text node announces its string, an
image announces its `alt`. So the common case needs no author work: a
labeled button is already announced as a button with that label on
VoiceOver, TalkBack, and web screen readers. A `pressable` with no label is
read by the text inside it, and text outside any control is read on its own.

Text drawn as decoration is read too, so hide it with `a11y_hidden = true`: a
"/" between breadcrumbs, or a "✓" that is transparent while its row is
unticked. idea-ui hides its own.

You only reach for the model below when the visible shape and the a11y
intent diverge (a `Pressable` that's really a navigation link), when an
element carries state a screen reader should announce (selected,
disabled, expanded), or when content is decorative and should be hidden.

### Names from content

A control with no `label` is named by what it holds: a `pressable` or `link`
around "Group by" and "Status" is a button or link called "Group by, Status".
So is a `view` given a control's role (`Role::Tab`, `Role::Checkbox`). The
name follows the text when it changes.

- The author's `a11y_label` wins over the content. Inside the control, a
  child's label is used in place of that child's text.
- Hidden children (`a11y_hidden`) and the text typed into a field add nothing.
- A control that holds no words, such as a bare icon, has no name: give it an
  `a11y_label`. A `link` falls back to its route or URL on iOS, macOS and
  Android.

The web and TalkBack do this themselves. The iOS, macOS and GPU backends do it
for the roles in `Role::reads_as_one_element`.

---

## The model

The per-element data is `idealyst::accessibility::AccessibilityProps`.
Every field is optional; `AccessibilityProps::default()` means "infer
everything from the primitive."

| Field | Type | Purpose |
| --- | --- | --- |
| `label` | `Option<String>` | Spoken name. `None` lets the platform derive it from visible content. Setting it also opts the element into announce-on-change (see [Live regions](#live-regions)). |
| `hint` | `Option<String>` | Longer description ("Double tap to open menu", "Step 3 of 5"). |
| `role` | `Option<Role>` | Override the inferred role. `None` uses the primitive's default. |
| `traits` | `AccessibilityTraits` | Orthogonal state flags (see below). Empty by default. |
| `hidden` | `bool` | Remove from the a11y tree entirely. Use for decorative content. |
| `live_region` | `Option<LiveRegionPriority>` | Announce updates to this element. `None` = not a live region. |
| `actions` | `Vec<AccessibilityAction>` | Custom rotor / TalkBack actions. |
| `identifier` | `Option<String>` | Stable id for external AX tooling (XCUITest, UIAutomator, web `id`). Distinct from the Robot harness `test_id`. |

```rust
use idealyst::accessibility::{AccessibilityProps, Role, AccessibilityTraits};

let props = AccessibilityProps {
    label: Some("Close dialog".to_string()),
    role: Some(Role::Button),
    traits: AccessibilityTraits::DISABLED,
    ..Default::default()
};
```

### Role

The role taxonomy (`Role`, `#[non_exhaustive]`) names a widget's
semantics independent of how it looks:

- **Structural** — `Button`, `Link`, `Image`, `Text`, `Header`, `List`,
  `ListItem`, `Group`, `Separator`.
- **Tabular** — `Table`, `Row`, `Cell`, `ColumnHeader`. A virtualized
  idea-ui `Table` is a `Table`: on the web its grid gives each mounted row
  `row` and its cells `cell` / `columnheader`, with row and column indices
  and counts for the rows not mounted.
- **Input** — `TextField`, `TextArea`, `Switch`, `Slider`, `Checkbox`,
  `RadioButton`, `RadioGroup`, `ComboBox`, `SearchField`.
- **Disclosure / navigation** — `Tab`, `TabList`, `TabPanel`,
  `NavigationLink`, `MenuItem`, `Menu`, `MenuBar`, `Toolbar`, and
  `Navigation`: the landmark holding an app's page links (web
  `role="navigation"`), which screen readers let a user jump to. idea-ui's
  `AppFrame` gives its sidebar this role. Label it when a screen has more
  than one; the label names the landmark and the links inside stay
  readable.
- **Feedback** — `Alert`, `Status`, `ProgressBar`, `Spinner`.
- **Container / overlay** — `Dialog`, `AlertDialog`, `Drawer`,
  `Popover`, `Tooltip`, `Region`. A label on a `Dialog`, `AlertDialog`,
  `Drawer`, `Popover` or `Region` names it, and what it holds stays
  readable. On any other container a label replaces the content for VoiceOver
  and TalkBack.

Set `role` only when the visible primitive's shape differs from its a11y
intent. A `Pressable` styled as a nav link sets
`role: Some(Role::NavigationLink)`.

### Heading levels

A heading's place in the page outline is `heading_level` (`1` for the
page title, `2` per section, `3` inside a section, down to `6`), set with
`a11y_heading_level`. Screen-reader users jump between headings by level
and search engines read the outline, so a content page wants one level-1
heading and the rest nested under it.

```rust
ui! {
    text(a11y_heading_level = 1) { "Our services" }
    text(a11y_heading_level = 2) { "Drilling" }
}
```

`a11y_heading_level` makes the element a heading (`Role::Header`) unless
`a11y_role` names another role; a level under a non-heading role is
ignored. idea-ui's `Typography` gives `h1`…`h6` their own number and takes
`a11y_heading_level` when the size and the outline differ (a page title
drawn at `H3` is still level 1, which `PageHeader` does).

| Platform | What the level does |
| --- | --- |
| Web, SSR | `role="heading" aria-level="2"` on the element |
| GPU engine | AccessKit's `level` on the `Header` node, which its platform adapters expose |
| iOS, Android, macOS | A heading with no level: UIKit's `.header` trait, Android's `setHeading`, AppKit's `AXHeading` subrole have no level |
| Linux (GTK), Windows (Direct2D) | Not carried: neither backend maps text roles yet |

### Traits

`AccessibilityTraits` is a `u16` bitflag set, orthogonal to `Role` —
compose freely with `|`:

`SELECTED`, `DISABLED`, `EXPANDED`, `COLLAPSED`, `CHECKED`, `MIXED`
(tri-state), `BUSY`, `REQUIRED`, `READONLY`, `INVALID`,
`UPDATES_FREQUENTLY`, `PRESSED`, `UNPRESSED`, `CURRENT`.

A button that toggles carries `PRESSED` while on and `UNPRESSED` while off
(web `aria-pressed`; "on" / "off" to native screen readers), the way a
disclosure carries `EXPANDED` or `COLLAPSED`. `SELECTED` is for a tab, a
table row or a column header: web writes `aria-selected` only on those
roles, since ARIA defines it nowhere else.

`CURRENT` marks where the user is in a set of navigation items: the
sidebar row of the open screen, a pagination row's current page. Web
writes `aria-current="page"`; iOS, macOS and Android have no "current"
attribute and announce it as selected, the way their own tab bars and
sidebars mark the open destination. idea-ui sets it on an active
`SidebarItem` and on `Pagination`'s current page.

```rust
let traits = AccessibilityTraits::SELECTED | AccessibilityTraits::EXPANDED;
```

Each flag maps to the platform's matching AX attribute; the observable
result is "the screen reader announces selected / disabled / expanded"
everywhere.

### Live regions

`LiveRegionPriority` controls how an update is announced:

- `Polite` — queue behind the user's current screen-reader speech. For
  non-critical status updates.
- `Assertive` — interrupt and announce now. For genuine alerts
  (submission failures, error toasts). Use sparingly.

Setting `live_region` plus an explicit `label` opts the element into
announce-on-change: when a reactive update changes the `label`, the
backend re-announces at the chosen priority. Visible-text changes do not
auto-announce — you opt in with an explicit label.

### Custom actions

`AccessibilityAction { name, handler }` exposes an action to assistive
technology without a visible control: a rotor entry on VoiceOver, a
TalkBack action in the per-element menu, a custom-widget dispatch on web.
The handler runs on the reactive thread like a touch handler, so it can
update signals synchronously. Common uses: per-row "Delete" / "Archive",
per-card "Copy link", per-message "Reply".

```rust
use std::rc::Rc;
use idealyst::accessibility::AccessibilityAction;

let archive = AccessibilityAction {
    name: "Archive".to_string(),
    handler: Rc::new(move || archived.set(true)),
};
```

---

## Setting props

Every primitive exposes the same a11y surface — both as builder methods
on the value a constructor returns and as attributes inside `ui!` / `jsx!`.

### Live state on a pressable

The prop bag is read when a node is created. A control whose state changes
while mounted binds it with `a11y_state`, a closure that returns the current
`AccessibilityTraits`. They are ORed onto `a11y_traits` and reach the backend
through `A11yOps::update_accessibility`, on the same node, so keyboard focus
stays where it is:

```rust
ui! {
    pressable(
        on_click = toggle,
        a11y_role = Role::Checkbox,
        a11y_state = move || AccessibilityTraits::checked_if(value.get()),
    ) {
        icon(data = check_glyph)
    }
}
```

With an authored `Checkbox`, `RadioButton` or `Switch` role, no `CHECKED` trait
is reported as unchecked (`aria-checked="false"` on the web, value `0` on Apple
platforms, "not checked" on Android, `Toggled::False` in AccessKit, `false` in
GTK); `MIXED` is indeterminate. Windows has no accessibility implementation.
The robot's `state.checked` reports the same answer.

### Granular setters — the common case

Each maps to one `AccessibilityProps` field. As `ui!` attributes (the
named-prop form) and as builder methods, the names are identical:

| Setter / attribute | Sets | Accepts |
| --- | --- | --- |
| `a11y_label` | `label` | `impl Into<String>` |
| `a11y_hint` | `hint` | `impl Into<String>` |
| `a11y_role` | `role` | `Role` |
| `a11y_heading_level` | `heading_level`, and `role` to `Header` when unset | `u8` (1–6) |
| `a11y_hidden` | `hidden` | `bool` |
| `a11y_traits` | `traits` | `AccessibilityTraits` |
| `a11y_state` (pressable only) | ORed onto `traits`, live | `impl IntoValue<AccessibilityTraits>` |
| `live_region` | `live_region` | `LiveRegionPriority` |

```rust
use idealyst::{ui, Role};

// `ui!` named-prop form — attributes live inside the parens:
ui! {
    button(
        label = "Save",
        on_click = on_save,
        a11y_label = "Save document",
        a11y_hint = "Writes changes to disk",
        a11y_role = Role::Button,
    )
}
```

```rust
// Builder-chain form — on the value any constructor returns. Use this
// with the positional primitive form (`button("Save", cb)`), which is a
// plain expression rather than a `ui!` tag:
view(children)
    .a11y_role(Role::Toolbar)
    .a11y_hidden(false)
```

### Whole-struct setter — `accessibility`

When you need to set several fields at once, or attach custom `actions`,
pass a full `AccessibilityProps`. Available as a builder method and as a
`ui!` attribute:

```rust
use idealyst::{ui, AccessibilityProps, Role};

ui! {
    view(accessibility = AccessibilityProps {
        label: Some("Toolbar".into()),
        role: Some(Role::Toolbar),
        ..Default::default()
    })
}
```

The `lazy` container's builder takes the whole-struct form only
(`with_accessibility(props)` —
`crates/runtime/vocabulary/src/glue_lazy.rs`); the granular `a11y_*`
setters are generated for the leaf primitive builders.

### Announcements — `announce`

For transient feedback with no focus target ("Saved", "Form submitted"),
`announce(msg, priority)` routes a message to the host's announcer from
any event handler or effect — it reads a thread-local installed at boot,
so it needs no backend reference and no ambient world:

```rust
announce("Saved", LiveRegionPriority::Polite);
```

The function lives in the shared substrate
(`crates/runtime/shared/src/host.rs::announce`) and reaches the author
path through glue's host re-export block, so an app writes
`use idealyst::announce;`.

It routes to the active backend's announcer (web `aria-live`, iOS/macOS
AX post, Android `announceForAccessibility`, GPU pending-announcement
queue). On backends with no AX subsystem (terminal, CPU, Roku) it is a
silent no-op, as it is before the app has mounted.

---

## Text size

Phones, Windows and browsers let the user ask for bigger (or smaller)
text: Dynamic Type on iOS, Font size on Android, Text size on Windows,
the default font size in a browser. Text the framework styles follows
that setting by default (WCAG 1.4.4, resize text to 200%), with no code
in the app:

- Only text scales: a style's `font_size`, and its `line_height` and
  `letter_spacing` by the same ratio so lines don't overlap. Padding,
  gaps, sizes, borders, icons and images stay as designed.
- The platform's own curve decides the size: iOS grows a heading less
  than body text, Android 14 grows small text more than large.
- A change at runtime restyles every mounted text and re-lays it out.
  Nothing rebuilds.

**The app's setting.** `set_text_scaling` sets how a world's text
follows the OS, usually once in the root component:

```rust
set_text_scaling(TextScaling::follow());               // the default: follow, at most 2×
set_text_scaling(TextScaling::follow().max(1.5));      // a tighter ceiling
set_text_scaling(TextScaling::follow().max(f32::INFINITY)); // no ceiling (layouts checked at AX5)
set_text_scaling(TextScaling::follow().min(1.0));      // never smaller than designed
set_text_scaling(TextScaling::fixed());                // ignore the setting
```

The bounds are on the result, relative to the designed size:
`max(1.5)` lets 16px text reach 24px and no further, along whatever
curve the platform uses. The default has no floor (a user who asked for
smaller text gets it) and a ceiling of 2×, which covers Android's whole
range and WCAG's 200% and stops iOS body text at 34pt instead of 53pt at
the largest accessibility size. Calling it again later (an in-app "use
system text size" switch) restyles every mounted text.

**One text's limit.** The `font_scale` style property tightens the app's
ceiling for one text, in its stylesheet like any other property:

```rust
stylesheet! {
    tab_label(t) { font_size: t.typography.caption_size(), font_scale: FontScale::Max(1.3) }
    clock_face(t) { font_size: 64.0, font_scale: FontScale::Fixed }
}
```

`FontScale::Max(m)` caps the text at `m` × its designed size, and never
looser than the app's ceiling: a component deep in a library cannot undo
an app's cap. `FontScale::Fixed` keeps the designed size (an avatar's
initials, a clock sized to its box). It is React Native's
`maxFontSizeMultiplier` and `allowFontScaling={false}`; there is no
per-text floor.

**Reading it.** `text_scale()` is the platform's setting as a
`ReadSignal<TextScaler>` (`scale(size)` is the platform's size for text
designed at `size`, `factor()` the setting as one number, for display),
and `text_scaling()` the app's. For text an app sizes itself (graphics,
a canvas, an icon that should grow with the label beside it),
`scaled_font_size(size, cap)` gives the size the framework would draw,
and follows a change when read in an effect or a reactive prop.

**Testing it.** The Robot's `set_text_scale {factor}` holds the setting
at a factor (through the platform's curve where the backend has one) and
`{factor: null}` releases it; `get_app_state` reports `text_scale`,
`text_scaling` and the held value. See [`robot.md`](./robot.md).

**Where it comes from.** Each backend reports its platform's setting
(`runtime_shared::text_scale::report_text_scale`) at boot and on each
change, and the vocabulary scales every style it hands a native backend
through one shared function (`runtime_shared::text_scale::scale_text_rules`).
A backend that scales text in its own rendering opts out with
`StyleOps::scales_text_itself`.

| Platform | Setting followed |
| --- | --- |
| iOS | Dynamic Type: the content size category, live. Each size follows the `UIFontMetrics` curve of the Apple text style nearest it (11 caption 2 … 17 body … 34 large title), so headings grow less than body text. A held Robot factor takes the nearest category. |
| Android | Font size (`Configuration.fontScale`), live. API 34+ follows the platform's nonlinear curve (`FontScaleConverterFactory`), older versions scale linearly. |
| Web | The browser's default font size, live (a hidden `font-size: medium` probe under a `ResizeObserver`), as a linear factor. The browser scales the text itself: every px `font-size`, `line-height` and `letter-spacing` lowers to `calc(<px> * var(--iy-ts, 1))`, and the backend sets `--iy-ts` (and the root's `font-size`) on `<html>` with the app's clamp applied, so a change or a `set_text_scaling` call is one variable write. SSR output carries the same CSS and draws designed sizes until the app boots. Email draws designed px. |
| GPU hosts | iOS and Android shells: the same readers as the native backends. The desktop winit host: 1× on macOS (Windows, see below). |
| Windows, Linux | not reported yet: text draws at its designed size (#3026: the default UI font may already grow with the setting, which needs a test run to check) |
| macOS, terminal, SSR, email | none: the platform has no text-size setting for apps |
| runtime-server (streamed apps) | the sidecar's value, which stays at 1× until app-state facts cross the wire |

What scales: every `text`, `text_input` and `text_area`, styled or not.
One whose style sets no size scales from the backend's own default
(`StyleOps::unstyled_font_size` for a label, `unstyled_input_font_size`
for a field): 17pt for both on iOS, 14dp for a label and 18dp for a
field on Android. Each styled run's own size scales too, under its text's
`font_scale` when the text's style is static.

Platform-drawn text (system alerts, the keyboard, a date picker's
wheels, a WebView's page) follows the OS by itself and isn't capped.

**Where idea-ui caps.** Most idea-ui components size to their content
and grow with their text. The ones whose text sits in a box of fixed
height or a fixed grid carry a `font_scale` cap in their slot, which an
app restyles like any other property:

| Component | Text | Cap |
| --- | --- | --- |
| `Avatar` | initials | `Fixed` (sized to the disc, like an image) |
| `Tabs` (and idea-ui-nav's `TabBar`) | tab label | `Max(1.3)` |
| `Calendar` | day numbers, weekday headings, month and year cells | `Max(1.3)` |
| `Pagination` | page numbers, steppers | `Max(1.5)` |
| `Tag`, `Chip` | label | `Max(1.5)` |
| `SegmentedControl` | segment label | `Max(1.5)` |
| `Table` | cells, header, band titles | `Max(1.5)` |

A virtualized `Table`'s rows are one height, taken when it mounts from
the cell text's line at the text size of that moment (under the cap). A
change of the setting while it is mounted moves the text, not the rows.

---

## Focus and Back around presented screens

A stack route drawn over the screen beneath (see "Presented screens" in
[`primitives.md`](./primitives.md)) keeps keyboard focus with the user. The
navigator saves the focused element before a surface opens and gives it back
when the surface closes, and does the same around a breakpoint crossing that
moves a live screen. Focus stays where it is when the saved element is gone
or the user has focused something else. What only holds focus to trap it, or
to hear the app's keys, doesn't count.

| Backend | Saved and restored | Text selection | Focus trap of a modal portal |
| --- | --- | --- | --- |
| Web | the active element | kept by the field itself | yes |
| iOS, iPadOS | first responder, and the VoiceOver element | not restored | VoiceOver confinement (`accessibilityViewIsModal`) |
| Android | the focused view | kept by the field itself | yes |
| macOS | first responder (the field, for a field being typed into) | restored | none |
| Linux, Windows, GPU, CPU, terminal, SSR | no | | as their portals do |

On Android the trap covers TalkBack too: while a modal portal is shown,
everything under it in the window takes no keyboard focus and is out of the
accessibility tree. What was opened over it, such as a menu, stays
reachable.

VoiceOver always has focus on something, so it can't tell whether the user
moved on: the element it was on takes it back while it is still on screen.

**System Back.** On Android, Back closes an open surface before it pops the
native stack beneath, and a modal portal sends Back to its `on_back` and
Escape to its `on_dismiss`. A portal needs an `on_dismiss` to hear either.
A menu or popover opened over a modal portal takes both first, so one press
closes it and the next the modal.
A stack nested inside the detail pops its own screens first, inside a modal
portal too; a `back_enabled(false)` screen of that stack holds Back. A
navigator without a native presenter (a swap navigator's `back_history`)
inside a modal portal doesn't get Back before the portal. One nested
inside the screen *beneath* the surface leaves Back to the surface.

On iOS the swipe-back acts on the screen beneath, and popping it closes the
surfaces over it. The swipe starts at the window's leading edge. A drag that
starts further in stays the app's, on iOS 26 too, where a system navigation
bar takes a swipe from anywhere.

---

## Per-platform realization

| Backend | Maps `AccessibilityProps` to |
| --- | --- |
| iOS | `UIAccessibility` (label, hint, traits, custom actions) |
| macOS | `NSAccessibility` protocol attributes |
| Android | `AccessibilityNodeInfo` (contentDescription, state, actions) |
| Web | ARIA (`role`, `aria-*`, `aria-live`) |
| wgpu / GPU | a parallel semantics tree the host projects into platform AX |
| SSR | pressables only: `aria-label`, `title` (hint), `aria-hidden` — what the live web pressable gets |
| Linux (GTK4) | pressables only: accessible `Label` and `Description` (hint). `hidden` isn't written — GTK rewrites the `HIDDEN` state from widget visibility |
| Windows, CPU, terminal | not applied — these backends paint their own scene and expose no accessibility tree yet |
| Roku | no-op |

The exact attribute-by-attribute tables live in
[`accessibility-design.md`](./accessibility-design.md) §1–§6.

---

## See also

- [`accessibility-design.md`](./accessibility-design.md) — internals:
  the `Role`/trait mapping tables, the backend surface, the GPU-backend
  semantics tree, and open design questions.
- The **Accessibility** track in the tutorial app — the same material,
  hands-on.
