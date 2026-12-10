# Changelog

Notable changes. Upgrade instructions live in `docs/` — each entry links
to its migration guide.

Crates are versioned and published to the registry individually, so the
entries above `## 1.0.1` are not grouped by version: they are grouped by
kind (behaviour changes, added, changed, fixed), and each names the crates
it touches. The sections from `## 1.0.1` down are the older workspace-wide
releases.

### Behaviour changes — read before upgrading

- **A text taller than its lines draws from the top on iOS and Android** (`backend-ios-mobile`
  and `backend-android-mobile` patch). A label stretched past its text by `align-items: stretch`
  centred its text vertically on iOS and Android, where web draws it from the top; a markdown list
  marker sat mid-row beside a multi-line item (#2839, #2859). iOS's label now draws into the top
  band of its content rect, and Android's label and selectable text default to `TOP | START`
  gravity. macOS already drew from the top. A label whose frame wraps its text tightly is
  unchanged. Checks: backend-ios-mobile's `label_rect_policy` tests, backend-android-mobile's
  `regression_tall_label_draws_text_from_the_top`, backend-macos's
  `label_taller_than_its_text_draws_at_the_top` (`--test text_align`).

- **A focused text input on macOS puts its caret at the end** (`backend-macos` patch). `focus()`
  and `autofocus` left AppKit's whole-text selection on an `NSTextField`, so the first key replaced
  its value instead of appending, unlike web, iOS and Android (#2814). A `select_all()` after the
  focus still selects everything; Tab focus is AppKit's own. Check: backend-macos's
  `regression_focus_puts_the_caret_at_the_end` (`--test focus_attach`).

- **Italic text draws italic on iOS and macOS without a font family** (`backend-apple-core`
  and `backend-ios-core` minor, `backend-ios-mobile` and `backend-macos` patch). `font_style: Italic`
  on a text or styled text with no `font_family` (markdown blockquotes, for one) drew upright,
  because the system-font fallback ignored the style (#2838). Every label, field and styled-text
  base font now resolves through `styled_uifont` / `styled_nsfont`, which apply the style after
  the face is found, by the shared `backend_apple_core::styled_text::with_font_style`. A named
  system family takes italic the same way. Check: backend-macos's
  `regression_italic_without_family_draws_italic`.

- **A code block takes the author's font on iOS, macOS and Android** (`codeblock` minor,
  `runtime-shared` minor, `backend-ios-mobile`, `backend-macos`, `backend-android-mobile`
  minor). A native code block drew in a fixed 13pt monospace whatever `font_size`,
  `font_family`, `font_weight` or `font_style` its `.with_style` set (#2837). The backends
  now divert those facets from the scroller to its text label, as they already divert padding:
  `set_external_content_font(node, base)` gives the label its SDK's base face, and each
  restyle layers the author's facets over it (`StyleRules::typography_over`), so a size alone
  keeps the monospace face. 13pt monospace stays the default; on Android it is now 13dp
  monospace rather than the TextView default. Span colours are unchanged: every span carries
  its own, as on web.

- **Pagination and IconButton text take their size on iOS and Android** (`idea-ui` minor).
  A page number, a ‹ › stepper and an `IconButton` glyph were text inside a styled pressable,
  and native text inherits nothing from its parent, so they drew at the platform default size
  and weight, and the active page's number lost its on-fill color (#2836). Pagination has a new
  `label` slot (color, size, Medium weight, the `active` arm's on-fill color) that styles those
  texts, and the IconButton `glyph` slot now carries the size step's font size and the SemiBold
  weight. Upgrading: restyle a page number's text through `label`, not `button`.

- **Markdown text takes the theme's size on iOS and Android** (`markdown` patch). Paragraph,
  list, quote and code text drew at the platform default size (~17pt on iOS) whatever
  `MdTheme.base_size` said (#2833). The size was set on the root and the block elements, and
  native nodes don't inherit text style from their parents. Every text node now carries its
  block's whole look: colour, size, weight, slant, and the mono face for code.

- **A kept screen's dialog hides with its screen on every backend** (`runtime-vocabulary`,
  `backend-web`, `backend-ios-mobile`, `backend-android-mobile`, `render-wgpu` patch; `css`,
  `wire`, `dev-server`, `dev-client` minor). A navigator asks the backend to
  hide the portals of a screen it keeps behind the one shown (`PortalOps::set_portal_hidden`),
  but only macOS, Linux and Windows did; on web, iOS, Android, wgpu and over the
  runtime-server proxy a dialog or popover left open on that screen stayed drawn over the
  screen in front and took its clicks (#363). Each now hides it without tearing it down:
  neither drawn nor hit-tested, shown again as it was when its screen returns. An Escape
  that a backend's own stack hands to a hidden portal now goes to the topmost shown one, as
  on the shared stack. Wire `PROTOCOL_VERSION` 31 (`SetPortalHidden`). Upgrading: rebuild
  the dev client with the server.

- **An Android text field's caret starts at the end of its text** (`backend-android-mobile`
  patch). `EditText.setText` leaves the caret at 0, so a field mounted on existing text, or one
  the app wrote a new value into, typed in front of the text: an autofocused inline editor
  opened on "team-payments" turned "billing" into "billingteam-payments" (#467). A value the app
  writes now leaves the caret after it on Android as on web and iOS, `text_input` and
  `text_area` both. On-device check: `crates/backend/android/mobile/tests/text-caret/run.sh`.

- **The sidebar clears the status bar and home indicator** (`idea-ui-nav` patch; reaches
  `idea-ui-layout`'s `AppFrame`). `AppShell`'s panel runs the full height of the leading edge,
  but its content took no safe area, so on a phone or iPad the drawer's (and a docked
  sidebar's) first row sat under the status bar while the page beside it was inset (#992).
  The sidebar's content now takes the top, bottom and leading safe-area insets as padding,
  inside its surface: the background still runs under the system chrome. Upgrading: drop any
  top spacer a sidebar added to clear the status bar itself.

- **A selected IconButton tells assistive tech it is on** (`idea-ui` patch). `selected`
  drew the accent fill but the button reported no state, so a screen reader could not hear
  that a toggle glyph (a toolbar tool, a PageHeader toggle action) was on. It now reports
  the selected state, and a live `selected` updates it in place.

- **A phone Autocomplete's sheet opens with an empty search and marks one row**
  (`idea-ui` patch). With a value set, the sheet's search box held the committed label while
  every row was listed under it, which read as a search that hadn't filtered. It opens
  empty, and a pick or a dismissal puts the label back in the field (free text keeps its
  text). Typing there also left a keyboard-cursor wash on the top row beside the solid
  committed row, though the sheet's search takes no arrow keys: the sheet draws no cursor.

- **A ListItem without `on_press` no longer washes on hover or focus** (`idea-ui` patch). The
  hover and focus background applied to every row, so a static row looked clickable. Only a
  pressable row shows it now.

- **`idealyst dev --gpu` relaunches when the GPU shell changes, from a framework checkout**
  (`idealyst-cli` patch). The watch covered only the app's crates; the shell
  (`host-ios-gpu`, `host-android-gpu`, `host-winit`) is a dependency of the generated
  wrapper, so a save to it, or to the renderer, did nothing.

- **Robot `set_scroll` and `get_state`'s `scroll` work on a `virtual_grid`** (`runtime-vocabulary`
  patch). The grid (an endless idea-ui `Table`) registered with the Robot with no actions, so a
  test could not scroll it sideways to mount a far column; it now scrolls through its handle on
  both axes, and `scroll_into_view` can move it.

- **A web hot patch compiles with the app's compile-time variables** (`idealyst-cli` patch,
  `build-runtime-server` minor, `build-web` minor, `dev-reload` patch). The rustc capture kept
  only `CARGO*`/`RUST*`/`IDEALYST*` variables and the replay clears the rest, so an
  `option_env!("API")` read as unset in every patch. The capture now records the variables
  rustc's dep-info says the crate reads (`env_deps`), and a restarted session no longer
  resumes a base built with other values for them.

- **`idealyst dev` rebuilds when a `Cargo.toml` changes beside an unchanged `.rs` file**
  (`dev-reload` patch). The decision only read `.rs` files, so a batch of a manifest edit and a
  re-saved file with identical bytes was "no UI or code change": a `--no-watch` rebuild request
  after a dependency bump left the page on the old dependencies. Any saved file the archives
  can't judge (a manifest, `Cargo.lock`, a non-Rust file, a deleted file) now makes the save a
  rebuild, as it already did alone.

- **`idealyst dev` sees edits in a directory made after it started, in a devcontainer**
  (`dev-events` minor, `dev-reload` patch, `dev-server` patch, `mcp-server` patch). Docker
  Desktop reports a directory created on the macOS host as a bare `IN_CREATE`, without
  `IN_ISDIR`, so notify's inotify backend never watched it and no save inside it rebuilt.
  The dev loop's watchers (and the MCP's catalog watcher) now share `dev_events::watch`
  (feature `watch`), which re-watches every new directory under a recursive root on Linux.

- **A Tooltip whose screen goes behind another closes** (`idea-ui` patch). A navigator that
  keeps a screen (a swap navigator, a stack's covered screens) hid the bubble with it, but
  the Tooltip still counted itself open, so the bubble came back with the screen and nothing
  took it down: no pointer leave reports a trigger that went away. It now closes as its
  screen goes behind, and a pending show is dropped. A Tooltip removed with its screen
  already took its bubble with it.

- **`idealyst build --robot` with no web target is refused, pointing at `idealyst run`**
  (`idealyst-cli` patch). The flag only builds the Robot bridge into a web bundle; on
  `build --macos --robot` it did nothing, silently. It now fails and names `idealyst run
  <macos|linux|windows|terminal> --robot` (which takes `--release`), and `build --help` says so.

- **`host-windows-desktop` builds again** (`host-windows-desktop` major, `backend-windows`
  minor). The Windows wgpu embed still called the mount API removed with runtime v2, so it did
  not compile. It now realizes the preview into the embedding app's world
  (`backend_windows::newcore::mounted_world`, new), as `host-macos-desktop` does, and requests the
  DX12 adapter and device on a worker thread so the app keeps pumping messages while the GPU
  starts. `mount` returns `MountError::NoHostWorld` when called before the app has booted.
  `WindowsHostHandle::pause` and `resume` are no-ops, as on macOS: drop the handle to tear the
  preview down.

- **A scaled `<image>` inside an `Svg` draws at its size on iOS and Android** (`svg` patch).
  An embedded bitmap shown at any size other than its own drew that many times too large: a 4×4
  PNG in a 120×60 `<image>` covered 3600×900, because usvg's `abs_bounding_box` for an image
  applies its transform twice. The walker now draws the bitmap at its own size under the
  image's transform.

- **A GPU app shows hover and press states** (`render-wgpu` minor, `render-api` minor, `host-winit`
  and `host-web` patch). Nothing was ever `state hovered`, and `on_hover` never fired; only the
  pressable a press hit was `state pressed`. The host now tracks the path under the mouse as
  web's `:hover` and `:active` do: the node under the pointer and every ancestor, interactive
  or not, are hovered (re-checked after each frame's layout, so content scrolling under a
  still mouse updates) and, while held, pressed. A press that turns into a scroll stops being
  pressed, a touch never hovers, and `EventSink::pointer_left` (called by the winit and web
  hosts when the cursor leaves) ends hover. `Host::refresh_hover` and `Host::pointer_left` are
  public.

- **An `if` or `for` no longer hides the content beside it from the GPU's pointer**
  (`render-wgpu` patch). A reactive branch mounts a box-less anchor whose frame is its parent's
  whole box; mounted after its siblings, it claimed every point over them, so nothing under it
  was hovered, pressed or sent `on_touch` (the docs sidebar, whose items are followed by a
  reactive section). Only an anchor's descendants claim a point now.

- **A GPU window keeps running while async work waits** (`host-winit` patch). host-winit
  installed no async executor, so `spawn_detached` ran a future to completion on the main
  thread: a socket receive loop froze the window for good, and a slow request stalled it
  (#927). A main-thread executor now polls each future up to its next `.await`; a wake from any
  thread posts the next poll through the event loop. An app's own workaround executor can go.

- **A GPU window stays live while its graphics device starts** (`host-winit` patch,
  `host-macos-desktop` patch). The first GPU adapter request in a process (Metal's device
  discovery) took 3–14 s on a loaded Mac and ran on the main thread, so a new `dev --gpu` window,
  or a desktop GPU embed, froze until it finished. The request now runs on a worker thread:
  host-winit shows the window, mounts the app and takes input meanwhile, then draws the first
  frame (and answers any Robot screenshot asked for meanwhile) when the device arrives.

- **The Robot's real input reaches a GPU app** (`render-wgpu` minor). `pointer_native` (tap,
  press, release, hover, drag) answered "this backend has no native input" on the GPU backend,
  so E2E could not touch a GPU app on the phone shells, where `tap` is adb-only (#940). The
  backend now queues the Robot's pointer steps and the host replays them through its own
  `pointer_down` / `pointer_move` / `pointer_up` on the next frame, the path a shell's real
  events take, so no shell hook is needed: one finger under a touch skin (which refuses hover
  and a secondary click, as the touch backends do), the mouse under a desktop one.
  `headless::Screenshotter::tick` runs a frame's work without drawing, and
  `Host::pump_injected_input` lets a shell deliver the input when woken, as host-winit does: a
  covered window gets no frames.

- **A GPU text input reports and takes focus from the Robot and its handle** (`render-wgpu`
  patch). `find_element` read `focused: false` for a GPU text input even right after the
  Robot's own `focus`: the backend had no text-input handle, so `focus`, `blur` and
  `insert_text` did nothing, and it gave no `is_focused` answer (#940). Focus now lives on the
  backend, the handle moves it, and the host raises or lowers the keyboard for the change on
  its next frame, as for a press.

- **GPU safe-area padding survives the author's padding and collapses under the keyboard**
  (`render-wgpu` patch). The GPU backend wrote a `.safe_area(...)` inset as one combined padding,
  so an author padding applied after it replaced the inset: with the insets known before mount
  (every Android GPU launch), a padded root container drew under the status bar until a rotation.
  The same write kept a `.safe_area(BOTTOM)` composer's home-indicator inset under the keyboard,
  leaving a gap that tall above it. The inset now goes in the layout's safe-area layer, as on
  UIKit and Android: it adds to the author's padding whenever either changes, and a `Padding`
  avoider's keyboard collapses a bottom inset it covers.

- **A native-skinned GPU host no longer reserves a keyboard band** (`render-wgpu` minor). With an
  input focused, the simulated on-screen keyboard clipped the bottom of the screen and swallowed
  taps there even under `NativeSkin`, which draws no keyboard: the iOS GPU shell showed a blank
  band (#962). Only a skin with key rows raises the simulated keyboard now. Under a native skin
  the shell reports the system keyboard with the new `Host::set_system_keyboard_height`, which
  publishes `keyboard_inset()`, scrolls the focused input clear, and moves every
  `keyboard_avoiding_view` (until now inert on the GPU backend): `Padding` pads by the overlap,
  `Translate` lifts on the keyboard's timing and takes taps where it is drawn. With a hardware
  keyboard the shell reports nothing and nothing is reserved.

- **GPU text keeps a word too long for its line whole** (`render-wgpu` patch). A word wider than
  its line broke across lines, so a narrow upper-case table header drew "NOTIFICATIO / NS"
  (#931). Text now breaks only between words, and a longer word overflows its box, as CSS's
  default `overflow-wrap: normal` does on web.

- **Markdown inline code and links stay inside their paragraph** (`markdown` patch,
  `runtime-shared` minor, `css` minor, `backend-apple-core` minor, `backend-macos`,
  `backend-ios-mobile`, `backend-android-mobile` and `render-wgpu` patch). Each inline run was
  its own text node, so on the GPU and native hosts, which have no inline formatting context,
  a paragraph with inline code or a link stacked into a column, one run per line (#930). A
  block's runs are now one styled-text node that the platform text engine wraps as a unit.
  Code chips lose their 4px side padding, which styled runs can't express on every host.
  `TextRunStyle` has a new `strikethrough` field so `~~strike~~` keeps its line; every
  backend draws it, and Apple's `RunAttrs` has a matching `strikethrough` field.

- **GPU text on a 1x display is as heavy as a browser's** (`render-text` minor, `render-wgpu`
  patch). Text on a non-Retina monitor looked thin and soft next to the same app in a browser.
  Core Text's font smoothing grows every outline slightly, light text on dark about twice as much
  as dark text on light; the GPU drew the bare outline. Glyph outlines are now grown by Core
  Text's amounts (the factors WebRender and Pathfinder use), keyed on whether the text is light,
  which brings the ink within 7% of Chrome's at 1x and 2x in both polarities. `GlyphKey` has a
  new `light_text` field.

- **Rotated GPU shapes are antialiased; icons no longer look pixelated at 1x** (`render-wgpu`
  patch). A rect's quad covered exactly the rect, so the outer half of every edge's
  antialiasing ramp was never drawn: edges on the pixel grid were unaffected, but a rotated
  shape (every icon stroke is a rotated capsule) drew stair-stepped. The quad now reaches one
  point past the rect so the edge fades out.

- **GPU edges are crisp on a Retina screen** (`render-wgpu` patch). Rect, border and clip edges
  were antialiased over one point, which is two device pixels at 2x, so an edge lying on a pixel
  boundary still left its outer device row and column a quarter uncovered (a red box's edge
  came out `[255, 64, 64]`, and an `image()` blended its top row with the page). The ramp is
  now one device pixel at any scale.

- **A GPU colour transition from `transparent` no longer flashes gray** (`render-wgpu` patch).
  `lerp_color` blended each channel straight, so the midpoint of `transparent → white` was a
  half-opaque gray. It now blends premultiplied, as CSS and the macOS backend do: the midpoint
  is the target colour at half alpha.

- **A GPU app on macOS no longer jitters while its window is resized** (`host-winit` patch).
  During a live resize the window showed the last frame stretched to the new size until the next
  one arrived, so fixed-width content (a sidebar) seemed to grow and shrink. The Metal layer now
  pins its contents top-left instead of stretching them, and each resize draws a frame at the
  new size inside the resize's own Core Animation transaction.

- **The GPU backend draws a frame in one pass and one submit** (`render-wgpu` patch). It used to
  start a render pass and a queue submit, each with its own buffer upload, wherever a rect was
  drawn after text, which on a docs page is hundreds of times a frame: 15–20 ms of main-thread
  time on every frame, idle ones included, in the size-optimized build. Each pipeline now
  uploads the frame's instances once and the pass draws them as ranges, in the same order, so
  output is pixel-identical and a frame costs about 2 ms of CPU.

- **An `Autocomplete`'s phone sheet shows its `header` and `footer` slots** (`idea-ui` patch;
  #785). Below `Sm` the sheet built only its search and rows, so a footer action such as
  "New contact" was gone on phones. The header now sits under the sheet's search and the footer
  is its pinned foot, built per open with the same `AutocompleteSlotCx`: `query` is what was
  typed in the sheet, and `dismiss` closes the sheet.

- **Table rows from a reactive `for` or `if` line up with the written rows** (`idea-ui` patch,
  `table` minor, `runtime-scene` minor, `runtime-vocabulary` minor; #591). The table styled and
  placed its rows once, at build, and a region that reads a signal builds its rows later, so
  those rows missed it: on web, in a table with a `flex` or `max_width` column, they piled into
  one grid item under the first column; on native they panicked (`no handler registered for …
  TableRowPrim`). The table now lowers each row as a region builds it, the way it lowered the
  written rows: column model, density, inset, `Plain`, cell styles, frozen and pinned columns,
  `ColSpan::Rest`. On native, every cell of a table with a region is placed by column only.
  Features worked out from the rows at build (`selection`, `on_reorder`, `on_group_reorder`,
  `cells`, `empty`, `scroller`, a row's `bind_to`) panic at build in such a table, with a message
  saying to rebuild the table in a `match` instead. `runtime_scene::map_region_builds` and
  `is_region` let a container transform what a region builds.
- **`for c in 0..n` writes out table cells and rows** (`idea-ui` patch, `table` minor,
  `runtime-vocabulary` minor; #364). A `for` over a range whose body is one node becomes one
  repeat item, which the table read as a single opaque child: cells written that way panicked
  (`no handler registered for … CellMarker`). The table and its rows and sections now expand it
  with `runtime_core::expand_repeats`.
- **A missing `table::register` says what to call** (`runtime-scene` minor, `table` minor). The
  realize panic for a web table without its handlers named only an internal payload type; it now
  reads ``call `table::register(registry)` in the registration function the app passes at
  boot``. Any SDK can do the same with `runtime_scene::name_registration::<Payload>(call)`.
- **A hot patch of code that clones or drops a `JsValue` no longer blanks the page on
  wasm-bindgen 0.2.130** (`build-web` patch, `backend-web` patch, `dev-reload` patch, `dev-events` patch; #564).
  wasm-bindgen 0.2.130 added `__wbindgen_externref_statics_end`, a run-time intrinsic its CLI
  lowers to a constant, called from `JsValue`'s inlined `Clone`/`Drop`. The hot-patch planner
  took it for a bindgen-time descriptor and made it a trap, so the first `JsValue` drop in
  patched code threw; a page reloaded after the patch threw during its first mount and stayed
  blank, every reload and every resumed session after it too. The base now carries a trampoline
  for it that the CLI lowers to the same constant. A throw out of patched code during the first
  mount or a rebuild is now reported to the console, the Robot's `get_logs` (source `hot-patch`)
  and the dev session, which drops the patch from what it replays to reloaded pages and rebuilds;
  a plain terminal now prints a failed page ack (`[web page] hot_patch failed: …`). Before, the
  Robot showed a connected app with empty logs and the terminal said nothing.
- **A Flow's step list no longer scrolls with the step** (`idea-ui-layout` patch). From `Md` the
  list was a sticky child of the step's scroller, so it rode up with the step for the first
  stretch of a scroll before it caught. It is now a column of its own beside the step's column:
  it never moves, and scrolls itself only when it is taller than the window. The step's heading
  now sits over the step alone, not over the list. Below `Md`, and with a companion, nothing
  changes.

- **A Flow's done step shows its check** (`idea-ui-layout` patch). The check was drawn in the text
  colour on the text-coloured badge, so a done step's badge was a blank dark circle. It is drawn
  in the badge's foreground, the surface colour.

- **A full-screen modal covers the strip above the keyboard in iOS Safari** (`idea-ui` patch).
  `ModalPresentation::FullScreen` (and so `Dialog(phone = DialogPhone::FullScreen)`) shrinks its
  content for the keyboard by padding the layer around the surface, and that padding was
  unpainted: Safari's translucent keyboard bar and URL pill sit inside the keyboard's measured
  height, so about 100 pt of the page under the modal showed through them. The padding now takes
  the surface's background, with any app restyle of the `surface` slot, so the modal reads as
  filling the screen while its content still ends at the keyboard.

- **Removing a focused text field takes the keyboard with it on Android** (`backend-android-mobile`
  patch). A field unmounted while typed into (an inline cell editor that saved, a dialog that
  closed) left the soft keyboard up, serving nothing, and after a hardware or emulator key the
  whole app looked dimmed. The field now hides the keyboard as it leaves the window while the
  keyboard still serves it, as on iOS. The dim was Android's default focus highlight on the app
  root that took the field's focus; the root, the app-level key listener's root, the pointer-lock
  root and a focus-trapping modal no longer draw one.

- **A bottom sheet stays on screen when the keyboard opens in iOS Safari** (`backend-web`
  patch). Safari pans the visual viewport up to the focused field, which carries a fixed sheet
  up with the layout viewport, and the keyboard avoider then lifted the sheet by the whole
  keyboard on top of that: a phone `Dialog` with a field went off the top of the screen, field
  and all. Avoiders now measure the keyboard's top past the pan (`visualViewport.offsetTop`) and
  follow it as it changes. Once the keyboard settles, the focused field also scrolls into its
  nearest scroller's view, since a sheet that shrinks for the keyboard does so after the field
  took focus.

- **A virtualized `Table` no longer aborts a macOS app when it goes away mid-scroll**
  (`backend-macos` patch). The AppKit observers behind `on_scroll`, scrollport and frame
  reports, key-value changes and end-of-travel defer their callback a turn; removing the
  observer stopped new notifications but not a turn already queued. A table rebuilt or left
  while its scroll view settled then took a scrollport report after its scope was gone, and the
  write to a disposed signal aborted the app (`stale-signal-handle`). A queued turn now runs
  only while its observer is still registered.

- **The rich-text editor counts as a text entry** (`rich-text` patch). `text_entry_focused()`
  stayed `false` while the editor had focus, so an app's bare-key shortcuts (Enter opening a
  row, Space ticking it) took the keys typed into it. The editor now claims it while focused on
  every backend, whether or not the app listens to `on_focus_change`, and lets go when it is
  removed.

- **Enter at the end of the rich-text editor's text puts the caret on the new line** (`rich-text`
  patch, web). The line break went in, but with no line after it to hold the caret, the browser
  put the caret back before it, so the next words joined the line above, about every other
  Enter. A line the reader empties with Backspace also no longer leaves a line break at the end
  of the value: the `<br>` the browser keeps in that line is not read as one.

- **A text area reports focus changes on macOS** (`backend-macos` patch).
  `TextInputOps::set_text_input_focus_handler` on a `text_area` node did nothing: it reached only
  a text field's cell. It now also reaches the text area's own text view, whose first-responder
  changes are its focus events, alongside the `FOCUSED` state driver. The rich-text editor's
  `on_focus_change` uses it.

- **A virtualized `Table` scrolled down no longer builds cells for columns off screen**
  (`runtime-shared` minor, `runtime-vocabulary` minor, `idea-ui` patch, `backend-web`,
  `backend-macos`, `backend-ios-mobile`, `backend-android-mobile` and `host-mock` patch). A
  grid's overscan was one factor for both axes, and the table asked for half a viewport, so
  every row a vertical scroll brought in was also built for the columns half a viewport past
  each side edge. Overscan is now per axis: `GridOverscan { x, y }` in `runtime-shared`, which
  `GridMetrics::visible_window` / `pane_window` and `GridOps::create_virtual_grid` take (a bare
  `f32` still converts to both axes for the metrics). The grid builder keeps `.overscan(f)`
  for both axes and adds `.overscan_axes(x, y)`; the table now asks for half a viewport of rows
  and a tenth of one in columns, so the next column is already built when a sideways scroll
  starts and the rest mount as it reaches them. A backend that implements
  `create_virtual_grid` takes `GridOverscan` in place of `f32`. The remote codec moves to
  version 20: `Node::VirtualGrid` carries the per-axis overscan.

- **A built `Table` keeps its scroll position when it is rebuilt from new rows** (`idea-ui`
  minor, additive; `host-mock`). A built table takes its rows at mount, so an app showing changed
  data rebuilds it, and the new scroller started at 0: the horizontal and vertical position were
  lost after every save. A `Table(scroll_x)` or `Table(scroll_y)` handed a `TableScroller` now
  records its scroll offset into it, and a table that mounts later with the same scroller starts at
  that offset once its rows first lay out. `TableScroller::offset()` reads it and
  `set_offset(x, y)` moves the table there (`set_offset(0.0, 0.0)` starts the next table at the
  top). Before, the scroller did nothing without `scroll_y`. host-mock's `fire_layouts` delivers a
  layout to every live `on_layout` subscription.

- **Scrolling a virtualized grid lays the page out once per scroll event** (`backend-web` patch,
  `idea-ui` patch). The web grid's scroll handler re-windowed (mounting, placing and parking
  cells) and then read `scrollLeft` / `scrollTop` again for `on_scroll`, so the browser laid the
  page out a second time inside the event; the sideways-scrollbar check read the box again
  after the spacer's writes too. The handler now reads the offsets and the viewport once,
  before any write, hands the same numbers to the window and to `on_scroll`, and skips the
  scrollbar check while the content size and viewport are unchanged. The virtualized `Table`'s
  own scroll handler asked the grid for its scrollport on every scroll, which on web reads the
  box and its computed borders after those writes; it now keeps the scrollport the grid
  reports through `on_scrollport`.

- **The light theme's neutral and secondary Soft fills are visible** (`idea-theme` patch).
  Light `neutral.soft_bg` was the opaque `#f5f5f4`: 1.06:1 on `surface`, and lighter than the
  `background` ground, so a neutral Soft button (and the default `Avatar` disc) all but
  disappeared. Light neutral and secondary Soft fills are now translucent grays
  (`rgba(82, 82, 80, 0.12)` and `0.14`), about 1.2:1 on `surface` and on `background` like the
  dark theme's, and they darken a surface an app recolours by the same step. Their hover and
  pressed steps follow.

- **A field in a dialog on a screen that went behind gives up keyboard focus**
  (`runtime-vocabulary` minor, `host-mock`, `backend-web`, `backend-macos`, `backend-ios-mobile`,
  `backend-android-mobile`, `backend-linux`, `backend-windows`). A portal whose screen a navigator
  keeps behind the one on show hides, but a text field inside it kept focus, so keys typed right
  after navigating went into a field nobody could see. The portal handler now releases focus held
  inside the portal before hiding it, through the new `PortalOps::portal_focus_release` (the
  field's blur runs as a user's would). Focus is not given back when the screen returns.

- **A ⌘ shortcut fires every time, not once per page load, on a Mac browser**
  (`runtime-shared` patch). macOS browsers send no `keyup` for a key released while ⌘ is held,
  so after ⌘Z the app-level key dispatcher kept `KeyZ` held and marked every later ⌘Z
  `repeat: true`; an `on_key` shortcut checking `is_press()` fired once until the window lost
  focus. The first event that reports Meta up (the Meta key's own release) now releases every
  key pressed while Meta was held, with a synthesized `Up` before that event. Modifier keys keep
  their own releases. On every backend, a key still physically held after ⌘ comes up is
  released early and its next auto-repeat arrives as a fresh press.

- **An open menu no longer makes page scrolling wait on the main thread** (`runtime-shared`,
  `runtime-vocabulary`, `backend-web`, `idea-ui`, `dnd`; minor, additive). Any app-level pointer
  listener installed the web source's `wheel` listener non-passive, so Chrome held every wheel
  and trackpad scroll until the main thread answered — and idea-ui's menu rows (press-drag and
  flyout hover), a `DragContext` and `pointer_state()` keep such a listener for as long as they
  live. A listener now says whether it may cancel a wheel: `WheelDefault::Cancelable` (what
  `on_pointer` / `add_pointer_listener` register, unchanged) or `WheelDefault::Passive`, through
  the new `on_pointer_with` / `add_pointer_listener_with` (`pointer_input::add_listener_with` in
  `runtime-shared`). The sink carries the answer (`PointerSink::cancels_wheel`) and is re-sent
  when it changes; web listens passively while no live listener may cancel. A passive
  listener's `PreventDefault` for a `Wheel` is ignored on every backend. The framework's own
  watchers (menu rows, `DragContext`, `pointer_state`, the desktop Back-button listener) are
  passive.

- **A virtualized `Table` of text reuses its cells' content** (`idea-ui` minor). The grid
  keeps a cell's box when it points the cell at another row, but `VirtualRows::new` content is
  built for one row, so every rebind rebuilt it: a scene realize, its styles and new native
  nodes for each cell a scroll brings in. The new `VirtualRows::text(count, id, text)` draws
  each cell as a plain `Table`'s text cell (body text style, the column's `align` and
  `truncate`) and builds it once; a rebind changes only its text, building no node (a one-text
  `new` cell builds one per rebind in the test table, more for richer content). Richer content
  keeps `VirtualRows::reusing`, which hands the cell its row as a `Memo<usize>`.

- **The next page of a virtualized `Table` no longer rebuilds the rows on screen** (`idea-ui`
  minor). Every change to the rows moved one version for every row, and a `VirtualRows::new`
  cell rebuilds its content when its row's version moves, so each page landing from
  `on_end_reached` rebuilt every mounted cell (80 of 80 in the test table; about 560 cells and
  175–196 ms in a 28-column list). The page `on_end_reached` asked for now keeps the versions
  of the rows before it when it only appends rows, and none of their cells is rebuilt. Any other
  update, an append the app makes on its own included, still rebuilds every mounted cell: it may
  carry edits to rows already shown, and the table can't tell which row it touched. The new
  `VirtualRows::row_version(|i| …)` says so: a cell is then rebuilt exactly when its row's
  version moves, including an edit that arrives with a page.

- **An opened toolbar search draws one box, the field** (`idea-ui-layout` patch, `idea-ui`
  minor, `runtime-shared` minor). `ToolbarSearch` opened its field in a `Popover` with the
  surface's padding, border and fill stripped. The surface kept its corner radius, shadow and
  180 px width floor, so a squarer shadowed panel stuck out round the pill-shaped field. The
  field now opens in a `Popover(bare = true)`, a new mode with no surface of its own, and the
  field's own box casts the popover's shadow (`popover_shadow()`) in the field's shape.
  Building it turned up a `Field` bug: an adorned field draws its box on a row shell around a
  flat input, but a per-instance `input` override reached both, so a shadow or fill drew twice.
  The inner input now takes the override without what paints a box (fill, border, radius,
  shadow), using the new `SlotOverride::map_rules`.

- **A full-stack server's `cargo run` no longer builds the server a second time**
  (`idealyst-cli`). `idealyst dev` builds the server, then starts it with `cargo run`. When the
  tree moved in between (another agent's save in a shared checkout), `cargo run` compiled it
  again with the port closed, raced the watcher's build of the same save in the same target
  dir, and exited 101 when that save was half done. It now runs with the CLI as a rustc
  wrapper that refuses to compile. A stale run stops at once, and the session rebuilds the
  server through its watcher and starts that build. The start after a refusal may compile, so a
  target dir where cargo finds every build stale still gets a server.

- **A full-stack server that exited is started again by the next build** (`idealyst-cli`,
  `mcp-server`). With the server hot-patch tier on, a save made while the server was down went
  to the patch step. When the save matched the last build, the patch step applied nothing, so
  no build ran and nothing restarted the server. While the server is down, saves are now always
  built, and that build starts it. A spawn failure also marks the server down. The MCP's dev
  status drops the server's `server_down` once it answers again, instead of showing the last
  exit forever.

- **A virtualized `Table`'s header labels stay on their columns on web** (`backend-web` patch).
  After a sideways scroll and back, header cells showed other columns' labels. The web grid
  handed a cell's reuse class to JavaScript as a number, and a JS number cannot tell apart the
  classes `Table` gives its header cells (`u64::MAX - column`). Every header cell then went into
  one recycle pool and was reused for whichever column came next, keeping its old label. The
  class now crosses as its exact decimal string.

- **`insert_text` and `replace_range` on a web text area can be undone** (`backend-web`,
  `web-glue` patch). They spliced the text with `setRangeText`, which never enters the browser's
  undo history, so Cmd+Z after a typeahead pick did nothing or undid the typing before it. On a
  focused field they now edit through `execCommand('insertText')`, one undo step like the other
  backends'.

- **`insert_text` on a text area leaves the caret after the text everywhere** (`backend-web`,
  `backend-android-mobile`, `backend-windows` patch). Web's `setRangeText` left a collapsed caret
  before the inserted text; Android counted the inserted text in characters where Java counts
  UTF-16 units, so after an emoji the caret landed short; a Windows text area took a `\n` in
  the inserted text as a bare line feed, which a multi-line `EDIT` does not break on.

- **A `#[component]` body may end in a bare `.into()`** (`runtime-macros-expand` patch). The
  macro wraps the body's last expression in `IntoElement::into_element(…)`, which left a trailing
  `view(..).with_style(s).into()` with no target type (E0283), though the same body compiled in a
  plain fn returning `Element`. A bare `.into()` tail is now converted to `Element`. The components
  guide also says what to do when an inline `String` prop (a `Reactive<String>`) is passed on to a
  plain `String` field.
- **The "target dir drops sub-second file times" warning says what it measured** (`build-ios`
  patch). The warning that cargo will rebuild everything on a filesystem that rounds the file times
  it sets now names the two fractions it read back and the mount the directory is really on, and
  says that a volume configured there is not mounted at that path when its mount point was removed
  from the host side. It fired, correctly, for a target dir whose compose volume had been shadowed
  that way, and its old text sent the reader to check a setting that was already right.

- **A dragged table row stays under the pointer as it crosses other rows** (`idea-ui` patch). The
  held row's slide spring, on the same translate as its pointer-follow offset, was re-aimed at the
  0 it rested at each time the landing slot changed, and a spring re-aimed at rest still writes a
  frame: the row snapped back to its slot until the pointer next moved, flickering at every row it
  crossed (row and group drags in a plain `Table`). The springs are now only re-aimed when their
  target moves.

- **A web hot patch reaches the app root and the plain functions it calls** (`idealyst-cli`,
  `build-web`, `backend-web`, `runtime-vocabulary`, `idealyst-macros`). A patch took effect only
  in code reached through a `#[component]`: an edit in a plain root `fn app()` or a function it
  calls, an `effect!` or `spawn_then` callback set up there included, was built, reported as
  "N function(s) redirected" and never ran, through reloads and restarts too. `idealyst::entry!`
  now boots through `glue::__hot_root`, the build finds the root from that instantiation's name,
  exports it from the patch, and the page slots it (a plan at version 4, which a page that reads
  only version 3 refuses, so it rebuilds). A change some path reaches from neither a component
  nor the root (an app that boots without `entry!`) no longer patches silently: the build names
  it and the session rebuilds. An app picks up the hot root when it moves to the new `idealyst`.
- **A table group's band lines up with the rows' actions under a pixel edge inset** (`idea-ui`
  patch). With `inset_x` / `inset_right` set to `TableInset::Px`, the band's spanning cell took
  the trailing inset as inline padding, which its `row_kind: band` arm cannot zero: in a table
  that fits, the band's trailing `⋯` stood one inset left of the rows' `⋯` in
  `TableColumn::actions`; in a `scroll_x` table, where the band's bar is capped at the viewport,
  the actions ran one inset past the viewport's edge and were clipped. The band's cell now takes
  no trailing inset. Its actions keep the actions column's compact padding over an icon column,
  and take the trailing inset over a text column, ending where the rows' text ends.
- **A collapsible table group's rows indent under its band** (`idea-ui` minor). The band's title
  sits past its collapse toggle, while the rows' first cell started at the plain cell padding,
  so a child row read further left than its band. A collapsible group's rows now start one
  `group_row` step (`spacing.md`, restyleable) past the band's title. `TableGroup(indent_rows =
  Some(…))` turns it on or off for any group; a group with no toggle keeps its rows where they
  were unless it asks.
- **A table group's band continues the frozen columns' scroll-edge hairline** (`idea-ui` patch).
  In a plain `scroll_x` table, each frozen cell draws its inner-edge line while columns scroll
  beneath it; a band is one spanning cell with no frozen cell, so the line broke at every band.
  The band's bar now draws both edges at the frozen blocks' widths, across the row's full height,
  from the same scroll state (`band_edge` slot).
- **Resetting a resized column brings its header back with the rows** (`table` patch). In a
  `scroll_y` table, the split head's sizer floored each body column at the header's width as first
  laid out. For a column with a fixed width, that floor is just the column's width at that moment,
  so a table laid out at a resized width (334px, say), then reset to its spec (280px), kept a
  334px floor that overflowed the 280px track. The header followed the overflow and stood 54px out
  of line with the rows. A fixed-width column's sizer now takes no floor.
- **A table's actions column keeps its width when no column fills** (`idea-ui` patch). With every
  column given a width and none `fill`, a table wider than its columns stayed a browser auto table,
  which shares the spare width among every column: the 52px actions column grew to 105px in a 1280px
  table, and its menu buttons left a group band's. The unfrozen, non-icon columns now share the spare
  width in proportion to their widths, and frozen and icon columns keep theirs. A table with a
  content-sized column is unchanged.
- **A typeface's text falls back to its own generic family on web, not the browser's serif**
  (`css` patch, `backend-web` patch, `backend-ssr` patch). A `Typeface`'s `font-family` named only
  its family and its `@font-face` rules left `font-display` at the browser's default, so until a
  weight's file arrived its text was invisible, then set in Times. The family now carries its
  declared `SystemFallback` as a generic stack (`system-ui, sans-serif` for sans or none, `serif`,
  `ui-monospace, monospace`), and every `@font-face` declares `font-display: swap`.
- **The Robot's `get_logs` shows panics** (`runtime-shared` patch, `backend-web` patch,
  `backend-apple-core` patch). A panic went only to the platform log (`console.error` on web,
  NSLog on Apple); on web the page kept running, so an agent driving it saw a click do nothing
  and no error anywhere it could read. The panic hooks now also record the report in the Robot's
  log buffer under source `"panic"` (`runtime_shared::logging::record_panic`). A web Robot build
  also records uncaught JS errors and unhandled promise rejections (source `"js-error"`).
- **The MCP says when a driven app has panicked** (`runtime-shared` patch, `mcp-server` minor). The
  bridge's new `health` verb reports the app's first panic. `wait_for_app` lists it as `panicked`,
  and every Robot call adds a warning naming it, so an action that silently did nothing in a
  half-updated page is explained. Apps built before `health` simply report nothing.
- **`overlay(layer = …)` and `anchored_overlay(layer = …)` work in `ui!`**
  (`runtime-macros-expand` patch). `PortalLayer` came with a `.layer(…)` setter on both overlays
  but no entry in the macro's prop tables, so the inline form was rejected and a toast could only
  be lifted above a modal with the builder chain.
- **`describe` and `search` find the `push` and `notifications-fcm` SDKs** (`mcp-catalog`
  2.7.2). Both crates shipped without catalog entries; the `notifications` entry also no
  longer says server-side push delivery is the app's job.
- **A web recording asks for H.264 `avc3`, not `avc1`** (`media-writer` patch). On Chromium,
  `MediaRecorder` turns a bare `video/mp4` into avc1, which fixes the codec parameters once for
  the whole file. Recording a GPU surface's capture, Chrome logged `When using "avc1" for mp4
  encoding, the codec description is not supposed to change` at the start of every take, with
  no resize in the app. The writer now asks for `video/mp4;codecs=avc3` first; it keeps the
  parameters in the stream, so the file is still MP4 and plays the same. Browsers without
  `avc3` fall back to `video/mp4`, then WebM, as before.

- **`idealyst dev --web` names the version gap on a project older than idealyst 6.0.0**
  (`idealyst-cli` patch). A local web dev session builds with the facade's `dev` feature, which
  idealyst 6.0.0 introduced, so a project locked to an older idealyst stopped in its first
  build with cargo's bare "does not have that feature". The CLI now reads the project's
  `Cargo.lock` first and says which idealyst it found, and that the way out is to bump it to
  6.0.0 or later or to run CLI 1.29 or older.

- **A table group's band lines up with the rows' text under a pixel edge inset** (`idea-ui`
  patch). With `inset_x` (or `inset_left`) set to `TableInset::Px`, a `TableGroup` band's
  toggle and title sat one inset further in than the rows' text: the pixel inset padded the
  band's cell inline, which the band's own `row_kind: band` arm cannot override, and the band's
  lead took the inset as well. The band's cell now leaves the leading inset to its lead. Token
  insets were not affected.

- **Generated wrappers build with the app workspace's debug-info settings** (`build-ios` minor,
  `build-android` patch, `build-macos` patch, `build-linux` patch, `build-windows` patch,
  `build-terminal` patch, `build-sim` patch, `build-ssr` patch). A wrapper is its own cargo
  workspace, so the `[profile.*]` of the app's workspace never applied to it and every crate
  compiled with cargo's default full debug info. With `debug = false` for dependencies, CrewForge's
  iOS wrapper still held a 412 MB `libruntime_layout` (42 MB in the workspace's own target) and a
  7.4 GB `deps/`. The generated manifest now carries `debug`, `split-debuginfo` and `incremental`
  from the app workspace's `dev` and `release` profiles (`build_ios::with_app_profiles`); settings
  that change the program (`opt-level`, `panic`, `lto`, …) are not carried. The first build after
  upgrading recompiles the wrapper's graph once if your workspace sets any of the three.

- **A build no longer leaves a dead incremental session per crate** (`build-ios` minor,
  `build-runtime-server` patch). From a crate's second compile on, rustc keeps the session it
  copied from beside the new one until the crate's next compile, each with its own dependency
  graph and query cache. On CrewForge that was 2.2 GB of the web build's 4.9 GB `incremental/`,
  2.0 GB of its 4.6 GB `incremental-hotpatch/` and 1.8 GB of the dev server's 4.5 GB. The
  post-build prune, `idealyst clean --stale` and every hot-patch replay now remove it
  (`target_gc::prune_superseded_sessions`), under the session's own rustc lock.

- **An `svg` with no size of its own lays out at its document's size on iOS and Android** (`svg`
  patch, `backend-ios-mobile` minor, `backend-android-mobile` minor). Neither native view had a
  layout measure, so an `Svg` without a `width` / `height` in its style collapsed to 0×0 and drew
  nothing; web and Windows sized it from the document. iOS now reports the document's size as the
  view's `intrinsicContentSize`, measured through the new
  `IosBackend::install_intrinsic_content_measure` (re-measured with
  `intrinsic_content_size_changed` when new markup changes the size); Android sizes it through the
  new `AndroidBackend::install_intrinsic_size_measure` (one dp per SVG unit, re-measured with
  `backend_android::intrinsic_size_changed`). A `width` / `height` in the style still wins. The same fix also covers
  SVG masks on iOS, which drew their mask content onto the view and hid the masked content: the
  offscreen a mask (or a filter layer) renders into is now UIKit's current context, which
  `UIBezierPath` draws into. Strokes no longer panic objc2's encoding check in debug builds
  (`CGLineCap` / `CGLineJoin` are 32-bit).

- **`idealyst test --web` starts Chromium on Linux hosts that restrict user namespaces**
  (`idealyst-cli`). On Ubuntu 24.04 (`kernel.apparmor_restrict_unprivileged_userns = 1`) and in
  most containers, Chromium's sandbox aborts at startup ("No usable sandbox!"), so every device
  class failed with "the headless browser never opened DevTools" before a test ran. On Linux the
  runner now passes `--no-sandbox --disable-dev-shm-usage`, from the same source as `idealyst
  dev`'s headless web client. That client now passes them on Linux only, so on macOS and Windows
  it keeps Chromium's sandbox, as the test runner always has.

- **A long page title no longer squeezes the header's buttons** (`idea-ui-layout` patch). A flex
  row shrinks its items together, so on a phone a long title (a trail's last crumb) squeezed the
  primary's glyph button to its content's width (26 of 32 px) beside the ⋮. A `PageHeader`'s verbs
  now sit in one seat that keeps its size, at every width; the title truncates instead.

- **Toasts show above modals and drawers** (`idea-ui` patch). Portals stacked by mount order and
  `ToastHost` mounts first, so a modal's scrim dimmed a toast pushed while it was open (and it
  could not be dismissed) and a drawer hid it. The host's overlay is in the topmost portal layer
  now; it stays click-through outside its cards.

- **A `scroll_y` table's header takes its columns' widths** (`idea-ui` patch). The header lays out
  above the rows' scroller in a grid whose tracks follow the body's measured column widths, but each
  header cell also kept its column's own `width` / `max-width`. When the body stretched fixed columns
  to the table's width (they sum to less than it), a header cell stayed at its spec width inside the
  wider track, so its band, divider and resize handle, and any right- or centre-aligned label, sat
  left of its column. Header cells of a split head now take their width from the tracks alone.

- **A scrolled `virtual_grid` tells Android it can scroll** (`backend-android-mobile` patch).
  `RustVirtualGrid` scrolls itself with `scrollTo` but kept `View`'s default scroll range, so
  `canScrollVertically` and `canScrollHorizontally` answered `false` at every offset and its
  scrollbars had no range. A parent that asks before taking a gesture, such as `SwipeRefreshLayout`,
  took every downward drag of a scrolled grid as a pull.

- **A page header with nothing to fold draws no empty ⋮** (`idea-ui-layout` patch). A phone header
  holding only its primary action, and a wide header with no record menu, still mounted an empty
  `ActionMenu`. It drew nothing but took the row's gap, so the primary stopped a gap short of the
  gutter, off the edge the toolbar and body keep.

- **The first frame on iOS has the real safe-area insets** (`backend-ios-mobile` patch). The tree
  mounts before its view joins a window, where the safe area reads zero, so every `safe_area`
  container and `safe_area_insets()` started without the insets and jumped to them a frame later.
  They now start from the insets of the window the view is about to join.

- **A `text_area` lays its text out where its padding says on iOS** (`backend-ios-mobile`,
  `backend-ios-core` patch). Its `padding_*` now insets the text, as a label's and a text field's
  do, in place of UIKit's own 8 pt top and bottom and 5 pt side insets. A `code_editor`'s caret now
  sits on the text it edits, and a `Textarea` insets its text as the `Field` beside it does. A bare
  `text_area` with no padding now has its text at its edge, as on the other backends.

- **A `code_editor` draws its text in its own font on native** (`codeblock` patch). The editor's
  font, size, line height and colour sat on the drawn layer's wrapper, which CSS passes down on web
  but a native view never does: on iOS the text drew in the system font at 17 pt while the editing
  layer used the editor's font, so the caret ran off the glyphs further along each line. The drawn
  text now carries them itself.

- **A bottom sheet fits above the keyboard** (`idea-ui` patch). The keyboard lifts a `Modal` sheet
  by its height, but the sheet's height cap was measured against the whole screen, so a tall sheet
  rose past the top edge and took its first rows with it. The cap is now the room above the
  keyboard, and the sheet no longer pads for a home indicator the keyboard covers.

- **A phone `Autocomplete`'s search stays above its rows, with a ✕ beside it** (`idea-ui` patch).
  The sheet's search is its pinned head, so it no longer scrolls away with the rows, and the ✕
  closes the sheet without picking.

- **A phone `Autocomplete`'s sheet stays open on iOS** (`idea-ui` patch). The field hands focus to
  the sheet by blurring itself, and iOS reports that blur in the same turn, before the sheet's mode
  was flushed: the field read it as a departure and closed the sheet as it opened, leaving nothing
  to type into.

- **A date picker's calendar sits centred in its phone sheet** (`idea-ui` patch). Its cells are a
  fixed size, so the grid is narrower than the sheet and sat against its start.

- **A pinned `ActionBar` folds under the keyboard on a phone with a home indicator**
  (`idea-ui-layout` patch). The bottom safe-area inset is padding on the bar, which held it open
  against the fold's zero height, so the verbs still rode on the keyboard. The fold now clips a
  view around the bar.

- **A press that closes its own dialog, menu or popover keeps its `spawn_then` reply**
  (`runtime-vocabulary` minor, `idea-ui`). A "Hand in" that closed its confirmation dialog lost
  its reply, because the reply was tied to the pressed control and the control left with the dialog:
  the request landed and the screen's busy flag stayed set. idea-ui's `Modal`, `Menu` and `Popover`
  now call `mark_overlay`. When an `if`, `match` or `presence` removes them, a reply owed to a
  control inside still runs while whatever opened the overlay stays mounted. The removed scopes'
  signals stay allocated until that reply has run, so one that writes the closed overlay's own state
  writes harmlessly. A reply whose opener has also gone, or whose screen a navigator popped, is
  still dropped. `examples/spawn-anchor-repro` shows the cases side by side.

- **`ToolbarSearch` keeps its field under the glyph on a phone** (`idea-ui-layout` patch). idea-ui's
  `Popover` opens as a bottom sheet below `Sm`, whose scrim would cover the list the search narrows.
  `AdaptivePopover` keeps `sheet_serves()` as its one switch.

- **A `presence` releases what it animated out** (`runtime-vocabulary` patch). It detached the
  exiting nodes and dropped their scope but never told the host they were discarded, so every
  `Modal` that closed left its views behind: on iOS a retained view and a layout node per view, on
  web the listeners pinning the detached element.

- **A view with hover or press styling no longer aborts at mount on Linux** (`backend-linux`).
  Looking up its controllers asserted on the list's item type. A press-down pressable (a menu
  button) also stays pressed only until its release; its press-state gesture was never grouped
  with the one that claims the press.

- **An app rooted in several nodes, or in an `if` / `match` / `for`, is laid out on native**
  (`runtime-layout` minor, `backend-macos`, `backend-ios-mobile`, `backend-android-mobile`,
  `backend-linux`, `backend-windows`). The root had no layout box: the window was empty on macOS
  and Linux, and several root nodes sat on top of one another on iOS, Android and Windows. Several
  stack in the window and a lone one fills it. Backends call the new
  `LayoutTree::blockify_root` as they mount.

- **Native tables resolve the same way every time** (`runtime-layout`). A table (a grid of `auto`
  columns) inside another table's cell was laid out in a random order, wrong in about half of all
  runs and different again on the next pass; a table sized by its content kept its first width
  whatever its cells became; and a cell with a width kept its column's after leaving the table.
  A pass in which no table changed no longer resolves them again (2.2 to 0.04 ms for 1600 cells);
  one that changes a table costs up to about 1.9 times what it did.

- **A `wrap-reverse` box whose lines overflow keeps them at its start on native**
  (`runtime-layout`, taffy 0.16). They overflowed the far edge; CSS and web overflow the near one.

- **`location::current` asks Android for a fix** (`location`). It only read the last known one, null
  or old where no other app uses location. It now asks the best provider that is on (the fused one
  from Android 12) for a fix made after the call, with the newest known one after 30 s, and needs no
  Activity.

- **Asking for location works on Android 12+** (`permissions`). Precise location was asked for alone,
  which Android ignores without a dialog, and a user who chose approximate read as not granted.
  `LocationAlways` asks for the foreground grant first, as Android 11+ requires, and is that grant
  alone below Android 10, where it could never be granted. A request made when the Activity is gone
  resolves instead of hanging.

- **`Table(drag_from_row)` without `on_reorder` is a plain table** (`idea-ui`). It panicked, so a
  table whose reordering is off while it is sorted another way, or for a user who can't edit,
  crashed the app.

- **An iOS stack shows the navigator's screen after back-to-back moves** (`ios-navigator-helpers`).
  UIKit drops a move made in the turn of a `reset`, and one made during a slide, so a reset and two
  pushes left the wrong screen on show. The presenter hands UIKit the whole stack, waits for a slide
  in flight, and hands it over again when it was dropped; several moves in one turn land as one
  transition.

- **Swiping back from the left edge works on iOS** (`ios-navigator-helpers`). UIKit refuses the
  gesture while its navigation bar is hidden, which it is in every stack.

- **`svg` builds for iOS** (`svg`). A chained mask recursed through a new closure type each time, and
  the compiler never finished instantiating it. `cargo check` did not show it.

- **A table that changes while it grows no longer aborts** (`backend-ios-mobile`, `backend-macos`,
  `backend-android-mobile`). The layout pass resized the grid, the platform reported a scroll from
  inside it, and the grid mounted cells under the pass's borrow.

- **Android: rows added to a table show without a scroll** (`backend-android-mobile`). The layout
  pass did not run the cell mounts a data change queues, so a row added to a table that fits never
  came, however it was added.

- **A dev session outlives its server** (`idealyst-cli`). On a native-only session the server's exit
  ended the session and the Robot relay with it; it is reported and the session goes on.

- **macOS nested scrollers chain a gesture they cannot scroll** (`backend-macos`). A horizontal
  trackpad pan over a vertical list inside a horizontal `scroll_view` (a Kanban board's column)
  stayed with the list, so the board never moved: AppKit gives a gesture to the innermost
  `NSScrollView` and it kept it. Now, as on the web, a `scroll_view`, `flat_list` or virtual grid
  that cannot scroll the axis a gesture starts along (no scroller on it, or content that fits)
  passes it to the enclosing scroll view, for the whole gesture and its momentum. A mouse wheel
  is vertical and shift+wheel horizontal. `overscroll-behavior: contain` / `none` keep every
  gesture, as in CSS. The scroll views keep responsive scrolling.

- **macOS animations tick at the display's refresh rate** (`backend-apple-core`, `backend-macos`).
  The animation clock behind `raf_loop` and `after_animation_frame` was a 60 Hz NSTimer, so a
  120 Hz ProMotion display got half the frames it can show, unevenly spaced against vsync, and
  tweens juddered. On macOS 14+ the clock is one `CADisplayLink` from the host root view
  (`-[NSView displayLinkWithTarget:selector:]`), which follows the window between screens; it is
  paused when nothing animates, and an NSTimer backstop ticks while the window is not on any
  display. On macOS 11–13 the timer drives the clock at the screen's `maximumFramesPerSecond`.
  Several loops share one tick, and the flush after it runs once per frame.

- **A `flat_list` data change on macOS and iOS keeps the rows that did not change**
  (`backend-macos`, `backend-ios-mobile`, `runtime-shared` minor:
  `primitives::virtualizer_diff`). Every change rebuilt every visible row.
  It is now one keyed batch, as on web and Android: surviving rows keep their view and state, a
  row whose item changed is rebuilt, and a change it can't batch (repeated keys, nothing left,
  more than 128 steps) still reloads.

- **A scrolled macOS `flat_list` keeps its offset** (`backend-macos`) through a layout pass or a
  data change; a `scroll_to` made as it mounts holds. Its rows follow a cross-axis resize, and it
  uses overlay scrollers whatever the "Show scroll bars" setting, as `scroll_view` does.

- **A percent translate animates under `transitions { transform }` on macOS** (`backend-macos`).
  Only px translates did; a panel going from `translateX(100%)` to `translateX(0%)` jumped. Percent
  translates also apply inside portals.

- **A child that stands out of its parent takes clicks on macOS and iOS** (`backend-macos`,
  `backend-ios-mobile`), unless an ancestor clips it, as on web. Directly overflowing children
  only: not one reached through a child that stays inside.

- **A transformed view is hit and measured where it paints on macOS** (`backend-macos`). Hit tests
  undid only the translate of a layer's transform, so a 36pt button turned 180° took clicks 36pt
  off. `absolute_frame`, the robot's rects and a touch's `position` count every ancestor's
  translate, scale and rotation.

- **A transform list's translates add up everywhere** (`backend-ios-mobile`,
  `backend-android-mobile`, `render-wgpu`, `backend-cpu`, `backend-macos`; `runtime-shared` minor:
  `StaticTranslate`). In `[translateX(100%), translateX(-24px)]` the percent replaced the px on iOS
  and Android, and the last entry won on wgpu and CPU. Web, Linux and Windows added them already.

- **Quitting a macOS app no longer aborts** (`host-appkit`, `backend-macos` minor:
  `NewCoreApp::stop_at_quit`, `runtime-world` minor: `leave_worlds_at_thread_end`, `host-winit`).
  The app is unmounted when it is told to terminate. Its cleanups ran from a thread-local's
  destructor, where one reaching another thread-local already destroyed aborted the process.

- **`scrollbar: Hidden` hides the bars on macOS** (`backend-macos`), on a `scroll_view`, a
  `flat_list` and a virtual grid. It was ignored.

- **A Robot screenshot can't abort the app on macOS or iOS** (`backend-macos`,
  `backend-ios-mobile`). Taken under the backend's borrow, it made the toolkit lay out and mount
  list rows, which borrow it again. The capture runs on the next turn.

- **`idealyst run <platform> --robot`** (`idealyst-cli` minor; macOS, Linux, Windows, terminal)
  builds the app with the Robot, without `idealyst dev`'s watcher and server.

- **Removing many styled views on macOS no longer takes time proportional to the views alive**
  (`backend-macos`).

- **`replace` onto another screen of a swap navigator shows it** (`runtime-vocabulary`). The route
  moved and the old screen stayed, so a redirect from an alias screen was a blank page.

- **A layout property given as a token lays out at the installed value** (`runtime-layout`). Native
  read a token's fallback, so an app that installed a 12pt page gutter still got the theme's 32.
  Paint and web already used the installed value.

- **Removing an absolutely positioned box no longer aborts native layout** (`runtime-layout`). A
  containing block left with no children kept the removed box in Taffy's hoisted list and the next
  pass panicked with "invalid SlotMap key used". The removed box's slot is kept until no list names
  it, whatever order the box and its ancestors are removed or moved in.

- **On wgpu, a scroll view's child keeps its `position` and `display`** (`render-wgpu`,
  `runtime-layout` `set_flex_shrink`). Pinning the child's `flex_shrink` reset both.

- **Padding on a `flat_list` insets its rows on macOS and iOS** (`backend-macos`,
  `backend-ios-mobile`). Rows ran edge to edge. They sit inside the padding, lanes divide what is
  left, and the main-axis padding is part of the scroll extent, as on web.

- **A padded multi-lane `flat_list` no longer overflows on web** (`backend-web`). Lane widths
  counted the list's padding, so the last lane ran past the edge by that much.

- **A `flat_list` whose data changes, or that is removed, no longer aborts on macOS**
  (`backend-macos`). Rows were released while the backend was borrowed. The reload and the releases
  run on a later turn. The list is also transparent, as on web, where AppKit's defaults covered
  what its parent painted.

- **A view placed by a translate as it mounts shows there in its first frame on macOS**
  (`backend-macos`). AppKit wrote the identity transform over it while building the layer tree, so
  a drag ghost flashed at the window's top-left.

- **Ctrl-F selects the term already in a `ToolbarSearch`** (`idea-ui-layout`). The find chord went
  to the field and left the caret in the old term, so typing added to it. The term is selected,
  inline, under the glyph or already open; a press on the glyph leaves it be.

- **`select_all()` on a text input no longer aborts the app on macOS** (`backend-macos`). It sent
  `selectAll:` to the `NSTextField`, which does not respond to it. It goes to the field editor; on
  a field that is not being edited it does nothing.

- **An `autofocus` field's `on_focus` runs after its `Ref` is filled on Windows**
  (`backend-windows`). The field took focus inside its own mount, so a handler reaching for the
  handle found none. Focus asked of a field that is still mounting lands once it is inserted, as
  on every other backend.

- **A `virtual_grid` scrolled as it opens lands where it was asked on iOS, macOS and Android**
  (`runtime-shared` minor, `backend-ios-mobile`, `backend-macos`, `backend-android-mobile`). A
  scroll issued in the flush that gave the grid its data (a schedule seeking to today) was clamped
  against a content size the grid had not written yet, so the grid stayed at offset 0. An app
  whose own header and footer follow the offset it asked for then showed other columns than the
  body: CrewForge's schedule read Mon 16 – Fri 20 over the cells for Nov 5–9. The backends now hold
  the request and land it once the content is sized and the grid has a viewport, clamped as the
  web clamps (`GridMetrics::landed_offset`).

- **`SplitView`'s inspector shows on a phone** (`idea-ui-layout`). At phone width the inspector
  docks under the content in a dock sized to its content (up to 45%). Native layout seeds a
  vertical scroller with a 0 flex basis, so the pane's scroller counted as 0 tall, the dock
  collapsed, and the content took the whole screen; the pane's fields sat below it on iOS. The
  pane's scroller now sets `flex_basis: auto`, which is what the web already did.

- **A screen built as several roots no longer lets a closed overlay cover it on iOS**
  (`runtime-vocabulary`). A `Page` with overlays returns a fragment, which a navigator mounted
  under a layout-less anchor: the stack's flow-fill found no node to land on, and iOS laid each
  root out as its own full-screen root, so an overlay drawing an empty `view {}` while closed sat
  over the whole screen and took every touch. A screen with no node of its own is now wrapped in
  one view, which takes the flow-fill and lays its roots out as a column, as the web does.

- **A Soft button shows its hover and press** (`idea-theme`, `idea-ui`). Soft took the filled
  variants' opacity dim (0.92 / 0.85), which does not show on a pale wash. On the seven intents it
  now steps its fill to `intent-<intent>-soft-bg-hover` / `-pressed`: the intent's `soft_bg` with
  the theme's `hover_overlay` / `pressed_overlay` over it, computed as the theme installs, so they
  follow a theme swap. The 14 names are canonical (`CANONICAL_SOFT_STATE_TOKENS`,
  `canonical_color`); `Tone` gains `soft_bg_state`, which a custom tone can implement and which
  defaults to `None` (the dim).

- **Action menus draw an entry in its `Action::tone`** (`idea-ui-layout`). `ActionMenu` and
  `ActionMenuSurface` passed only the label, icon, handler and test id to each row, so
  `Action::new(..).tone(tone::Danger)` drew a destructive verb in the default ink. The row's label
  and icon now take the tone's ink in the anchored menu and in the phone's sheet;
  `SheetActionRow` gains a `tone` prop for it.

- **A field in a popover opened from a modal takes focus on the web** (`backend-web`). The modal's
  portal traps focus with a document `focusin` listener that sent focus back whenever it landed
  outside the modal's portal, and a `Popover` (or menu) opened from inside the modal is a later
  portal, so its field lost focus the moment it took it. Focus that lands in a portal opened after
  the trapping one is now left alone; focus that escapes to the page or a layer below is still
  sent back.

- **Every `TableStyles` axis is a typed key at `idea_ui`'s root** (`idea-ui`). Only `TableVariant`
  and `TableHeadEdge` were re-exported, so an app restyle naming a cell's state (`TablePinned`,
  `TableRowHovered`, `TableSection`, `TableTone`'s neighbours, …) fell back to `raw_compound`
  strings. All of the sheet's axes are exported now.

- **A tab's label takes its tab's weight** (`idea-ui`). The `label` slot set `font_weight: Medium`
  itself, so restyling `tab` / `tab_active` / `tab_dot` to another weight left the text Medium.
  The label now takes its tab slot's weight (by the cascade on the web, copied on native), and a
  weight restyled onto `label` still wins. The default look is unchanged.

- **The layout kit's scrollers are in reach of a drag** (`idea-ui-layout`). `PinnedPane` and
  `SplitView` take `scroller: Option<Ref<ScrollViewHandle>>` and `on_scroll` for the region they
  scroll, and `Page` takes `on_scroll` for its own scroller (`PageFrame::scroll_to` already moved
  it). A list that reorders by drag in a pinned pane can now scroll the pane near its edges and
  report each scroll, the page's included, to its drag context (`DragContext::scrolled_by`). dnd's
  "Scrolling during a drag" docs say which scrollers to report.

- **Exiting `presence` content no longer outlives its owner** (`runtime-vocabulary`). A presence
  playing its exit when its own scope dropped (a dialog closing as `Create` navigated, which
  disposed the screen) kept the exiting content alive until the exit timer, though the state that
  content read had been freed with the screen. The robot's label search then read a label through
  the freed signal and panicked the app (`stale-signal-handle`), aborting the web module. A
  presence that tears down now finishes its exits at once: detaches their nodes and drops them.

- **`idealyst test` tests one build of the tree** (`idealyst-cli`). Its dev session watched the
  sources like any other, so in a shared checkout another session's saves rebuilt and reloaded
  the app mid-run, and every test until the rebuild landed failed at its first call. The session
  now runs with `--no-watch`; saves made during a run wait for the next one.

- **A fragment screen in a swap navigator fills its slot again** (`runtime-vocabulary`). The view
  wrapped around a screen with no node of its own took the flow-fill only from the navigator's
  placement, and a swap navigator passes none, so the wrapper was content-sized and a
  `flex_grow` page in it collapsed to its header: a virtualized body in it was 0 tall and drew no
  rows. The wrapper now carries the flow-fill on every navigator.

- **`tap_native` refuses a control its scroller clips away** (`runtime-vocabulary`). The point
  check looked at the window only, so on iOS a sheet's button below the sheet's fold (in the
  window, clipped to zero height by the sheet's scroll view) "tapped" with `{"mechanism":
  "hit_test"}` while nothing was pressed. Every native action (`tap_native`, `press_native`,
  `hover_native`, `drag_native`) now refuses a point outside the element's visible part with the
  same "outside the window … (scroll the element into view)" error, which `robot-test` already
  answers by scrolling the element into view and retrying.

- **`idealyst test` no longer tells a device row it runs in a browser** (`idealyst-cli`). A
  phone or tablet row serves its screen's control socket, and the runner set
  `IDEALYST_TEST_ENGINE` whenever a control socket existed, so every iOS and Android suite read
  `chromium`. The engine is now set on web rows only, and every row's suite gets its platform as
  `IDEALYST_TEST_PLATFORM`.
- **`idealyst test` waits out a cold native build** (`idealyst-cli`). The 240 s readiness wait
  started before the build, so a cold iOS build longer than four minutes failed with "app not
  ready within 240s". `idealyst dev` now reports each native target's first build
  (`build_started` / `build_finished` for `ios`, `android`, `macos`, `linux`, `windows`), and the
  runner waits for that `build_finished` before it starts the clock. A failed build ends the wait
  with the build's error.
- **A drag no longer sticks when a scroll unmounts its source** (`dnd`). Auto-scrolling a
  virtualized list far enough unmounted the dragged item, and its view took the drag's moves and
  release with it: the ghost stayed up, `dragging()` stayed true, and an auto-scroll driven by an
  edge target's `is_over` never stopped. When a `Draggable`'s scope drops mid-drag, its
  `DragContext` now carries a mouse or pen drag on from the app-wide pointer, so the release
  drops the payload where it lands, and cancels a finger drag, which has no app-wide channel. The
  unmounted source's `on_release` is not called. Each `DragContext` now listens to the app-wide
  pointer for its life, so it knows whether the button is down at that moment.

- **No fades on the wrong row after a virtualized `Table` drop** (`idea-ui`). Cells are
  positional, so after a drop the row that took the held row's index faded its grip out
  (`grip_on_hover`) and, with `row_drag`, faded its cells in from nothing. The grip and cell
  opacity fades are now off with the background fade while a row is held or lands, and for one
  frame after a drop target takes the row; they come back for ordinary hover.
- **The drag ghost no longer flashes at the window's top-left** (`dnd`). Its position was
  re-applied on a microtask that could run before the ghost mounted; it is now written as the
  ghost mounts, before its first paint.
- **Toolbar tab pills taller than idea-ui's are no longer cut off** (`idea-ui-layout`). The pill
  row's clip was a fixed 28 px line, so an app that restyled its controls taller (34 px pills)
  lost every pill's bottom edge. The line is now the tallest pill's measured height.
- **A wide drag ghost no longer widens the page** (`dnd`). `drag_layer` puts the ghost in a box
  pinned to the window's four edges that clips what overhangs and ignores the pointer, so a row
  ghost carried to the edge no longer adds a horizontal scrollbar. The app root needs no
  `overflow` or positioning for it.

- **`dnd::drag_layer` draws over an app shell** (`dnd`). The ghost relied on being the last
  sibling, and content with a `z_index` of its own (an `AppShell`'s page and drawer) painted
  over it: the preview was mounted and invisible. The layer now has `DRAG_LAYER_Z`.
- **A held row stacks over the rows it crosses in a virtualized table** (`backend-web` patch).
  `virtual_grid` sets a frozen cell's `z-index` inline, so the lifted row's frozen cells could
  not rise over another row's and slid under them. The row kept mounted for a drag
  (`keep_row_mounted`) is now raised as a whole, under the frozen bands.

- **Collapsing `AppFrame`'s sidebar to its icon rail no longer pops the labels or moves the icons**
  (`idea-ui-layout` minor, `idea-ui-nav` minor, `idea-ui` minor). `SidebarItem` swapped a list
  row for an icon button when the sidebar collapsed, so the label vanished and the glyph changed
  size and place on the first frame of the slide. It is now one row in both forms: the glyph
  holds its size and place, the label fades over the slide, and the row's tooltip is on only in
  the rail. `AppShell` eases a live sidebar width with the content's offset (it snapped), and
  exports the duration as `SIDEBAR_SLIDE_MS`. `Tooltip` gains `disabled`. A sidebar's content
  should be inset `SIDEBAR_INSET` (8) for the glyphs to stand in the middle of the rail; an
  item with no icon now shows its initial in both forms.
- **`SidebarToggle` is named for what a press does** (`idea-ui-layout`). "Menu" for the drawer,
  "Collapse sidebar" and "Expand sidebar" on a desktop (was "Menu" for all three), the desktop
  forms with a tooltip. `collapse_label` / `expand_label` change the words.
- **A `Dialog`'s head keeps its height when the back arrow appears** (`idea-ui-layout`). The arrow
  was a size larger than the ✕, so the title and rule moved down about 8 px.
- **`ListStates`' Retry has the test id `list-retry`** (`idea-ui-layout`).
- **A virtualized `Table`'s grip and row tint follow a reordered row** (`idea-ui` patch). The
  hovered row is held by index and a drop did not update it, so with `grip_on_hover` the grip
  showed on whichever row took the dragged row's old index until the pointer left.

- **A restyled view no longer flashes unstyled when another view is styled in the same turn**
  (`backend-web` patch). A restyle released the node's old CSS rule while its class swap was still
  queued for the batched flush; a class minted for another node in the same turn recycled that
  rule's slot, deleting the rule under an element that still carried its class. Any style recalc
  before the flush rendered the element with no rules, and its `transition` then ran from there:
  an `AppFrame` collapsing to its icon rail snapped the content to `margin-left: 0` and slid it
  back out. A released class rule's slot is now held until the queued swaps are applied.
- **A virtualized `Table` whose columns fit shows no horizontal scrollbar while its container
  resizes** (`backend-web` patch). Columns that share the scrollport are sized from a measured
  width, so the layout a narrowing produces still has the content at the width before; with
  `overflow-x: auto` that layout carried a bar on every step of an animated resize. `virtual_grid`
  holds the axis at `hidden` while its content fits and gives it back when the content is wider.
- **`idealyst dev` does not serve a page staged under another `--app-env`** (`idealyst-cli`
  patch). A full-stack session's server starts before its first bundle is staged and served the
  previous launch's `index.html`; with the wasm unchanged the app booted on the old environment,
  and `idealyst test --workers` stopped before any test with "the staged index.html holds no
  …IDEALYST_APP_ENV…". A staged page whose environment differs from the launch's is removed at
  start.
- **`LayoutTheme`'s doc example compiles** (`idea-ui-layout`). `install` and `with` are `Tokens`
  methods; the example imports the trait and is now a compiled doctest.

- **`load_url` waits for a slow navigation, and a busy tab is no longer reported missing**
  (`robot-relay` patch). The relay gave every DevTools command 3 s. On a debug build a
  navigation took longer to commit (`load_url: Page.navigate: … Resource temporarily
  unavailable`), and the check of the tab's pairing nonce — which runs on the page's main thread —
  timed out while the app was busy and read as "the driven tab is not in a browser this dev
  session launched (1 tab(s) searched)", test after test, while the app kept answering. Commands
  on the tab now wait as long as the request (`load_url`: 60 s by default; an explicit `cdp`
  screenshot likewise, `auto` still falls back after 3 s), and a failed search names what each
  tab answered.

- **A page loaded again under `idealyst test` no longer re-downloads and recompiles a large debug
  wasm before it can join the robot relay** (`idealyst-cli` patch). A debug build's wasm is hundreds of MB (CrewForge's: 225 MB), more than
  Chromium's default cache keeps, so the runner's browser fetched and compiled it again on every
  page load — after first waiting, up to Chromium's 20 s cache lock, for the previous load's
  write of the same entry — and the app mounts, and its page dials the relay, only after that.
  Every Chromium the CLI launches (`idealyst test`, the dev session's headless client) now gets
  `--disk-cache-size` at its maximum, and the runner's Firefox profile the matching cache prefs, so
  a load after the first is served from the cache.

- **Web robot builds no longer keep every screen they leave** (`backend-web` patch, `web-glue`
  minor). With the `robot` feature (every `idealyst dev --web` build unless `--no-robot`, and
  `idealyst build --web --robot`), each primitive's root element went into a strong JS `Set`
  the backend keeps for native introspection, and nothing removed it. One member pins its
  element and, through parent links, the whole detached screen: CrewForge still measured ~3,000
  DOM nodes per round trip between two virtualized-Table screens on backend-web 10.3.3 after a
  forced GC. The set is a `WeakSet` now. Builds without `robot` were not affected. `web-glue`
  adds `js::WeakSet`. backend-web's browser tests now start Chrome with
  `--js-flags=--expose-gc` (`webdriver.json`) for the regression test's `window.gc`.

- **Web: a discarded subtree's elements are freed** (`backend-web` patch, `web-glue` minor). Leaving
  a screen, swapping an `if`/`match` branch, removing a list row or scrolling a virtual grid's cells
  away kept every element of the old subtree for the life of the page: CrewForge measured +3,560
  DOM nodes and +5,640 listeners per visit to a virtualized `Table` screen, ~370 nodes per form
  screen, and a robot suite stalling near 100k nodes. A listener an element owns for its lifetime
  (press, touch, hover, focus, scroll, wheel, link, image load) usually holds a handle to that
  element, and a handle is a slot in the JS handle table, which is a GC root: element, listener
  and closure kept each other alive, and the detached subtree with them. `Host::release_subtree`
  was a no-op on web; it now drops those closures (after detaching the listeners) for the whole
  subtree, and the tracked listeners of unstyled inputs, toggles and sliders, which no style
  teardown removed. `web-glue` adds `Closure::into_owned_by`, `release_owned` and `Released`;
  `Listener::into_target_owned` records its owner. No app change is needed. A screen a navigator
  keeps mounted (`LazyPersistent`) is not released, as before.

- **Closing a modal on Android no longer focuses a field of the page** (`backend-android-mobile`
  patch). When the focused view went away (a modal closed with its field focused), Android
  re-requested focus from the window root and landed on the first visible text field: its
  `on_focus` ran and the keyboard could come up, where iOS and web leave focus nowhere. The host
  root is now the window's resting focus.

- **Robot taps and Tab focus behave in Firefox** (`backend-web` patch). Two web robot paths
  broke in a browser whose page has no window focus, or that scrolls on `focus()`:
  - A native tap gives the pressed element focus as a click does. That focus now passes
    `preventScroll`, since a click's focus never scrolls. A plain `focus()` let Firefox scroll a
    button resting against the scroll view's edge, so the release landed beside it and the press
    never ran.
  - A view's `on_focus` heard nothing when the robot Tabbed into it in a page without window
    focus (headless Firefox's, always). The robot delivers the `focusin` the browser withholds,
    and the listener asked `:focus-visible`, which matches nothing in an unfocused document. The
    robot's own delivery now says the focus is visible, as it would be for a Tab or a text field.

- **A label whose font changes is re-measured on native** (`runtime-layout` patch). A font
  weight, size, family, style, line height, letter spacing, transform or line limit changes a
  label's measured size without changing its layout box, so the cached measurement stood: a
  label restyled from regular to semibold kept its regular width, and on iOS and Android its
  last word wrapped onto a clipped second line ("Cost" for "Cost items" in an active sidebar
  row). `LayoutTree::set_style` now re-measures a measured node when those inputs move, for
  every backend; a paint-only restyle (a hover tint) still leaves layout alone.

- **idea-ui labels carry their own ink and type on native** (`idea-ui` minor). The Select and
  date-picker trigger, a `ListItem`, a `Collapsible` text title and a linked `Breadcrumbs` crumb
  drew their text as a bare `text` relying on the container's color and font size, which native
  text does not inherit: iOS drew it in the system's black at 17pt (unreadable on a dark theme).
  Each label now wears a slot of its own from the theme — `Select`'s `label` (sized with the
  trigger, used by the date pickers too), `ListItem`'s `label`, `Collapsible`'s `title`,
  `Breadcrumbs`' `crumb_label` (brightened on the crumb's hover and focus). On the web, a
  `trigger` / `root` / `header` / `crumb` override that set `color` or `font_size` for the text
  must move to the new slot.

- **A tap on a button inside a tappable row no longer also taps the row on iOS**
  (`backend-ios-mobile` patch). A release-mode pressable's tap recognizer does not cancel touches
  in its view, so the raw touch went on up the responder chain to an ancestor's `on_touch` — a
  table row's tap — and a row's menu button opened the menu and navigated. The pressable now
  consumes its raw touches, as the press-down pressable already did.

- **An unshrinkable item in a flex row keeps its own width on native** (`runtime-layout` patch).
  The default `max-width: 100%` clamp also capped a `flex_shrink: 0` item in a row, where width is
  the main axis and CSS lets the item overflow. A pill wrapped onto a narrow row's second line came
  out squeezed to the row's width with its label wrapped, so a row that measures its items to
  decide what fits read widths that depended on its own limit and flipped forever. A
  `flex_shrink: 0` item whose parent is a flex row is now exempt from the clamp; in a column, or
  shrinkable, it is still clamped.

- **A `fill` column in `Table(scroll_x = true)` takes the space left on native** (`table` patch).
  As horizontal-scroll content the table was laid out at its max-content width, which sized the
  `fill` column to its whole one-line content: a long name pushed the table past a 945px
  scroller (1240px) instead of truncating, and a frozen fill column on a phone kept its content
  width instead of its `min_width`. With a fill column the scroll content is now the scroller's
  width, floored at its min-content width, as on the web: the table overflows only once the other
  columns plus the fill column's `min_width` no longer fit. idea-ui's native layout tests now
  register scrollers' axes as the backends do; they passed before only because they did not.

- **`idealyst dev --local` on iOS and Android takes rebuild requests** (`idealyst-cli` patch). The
  one-shot build had no watcher behind it, so the panel's `r`, the control endpoint and the MCP's
  `rebuild_dev` reached nothing and a change meant stopping the session. A request now rebuilds,
  reinstalls and relaunches the app, reported as a build of `ios` / `android`; one arriving
  mid-run gets a run of its own after it. Saves still do not relaunch on their own.

- **Two sessions of one app on one platform each get a robot selector** (`mcp-server` minor).
  `list_apps` gave both the same `name:platform`, and every robot tool refused it as ambiguous.
  A selector takes an `@pid` suffix (`todo:ios@4812`, or `todo@4812`), and `list_apps` shows it
  when two sessions share a name and platform.

- **The robot finds a screen's page scroller** (`runtime-vocabulary`). A navigator's screens
  registered under the navigator element (the first screen) or as detached roots (screens shown
  after a navigation), never under the scroller the layout wraps around the outlet, so
  `scroll_into_view` on a row below the fold of a page moved nothing. Screens now register where the
  layout put the outlet.
- **The robot measures a portal's content where it is drawn** (`runtime-vocabulary`). A menu flyout,
  sheet or popover registers under the element that opened it, and the robot clipped it to that
  element's scrolling or `overflow: hidden` ancestors: a submenu that flipped to open left of its
  menu read as zero-wide on the menu's edge, and `click` refused it. The visibility walk and
  `scroll_into_view` now stop at a portal's content. The tree is unchanged: the content is still
  the opener's descendant.

- **`VirtualRows::on_end_reached` fires when the first page fits** (`idea-ui`). The end check ran
  only on scroll, so a first page shorter than the viewport never asked for the next one. It now
  also runs once the table is laid out and whenever the row count changes; a fetch that adds no
  rows stays quiet.
- **A virtual table's select-all box lines up with the row boxes** (`idea-ui`). It sat 3.5 px to
  their left, outside the column-aligned wrapper the row boxes use.
- **Autocomplete multi-select rows put the checkbox beside the label** (`idea-ui`). The row was a
  column; the `option` slot's new `multi` axis lays it out as a centred row.
- **A leaving menu's or popover's backdrop lets clicks through** (`idea-ui`). For the exit
  animation the invisible full-screen catcher stayed hit-testable, so a click on the trigger right
  after Escape landed on it.
- **`stack-navigator` no longer pulls in `backend-linux` or `backend-macos`** (`stack-navigator`).
  Neither was used, and `backend-linux` made every host build of a UI crate compile GTK 4, which
  fails on Ubuntu 24.04's pango.
- **`idealyst lint`: another crate's `prelude` is not the framework's** (`lint`). With
  `use diesel::prelude::*;` in a file, `prefer-ui-macro` read every bare `text(…)` as the
  framework's. And `snapshot-loop` now catches `.get()` inside a call in a `for` header
  (`for x in filter(&q.get()).iter()`), which renders once and never updates; iterate a `memo`.

- **A provisioned kiosk app starts on its own** (`device-admin` minor, `build-ios`, `run-android`,
  `idealyst-cli`). After QR provisioning a device-owner app never ran: setup ended on the maker's
  launcher, so the app could not enrol, lock down or hide the maker's setup apps until someone
  opened it. At the last provisioning step the SDK now makes a `home_launcher = true` app the
  persistent home app, so setup ends in it and `ProvisioningComplete` arrives on that first start,
  and hides the packages named by the new `[package.metadata.idealyst.app.android]
  provisioning_hide` list and the QR code's `idealyst.hide_packages` admin extra (missing packages
  skipped). Neither step can fail provisioning. Regression run:
  `crates/sdk/client/device-admin/regression/provisioning-home/run.sh` on a throwaway emulator.

- **An Android build no longer links SDK resources from an earlier build** (`run-android`). When
  the dependency graph stopped contributing resources (an SDK removed), the compiled
  `sdk-res.flata` from the previous build stayed on disk and was linked again. A flat whose input
  is gone is now deleted before linking.

- **A layout transition animates on iOS** (`backend-ios-mobile` patch). A `transitions { left: … }`
  (or `top`, `right`, `bottom`, `width`, `height`, a margin or a padding) moved the box on the web
  through CSS and snapped on iOS: the frame pass wrote every Taffy frame at once, so a drawer
  sliding on `left` teleported in and out while its scrim, on an `opacity` transition, faded. A view
  whose style declares a layout transition now takes its frame changes inside a UIView animation of
  that duration and curve (the longest declared, so the box arrives as one). The first frame still
  snaps, as a CSS transition fires only on a change, and the keyboard's own frame block is left
  alone.

- **A fill column keeps filling a virtualized `Table` once it has a width** (`idea-ui` patch).
  With a live width — a resize saved in `column_widths`, or a `width` — a `TableColumn::fill`
  column became a fixed column in a virtualized table, so with the other columns sized too the
  row stopped short and the rest of the table stayed empty. Its width is now its floor, as on a
  plain table: it keeps taking the spare room and stays resizable.

- **A tab's label is the tab's size and weight on native** (`idea-ui` patch). `Tabs` kept
  `font_size` and `font_weight` on the tab's pressable and drew the label as a bare text node,
  which the web's cascade styled and native text, inheriting nothing, drew at the platform
  default: 17pt regular on iOS beside a 14px Medium web tab. The label is now its own `label`
  slot carrying the tab's type; its per-state colour is stamped as before. Restyle it through
  `TabsSlotStyles::label`.

- **A negative side margin reaches past the parent on native** (`runtime-layout` patch). The
  layout crate caps every normal-flow node at `max-width: 100%` of its parent's content box so
  text wraps as on the web. A stretched child with `margin_left` / `margin_right` negative — a
  list bleeding to the screen's edges through the page gutter — is meant to be wider than that
  box, so the cap held it at the content width and shifted it to the start edge, leaving a band
  the size of both gutters on the end side (a phone table whose rows stopped 32pt short of the
  right edge, on iOS, Android, macOS and the other Taffy backends; the web was right). A
  negative side margin now lifts the cap, as an explicit `width` or `position: absolute` does.

- **An Android `virtual_grid` cell whose content changed is rebuilt** (`backend-android-mobile`
  patch). The Android grid diffed cells by position only, so after a data change that rewrote a
  cell (a sorted table: same row and column, another record) the old content stayed on screen
  until the cell scrolled out and back. It now compares each cell's key, as web, iOS and macOS do.

- **`Table(styles = …)` styles every cell of the table** (`idea-ui` patch). The table's
  `head_cell` / `body_cell` overrides reached only the scrollbar corner; the cells the table
  adds (the select-all box, each row's selection box, the reorder grip) were built with default
  styles, so a per-table "no rule under the header" left a short line under the checkbox. Both
  overrides are now the default for every head / body cell, added ones included, with a cell's
  own `styles` layered over them — no need to repeat the override on each `TableCell`.

- **`Progress` renders inside a centering parent** (`idea-ui` patch). Its track sat in a bare
  wrapper view with no width, so in `Center`, an `align = Center` stack, or any shrink-to-content
  parent the wrapper — and the bar — collapsed to zero width. The track is now the root.

- **`idealyst docs` imports name public paths** (`idealyst-cli` via docs-app). Imports were read
  from the crate root's `pub use` items only, so an item re-exported in two hops (`TableGroup`,
  `TablePager`, `TableCards`) was imported from a private module and didn't compile. Imports now
  resolve each item's shortest public path through the module tree.

- **The catalog builds when the project's lock conflicts with the catalog's dependencies**
  (`idealyst-cli` patch). The catalog wrapper starts from the project's `Cargo.lock`, which was
  resolved with `catalog` off; the wrapper turns `catalog` on, and those edges can need newer
  versions than the project pinned (idea-ui 20.1.0's needs mcp-catalog ^1.39 where icons-lucide
  had pinned 1.38). Cargo won't move a pin both ends have locked, so every catalog build failed
  and every catalog tool came back empty (CrewForge). After a failed build the CLI now checks the
  resolve, unlocks just the package cargo names (`cargo update -p`, every other pin kept), and
  retries; if that doesn't settle it, it resolves fresh. The wrapper's lock is also re-seeded when
  the project's lock content changes, not when its file looks newer: in a devcontainer the two are
  written under different clocks.

- **idea-ui's `docs` feature, `DocControls` and `RefBuiltins` are gone; `idealyst docs` previews
  replace them** (`idea-ui`, `idea-ui-nav`, `idea-theme` major; `idea-ui-docs-derive` removed).
  The `DocControls` derive had no caller left. Drop `features = ["docs"]` from an `idea-ui` or
  `idea-ui-nav` dependency. An app type that implemented `RefBuiltins` for a picker implements
  `runtime_core::previews::PropControl` inside `#[prop_control]` instead (see the "Generated docs
  and live component previews" guide).
  - **`#[prop(...)]` on a `#[props]` struct field is parsed like the inline-props form**
    (`runtime-macros` minor). Arguments combine (`#[prop(static, example = 3)]`); before, anything
    but a lone `static` / `reactive` was silently ignored, so `#[prop(static, …)]` lost its
    `static`. `default = …` on a struct field is now a compile error: a struct's defaults are its
    `Default` impl.
  - **A growing `Surface` can shrink below its content in a column** (`idea-ui`). `grow` zeroed
    only `min-width`, so in a column (`AppShell`'s sidebar panel) the surface kept its content
    height and a scroll view inside it never scrolled; it now zeroes `min-height` too, as its docs
    said.

- **`idealyst docs` shows every component live, with a control per prop** (`runtime-core`,
  `runtime-vocabulary`, `runtime-macros`, `mcp-catalog` minor; `idea-ui`, `idea-theme`; `docs-app`,
  `idealyst-cli`). Each component page stacks a Playground (the component on a canvas at full or
  phone width, a props panel, Reset, and a Usage snippet: the `ui!` call the controls make, ready
  to copy), its Props and its Recipes, with "View source" showing the component as written. A
  prop gets a control from its type — text, switches, numbers, axis-enum and tone pickers, images,
  icons, optional values, attachable callbacks, element slots — and `#[prop(example = …)]` sets
  what a preview starts at. A type of your own implements `runtime_core::previews::PropControl`
  inside `#[prop_control]`. All of it is behind the new `runtime-core/previews` feature, which
  only the docs build turns on: dev and release builds compile no preview and no `PropControl`
  impl. Each component exports its preview under a symbol the catalog records (a `PreviewEntry`
  of its own, read with `ResolvedCatalog::component_preview` / `recipe_preview`, and written as the
  entry's `"preview"` key in the catalog document), which is how the docs site reaches components
  in private modules and past the web build's dead-code pass; a project's own zero-argument
  recipes now render live too. See the "Generated docs and live component previews" guide.

- **A `Modal` reads `presentation`, `dismissable` and `width` when it opens** (`idea-ui` patch).
  It read them once, when the component was built, so a presentation chosen by breakpoint
  (`rx!(if sheet_serves() { Sheet } else { Top })`) kept whatever the viewport said at build. On
  a cold Android boot the viewport is 0 until the first layout pass, so a tablet screen built its
  closed Modal at `Xs` and the modal opened as a `Sheet` for good: a 560dp card pinned to the
  bottom-left, whose full-width touch layer swallowed taps on the scrim in the middle of the
  screen (CrewForge kiosk). A change while the modal is open still waits for it to close. With a
  reactive `presentation` the portal is held mounted for the longest exit (a sheet's 240ms), so a
  card closing that way unmounts 90ms after its fade ends.

- **A `Sheet` modal on a wide screen is centered, and the scrim beside it dismisses**
  (`idea-ui` patch). A sheet takes the viewport's width up to the `surface` slot's `max_width`
  (560), but it sat flush left once the viewport was wider than that, and the card's
  touch-consuming layer spanned the whole width, so taps on the scrim either side of it did
  nothing. The surface itself is now the pressable that swallows taps on the card; the wrappers
  around it take no hits (`pointer_events: None`) and center it. On a phone the sheet still runs
  edge to edge, and centered and top-anchored cards lay out as before.

- **`idealyst mcp` no longer grows by a catalog copy on every query** (`mcp-catalog` patch).
  `ResolvedCatalog::build_from_json` leaked every entry it parsed, and the MCP server rebuilds
  the catalog on each catalog query to a running app and on every batch of source saves: one
  serving CrewForge held ~2.9 GB of catalog copies after a day, pushing its container into swap
  and the OOM killer. Entries are now memoized by their JSON text, so a rebuild allocates only
  the entries that changed. 300 rebuilds of the framework's own catalog grew the process by
  175 MB before and 0.5 MB after.
- **A killed `idealyst dev` no longer leaves its server holding the app's port** (`server`,
  `idealyst-cli` minor). A dev process SIGKILLed by a container's OOM killer left the project
  server running under init, so the next session could not bind the port and the browser talked
  to a stale server. A server on `server::router()` now exits when the dev process is gone: dev
  sets `IDEALYST_DEV_PARENT=stdin` and gives it a stdin pipe it never writes to, so the pipe
  closes when dev dies (`server::dev_parent`). Every server dev starts is also recorded in
  `target/idealyst/<package>/server.pid`, and the next session stops one still running (matched
  by pid and start time) before it binds the port.
- **`text(selectable = true)` selects on iOS** (`backend-ios-mobile`, `backend-ios-core`). It
  rendered an ordinary `UILabel`, which has no selection. A selectable text is now a read-only
  `UITextView` (`IdealystSelectableText`) with UIKit's own selection (long-press, handles, the edit
  menu), set up to render as the label does: the label's default font and colour, no insets or
  line-fragment padding, TextKit 1, and its text centred vertically in its frame as a label's is.
  It measures to the same size as the label for every style checked, and its glyphs land within a
  pixel of the label's (the two text engines' line heights differ by a fraction of a point).
  Padding, `max_lines`, alignment, styled runs, text transforms, text updates and the animated
  text colour reach it as they reach a label. A selectable text takes its own touches, so inside
  a pressable a press on it selects rather than presses.
- **`text(selectable = true)` lets the reader select and copy text** (`runtime-vocabulary`,
  `runtime-macros-expand`, `backend-android-mobile`, `backend-web`, `backend-ssr`, `wire`,
  `dev-server`, `dev-client` minor). No text could be selected on Android. The new prop asks for
  the platform's own selection:
  - Android builds a selectable text as a `TextView` with `setTextIsSelectable(true)` (long-press,
    handles, the copy menu), rendered as a label is. Other text stays on the fast self-drawing
    label, so only selectable text costs a `TextView`.
  - Web and SSR add `user-select: text`, which also overrides a `user-select: none` ancestor (web
    text is selectable by default otherwise).
  - macOS doesn't select yet: its labels stay unselectable, and they decline hit-testing, so
    `user_select: Text` can't select there either. (iOS selects as of the entry above.)
  - The prop is read when the text mounts, because Android has to choose the widget then. A
    backend opts in through the new `TextOps::create_selectable_text` /
    `create_selectable_styled_text`, which default to the ordinary creates. The runtime-server
    wire's `CreateText` carries the flag (`selectable`, defaulting to `false` for older
    recordings).
- **An Android `text` is a lightweight label that draws its own text** (`backend-android-mobile`).
  A `text` was a `TextView`, Android's whole text widget (editing, selection, autofill, autosize),
  whose constructor resolves the theme's text style for every label: 45–100 µs a label on an
  emulator, most of the cost of mounting a list. It is now `RustLabel`, a `View` that lays out
  and draws its paragraph itself (`BoringLayout` / `StaticLayout`) and caches the layout per
  width, so creating one costs about a tenth as much and the layout engine's measure probes are
  direct calls.
  - It renders as the `TextView` did: theme defaults are copied from a real `TextView` (one per
    theme and font scale), and measuring, line limits, ellipsis, alignment, spans, shadows and
    padding follow `TextView`'s rules. `tests/label-parity/run.sh` checks 22 cases on a device,
    content-sized and at a fixed width, for identical size and pixels.
  - Accessibility reads it as before: its text, the class name `android.widget.TextView`, and a
    text-changed event on every update (a `live_region` label is still announced).
  - On a 24-row roster mount (emulator medians), the build went from 21 ms to 8–10 ms, label
    creation from about 9 ms to 1 ms, and measuring labels in the layout pass from 2.9 to 1.9 ms.
  - Code that called `TextView` methods on a `text` node by JNI should use `RustLabel`: it keeps
    `TextView`'s names for `setText`, `getText`, `setTextColor`, `getCurrentTextColor`,
    `setTextSize`, `getTextSize`, `setTypeface`, `getTypeface`, `setGravity`, `getGravity`,
    `setMaxLines`, `setEllipsize`, `setShadowLayer`, `getPaint` and `getLayout`.
- **Styling and inserting views on Android is about twice as fast again** (`backend-android-mobile`).
  The style and insert paths called each View setter by name, which looks the method up on every
  call (1.5–7 µs on an emulator, against 0.1–0.2 µs through a cached method id). They now go through
  a per-call-site cached id (`jcall!`). A new view or label no longer has its zero padding written
  back to it. On a 24-row roster mount (emulator medians), style application went from 13.4 to
  5.8 ms, inserts from 4.8 to 2.0 ms, and the whole build from 29.5 to 21.2 ms. Behaviour is
  unchanged: a call on a receiver that lacks the method fails as a by-name call would.
- **Mounting views on Android costs about a third of what it did** (`backend-android-mobile`).
  Building a 24-row roster (about 160 views) took a median 87 ms on the main thread before its
  layout pass, now 30 ms, on an emulator. Most of it was JNI calls looked up by name:
  - A `view` or `text` is built and configured in one call (`RustViewFactory`), not about ten.
  - A view or label with no accessibility props skips the seven accessibility setters on
    create, which only restated a new view's defaults. Updates still write every value.
  - Style application reads the cached display density, looks its classes up once, writes the
    three scroll-surface setters in one call (`RustViewStyle`), and stops clearing a text
    shadow the label never had.
  - An insert no longer walks the inserted subtree's Java views when no sticky view is pending.

  Behaviour is unchanged. With `debug-stats`, the new `scheduled_task` and `host_*` phases
  break the build down by `Host` call.
- **Mounting a list of labels on Android no longer stalls the layout pass**
  (`backend-android-mobile`). Taffy asks a text leaf for its size about eight times while it
  resolves a flex layout, and each question was a fresh `TextView.measure` costing about eight JNI
  calls. A 24-row roster spent 55–120 ms in the layout pass after it mounted, almost all of it
  measuring text. Within a layout pass a repeated `MeasureSpec` is now answered from the pass's
  first measurement, and a measurement is one call into the JVM (`RustViewMeasure.probe`). The
  same mount's layout pass takes 1–4 ms. External views measured through `View.measure` share the
  path.
- **Content in a navigator screen slides with the Android keyboard** (`backend-android-mobile`). A
  `keyboard_avoiding_view` (`Padding`, animated) slides the views the keyboard moves, found by
  walking up the layout tree to the avoider. A stack screen is its own layout root, laid out against
  its outlet, so that walk stopped at the screen: everything inside one held still while the
  keyboard animated, then jumped to its final place in one frame. The walk now steps from a screen
  to the view hosting it.
- **`MediaStream::screenshot()` gets a frame on iPhone Safari** (`media-stream`). The detached
  `<video>` it reads from lacked `playsinline` and `muted`, without which iOS Safari may never
  decode a frame for it.
- **A float literal in an `f32` prop no longer trips `float_literal_f32_fallback`**
  (`runtime-macros-expand`). `ui! { Comp(inset = 16.0) }` coerced the literal with `.into()`,
  leaving its type to inference; rustc 1.97 warns about the `f32` fallback that settles it, and the
  lint is slated to become a hard error. `ui!`, `jsx!`, inline `#[prop(default = …)]` and
  `#[component(default(…))]` now give an unsuffixed float literal the suffix the field takes
  (`f64` when it accepts one, else `f32`), so no value changes.
- **`#[server]` accepts `mut` and pattern arguments** (`server-macros`). `fn f(mut input: String)`
  failed with "expected expression, found keyword `mut`", because the client stub reused each
  parameter pattern as an expression. The stub now binds plain names; the server fn keeps the
  author's pattern. Same for `#[channel]`, `#[subscription]` and `#[sse]`.
- **A resumed `idealyst dev --no-watch` applies edits made while no session ran** (`dev-reload`).
  They were held in the queue for saves made during the session, so the page ran the old code
  until a rebuild request while the server half, always built from scratch, ran the new code.

- **Escape closes only the topmost overlay on web** (`backend-web`). Every dismissable portal had
  its own window `keydown` listener, so with an `overlay(…, on_dismiss)` open above a dismissable
  `Modal` one Escape ran both handlers and closed the Modal too. One listener now calls the
  most recently mounted portal's `on_dismiss`, as macOS, iOS and Android's system Back do.

- **Android frees the views a rebuild throws away** (`backend-android-mobile`). The backend never
  implemented `Host::release_subtree`, so every view it created kept its registration (a JNI global
  reference and a layout node) after a reactive branch, keyed row, popped screen or closed modal
  removed it. The JVM could never collect those views, and every layout pass wrote a frame to each
  one: a kiosk rebuilding one list a minute held 16,000 views after 2.6 days, with p95 frames of
  93 ms. Discarded subtrees and a released portal's content are now freed at the next layout pass.
- **Android no longer keeps every scheduled callback alive** (`backend-android-mobile`). A
  microtask (one per signal flush), each raf-loop tick and each layout-pass retry held its
  `RustScheduledRunnable` through a JNI global reference that was never released. Posts nothing can
  cancel now hold no reference; the looper's queue owns the runnable until it runs.
- **`shadow` draws on Android** (`backend-android-mobile`). It was ignored, so menus, selects,
  popovers and raised surfaces drew flat. It is now an elevation shadow following the view's
  outline, its alpha corrected for the theme's shadow multiplier so it matches the opacity web and
  iOS show. Android lights shadows from above, so `x` has no effect and the shadow always falls
  downward. A stacking `z_index` still casts none.

- **A modal's card slides in whole on Android** (`backend-android-mobile`, `idea-ui`). Android
  clips a view to its bounds by default, and the wrappers around the card are exactly its size, so
  the card's bottom edge held still while its contents slid up inside it. Android now honours an
  explicit `overflow` as `clipChildren` (`Visible` turns it off, `Hidden` on; unstated leaves the
  default), and `Modal` states `overflow: visible` on its placement container and keyboard avoider.
  The clip is one level off from CSS: a parent's flag clips each child to that child's own bounds,
  so every wrapper above a moving view has to state it.
- **A scrim covers the whole screen on Android, system bars included** (`backend-android-mobile`).
  Portal overlays were children of the host root, which sits between the status and navigation
  bars, so a modal's scrim left both undimmed (and a one-pixel column at the right edge, from dp
  rounding at a fractional density). Overlays now live on the decor view, fill the window, and are
  padded by the root's offset, so their content keeps viewport coordinates as before. An
  absolutely-positioned child covering a `FullScreen` portal — a scrim — takes the window's frame,
  as it already does on iOS and web.
- **Android camera frames convert in vectorized blocks, straight into the stream's frame buffer**
  (`camera`, `media-stream` minor). `android_yuv` runs one block loop LLVM vectorizes, with the
  same arithmetic, rotations and output as the scalar loop it replaces, writing through the new
  `FrameWriter::write_rgba8_with`: a 1080p frame on a Mac takes 1-2 ms against 4-7 ms. The loop is
  fast only when optimized, and only CPU frames (a photo, a QR scan) pay for it, not a native
  preview. A dev build at `opt-level` 0 takes about 96-126 ms a frame;
  `profile.dev.package.camera` with `opt-level = 3` brings it to 4-6 ms. A release sized with
  `opt-level = "s"` or `"z"` should set `profile.release.package.camera` to `3`: the loop does not
  vectorize there and takes 10-12 ms at `"z"`.
- **A mounted screen can hear its own query change** (`runtime-vocabulary`): `ScreenNav` carries
  the query, read with `inject::<ScreenNav>()` and `active_query()`. `SwapNav` and `StackNav` are
  not provided yet when the first screen builds, so that screen could not follow a query-only
  navigation, which does not rebuild it.
- **Android: a radius arriving after a background keeps the background**
  (`backend-android-mobile`). The new drawable replaced the painted colour and was left empty, so
  the view went transparent.
- **Android: the keyboard avoider lets go of the views it moves** (`backend-android-mobile`). What
  author code does about `keyboard_inset()` is now in the layout it measures, and a view it
  predicted wrongly or dropped no longer stays translated.
- **A press on a text field or slider stays out of an ancestor `on_touch`** (`backend-web`), so a
  field in a clickable table row no longer fires `on_row_click`. The field keeps its context menu.
- **The save after a failed build always builds** (`dev-reload`). It could answer "no UI or code
  change", or take a hot patch, with the failed save's other files never built.
- **Android camera frames convert in Rust** (`camera`). The Kotlin per-pixel loop pinned the camera
  thread: 2.9 FPS at 960x1280 on an emulator in a release build is now 10-13. An unoptimized dev
  build is a little slower than before, about 2.5 FPS against 3.1.

- **A device owner can grant a runtime permission without a prompt** (`device-admin`):
  `set_permission_grant_state`, with `permission::CAMERA` and `RECORD_AUDIO`. Android's prompt
  is another app that lock task will not open, so a kiosk asking for one was refused unseen.
- **A tap outside a text input closes the keyboard on Android** (`backend-android-mobile`).
  The focused input kept focus and the keyboard stayed up, where iOS and macOS dismiss on an
  outside tap and the web blurs. A tap now blurs it and still presses what it landed on; a
  scroll, a tap on another input and a tap inside a `preserves_focus` region keep it, and
  `preserves_focus` now means something on Android.
- **An open Menu or Popover no longer flickers on macOS when the window lays out**
  (`backend-macos`). Each layout pass wrote the panel's unplaced fallback frame, and
  its tracker moved it back a tick later, so the frame between was committed. A pass
  now keeps a placed panel's origin and re-places it in the same pass when it resizes.
- **A view inserted by a timer or async update is laid out before macOS first shows
  it** (`backend-macos`). The only layout pass for such an update was a main-queue
  block, which could run after Core Animation's commit, so a rebuilt row could blink
  at zero size. The pass now also runs from a run-loop observer ahead of that commit,
  as on iOS.
- **A `--no-watch` rebuild request applies a save the watcher has not reported
  yet** (`dev-reload`, `dev-server`, `dev-events`: `disk_stamps`). A request sent
  right after a save forced a rebuild, and the next one answered "no change that
  reaches the program" from the earlier save with the new edit still queued. A
  request now also takes what moved on disk, on the web, server and runtime-server
  watchers, so a save with no gap before its request patches like any other.
- **Server patches reach more of a real app** (`build-runtime-server`, `dev-reload`,
  `idealyst-cli`; `--experimental-build` or `--experimental-server-patch`). Under
  `--no-watch`, a rebuild request that releases queued saves can patch the running
  server. Objects with more than 65,280 sections parse, and a static the linker
  stripped from the binary no longer refuses a patch, so large crates such as
  `api-server` patch. A generic instantiation named only by stripped code no longer
  refuses one, and one live code needs comes from the upstream rlib when that runs
  the same code. A session check that relinks the server no longer misleads the
  unchanged-function check for short functions.
- **A server patch's replay continues the build's incremental session, and is killed
  past `IDEALYST_SERVER_PATCH_BUDGET_SECS`** (default 60, `0` for no limit), after
  which the save rebuilds (`build-runtime-server`, `idealyst-cli`).
- **Android primitives** (`backend-android-mobile`). `activity_indicator` is visible
  and follows `size` and `color`. `on_end_reached` fires on `scroll_view` and
  `flat_list`. `flat_list` rows sit in their slot and honour `fixed_size`, so a
  list follows its data instead of stopping after the first row, and a torn-down
  list releases its adapter, rows and watcher.
- **`activity_indicator` follows a live size** on iOS, Android, macOS, Linux, Windows,
  the GPU backend and terminal, and layout follows it. Windows honours size at
  creation, so a `Large` spinner there is 32 tall.
- **Robot `press_native` lights `state pressed`** on backends without input injection
  (`runtime-vocabulary`). **iOS `is_shown`** no longer squares the opacity, and
  **macOS native opacity readback** no longer squares it.
- **Going to another web build configuration and back no longer serves the other
  configuration's bundle** (`build-web`).

- **A body edit reached only through a closure reaches the page** (`build-web`).
  A patch redirected only changed functions and their direct callers, but its
  jump table is read only by a component's hot call. So an edit that runs in a
  closure a component only boxes (a reactive `text`, an `on_click`), or in a
  function only such a closure calls, reported a hot patch and left the page
  running the old code. The plan now follows addresses and vtables up to the
  component.
- **Adding a component hot patches** (`runtime-macros`, `runtime-macros-expand`,
  `build-web`, `dev-overlay`, `runtime-macros-parse`; `--experimental-build` or
  `--experimental-web-additive`). Under `hot-reload` a component's impls live in
  a const named for it, so a new one renames no neighbour's symbol, and a
  renumbered function is paired with its base name, which covers derives and
  author impls. A new file patches when other files change only by `mod` and
  `use` lines and body edits. New writable state in an added body is refused
  before the replay. A refused save names each item that changed and says the
  comparison is with the last build. A name a file defines for itself no longer
  blocks a save.
- **Less generated code per macro use** (`runtime-macros-expand`,
  `runtime-vocabulary`). `website` −15%, `idea-ui` −7% by `-Zmacro-stats`.
  `runtime-macros-expand` now needs the matching `runtime-vocabulary`.
- **A failed first web build no longer leaves the server API-only**
  (`idealyst-cli`). The first good bundle restarts a server that started with
  none.
- **A server patch's replay runs at the server build's priority**
  (`build-runtime-server`, `idealyst-cli`; `IDEALYST_SERVER_BUILD_NICE`).
- **`idealyst dev` deletes dead sessions' registry entries when it starts**
  (`idealyst-cli`, `mcp-server`).
- **Robot `blur`, `focus` and `key Tab` run focus handlers in a page without
  window focus** (`backend-web`), so commit-on-blur fields save under MCP.
- **GPU anchored overlays flip and clamp** (`render-wgpu` major:
  `Painter::paint_text_input` gains a parameter).
- **`text_align` is the same on every backend** (`backend-macos`,
  `backend-ios-mobile`, `backend-ios-core`, `backend-apple-core`,
  `backend-android-mobile`, `backend-linux`, `backend-windows`, `render-wgpu`).
  It reaches text inputs on Linux, Windows and the GPU sim skins, and text areas
  on Linux and the GPU backend. A style that drops it, such as `Field` going back
  to `FieldAlign::Natural`, restores natural alignment on iOS, macOS, Android,
  the GPU backend and Windows `text`. On Apple Silicon Macs, `Right` and `Center`
  no longer swap. On macOS, an aligned field no longer loses its edit on focus,
  and styled text honours alignment. On Android an aligned input stays vertically
  centred.
- **Radio and Checkbox rows meet the 44pt phone tap target; Checkbox, Radio and
  Switch report checked state** (`idea-ui`).
- **`docs-app` compiles again** (`docs-app`).
- **Remote components using idea-ui load again: `&'static str` and
  `ImageSource` props cross** (`runtime-vocabulary` minor, `runtime-shared`
  patch, `runtime-macros-expand` minor, `idea-ui` patch). idea-ui 16 gave
  every interactive component and the row items (`Tab`, `MenuEntry`,
  `RadioOption`, `SelectOption`, `SegmentOption`) a `test_id:
  Option<&'static str>`, and idea-ui's `Image.src` became an `ImageSource`
  (idea-ui 14.1); neither type crossed the remote boundary, so a bundle
  using `Button`, `Stack`, `Tabs`, `Menu`, `RadioGroup` or `Image` showed
  "a prop of type `Option<&str>` can't cross from a remote component yet"
  (or trapped: "can't cross as plain data") in place of its screen. A
  `&'static str` now crosses as a string and the receiving side interns it
  (one leak per distinct string, inside the existing 64 MB interning
  budget); an `ImageSource` URL crosses as its `Reactive<String>` (a live
  one stays live), an asset as its id and source with embedded bytes. Also
  crossing now: `KeyboardKind` (`Field(keyboard = …)`) and idea-ui's
  `TextSpan` (`Typography(spans = …)`). Every app component's props can be
  checked up front with `remote::host::uncrossable_app_props()` (each
  `ImportArg` / `RemoteValue` reports what inside it can't cross;
  `#[derive(Remote)]` checks field by field) — the spike's idea-ui test
  asserts idea-ui's list, so a new prop type that can't cross fails CI.
  Within codec version 9 (unreleased): a field of these types, which a
  bundle sent as nothing, now carries its value.

- **Android builds on a clean machine: AndroidX is pinned, and Gradle
  module metadata is read** (`run-android` minor, `idealyst-cli` minor).
  With an empty `~/.idealyst/maven` and no gradle cache (a fresh Ubuntu
  24.04 box), `idealyst dev --local --android` picked the newest AndroidX
  — core 1.19.1 → lifecycle 2.11.0 — whose base artifacts are
  Kotlin-multiplatform umbrellas: the AAR holds only a manifest, so
  `unzip … classes.jar` failed (exit 11), and with those swapped by hand
  kotlinc failed on `NavigationEventDispatcherOwner`, because
  `androidx.navigationevent` is declared only in the `-android` variant's
  `.module` (CrewForge want_32aa547e). Every build now links one pinned
  closure, `PINNED_ANDROIDX` (fragment 1.6.2, activity 1.8.2, core 1.12.0,
  lifecycle 2.6.2, savedstate 1.2.1, recyclerview 1.3.2, drawerlayout
  1.2.0, coroutines 1.7.3 — 29 libraries, each an exact version and SHA-1,
  byte-identical to what the development machines' gradle caches held), so
  nothing is ever resolved as "newest". SDK `androidx` entries take a
  version (`["group", "artifact", "version"]`) and resolve with their
  transitive closure: where the POM defers to Gradle module metadata the
  resolver follows `available-at` to the `-android`/`-jvm` variant and
  takes that variant's dependencies, every download sha1-verified. **SDK
  authors:** a two-element entry is now accepted only for a pinned library;
  any other needs a version, and declaring a pinned library at another
  version fails the build. An AAR without `classes.jar` contributes no
  classes instead of failing. New `IDEALYST_MAVEN_CACHE` (moves the cache)
  and `IDEALYST_NO_GRADLE_CACHE=1` (ignores Android Studio's cache) let a
  build reproduce a clean machine. See `docs/android-packaging.md`
  ("Android libraries"). Tests: `run-android`
  `regression_kmp_umbrella_resolves_to_its_android_variant`,
  `regression_dependencies_declared_only_by_the_variant_are_resolved`,
  `regression_umbrella_aar_without_classes_jar_contributes_nothing`,
  `every_pin_is_fetched_at_its_exact_coordinate_and_nothing_else`, and
  (network, `--ignored`) `pinned_closure_is_complete_against_published_metadata`.

- **A field that prevents Escape keeps its overlay open on web and
  Android** (`backend-web`, `backend-android-mobile`). When the focused
  field's `on_key_down` returned `PreventDefault` for Escape (e.g. a field
  closing its own dropdown), web's window Escape listener still dismissed
  the overlay, and Android's `RustModalOverlay` — which saw the claimed
  key-down but not a claimed key-up — dismissed on the up. iOS and macOS
  already kept it open. Web now skips a prevented Escape; Android skips
  the up of a down a field claimed. robot-e2e
  `a_field_that_claims_escape_keeps_its_dialog_open` (all platforms) fails
  without the fixes; `backend-android-mobile`
  `regression_a_claimed_escape_down_keeps_the_modal_open` pins the Kotlin.

- **macOS: `on_key` hears a key a text field's `on_key_down` prevented**
  (`backend-macos` patch). The field's `on_key_down` and Escape's overlay
  dismissal ran from their own `NSEvent` local monitor, beside the
  app-level key monitor, and swallowed a prevented key; AppKit runs local
  monitors in no defined order, so `on_key` listeners lost the key-down of
  Enter in a field that submits on Enter (and of any key a field refused)
  whenever that monitor ran first. One monitor now runs the field's
  handler, then the app-level listeners (always), then Escape's dismissal,
  as the web delivers them. Covered by `tests/robot_native_key.rs`.

- **The macOS robot screenshot is upright** (`backend-macos` patch). Under
  the framework's own flipped host (`create_host_root`, what
  `idealyst dev --macos` mounts into) the `screenshot` verb returned the
  app upside down, text included: `renderInContext:` draws a layer in its
  own y-up space and skips the flip the compositor applies to a
  `geometryFlipped` layer. The capture now mirrors each layer-tree root by
  its `contentsAreFlipped`. Test: backend-macos `screenshot_orientation`
  (unflipped / flipped / layer-backed hosts, vertical and horizontal
  `scroll_view`, text).

- **Server-rendered and GTK pressables carry their accessible name**
  (`backend-ssr`, `backend-linux`). Both dropped a pressable's
  `AccessibilityProps`, so a glyph-only `Button(accessibility_label = …)`
  or a labelled `IconButton` had no name for a screen reader there. SSR
  now writes `aria-label` / `title` (hint) / `aria-hidden`, matching the
  live web pressable; GTK sets the accessible `Label` and `Description`
  (GTK owns the `HIDDEN` state, so `hidden` isn't written there).
  Windows, CPU and terminal still apply no a11y — they have no
  accessibility tree (`docs/accessibility.md`). Tests: backend-ssr
  `regression_ssr_pressable_carries_accessible_name`; backend-linux
  `regression_gtk_layout_behaviors` §23.
- **A navigator inside a reactive region's later branch sits under its
  screen's base** (`runtime-vocabulary`). `mount_screen` pushes the
  navigator base / screen state / route guards only for the synchronous
  screen build; a `ui!` `if` (any `Dyn` / keyed region) that realized a
  nested navigator on a later run — `if loaded { … }` once data arrived —
  did so with those stacks empty, so the navigator took itself for the
  root: it reported `/` as its path and resolved the whole URL against
  its own routes, and no link could reach it. The navigator handlers now
  install a `runtime_scene` region-context provider that captures the
  ambient navigator context when a region is created and re-enters it
  around each later realize (what `lazy` already did for its chunk body).
  Test: vocabulary `inbound_links`
  `regression_navigator_in_a_late_region_branch_keeps_the_screen_base`.
- **The `idealyst` CLI compiles for Windows again** (`mcp-server`).
  `dev-events` was declared only for unix hosts while the dev-session,
  build-wait and status modules use it everywhere, so `mcp-server` — and
  the CLI that embeds it — failed to build on Windows. It is a plain
  dependency now; `tests/manifest_platforms.rs` keeps it out of
  target-gated tables.

- **Escape closes an Android modal while a field in it has focus, on API
  37 too** (`backend-android-mobile`). From API 37 `TextView` takes an
  unmodified Escape itself — it blurs the field and reports the key
  handled — so the modal's `RustModalOverlay` never saw it and stayed
  open, and the app's key listeners never heard it. Fields are now a
  `RustEditText`, which passes that Escape on (after the field's own
  `on_key_down`, which can still claim it), as on API 36 and below and
  on every other backend.
- **Nothing else drives the app of an `idealyst test` run**
  (`robot-relay`, `robot-test`, `idealyst-cli`, `mcp-server`,
  `dev-events`). A bare `cargo test` of the suite discovered the app the
  run had launched (any live registration of the project would do) and
  drove it beside the run's own suite, and so could an agent's robot
  tools. Each reset state the other was asserting on: on Android the
  robot-e2e demo failed intermittently with a tapped count back at 0, a
  greeting already typed, an overlay left open. `idealyst test` now
  starts its session with `IDEALYST_DEV_LAUNCHED_BY=test`; the session's
  relay writes `"under_test": true` into its registrations;
  `robot_test::discover` skips such an app, and the MCP's robot tools
  refuse it with a message pointing at `run_dev` (`list_apps` shows the
  flag).
- **Two `idealyst test` runs of one project no longer drive each other's
  app** (`idealyst-cli`). Both ran their session as `idealyst dev
  --isolated test`; the second's `idealyst dev` was refused (one session
  per key), and the runner, which had snapshotted the project's
  registrations before the first run's relay registered, adopted that
  relay as "new" — so it ran its suite against the other run's app,
  concurrently with it, until the other run tore it down (broken pipe).
  Without that overlap it waited out 300 s for an app that never came.
  Now the runner refuses before building when a live session holds its
  key, naming its pid, launcher and age; takes only the registration its
  own `idealyst dev` (or a process it started) wrote, waiting for it
  rather than falling back to the first new one (`--windows`, whose
  Wine/remote app registers under no local pid, still falls back, but
  never to another live `idealyst dev`'s); and ends the wait with the
  refusal when its own session exits before registering. New
  `--isolated auto` takes the first free key of `test`, `test-2`, … for
  runs in parallel. A crashed run's entry (dead pid) holds nothing.
  Tests: `regression_a_run_whose_key_a_live_session_holds_is_refused_up_front`,
  `regression_a_launch_never_adopts_another_sessions_registration`,
  `regression_a_refused_dev_session_ends_the_wait_with_its_reason`,
  `isolated_auto_takes_the_first_free_test_key`,
  `a_crashed_sessions_key_is_free`.

- **`idealyst dev --android` builds again in its default (runtime-server)
  mode** (`build-android`). The generated runtime-server wrapper still
  depended on `crates/sdk/client/navigators/drawer` after that crate was
  deleted, so cargo failed before compiling anything; only `--local`
  worked. The dependency was dead — the wrapper registers nothing
  client-side — and is gone. `build-android`
  `regression_runtime_server_wrapper_names_only_crates_that_exist` checks
  every workspace path either wrapper names.

- **Content scrolled out of a scroller is visible to the robot even when a
  clipping container holds the scroller** (`runtime-vocabulary`, patch).
  `Visibility::clipped` cut the element by every `overflow: hidden`
  ancestor, including ones outside a scroller, so on Android — where every
  `ViewGroup` clips its children — a horizontal tab strip's last tab, far
  right of the screen-wide column holding the strip, was "not visible" and
  `click()` waited on it instead of scrolling to it (robot-e2e demo
  `click_scrolls_an_off_screen_tab_into_view`). A clipping ancestor outside
  a scroller now judges the scroller's box, which scrolling brings the
  content into; `clips` is innermost first. `visible_frame` is unchanged.
  Test: `robot_visibility_clip`
  `regression_tab_scrolled_out_of_a_strip_in_a_clipping_column_is_visible`.

- **A `text_input`'s cancelable `on_blur` is reachable from `ui!` and runs on
  macOS `blur()` and on Windows** (`runtime-vocabulary`, `runtime-macros`,
  `runtime-shared` docs, `backend-macos`, `backend-windows`, `mcp-catalog`).
  The `text_input` an app writes in `ui!` is the glue wrapper, which had no
  `on_blur` (only the builder did), and `ui!` rejected the prop — so
  `on_blur` could not be used at all. `text_input(on_blur = || …)` and the
  chained `.on_blur(…)` now work, and `BlurOutcome` is exported at the root
  (`runtime_core::BlurOutcome`). The glue `text_area` gained the
  `.on_key_down(…)` its builder already had. macOS: a programmatic or robot
  `blur()` resigned the field without asking `on_blur` (only an outside
  click did); it now asks while the field holds focus, and `Keep` leaves it
  editing, as on iOS. Windows dropped `on_blur` at create: the `EDIT`'s
  `EN_KILLFOCUS` now runs it, and `Keep` takes focus back on the next turn
  unless focus moved to another field or another app (`blur_policy.rs`).
  Tests: runtime-vocabulary
  `regression_ui_text_input_on_blur_reaches_the_backend_and_can_keep`,
  `glue_text_input_on_blur_threads_to_backend`,
  `regression_glue_text_area_on_key_down_threads_to_backend`; backend-macos
  `focus_attach` `regression_blur_asks_on_blur_and_keep_keeps_focus`;
  backend-windows `blur_policy` (3, any host) and
  `regression_text_input_on_blur_keep_takes_focus_back` (Windows / Wine);
  the robot-e2e demo's name field counts its blurs
  (`focusing_a_field_reports_it_focused`, web / macOS / iOS).

- **Robot `focused` is true for a focused web field from the first focus**
  (`runtime-vocabulary`, `backend-web`, `host-mock`). Under
  `idealyst test --web` (and by hand in a browser window that wasn't the
  OS's focused window) `assert_focused(true)` failed on a field that held
  `document.activeElement`: Chrome fires no `focus` event for
  `element.focus()` in a window without OS focus — which a headless test
  browser never has — and `focused` was replayed from those events. The
  robot now asks the toolkit at query time through the new
  `IntrospectionOps::is_focused` (web: `document.activeElement`), falling
  back on the field's focus notifications on backends that don't answer
  it. A `text_area` reports `focused` where the backend answers it.

- **A `text_input`'s `on_focus` runs on Android, and every backend reads
  the robot's `focused` from the toolkit** (`backend-android-mobile`,
  `backend-ios-mobile`, `backend-macos`, `backend-linux`,
  `backend-windows`, `idealyst-cli`). Android installed no focus notifier,
  so a field's `on_focus` never ran there and `focused` was always false;
  its cancelable `on_blur` (the builder's) was dropped at create too. Every
  Android `EditText` now carries a `RustFocusListener` (new Kotlin runtime
  class — an older staged runtime soft-fails to the old behaviour) that
  runs both and takes focus back on `Keep` when no other view took it; the
  style states' focus listener chains behind it instead of replacing it.
  iOS: blurring a field that wasn't focused (or whose `on_blur` kept
  focus) no longer reports `on_focus(false)`. `IntrospectionOps::is_focused`
  is answered on iOS (`isFirstResponder`), Android (`View.isFocused()`),
  macOS (the window's first responder / field editor), Linux (the window's
  focus widget, kept while the window is inactive) and Windows
  (`GetFocus()`), for `text_area` too. `idealyst test --web` turns on
  DevTools focus emulation, so the headless page gets `focus` / `blur`
  events and an app's `on_focus` runs under test as it does for a user.
  Tests: backend-android `text_focus_policy` (4), backend-ios
  `text_input_focus` (simulator), backend-macos `focus_attach`
  `is_focused_reads_the_first_responder`, backend-linux `robot_focus`,
  backend-windows `regression_windows_disabled_text_input_still_editable`
  (now also checks `is_focused`), idealyst-cli
  `regression_headless_page_emulates_window_focus`, and the robot-e2e
  demo's `focusing_a_field_reports_it_focused` asserting the field's own
  `on_focus` (web, macOS, iOS, Android).

- **iOS: a text field with a typed keyboard no longer aborts the app**
  (`backend-ios-mobile`). Every `Email`, `Phone`, `Number`, `Decimal` or
  `Url` field panicked in debug builds as it mounted — "invalid message
  send to -[IdealystTextField setKeyboardType:]: method not found". On
  iOS 26 `UITextField` forwards its text-input-trait setters to an
  internal object, and objc2's debug-build check looks for the method on
  the field's own class. Each trait now goes to the receiver the
  Objective-C runtime itself picks (the field when it implements the
  selector, else its forwarding target), including `secureTextEntry`.
  Covered on the simulator for every kind, plain and secure
  (`tests/keyboard_kinds.rs`).

- **iOS: `flat_list` rows are laid out at their cell's width**
  (`backend-ios-mobile`). Each row was laid out against the window, so in
  a list padded 16pt each side a card was 402pt wide in a 370pt cell and
  its right 32pt — where `TableCards` puts the actions menu — was off
  screen. A row is now laid out against its `UICollectionViewCell`'s
  content view.

- **`ItemSize::Measured` lists are spaced by their rows' rendered size on
  iOS, macOS, Linux and Windows** (`runtime-layout`, `runtime-shared`,
  `backend-ios-mobile`, `backend-macos`, `backend-linux`,
  `backend-windows`). These backends treated `Measured` as `Known`, so
  every row kept the author's estimate: `TableCards`' 132pt-estimated
  cards were 200pt tall and each overlapped the next by 58pt. Each backend
  now measures a mounted row at its cell's cross size
  (`LayoutTree::measure_main`, new), reports it through
  `set_measured_size`, and respaces the list — and measures again when the
  row's content changes, as web and Android already did.

- **macOS and Linux: a change inside a mounted `flat_list` row lays the
  row out again** (`backend-macos`, `backend-linux`). Rows are detached
  layout roots the main pass never reached, so a restyle, text change or
  new child inside a visible row kept its mount-time frames (a child grown
  from 80 to 150pt still drew 80pt) until the row scrolled out and back.
  The layout pass now re-lays out any mounted row whose subtree changed,
  in `Known` and `Measured` lists alike.

- **The robot finds an icon-only button by its accessibility label**
  (`runtime-vocabulary`). A `pressable` (or `view`) registered no label of
  its own, so `IconButton(label = "Open menu")` — announced as "Open menu"
  by VoiceOver — came back `label: null` and `find_element(label = "Open
  menu")` found nothing, on every backend. An author's a11y label is now
  the element's robot label.

- **robot-test waits out a busy app instead of panicking** (`robot-test`,
  `robot-relay`, `runtime-shared`). A locator with a 20 s timeout failed at
  the first `find_all_elements failed: app response timed out`: the lookup
  inside every wait loop (locating, assertions, `count()`, `label()`,
  `assert_path`) panicked on any bridge error. A busy or briefly absent app
  is now "not yet" until the timeout; an unanswered action is not resent
  (it may still run) and fails at once. The relay's timeout error says the
  app is the slow side and names the verb and wait; the native bridge's
  "timeout: UI thread polling not running" now reads the same way; a
  client-side timeout says the client gave up (`robot_test::CallError`).
  A reply arriving after the client timed out was read as the answer to
  the next call; replies are now matched by id.

- **`idealyst dev` hands a simulator / emulator app every variable it
  advertises** (`run-ios`, `run-android`, `idealyst-cli`). The iOS
  simulator launch forwarded only the robot relay URL and
  `IDEALYST_TEST_DRIVER` as `SIMCTL_CHILD_*`, so a full-stack app never
  received `IDEALYST_SERVER_URL`: `server::dev_base_url()` was `None` and
  with `--port` every server call went to the app's compiled-in port
  ("The network connection was lost"). The Android app got only the
  test-driver flag. Both launchers now take the session's list
  (`RunOptions::env_vars`, new on both crates): iOS passes each as
  `SIMCTL_CHILD_<name>` (`run_ios::simctl_launch_env`), Android bakes them
  into the `IdealystEnv` manifest meta-data and `adb reverse`s every
  loopback port among them (`run_android::loopback_reverse_ports`).

- **A dev session nothing vouches for is no longer "started by a person"**
  (`idealyst-cli`, `dev-events`, `mcp-server`). Every session without
  `idealyst mcp`'s marker was recorded as `launched_by: "user"`, so one an
  agent started through `nohup` was refused as a person's. `user` now
  means stdin was a terminal; otherwise it is `unknown`
  (`dev_events::sessions::LAUNCHED_BY_UNKNOWN`), and `list_dev_sessions`
  and the refusal say so.

- **iOS: `tap_native` on a wrapper presses what is under its center**
  (`runtime-vocabulary`). The hit-test tier (iOS, any backend with a hit
  test and no input injection) checked the point and then pressed the
  element the test addressed, so a test id on a transparent wrapper around
  a pressable (idea-ui `Button` with a reactive `loading`) answered "action
  'click' not available" where web's real input pressed the pressable. It
  now presses the deepest element whose hit test contains the point, as a
  finger does. The covered / not-visible / outside-window refusals are
  unchanged.

- **Android: `back_enabled(false)` on a stack's root holds without a native
  presenter** (`runtime-vocabulary`). The lock only ever reached a stack
  presenter; a stack without one (the outlet-swap path) let Back finish the
  Activity. It now takes Back through the app's system-Back handlers: a
  locked top keeps it and a pushed screen pops.

- **Android: an Activity re-created before the old one stopped reads as
  visible** (`backend-android-mobile`). The old Activity's late `onStop` /
  focus loss reported into the new app, leaving `app_visible()` and
  `app_focused()` false while it was on screen. Only the newest Activity's
  observer reports now.

- **Web: a lazy chunk that fails to load no longer crashes the app**
  (`wasm-splitter`, `wasm-split-macro`, `wasm-carve`, `build-web`,
  `runtime-macros`). The `#[component(lazy)]` wrapper panicked
  (`Failed to load wasm-split module` → `RuntimeError: unreachable`) when its
  chunk fetch failed — for example in a tab still running a build whose
  `pkg/` files a deploy had removed. Now: the loader retries a brief network
  failure (no response, 408 / 429 / 5xx) twice; a 404 / 410 (the running
  build's chunk is gone) reloads the page once, guarded per chunk URL in
  `sessionStorage`; any remaining failure renders the component's `error`
  UI, and `LazyError::retry()` fetches again — on every lazy component, not
  only `retryable` ones. `#[wasm_split(module, fallible)]` is the new macro
  form that returns `Result` instead of panicking. The loader JS ships with
  the CLI (`build-web`), so apps pick it up on their next build with a new
  CLI.

- **`permissions`, `file-export` and `file-picker` require the
  `backend-android-mobile` their Kotlin needs.** `permissions 3.0.1`'s
  Kotlin named `io.idealyst.runtime.RustPermissionsResult` (added in
  `backend-android-mobile 4.1.2`) without depending on the backend, so
  `cargo update -p permissions` on a lock holding backend 4.1.1 failed in
  kotlinc. The three SDKs now depend on the backend for Android, and a
  run-android test fails for any crate whose Kotlin names a runtime class
  without that dependency.

- **Server-only saves no longer wake the web dev loop** (`build-web`,
  `dev-overlay`, `dev-reload`). `idealyst dev` took the web watcher's
  crates from `cargo metadata`, which unifies features across every
  workspace member. When the server binary is a member, the server-only
  crates it pulls in were watched and treated as hot-patchable, although
  the wasm build never compiles them. A save there planned a hot patch of
  the crate and all its dependents (38 crates on CrewForge) or rebuilt a
  bundle that could not change. The web loop now watches and patches only
  the local crates its own build compiled (read from cargo's
  `compiler-artifact` messages; only crates compiled for wasm can be
  patched), drops files of other crates before deciding, and keeps that
  set in its resume record.

- **`back_enabled(false)` holds on a stack's root screen on Android**
  (`backend-android-mobile`). The stack presenter turned its Back callback
  off at the root, so Back finished the Activity: on a kiosk, the way out.
  A locked root now consumes Back, as the native navigator path already did.

- **SDKs reach the live Activity after it is re-created in the same
  process** (`backend-android-mobile`). The host published only the first
  Activity to `ndk_context`, so after Back finished it and the home app
  relaunched it, `permissions`, `device-admin` (`start_lock_task`), `camera`
  and every other SDK called into the destroyed one. Every attach now
  publishes the current Activity.

- **A re-created Activity keeps working when Android destroys the old one
  late** (`backend-android-mobile`, `build-android`, `run-android`). Android
  can create a new Activity before it destroys the old one (a finish
  followed at once by a start, or a HOME relaunch after a kiosk task ends).
  The old Activity's `onDestroy` then unmounted the new app. Its screen
  stayed drawn, or stayed blank if it had not been laid out yet, but no
  async result or tap took effect until the process died. `detach` now
  receives the destroyed Activity and unmounts only the app mounted in it.
  Both cases are logged (`attach: a new Activity replaces …`,
  `detach: ignored a destroyed Activity …`). Rebuild with the new CLI: it
  regenerates both `NativeBridge.detach(Context)` and its JNI wrapper. A
  hand-written Activity must call `NativeBridge.detach(this)`.

- **Android apps are 16 KB page-aligned** (`build-android`). A device with
  16 KB memory pages ran every idealyst app in compatibility mode behind a
  warning dialog; Google Play requires the alignment for API 35+ targets.

- **`wss://` WebSockets connect on Android** (`net`). The Android arm had
  no TLS, so every `wss://` connect — `server::Socket`, `#[channel]` —
  failed with `InvalidUrl`. It now runs over the platform's `SSLSocket`:
  the system certificate store and the app's network security config, with
  the host name verified.

- **Android `permissions::request` resolves on the first ask**
  (`permissions`, `run-android`, `backend-android-mobile`). The generated
  `MainActivity` never forwarded `onRequestPermissionsResult`, so the first
  `Camera::open` / `Microphone::open` after a fresh install waited forever
  after the user tapped Allow. Needs the CLI, `backend-android-mobile` and
  `permissions` from this release together; a custom host Activity must
  forward to `io.idealyst.runtime.RustPermissionsResult.dispatch`.

- **A web `dom` screenshot shows open dialogs** (`backend-web`). Portals
  (dialogs, menus, popovers, toasts) mount on `<body>` beside `#app`, and
  the Robot's `dom` capture serialized `#app` alone, so every open dialog
  was missing from the picture. The capture now paints each open portal
  root over the page where it is on screen.

- **A picker's commit keeps a `spawn_then` alive** (`idea-ui`). `Select`,
  `Autocomplete`, `DatePicker`, `DateTimePicker`, `DateRangePicker`,
  `DateInput` and `DateTimeInput` fire `on_change` from inside their popup,
  and the pick closes it; a `spawn_then` from the handler anchored to that
  popup, so its callback was dropped and a `busy` flag stayed set. The
  commit now runs in the picker's own scope, as `Button`'s `on_click` does:
  it survives the popup closing and still dies with the picker.

- **An app-defined row tone paints frozen cells and keeps the hover**
  (`idea-ui`). `TableRestyle::row_tone(tone, resting, hovered)` styles a
  `TableTone::define` tone the way the built-in tones are styled. A plain
  `body_cell().arm(MY_TONE, …)` left a frozen cell on its opaque surface
  and beat the clickable-row hover; use `row_tone` instead.

- **A card field alone on its line takes the whole line** (`idea-ui`).
  `TableCards` laid every field out half-width, so a card's only field (or
  the last of an odd count) clipped its control or wrapped beside an empty
  half.

- **`TablePager` reads as a count when everything fits** (`idea-ui`). One
  page shows "6 projects" with no page numbers; an empty set shows "No
  projects", never "0 of 0"; the Rows picker shows only while a page size
  would change what is shown. `pager_count_text` / `rows_picker_matters`
  are the rules.

- **Wrapped table cell text has leading** (`idea-ui`). A cell's `text`
  states `line_height: 20` at 14px instead of `normal`; tables are a few
  pixels taller per row.

- **The dev overlay leaves an automated browser's corner clear**
  (`dev-http`). Under `navigator.webdriver` the badge, robot line, chips
  and collapsed glyph are not shown, so a Playwright click on app content
  in the bottom-right corner is no longer intercepted. A failed build's
  panel still opens.

- **A web app with no theme font renders in the platform UI font**
  (`idealyst-cli`). The generated `index.html` set no font, so text fell
  back to the browser's serif default on the web only.

- **`idealyst mcp` dev tooling stays within bounds** (`mcp-server`,
  `dev-events`, `idealyst-cli`). `read_build_metrics` answers under 24K
  (oldest records dropped first and counted), names each record's `kind`,
  and a query by session reads only that session's records. `dev_status`
  returns a per-target summary (`detail` for the raw snapshot). `stop_dev`
  stops a session left by an exited `idealyst mcp`. A second `idealyst dev`
  in a directory with a live session is refused, so two never share a
  target dir. A no-op rebuild keeps an uncompressed bundle's staged `pkg/`
  instead of re-copying it.

- **A save made while the first build ran is no longer lost**
  (`dev-reload`, `idealyst-cli`). The watches are registered after the
  first build, so such a save raised no event, and the workspace scan read
  its new bytes as the baseline: the page kept the old code and nothing
  said so. The web loop now rebuilds with every watched file modified
  since the build began, and a full-stack server's watcher rebuilds the
  server for them.

- **An Android scroll view's alignment arranges its content**
  (`backend-android-mobile`). The author's `align_items`,
  `justify_content`, `gap` and `flex_wrap` landed on the outer scroller,
  whose only child is the inner content node, so `align_items: center`
  centred the inner and it hugged its content: a `width: 100%` column
  collapsed to its narrowest word. They now arrange the children, as on
  web, and the inner always spans the scroller across its axis.

- **A registry-sourced app builds for Android locally** (`build-android`,
  `idealyst-cli`). The generated wrapper asked the registry for the drawer
  navigator, which is not published, and panicked before compiling. The
  runtime-server-only SDKs are now resolved only for a runtime-server
  build.

- **A column no longer keeps a text's min-content height** (`runtime-layout`).
  Taffy 0.7–0.11 cached a flex item's min-content layout under a key that
  ignored the available space, so the final layout reused it: a column
  took the height of its text measured at min-content width, while the
  text's own frame was right (a kiosk pin pad's scroll content measured
  5578 against 1192). `runtime-layout` now uses Taffy 0.15, whose cache key
  includes the available space.

- **Scroll content that fits fills its scroller** (`backend-android-mobile`).
  A vertical scroller's inner container was exactly its content's height,
  so a `flex_grow` child had nowhere to grow and `margin: auto` content sat
  at the top. The inner now floors at the viewport on each axis it
  scrolls, and still grows past it for content that scrolls.

- **Android min-content text measures at its widest word**
  (`backend-android-mobile`). A `MinContent` probe measured a multi-line
  `TextView` at width 0, which breaks inside words: one glyph per line and
  an enormous height. It now measures at the widest whitespace-separated
  run, as CSS min-content does. A single-line label keeps measuring to its
  ellipsis.

- **A screen-pinned Android app fills the screen**
  (`backend-android-mobile` 4.0.1). Pinning empties the status bar and
  the tablet taskbar but keeps reporting both insets, so the app sat
  between a blank top strip and a black 60dp slab. The app now hides the
  system bars while pinned and gets them back when unpinned, unless
  `set_fullscreen(true)` is on. Pick it up with
  `cargo update -p backend-android-mobile`.

- **Android `.safe_area(...)` no longer insets a second time**
  (`backend-android-mobile` 4.0.2). The host root already sits inside the
  system bars, but safe-area views padded by the bars again — a tablet's
  taskbar left a band its own height above it — and fell back to guessed
  24dp insets. A safe-area view now owes only the part of a display cutout
  the bars do not cover, which is zero while the bars are shown.

- **Android labels no longer render cut to their first word after the
  keyboard closes** (`backend-android-mobile` 4.0.2). Sizing a label
  measures it at a probe width; when the following layout left its frame
  unchanged, Android's measure cache skipped re-measuring and the label
  kept the probe's wrapped layout. The probe is now undone at the label's
  laid-out frame.

- **`codeblock::rust` tints raw and byte strings correctly** (`codeblock`).
  `r#"a"b"#` closed at its inner `"`, and the closing `"#` opened a string
  that tinted the rest of the file. Raw strings (any number of `#`), byte
  strings and byte chars are now lexed as literals. `Token` and `Palette`
  are `#[non_exhaustive]`: build a custom palette from `Palette::LIGHT` /
  `DARK` and set its fields.

- **`idealyst build --web` checks the wasm-bindgen CLI before compiling**
  (`build-web`). A hybrid build (the app links wasm-bindgen on wasm32 —
  wgpu, web-sys) needs the wasm-bindgen CLI at exactly the locked library's
  version, and an ordinary `cargo update` moves only the library; the
  mismatch used to surface after the whole compile ("rust Wasm file schema
  version: 0.2.129 / this binary schema version: 0.2.125"). The build now
  asks `cargo tree -p <app>` (per-package features, like the build) whether
  wasm-bindgen is in the wasm32 graph and, when the CLI differs or is
  missing, stops at once with the install command. Own-mode builds are
  unaffected.

- **Debug builds say when `spawn_then` / `after_ms_scoped` drop work**
  (`runtime-vocabulary`). A `spawn_then` whose scope ended before its task
  finished drops the result, and `after_ms_scoped` / `raf_loop_scoped`
  outside an effect, build or scoped timer (e.g. in a `spawn_then`
  callback) do nothing — both by design, both silent, both read as "the
  request succeeded but the handler never ran". A debug build now logs one
  warning per call site naming it and the alternative (`spawn_then_in`,
  `after_ms_detached`); `spawn_then_in` dying with the scope it names stays
  silent. Release builds are unchanged.

- **The Robot `screenshot` verb answers on Linux** (`runtime-shared`). GTK
  hands back a capture on a later main-loop turn, and the bridge verb read
  its result straight after calling the capture, so on GTK it always failed
  with "capture_screenshot did not complete synchronously" — no picture of a
  running Linux app for the MCP robot tools or `idealyst test --parity`. The
  bridge gains async verbs (`robot::bridge::register_async_command`, answered
  through a `CommandReply`); the TCP and relay transports hold the request
  open until the reply is sent, and `screenshot` is one.

- **Generated platform wrappers follow the app's framework for crates only
  they add** (`build-ios`, used by every `idealyst build` / `run` target).
  The wrapper pinned every framework crate the app's graph resolved, but a
  crate only the WRAPPER names — a host shell like `host-gtk` — kept the
  CLI's own requirement, so an app on runtime-core 2.x got `host-gtk =
  "3.0"`, a second `runtime-vocabulary` and 28 × E0277. Such a crate now
  takes the newest release whose framework dependencies accept the app's
  resolved versions (read from the registry index, only when the app's
  majors differ from the CLI's), and when none does the build says which
  release needs what. Note for apps that stay on runtime-core 2.x: that
  selects host-gtk 2.0 / backend-linux 2.0.x, which do not carry the
  `create_anchor` layout fix (backend-linux 3.0.1).

- **Linux: a long-lived async task no longer freezes the window**
  (`host-gtk`). host-gtk installed no async executor, so `spawn_async`
  fell back to blocking the GTK main thread until the future finished; a
  `use_socket` / `use_sse` receive loop never finishes, so the window
  stopped drawing for good the moment a live connection opened. host-gtk
  now installs a main-thread executor (from `install_scheduler`, like the
  Apple and Android hosts): futures run to their next `.await`, wakers from
  any thread re-poll on the main loop, and each poll flushes staged writes.

- **Linux: `on_key_down` on a `text_input` / `text_area` sees Enter**
  (`backend-linux` 3.0.2). The author's key controller ran in GTK's bubble
  phase, after the entry's inner `GtkText` had consumed Enter as its
  `activate` action (and after a text view had inserted the newline), so
  submit-on-Enter fields did nothing and `PreventDefault` could not stop a
  newline. The controller now runs in the capture phase.

- **Linux: a panel under an `if` / `for` lays out as on web, and native
  controls have a size** (`backend-linux` 3.0.1). Every reactive region's anchor
  was a plain flex box sized to its content, so inside a full-window
  `position: absolute; inset: 0` layer a `height: 100%` panel under
  `if open { … }` came out at content height and a `top: 0; bottom: 0`
  panel at 0. Anchors (and presence placeholders) are now `display:
  contents` — a `runtime_layout` contents node on a click-transparent
  view — as on iOS, macOS and Android. Separately, `button`, `slider`,
  `toggle` and `activity_indicator` had no intrinsic measure, so a button
  laid out 0×0 and sliders 0 tall; they now measure the native widget
  (activity indicator: 16 / 32 px, the macOS control sizes).

- **A `TableGroup` band's trailing action centres over the actions
  column** (`idea-ui`). The band's trailing box padded only its right side
  (8px), so a 24px + centred 20px from the table's edge while the rows' ⋯
  in `TableColumn::actions` centred at 26px. The box now takes the actions
  column's geometry: its width, its compact padding on both sides, its
  content centred, so one icon button of any size lines up with the
  column.

- **A table that only scrolls sideways shows no vertical scrollbar**
  (`table`, web). A split-head table's rows scroller was sized to its
  rows, and a classic horizontal scrollbar is drawn inside that height,
  so the bar covered the last rows and brought up a vertical scrollbar
  with nothing to scroll. The scroller's starting height now takes the
  bar too (its outer height past its client height, measured by a
  holder and a column probe); it still shrinks under a bounded table.
  Overlay scrollbars and native are unchanged.
- **A split-head table's header reaches over the vertical scrollbar**
  (`table`, web). A classic scrollbar narrows the body's viewport, and the
  head strip ended at the viewport, so the header's band and divider
  stopped short of the scrollbar, leaving the corner above it unpainted.
  The strip still ends at the viewport (so a right-frozen column pins at
  the body's x), and a new `TableProps::head_corner` style fills the rest
  of the head row beside it — idea-ui's `Table` passes its head cells'
  band and divider. The corner is a classic scrollbar's width, zero with
  an overlay one; no column moves. (6.0.1 instead widened the head's last
  column by the scrollbar's width, which misaligned a right-frozen
  column's header and dropped its divider at the far scroll end.)
- **iOS device builds of apps using `microphone` link** (`microphone`,
  `audio-engine`). cpal's CoreAudio host calls AudioToolbox
  (`AudioComponentInstanceNew`, `AudioUnitRender`, …), which `coreaudio-sys`
  links from its build script — a request the staticlib drops, and the iOS
  link only takes the frameworks SDKs declare. `microphone` declared only
  AVFoundation, so a device build failed with those symbols undefined;
  both cpal SDKs now declare AudioToolbox, and run-ios's declarations test
  checks SDKs that pull such a crate.
- **`Microphone::open` with a sample rate no longer deadlocks a real iPad,
  and delivers that rate on every native target** (`microphone`). The
  native backends passed a requested rate to cpal, which asked the device
  for it. On a 1st-gen iPad Pro a 16 kHz request deadlocked: the first
  RemoteIO buffer had an unexpected size, coreaudio-rs's input proc called
  `AudioUnitGetProperty` from the IO thread while `AudioUnitStart` held the
  unit's lock on the main thread, and the watchdog killed the app
  (`0x8BADF00D`). On macOS the same request retuned the input device's rate
  for every app. iOS, macOS, Windows and Linux now open the device at its
  own format and convert in the SDK — a channel remap and a windowed-sinc
  resample filtered at the lower Nyquist — so `with_sample_rate(16_000)`
  yields 16 kHz buffers everywhere, as the web and Android backends already
  did through their platforms' resamplers. `UnsupportedConfig` from a
  native `open` now means only a zero rate or channel count.
- **A failed first web build no longer ends `idealyst dev`** (`dev-reload`,
  `idealyst-cli`). `dev_reload::start_with` returned the first build's
  error, so a session launched on an app that did not compile exited —
  in a full-stack session stopping the server with it — and fixing the
  code meant starting `idealyst dev` again. The failure is now reported
  and the watcher starts anyway: the next save (under `--no-watch`, the
  next rebuild request) builds again until one succeeds, and that build
  becomes the session's first bundle. Under `--premint` the stylesheet
  link is served even when the failed build left no CSS yet.
- **The panel shows a `--no-watch` session's saves as queued, not as
  deciding** (`dev-tui` — `RunOptions::no_watch`, `State::Held` and
  `Model::no_watch` are new, a major for `dev-tui`, whose only consumer is
  the CLI). A queued save is reported as `change_detected`, which the panel
  took for a save in flight: its status read `change: … · deciding` until
  `r`, and every save opened another `…` row. It now reads
  `queued: <files> · r applies`, with one `queued` row that the rebuild
  request's decision turns into the save's result.
- **A save by rename no longer rebuilds the runtime-server sidecar**
  (`dev-server`). `sed -i` and editors' atomic writes put the new contents
  in a temp file and rename it over the original; the temp file's events
  can arrive as a batch of their own. The change loop showed that batch as
  an empty `changed:` and still handed it to the host, which rebuilt, and
  the real save then waited behind the rebuild. Scratch files are now
  dropped as each batch arrives, so the save is decided like any other —
  usually a hot patch — and `--no-watch` no longer queues them.
- **Wire-mode hot patches of a crate with a `#[component]` in it apply
  instead of respawning** (`build-runtime-server`). Every component's
  catalog entry declares an `inventory` constructor that reads its node
  with a load folded into the page offset, which the native static binder
  cannot redirect to the running binary, so it refused the patch and the
  sidecar respawned (a rebuild). The binary already ran that constructor
  and the patch never calls it, so references from inside it now stay on
  the patch's own copy; the same load in code that does run still refuses.
- **`idealyst mcp` exits when its client goes, and compiles the catalog once
  at start** (`mcp-server`). The catalog extractor ran in tokio's blocking
  pool, and a runtime's shutdown waits for blocking tasks, so after the
  client closed stdin the server stayed up — still compiling — until the
  extraction finished: minutes on a large workspace. Extractors are now
  child processes in their own process group, killed with everything they
  started when the client goes; the dev sessions `run_dev` started are
  stopped at the same point. A watched start also ran two extractions at
  once (the background preload and the watcher's own first reload); it
  runs one.
- **A hot patch of a crate many others depend on no longer falls back to a
  rebuild on macOS** (`build-web`). The patch link passed every object on
  wasm-ld's command line; an untrimmed patch of a crate ~30 others depend
  on is thousands of objects, past macOS's `ARG_MAX` (`Argument list too
  long`), so every patch of such a crate rebuilt instead. The objects now
  go in a response file.
- **Hot patches stay trimmed when a save races the background seeds**
  (`build-web`, `dev-reload`). A crate a patch only carries whose seed
  never delivered a baseline now gets one from the patch's own compile, so
  the patch redirects only what changed instead of every function
  (35,059 on a CrewForge library patch). A save no longer waits for the
  running seed of a crate it edited (it compiles sources that are gone;
  the wait cost up to 18 s). A rebuild pauses the seeds rather than racing
  them for the CPU and the rlibs it rewrites. A patch that still has to
  redirect everything names the crate that has no baseline.
- **New projects lock the runtime-server dev build's packages**
  (`idealyst-cli`). The `idealyst new` template's `dev-session` feature
  list named only the `--local` web features, so the default
  runtime-server `idealyst dev --web` re-resolved `idealyst/runtime-server`'s
  packages from the registry on every build and warned about it. Existing
  projects: add `"idealyst/runtime-server"` to `dev-session`.
- **A runtime-server app styles like `--local`: every style property
  crosses the wire** (`wire`, `dev-server`, `dev-client`). Under plain
  `idealyst dev` the recorder sent only part of `StyleRules`, so a
  button's `align_self: FlexStart` was ignored (it stretched full width),
  `text_transform: Uppercase` rendered as typed, grids collapsed to flex
  and nothing eased. `WireStyleRules` now carries every property —
  `caret_color`, `display` and the grid placement family, `flex_wrap`,
  `align_content`, `align_self`, `row_gap` / `column_gap`, `font_style`,
  `underline`, `strikethrough`, `text_transform`, `overscroll_behavior`,
  `scrollbar`, `transform_origin`, `user_select`, `pointer_events` and
  all 36 `*_transition`s. Two lossy values are exact now too: a pill
  radius (`Length::Full`) crosses as a pill rather than a 999px radius,
  and an `Easing::Ease` transition keeps the CSS `ease` curve rather than
  `ease-in-out`. Both conversions destructure `StyleRules` without `..`,
  so a property added later does not compile until the wire carries it.
  `PROTOCOL_VERSION` is 25: upgrade the `idealyst` CLI and the app's
  framework crates together.
- **Hover, press and focus styles and container queries work in a
  runtime-server browser session** (`wire`, `dev-server`, `dev-client`,
  `runtime-server-shell-native`, `backend-web`). The sidecar's recorder
  answered `handles_states_natively() == false` for every client, so the
  style engine applied each node's base rules and waited for state
  reports — which a browser never sends, because its CSS switches
  `:hover` / `:active` / `:focus-visible` itself. Container overlays
  resolved at width 0. A client now reports `native_style_states` in its
  `AppToDev::Hello`; for a browser the recorder answers `true` and ships
  every state, breakpoint and container overlay
  (`Command::ApplyStyledVariants`, `Command::MarkContainer`), so the page
  styles as it does under `--local`. Native clients keep the event-driven
  path. Same `PROTOCOL_VERSION` 25.
- **file-picker reads a picked file in Chrome on macOS** (`file-picker`).
  A web pick went through `showOpenFilePicker()`, and Chrome on macOS
  refused the chosen handle's `getFile()` with `NotAllowedError` (a fresh
  Desktop screenshot), so `pick()` failed with "could not read the picked
  file". A pick only reads, and `PickedFile` never exposes a handle, so the
  web picker now uses a hidden `<input type=file>` in every browser: no
  handle step that can fail after the dialog, one dialog per pick. The API
  is unchanged.
- **An adorned Field's text sits 2px from its adornment at every size**
  (`idea-ui`). The input inside the adorned shell took the `size` axis's
  horizontal padding (12px at `md`) over the shell's 2px inset, because
  `size` arms merge after `placement` arms. `(placement: shell, size)`
  compounds restate the inset for `sm`, `md` and `lg`; an app-defined
  `FieldSize` whose arm sets horizontal padding adds its own compound.
- **A plain table's pinned header is opaque** (`idea-ui`). In
  `Table(variant = Plain, scroll_y = true)` the header cells kept the
  plain variant's transparent fill, so header text overprinted whatever
  passed behind it; `TableStyles` now states `background: surface` for
  `(variant: plain, sticky_header: on)`.
- **A `scroll_y` table's scrollbar runs under its header** (`table`,
  `idea-ui`, `backend-ssr`). The header was a sticky row inside the rows'
  scroller, so the vertical scrollbar ran the table's full height beside
  it. The header rows now lay out in a strip above the rows' scroller:
  the strip keeps the body's column tracks (each grid leads with a
  zero-height sizer row; the head measures and follows the body's, and
  floors the body at its own first widths) and follows the body's
  horizontal scroll both ways, frozen columns frozen in both. On web the
  two `<table>`s sit in one `role="table"` frame, each
  `role="presentation"` with explicit row and cell roles. *Structure
  change:* a `scroll_y` table with a header is surface > frame > [head
  strip, rows' scroller]; code that walks the built tree (tests) reads
  the head cells from the strip. The `table` SDK gained `table_head` /
  `TableHeadPrim` (`<thead>`), `TableFramePrim`, `is_head`, and
  `TablePrim::framed`, `TableRowPrim::{presentational, roles}`,
  `TableCellPrim::roles`; `bind_row` / `bind_cell` binders now compose.
  The SSR backend serializes `aria-label` and `aria-hidden`.
- **A fill column in a `scroll_x` table takes the rest and truncates**
  (`table`). On web the scrolled `<table>` was `width: max-content`, and
  a `1fr` track's max-content contribution is its content, so one long
  name widened the table past its scroller and `truncate` never applied.
  A grid table with a `flex` column is now the scroller's width, floored
  at its min-content width — the fill column's `min_width` plus every
  other column — so it scrolls only once those no longer fit. The
  `TablePrim` payload gained `fills`.
- **A focused text input removed by navigation no longer aborts the app**
  (`runtime-vocabulary`). Its `on_focus` handler is scope-guarded like the
  input's other callbacks; the blur fired during teardown wrote a freed
  signal (`stale-signal-handle`). Field's focus ring was the common trigger.
- **The table pager's "Rows" picker no longer shows a stray `‹`**
  (`idea-ui`). The Select trigger's `min_width` beat the picker's box, so
  the trigger spilled under the page numbers; the pager now sets the
  trigger's floor through its slot override.

- **`idealyst dev --web` builds again outside the framework workspace**
  (`backend-web`). The runtime-server transport's command-name match had
  no arm for `wire::Command::MarkKeyboardAvoiding`, so `backend-web` 4.1.0
  failed to compile with its `runtime-server` feature — the one a plain
  (non-`--local`) web dev session turns on.
- **Tables render in a `--premint-only` bundle** (`table`, `idea-ui`,
  `runtime-shared`). A column width (fixed or following a resize), a
  frozen column's offset, a pixel `inset_x`, a `scroll_y` table's
  `max_height` and grid placement rode the override layer, and a
  grid-column table's node styled itself with a raw rules closure, so
  every sized, frozen or `fill`-column table panicked at mount without the
  runtime style engine. That geometry now rides the inline layer over
  preminted classes, and the grid node is a premintable sheet. New
  `StyleApplication::with_inline_merged` layers rules onto the inline
  layer instead of replacing it. The table's geometry wins over a cell
  `styles` slot override for the fields it sets.
- **A header row with reactive cell styles pins in a `scroll_y` table**
  (`table`, `idea-ui`). `table::cell_application` returned `None` for a
  cell styled with `StyleProp::SheetDynamic`, so idea-ui never counted
  the row as a header and it scrolled away with the body. It now
  evaluates a reactive sheet once, untracked, and reports the cell's
  current selection.
- **A plain `scroll_y` table scrolls its rows again** (`table`). A table
  that watches its scroll edges (idea-ui's plain variant with `scroll_x`,
  to draw frozen-column edges) wraps its scroller in a viewport-measuring
  view. That view was unstyled, so its automatic minimum size was its
  content: it grew to every row, the scroller inside had nothing to
  scroll, and the surface's bound cut the rows off. The view now passes
  the bound through (content-sized, shrinkable to 0), on web and native.

- **Linux virtualizer rows draw at their own slot** (`backend-linux`).
  Every row was framed at the list origin: the layout pass wrote a
  detached row root's Taffy frame at (0,0) as its `GtkFixed` transform,
  replacing the position the virtualizer gave it, so all rows overlapped
  the first. Rows now keep their slot through every layout pass.

- **A hot patch uses the running program's statics** (`build-runtime-server`,
  `build-web`, `backend-web`, `runtime-macros-parse`). A patch re-emits
  the edited crate, so it defined every `static` and `thread_local!` of
  that crate a second time: patched code wrote one copy while the code
  still running read the other — CrewForge's kiosk stored the report
  sign-in from a patched screen and its request headers, built by
  unpatched code, read "Not signed in". The patch's references to a
  writable static or thread-local the program already has now reach the
  program's storage (native: rewritten to GOT loads of the program's
  address and TLV descriptor; web: the definition becomes a `GOT.mem`
  import, and memory-relative addressing an `idealyst.static` import the
  page fills, import plan version 3). Only a static the program does not
  have gets storage of its own; an immutable static keeps a fresh copy,
  which `stylesheet!`'s cache key relies on. A static whose symbol name
  could match a different static of the program (a same-named sibling or
  an enclosing closure added ahead of it) refuses the patch, and editing,
  adding or removing a `static` or `thread_local!` inside a function body
  now rebuilds. A thread-local the patch only referenced also reads the
  program's slot instead of a fresh one, and a native patch no longer
  re-runs a constructor the program already ran (an `inventory` node
  pushed twice would make its list a cycle). The native tier also links again
  for a crate compiled in more than one codegen unit: the stub no longer
  redefines a function another unit of the patch defines (`duplicate
  symbol`). A page from before this change refuses a new patch and
  reloads. See
  [Statics are the running program's](docs/hot-reload.md#statics-are-the-running-programs).

- **AppShell's pinned sidebar no longer paints over the content**
  (`idea-ui-nav`). The panel is absolutely positioned at every width and
  was the last sibling, so with stacking left to tree order the pinned
  column covered the page: a page's shadow was cut off along the rail,
  and a page sliding back while the rail widened slid under it. The shell
  now stacks with `z_index`: pinned, the column sits under the content;
  as a drawer it sits over the scrim, over the content. The content
  always contains its subtree, so a sticky frozen table column inside the
  page no longer paints over the open drawer and its scrim. `pin_at =
  Breakpoint::Xs` (pinned at every width) now shows the panel and keeps
  the scrim inert; it used to offset the content for a column that stayed
  parked off-canvas.

- **Re-applying a gradient no longer crashes iOS** (`backend-ios-core`,
  `backend-apple-core`, `backend-macos`). Replacing a view's old
  `idealyst_gradient` sublayer removed it while walking the layer's live
  `sublayers` array, so the walk ran past the shrunk end and Core
  Animation aborted (`-[CALayerArray objectAtIndex:]`). A theme re-render
  that re-applied a gradient sheet hit it, and `idea-ui-docs` crashed at
  launch on iPad. Both Apple backends now share
  `backend_apple_core::sublayers::remove_named_sublayers`, which collects
  the matches before detaching them.
- **The selected Select row's label is readable on native** (`idea-ui`).
  The row set its solid-primary text color on the pressable, which only
  web's CSS cascade passes to the label; on iOS the label kept the plain
  text color, black on a black primary. Select, Autocomplete and the
  DatePicker footer rows now style their label text directly
  (`SelectOptionLabel`).
- **A Tooltip no longer moves its trigger** (`idea-ui`). The wrapper
  around the trigger hugged with `align_self: Center`, which overrides
  the parent's `align_items`: in a column the trigger was centred
  horizontally, and `Stack(align = StackAlign::Start)` could not pull it
  back. The wrapper now follows the parent's alignment, so the trigger
  sits exactly where it would without a Tooltip, and a hugging trigger
  (Button, Badge) still stays vertically centred in a stretched row.

- **iOS: screens in a navigator are laid out at their container's size**
  (`backend-ios-mobile`). A screen in a native view controller (stack
  pushes, tab and drawer screens, modals) was laid out at the window's
  height while UIKit held it at the controller's, so inside an app-level
  `safe_area` the bottom of every stack screen was clipped by the inset
  total. It is now laid out at the controller view's size and re-laid out
  when UIKit resizes that view (rotation, safe-area padding arriving after
  mount). Android already did this.

- **Hover and press styles, and `cursor`, work on Windows**
  (`backend-windows`, `host-win32`). `state hovered` / `state pressed`
  variants never lit on Windows (idea-ui buttons had no hover highlight or
  press feedback), and `cursor` was ignored. Hovered follows the same
  enter/leave rule as `on_hover`; a primary press marks every stateful node
  on the hit chain pressed until the release or a lost capture, as CSS
  `:active` does. The cursor comes from the nearest node on the hit chain
  that sets one; `Grab` / `Grabbing` fall back to the hand. `state focused`
  is still not driven on Windows.

- **A dev app the MCP can't see says why** (`robot-relay`, `mcp-server`,
  `idealyst-cli`). A relay that could not write its registration under
  `~/.idealyst/apps` (a root-owned `~/.idealyst`, say) discarded the error:
  the app served, `list_apps` never showed it, and `wait_for_app` ran its
  full timeout blaming the build. Failures are now kept as
  `RelayHandle::registration_errors()`, `idealyst dev` warns in the dev log
  naming the path, and the `wait_for_app` timeout tells "registered but never
  answered" from "nothing registered" — describing the apps directory as
  missing, uncreatable, unwritable or empty.

- **`idealyst run --macos` no longer requires a `bundle_id`** (`run-macos`).
  A dev run signs the `.app` whenever an Apple Development identity exists,
  and resolving the signature's bundle id demanded
  `[package.metadata.idealyst.app].bundle_id` — so an app without one failed
  outright on any Mac with a development certificate, though its Info.plist
  falls back to `com.example.<executable>`. Signing now resolves the id the
  same way, so the signature's `application-identifier` and the bundle's
  `CFBundleIdentifier` always agree.

- **Out-of-tree apps build for Windows and Linux against a local framework
  checkout** (`build-windows`, `build-linux`). Their wrappers never emitted
  the framework patch block the macOS / iOS wrappers do, so the app's own
  framework deps stayed on the registry while the wrapper used the checkout:
  two of every runtime crate ("expected `Element`, found `Element`").
- **A dev run no longer SIGKILLs an app whose SDK declares a restricted
  entitlement** (`run-macos`). Restricted `com.apple.developer.*` app
  entitlements are signed only with a provisioning profile
  (`IDEALYST_MACOS_PROVISIONING_PROFILE`), which is then embedded; without
  one they are left out with a warning.

- **A clip's audio reaches its `AudioStream` on macOS / iOS** (`video-decode`).
  `audio()` was always `None` on Apple targets: the `MTAudioProcessingTap`
  was switched off because creating it crashed (SIGBUS). The SDK packs its
  callback table to 4 bytes (`#pragma pack(4)`) and the Rust mirror did
  not, so MediaToolbox read a garbage `init` pointer. With the tap on, two
  more fixes make it match Windows and Linux: nothing is delivered while
  paused (AVPlayer keeps calling the tap with silence), and after a seek
  the old position's tail, the pre-roll silence and the crossfade chunk are
  dropped. `tests/clip_audio.rs` now runs on macOS too (on the main thread,
  pumping the run loop AVFoundation loads assets on).

- **`count_elements` ignored every criterion but `kind`** (`runtime-shared`,
  `runtime-vocabulary`). The Robot verb counted ALL elements when asked by
  `test_id`, `label` or `label_contains`, and an unknown `kind` counted
  everything too, while `idealyst mcp` advertised those criteria. It now
  uses the same criteria as `find_all_elements` (one of them, first
  present, in that order), and an unknown kind is an error.

- **Animations on Windows ran flat out and leaked memory** (`host-win32`).
  The scheduler ticked every `raf_loop` on every drain — and a tick
  schedules the reactive flush, a microtask whose wake is another drain —
  so any animation (a video, a camera preview, a spinner) ticked thousands
  of times a second, pinning a core; each of those microtasks also leaked
  the cancel handle `schedule_microtask` boxed and forgot. The SDK gallery
  grew to 10.8 GB in a few hours. Rafs now tick once per 16 ms frame
  pulse, and a microtask allocates no handle.

- **Overlays work on Windows** (`backend-windows`, `host-win32`).
  `create_portal` was a placeholder: an overlay, popover, menu or toast
  rendered inline where it was written and covered nothing. A portal is now
  a detached layout root laid out against the client area with the shared
  placement rules, painted over the page and hit-tested before it
  (wheel included); anchored portals sit next to their anchor through the
  shared placer (flip, align, clamp), placed on the turn after each layout
  or scroll and not painted until then; Escape calls the topmost
  overlay's `on_dismiss`; `release_portal` frees the subtree.

- **Android apps aborted once they had touched enough of the framework**
  (`runtime-tls` new; `runtime-world`, `runtime-shared`, `runtime-scene`,
  `runtime-vocabulary`, `backend-android-mobile`, `idea-theme`, `idea-ui`,
  `idealyst` and 18 client SDKs). Rust's Android target has no native
  thread-locals, so std gives every `thread_local!` static its own pthread
  key — `const`, destructor-free ones too — and bionic aborts the process
  past 128. The framework declares about 250; the robot-e2e demo aborted
  on its first real touch. Every framework thread-local is now declared
  with `runtime_tls::thread_local!`: std's off Android, and on Android a
  slot in one per-thread table (two keys in all). A test fails on a std
  `thread_local!` in any Android-linked crate. *Migration:* an SDK or app
  crate that declares its own thread-locals for Android should do the
  same (`runtime-tls = { … }`, `runtime_tls::thread_local! { … }`).

- **`idealyst test --web` could test code that was no longer the source**
  (`idealyst-cli`). The launched dev session resumed the last session's
  bundle and replayed its hot patches, and a patch only reaches code the
  page calls after it lands — the suite ran against an overlay the source
  had changed. The test session now sets `IDEALYST_DEV_NO_RESUME` and
  builds.

- **A Card sheet built from some variants no longer drops the built-ins**
  (`idea-ui`). `build_card_sheet(variants, tones)` registered only the
  variants passed, so an app that passed just its restyled `regular` lost
  `Flat` / `Outline` / `Elevated`, which then drew as the bare base style (a
  transparent box with a 1px border) with no warning. The four built-ins
  are always registered now; a passed variant with a built-in's key
  replaces that one. Debug builds warn once per key when a Card resolves a
  variant its sheet has no arm for.

- **`denoise` no longer forces the hybrid web build** (`denoise`, `random`).
  tract reaches getrandom 0.2, which has no default wasm backend; denoise
  enabled getrandom's `js` backend, which links wasm-bindgen, so every app
  using denoise built in hybrid mode. `random`'s new `getrandom-0-2` feature
  registers a getrandom 0.2 backend fed by web-glue entropy, and denoise
  uses it — its wasm32 graph now has no wasm-bindgen. Other SDKs whose
  dependencies need getrandom 0.2 on web enable the same feature (and name
  the crate: `use random as _;`).

- **The GPU backends kept a dropped shadow or gradient** (`render-wgpu`).
  A restyle that removed `shadow` or `background_gradient` kept painting
  the old one; both now clear.

- **`idealyst new --lib` scaffolds a library that builds on web**
  (`idealyst-cli`). The web leaf returned `web_sys::Node`, but
  `WebBackend`'s node is `web_glue::dom::Node`, so a fresh library failed
  to compile for wasm32 — and its `web-sys` dependency would have put every
  app using it into the hybrid (wasm-bindgen) build. It now builds on
  `web-glue`. A scaffold sourced from a framework path or git checkout also
  writes `.cargo/config.toml` with the `idealyst` registry, which the
  framework crates' own dependencies need — without it, a scaffold outside
  the framework tree failed with "registry index was not found".
- **Linux `video-decode` opens audio-only clips, and plays with no audio
  output.** The video appsink was always in the pipeline and waited forever
  for a first frame an audio-only clip never has; and on a box with no
  audio device (a container, CI) the `autoaudiosink` that couldn't open one
  stalled the clip, video included. The video chain is now built only for a
  clip with video, and the sound goes to a synced `fakesink` when no output
  opens.
- **`share` on Windows: a second share while the sheet is open says so**
  (`ShareError::Backend("a share sheet is already open")`) instead of
  Windows' "the share flow is not available"; the open sheet is untouched.
- **`media-writer` on Windows names a sharing violation** ("the output file
  is open in another program (a player?)") instead of the raw Windows text.
- **`screen-recorder` `ThisApp` on Windows records the app's window**, not
  a window the app owns above it (a private-layer popup, a tooltip).
- **A hot patch redirects only the functions that changed** (`build-web`,
  `dev-reload`). Every function of every re-emitted crate whose address the
  patch took got a jump-table entry — 32,195 for a one-line edit in a
  widely used CrewForge crate, ~1.6 s of a 3.6 s save in link, resolve,
  strip and the page's table install. Each patch's functions are now
  compared with the background seed's replay of the base sources (digests
  that replace every relocation by what it refers to), and only those that
  differ, or reach one by direct calls, are redirected; only the object
  files they need are linked. Any crate without a trusted baseline, or a
  result that cannot be verified, falls back to redirecting everything.
  Seeds also skip crates built only for the host. See `docs/hot-reload.md`.

- **Less fixed cost on every web rebuild** (`build-web`, `dev-reload`).
  The hot-patch base prep read cargo's whole module a second time and parsed
  its symbol tables serially; it now reads it once and pulls the tables on
  their own threads. Indexing the new base (~1 s on CrewForge) moved off the
  watch thread, so the next save no longer waits for it. Favicons are
  rendered into a cache that outlives the stage (the stage is cleared on
  every build, so icon-gen's cache never hit and every rebuild rasterized
  them again), and the cache file is no longer served from the bundle root.

- **A library crate's first hot patch no longer replays its dependents
  cold** (`build-web`, `build-runtime-server`, `dev-reload`). Only the app
  crate's replay cache was seeded after a base build, so the first patch
  of a widely used library replayed each of its dependents from cold
  (CrewForge: 30.5–35.0 s, then 3.6 s once warm). Every workspace crate is
  seeded now, in the background at the lowest CPU priority, a few at a
  time (`IDEALYST_HOTPATCH_SEED_JOBS`), and a patch carrying a seeded crate
  unchanged reuses its objects. A save comes first: seeds it needs are
  waited for, the rest are killed and resumed after it.

- **A hot patch rescans only the files a save moved** (`dev-overlay`,
  `dev-reload`). After each hot patch the dev loop rescanned every file of
  the crates the save edited, beside the compile (3.4 s for CrewForge's
  app crate). The scan now copies each file whose bytes match the
  session's previous scan of that crate, so the rescan after a rebuild
  gets the same saving.

- **A web rebuild no longer re-runs `cargo metadata` before the next save
  can start** (`dev-reload`). After every rebuild the watch thread
  re-resolved the watched package set, serially. It now does so only when
  a manifest moved — a watched package's `Cargo.toml`, or the workspace
  root's `Cargo.toml`, `Cargo.lock` or `.cargo/config.toml` (by
  modification time, since the root is not watched) — or the rebuild was
  forced.

- **`idealyst dev` says when Cargo.lock misses what its features pull in**
  (`dev-events`, `idealyst-cli`). The dev session's `--features
  idealyst/hot-reload,…,runtime-core/dev` are dependency features, which
  cargo never writes into the lock unless a feature of the app names them;
  every wasm build then re-resolved their packages from the registry
  (CrewForge: `Updating crates.io index` on every rebuild, ~1.7 s and a
  network round trip). The build's existing `cargo metadata` call now
  compares its resolve against the lock and warns once with the
  `[features] dev-session = […]` line that closes the gap, and `idealyst
  new` declares that feature. *Existing apps:* add the line the warning
  prints.

- **Cargo-config rustflags reach the web build, and
  `IDEALYST_WASM_RUSTFLAGS` sets flags for it alone** (`build-web`). The CLI
  hands cargo its flags as `CARGO_ENCODED_RUSTFLAGS`, which makes cargo
  ignore every other source, and it folded in only env `RUSTFLAGS`: a
  `[target.wasm32-unknown-unknown]` or `[build] rustflags` in
  `.cargo/config.toml` was silently dropped, and the only route was env
  `RUSTFLAGS`, which also lands on host builds (a cranelift flag for the
  server failed the wasm build). The base flags now follow cargo's own
  precedence, cfg tables included, and `IDEALYST_WASM_RUSTFLAGS` is appended
  to the web build only. See `docs/hot-reload.md`.

- **The full-stack server builds once per save** (`dev-reload`). Its
  watcher took the temp half of a temp-then-rename save (most editors,
  `sed -i`) as a change, started a full server cargo build with no saved
  path (`[server] changed:`), and built again when the real file arrived;
  a duplicate event built a third time. It now applies the bundle
  watcher's filters: scratch-only batches and repeated bytes are not saves.

- **The headless web client survives a stale profile lock, and says when
  it dies** (`idealyst-cli`). `idealyst dev`'s headless Chromium keeps its
  profile in the project; after the project volume moved to a new host,
  the profile's `SingletonLock` named the dead host, Chromium exited at
  once, and with its output sent to null the session never said why — hot
  patches built and were never applied. The CLI now clears the profile's
  `Singleton*` files before launching (it owns that per-port profile), keeps
  the browser's stderr in `.idealyst/headless-client-profile-<port>.log`,
  and logs the browser's last lines when it exits within 30 s of launch.

- **Editing a `#[server]` body no longer rebuilds the bundle in `idealyst
  dev`** (`runtime-macros-parse`, `dev-overlay`). The dev loop treated a
  `#[server]` fn as a body every dependent compiles (it is `async`), so
  each endpoint edit in a library crate rebuilt the wasm bundle and
  reloaded the page (about 14 s and the page state on CrewForge); in the
  app crate it built a hot patch. The client build compiles only the stub
  generated from the signature, so a save that moves only server code —
  a `#[server]`/`#[channel]`/`#[subscription]`/`#[sse]` body, or an item
  under `#[cfg(feature = "server")]` — now leaves the client alone, and
  only the server rebuilds and restarts. The macro is recognised when it
  is written `#[server::server]` or imported from the `server` crate.
  See `docs/hot-reload.md`.

- **`net` works on Linux and Windows apps** (`net`, `render-wgpu`). The
  desktop HTTP transport awaited async `reqwest` on the caller's executor,
  and reqwest's I/O needs a tokio reactor that no framework executor
  provides — every request from an app on the Linux or Windows backend
  (including `server` function calls) panicked with "there is no reactor
  running". Requests now run on one process-wide tokio runtime thread that
  `net` starts on first use, and any executor can await them; a cancel or a
  dropped request future aborts the exchange there and closes its
  connection. The wgpu renderer's private per-fetch tokio runtime for
  `http(s)://` images is gone. Pinned by `net/tests/foreign_executor.rs`
  on macOS, Linux and Windows.

- **Linux frees what a discarded subtree held** (`backend-linux`,
  `runtime-layout`). The GTK backend never implemented
  `Host::release_subtree`, and `release_portal` / virtualizer recycling
  only detached, so every swapped-out branch, removed row, popped screen,
  closed portal and scrolled-out list cell kept its widget, its Taffy
  node and its entries in every per-node table for the life of the app.
  One helper now clears all of them, and a released subtree is also
  taken out of its parent. `LayoutTree::live_node_count` is new (used by
  the regression test).
- **Linux: changing a list's data no longer panics** (`backend-linux`).
  The GTK virtualizer reloaded inside `virtualizer_data_changed`, which
  the framework calls with the backend borrowed; releasing a mounted row
  and realizing its replacement both re-borrow it, so the first data
  change on a `flat_list`/`virtualizer` with rows on screen panicked
  "already borrowed". The reload now runs from a high-priority idle, as
  web and iOS already defer theirs, before the next frame paints.
- **macOS: every bitmap `image()` aborted debug builds** (`backend-macos`).
  `CGImageForProposedRect:` was read back as an object pointer; objc2's
  debug message-type check aborted on the first PNG/JPEG. Now read as a
  `CGImageRef`.
- **`safe_area` padding follows the real insets on iOS**
  (`runtime-vocabulary`, `backend-ios-mobile`, `render-wgpu`). A
  container's safe-area padding was applied once, at mount, and iOS mounts
  from `viewDidLoad`, before the host view is in a window. A view outside a
  window reports zero insets, so `view(safe_area = …)` and
  `keyboard_avoiding_view(safe_area = …)` padded by nothing and an iPad
  header drew under the status bar. Every `safe_area` container (view,
  keyboard avoider, scroll view, `flat_list`) now re-applies whenever the
  insets change: the first real report, rotation, the status bar showing
  or hiding. `safe_area_insets()` is now a per-world signal that UIKit's
  `safeAreaInsetsDidChange` feeds, so author code reading it re-runs too.
  Before, it read a value from the old reactive core, which never
  re-fired in an app. It returns `ReadSignal<EdgeInsets>` (was the old
  core's `Signal`); `.get()` call sites are unchanged.
- **iOS: no abort from `contentSize` sent to a text field**
  (`backend-ios-mobile`). Releasing a `scroll_view` left its pointer in
  the set the post-layout `contentSize` sync walks. Once UIKit freed the
  scroll view, a new view allocated at the same address (an
  `IdealystTextField`) got `contentSize`, and the unrecognized selector
  aborted the app from inside `layoutSubviews`. Teardown now clears the
  pointer from every pointer-keyed table in one place, and the sync checks
  the class before it sends.
- **MCP `search_icons` accepts the family name for `set`** (`mcp-server`).
  `set = "lucide"` matched no pack (only `icons-lucide` did) and returned
  nothing. The crate name, title, import path or bare family now all
  match, an unknown pack is an error that lists the packs, and `qr-code`,
  `QR_CODE` and `qr code` all find `qr-code`.
- **MCP: a failed catalog rebuild reports the error, not the first
  warning** (`mcp-server`). The STALE reason dropped `warning:` lines
  but kept the rest of each warning block, which filled its four lines
  before the real error. Whole warning blocks (and ANSI colour) are now
  skipped, and a build that fails without printing an error (killed by a
  signal or the memory cap) reports its exit status.
- **`idealyst run ios --device` no longer launches the app under a
  debugger** (`run-ios`, `idealyst-cli`). The launch went through
  ios-deploy's `--justlaunch`, i.e. lldb; on an iPadOS 16.7.8 iPad the
  app died ~0.1 s after the run printed `installed + launched` (SIGTRAP in
  `lldb_image_notifier`, a breakpoint lldb left behind when it detached).
  ios-deploy now only installs. On iOS 17 and later the app is launched
  with `xcrun devicectl device process launch` (no debugger); below 17
  Apple's tools have no debugger-free launch, so the run prints
  `installed — open the app on the device` instead of claiming a launch.
  The target device, its iOS version and the launch plan are printed
  before the build, and with several devices connected the others are
  listed with the `--udid` flag that picks one. Offline (paired but
  unreachable) devices are no longer picked implicitly.
- **`idealyst run ios` / `idealyst dev --ios` say which simulator they
  will use before building** (`run-ios`, `idealyst-cli`). With an iPhone
  and an iPad both booted the run silently installed onto whichever
  `simctl` listed first. The chosen simulator (name, UDID, iOS version)
  is now printed up front, and when it was picked implicitly the other
  booted simulators are listed with `--simulator <NAME|UDID>`. `run ios
  --udid <UDID>` now picks a simulator too when `--device` is absent.
  A mistyped `--simulator` now fails before the build instead of after.
- **iOS no longer drops fast taps on a button that just appeared or is
  animating** (`backend-ios-mobile`, `backend-ios-core`). Two causes,
  both reproduced in the simulator with real HID taps on a pin-pad
  shaped screen (a backspace tapped 50–300 ms after the digit that
  enabled it never fired; it took 300–500 ms). (1) Every Pressable and
  Link refused taps for 0.35 s after its view was created — a guard
  against a mount-time "phantom" tap — so any button REBUILT by a press
  (a Button whose live `disabled`/`loading` flips) ignored the next tap.
  The guard now refuses only a touch that began before the control
  existed, which a person cannot do. (2) Stylesheet and presence
  transitions ran without `AllowUserInteraction`, so UIKit made a view
  untouchable for the length of its transition (Button's 200 ms opacity
  one included). Every UIView animation now shares one options mask
  (`backend_ios_core::uiview_animation`) that keeps views touchable, as
  CSS transitions and the existing transform transitions already did.
  After both, the same backspace registers 50 ms after the digit.

- **`Select` and `Autocomplete` follow options that change after mount**
  (`idea-ui`). `options` was read once when the component was built, so
  rows loaded later never appeared: an Autocomplete fed by a search kept
  its mount-time (often empty) menu, and a Select whose value's option
  loaded late never showed its label. `options` is now reactive. Pass a
  `Signal<Vec<SelectOption>>` (the signal itself, not `opts.get()`, which
  is read once like any prop) and new rows show in the trigger label, the
  Autocomplete input's label, and the menu, even while it is open.
  Autocomplete rows now identify their option by id, so a row kept across
  a list change commits its own option. `SelectOption` gains `PartialEq`
  so it can live in a signal. **Breaking for struct-literal callers:**
  `SelectProps::options` / `AutocompleteProps::options` are now
  `Reactive<Vec<SelectOption>>`; write `options: vec![…].into()`. `ui!`
  call sites are unchanged. (CrewForge report 2026-10-13. The report's
  remote-search asks — no client-side filter, an `on_query` hook,
  `loading`, free text — are features, not part of this fix.)
- **`camera`: `Front` / `Back` that can't be satisfied is `NoCamera` on
  web and desktop Linux too.** The contract on `CameraFacing` says so, and
  iOS/macOS/Android honoured it, but web sent `facingMode` as a
  preference (the browser fell back to whatever camera existed) and Linux
  ignored facing. On a one-camera laptop `open(back())` silently opened
  the webcam, so a front/back switch did nothing. A camera that reports
  no facing (a desktop webcam) now counts as user-facing everywhere:
  `Front` and `Default` open it, `Back` is `NoCamera`.

- **A `Table`'s bottom edge is no longer a double line** (`idea-ui`,
  `table`). Every cell drew a 1px row divider, the last row's included,
  and the table frame drew its own 1px border right under it, so the
  bottom read 2px against 1px everywhere else; a `TableFooter` totals row
  doubled the same way. The row that renders last (the footer's, when
  there is one, wherever it is written) now drops its divider, through
  a new `divider` axis on `TableHeadCell` / `TableBodyCell`, so the
  cells still premint. A table with a `footer_slot` keeps the divider,
  because there it separates the rows from the slot. New table SDK
  helper `visit_last_rendered_row`. Apps that zeroed the last row's
  `border_bottom_width` by hand to work around this can drop that code.

- **A component's props are documented from its own props struct, not
  a same-named one elsewhere** (`mcp-catalog`, `mcp-server`, docs-app).
  A param names its props struct by bare ident, and the catalog joined it
  to the first struct with that name in link order; CrewForge has 151
  components whose props struct shares its name with another (two
  `BlockerRowProps`), and those were documented with the other struct's
  fields. The join now takes the struct registered nearest the component
  (`mcp_catalog::nearest_schema`).
- **The dependency catalog includes SDKs reached through a target-gated
  dependency that applies to the host** (`idealyst-cli`: `catalog-json`,
  `--deps-only`, `idealyst mcp`). Every `[target.'cfg(…)'.dependencies]`
  edge was skipped as if it were for another target, so an SDK an app
  depends on under `cfg(not(target_os = "linux"))` was never force-linked
  on a Mac, and what it registers itself (the `permissions` SDK's recipe)
  was missing. The dependency walk now resolves for the host and follows
  the gated edges that apply there.

- **Every generated wrapper builds the app's own lock and stops piling
  up generations on disk** (`build-ios`, `build-android`, `build-macos`,
  `build-linux`, `build-windows`, `build-terminal`, `build-sim`, `build-ssr`;
  also `idealyst-cli`). The generated wrapper deleted its `Cargo.lock` on every run, so every
  `idealyst dev` / `build` / `run` re-resolved against the registry: the
  wrapper built the newest releases rather than what the app locked, and each
  framework release became a fresh generation of every crate above it, beside
  the old one, times two for `dev` on/off (CrewForge: 25 framework crates at
  two versions in one iOS wrapper target, 4.2 GB reclaimed by an outside GC).
  Now the wrapper's lock is seeded from the app's and re-seeded only when the
  app's lock content changes (or something else rewrote the wrapper's), so a
  run with nothing changed does no resolution at all; generated files are
  written only when their content changes (an identical rewrite of
  `src/lib.rs` re-archived the ~1 GB debug staticlib every run); and after each
  build the wrapper's private target dir is pruned to exactly the units the
  current dev and non-dev builds use. A wrapper requirement is never lowered
  below the CLI's own version within one major (the template calls API that
  exists only from there — e.g. `deliver_inbound_link`, backend-ios-mobile
  1.14), so an app lock behind the CLI gets that one crate bumped in the
  wrapper instead of a wrapper that fails to compile. Every wrapper now
  builds into its own `target/` (`<wrapper>/target`; SSR's premint posture
  in `<wrapper>/target-premint`) instead of the project's — the Android,
  macOS, terminal, sim and SSR wrappers used the project's shared target,
  Windows a `<target>/win32` bucket — so the first build of each after
  upgrading compiles from scratch once. The shared dir bought little: for
  `examples/inspector` on macOS, building the wrapper into a target the
  project's own `cargo build` had just filled reused 39 of 222 units (all
  third-party; path crates hash against their own workspace root, and the
  workspace's `[profile.dev]` does not apply inside the wrapper), 17.8 s
  against 32.4 s cold — once per graph change — while it ruled out both the
  seeded lock and the prune. A no-op rebuild takes 0.4 s and the target
  stays at 1.93 GB. `docs/registry.md` "Generated wrappers".

- **CLI-run builds prune exactly what they superseded** (`build-ios`
  `target_gc`, `build-web`, `dev-events`, `idealyst-cli`). Cargo never
  deletes a unit it stopped using, so every framework release, `cargo
  update` or feature change left the previous generation in the web build's
  `idealyst-web-<key>`, the dev server's `idealyst-dev-server` and the MCP
  catalog's `idealyst-mcp` (CrewForge: 12 and 19 dead incremental caches for
  one crate, ~10 GB per dir; 174 caches / 33 GB in one catalog sidecar).
  Every build the CLI runs now records the units it consists of, under the
  app's (or server's, or extractor's) own name, and prunes the dir to the
  union of the recorded builds — exact where "keep the newest N" deleted a
  sibling app's live units or kept superseded ones. A record not refreshed
  for 30 days stops counting in these shared dirs; an app whose web config
  moves off a dir another app still uses drops its record there. Only the
  hot-patch replay's `incremental-hotpatch/` (written outside cargo) is
  still trimmed by recency. `idealyst clean --stale` prunes recorded dirs —
  now including the wrappers' private targets — by their records, and falls
  back to keep-newest only for dirs a CLI from before the records built.
  `dev-events`' `CargoSummary` gains `unit_messages`. `--shared-target`
  server builds are never pruned. `docs/hot-reload.md` "Builds trim their
  own superseded output".

- **Registry projects pin each framework crate at its own version**
  (`build-ios`, `idealyst-cli`). A registry-sourced project's dependencies
  were written with ONE version for every framework crate: a fresh
  `idealyst new --lib` wrote `backend-web = "1.5"` (it is on 2.x), and the
  wrappers for an existing project copied runtime-core's `1.11` onto
  `runtime-world` (at 1.8) — neither resolves. `FrameworkSource::Registry`
  now carries a per-crate table: each crate the app's graph already resolved
  is pinned to that version, and everything else to its entry in the
  framework's `[workspace.dependencies]` as of the CLI's build. The
  `IDEALYST_REGISTRY_VERSION` override (one number for every crate) is gone.

- **`RustUnderlineSpan` is in the APK** (`run-android`). The backend's Kotlin
  runtime was a hand-kept `include_str!` list in `run-android`, and
  `RustUnderlineSpan.kt` (which `text`'s underline drawing loads with
  `find_class`) was never added to it. `run-android` now compiles the
  `runtime/kotlin` tree of the `backend-android-mobile` the app resolves, so
  every file is included and the Kotlin always matches the app's backend
  version rather than the commit the CLI was built from.

- **Linux `text_area` reports edits** (`backend-linux`). It connected
  nothing to its `GtkTextBuffer`: `on_change` never fired, so the app never
  saw typed text; a controlled `value` never reached the widget
  (`update_text_area_value` was the no-op default); `on_key_down` was
  dropped; `wrap` was ignored; and its `Ref<TextAreaHandle>` (and
  `autofocus`) did nothing. All are wired now, with the same echo guard
  the entry uses, so a programmatic write is not reported as an edit.
  Linux `toggle` / `slider` also follow their controlled `value` now (both
  `update_*_value` were missing), and a slider's keyboard step is the
  author's `step` (or 1% of the range) instead of a fixed `1.0`.

- **`image()` loads on Android** (`backend-android-mobile`, new
  `backend-image-source`). The Android image view ignored `src`: no
  `asset://`, `data:` URI or network load, no SVG, a 0×0 box when unsized,
  and `on_load` / `on_error` never fired. It now loads embedded assets,
  `data:` URIs and `http(s)://` URLs (fetched off the UI thread), decodes
  bitmaps with `BitmapFactory` and SVG with resvg (re-rasterized at the
  displayed size), measures at the natural size, and fires `on_load` /
  `on_error` like iOS and macOS. The `data:` URI + SVG decoding moved from
  `backend-apple-core::image_source` into the platform-neutral
  `backend-image-source` crate, shared by iOS, macOS and Android
  (`backend-apple-core::image_source` keeps only the CoreGraphics glue).
  Remote images on Android need the app's `android.permission.INTERNET`.
- **Android popovers and menus place like every other backend**
  (`backend-android-mobile`). An `anchored_overlay` was a `PopupWindow`
  placed once with an unmeasured (0×0) size: a menu opened near the bottom
  ran off the screen instead of flipping above its trigger, nothing was
  clamped to the screen edges, `Center`/`End` alignment was off, and it
  never moved when its content resized or its anchor scrolled. It is now
  the same in-window overlay modals use, placed through the shared
  `AnchoredPlacer` on every layout pass and every frame while open. A
  `Ref<ViewHandle>` / `Ref<PressableHandle>` can now anchor one on Android
  (their `rect()` was a zero rect), and `rect()` reports viewport dp like
  the other backends (it was screen pixels).

- **A fitted `virtual_grid` on macOS keeps its last row under legacy
  scrollers** (`backend-macos`, `runtime-layout`). A grid styled to fit its
  rows (`flex_grow: 0` + `flex_basis: auto`) was measured as if scrollers
  never take room. With "Show scroll bars: Always" (or a mouse attached
  under "Automatic") the horizontal scroller took 17pt from the clip view,
  so the 120pt of rows sat in a 103pt clip and the grid scrolled
  vertically: the web bug fixed for the browser, back on macOS. The grid
  now measures with the legacy scroller's width while its style is legacy
  and re-measures when the preference changes
  (`NSPreferredScrollerStyleDidChangeNotification`). New:
  `runtime_layout::grid_intrinsic_measure_live`, which reads the gutter on
  every measure.

- **A `signal_class` style keeps its sheet's breakpoint, container and
  state blocks on web** (`runtime-vocabulary`). Web's fast path for
  `signal_class` minted one class per value from the base and variants
  alone, so with `base { min_height: 44 }` and
  `breakpoint sm { min_height: 0 }` the element measured 44px at every
  width, whatever value the signal held, and its hover and press
  styling never applied. A sheet that declares any of those blocks now
  takes the per-node path, which emits each layer as its own rule. A
  sheet without them keeps the fast path. Reactive `stylesheet!`
  styles never went through `signal_class`. Their side of the CrewForge
  report (a chip losing its `sm` arm when hovered or pressed) was fixed
  by the layer-order change above, and a browser test now covers a
  variant flip too. See `docs/styling.md#layer-order`.
- **An icon no longer sits about 2px low in a plain view** (`css`,
  `backend-web`, `backend-ssr`, `backend-email`). The web `<svg>` was `display:
  inline-block; vertical-align: middle`, which only worked while every
  view was a flex box. Inside a view whose sheet names no flex property
  (a CSS block), the icon sat on a line box: the view grew to the
  inherited line-height and the glyph was pushed down inside it. The icon
  is now `display: block` (`css::ICON_STYLE`; `ICON_INLINE_STYLE` remains
  as a deprecated alias), a box the size of its glyph, as on the native
  backends. Icons in flex rows are unchanged, since flex already made
  them blocks. SSR and SSG pages emit the same style, and so does the
  email backend, whose views are always plain `<div>`s and which still
  emitted the old inline style.
- **A `Field`'s live `error` shows in the Danger tone** (`idea-ui`). With
  `error = rx!(err.get())` starting at `None`, the help line's tone was
  chosen once when the Field was built ("default", the muted help grey),
  so the first validation error appeared in grey while only the border
  turned red. The help line now follows the same live tone as the border
  when `tone` or `error` is live, both into and out of the error.
- **`Switch`, `Checkbox` and `Radio` keep their size in a squeezed row**
  (`idea-theme`, `idea-ui`). Beside long wrapping text in a narrow row
  (`Stack(axis = Row) { Switch(..) Typography(..) }` in a 260px pane) the
  browser shrank the Switch track to its padding plus thumb (22px instead
  of 38) while the thumb's slide stayed 16px, so the thumb came off the
  track. The Checkbox box and the Radio ring shrank the same way. The
  track, the thumb, the box and the ring now never shrink
  (`flex_shrink: 0`); the text wraps instead.
- **Canvas layer fixes** (`canvas-native`, `canvas-vello`). The CPU
  renderers honour `src_crop` (they drew the whole frame), and a fractional
  crop is no longer snapped to whole pixels on Android. On the GPU, the
  rounded-corner mask of a `Fit::Contain` layer follows the drawn,
  letterboxed rect rather than the whole layer rect. On Android a layer's
  border fades with its `opacity`, as on web and vello. On Apple a
  translucent texture is read as straight alpha, so it no longer draws
  too bright.
- **A web `graphics` canvas takes the size its style gives it** (`css`,
  `backend-web`). Its fill-the-parent default was an inline
  `width:100%;height:100%`, which beats any class rule, so a
  `.with_style` size was ignored (a `QrCode` drew full-width at 2:1). The
  default is now a zero-specificity sheet rule,
  `css::GRAPHICS_FILL_RESET`; an unstyled canvas still fills its parent.
- **The layout grows back after the soft keyboard closes on iOS**
  (`backend-ios-mobile`). When a flush removed the focused text input,
  UIKit posted the keyboard's closing frame while the backend was
  borrowed, and the event was dropped, so every later screen stayed
  short by the keyboard's height until restart. A keyboard frame is now
  kept until it can be applied: at once when the backend is free,
  otherwise on the next layout pass, which also applies any waiting
  frame before measuring the viewport.
- **A keyed `for` row whose key changes stays in its position**
  (`runtime-scene`). A list spliced into its parent remembered where it
  started at mount, so once an earlier sibling region (another keyed
  list, a branch) changed how many nodes it held, a row remounted under
  a new key landed one position too high or too low until a full
  rebuild. Each spliced region's start is now worked out from the live
  node counts before it, every time it splices.
- **A spliced keyed list releases the rows it removes**
  (`runtime-scene`). Removed rows were detached but never passed to
  `Host::release_subtree`, so on iOS each kept its `UIView` and layout
  node alive. The anchored keyed list and both `when` paths already
  released theirs.
- **Camera frames follow the screen's rotation on iOS and Android**
  (`camera`). iOS pinned the capture to portrait when the session
  opened, and Android rotated only by the sensor's mounting angle, so
  the preview and the RGBA frames from `MediaStream::latest` came out
  90° off in landscape (180° upside down on Android). Both now follow
  the interface/display rotation and re-apply on rotation. Frames stay
  unmirrored on both cameras, as on web.
- **iOS SDKs declare the frameworks they link** (`connectivity`,
  `biometrics`, `file-picker`, `location`, `media-stream`,
  `media-writer`, `permissions`, `video`, `run-ios`). Xcode drops a
  staticlib's `#[link(kind = "framework")]`, so `connectivity` failed to
  link on a device (`_nw_path_monitor_create` undefined) and seven other
  SDKs linked only by luck. Each now lists its frameworks under
  `[package.metadata.idealyst.ios]`, and the iOS base set gains CoreText
  and CoreFoundation, which the backend itself links. A test in
  `run-ios` scans every SDK and framework crate and fails on a link
  that nothing declares.
- **`idealyst run ios --device` fails when the launch fails**
  (`run-ios`, `idealyst-cli`). It reported "installed + launched" and
  exited 0 whenever the install succeeded, even when ios-deploy's lldb
  said the app could not launch. It now reads the launch result, exits
  non-zero, and for an untrusted developer profile says to trust it in
  Settings → General → VPN & Device Management.
- **The iOS simulator app runs full-size on iPad** (`run-ios`). The
  simulator Info.plist had no `UIDeviceFamily`, so an iPad simulator ran
  the app in iPhone compatibility mode. The simulator and device builds
  now take the device family (`[1, 2]`) from one constant. With no
  simulator booted, the CLI now boots an iPhone on the newest runtime
  rather than the oldest.
- **`backend-apple-core`'s frame-pacing trace no longer panics without
  AppKit**. It looked up `NSScreen` with `class!`, which panics when
  AppKit is not linked, as in `backend-ios-mobile`'s host test binary;
  it now skips the trace, and does nothing off the main thread, as its
  docs already said.

- **Racing publishes from one process lost a download** (`ota-publish`).
  The `aws` CLI's scratch files were named from the process id and the
  clock, and macOS's clock has microsecond resolution: two publishes got the
  same name and one deleted the other's file mid-read. Named with a counter
  now.

- **An unknown tone or variant in a host function's argument no longer stops
  the bundle** (`runtime-vocabulary`). A value crossing by key (`ToneRef`,
  `VariantRef`, …) that the app has no key for, passed to a `#[host_fn]` (as
  idea-ui's `push_standard_toast` takes a tone), failed to decode, which
  traps the call and stopped every remote component the bundle served. As
  plain data (a host function's argument, a signal's value, a callback's
  argument) it now becomes the type's default, with a warning naming the
  key. As an app component's prop it still fails in the remote component's
  place, naming the key.
- **Publishing with several people at once** (`ota-publish`): a publish
  gave up after 5 index conflicts; with several publishing together the last
  can lose more. It now retries up to 16 times with a jittered pause.
  Verified against MinIO: eight racing publishes all land (`tests/s3.rs`,
  `docs/ota.md` "Testing against S3").
- **Precomputed OTA answers recover after an older CLI writes the index**
  (`ota-publish`). `ota-publish` 0.1 rewrites `index.json` without its
  `generation`, so the next write counted up from 0 and every answer it
  made was refused as older than the stored one: apps of registered
  builds, which read their answer first, kept a stale one for good. A
  write that finds generation 0 now continues past the newest stored
  answer, and `idealyst ota resolve` does the same before rewriting.
  The older CLI still drops pins and kill switches and rewrites no answer,
  so `docs/ota.md` now says to upgrade every CLI that publishes to a
  location before registering builds there, and how to recover.
- **`ota-resolver` checks the manifest id before reading** (`ota-resolver`,
  `ota-index`). The id named a file (`manifests/<id>.json`) unchecked, so
  on a directory location an id with `../` read outside it. An id that
  isn't 64 lowercase hex characters (`ota_index::is_manifest_id`, the form
  `Provides::id()` gives) now gets `400` before anything is read. The
  resolver also caches only the manifests the location stores: every
  manifest posted was kept in memory for good, so a client posting many
  distinct ones grew it without bound. With reports off, or past
  `OTA_RESOLVE_MAX_REPORTED`, an app now sends its manifest again on its
  next check.
- **The OTA tests that need S3 or the demo's MinIO show as ignored**
  (`ota-publish`, `ota-demo`). They returned early and reported as passed
  when their environment wasn't set. They're `#[ignore]`d now, and run
  with `-- --ignored` (`docs/ota.md`, "Testing against S3").

- **The local timezone is right on every native backend**
  (`runtime-shared`, new `zone-offset` crate). `runtime_core::time::
  local_offset_minutes()` was `0` (UTC) on Android, Linux, Windows,
  terminal, CPU, Roku and the GPU hosts, so idea-ui's `CivilDate::today()`
  / `CivilDateTime::now()` — the calendar's "today", a date picker's
  `min = today` — gave the UTC date there. The default native wall clock
  (`SystemWallClockSource`, which every non-web backend installs at
  mount) now reads the OS zone database through `zone-offset` (libc
  `localtime_r` on unix, `SystemTimeToTzSpecificLocalTimeEx` on Windows),
  DST-correct per call. macOS and iOS drop their own `NSTimeZone` sources
  for the same shared one; web keeps its `js Date` source. The `datetime`
  SDK uses the same crate, so `datetime::local_offset()` and core agree.
  The GPU hosts' simulator status-bar clock also applies the offset now
  (it showed UTC on every platform).

- **A right-click menu no longer closes the instant it opens on web**
  (`backend-web`). Since `Dismiss` backdrops answer right-clicks (above),
  every menu opened from a secondary press dismissed itself: the press's
  `pointerdown` opened the menu, the browser hit-tested the same click's
  `contextmenu` onto the menu's new outside-click catcher, and that
  element — which had heard no `pointerdown` — synthesized a second
  Secondary `Began` for it (the path meant for browsers that withhold the
  `pointerdown`). Whether a press was already delivered is now tracked
  for the page rather than per element, so one press is one `Began`
  wherever its `contextmenu` lands. The same change stops a row's note
  from outliving its press and eating the row's next pointerdown-less
  Ctrl-click.

- **A release web build's memory no longer grows with the core count**
  (`wasm-split-cli`, `build-web`, `idealyst-cli`). wasm-split built every
  split module at once, one per core, and each one starts from a full
  parse of the module. On CrewForge (17 split points, an 80 MB module)
  that peaked at 12.3 GB on 14 cores, and the CLI's cap aborted the build
  after cargo had finished. The splitter now builds at most 4 at a time,
  and fewer when the cap is lower: 5.5 GB on the same module, and 3.5 GB
  with one worker. More than 4 workers was slower as well as larger.
  `Splitter::with_emit_workers` and `BuildOptions::memory_budget_mb` are
  new; `build_web::split_emit_workers` picks the count.

- **A release web build needs a third less memory and half the time**
  (`wasm-split-cli`, `build-web`). On CrewForge the peak went from
  5.0 GB to 3.7 GB, and a cold `idealyst build --web --release` from
  306 s to 197 s. The bundle is byte-identical. Three changes:
  - Each lazy module and the shared chunk is now built from a copy of
    the module that holds only its own function bodies, so it no longer
    parses the whole program. If a body it needed was left out, that
    module is rebuilt from the full parse and a `[wasm-split]` line says
    so. The rustc module the call graph is read from is parsed the same
    way, since only the relocations are needed from it. On CrewForge the
    split fell from 4.6 GB / 35 s to 3.5 GB / 10 s, and adding workers no
    longer adds a whole program each.
  - Release builds carry no DWARF (`debug = 0`; it was `"limited"`), and
    the split path no longer passes wasm-bindgen `--keep-debug`. The
    splitter never read DWARF, and the neutralize pass had been
    dropping it. It was 146 MB of CrewForge's 232 MB rustc module.
    Without it wasm-bindgen went from 2.5 GB / 7.4 s to 1.5 GB / 1.5 s,
    and cargo from 167 s to 85 s.
  - Split output is deterministic. A lazy module's data and table
    segments followed hash order, so two builds of the same input
    shipped different bytes and different content hashes.

- **The splitter is our own, and a release web build's tail is less than
  half** (`wasm-carve`, `build-web`, `idealyst-cli`, `dev-reload`). The
  post-link splitter is now `wasm-carve`, replacing Dioxus's walrus-based
  `wasm-split-cli` (removed, with `wasm-used`). It computes the same
  partition from the rustc module's relocations and the bindgened
  module's call operands, and builds every output by copying byte ranges
  instead of parsing the program into walrus IR once per output. The
  command-export neutralize pass is byte-level too, and leaves the file
  untouched on wasm-bindgen 0.2.128, which emits no such wrappers.
  wasm-opt and brotli now run on up to 6 files at once, largest first.
  On CrewForge (17 split points): the split 9.5 s / 3.1 GB → 1.5 s /
  0.34 GB, neutralize 1.3 s / 1.4 GB → 0.04 s, everything after cargo
  77.6 s → 35.6 s, and the whole build's peak 3.7 GB → 1.55 GB, which is
  now wasm-bindgen's own. The shipped bundle is within 0.01% of the old
  splitter's per file after wasm-opt. `--data-prune` behaves as before.
  `BuildOptions::memory_budget_mb` (and its `dev-reload` twin) and
  `build_web::split_emit_workers` are gone: they sized the old
  splitter's worker pool, and the new one's peak does not depend on it.

- **Lazy modules no longer ship a second copy of main's data**
  (`wasm-carve`). Every split module and the shared chunk re-wrote its
  own data symbols (strings, constants, tables) into memory on load —
  bytes main had already shipped and initialized. They now carry data
  only under `--data-prune`, the one case where main's copy was zeroed
  and has to be put back. On CrewForge the lazy side of the bundle went
  from 4.11 MB to 3.17 MB brotli'd (−23%; the whole bundle 6.05 MB →
  5.11 MB), the PDF area's module from 1.03 MB to 352 KB. Main is
  unchanged.

- **Drawing a chart no longer ships a font parser** (`canvas-core`,
  `canvas-native`). canvas-native's renderers outlined PDF glyph runs with
  skrifa inside the same function that draws every canvas op, so any app
  drawing a canvas — a chart — carried skrifa and read-fonts (~400 KB of
  wasm) in its main bundle. The outliner now lives in canvas-core
  (`canvas_core::expand_glyph_run`) and is linked through `FontResource`:
  creating one (`FontResource::new`, or deserializing a scene) installs it.
  An app that makes no font doesn't ship it; one whose glyph runs come from
  a lazy component (a PDF viewer) ships it in that component's module. On
  CrewForge the main bundle went from 1.25 MB to 1.14 MB brotli'd.
  `canvas-native` no longer depends on skrifa. A `FontResource` built with
  a struct literal (its fields are public) bypasses the install: its text
  doesn't draw on the CPU renderers, with a one-time warning.

- **Pruning never zeroes a live byte** (`wasm-carve`). Data symbols
  overlap — a constant nested inside a larger one — and pruning zeroed a
  dead symbol's whole range, live bytes inside it included: 317 KB of
  them on CrewForge, and on the website the `@font-face` URL table, so
  every custom font failed to load. Only bytes no live symbol covers are
  zeroed now, and a lazy module restores only those, never a live byte
  main may already have written. This affected every `--data-prune` build
  before this release.

- **Changing `--no-data-prune` or `--no-split` rebuilds the bundle**
  (`build-web`). With the app's wasm unchanged since the last build, the
  post-link passes were skipped and the previous bundle restaged, so
  toggling either flag silently did nothing. The skip now also requires
  the same pass options.

- **The memory cap fits the machine for web builds, and names the stage
  it stopped** (`idealyst-cli`). `build --web`, `run`, `docs` and `dev`
  with a web target raise the cap to half of the machine's memory,
  never below 4096 MB. "The machine's memory" is the cgroup limit when
  one is lower than physical RAM, as it usually is in a container. The
  hot-patch raise's fixed 8192 MB ceiling is gone. The abort message now
  says which stage was running (`memory cap exceeded during
  web/wasm-split: …`). `idealyst build --web` ends with each stage's
  peak RSS (`[build web] peak RSS by stage: wasm-split 5.1 GB · …`), and
  a child process's peak when that stage's subprocess set one.
  `IDEALYST_MEMORY_LIMIT_MB` still wins when set.

- **A freed effect never runs again in the same flush** (`runtime-world`).
  A structural driver freed during a flush — an `if` / `match` region
  re-keyed by a control inside it — let its subtree's already-queued
  effects run against freed signals and crash with
  `idealyst[stale-signal-handle]`. `free_effect` now drops the effect's
  body (and everything it captures) at free time instead of when the
  flush releases its queued reference; an effect that frees itself
  mid-run releases its body as soon as that run returns.
- **A second `install_tokens` no longer drops the first.** Pending
  installs before one flush merge by name (later value wins, first
  position kept), and the SSR and email backends now merge across
  flushes too, matching the web backend's `:root` `setProperty`.
- **`on_layout` writes commit on their own.** A signal set inside
  `ViewHandle::on_layout` waited for an unrelated event to flush it on
  web, macOS, iOS and Android; every backend now schedules the flush
  after delivering layout callbacks.
- **`idea-ui`: `Chip`'s documented `size` prop now sizes the pill**
  (Sm/Md/Lg; Md unchanged), and a lit chip's label carries its tone
  colour on native backends.
- **`stylesheet!` no longer warns that its `<ThemeType>` import is unused**
  when no block reads the theme binding.
- **Zero-argument `#[server]` functions accept `[]`** as well as `null`
  (single calls, batches, and stream open args). The Rust client still
  sends `null`, so mixed versions keep working.
- **Lint precision:** `prefer-ui-macro` no longer flags third-party
  builder constructors (`Pool::builder()`, `reqwest::Client::builder()`),
  and `prefer-keyed-list` no longer flags `Option::map(|x| ui!{…})` —
  only a `.map` over a visible iterator or a `.collect()`ed one.
- **Docs:** the `idiomatic-components` guide's test example ran against
  element types that no longer exist; it is rewritten and lives as a real
  test (`idea-ui/tests/guide_test_example.rs`). The reactivity guide said
  `on_cleanup` outside an effect is a no-op; it panics. The guides no
  longer teach `ui! { … }.into_element()`.

- **Completed prop values bring their `use`.** Accepting
  `typography_kind::Body` inserted the value and nothing else; the file
  stopped compiling — and with it the catalog build, which compiles that
  file. `ValueEntry::via` is now the `use` path call sites reach a value
  through (`"idea_ui::tone"`; brace form
  `"idea_ui::components::{card::variant}"` for a two-segment spelling),
  the catalog precomputes `spelled` + `import`, `list_values` returns
  both, and the extension adds the `use` via an additional edit when
  the file has no `use`/glob/`mod` that already brings the module in
  (`crate::…` inside the defining crate; enum variants import
  `module::Type`). idea-theme and idea-ui now declare `mcp-catalog`
  under their `catalog` feature so their published manifests carry the
  catalog version their annotations are written for, instead of
  reaching it through runtime-core's floors.

- **The extension warms every file on open, and a library crate is
  its own catalog.** A file in a library member used to route to the
  merged every-member catalog, which the extension refused to start on
  open (in the framework repo it would wrap 73 examples) — so nothing
  happened until a completion inside `ui!`. A framework-dependent
  library crate is now handed to `catalog-json` as itself (its wrapper
  links the library plus its own dependencies, the lightest catalog
  usable from inside it) and warms on open; a crate with no framework
  dependency, or a file outside any crate, never spawns the CLI.

- **The catalog wrapper's `Cargo.lock` follows the project's.** The
  wrapper is its own cargo package; a `cargo update` in the project
  never reached its lock, so the catalog silently linked whatever the
  wrapper first resolved (crewforge: mcp-catalog 1.5.8 while the
  workspace built 1.7.0 — no values, no snippets, no error). The nearest
  `Cargo.lock` above the anchor project is copied in whenever it is
  newer than the wrapper's.

- **`idealyst catalog-json` accepts a workspace root, and the VS Code
  extension resolves its catalog per file.** The command called the
  single-project wrapper generator directly, so pointed at a cargo
  workspace it failed to parse the root as a project — while the
  extension's own gate read only the workspace root's `Cargo.toml` and
  returned nothing, silently, in every monorepo (apps under `crates/`).
  Together that meant no tag/prop/token completion at all in real
  projects. `catalog-json` now expands a workspace root through the same
  `resolve_project_roots` as `idealyst mcp`; the extension walks up from
  the edited file to the nearest crate with `[package.metadata.idealyst]`
  (warmed on open), falling back to the merged workspace catalog for a
  shared-library member (built lazily, on a completion attempt). CLI
  output and load failures now go to an `Idealyst` output channel.

- **Catalog wrapper force-links a project's local path dependencies in
  git and registry mode.** `dep_line_for` returned `None` for any dep
  whose `source` wasn't the framework's, which also caught the project's
  own `path`/workspace crates — so a monorepo's shared component library
  was skipped (with a "foreign source" warning) whenever the app pinned
  the framework from the registry, and its components reached the
  catalog only if the linker happened to keep their `inventory` ctors.
  A local crate is now always re-declared by `path`, as workspace mode
  already did; a path is the package's one identity, so it can't fork
  the graph.

- **idea-ui `SubMenu`: the trigger row opens on press as well as
  hover.** The trigger was a hover-tracking view and nothing else, so on
  any touch surface the chevron row did nothing — no hover, no flyout,
  no way to reach what was behind it. The row is now a `pressable`
  inside the hover view: the view keeps the hover channel and the
  anchor, the pressable opens on press. A press only ever opens (on a
  pointer the row is already open when clicked, and macOS does not
  collapse a submenu for clicking its row); closing stays with
  hover-out, Escape, a pick, and the catcher.

- **idea-ui `Calendar`: the selected day's numeral inverts on native.**
  `CalendarDay` and `CalendarZoomCell` carried the numeral's `color` on
  the CELL and left the `text` child unstyled — CSS inheritance carried
  it on web and nothing did on UIKit, where a `UILabel` draws its own
  `textColor`, so the selected day's solid fill kept a dark numeral
  (measured on an iPhone 17 Pro Max simulator). The colour and size now
  live on the numeral's own sheets, `CalendarDayLabel` (`sel` / `muted`)
  and `CalendarZoomLabel` (`active`), the way `Button` splits its box
  from `ButtonLabel`; the cell sheets keep only the box. `muted` is
  declared ahead of `sel` on the label so a selected day of an adjacent
  month reads as selected rather than dimmed. A style bound to
  `CalendarDay`'s `color` from outside was reading a web-only fact and
  should bind the label sheet instead.

- **A reactive anchor is `display: contents` on every native backend.**
  `Host::create_anchor` — the node the scene swaps a hole's subtree
  under: a `when` branch whose body is another `when`/`for`, a keyed or
  virtualizer row rooted in one, a navigator screen or portal rooted in
  one — was a plain view on iOS, macOS and Android. The author never
  wrote it, but a plain view is a flex item, and a default flex item hugs
  a `flex_grow` child to nothing, stacks a row parent's children
  vertically and swallows its `gap`. The case that named it: a windowed
  list under a reactive anchor resolved to a 0pt viewport and rendered
  no rows, with no error and no empty state — it had every item and no
  height to window them against. Web never saw any of this because its
  anchor is `display: contents`.

  `runtime_layout::LayoutTree::new_contents_node` is the native
  equivalent taffy has none of: the node has a stable id but is never
  linked into the Taffy tree — its children link into the nearest real
  ancestor at the position it holds among its siblings, and its own
  frame is that ancestor's box at the origin, so the children's frames
  apply unchanged under the anchor's native view. iOS and macOS also
  make the anchor's view hit-transparent for itself (`hitTest:` tries
  the subviews, ignoring the anchor's own bounds, and never answers with
  the anchor — a full-size anchor above an earlier sibling used to take
  that sibling's clicks); Android needs nothing, a non-clickable
  `ViewGroup` falls through. `is_contents` and `logical_children_of`
  expose the two trees. Pinned by fourteen layout tests, three
  real-AppKit hit tests, and the iOS simulator smoke app's self-test,
  which reads live frames and hit-tests through the anchor.

- **`if sig.peek() > 3` inside `ui!` lowers to a static `if`.** The
  macro honoured `.get_untracked()` as the declared-intent snapshot
  escape but not `.peek()`, the spelling every current guide gives — so
  the condition became a reactive `when` that forced `'static` move
  captures and never fired. Both spellings now lower identically. The
  `prefer-ui` lint also catches a primitive constructor called directly
  (`runtime_core::view(…)`, `builders::…`, or a bare `view(…)` the file
  imports from the framework).

- **`AppShell` honours a reactive `width` after build.** The prop was
  typed `Reactive<f32>`, so a signal compiled — and was read once and
  baked into the preminted sheets, so a collapsible rail passing
  `rx!(if collapsed { 64 } else { 256 })` narrowed its contents while
  the panel kept its load-time width; a preference saved as collapsed
  left a 64px drawer around a full-width rail. The sheets stay keyed on
  the first value; a live width rides the inline layer, and because an
  inline rule beats the `@media` pin overlay the pinned-or-not read for
  panel width, slide and content offset moves into Rust — only when the
  width is actually a signal. A static width takes exactly the path it
  took before. Trade, documented on the module: a reactive-width
  shell's SSR first paint is laid out for the dump's viewport until
  hydration.

- **A grid cell whose content changed re-mounts.** `cell_key` is
  content-addressed so a pooled cell cannot outlive its data, and the
  engines ignored it: `mounted` was keyed by `(col, row)` and any
  filled slot was skipped, so a cell whose content changed kept its old
  view until it scrolled out of the window. CrewForge's schedule
  applied a shift, refetched, toasted, and still showed an em dash. A
  mounted cell now carries its key; the window diff leaves an unchanged
  cell alone and releases a changed one before mounting its
  replacement. iOS (verified on the simulator) and macOS (pinned by a
  host test against real AppKit views). Android has the same positional
  diff and could not be run from here; it is unchanged.

- **iOS: an absent background clears.** `apply_style_to_view` only
  ever wrote a background, so one could be set but never withdrawn — a
  deselected schedule cell kept its selection tint until recycled. It
  now resets to `clearColor`, deliberately not `nil`: several UIKit
  classes answer `nil` with the OS default, which put a black box
  behind every text node in dark mode. No host test is possible for a
  `msg_send` on a `UIView`; verified on the simulator.

- **A two-axis grid no longer aborts the app the moment it mounts.**
  `mount_cell` realizes a subtree and `release_cell` drops one; both
  re-enter the backend, and every path into a grid sync — the layout
  pass, `data_changed`, the scroll observer — already held the backend
  borrow. The first `virtual_grid` to mount on iOS died with `RefCell
  already borrowed`; macOS and Android carried the identical latent
  bug. Each engine's sync now does only the registry lookup under the
  borrow and queues the rest, drained at the seams where the borrow is
  provably gone. Queueing deliberately arms no layout pass: `sync_all`
  queues every grid on every pass, and a schedule there made each pass
  arm the next — 25,488 passes in 90 s. On macOS the whole path runs
  against real AppKit views in the host tests, which pin that a sync
  mounts nothing until the drain, a release drops no scope until the
  drain, and queueing arms no pass.

- **A grid cell lays out inside its cell, not inside the screen.** A
  mounted cell's root view has no Taffy parent — the engine places it
  in content space — so the pass computed it against the viewport and
  then wrote (0, 0, w, h) over the engine's frame: 40×44 cells came
  back 40×956, stacked in one column. The pass now computes a cell root
  against its own recorded box and leaves its frame to the engine; the
  children still get theirs, relative to the cell. iOS and Android;
  the decision is a host-tested policy fn on each.

- **`idealyst build` refreshes the wrapper's lockfile.** The generated
  wrapper is its own `[workspace]` and kept its own lock, so bumping a
  framework crate in the app rebuilt clean and changed nothing —
  `backend-ios-mobile` pinned at 1.8.5 while the app said 1.8.8. Every
  builder that writes a standalone wrapper now refreshes it.

- **`backend-roku` compiles again against `Length::Full`.** The same
  missed arm as `dev-server`, in `style::length`: the crate's other
  converter got the pill and this one did not, and 1.5.2 shipped unable
  to build. It reaches the wire as `FULL_RADIUS_FALLBACK_PX`, with a
  test that keeps the two converters agreeing.

- **`virtual_grid` works on iOS and Android.** Both mobile backends
  carried a complete two-axis grid engine behind an EMPTY `GridOps`
  impl — valid Rust, no warning — so every `virtual_grid` on a phone
  drew the "not supported" placeholder. The four methods now delegate to
  the engines with the same world-entered, flush-behind glue the
  virtualizer uses. `tests/grid_caps_wired.rs` reads the source: a
  backend that names `create_virtual_grid_impl` must override
  `create_virtual_grid`.

- **`dev-server` compiles again against `Length::Full`.** The pill
  radius reached every style-time backend but not the wire converter, so
  `idealyst dev` stopped building. It reaches the client as the same
  `FULL_RADIUS_FALLBACK_PX` sentinel the other backends use; an
  exhaustive match plus a test makes the NEXT variant fail in one place.

- **`IconButton` tints its own glyph, instead of assuming it inherits.**
  A vector `icon` and a text `glyph` now both carry the container's
  resolved `tone x variant` foreground on their OWN node. They used to
  carry nothing, on the stated assumption that the icon "inherits the
  button's tone text color" — which is a web-only truth. CSS `color`
  inherits into the glyph; native backends have no cascade at all, so an
  icon with no explicit color resolved a SYSTEM constant
  (`UIColor.labelColor` on iOS) bearing no relation to the disc its
  ancestor had painted. A `Filled` IconButton therefore drew a dark
  glyph on its own dark disc: measured on iOS 26.5, container
  `(24, 24, 27)` under a glyph of `(0, 0, 0)` — a control present,
  sized, pressable and invisible.

  One resolve of the container's `StyleApplication` covers every input,
  because the application already encodes all of them: the appearance
  arm, the `selected` accent overlay, and an author `color` override.
  Web preminting is unaffected and deliberately so — when the container
  attaches a preminted class its CSS carries the fill's `color` and the
  child still inherits `currentColor`, which additionally tracks
  `:hover` in a way a build-time snapshot cannot.

  `Button` has stamped its leading/trailing icons this way for exactly
  this reason, and every other icon-bearing component in `idea-ui`
  (`Select`, `Switch`, `Slider`, `Checkbox`, `Breadcrumbs`,
  `DatePicker`) sets an explicit color. `IconButton` was the last
  holdout. No app-side change is needed; a call site passing `color`
  keeps overriding as before.

- **`state` arms actually win the properties they state.** A state
  overlay reaches `StyleSheet::resolve` as a reserved `__state_*` axis
  — the event-driven backends fold the active bits into the variant set
  and resolve normally — and `resolve` merged every axis in one pass
  over a `BTreeMap`, i.e. in alphabetical axis-name order. `_` sorts
  before every lowercase letter, so a state arm merged FIRST and any
  ordinary axis touching the same property painted straight over it.

  A `state pressed { background }` on a sheet whose `variant` / `form` /
  `tone` axis also sets `background` was therefore dead on arrival. The
  recognizer fired, the bit flipped, the binding effect re-ran — and the
  merge threw the result away. The state arms that did work were the
  ones setting `opacity`, which no variant happened to touch; that is
  why this survived as long as it did, and why several sheets carry
  comments choosing opacity over a background "because states are
  appearance-blind".

  `resolve` now walks ordinary axes first and state axes second. The
  alphabetical rule between two ORDINARY axes is unchanged and still
  pinned by `axis_merge_precedence_is_alphabetical_not_declaration_order`;
  `__bp_*` / `__cq_*` are untouched, because breakpoint and container
  overlays already fold in after `resolve` returns on the native path.

  Found from a CrewForge list row whose press feedback never appeared on
  a phone: the row declared `state pressed { background: surface_alt }`
  next to a `form` axis that sets `background`, and resolved identically
  pressed and at rest. Fixing it also brought back the pressed wash on
  idea-ui's own icon buttons, which had the same hole under them.

- **A pan that moves its own view now tracks the finger.**
  `PanEvent`'s `delta` and `velocity` are measured in WINDOW space; they
  used to come from the view-local position, and the view-local origin
  travels with the view. A handler applying `delta` as a translate —
  which is what `pan`'s own SDK does, `x.set(base + delta.x)` — was
  therefore measuring each delta against a frame its previous write had
  just displaced.

  That is an oscillation, not a wobble: the offsets follow
  `t(n) = u(n) - t(n-1)` for a finger at `u(n)`, so a steady
  1px-per-event drag reports 9, 1, 10, 2, 11, 3 … — two interleaved
  series, the view driven to two different places on consecutive frames.
  Measured on iOS, where it read as a bottom sheet that "jumps back to
  the top before moving back down to my finger"; the unit test now
  reproduces those exact numbers.

  The macOS backend had already hit this from the other side and says so
  where it builds `window_position` ("a drag handler that moves its own
  view … would feed the moving frame back into the delta"), and both the
  tap handler and the dnd SDK were already using window space. `Pan` was
  the one recognizer left measuring in a frame it was moving.

  `PanEvent::position` is unchanged and stays view-local — it answers
  "where ON the view is the finger", which is what a grab offset needs.
  Use `delta` for movement. Existing handlers need no change; ones that
  were fighting this can drop their workarounds.

- **A sheet leaves by the edge it came from.** Its exit was a card's —
  a 32px nudge plus an opacity fade over 150ms — and a fade that short
  reads as a vanishing rather than a departure; the reported symptom was
  "it just disappears". A sheet now slides its full height cap back down
  over 240ms at full opacity (only the backdrop fades), and `presence`
  holds the portal mounted that long so the travel is not cut off
  halfway.

  The easing is `ease_out`, and `ease_in` was measured and is wrong
  here: slowed to 2s to watch, the sheet's top edge went 655 → 666 →
  684 → 709 → 745 → 793 — three quarters of the way through the
  animation it had covered an eighth of the distance. At the real 240ms
  that is a few pixels of creep and then an unmount with the sheet still
  on screen, which is the bug it was meant to fix.

- **iOS: scrolling a `flat_list` no longer leaks every row it passes.**
  Rows mount detached, so each row's layout node is its own Taffy root —
  and releasing a cell only did `removeFromSuperview()`, never dropping
  the `view_to_layout` registration that holds a strong reference. Every
  row ever scrolled past stayed alive, registered, and re-examined by
  every layout pass. Measured on a phone over a 50-row list: registered
  views 161 → 13,801 and Taffy roots 3 → 123, both monotonic, worst frame
  438ms. All three release paths (reuse, end-of-display, teardown) now
  unregister the row's subtree before detaching it: ~240 views, 6 roots,
  35ms worst frame across the same sweep.

- **iOS: a `flat_list` scrolled up and down no longer leaves blank
  rows.** UIKit delivers `didEndDisplayingCell:` for a cell it has
  ALREADY handed back out through `cellForItemAt` for the same index
  path — reproducibly, when a fast scroll reverses and the window refills
  from the other end. Releasing the mount there tore the freshly mounted
  child out of an on-screen cell, leaving a correctly-sized hole with no
  accessibility element in it, until the cell was recycled. The mount is
  now released only where the cell's contents are actually replaced: on
  reuse and at teardown. There is no usable in-callback test for "is this
  cell still live" — `indexPathForCell:` and `cellForItemAtIndexPath:`
  both answer the same in the healthy and the stale case, over 613
  callbacks — so the method is empty rather than guarded. The cost is
  promptness: a row keeps its scope until its cell is reused, bounded by
  the reuse pool. Ten down-and-up sweeps: 0 gaps.

- **`scroll_view(on_end_reached = …)` inside `ui!` now works.** The
  emitter lowered only `horizontal`; every other attribute — `on_scroll`,
  `on_end_reached`, `end_reached_threshold`, `bounces`, `safe_area` — was
  dropped in silence, no warning, no error, and the prop simply stayed
  `None`. `flat_list` dropped its three scroll props the same way. Both
  now lower every setter on their builder; the table they lower from is
  the one place to add a new one. The MCP catalog's `scroll_view` and
  `virtualizer` entries advertise these props for the first time (they
  listed only their content and the common fields), each says which
  backends answer `on_end_reached`, and `search` indexes primitive prop
  names and docs, so `search("on_end_reached")` — or `"infinite paging"`
  — surfaces both. The catalog-drift audit now checks props, not only
  entries.

- **A navigator inside a `#[component(lazy)]` body now resolves the URL
  relative to the screen it sits in.** A lazy boundary realizes its chunk
  from a callback, long after the screen build that contains it has
  returned — and with it the RAII guards `mount_screen` pushes for the
  duration of that build: the nav base a nested navigator reads, the
  query `screen_state()` decodes, the route name `current_screen_route()`
  / `use_focus()` report. A nested navigator therefore read an EMPTY
  base, believed it was the root, and matched the whole address bar
  against its own routes: CrewForge's Projects area at `/projects` opened
  its `/:id` detail screen with `id = "projects"` ("Project not found"),
  and every one of its 14 sidebar areas with a nested navigator failed
  the same way the moment the areas went lazy — 122 of 308 e2e specs.
  Only the areas without a navigator inside survived, which is what
  pointed at the base. Authors could not work around it: the guards are
  not on the author surface, and they would have to be held around the
  REALIZE, not the body build.

  The lazy handler now captures the ambient navigator context at mount —
  the lazy primitive is an ordinary item in the screen body, so it
  realizes synchronously inside `mount_screen` where all three values
  are present — and re-enters it around every deferred build + realize,
  the same shape as its robot-registry parent capture. `AmbientNavContext`
  (the capture reactive regions use for the same reason) grew the nav
  base. The author's body is built INSIDE the re-entered scope, not just
  mounted there, because `component_scope` runs the body eagerly and
  that body is where `screen_state()` / `current_screen_route()` read.
  No new API; `#[component(lazy)]` is unchanged. Regression trio in
  `runtime-vocabulary`'s `tests/lazy.rs::nav_scope` — a lazy body holding
  a stack with `""` and `/:id` routes, under a swap at `/section`, with a
  live URL of `/section`: index, not `/:id`; route name and query seen;
  a deep link below the section still reaches the detail.

- **A lazy boundary's container now fills its flex parent, and
  `#[component(lazy)]` gained a `style` prop for it.** The boundary
  mounts a wrapper view around whichever of loading / body / error is
  showing, and that wrapper is what the parent's flex chain sees. It
  received no style at all — `LazyPrim.style` was never set and the
  generated props offered no way to set it — so on web it was a plain
  `display: block; flex: 0 1 auto` box, and every `flex: 1 1 0;
  min-height: 0` route body inside collapsed to 0 px while its toolbar
  overflowed into an ancestor that intercepted every click. CrewForge
  (FRAMEWORK-NOTES #116): 69 of 308 specs, every one that clicks inside a
  lazily-loaded area; only a body with explicit pixel dimensions
  survived. The container now defaults to
  `runtime_shared::primitives::lazy::lazy_boundary_fill_rules()` — the
  outlet's bounded-fillable-column contract (`flex: 1 1 0; min-height:
  0; width: 100%`, explicit column), which degrades to content height in
  an unbounded parent, so widget-sized boundaries are not stretched.
  Same rules on every backend; no per-platform branch. `#[component(lazy)]`
  props gain `style` (`LazyBoundaryStyle`, accepting anything a
  builder's `.style(...)` does), which REPLACES the default; a component
  that declares its own `style` parameter keeps it for the body and the
  container stays on the default. `LazyBuilder::with_style` is
  unchanged in meaning. The stack navigator's flow-fill screen overlay
  also now reaches a lazy screen root: `fold_style_overrides` enumerates
  the payloads it can fold into and silently skipped `LazyPrim`.
  Regressions in `runtime-vocabulary`'s `tests/lazy.rs::container_sizing`
  (default fill applied at mount; author style replaces it; the stack
  overlay lands on a lazy root) and the macro's
  `lazy_author_style_param_suppresses_the_container_style_slot`.

- **`idealyst dev` no longer stages its bundle into `dist/web`.** The
  dev loop built and restaged its debug, dev-reload-wired bundle at
  `<project>/dist/web` on every save — the same directory
  `idealyst build --web --release` writes and a deploy script snapshots.
  A save landing in the minutes between the release build returning and
  the upload replaced the release bundle with the dev one, and nothing in
  a pipeline could tell: CrewForge shipped an 83 MB debug wasm whose
  `index.html` dialled `ws://127.0.0.1` (2026-09-10), and the same race
  overwrote its SSG output mid-deploy on 2026-08-19. The full-stack and
  SSR / static dev shapes now stage at
  `<project>/target/idealyst/dev/dist/web` — beside the static path's
  existing overlay scratch — and hand that dir to the server as
  `WEB_DIST` (the SSR binary as `--static-dir`). `dist/web` is written
  only by `build` and `run server`. Every in-tree full-stack server
  already resolved `WEB_DIST` before its baked fallback (pinned by
  `full_stack_example_servers_serve_where_the_cli_stages`), so no
  server changed; one that ignores the variable will 404 under dev,
  which is its bug. `idealyst build --web --out-dir <path>` remains
  available for pipelines that want the release bundle somewhere of
  their own.

- **The Android backend compiles for `aarch64-linux-android` again.**
  `Length::Full` was added without three matches in `imp/style.rs`
  learning about it — two resolving `width`/`height` to `LayoutParams`,
  one over `Transform::Translate*` — so the whole backend had been dark
  since 2026-08-28. `cargo test` could not see it: `imp/` is
  `target_os = "android"`, so a host build skips the file entirely.
  `Full` folds in with `Auto` at all three, which is what the
  framework's own shared mapping already does
  (`runtime_layout`: `FwLength::Auto | FwLength::Full => Dimension::Auto`)
  and what iOS and macOS already do for transforms. The `LayoutParams`
  arms moved into the un-gated `layout_policy` so they are one arm-set
  rather than two, and are covered from any host.

- **Every virtualizer and virtual grid is now seeded as a scroll
  viewport, on every native backend.** None called `set_overflow_scroll`,
  whose own docs make it mandatory for a viewport. The consequence
  depended on whether the node reported a content size: the iOS
  virtualizer does (a measure_fn returning the total item extent), so it
  took its content as its automatic minimum and grew to it — a 50-row
  list in a 725pt parent took a 2330pt frame, pushed the page past its
  scrollport, and windowed against a viewport the size of its own content,
  so virtualizing bought nothing. The iOS grid and the macOS and Android
  virtualizers and grids report none, so they went the other way: 0pt
  tall in a flex column, invisible unless the author sized them by hand.
  Same cause, opposite symptoms, which is why they went unrecognised as
  one bug. Seeded, both shapes converge on filling the parent — the iOS
  list now takes 694pt and scrolls itself at 57fps.

  The mechanism is pure Taffy and is pinned in `runtime-layout` for both
  shapes, the two-axis grids, and the override rule: an author pins a
  seeded viewport with `max_height`, or `flex_basis` + `flex_grow: 0`. A
  bare `height` is shadowed by the `flex_basis: 0` seed, as CSS specifies
  — `scroll_view` has always behaved this way, and the virtualizers now
  match. **On macOS and Android this is a behaviour change**: a list that
  was given `height: N` to work around the 0pt collapse will now fill its
  parent; use `max_height` to keep the bound. (`set_overflow_scroll`'s
  own comment used to claim a bare `height` overrode the seed. It does
  not, and never did.)

- **`observe_scroll_end` could empty a collection view.** It installed its
  own delegate unconditionally, and a `UICollectionView`'s delegate is
  also its DATA SOURCE, so the first caller to use it on a `flat_list`
  would have got a list with no cells and no diagnostic. It now dispatches
  on the delegate's class and leaves one it does not recognise alone.

- **`text_transform` renders on iOS** — `uppercase` / `lowercase` /
  `capitalize` now reach UILabel. UIKit has no text-transform property,
  so the transform is applied to the STRING, and the untransformed text
  is pinned as the label's `accessibilityLabel` — CSS treats
  `text-transform` as presentational and a screen reader should hear
  what the author wrote, not a shout. An explicit `a11y.label` still
  wins. `TextTransform::apply` is public on `runtime_shared` so any
  backend without a native property can share the semantics; it follows
  CSS `capitalize`, which upcases each word's first letter and leaves
  the rest alone ("iOS release" → "IOS Release", never "Ios Release").
  macOS and Android still ignore the property.

- **Dev web builds trim debug info and disable thin-local LTO** — a
  debug wasm no longer carries cargo's default `debug = 2`, which on wasm
  (no split-debuginfo, no sidecar) meant a *dev* bundle held more DWARF
  than a release one, and every post-cargo pass re-processed it. Dev now
  builds at `line-tables-only` with `lto = "off"`. Measured on
  `websites/website`: rustc's wasm 273.6 MB → 114.3 MB, and the whole
  post-cargo packaging pass (wasm-bindgen + wasm-split + fingerprint +
  stage) 14.9–18.4s → 7.4–7.9s. The *served* bundle is unchanged
  (6,675,436 B → 6,669,272 B) because wasm-split already stripped debug
  info from what ships, and panic messages still name their `file:line`
  at every level — those are `.rodata`, not debug info. `--debuginfo
  full` restores cargo's default for a session with a wasm-aware
  debugger; `--debuginfo none` drops line tables too. Release is
  untouched.

- **`idealyst dev` no longer splits; `--split` opts back in.** Lazy
  loading is a deploy-time optimization, and in dev the splitter was a
  fixed per-save cost that scaled with the whole module (~10 s on a
  217 MB dev wasm for a 410-byte chunk, on an app that declares no lazy
  boundaries). `idealyst build --web` still splits by default — a deploy
  bundle wants its chunks — and `--no-split` opts out there; on `dev` the
  flag is accepted, hidden, and now a no-op.

  A non-splitting build no longer merely skips the pass, it stops
  building *for* it: no `--emit-relocs` from rustc, and wasm-bindgen
  without `--keep-debug` / `--no-demangle`, so its debug strip runs and
  stack traces get demangled names. It does keep `--keep-lld-exports`:
  the inline lazy loader wakes each future through the main module's
  `__indirect_function_table`, which is an LLD export, and bindgen's gc
  drops every one it is not told to keep — without it every
  `#[component(lazy)]` in a dev session sat on its loading UI forever
  (CrewForge, the day its 14 sidebar areas went lazy). That inverts the old trade — skipping used to
  serve 113.7 MB against 68.7 MB split; it now serves 79.1 MB, with the
  post-cargo tail down from 21–42 s to 6–10 s (measured on a large app,
  interleaved UI-edit rebuilds on one loaded machine).

  Not splitting does **not** drop lazy boundaries: the build emits an
  inline `__wasm_split.js` whose loaders resolve on a microtask and whose
  bodies forward to the `_export_` twins already in the main module, so a
  `#[component(lazy)]` still mounts — its body just ships in the main
  bundle. The target dir is keyed on the flag, so the two postures never
  share a cache.

- **Web rebuilds skip the packaging passes when cargo left the wasm
  untouched.** Everything after `cargo` — wasm-bindgen, wasm-split,
  wasm-opt — is O(module size) and ran unconditionally, so a save to
  server-only code in the app crate triggered a bundle rebuild in which
  cargo did nothing and the passes still ran over the identical module:
  19–24 s per save (53 s under contention), on roughly half of one
  afternoon's 52 rebuilds. Now 0.56 s. The module's identity is its
  `(len, mtime)` taken around the cargo step; a stamp records that the
  passes last finished over that exact module with this tooling version,
  and is written only after every pass succeeds, so a build that died
  mid-bindgen is never mistaken for a finished one. The stamp carries the
  crate version, so a CLI upgrade never inherits an older bindgen's
  output, and any doubt runs the passes. The dev loop reads the flag: an
  unchanged module bumps no generation, so the browser is not asked to
  reload a bundle it already has — except in premint sessions, where
  `pkg/premint.css` is regenerated each rebuild and can move on its own.

- **`TouchPhase::Hovered`** — unpressed pointer motion (mouse/trackpad
  hover) now flows through `on_touch`: the web backend forwards
  unpressed mouse/pen `pointermove`s (with a throttled element-origin
  cache, so the drag hot path's no-layout-read rule still holds), and
  macOS opts touch-handler views into `NSTrackingMouseMoved` and
  forwards `mouseMoved:`. Touch devices never produce it. Recognizers
  (tap/pan/swipe/long-press/pinch/dnd) ignore it by construction — a
  hover can never advance or reset gesture state. Exists for
  presence-style consumers (e.g. broadcasting a live cursor while the
  user merely points at a canvas).

### Added

- **Wall clock (`runtime_core::time`)** — calendar-time counterpart to
  the monotonic `TimeSource`: `WallClockSource { epoch_millis,
  local_offset_minutes }`, installed per backend at mount. Native
  defaults to a UTC `SystemTime` source via the same
  `install_default_time_source` hook; the web backend installs a
  `js Date`-backed source during bootstrap (real local offset,
  DST-aware per call) and macOS an `NSTimeZone`-backed one. Exists so
  UI can know the user's civil date ("today" in a date picker) —
  something a monotonic delta can never provide.
- **idea-ui date components** — `Calendar` / `RangeCalendar` (inline
  month grids with month/year zoom navigation, min/max/per-day
  disabling), `DatePicker` / `DateTimePicker` / `DateRangePicker`
  (anchored popup pickers on a `Select`-shaped trigger), `DateInput` /
  `DateTimeInput` (typed `Field` entry with lenient token parsing,
  blur canonicalization, and a calendar-button popup), and `TimeInput`.
  Backed by a new chrono-free `idea_ui::date` module: `CivilDate` /
  `CivilTime` / `CivilDateTime` (Hinnant civil-day math), token
  formatting/parsing (`YYYY-MM-DD`, `h:mm A`, …), and overridable
  `DateLabels` for i18n.
- **`Field.on_focus_change`** — optional `Rc<dyn Fn(bool)>` observing
  the input's focus transitions (the Field already bridged `on_focus`
  internally for its focus ring; this forwards the same signal to the
  host). The typed date/time inputs use it to normalize on blur.
- **Smart typing in the typed date/time inputs** — `DateInput` /
  `DateTimeInput` / `TimeInput` now mask appended keystrokes against
  their token format (`idea_ui::date_mask`): delimiters insert
  themselves (`07031994` → `07/03/1994`), a digit no segment can
  extend jumps ahead on its own (month `2` → `02/`), Tab completes an
  ambiguous partial segment in place (month `1` + Tab → `01/`), and an
  uncommittable partial (a bare `0` month) swallows the Tab. Deletions,
  mid-string edits and pasted non-conforming text bypass the mask and
  fall back to the lenient parser.
- **`Field.on_key_down`** — optional `Rc<dyn Fn(&KeyEvent) ->
  KeyOutcome>` forwarded to the inner `text_input`, so composed inputs
  can intercept keys before the platform default (the smart-typing Tab
  handling rides this).
- **`clearable` on the typed date/time inputs** — `DateInput` /
  `DateTimeInput` gain a `clearable` prop (default `false`) rendering
  an ✕ button left of the calendar button that empties the field and
  commits `None` — the input-side sibling of the pickers' `Clear`
  footer action. Backed by a new `Adornment::Group` on `Field`:
  several adornments side by side in one leading/trailing slot, spaced
  by the shell row's existing size-derived gap.
- **`idealyst serve --precompressed`** — serves the `.br` sidecars a
  release `idealyst build --web` already stages (and `.gz` sidecars,
  if present) with `Content-Encoding` + `Vary: Accept-Encoding` when
  the browser accepts them, keeping the original file's Content-Type.
  Mirrors nginx `brotli_static` / Caddy `precompressed`, so release
  bundle transfer sizes and load times can be measured in a local
  browser. Files without a sidecar (and clients without the encoding)
  get the uncompressed bytes as before; the flag is off by default and
  other `serve_static` consumers (`idealyst dev`, `idealyst docs`) are
  unchanged.

- **Premint × SSR/SSG.** `--premint`/`--premint-only`/`--premint-report`
  now compose with `--ssg` and `--ssr` (the build previously refused the
  combination). The server binary compiles with the same
  `--cfg idealyst_premint*` posture as the wasm bundle, so the generic
  `Preminted` attach arm stamps the same deterministic `iy-*` classes
  server-side that the hydrating client stamps — and since the client's
  preminted re-stamp is `classList.add`, adoption meets them already
  present and no-ops. The generated SSR wrapper resolves the staged
  `premint.css` (`backend_ssr::resolve_premint_css`), links it from
  every rendered document BEFORE the inline engine CSS (cascade order:
  `ui-*` fall-through/override rules beat premint rules on source
  order), and arms the minted-class guard per render thread from the
  asset's scanned classes (`runtime_shared::scan_minted_classes`, the
  text twin of the web boot's JS stylesheet scan) — so server and
  client make identical premint-vs-fallback decisions. Premint server
  builds use an isolated `target-premint/` dir (the cfg RUSTFLAGS would
  invalidate the shared native cache). Works in `--ssg-static` (the
  link is the page's only CSS — required, not optional) and in
  `idealyst dev --ssr --premint*`.

### Changed

- **`idea_ui::Progress` grew a `mode` prop** (`Reactive<ProgressMode>`:
  `Value` default / `Indeterminate` / `Simulated`) and the
  `indeterminate: bool` prop is gone — migrate `indeterminate = true`
  to `mode = ProgressMode::Indeterminate`. The three modes: `Value`
  follows the `value` prop and now ANIMATES every change (a `width`
  transition on the fill sheet's `determinate` arm); `Indeterminate`
  replaced the opacity pulse with the standard left→right sweep — a
  constant-fraction segment (`PROGRESS_SWEEP_FRACTION`) translated
  across the clipped track, ranged by the uniform layout-measurement
  seam (`rect()` seed + `on_layout` re-measure), render-server
  keyframes on macOS (`transform.translation.x`, new keyPath mapping)
  with the per-frame animator as the uniform fallback; `Simulated`
  fakes a load — creeps from empty toward a ceiling it never crosses
  in irregular, geometrically-shrinking steps (deterministic jitter),
  for when nothing measurable is loading but a parked bar reads wrong.
  End caps are now SQUARE by default — the new `cap: ProgressCap` prop
  (`cap` variant axis on the track + fill sheets) restores the old
  pill look with `ProgressCap::Rounded`.
- **Old-arena `after_ms_scoped` / `raf_loop_scoped` are no longer
  public.** The pre-World scoped timer helpers (reachable as
  `runtime_core::scheduling::after_ms_scoped` via the module
  re-export) re-enter only the old reactive arena, never the World
  session, so a world-signal timer chain registered through them died
  silently — exactly how Progress's Simulated mode first shipped
  broken. They're `pub(crate)` in `runtime-shared` now (still used
  internally by `animation::binding`'s post-mount re-applies, which
  touch no signals); author code uses the World-anchored
  `runtime_core::after_ms_scoped` / `raf_loop_scoped`, which shadow
  them unchanged in name and shape — most call sites just drop the
  `scheduling::` path segment.

### Changed

- **The wasm global allocator is now selectable per app, and defaults to
  `dlmalloc` instead of a free list.** Web apps got `lol_alloc`'s
  `FreeListAllocator` unconditionally, on the reasoning that it cost "a
  few cycles per allocation in exchange for a few KB off the bundle".
  The second half was true and the first was not: a free list is a
  LINEAR SCAN, so its cost grows with fragmentation — precisely what a
  UI runtime produces as it mounts a subtree, tears it down, and mounts
  a differently-shaped one. Measured in a real app (a schedule grid
  re-slicing ~1400 cells per scroll step, debug wasm) it was **62% of a
  scroll frame**, and still 44% after two rounds of cutting the app's
  own hot path. `std`'s wasm32 default, `dlmalloc`, is size-binned and
  roughly O(1) for the common case, and is what an app now gets unless
  it asks otherwise:

  ```toml
  [package.metadata.idealyst.app]
  allocator = "small"      # "default" (dlmalloc) | "small" (free list)
  ```

  `entry!` reads the key and emits the matching `#[global_allocator]`
  into the app's `main.rs` (`cfg`'d to wasm32 — native shells use the
  system allocator and ignore it); `idealyst::alloc` holds the types for
  a hand-written `main`. Keeping the free list costs one line and buys
  ~8.7 KB of pre-`wasm-opt` wasm back, which is the right trade for a
  size-bound, mostly-static bundle and the wrong one for anything that
  allocates on a frame. **Not a cargo feature** on purpose: a
  `#[global_allocator]` is process-wide and features unify across a
  workspace, so a feature would let one crate silently pick the
  allocator for every app built alongside it — manifest metadata is read
  from the crate that owns `main`, which is the granularity the
  allocator actually has. Carrying `lol_alloc` unselected costs nothing
  (`examples/baseline` release wasm is byte-identical with the dep
  present-and-unused and with it deleted). See the `lazy-loading` guide.

- **Interactive repeat rows now use the one-FFI batched path.** A row
  carrying `on_touch` / `on_wheel` / `on_hover` / `on_file_drop` used to
  fail the batchable-shape check, and because the decision is
  all-or-nothing per expansion, a single handler pushed EVERY row onto
  the per-call path — so a clickable table or grid, the case that most
  needs bulk mounting, was structurally excluded from it. Handlers can't
  ride in the batch (a `BatchOp` stream is serializable; a handler is a
  Rust closure), so they are installed on the nodes
  `execute_batch_with_attach` hands back, the same way static styles
  already reach theirs. The per-row install is a cost the fallback pays
  too; batching still removes the per-row create/insert/style traffic
  around it. Safe with the `BatchOps` no-`on_node_unstyled` contract
  because every backend stores a handler on the node itself, so it dies
  with the node; the `ScopeAlive` guard is taken once for the expansion,
  which is also the right granularity for rows that live and die as a
  unit. Reactive/non-static-sheet styles still take the fallback — those
  DO need per-node teardown.

### Added

- **`code_editor(..).min_rows(n)`** — keep the editable area at least
  `n` lines tall. A `min_height` in author style cannot do this: it
  sizes the author's box, and CSS gives a plain block box no way to pass
  that height to a descendant, so the editable area stayed the text's
  height and the rest of the rectangle was inert — it looked like a text
  field and no click could focus it. `min_rows` raises the decorated
  layer's measurement instead, which is the one thing both layers are
  sized from, and rows are the unit that cannot drift out of step with
  `EditorMetrics::line_height`. The stack also grows into a
  flex-container author box (`flex_grow`), which covers the case CSS
  does propagate.

### Changed

- **`spawn_then`'s docs name the busy-control trap and its remedy.**
  Handler anchoring means a task dies if the handler's own first write
  destroys the node that mounted it — which is what a control reporting
  its own progress does (`busy.set(true)` then `spawn_then(io, done)`).
  The completion was dropped with no error anywhere: request sent, reply
  discarded, spinner forever. `idea-ui`'s `Button` has re-anchored its
  `on_click` to the component's scope since 1.5.2, so the busy button
  works there; a control built out of primitives has to do the same, and
  the module docs now spell out the two-line
  `ScopeAlive::current()` + `wrap0` remedy. Regression:
  `handler_spawn_reanchored_to_the_component_survives_its_own_rebuild`.

### Fixed

- **Published crates no longer under-declare their framework
  dependencies.** The release tool wrote internal requirements as a caret
  on `major.minor` and moved them only for a *major* bump. Neither holds
  here: a bump level is classified from the commit subject, so a `fix:`
  that adds a method ships as a patch — and skipping the rewrite means a
  crate packaged in that same release records a floor below the sibling
  it was compiled against. `gesture 1.5.3` shipped
  `runtime-shared = "1.5"` while calling `Recognizer::drive`, which
  landed in runtime-shared **1.7.1**; a consumer whose `Cargo.lock`
  already held 1.7.0 kept it, since the requirement was satisfied, and
  the build failed inside `gesture`. Floors now name the sibling's full
  version and follow every bump, in `[workspace.dependencies]` and in
  the literal `path = …` deps a few members spell directly — the latter
  had frozen `crates/idealyst` at `backend-web = "1.5"` against 1.6.1.
  New `--force <CRATE>` on `registry plan`/`build`/`publish` republishes
  a crate whose source is right and whose published manifest is not,
  which no source diff can ever trigger.

- **A right-click on a tappable element reaches the context menu behind
  it.** Every gesture recognizer consumes from `Began` — it has to, to be
  sure of hearing the motion it measures — and consuming is what commits
  the bubble decision for the whole interaction. So a secondary press
  landing on a recognizer was swallowed, found not to be the gesture, and
  dropped: nothing further out ever heard it. Anything that installed a
  recognizer therefore blocked its own context menu. A clickable table
  row (`TableRow(on_row_click = …)` puts a tap on every cell) could not
  open a menu over itself, while the header row beside it — no
  `on_row_click`, so no recognizer — could.

  The gate now lives on the trait, in the new `Recognizer::drive`: a
  `Began` from any button other than `PointerButton::Primary` is ignored
  rather than consumed, and `drive` is what the standalone `tap`/`pan`/…
  factories and the `gesture` arbiter call. Every recognizer gets it,
  including third-party ones — implementors still write only `update`.
  `Slider`, whose drag handler is hand-rolled rather than
  recognizer-backed, carries the same check.

  The same press also leaked state: a non-primary press is `Began`-only
  by contract (no `Ended` ever follows), so a recognizer that started
  tracking one sat in that state indefinitely, and a `GestureGroup`
  recorded a finger in `active_touches` that never lifted — the group
  then never reset, and every gesture after it was arbitrated against a
  phantom.

  Touch and pen contact always report `Primary`, so nothing on a
  touch-only backend changes.

- **Robot-on-web works for a full-stack project.** `idealyst dev --web
  --local` on a project declaring `server_bin` / `server_manifest` built
  its wasm bundle with NO cargo features and never advertised the relay,
  so `idealyst::boot::web`'s dial-out — gated behind `#[cfg(feature =
  "robot")]` — was not compiled in and had no URL to dial even if it had
  been. Every Robot tool answered `no app connected to the relay`, on
  every such project, since the full-stack dev path was added.

  The failure looked like the opposite of what it was: `run()` still
  started the relay and registered it in `~/.idealyst/apps/`, so
  `list_apps` reported a healthy app with a `bridge_addr` — registration
  proves a relay exists, not that a client is on the other end. The
  static path was unaffected throughout, which is what made the gap easy
  to miss.

  Both halves now match the static path: the bundle builds with
  `runtime-core/dev` + `robot` (`--no-robot` still opts out), and the
  relay URL is injected into the STAGED `index.html` — a full-stack
  project's own server hands that file out and never runs `dev-http`, so
  there is no serve-time injection to hook. The headless web client
  auto-launches here too, so a container / CI / SSH session with no
  display gets a live client instead of a relay nothing ever dials.

- **The MCP server no longer reports its Robot tools as disabled when
  they work.** The instructions string read `self.robot`, which holds
  only the pinned bridge of `--robot-port` and is `None` in the default
  discovery mode — where the tools are fully live, routing per call
  through `~/.idealyst/apps/`. Every discovery-mode session was told
  "Robot tools present but disabled". It now reports the actual
  `RobotMode`, and names `--no-robot` as the off switch it is.

- **Unmounting a live `use_socket` / `use_sse` no longer aborts the
  module.** Both hooks create their `incoming`/`status`/`sender` signals
  in the calling scope and drive the connection from a fully detached
  task (`driver::spawn_async`, which carries no liveness token) — and
  closing the connection is exactly what scope teardown does, so the
  ordinary unmount path woke that task into `status.set(…)` against
  slots the dropped `Owned` had already freed:
  `idealyst[stale-signal-handle]`, which on web aborts the wasm module.
  It fired on every page load of an app whose socket URL carries a
  credential read from storage (the key hydrates a microtask after
  mount, the `switch` keyed on it re-keys, the first branch's socket
  closes), and there was no app-side fix — the signals belong to a scope
  the author does not own. Both hooks now take a `ScopeAlive` at hook
  time and guard every write with it, so a post-teardown status report
  is a no-op instead of an abort; a live scope still sees every status
  change and message. Regression:
  `server/tests/hook_scope_teardown.rs`.

- **A failed WebSocket / EventSource connect no longer throws
  `closure invoked recursively or after being dropped` into the browser
  event loop.** Dropping a `wasm_bindgen::Closure` invalidates the JS
  shim that forwards into wasm but does not unregister it from the
  object it was assigned to, and both web arms dropped their event
  closures on the connect-failure path while the JS object was still
  live and still about to emit — `close` for the socket, an auto-retry
  `error` for the stream (an unclosed `EventSource` retries forever, so
  it threw once per retry). Nothing user-visible broke; it buried the
  console in exceptions on exactly the connections someone was
  debugging. The closures now live in a guard whose `Drop` clears the
  JS handler slots, so every path — the `?` early return, teardown, a
  panic between them — detaches on the way out. The web `WebSocket` also
  gained the close-on-drop its docs and the native arm always had.
  Regression: `net/tests/web_closure_lifetime.rs` (headless Chrome).

- **`code_editor`'s two layers no longer desync in an ordinary
  ancestor.** The primitive stretches an editing `text_area` over a
  decorated `<pre>` that measures the text, so neither layer is meant to
  scroll. But the web backend pinned `overflow: auto` INLINE on every
  no-wrap `text_area`, which outranks any class rule and put the
  property out of the style layer's reach entirely: where the ancestor
  refused to let the box take the content's width (a block or
  flex-column parent, including a plain vertical `scroll_view`), the
  `<textarea>` scrolled itself while the highlight underneath stayed
  put — two scrollbars, the highlight sliding off the glyphs, the caret
  walking away from the text. The inline pin is gone (the UA default is
  already `auto`, so nothing else changes) and both layers now declare
  `Overflow::Hidden`, clipping in lockstep. The module docs state the
  ancestor the contract needs (`scroll_view(horizontal = true)` → flex
  row) and, honestly, the one hole a clip cannot close: a platform text
  control still scrolls ITSELF to reveal its caret, and that offset is
  not mirrored onto the decorated layer. Regressions:
  `backend-web`'s `code_shape_textarea_overflow_is_styleable`
  (browser) and `codeblock`'s editor style tests.

- **A multi-line `code_editor` placeholder no longer clips.** The
  editing layer is sized by the decorated layer, which measured the
  (empty) buffer as one row — so a two-line placeholder was guaranteed
  to clip, 46px of box against 68px of content. While the buffer is
  empty the decorated layer now lays the placeholder out in transparent
  glyphs: it reserves the real width and height, and the visible
  placeholder is still the editing layer's own native one in the
  platform's placeholder color.

- **A text input inside a `Popover` or `Menu` can be focused and typed
  into.** The overlay family's fullscreen "click outside to close"
  catcher is an `overlay()` portal, and `overlay()` defaults its focus
  trap ON — a default that exists for `Modal`, whose card lives INSIDE
  the trapping portal. A catcher's portal is empty and is a SIBLING of
  the anchored surface, so the trap's document-level `focusin` bounce
  fired on every press inside the surface and pulled focus back to the
  catcher root: the input took the click and lost focus in the same
  frame, so it could never be typed into. All three catchers
  (`Popover`/`Menu`'s shared one, `Select`'s, `DatePicker`'s) now build
  with `trap_focus(false)`; a catcher is a tap target and must never own
  focus. `Modal` keeps its trap. idea-ui's `test_support` models
  `Portal::trap_focus` so each catcher pins the invariant in a test.

- **`spawn_then` from an effect RE-RUN no longer anchors to nothing.**
  The standard data-loading shape — an effect reads a reload counter and
  fetches — was guarded correctly on the effect's first run (a build has
  an ownership collector) and unguarded on every re-run: a re-run is not
  a build (`run_effect` pushes no collector) and, under a host-driven
  flush, no guarded callback is on the stack either, so
  `ScopeAlive::current()` fell through to a fresh `on_owned_drop` anchor
  — which with no ambient collector registers a WORLD-ROOT-owned
  keepalive, a token that never flips. Anything that disposed the
  component between the re-run and the response then let the callback run
  anyway, and its first `Signal::set` aborted the app with
  `idealyst[stale-signal-handle]`. On web the ordinary "create a record,
  then open its detail screen" flow supplies the disposal every time
  (`StackRetention` rebuilds covered screens there), which is why the
  same code never crashed on a device. `ScopeAlive::current` now has the
  rung it was missing: an effect body anchors to the running effect's own
  slot, which its owning `Owned` frees on teardown. Deliberately not
  `on_cleanup` (what the scoped timers use): that also fires before the
  effect's next re-run, and cancelling an in-flight fetch because its
  effect re-ran is a behaviour change, not a fix. New in `runtime-world`:
  `current_effect()` and `effect_depth()`.

- **Web: mounting `on_touch` elements dynamically no longer grows
  `window`'s listener list forever.** The web backend's release safety
  net — the `pointerup` / `pointercancel` pair on `window` that
  finishes a gesture whose release never reaches its element — was
  installed *per subscribed element*. An element's own listeners are
  collected with the element, but `window`'s are not, and nothing on
  the touch path removed them, so any app that mounts `on_touch`
  elements dynamically (virtualized list, table, grid re-slicing as it
  scrolls) added two permanent `window` listeners per cell per slice
  and dispatched every later `pointerup` anywhere on the page into all
  of them — monotonically slower the longer the user scrolled. There is
  now ONE shared pair for the page, dispatching through a registry
  keyed by live pointer id (bounded by fingers on the glass, not by
  elements ever mounted). Off-element release, capture-didn't-hold, and
  no-double-delivery behavior are unchanged and covered by tests.
- **Web: element listener closures are no longer pinned for the
  process lifetime.** Touch, hover, wheel, file-drop and image
  `load`/`error` closures were parked in a backend-owned `Vec`
  (`_touch_closures`) that was never cleared, which kept the JS
  function — and the Rust closure box behind it — alive long after the
  element was detached. `add_event_listener` already makes the element
  the keepalive, so the closures are now handed to it (`own_listener`)
  and become collectable with the element.
- **Typed inputs no longer sit taller than a plain `Field`.** The typed
  date/time inputs route a LIVE parse-error channel into `Field`, and
  the shared optional-text helper's dynamic arm always mounted the
  help-line text node — rendering `""` (a caption line box plus a slot
  in the group's gap) while there was no error, so every
  `DateInput`/`DateTimeInput`/`TimeInput` (and any Field/Textarea with
  a live `error`/`help` source) carried a permanent phantom help line.
  The dynamic arm is now a guarded hole mirroring the `Static(None)`
  no-node semantics: the styled text mounts only while the source is
  `Some`, collapsing to the layout-neutral empty branch otherwise.
  Behavior note: dynamic `label`/`body` sources on
  Switch/Checkbox/Radio/Alert now also collapse while `None` instead
  of holding an empty line — consistent with their static `None` form.
- **Scoped timers registered while a subtree is built inside a live
  effect now die with the subtree.** `after_ms_scoped` /
  `raf_loop_scoped` anchored ONLY to the running effect's re-run when
  `in_effect()` — but a navigator swap effect realizes screens whose
  lazy-loading fallbacks schedule timers, and the fallback subtree
  tears down (chunk landed) without the effect ever re-running, so a
  pending shot fired into the subtree's freed signals (kernel
  stale-signal-handle abort — reproducible on the docs' lazy route
  loader once it gained a Simulated Progress bar). The anchor now
  ALSO parks a kill-guard in the enclosing ownership collector (new
  `runtime_world::in_collector()` probe); whichever lifetime ends
  first wins. Regression:
  `regression_timer_in_subtree_built_inside_live_effect_dies_with_the_subtree`.
- **Hydration boots never armed the minted-class guard.**
  `hydrate_in_with` skipped the `install_minted_class_guard()` call
  `start_in_with` makes, so premint hydrated pages ran with the guard
  disarmed: a sheet whose class had no CSS in the shipped asset stamped
  it anyway (silently unstyled) instead of falling back to the engine
  with the once-per-class warning. Regression test:
  `regression_hydrate_boot_arms_minted_class_guard`.

- **Premint dump now executes `#[component(lazy)]` bodies.** The
  build-time CSS dump crawled every literal route but stopped at each
  lazy boundary's loading placeholder: its generated wrapper never
  enabled `async-driver` (so `mount_lazy` compiled the placeholder-only
  SSR branch) and pumped no executor (and with the feature unified on by
  an app dep, `spawn_async`'s `pollster::block_on` fallback could hang
  the dump on a pending-forever mount-time future). Styles constructed
  inside lazy screen bodies never minted, and `--premint-only` panicked
  at the uncrawled-sheet diagnostic on first navigation — idea-ui-docs'
  per-page splits hit this on all 50 pages. The dump wrapper now
  enables `async-driver` (matching the shipped web wrapper's posture),
  installs host-mock's queue executor, and pumps+flushes each route to
  a fixed point, resolving lazy generations by nesting depth. Regression
  pair: `premint-dump::lazy_body_styles_mint_after_pump` (mechanism) +
  `build-web`'s `dump_wrapper_resolves_lazy_boundaries` (wiring).

- **wasm-split call-graph misclassification under duplicate mangled
  names.** LLVM under `opt-level=z` emits distinct functions sharing one
  mangled name (small alloc/core/hashbrown monomorphizations; the
  idea-ui-docs release module carried 42 such names, including
  `alloc::fmt::format`). `wasm-split-cli` correlated the
  relocation-bearing pre-bindgen module with the bindgened module via
  name-keyed maps, so same-named copies collided: call-graph edges landed
  on an arbitrary copy, the other was classified chunk-only and gutted
  from the main bundle even though main-resident fmt vtables (function
  pointers in data segments) still referenced its table slot. Release
  builds with enough `#[component(lazy)]` split points then trapped at
  boot with `RuntimeError: function signature mismatch` before the first
  chunk request. One or two split points (the existing fixtures) never
  triggered it; the idea-ui-docs site with a lazy chunk per page did,
  reliably. Relocation targets now resolve by function *index* from the
  linking section (exact), the old→new function mapping unions all
  same-named copies (over-approximating reachability — a duplicate stays
  in main if any copy is main-reachable), and the reparented
  recovered-children edges are actually merged into the call graph
  (previously dropped). `emit_main_module` now also carries a tripwire —
  it refuses to gut a function that a main-reachable data symbol still
  points at, so any future classification regression fails the build
  loudly instead of emitting corrupt output. New fixture:
  `tests/lazy-many-splits` — 30 `#[component(lazy)]` pages behind a
  static fn-pointer catalog, wired into the `prune-regression` browser
  suite.

### Fixed

- **A horizontal scroller no longer swallows the page's vertical wheel
  (web)** — `scroll_view(...).bounces(false)` wrote the
  `overscroll-behavior` shorthand, which sets BOTH axes, on a `<div>`
  that is still a scroll container on its cross axis
  (`overflow-y: hidden`). Every vertical wheel that started over a
  `Table(scroll_x = true)` was contained by the table's column scroller
  and the page behind it stopped moving. `apply_bounces` now writes the
  two longhands: the scroller's own axis carries the `bounces` verdict
  and the cross axis is always `auto`, so a gesture the pane cannot use
  chains to the page. The decision is a pure `overscroll_declarations`
  with host-side tests in `backend-web`.

## 1.0.1

### Added

- **`canvas_vello::register_from_chunk`** — registers the web canvas
  renderer from a lazily-loaded chunk, so the vello painter can stay out
  of the main bundle. Without it the canvas renderer is anchored at
  boot and the lazy split is not expressible.

### Fixed

- **`runtime_core::log_debug!` / `log_info!` / `log_warn!` / `log_error!`
  were unresolvable.** The macros live in `runtime-shared` and were not
  re-exported through the facade, so the spelling apps have used since
  0.5.x stopped resolving.
- **`MediaStream` had no `PartialEq`**, which the world kernel requires
  of any signal payload — so a camera or screen-share stream could not
  be held in state at all. Now compares by pointer identity
  (`Rc::ptr_eq`), the same shape used for other handle-like payloads.
- **`GlueTextArea` did not expose `wrap` / `code_mode`**, which the
  underlying builder supports.

## 1.0.0

**The rendering core was replaced.** The reactive arena, the render
walker, the `Element` enum and the 159-method `Backend` trait are gone,
succeeded by four crates: `runtime-world` (per-world signal arenas with
staged commits), `runtime-scene` (structural element model, `realize`,
`Host`, `Registry`), `runtime-vocabulary` (per-capability backend traits
and the builtin primitive handlers), and `runtime-shared` (the substrate
that outlived the walker — style engine, assets, animation, scheduling,
robot). `runtime-core` remains as the author-facing facade.

→ **[Upgrade guide: 0.5.x to 1.0](docs/migration-0.5-to-1.0.md)**

### Breaking

- **Writes stage until flush.** `set` no longer makes the value visible
  to the next `get()` in the same turn. Read-modify-write must go
  through `update`, whose closure now takes `&T` and returns the new
  value. This changes behaviour *without* a compile error — the upgrade
  guide's step 4 covers how to audit for it.
- **`T: PartialEq` bounds the whole signal handle**, not just the
  guarded `set` — creation and `get` included. Payloads without
  meaningful value equality need a pointer-identity impl.
- `Signal::new(v)` → the free `signal(v)`; `get_untracked()` → `peek()`;
  `batch(…)` and `update_if_changed(…)` removed.
- **`on_cleanup` in a component body now panics** — return the cleanup
  from an effect. Likewise creating signals/effects/memos, or calling
  free theme functions, inside an event handler: handlers run outside
  the world.
- **19 names removed from the `runtime_core` author surface** (of 396;
  the other 377 are unchanged). Full inventory in the upgrade guide —
  External-SDK authoring, custom-navigator authoring, `Owner` /
  detached-scope building, and three payload-serde functions that
  *moved* to `wire::payload_serde` rather than being removed.
- **`idealyst build --primitives=<list>` is a hard error**, and the
  `prim-*` cargo feature families are gone. Per-primitive registration
  in `handlers::register_builtins` replaces them.

### Added

- **Deferred handler registration** — `registry.defer::<P>()` at boot,
  `registry.register_deferred::<P, _>(handler)` from a lazily-loaded
  chunk, plus a `defer_registration` mailbox. Lets a heavy extension SDK
  stay out of the main bundle: measured 1278 KiB → 766 KiB on the
  in-tree fixture. Parking is opt-in per payload kind; an *undeclared*
  unknown payload still panics.
- `runtime_scene::realize_detached` for detached subtree construction.

### Fixed

- **The dev-server sidecar installed no monotonic clock**, so
  `now_micros()` read `0` and every tween resolved against t=0 —
  animations emitted a constant value forever while the wire flooded
  with updates. Affected `idealyst dev` in its default (runtime-server)
  mode only; `--local` was unaffected.
- Test files gated on a deleted cargo feature compiled to **zero tests**
  silently rather than erroring; the affected suites were restored.

### Unchanged

- **Wire protocol stays at `PROTOCOL_VERSION = 17`** — 742 declarations,
  byte-identical to 0.5.2. No dev/app lockstep upgrade needed.
- `ui!`, `jsx!`, `#[component]`, `stylesheet!`, the primitive set, and
  the `idea-ui` component library keep their spelling.

## 0.5.2 and earlier

See the version-pair guides in `docs/`:
[0.1 → 0.2](docs/migration-0.1-to-0.2.md) (navigation moved to the
outlet model) and [0.2 → 0.3](docs/migration-0.2-to-0.3.md) (reactive
surface unification).
