# Frozen SSG corpus (the whole website)

The complete SSG output of the **old core** for
[`../../ssg_parity.rs`](../../ssg_parity.rs): every one of the website's
33 literal routes as `<stem>.html` + `<stem>.head.css`, plus
`served.doc.html` (the `/quickstart` document served over real HTTP
through the production per-request path), plus `MANIFEST.txt` (the file
set — written last so a partial capture can never be used as a
baseline).

Produced by `backend_ssr::render_all` / `backend_ssr::serve` with the old
render walker. ~1.7 MB across 67 files.

## Why it exists

`ssg_parity.rs` used to compare two ephemeral dumps — one per core —
under `target/…/website-ssg/{oldcore,newcore}/`, a gate that only bit
when both legs had run. The old-core leg died with wave 2c's deletion of
`runtime-core`, and the ephemeral dump went with it. This directory is
the same corpus made permanent, so the gate keeps biting afterwards.

This is the broadest SSR/hydration coverage in the tree — 33 pages of a
real application, not synthetic fixtures — and byte-identity against it
is the website's hydration acceptance proof (the web adopt-mode boot
walks SSR DOM in creation order, so byte-identical server output adopts
identically).

## The one tolerated divergence (unchanged, not widened)

The comparison runs through `assert_bytes`: **strict byte equality
first**, and only if the two sides become identical after collapsing
`<div style="display: contents">` reactive-anchor wrappers on BOTH sides
is the difference accepted.

That covers exactly one thing: the renderer expresses `presence` as a
standard Dyn hole, which on an anchored host nests under a
`display: contents` anchor its own hydration boot adopts; the old walker
managed the presence swap imperatively with no anchor. Each side's SSR
output matches its own client's adoption contract and `display: contents`
is layout-inert. In practice it fires on exactly one page
(`primitives.html`, the overlay/presence demos) and the test logs when it
does.

Nothing else is normalized. A style-resolution drift (this gate already
caught the default-text-font fold-in, which shifted minted class hashes
site-wide) fails loudly.

## Running the gate

```bash
cargo test -p website --features ssr --test ssg_parity
```

## This corpus cannot be regenerated

`runtime-core` is gone. The freeze half of `ssg_parity.rs` (which only
the old-core leg was ever allowed to run) went with it, and the only
thing a "regeneration" could do now is re-baseline the corpus against
the current renderer's output — permanently discarding the old walker's
testimony, with no way to recover it. So:

- A failure here is a **bug**, and specifically a hydration bug. Fix the
  code.
- Never re-baseline to make a red test green.
- Adding or removing a website route changes the file set and trips the
  manifest assertion. That IS a deliberate re-baseline — do it in the
  same change as the route, review which pages' bytes moved, and say so
  in the commit message.
- **Editing a page's own copy** is the other deliberate case: the source
  text changed, so the frozen bytes must follow. Same discipline —
  review the diff before re-baselining and confirm it is confined to the
  text you edited.

### How to tell a content change from a renderer regression

The corpus is minted class hashes plus text. A pure copy edit moves
**text only**: the `<stem>.head.css` files stay byte-identical and the
set of `ui-…` class names used by the page is unchanged. A renderer or
style-resolution drift does the opposite — it moves `head.css` and/or
mints new class hashes (the default-text-font fold-in shifted them
site-wide). Check both before you re-baseline; if `head.css` moved, it is
not a copy edit.

## Deliberate re-baselines

