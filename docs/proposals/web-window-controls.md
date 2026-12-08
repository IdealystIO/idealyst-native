# Proposal: window controls for web Robot runs

> **Status:** slices 1–3 approved on 2026-12-08 (LumiTask #731); slices
> 4–6 wait on the open questions at the end. Slices 1 and 2 are built:
> the relay forwards window verbs to the runner (`robot_relay::runner`),
> and without a runner it resizes and turns a dev session's tab over a
> DevTools session it holds open (`robot_relay::cdp::HeldSessions`).
> Slice 3 is dropped: nothing on web reads `screen.orientation` or
> listens for `orientationchange` (backend-web, the runtime and the SDKs
> all size from the window), so the swapped size is the whole turn.
> Slices 4 and 5 were approved on 2026-12-08 with their native sides
> (LumiTask #765) and are built, answered inside the app on every
> platform rather than by the relay or the runner (see "Built: the app
> answers" under slice 4). Slice 6 was not taken up.

The Robot E2E goal is one test surface on every platform: the same Robot
call, and the same `#[idea_test]` step, wherever the app runs. Most Robot
verbs are answered inside the app, so they already behave the same on web.
The gap is the **host and window controls**: the ones a native backend
answers by driving its own window or device (resize, turn, screenshot), and
that a page cannot do to itself. On web the browser has to be driven from
outside, over a browser automation protocol.

This document lists those controls, says which work on web today and with
which engine, and orders the missing ones into slices, each with the test
that proves it.

Sources read: `crates/runtime/vocabulary/src/robot.rs` (the in-app verb
table), `crates/dev/robot-relay/src/{lib,cdp,browser}.rs`,
`crates/dev/robot-test/src/{app,browser_control,clock,net}.rs`,
`crates/tools/cli/src/cmd/test.rs` (`serve_browser_control`,
`browser_verb`), `crates/tools/cli/src/cmd/test/{browser,engines,rotation}.rs`,
`crates/tools/cli/src/headless_client.rs`,
`crates/mcp/server/src/catalog_service.rs` (the `viewport` tool),
`crates/backend/web/src/app_state_source.rs`, and `docs/robot.md`.

## How the controls are answered today

There are three answerers, and which one a call reaches depends on who is
calling:

1. **The app.** `robot.rs` serves `set_viewport` through
   `IntrospectionOps::resize_window` (macOS, Windows, Linux) and
   `set_orientation` through `IntrospectionOps::set_orientation` (iOS).
   The web backend implements neither, so a page answers
   `SET_VIEWPORT_UNSUPPORTED` / `SET_ORIENTATION_UNSUPPORTED`.
2. **The robot relay** (inside the `idealyst dev` process). It answers
   `screenshot` (source `cdp`), `load_url`, `set_cookie`, `get_cookies`,
   `clear_cookies` and `open_page` itself, over CDP, for a tab in a
   Chromium the dev session launched. It finds the tab by the page's
   pairing nonce, and opens a **new, short-lived** DevTools connection for
   each request (`cdp::with_page`).
3. **The `idealyst test` runner** (a separate process; it spawns
   `idealyst dev --local --web --no-watch` as a child, so the relay lives
   in the child). It owns the browser's one long-lived control session:
   CDP for Chromium (`HeadlessBrowser`), WebDriver BiDi for Firefox,
   classic WebDriver for Safari (`safaridriver`). It serves a control
   socket (`robot_test::browser_control`, named in
   `IDEALYST_TEST_BROWSER_CONTROL`) that answers `set_viewport` and
   `set_orientation` on every engine, and the relay's browser verbs for
   Firefox and WebKit, because a WebDriver session has one client.

robot-test picks the answerer itself: it asks the app first, falls back to
the runner's socket when the app refuses, and sends browser verbs to the
runner when `IDEALYST_TEST_ENGINE` is `firefox` or `webkit`. **The MCP
does none of that**: its `viewport` tool sends `set_viewport` /
`set_orientation` to the relay, which forwards them to the page, which
refuses. So today the same call behaves differently from the MCP and from
a test, which is the gap this plan closes first.

A metrics override in Chrome belongs to the DevTools session that set it:
when that session detaches, the page snaps back to the window's own size
(`HeadlessBrowser::resize`'s comment). The relay's per-request connection
therefore cannot hold a resize. Any plan that resizes from the relay needs
a session the relay keeps open.

## Inventory

"Native" names where each control exists outside web, so the comparison is
like for like. Columns for web give the state on each engine; **dev** means
an `idealyst dev --web --headless-client` session driven from the MCP,
**test** means an `idealyst test --web` run driven from robot-test.

Legend: ✅ works · ❌ missing (buildable) · ⛔ impossible on that engine
(reason in the notes) · — not a host control on any platform.

### Controls that exist on native today

| Control | Native today | Chromium | Firefox | Safari | Notes |
|---|---|---|---|---|---|
| `screenshot` | every backend, in-app | ✅ dev and test (`Page.captureScreenshot`) | ✅ test (`browsingContext.captureScreenshot`) · ⛔ dev | ✅ test (`GET /screenshot`) · ⛔ dev | Without a driven browser (the user's own tab) the page falls back to `dom` or `tab` capture (`docs/robot.md`). Dev sessions only ever launch Chromium, so Firefox and Safari have no dev row. |
| `set_viewport {width, height}` | macOS, Windows, Linux (`resize_window`) | ✅ test · ❌ dev | ✅ test (`browsingContext.setViewport`) · ⛔ dev | ✅ test (window sized until `innerWidth` matches) · ⛔ dev | The MCP `viewport` tool fails on web today. iOS and Android: none, by design (Android `wm size` was turned down on 2026-11-17 and is not re-proposed here). |
| `set_orientation {portrait\|landscape}` | iOS in-app; Android display and iPad simulator turned by the runner (`rotation.rs`) | ✅ test (swapped size) · ❌ dev | ✅ test · ⛔ dev | ✅ test · ⛔ dev | On web the runner swaps width and height. It does not set `screen.orientation`; the framework reads only the viewport, so this is not a parity bug, but Chromium could also pass `screenOrientation` in `setDeviceMetricsOverride` for apps that read it themselves. |
| Restore the screen after a test | robot-test, all platforms | ✅ | ✅ | ✅ | `App::__restore_screen`, client-side; follows whichever answerer resized. |
| `load_url {url}` (cold boot at a URL) | Android (relaunch hook); iOS and desktop say they can't | ✅ dev and test | ✅ test (runner) · ⛔ dev | ✅ test (runner) · ⛔ dev | MCP `call_verb load_url` against a Firefox/Safari test run fails: the relay has no route to the runner. |
| `set_cookie` / `get_cookies` / `clear_cookies` | ⛔ on native by nature (the app's HTTP stack keeps its own store) | ✅ dev and test | ✅ test · ⛔ dev | ✅ test · ⛔ dev | Same MCP gap as `load_url`. |
| `open_page {url, isolated}` (second user) | — (native runs a second app instead) | ✅ (isolated browser context) | ✅ test (`browser.createUserContext`) | ✅ test, but ⛔ `isolated`: Safari has one cookie jar | |
| Pixel ratio, touch, user agent | fixed by the device | run config (`--device`, `--mobile`) | run config; touch and UA relaunch Firefox | ⛔ none | Native can't change these at runtime either, so they stay run configuration, not Robot verbs. |
| `open_link {url}` (deep link) | in-app, every backend | ✅ in-app | ✅ | ✅ | No host control needed. |
| Navigator back (`App::back`) | in-app (`navigate pop`) | ✅ | ✅ | ✅ | No host control needed. |
| Clock, network, connectivity, location, permissions, camera, file picker, notifications | SDK fakes (`clock.*`, `net.*`, `connectivity.*`, `location.*`, `permissions.*`, …) | ✅ in-app | ✅ | ✅ | Already identical everywhere, because they fake the app's SDK seam rather than drive the OS. CDP's `Emulation.setGeolocationOverride` and friends are not needed. |

### Controls the inventory asked about that no platform has yet

None of these is a Robot verb on any backend today. The web backend already
listens for each of them (`app_state_source.rs`: `blur`/`focus`,
`visibilitychange`, `(prefers-reduced-motion)`, `(prefers-color-scheme)`,
`(pointer: coarse)`), so driving the browser reaches the app through its
real path, not a fake.

| Control | Chromium | Firefox | Safari | Native mechanism (for the same verb) |
|---|---|---|---|---|
| Light/dark appearance | ❌ `Emulation.setEmulatedMedia {features: [prefers-color-scheme]}` | ❌ pref `layout.css.prefers-color-scheme.content-override`; BiDi has no command, so either a relaunch (as touch does now) or a runtime pref through Marionette's chrome context (spike) | ⛔ safaridriver has no emulation; the only switch is macOS's system appearance, which would change Nicho's whole desktop | iOS simulator `simctl ui <dev> appearance`, Android `cmd uimode night`, macOS `NSApp.appearance` in-app; Windows/Linux have no per-app switch, so the app reports the override through `report_color_scheme` |
| Reduced motion | ❌ `setEmulatedMedia {prefers-reduced-motion}` | ❌ pref `ui.prefersReducedMotion`, same route as appearance | ⛔ as above | none per app on most platforms; the app reports the override into `app_state` |
| Window focus / blur | ❌ spike: the runner forces `setFocusEmulationEnabled: true` so `focus()` events fire; blurring needs another target activated (`Target.activateTarget`) or the emulation turned off, to be measured | ❌ `focusmanager.testmode` forces focus the same way; blur via a second context plus `browsingContext.activate` (spike) | ❌ new window plus switch to it (a real Safari window, so the OS sees the change) | macOS/Windows/Linux: activate another window; mobile: background the app |
| Background / foreground (visibility) | ❌ spike: activating another tab should make `visibilityState` `hidden` in `--headless=new`; `Page.setWebLifecycleState` only freezes | ❌ spike, as blur | ❌ as blur | Android `input keyevent HOME` then relaunch the activity; iOS simulator: launch another app; desktop: hide/minimize |
| System back (browser back, Android back) | ✅ possible in-app with no driver: `history.back()` from the page | ✅ same | ✅ same | Android: `OnBackPressedDispatcher` in-process; iOS has none (edge swipe is `drag_native`); desktop has none |
| Software keyboard show/hide | ⛔ a desktop browser has no OS keyboard, and CDP cannot shrink `visualViewport` the way a phone's keyboard does | ⛔ | ⛔ | iOS simulator hardware-keyboard toggle; Android IME. If a test needs it everywhere, it belongs as a framework keyboard-inset fake, not a window control |
| Clear site data | ❌ `Storage.clearDataForOrigin` (also reachable in-page for `localStorage`) | ❌ `storage.deleteCookies` plus in-page clears | ❌ in-page only | Android `pm clear`, iOS reinstall; better as a storage-SDK `robot_fn` that works on every platform |
| Locale / time zone | `Emulation.setLocaleOverride` / `setTimezoneOverride` | newer BiDi `emulation.*` (version-dependent) | ⛔ | The `clock.*` fake already re-zones the app's clock everywhere; locale has no fake yet. Not a window control; listed so it isn't lost |

### Impossible on web, whatever the driver

- **Any host control in a tab the dev session did not launch** (the user's
  own browser): no protocol reaches it. The error should keep saying to use
  `--headless-client` or `idealyst test --web`.
- **Software keyboard** (above).
- **Changing pixel ratio, touch or UA mid-run on Safari**: safaridriver
  exposes none of them.
- **Appearance and reduced motion on Safari**: only the global macOS
  setting exists, and changing it from a test run is not acceptable.
- **Isolated second user on Safari**: one cookie jar per Safari.

## Protocols, not Playwright

The manager recommended extending the existing CDP / BiDi / WebDriver layer
rather than adding Playwright. The audit supports that.

**What Playwright would add over the raw protocols:**

- Patched Firefox (Juggler) and WebKit builds with uniform emulation on all
  three engines: color scheme, reduced motion, locale, time zone,
  geolocation, permissions, offline, touch, UA, `isMobile`, including
  **headless WebKit on Linux and Windows**. This is the one real gain: our
  Safari row is limited to viewport and screenshot.
- Pinned browser downloads, tracing and video.

**Why it doesn't fit:**

- **It needs Node.** Every Playwright binding (Python, Java, .NET) drives
  the same Node driver process; the non-Node packages bundle a Node runtime.
  There is no maintained Rust binding, so the CLI would talk to a Node
  child over Playwright's private RPC. That adds a runtime dependency to a
  Rust toolchain that has none today, plus roughly 150 MB per browser
  download and lockstep version churn.
- **Its WebKit is not Safari.** It is a patched WebKit build with its own
  network stack. A Safari row exists to catch real-Safari behaviour, and
  Playwright can't drive real Safari at all.
- **It wants to own the browser.** The relay attaches to Chromium over CDP
  (Playwright's `connectOverCDP` would still allow that), but Juggler and
  Playwright's WebKit protocol are private, so the relay could not reach a
  Playwright-launched Firefox or WebKit. Every browser verb would have to
  go through the Node driver.
- **Most of its emulation is already covered, in a better place.**
  Geolocation, permissions, offline, clock and network are SDK fakes that
  work the same on native. Using Playwright's browser-level versions would
  make web tests pass in a way native tests can't, which is the opposite of
  the goal.
- **Locators and auto-wait are already in the app.** robot-test's
  `Locator`, auto-wait and state assertions run against the framework's
  tree, on every backend.

**Recommendation:** extend the protocols. What stays out of reach is
appearance, reduced motion, touch and UA on Safari, which no driver
reaches on real Safari anyway. If headless WebKit on Linux CI becomes a
requirement, try WebKitGTK's own `WebKitWebDriver` (classic WebDriver,
same code path as the Safari engine) before Playwright. The one existing
touchpoint, `headless_client::playwright_chromium()` reusing a
Playwright-downloaded Chromium binary, stays as it is: it borrows the
binary, not the library.

## Design: one answerer per run

The fix for the MCP/test split is to make the **relay** the single
front door for every window verb, and let it pick the backend behind it:

1. **The app**, when it can answer (desktop resize, iOS orientation),
   exactly as now.
2. **The runner's control socket**, when the dev session was started by
   `idealyst test`. The runner already names that socket to the suite in
   `IDEALYST_TEST_BROWSER_CONTROL`; it passes the same variable to its
   `idealyst dev` child, and the relay forwards window verbs there. The
   runner keeps owning the browser's one session, so Chrome's
   session-scoped overrides keep working and Firefox and Safari need no
   second client.
3. **A session the relay holds itself**, for a dev session's own headless
   Chromium (`--headless-client`): one long-lived CDP connection per
   driven tab, kept in the relay's state and keyed by the tab's target id
   (the target survives navigations; the nonce changes on every reload, so
   the nonce finds the target and the target keys the session). The
   override then survives `load_url` and reloads, as it does under the
   runner.

robot-test then calls the relay for everything and loses its own
`runner_answers_browser_verbs` routing; the MCP gets the same behaviour
for free. The `set_viewport` / `set_orientation` fallbacks in
`App::resize_to` / `turn_to` collapse to one call each.

New verbs are added to all three layers in the same shape: a relay verb
that tries the app, then the runner, then its own session, with an error
naming the platform and the reason when none can answer (as
`SET_VIEWPORT_UNSUPPORTED` does now).

## Slices

Each slice is one change with its own test, in this order. Slices 1–3 are
the core of the request (the same call works from the MCP and from a
test); 4–6 add controls no platform has yet, and each needs its native
side designed with the platform owners before it is built.

### 1. Relay forwards window verbs to the runner

- Runner passes `IDEALYST_TEST_BROWSER_CONTROL` (and
  `IDEALYST_TEST_ENGINE`) to its `idealyst dev` child.
- Relay: `set_viewport`, `set_orientation`, and for Firefox/WebKit
  `load_url`, the cookie verbs, `open_page` and `screenshot`, go to the
  runner's socket when the app refuses or has no answer and the socket is
  set.
- robot-test drops its own routing and calls the relay.
- **Proof:** a robot-relay unit test with a fake control socket (the
  protocol is one JSON line each way) checks that each verb reaches it,
  with the app's refusal kept in the error when the socket fails. Then the
  existing robot-e2e web suite passes unchanged on `--web` Chromium,
  Firefox and WebKit (viewport, orientation, cookies, `load_url`,
  screenshot tests), and one new MCP-level check: `call_verb set_cookie`
  against a Firefox `idealyst test` run succeeds where it fails today.

### 2. Relay holds its own CDP session for dev sessions

- `cdp.rs`: a held `Page` per driven tab (by target id), reconnected if
  the socket drops; `with_page` reuses it.
- Relay serves `set_viewport` (via `setDeviceMetricsOverride`, keeping
  any pixel ratio / touch / UA it was launched with) and
  `set_orientation` (swapped size) on a dev session's headless Chromium.
- Update `SET_VIEWPORT_UNSUPPORTED`, `SET_ORIENTATION_UNSUPPORTED` and
  `docs/robot.md` ("an MCP session on web" stops being an exception).
- **Proof:** a regression test named for the bug,
  `regression_mcp_viewport_resizes_a_web_dev_session`: start a relay with
  a headless Chromium on a paired test page (the same skip-if-no-Chrome
  pattern as `browser.rs`'s `headless_chrome_reports_the_emulated_screen`),
  call `set_viewport 390×844`, assert `innerWidth` is 390, then `load_url`
  and assert it is still 390 (the held session keeps the override). A
  second test asserts a per-request connection would have lost it, to pin
  down why the session is held.

### 3. Orientation fidelity on Chromium (small)

- Pass `screenOrientation {type, angle}` with the swapped size, so
  `screen.orientation` and `orientationchange` match a turned phone.
- **Proof:** unit test on `emulation_commands` for the landscape case,
  and a headless Chromium test (beside `headless_chrome_reports_the_emulated_screen`)
  that reads `screen.orientation.type` after the turn.
  Optional; drop it if no app reads `screen.orientation`.

### 4. Appearance and reduced motion

- New verb `set_appearance {color_scheme?: "light"|"dark"|"auto",
  reduce_motion?: bool}`, answered on web by the relay or runner:
  Chromium `Emulation.setEmulatedMedia`; Firefox through a runtime pref
  (Marionette chrome context, spiked first) or, failing that, a relaunch
  that the reply reports; Safari refuses with the reason above.
- Native side, designed before the web side lands: iOS simulator and
  Android through the runner (`simctl ui`, `cmd uimode`), macOS in-app
  (`NSApp.appearance`), Windows/Linux in-app report. Restored after each
  test, as the screen is.
- **Proof:** an e2e test that flips to dark and asserts a themed
  element's resolved `get_style` colour changes and the app's
  `color_scheme()` reads `Dark`, run on `--web` Chromium and Firefox; on
  Safari the test is not applicable with the refusal as its reason.

**Built: the app answers.** Every backend draws from the author's theme,
not from the OS appearance (macOS even forces a scroll view's
`NSAppearance` from its background), so what a test of dark mode needs is
for the app to be told. `set_appearance` holds the value over the
platform's reports inside the runtime (`runtime_shared::host::force_color_scheme`,
`runtime_shared::app_state::set_overrides`): one mechanism for web on
every engine (Safari included), iOS, Android, macOS, Windows and Linux,
on devices as on simulators, from robot-test and from the MCP's
`app_state` tool alike, with no runner. An OS-level switch would have
needed a different mechanism per platform (`setEmulatedMedia`, `simctl
ui`, `cmd uimode`, which recreates an Android activity), none at all on
Safari, Windows or Linux, and would have changed the machine for every
other app on it. What it leaves out: the platform's own chrome (a
keyboard, a system dialog, a browser's form controls) keeps the OS look.
Proof: `the_robot_holds_the_apps_appearance_and_situation` in the
robot-e2e demo's suite, plus unit tests in `runtime-shared`,
`runtime-vocabulary`, `robot-test` and `mcp-server`.

### 5. Window focus and visibility

- Starts with a measured spike in headless Chromium and Firefox: which
  protocol call makes `window` fire `blur` and `document.visibilityState`
  become `hidden`, given the runner's focus emulation. Only then is the
  verb designed: `set_app_state {focused?: bool, visible?: bool}`
  ("background the app" on mobile).
- **Proof:** an e2e test that observes the app's `app_state` `focused`
  and `visible` flip and flip back, on every engine the spike finds a
  mechanism for, and a recorded N/A reason where it doesn't.

**Built the same way, without the spike.** `set_app_state {focused,
visible}` holds what `app_focused()` and `app_visible()` report, inside the
app. Whether a protocol call can make each engine fire `blur` and hide the
page no longer matters: the app's reaction is what a test checks, and a
platform that really backgrounded the app would suspend it (iOS) or
throttle its timers (a hidden tab), so the test could not go on driving
it.

### 6. Dev headless client on Firefox (only if wanted)

- `idealyst dev --headless-client=firefox`, with the relay holding the
  BiDi session as it holds CDP in slice 2, so MCP users get a Firefox row
  without a test run. Skip unless Nicho wants Firefox during development;
  `idealyst test --web --engine firefox` already covers testing.
- **Proof:** slice 2's regression test, parameterised over the engine.

### Not planned

- Software keyboard as a window control (impossible on web; a framework
  inset fake if ever needed).
- System back as a host control (web can do it in-app; its native side is
  per-platform input, not window control).
- Clear site data and locale as browser controls (they belong as SDK
  `robot_fn`s, so they work the same on native).
- Android `set_viewport` (turned down on 2026-11-17).

## Open questions for Nicho

1. Slices 4 and 5 add verbs no platform has yet. Build them for web only
   first, with native refusing, or design and land each with its native
   side in the same change?
2. Slice 6: is a Firefox dev client worth having, or is `idealyst test`
   enough for Firefox?
