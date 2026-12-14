# Web platform coverage

Idealyst owns the boundary between an app and the browser. An app gets
every browser capability it needs from a framework backend or SDK, and
does not call `web-sys`, `js-sys` or `wasm-bindgen` itself. There are
two reasons:

- **Portability.** A `web_sys::window()` call only works on web, so the
  app has to wrap it in `#[cfg(target_arch = "wasm32")]` and write a
  second path for every other target. The SDK call works on every
  target, and each target gives its own answer, even when that answer
  is "there is no address bar here".
- **The binding layer is the framework's to change.** The framework's
  own crates are off `wasm-bindgen` (they bind the browser through
  `web-glue`), so an app that goes through the SDKs builds without the
  wasm-bindgen CLI at all (own mode). An app that imports `web-sys` /
  `wasm-bindgen` directly is tied to them: its web build runs in hybrid
  mode and needs the `wasm-bindgen` CLI at the version in its
  `Cargo.lock`.

This page lists every browser capability a real app has needed, which
framework API covers it, and how each backend answers. The list started
from an audit of CrewForge, the main consumer app, where 15 files in 6
crates called `web-sys` directly. **When an app needs a browser
capability that isn't listed here, the fix is a row on this page and an
SDK method, not a `web-sys` call in the app.**

Status values:

- **covered**: the API already existed.
- **added**: the API was added for this audit. See the SDK's README for
  details.
- **gap**: no framework API covers it yet. Each gap row says what the
  API should be.

Platform shorthand: *native* means iOS, macOS, Android, Windows and
Linux desktop. The SSR/SSG backend reports `Platform::Web`, but it has
no `window`, so every web-only answer below is `None` or a no-op there
too.

## Navigation and the URL

On native targets the navigators keep the app's position in memory, so
there is no URL to read or rewrite. `None` and no-op are the real
answers there, not unfinished stubs.

| Capability | Needed by (CrewForge) | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| Read the path the app is at right now (`location.pathname`), before any navigator has mounted: `/share/<token>` skips the auth gate, restore the section from a cold deep link | `app-main/src/app.rs`, `app-main/src/shell/mod.rs`, `screens/organizations/src/lib.rs`, `app-checkin/src/app.rs` | `deep_link::current_url() -> Option<DeepLink>` (`.path`) | `location.href`, parsed; reflects navigator writes and Back/Forward | `None` | added |
| Read query-string state (`location.search`) | `app-kit/src/url_query.rs` | `deep_link::current_url()` (`.query`, `.query_pairs()`). A navigator screen's own state has a separate channel: `ScreenState` / `screen_query()` (idealyst) | `location.href` | `None` | added |
| Change the address bar without navigating (`history.replaceState`): drop `/login` after sign-in, send the landing page to `/`, keep filters in `?k=v` | `app-main/src/app.rs`, `app-kit/src/url_query.rs` | `deep_link::replace_url(url)` | `history.replaceState(<current state>, "", url)`. Keeps the entry's `history.state`, adds no history entry, fires no `on_link` | no-op | added |
| The page origin (`location.origin`), used for the API base URL and for absolute share links | `app-main/src/app.rs`, `app-checkin/src/app.rs`, `screens/projects/src/projects/contacts/model.rs`, `screens/projects/src/projects/reports/share.rs`, `app-kit/src/new_tab.rs` | `deep_link::origin() -> Option<String>` | `location.origin` (`None` for an opaque `"null"` origin) | `None` | added |
| The URL that launched the app, and links that arrive while it runs | none | `deep_link::initial_link()`, `deep_link::on_link()` / `intercept()` / `route_link()` | `location.href` recorded at boot | the host delivers the OS open-URL callback to `runtime_shared::inbound_link`, which routes it through the navigators (docs/deep-links.md) | covered |
| Move between screens in the app | none (the navigators already do it) | `NavHandle::{push,select,replace,reset}[_with_state]`, the `link` primitive | History API through the navigator substrate | in-memory stack | covered |

## Windows and tabs

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| Open a URL in a new tab, where the new page gets no `window.opener` handle back into the app | `app-kit/src/new_tab.rs`, `app-checkin/src/admin.rs` | `idealyst::open_url(url)`. To open another copy of the app, pass `origin() + path` | `window.open(url, "_blank", "noopener")`. Before this change the web backend omitted `noopener`, which is why the app called `window.open` itself | the `url-opener` SDK, on every native backend and GPU shell: iOS `UIApplication.open`, Android `ACTION_VIEW`, macOS `NSWorkspace.open`, Windows `ShellExecuteW`, Linux `xdg-open`. No-op on terminal, CPU and runtime-server | covered (web `noopener` added) |
| Leave the app in its own tab for a hosted page that returns to it (Stripe Checkout, the billing portal) | LumiTask checkout | `idealyst::open_url_in_place(url)` | `location.assign(url)` — the app unloads; Back returns to it | the same as `open_url` (the system browser; the return URL comes back as a deep link). No-op on terminal, CPU and runtime-server | covered |
| Full screen | none | `idealyst::set_fullscreen(bool)` | Fullscreen API | per backend | covered |

