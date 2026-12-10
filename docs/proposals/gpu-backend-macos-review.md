# The GPU backend on macOS: a hands-on review (2026-12-08)

The idea-ui docs app (`websites/idea-ui-docs`) was run on the wgpu backend
(`render-wgpu` + `host-winit`, `NativeSkin(MacOs)`) through its existing
wrapper crate `websites/idea-ui-docs-gpu`, at master `c4c5a557f`. This is a
list of what works, what is wrong, and what is missing, ranked by how much
each gap blocks everyday use. Nothing was fixed during the review. Gaps 1–3,
14 and 16 were fixed afterwards (LumiTask #774), and 6, 7, 9, 10 and 11
after them (#775), with parts of 17 and 18; each is marked **Fixed** with
its commit, and the rest still stand.

## Bottom line

The backend draws the whole app, but a user can't use it. All 48 docs pages
mount without a panic, scroll smoothly, and look close to right. But a mouse
click on page content hits an invisible layer, links can't be clicked at all,
and an opened dialog can't be closed. On top of that, text fields draw
nothing and many labels render garbled. The first three items below were in
the pointer hit-test (`crates/gpu-backend/engine/src/host.rs`). With them
fixed (#774), the app is clickable: the sidebar navigates, and the command
palette and Modal open, take clicks, and close on Escape or a backdrop click. With the
text and layout fixes (#775), labels, code samples and tab strips render
right, and the window reflows on resize. Text fields still draw nothing (4).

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
4. **Fixed.** Form widgets default to `widgets::standard` for every skin;
   a field's box comes from its style. **Text inputs draw nothing.**
   - `NativeSkin::paint_text_input` is a no-op by design
     (`engine/src/native_skin.rs`), and text, caret and placeholder are
     painted only by the skin.
   - The Field's box is missing too.
   - Typing does update the bound value (checked through the node), so the
     input works but can't be seen.
5. **Fixed** (#2861, phases 1 and 2) **but for Tab. Text editing was append
   and backspace only.** Fields now have a caret and a selection
   (`engine/src/text_edit.rs`): arrows, Home/End, Delete, Enter in a text
   area, word and line movement, the Cmd/Ctrl shortcuts with the clipboard,
   undo, and mouse selection.
   - Tab doesn't move focus.
   - Read-only text can't be selected, and there is no IME composition.
6. **Fixed** in `4a22098b2`. **Many text runs rendered with wrong glyphs**
   (small monospace text, control labels, the Overview stat captions). Not
   letter spacing: the faces were wrong. A CSS font stack went to
   cosmic-text as one family name, fontdb's generic families pointed at
   fonts that aren't installed, and the variable system face is registered
   at weight 400 only, so Medium and SemiBold text fell back to whatever
   face had that exact weight (an icon font, Apple SD Gothic Neo).
7. **Fixed** in `bce3d1601`. **Button labels were missing or clipped**
   ("Browse" of "Browse components"). The renderer drew each text buffer
   as its last measure left it, and the layout tree answers a width it has
   seen from its cache without measuring, so a label stayed wrapped at a
   narrower probe width. Each label is now shaped at its laid-out width.

### Wrong but usable

8. **Anchored overlays open at the window's top-left (0,0).**
   - Affected: the Select menu, Popover and Menu.
   - The toast with `ToastPlacement::BottomLeft` also appears top-left.
   - The menus do open, and their content looks right.
9. **Fixed** in `653a716b0`. **Window resize stretched the content.** The
   host scaled a fixed 1280×832 canvas into the window. A desktop skin
   (`Painter::fixed_logical_size` false) now follows the window's logical
   size and the app reflows; simulator skins still scale their device.
10. **Fixed** in `50f1d0551` and `28be50a4c`. **Any viewport change after a
    navigation panicked** (`set_style called on already-removed node`).
    The theme cohort's re-apply created a viewport effect owned by its
    long-lived driver, which outlived the node it restyled; and the
    backend freed nodes on detach instead of in `release_subtree`.
11. **Fixed** in `3d7519213` and `770ae2fb9`. **Tab strips stacked
    vertically and code blocks put each token on its own line.** Every
    `if`/`for` region sat under a reactive anchor that was a plain flex
    item, a column between a row and its children; it is now a layout
    contents node. Code blocks fell through to codeblock's portable
    `<pre>`/span handler; its `gpu` feature draws one styled text.
12. **The Slider doesn't move.** Dragging the thumb or clicking the track
    leaves the value at 50%.
13. **Hover doesn't open anything.** A Tooltip trigger held under the
    pointer for 1.5s shows nothing, and HoverCard behaves the same.
14. **Fixed** with 3 (`eed7edc5a`). **Escape does nothing in any overlay**
    (Modal, Select, palette). The key is reported unhandled.
15. **Fixed** with 4. **The Spinner is invisible.** `paint_activity_indicator` is a no-op in
    `NativeSkin`, same as 4.
16. **Fixed** with 3 (`5e6840c28`): it was the closed palette, never
    unmounted. **Stray paint.** After navigating, the closed command
    palette's search icon and scroll indicator are drawn over the Color page.
17. **Missing text styling.**
    - No `letter_spacing` or `text_transform`: the uppercase eyebrows
      ("Get started", "Foundations") render mixed case.
    - **Fixed** with 6: gaps between words in medium-weight text were too
      wide, and digits got spaced out in some runs ("1 2px", "8 0%").
18. **Spacing and placement.**
    - Sidebar group headers sit tight on the item above them.
    - **Fixed** with 11: the header's page subtitle collided with the
      "component reference" eyebrow, and the theme switcher sat beside the
      logo instead of at the right.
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
- **Then 4 and 15.** Done: the engine paints standard form widgets for
  every skin, and the sim skins override them.
- **Then 6, 7 and 11** (text shaping and inline layout). Done (#775).
- **Then 9 and 10 together.** Done (#775): resize reflows, and the stale
  style effect is gone.

## Running it

```bash
cargo run -p idea-ui-docs-gpu
```

This opens a 1280×832 window. The built binary is
`target/debug/idea-ui-docs-gpu`. The `idealyst` CLI can't launch it (see 21).
