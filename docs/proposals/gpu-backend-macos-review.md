# The GPU backend on macOS: a hands-on review (2026-12-08)

The idea-ui docs app (`websites/idea-ui-docs`) was run on the wgpu backend
(`render-wgpu` + `host-winit`, `NativeSkin(MacOs)`) through its existing
wrapper crate `websites/idea-ui-docs-gpu`, at master `c4c5a557f`. This is a
list of what works, what is wrong, and what is missing, ranked by how much
each gap blocks everyday use. Nothing was fixed during the review. Gaps 1–3,
14 and 16 were fixed afterwards (LumiTask #774); each is marked **Fixed**
with its commit, and the rest still stand.

## Bottom line

The backend draws the whole app, but a user can't use it. All 48 docs pages
mount without a panic, scroll smoothly, and look close to right. But a mouse
click on page content hits an invisible layer, links can't be clicked at all,
and an opened dialog can't be closed. On top of that, text fields draw
nothing and many labels render garbled. The first three items below were in
the pointer hit-test (`crates/gpu-backend/engine/src/host.rs`). With them
fixed (#774), the app is clickable: the sidebar navigates, and the command
palette and Modal open, take clicks, and close on Escape or a backdrop click.

## How it was tested

- **No Robot.** The desktop GPU host doesn't register with the Robot (no
  bridge in `host-winit`, nothing in `~/.idealyst/apps/`). The `idealyst`
  CLI also has no target for it: `idealyst run sim` only builds the
  phone/tablet/TV skins. So the Robot tools can't see this app (gap 21).
- **A headless harness instead.** The harness mounts the real app on
  `render_wgpu::Host` + `Renderer` offscreen, the same code the window runs.
  It drives the app through the Host's `EventSink`: pointer down/move/up,
  wheel, keys and viewport. It captures PNGs at 1× and 2× (Retina) and
  times frames.
  - The harness source is kept in the shared session notes, not in the repo.
  - It renders a frame before each input, because hit-testing reads the
    layout from the last render.
- **The real window.** The real window was launched and checked for idle
  CPU and memory. Window capture was refused because the shell has no
  Screen Recording permission. So pixel evidence comes from the offscreen
  path, at 2× where it mattered.
- **Workarounds for reaching deeper pages.** Gaps 1 and 2 block all
  navigation. To get past them, the harness turned the invisible scrim into
  a plain view and called each `Link`'s `on_activate` directly. Everything
  after those two gaps was observed with that workaround in place.

## Ranked gaps

### Blocks use entirely

1. **Fixed** in `82c92f3d8`: the hit-test and touch walk now follow
   `pointer_events` with CSS inheritance, the native contract.
   **An invisible scrim catches every click on page content.**
   - The idea-ui-nav `Drawer` keeps its scrim mounted at all times and turns
     it off with `pointer_events: None` (`crates/ui/idea-ui-nav/src/drawer.rs`).
   - The GPU engine never reads `pointer_events`: there is no match for it
     anywhere in `crates/gpu-backend/engine/src`.
   - So the full-window `Pressable` scrim, which comes after the content in
     paint order, wins every hit-test outside the sidebar.
   - Observed: the theme switcher and the Browse button do nothing until
     the scrim is removed.
2. **Fixed** in `d7055ff5d`: a link activates on release, like a
   release-mode pressable. **Links can't be clicked.** `NodeKind::Link` is
   missing from both hit-test lists: the `kind_matches` list in
   `hit_test_node` (host.rs) and `pick_action`. As a result:
   - the sidebar navigation is dead,
   - so are the hero buttons and every idea-ui `Link`,
   - a click on a sidebar item falls through to the scrim.
3. **Fixed** in `eed7edc5a` and `5e6840c28`. Input now tries the open
   overlays first, topmost down, where the overlay pass painted them, and
   an unclaimed Escape calls the topmost overlay's `on_dismiss`. The second
   commit makes `Host::remove_child` detach. It was a no-op, so a Modal
   that animated out was never removed, and once overlays took clicks, the
   closed palette blocked the page.
   **Content inside an overlay can't be clicked, and an open overlay can't
   be dismissed.**
   - In the command palette and the Modal, the hit-test never reaches the
     overlay content: items, the search input, and Cancel/Confirm do
     nothing.
   - Escape does nothing, and neither does a tap on the backdrop.
   - In the real app, clicking "Search components…" in the sidebar opens
     the palette, and nothing closes it again. The app is stuck until it
     is restarted.
4. **Text inputs draw nothing.**
   - `NativeSkin::paint_text_input` is a no-op by design
     (`engine/src/native_skin.rs`), and text, caret and placeholder are
     painted only by the skin.
   - The Field's box is missing too.
   - Typing does update the bound value (checked through the node), so the
     input works but can't be seen.
5. **Text editing is append and backspace only.** In `Host::dispatch_key`:
   - Arrow keys, Home/End, Delete and Enter are ignored.
   - There is no caret position and no selection.
   - Cmd-A inserts a literal "a"; there is no copy or paste.
   - Tab doesn't move focus.
6. **Many text runs render with wrong glyphs.** Affected:
   - small monospace text (token names like `color-background`, the header
     eyebrow),
   - control labels: Checkbox, Radio, Switch, Tabs, Link, the Field label,
     the Table page's section tabs,
   - the stat captions on Overview.

   Plain body text and headings are fine, and the garbling is the same at
   2×. A likely common thread (not confirmed) is the letter-spaced
   Typography kinds, since the GPU text code has no `letter_spacing`
   support (see 17).
7. **Button labels are missing or clipped.**
   - On the Button page, every idea-ui Button is an empty colored pill.
   - Card actions are also empty; the Toast demo's red button shows only
     "P".
   - The Overview hero buttons show only the first word ("Browse", "View").
     The text node is "Browse components" with a measured width of 152px.

### Wrong but usable

8. **Anchored overlays open at the window's top-left (0,0).**
   - Affected: the Select menu, Popover and Menu.
   - The toast with `ToastPlacement::BottomLeft` also appears top-left.
   - The menus do open, and their content looks right.
9. **Window resize stretches the content instead of reflowing it.**
   - The macOS window renders a fixed 1280×832 logical canvas, scaled per
     axis into the window (`host-winit/src/app.rs`, `refresh_viewport`;
     aspect lock is off on macOS).
   - So a wider window stretches text horizontally, breakpoints never
     change, and the sidebar never unpins.
10. **Crash: any viewport change after a navigation panics.**
    - Panic text: `LayoutTree::set_style called on already-removed node`.
    - It comes from the `apply_sheet` style effect: a style effect from the
      page that was navigated away from outlives the backend's
      `drop_subtree`.
    - The home page survives 60 resizes; Typography, Card and Table each
      panic on the first one, even 10px.
    - It can't be reached in the window today because of 9, but it is the
      first thing a reflowing resize would hit.
11. **Code blocks and horizontal tab strips are laid out wrong.**
    - Code blocks put each syntax token on its own line, so every code
      sample in the docs reads as a vertical list of words.
    - The Tabs strip, and the Table page's section tabs, stack vertically
      instead of in a row.
    - Both point at inline/row layout of spans inside those components on
      this backend.
12. **The Slider doesn't move.** Dragging the thumb or clicking the track
    leaves the value at 50%.
13. **Hover doesn't open anything.** A Tooltip trigger held under the
    pointer for 1.5s shows nothing, and HoverCard behaves the same.
14. **Fixed** with 3 (`eed7edc5a`). **Escape does nothing in any overlay**
    (Modal, Select, palette). The key is reported unhandled.
15. **The Spinner is invisible.** `paint_activity_indicator` is a no-op in
    `NativeSkin`, same as 4.
16. **Fixed** with 3 (`5e6840c28`): it was the closed palette, never
    unmounted. **Stray paint.** After navigating, the closed command
    palette's search icon and scroll indicator are drawn over the Color page.
17. **Missing text styling.**
    - No `letter_spacing` or `text_transform`: the uppercase eyebrows
      ("Get started", "Foundations") render mixed case.
    - Gaps between words in medium-weight text are too wide.
    - Digits get spaced out in some runs ("1 2px", "8 0%").
18. **Spacing and placement.**
    - Sidebar group headers sit tight on the item above them.
    - The header's page subtitle collides with the "component reference"
      eyebrow.
    - The theme switcher sits beside the logo instead of at the right.
    - The Spacer demo doesn't push its two children apart.
    - Not compared side by side with the AppKit build, so some of this may
      be the app's own desktop layout.
19. **Dark theme.** The outlined "View" button loses its border, and muted
    text is very low contrast.

### Tooling and accessibility

20. **No keyboard focus.** Tab doesn't move focus, and no focus ring
    appears. The Select trigger does show a focus border after a click.
21. **The Robot can't reach it.** No Robot bridge or app registration in
    `host-winit`, and no CLI target for the desktop GPU window. This blocks
    the cross-platform E2E goal for this backend and made this review need
    a custom harness.
22. **Accessibility is off.** `idea-ui-docs-gpu` doesn't enable
    `host-winit/a11y`, so VoiceOver sees nothing. The GPU a11y tree also
    carries no label for Text nodes (`build_a11y_node` copies only author
    props).

## What works

- **Startup.** Mount plus settle takes 0.35–0.6s, and the first frame
  6–20ms.
- **Every page renders without a panic.** That covers all 48 sidebar pages,
  including Calendar, Table, Pagination, List, Alert, Avatar, Progress,
  Skeleton, Chip and Tag.
- **Images and icons.** Images load (the Image page photo), and the lucide
  icons draw.
- **Scrolling.** Wheel scrolling works in both the sidebar and the page.
- **Theme switching.** Light/Dark switching is live.
- **Pressable-based controls** respond (in the review, only once the scrim
  was out of the way; since #774, directly):
  - Checkbox and Switch toggle.
  - Collapsible expands with its height animation.
  - Tabs switch panels.
  - The Modal opens with a dimmed scrim.
- **Idle cost.** The idle window sits at 0% CPU and 80 MB RSS.

## Performance

These are offscreen frame times: render plus GPU wait, no vsync. The build
was the repo's `dev` profile (`opt-level = "z"`), which is what
`cargo run -p idea-ui-docs-gpu` gives. Another project was compiling at the
same time, so treat the numbers as rough.

| Page, scale | Idle frame mean / p95 | Scroll step mean / p95 / max |
|---|---|---|
| Overview 1× | 6.8 / 11.2 ms | 13.1 / 26.4 / 65 ms |
| Overview 2× | 18.0 / 30.0 ms | 11.8 / 23.6 / 39 ms |
| Table 1× | 8.0–18.6 / 9–42 ms | 8.2–24.7 / 9.5–51 ms |
| Table 2× | 8.8 / 9.4 ms | 8.9 / 9.7 / 12 ms |

- **Scrolling** mostly fits a 60 Hz frame, with occasional 40–90ms spikes.
  The two Table 1× runs differed a lot, which points at machine load.
- **Resize** (viewport-only, home page) ran 7–8ms per step. A real window
  resize doesn't relayout today (gap 9).

## Suggested order

- **1–3 first.** Done (#774). The app is usable with a mouse.
- **Then 4 and 15.** Decide whether `NativeSkin` should paint text-field
  contents and spinners, or whether the engine should paint them for every
  skin.
- **Then 6, 7 and 11** (text shaping and inline layout), which together
  account for most of the visual wrongness.
- **Then 9 and 10 together.** Resize needs to reflow, and the stale style
  effect crash sits right on that path.

## Running it

```bash
cargo run -p idea-ui-docs-gpu
```

This opens a 1280×832 window. The built binary is
`target/debug/idea-ui-docs-gpu`. The `idealyst` CLI can't launch it (see 21).