## Theme and colour scheme

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| The OS light/dark preference (`prefers-color-scheme`), followed live | CrewForge's Appearance setting (`Auto`) | `idealyst::color_scheme()` (a read), `system_color_scheme()` (a signal). `Tokens::follow_system` and idea-theme's `ColorScheme::Auto` follow it | `matchMedia` at boot and its `change` events, plus emitted `prefers-color-scheme` rules | the platform's appearance setting and its change notification | covered |

## Storage

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| Read a saved preference before the first frame, and save it synchronously (`localStorage.getItem` / `setItem`): the saved light/dark mode, the collapsed sidebar, the kiosk board's mode | `app-kit/src/theme.rs`, `app-main/src/sidebar_collapse.rs`, `app-checkin/src/theme.rs` | `storage::platform_storage(ns)` with `.get_now(key)` / `.set_now(key, v)` / `.remove_now(key)` | `localStorage`, keys `ns:key` | iOS/macOS `NSUserDefaults`, Android `SharedPreferences`, Windows/Linux JSON file | added (sync accessors; the store existed) |
| Async key-value storage, and a signal that loads from and saves to it | none | `Storage::get` / `set` / `remove`, `storage::persisted_signal` | same | same | covered |
| Secrets | none | `credentials` SDK | web returns an error instead of pretending to be secure | Keychain / Keystore | covered |

Moving a key onto `platform_storage` changes where it is stored: the SDK
prefixes keys with the namespace, so `cf-theme` becomes
`crewforge:cf-theme`. Each user's saved preference resets once. A
migration shim would have to read the old key with `web-sys`, which is
the call this change removes.

## Network status

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| Is the device online right now (`navigator.onLine`) | `app-checkin/src/clock.rs` | `connectivity::current().online`. Use `connectivity::watch()` for change events | `navigator.onLine`, plus `online` / `offline` events | NWPathMonitor (Apple), ConnectivityManager (Android), NetworkManager (Linux), WinRT `NetworkInformation` (Windows) | covered |

## Timers and clock

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| One-shot and repeating timers | `app-checkin/src/clock.rs` (already on the framework) | `after_ms_scoped` / `after_ms_detached` / `raf_loop_scoped` | `setTimeout` / rAF | platform run loop | covered |
| Current time for animations and instrumentation | none | `idealyst::time::now_micros()` | `performance.now()` (needs `install_time_source`) | monotonic clock | covered |
| The current date and time (`chrono::Utc::now()`): stamp a check-in, default a report or roster to today, measure elapsed minutes | `app-checkin/src/clock.rs`, `app-checkin/src/overrides/state.rs`, `app-checkin/src/roster/mod.rs`, `api/src/domains/attendance.rs`, `api/src/domains/safety_tips.rs`, `core/src/domains/attendance.rs`, `core/src/domains/completeness.rs` | `datetime::now_utc()` (a `Timestamp`); with the `chrono` feature, `datetime::now_chrono_utc()` returns a `DateTime<Utc>` | `Date.now()` | `SystemTime`. Works without a mounted backend, so server code and tests get the real time too | added |
| The local time zone (`chrono::Local::now()`): the device's UTC offset at an instant, correct across DST changes, and the zone's IANA name | `app-checkin/src/clock.rs` (the device offset, as `Local::now().offset()`) | `datetime::local_offset_at(t)`, `datetime::local_offset()`, `datetime::local_timezone()`; with `chrono`, `datetime::now_chrono_local()` returns a `DateTime<FixedOffset>` | `new Date(ms).getTimezoneOffset()`, `Intl.DateTimeFormat().resolvedOptions().timeZone` | `localtime_r` (Apple, Android, Linux), `SystemTimeToTzSpecificLocalTimeEx` (Windows), through the `zone-offset` crate, which every native backend's wall clock also reads, so `idealyst::time::local_offset_minutes()` (the framework's date UI) gives the same offset; zone name from `$TZ`, else the system setting | added |

chrono's own clock is the other way an app ends up in hybrid mode
without calling `web-sys` itself. `Utc::now()` and `Local::now()` reach
the browser only through chrono's `wasmbind` feature, which links
`wasm-bindgen` and `js-sys`. Without `wasmbind` they call
`std::time::SystemTime::now()`, which panics on
`wasm32-unknown-unknown`. The fix is to turn off chrono's `clock` and
`wasmbind` features in the web-compiled crates and read the clock
through `datetime`. The datetime README has the replacement for each
call.

## Phone browser defaults

The web backend owns the document defaults a phone browser needs, so an
app's `index.html` doesn't have to. It installs them in its own sheet
(`css::TOUCH_ACTION_RESET`, `css::ROOT_VIEWPORT_RESET`), after the page's
`<style>`; the SSR shell and the default and scaffolded `index.html` carry
the same rules for the first paint.