| When | Pages | Why |
| --- | --- | --- |
| runtime-v2 deletion close-out | `code-splitting`, `further-reading`, `concepts`, `backends`, `targets`, `features__cross-platform`, `features__extensibility`, `comparisons__flutter` | Prose corrected for the v2 deletion. These pages taught deleted API as if it were current — `Bound<H>`, the 159-method `Backend` mega-trait, `Element::External`, the render walker, and `defer_external_registration`/`register_lazy()` on the code-splitting page. Text-only: no `head.css` moved and no class hash was added or dropped on any of the eight. |
| 2026-08-03 lazy-chunk filename correction | `code-splitting` | The page claimed chunk files are named after the component (`…_lazy_Editor.wasm`); they are emitted as `module_<n>___lazy_body.wasm` with the component's readable name in the `__wasm_split.js` loader symbol — the copy was corrected when the docs drift was found during the per-page-lazy work. Text-only, verified per the discipline above: `code-splitting.head.css` byte-identical, `ui-…` class set unchanged, and the stripped-text diff is exactly the corrected sentence. |
| 2026-08-02 default-font publication + ControlRow focus relocation | every page (34 `html` + 33 `head.css`) | Two sanctioned style divergences, both verified rule-by-rule before re-baselining (the union diff across the whole corpus is exactly these two): **(a)** every `head.css` gains `:root { --iy-default-font: …; font-family: var(--iy-default-font); }`. The frozen output pinned a live-path rendering bug — `apply_default_text_font` was gated on `premint_used`, so non-preminted builds published no document font and `<body>`, plain containers, and every reactively-styled node fell back to the browser serif (`runtime-vocabulary` `regression_live_world_publishes_the_default_text_font`, `backend-ssr` `regression_reactive_styled_node_inherits_theme_font`). No minted class hash moved for this half — the fix is document-level inheritance precisely so the reactive path keeps not folding. **(b)** one node per page (the sidebar "Dark mode" `Switch` row, `ControlRow`): `ui-59e3ff6bae21aa75` → `ui-4972737004f74596`, dropping the row's `:focus` ring rule and border-color transition. That is commit `432675b7`'s deliberate design change — the focus ring moved off the box+label row onto the control itself, pinned by its own regression tests (`regression_focus_ring_rings_the_box_not_the_label_row` and the Radio/Switch mirrors) — which landed hours after the corpus freeze without re-baselining, because this gate is behind `--features ssr` and outside the default workspace run. Two pages carry the same classes in other clothing: `served.doc.html` embeds the head CSS inline, so (a) and (b) appear inside its `<style>` block; `primitives.html` additionally now stores the presence `display: contents` anchor verbatim — the one divergence the gate has always tolerated by normalization (see above), baked in by this re-baseline so strict byte equality passes without invoking the tolerance. |
| 2026-10-05 icon `display:block` | every page with an icon (35 `html`, incl. `served.doc.html`) | `css::ICON_STYLE` (was `ICON_INLINE_STYLE`) changed the `<svg>`'s inline style from `display:inline-block;vertical-align:middle;` to `display:block;`. Inside a view with no flex property the inline-block icon sat on a line box: the view grew to the inherited line-height and the glyph sat low (CrewForge want_8ffc74d4; `backend-web` `regression_icon_in_non_flex_view_does_not_sit_on_a_line_box`). Verified as the only change: a word diff over the corpus is exactly 36 replacements of that one `style` attribute on `<svg>` (35 here plus `backend-ssr`'s `static_kitchen_sink.html`); no `head.css` moved and no class hash changed. |
| 2026-10-17 accumulated drift (gate was red since ~Aug) | every page (34 `html` + 33 `head.css`; `MANIFEST.txt` unchanged) | The gate sits behind `--features ssr`, outside the default workspace run, so several deliberate changes landed without re-baselining. Verified rule-by-rule and tag-by-tag; the union diff is exactly these, nothing else. **CSS:** (a) `:where([data-iv]) { display: flex; flex-direction: column; }` added (`f3d65b24`, web views are flex columns as on native); (b) state rules are deltas under `:hover` / `:active` / `:focus-visible` `:not([disabled])` instead of full-rule `:hover` / `:active` / `:focus` blocks — 19 / 12 / 22 one-to-one (`5bad686e`, state precedence with disabled), and `@media` arms likewise emit only their own properties (`8a0d06e6`); (c) pill radii fall back to `calc(infinity * 1px)`, not `999px`, and `--radius-pill:999px` leaves `:root` (`Length::Full`); (d) `:root` gains the table-row, `effect-glow-*` and gradient tokens (`11f3bbe3`, `b868d714`); (e) `var()` fallbacks follow the theme tokens (`946b4f64`): warm `#e7e2d3` / `#f4eedb` / `#8a8270` fallbacks become the slate theme values — the `:root` values a page actually renders with are byte-identical; (f) controls carry explicit `transparent` border colors and drop their border-color transitions. (g) a handful of sheet edits: `gap: var(--spacing-2xs)` inlined as `2px`, the sticky TOC gains `z-index: 1`, the `h3` fallback size follows the theme (22px → 19px), the inactive sidebar nav item drops its tinted fill, and one rule drops a redundant `font-family`. Every other class-hash move is (a)–(g) re-minting the same rule. **HTML:** `data-iv=""` on every view (a); `data-iy-nav-outlet=""` on the navigator outlet; the hero's lazy boundary wrapper is styled to fill its flex parent (`bc733d5f`); the `primitives` presence host is `display: contents` (`5bad686e`, presence is layout-transparent); inline code-span fallbacks per (e); and copy edits on `index` / `install` (CLI installs from the registry, `f398b67a`), `code-splitting` (every web build splits; `--no-split`) and `concepts` (`<()>` token vocabulary comment). |
| 2026-12-08 web prerequisites copy | `install` | The page said the CLI pulls in wasm-pack; it packages apps itself (own mode) and only apps linking wasm-bindgen need `wasm-bindgen-cli`. Text-only, applied by hand to the two edited sentences: no `head.css` moved and no class hash changed. The Android paragraph's AndroidX-cache sentence (`533f623f0`) still differs from this corpus; that drift predates this edit. |
| 2026-12-13 accumulated drift (#3036; gate red since late October) | every page (34 `html` + 33 `head.css`; `MANIFEST.txt` unchanged) | Reviewed rule by rule (class hashes normalized away) and tag by tag; the union diff is exactly these. One finding was a bug, fixed before this re-baseline instead of frozen: every styled paragraph rendered twice (its plain text ahead of its runs) because SSR lacked `update_styled_text` and the theme cohort re-applies runs during the render (`d002f0204`, `backend-ssr` `regression_reapplied_styled_text_renders_its_runs_once`). **CSS base rules:** `:where(pre) { margin: 0 }` (`96aeb1d6b`); `[data-ihx] > *` children `width: max-content` (`e303812ae`, horizontal scroll content sized to its children); `:where(*) { touch-action: manipulation }` and `html, body` at `100dvh` (`e7a0bccf3`); `:where(html) { overflow-wrap: break-word }` (`0f95f1291`); `@font-face` gains `font-display:swap` and theme families fall back to their generic family, `"Inter", system-ui, sans-serif` (`e8e1fff5d`). **Text size (#2835):** px font sizes, line heights and letter spacing lower to `calc(<px> * var(--iy-ts, 1))` (`6f7cd9094`); capped slots (Tag, Alert and Table text) set `--iy-ts: min(var(--iy-ts-root, 1), m)` (`1bc566eb0`). **Theme:** gray neutrals, a near-white page, an off-white surface and a `--color-control` fill replace the slate palette, so every `:root` value and `var()` fallback moves (`bd0c89f6b`, `baf354d26`); Soft buttons step their wash on hover and press instead of an opacity dip (`94d764cf9`). **Components:** Buttons are round, hug their label (`width`/`height: fit-content`, no `align-self`) and get a 44px floor below Md, released by `@media (min-width: 768px) { min-width: auto; min-height: auto }` (`bd0c89f6b`, `342a63f28`, `65700fa08`, `548d683e3`); Badge is gone and the demo's rows use Tag (`dd5f62c70`); Alert and Tag redesigned, Alert with a leading icon (`0b4207f7e`); Switch is `role="switch"` with `aria-checked` and its label (`f99316895`); a field's focus rule carries only its border colors. **Layout chrome:** the AppShell panel gains an inner `flex-grow: 1; min-height: 0` wrapper (`52d8d6c23`), z-indexes for content, scrim and panel (`e2d4bfe81`) and a `width` transition (`1a757f264`); code blocks scroll a long line sideways, `<pre style="overflow-x:auto">` (`3374f7ef5`). **Copy:** `runtime-core` → `idealyst` paths (`c0f239e45`), `#[idea_test]` (`a4849dd5e`), `dev --web` local by default (`349d59f44`), `--gpu` (`49d575068`), lazy retry (`5793755c8`), AndroidX closure (`533f623f0`), Tag in place of Badge (`dd5f62c70`). |
| 2026-12-17 website lint clean (theme-only, prefer-component) | every page (34 `html` + 33 `head.css`; `MANIFEST.txt` unchanged) | The site's own sheets (`styles.rs`, the architecture chart, the hero glare, the simulator bezel) moved from raw px / hex values to the theme's spacing, radius, type-scale and colour tokens, so their minted class hashes and CSS values moved with them; the hero glare now takes its colours from the warning intent and `effect-glow-warning`. HTML structure and copy are unchanged (a hash-and-inline-style-normalized diff of the 33 pages is empty). The same re-baseline also freezes inline styles other commits introduced since the 2026-12-13 row: the AppShell panel's settled `translate:0px 0px` on every page and the demo page's presence `opacity`/`scale`/`translate`. |
| 2026-12-17 request-cancellation copy | `reactivity`, `server-functions` | The async snippets and prose follow `docs/migrating-to-request-cancellation.md`: a `resource` fetcher is `|id, _| get_user(id)` (dropping the fetch aborts the request), mutations name a `Concurrency` policy, batched calls are not cut off by a drop, and `spawn_scoped` is named for loops and streams. Text-only: both `head.css` files and the `ui-…` class set are unchanged. |
| 2026-12-21 muted text contrast (#3783) + phone tap targets (#3778) | every page (34 `html` + 33 `head.css`; `MANIFEST.txt` unchanged) | Reviewed with class hashes normalized away; the union diff is exactly these. **(a)** `--color-text-muted` and every `var(--color-text-muted, …)` fallback move from `#737370` to `#686866`: the light theme's muted text darkened to meet WCAG AA (4.5:1) on every surface it sits on (`idea-theme` `regression_3783_muted_text_meets_wcag_aa_on_every_surface`). **(b)** `5d23f2c2f` (#3778) landed without re-baselining: the sidebar "Dark mode" `Switch` row gains `min-width: 44px; min-height: 44px` with its `@media (min-width: 768px) { min-width: auto; min-height: auto }` release, and the demo page's Field input gains `min-height: 44px` with its release, so those two classes re-mint (the 36 class-name swaps in the `html` files). The SSR view's new accessibility attributes (#3782) change no page: no website view carries a role or label. |
