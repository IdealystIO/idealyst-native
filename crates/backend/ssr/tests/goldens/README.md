# Frozen old-core SSR output

The exact `html` and `head_css` the **old core** (`backend_ssr::render_path`,
walker + `Element` — now deleted) emitted for each corpus item in
[`../newcore_byte_identity.rs`](../newcore_byte_identity.rs). Each pair
(`<item>.html`, `<item>.head.css`) is the reference for a byte-identity
gate; the test compares this backend's
(`backend_ssr::newcore::render_path`) output against it byte-for-byte.

**Zero normalization**, on either the frozen or the actual side. This is
the hydration acceptance gate: the web backend's adopt-mode boot walks SSR
DOM cursor-style in creation order and adopted old-core output, so
byte-identical output adopts identically. Any divergence found here is a
hydration bug, not a formatting nit — do NOT normalize differences away.

## Why they exist

`newcore_byte_identity.rs` originally proved parity by rendering the same scene
on both cores *in one process* and comparing the results. That assertion
could not survive the deletion of `runtime-core`, so the old core's output
was frozen to disk while it still existed. **The old core is now gone**:
these files are the only surviving record of what it produced, and the
comparison against them is the whole gate.

## Corpus

| Stem | Item |
| --- | --- |
| `static_kitchen_sink` | static tree touching all 13 core primitives with static styles |
| `styled_sheet_tokens` | `stylesheet!`-shaped sheet: token-referencing base, a `size` variant axis with a defaulted arm, and a `state hovered` overlay (lowered to a `:hover` pseudo rule in `head_css`) |
| `dyn_branch_then` / `dyn_branch_else` | reactive branch, both committed initial states |
| `keyed_list` | keyed list |
| `styled_text_runs` | styled-text runs with token colours |
| `swap_navigator` / `swap_navigator__about` | swap navigator with author chrome, rendered at `/` and `/about` |
| `render_all` / `render_all__about` / `render_all__docs` | the SSG `render_all` crawl's pages (route discovery + parameterized-route skip are asserted separately, in-test) |
| `default_font_fill` | the walker's asymmetric default-text-font fill contract: STATIC applications fold the theme default into font-less rules, DYNAMIC (reactive) ones do not. The new core briefly folded on the dynamic path too, minting class hashes old-core SSR never mints and breaking website SSG byte-parity site-wide — this pair is the regression net for that whole class of drift. **Amended 2026-08-02** (the one deliberate re-baseline in this corpus): `default_font_fill.head.css` now carries `:root { --iy-default-font: …; font-family: var(--iy-default-font); }`. The old core's frozen output pinned a live-path bug — the document-level font publication was gated on premint use, so non-preminted builds published no document font and every reactively-styled node (plus `<body>` and plain containers) fell back to the browser serif. The `.html` half is byte-identical to the old core's — no minted class hash moved, which is the point: the fix supplies the font by document-root inheritance precisely so the dynamic path keeps not folding. Pinned by `regression_reactive_styled_node_inherits_theme_font` here and `regression_live_world_publishes_the_default_text_font` in runtime-vocabulary; the fold asymmetry itself is still asserted in-test (`folds == 2`), independent of the frozen bytes. |