| Default | Why | Rule |
| --- | --- | --- |
| The document fills the visible viewport | `height: 100%` is the large viewport in iOS Safari. An app scrolls inside its own `scroll_view`, so the document never scrolls, the toolbar never collapses, and it covered the bottom of every screen. | `html, body { height: 100%; height: 100dvh; }`. The mount (`#app`, `height: 100%`) follows `body`. |
| Two quick presses are two presses | iOS ignores `user-scalable=no` and zooms the page on a double tap. | `:where(*) { touch-action: manipulation; }`: panning and pinch zoom stay on, on a node with a touch handler too: a handler that claims its gesture stops the pan through a cancelled `touchmove`, so a tappable list cell still scrolls. |
| A focused field doesn't zoom the page | iOS Safari zooms when an input under 16px takes focus. | Not a CSS rule: the viewport meta in the default and scaffolded `index.html` carries `maximum-scale=1`, which iOS honours for that zoom while still letting the user pinch. An app with its own `index.html` writes `<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no" />`. Input font sizes are untouched. |

## Text input

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| An editable field with syntax highlighting: coloured tokens under a live caret, IME and selection, with long lines wrapping inside a fixed-width column | `app-kit/src/formula_highlight.rs`, which kept a DOM mirror `<div>` in sync with a `<textarea>` through `web-sys` | `codeblock::code_editor(value, on_change)`, `.decorate(|text| Vec<Decoration>)`, `.soft_wrap(true)` | `<pre>` with styled runs under a transparent `<textarea>`; both use the same wrapping rules. Verified in the browser (`tests/web_soft_wrap.rs`) | the same handler on every backend (attributed text under the native text area); compile-checked, not yet tested on devices | added (`soft_wrap`; the editor existed) |
| A textarea's imperative handle: focus, select, insert at the caret | formula pickers | `Ref<TextAreaHandle>` via `.bind(..)` on `text_area` and on `code_editor` | DOM | native | covered |

The `soft_wrap` work also fixed a backend-web bug. When a wrapping
`text_area` was created, the web backend measured it while it was still
detached from the page and set `height: 0px`. The later measurement
skips absolutely positioned textareas, so nothing ever removed that
height. A wrapping editing layer stretched over other content collapsed
to its padding. Detached textareas are no longer measured.

## Networking

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| HTTP | many (through `server`) | `net::Client` | `fetch` | NSURLSession / HttpURLConnection / reqwest | covered |
| WebSocket with binary frames (`binaryType = arraybuffer`, `ArrayBuffer` → `Uint8Array`) | `ui-shared/src/voice_stream.rs` (AWS Transcribe streaming) | `net::WebSocket::connect`, `WsMessage::Binary(Vec<u8>)`, `WsSender` | `WebSocket` | `tungstenite` on an I/O thread. `wss://` works everywhere; on Android its TLS is the platform `SSLSocket` | covered |
| How a WebSocket closed (`CloseEvent.code` / `reason`): tell a normal end (1000) from a failure | `ui-shared/src/voice_stream.rs` | `WebSocket::close_status() -> Option<WsClose>` | `CloseEvent`. The browser supplies 1005 (close frame without a code) and 1006 (connection dropped with no close frame) | reads the peer's close frame. Native reports the same 1005 / 1006 a browser would | added |
| Server-sent events | none | `net::EventSource` | `EventSource` | worker thread | covered |

## Audio

| Capability | Needed by | Framework API | Web | Native | Status |
| --- | --- | --- | --- | --- | --- |
| Microphone PCM buffers (sample rate, channels, `f32` samples) | `ui-shared/src/voice_stream.rs`, `ui-shared/src/voice.rs` (already on the framework) | `microphone::Microphone::open(config, callback)` | `getUserMedia` + Web Audio (`ScriptProcessorNode`) | `cpal` (CoreAudio / WASAPI / ALSA); Android via `AudioRecord` | covered |
| Record to an encoded file | `ui-shared/src/voice.rs` | `media-writer` | MediaRecorder | platform encoders | covered |
| Play back audio | none | `audio::load(..).play()` | `HTMLAudioElement` | `AVAudioPlayer` on Apple; per-platform arms elsewhere | covered |

## Clipboard, share, files

| Capability | Needed by | Framework API | Status |
| --- | --- | --- | --- |
| Copy text | share-link cards (already on the framework) | `clipboard::set_text` | covered |
| Share sheet | none | `share::share(ShareContent)` | covered |
| Pick / save files | avatar editor, CSV export (already on the framework) | `file-picker`, `file-export`, `files` | covered |

## Gaps

These are known limits of the framework today. None of them requires an
app to call `web-sys`.

| Gap | Effect | Proposed fix |
| --- | --- | --- |
| Web `storage` keys always carry the namespace prefix | An app can't adopt a `localStorage` key that was written without the SDK, so a move onto the SDK resets saved preferences once (see Storage above). | None proposed. A one-time reset is acceptable, and an unprefixed escape hatch would bring back the collisions the namespace exists to prevent. |
| `code_editor` on native is compile-checked only | Soft wrap and highlighting have not been tested on iOS, macOS or Android. | Run the device checklist in `crates/sdk/client/codeblock/README.md`. |