**Amended 2026-08-11** (navigator-outlet hydration marker): the five
navigator pages (`swap_navigator`, `swap_navigator__about`,
`render_all`, `render_all__about`, `render_all__docs`) gained exactly
one attribute — ` data-iy-nav-outlet=""` on the outlet `<div>` (the
`ui-cq-container` node). The old core's frozen output pinned a
hydration bug: the navigator handlers realize the initial screen
BEFORE the layout builds the outlet, while the document nests the
screen INSIDE the outlet, so a hydrating client's creation-order
cursor consumed the outlet node and shifted the whole page one level —
the `[hydrate] SSR/client diverge` remount cascade on every navigator
app. The marker (`LifecycleOps::annotate_nav_outlet`, value = the
navigator's base path) is what lets the client steer its cursor into
the outlet for the screen build (`hydrate_nav_screen_begin`/`_end`).
No minted class hash moved; no other byte moved. Pinned by
`newcore_nav_outlet_marker.rs` here and
`regression_nav_screen_cursor_steering_adopts_out_of_order_build` in
backend-web's browser suite.

**Amended 2026-09-29** (default text color): every `*.head.css` gained
exactly one reset rule after `:where(img) { … }`:
`:where(html) { color: var(--color-text, #1a1a1f); }`
(`css::DEFAULT_TEXT_COLOR_RESET`). The old core published no document
text color, so on web an icon with no color (`fill`/`stroke:
currentColor`) and an unstyled text node inherited the browser's black.
In a dark theme that made them invisible, where the native backends use
the theme's `color-text`. No `.html` byte moved and no minted class hash
moved: the color reaches nodes by inheritance from `html`, at
specificity 0. Pinned by
`regression_unstyled_content_inherits_the_theme_text_color` in the `css`
crate.

Minted class hashes are content-derived and therefore process-stable, so
they are frozen as-is (verified: a freeze run followed by a plain run is
green).

`static_kitchen_sink` already reaches every `create_*` this backend
implements, so no extra breadth scene was added here. The rest of SSR's
default-resolved surface is imperative-handle and no-op plumbing with no
serialized output — see `docs/runtime-v2-deletion-baseline.md`.

## Regenerating

```bash
IDEALYST_FREEZE_GOLDENS=1 cargo test -p backend-ssr --test newcore_byte_identity
```

**This is no longer a regeneration — it is a RE-BASELINE.** `runtime-core`
is deleted, so the only thing this command can do is overwrite the corpus
with **the current renderer's output**, permanently discarding the old
core's testimony with no way to recover it. So:

- A failure here is a **new-core bug** (and specifically a hydration
  bug). Fix the code.
- Never re-baseline to make a red test green.
- If a re-baseline is genuinely intended, review the HTML/CSS diff as the
  substance of the change and say so in the commit message.

## Deliberate re-baselines

- **2026-10-05, icon `display:block`** — `static_kitchen_sink.html`: the
  icon's `<svg style>` changed from `display:inline-block;vertical-align:middle;`
  to `display:block;` (`css::ICON_STYLE`). An inline-block icon in a view
  with no flex property sat on a line box, low inside a view taller than
  the glyph (`backend-web`
  `regression_icon_in_non_flex_view_does_not_sit_on_a_line_box`). That
  attribute is the only byte that moved.
- **2026-10-08, disabled suppresses interaction states** —
  `styled_sheet_tokens.head.css`: the hover rule's selector changed from
  `.ui-47e76f6103ee4130:hover` to `.ui-47e76f6103ee4130:hover:not([disabled])`
  (`css::state_pseudo`). The browser keeps matching `:hover` on a
  `[disabled]` element, so a hovered disabled control painted its hover
  style on web/SSR (idea-ui `Select(disabled)` showed its hover border);
  the guard is the CSS form of `runtime_shared::StateBits::PRECEDENCE`'s
  "disabled suppresses hovered/pressed/focused" rule, which the native
  resolver applies to the state bits. No minted class hash moved (the
  class key uses `state_key_tag`, not the pseudo), no HTML byte moved, and
  that selector is the only byte that moved. Pinned by
  `regression_ssr_state_rules_follow_state_precedence` (backend-ssr) and
  `regression_disabled_state_overrides_hovered_in_css` (css).
- **2026-10-14, rejected image src** — `static_kitchen_sink.html`: the
  `<img>` changed from `<img src="logo.png" alt="Logo">` to
  `<img alt="Logo">`. The scene's `image().src("logo.png")` is a relative
  path, which the `image()` src contract (`docs/image-src.md`) rejects on
  every backend: native platforms have no page to resolve it against, so
  web no longer lets the browser try either. SSR emits no `src` for a
  rejected src; the hydrating client adopts the same `src`-less `<img>`,
  rejects the src the same way and fires `on_error`. The scene input is
  unchanged on purpose — it now pins the rejection. That attribute is the
  only byte that moved. Pinned by
  `regression_ssr_rejected_src_has_no_src_attribute`
  (`tests/image_src.rs`) and backend-web's
  `regression_relative_src_is_rejected_on_web_too`.
- **2026-10-14, views are flex columns** — every `*.html`: each `view`,
  `pressable`, `scroll_view` and `link` element gained ` data-iv=""`;
  every `*.head.css`: one reset rule after `:where(html) { … }`,
  `:where([data-iv]) { display: flex; flex-direction: column; }`
  (`css::VIEW_FLEX_RESET`). On native every node is a flex column; on web
  a container was a block box unless its own style set a flex-container
  property, so the same layout filled on native and collapsed on web
  (`flex-grow` / percentage heights inside a block parent). The marker
  is what the zero-specificity rule matches; the hydrating client creates
  the same attribute, and adoption matches on tag, so the cursor is
  unaffected. No minted class hash moved; stripping the attribute from
  the html and that one rule from the css gives the previous bytes
  exactly. Pinned by `regression_views_are_flex_columns_like_native`
  (backend-ssr) and backend-web's
  `regression_unstyled_view_is_a_flex_column_like_native`.

- **2026-12-22, inferred a11y roles** — `static_kitchen_sink.html`: the
  icon's `<svg>` gained ` role="img"`, the toggle's `<input>` gained
  ` role="switch"` and the activity indicator's `<div>` gained
  ` role="progressbar"`. The old core ignored the a11y bag on every
  primitive but the pressable, so the static HTML had none of the roles
  the web backend writes on the same elements (LumiTask #3852: SSG pages
  had no headings until hydration). Hydration adopts by tag, so the
  cursor is unaffected; those three attributes are the only bytes that
  moved and no minted class hash moved. Pinned by
  `regression_ssr_drops_a11y_attributes_on_text_and_views`
  (`tests/a11y_attributes.rs`).

**Amended 2026-10-23** (`<pre>` margin reset): every `.head.css` gained
exactly one rule, `:where(pre) { margin: 0; }`, appended to the base reset
(`css::PRE_MARGIN_RESET`, right after `VIEW_FLEX_RESET`). The UA stylesheet's
`1em` `<pre>` margin put every `code_block` a font-height lower on the web
than on native. No `.html` byte moved, so hydration adoption is untouched.
Pinned by `regression_base_reset_zeroes_the_pre_margin` in the `css` crate.

**Amended 2026-11-02** (horizontal scroll content width): every `.head.css`
gained exactly one rule, `css::HSCROLL_CONTENT_RESET`, appended right after
`PRE_MARGIN_RESET`: `width: max-content` on the children of a
`[data-ihx]` (X-scrolling) `scroll_view`, through up to two
`display: contents` anchors. Stretched to the viewport, a horizontal
scroller's content overflowed its own box, and on AppKit/UIKit the children
past the viewport could not be clicked; `runtime_layout` gives native the
same default. No corpus page has a horizontal scroller, so no `.html` byte
moved. Pinned by `regression_hscroll_row_is_as_wide_as_its_tabs_not_the_viewport`
(runtime-layout) and `regression_horizontal_scroll_view_marks_its_content_axis`
(backend-ssr).

**Amended 2026-12-09** (phone double-tap zoom): every `.head.css` gained
exactly one rule, `css::TOUCH_ACTION_RESET` (`:where(*) { touch-action:
manipulation; }`), appended right after `HSCROLL_CONTENT_RESET`. iOS Safari
zoomed the page on a quick double press of any pressable (LumiTask #1983);
zero specificity keeps a touch handler's inline `touch-action: none` in
charge. No `.html` byte moved, so hydration adoption is untouched.

**Amended 2026-12-10** (long words break inside their line): every
`.head.css` gained exactly one rule, `css::TEXT_WRAP_RESET` (`:where(html)
{ overflow-wrap: break-word; }`), appended right after
`TOUCH_ACTION_RESET`. A path or id wider than its column ran past it on the
web only, where native labels break it (LumiTask #2872). No `.html` byte
moved, so hydration adoption is untouched.
