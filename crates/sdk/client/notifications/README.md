# `notifications`

Cross-platform **local notifications and their responses**. Show a notification now or after a delay, with action buttons and a reply field. Update or cancel it by id, and hear what the user did with it. **Remote push** arrives the same way: `push_token()` gives your server the device's token, the [`push`](../../server/push) server crate sends to it, and the push shows and responds like a local notification. One author API covers every backend; the platforms differ in *mechanism*, not in the surface you call. What a platform does beyond the shared surface is reached through that platform's **hook**, which hands you its own notification object before it is posted.

Authorization goes through the [`permissions`](../permissions) crate (`Permission::Notifications`). `authorize()` is a thin convenience over `permissions::request(...)`.

```rust
use notifications::{authorize, notify, on_response, Action, Notification, Priority, ResponseAction};

// At boot, before the first screen mounts: hear every response,
// including the tap that launched the app.
let _responses = on_response(|r| match &r.action {
    ResponseAction::Open => open_chat(&r.data["chat"]),
    ResponseAction::Action(id) if id == "reply" => send_reply(&r.data["chat"], r.text.as_deref()),
    ResponseAction::Action(id) if id == "mute" => mute(&r.data["chat"]),
    _ => {}
});

# async fn demo() -> Result<(), notifications::NotifyError> {
if authorize().await.is_granted() {
    notify(
        Notification::new("Sam", "Lunch at noon?")
            .id("chat-sam")                 // re-post with the same id to replace it
            .with("chat", "sam")            // payload, handed back with every response
            .group("chats")
            .priority(Priority::High)
            .action(Action::new("reply", "Reply").text_input("Send", "Message"))
            .action(Action::new("mute", "Mute").opens_app(false).destructive()),
    )
    .await?;
}
# Ok(())
# }
```

## The surface

**Posting**

- `Notification::new(title, body)` and its setters:
  - `.subtitle(...)`;
  - `.id(...)`, a stable string for update and cancel. Re-posting an id replaces the notification and alerts again, like a new one;
  - `.alert_once()`, which instead replaces a still-shown notification with that id quietly (no banner, no sound), for progress or a running count. It alerts when none is shown, and applies to `notify` only: a scheduled one always alerts;
  - `.with(k, v)` / `.data(map)`, an opaque payload (keys starting with `idealyst.` are reserved);
  - `.action(Action)`, a button;
  - `.priority(Priority)`, one of `Low`, `Default`, `High`, `Urgent`;
  - `.sound(Sound)`, `Default` or `Silent`;
  - `.group(...)`, which stacks notifications together;
  - `.image(...)`, a local file path on native, a URL on web.
- `Action::new(id, title)` and its setters:
  - `.text_input(button, placeholder)`, a reply field;
  - `.opens_app(bool)`, default `true`;
  - `.destructive()`;
  - `.requires_unlock()`.
- `notify(n)` delivers now and `schedule(n, after)` delivers after a delay. Both return the `NotificationId` used.
- `cancel(&id)` / `cancel_all()` take back pending and delivered notifications.
- `authorize() -> PermissionStatus` asks for the permission. Gate posting on `.is_granted()`.

**Remote push** (see [Remote push](#remote-push))

- `configure_push(PushConfig::new().web_key(…))` installs what registering needs (web: the VAPID public key).
- `push_token()` returns the device's push token for your server: an APNs device token (hex), an FCM registration token (Android, with the [`notifications-fcm`](../notifications-fcm) crate), or a web-push `PushSubscription` as JSON.
- `register_push_actions(&[Action])` makes a push's buttons show on iOS and macOS (a no-op elsewhere).

**Responses**

- `on_response(|r: &NotificationResponse| …)` runs on the UI thread for every response. Dropping the returned guard unregisters the handler. A response carries:
  - `id`;
  - `action`: `Open` (a tap on the body), `Dismiss`, or `Action(action_id)`;
  - `text`, the reply;
  - `data`, the payload.
- Responses that arrive before any handler exists are held and handed to the first one. A handler registered at boot therefore receives the tap that cold-started the app.
- `init()` installs the platform listener and is called by `on_response` / `notify` / `schedule`. On iOS and macOS the launch tap only reaches the app if this happened before launch finished, so call `init()` or register the handler at boot.

**Words**

- `set_labels(Labels { … })` replaces the words the user sees in system settings: Android's channel names, one per priority plus one for silent notifications. They are English until replaced.

## Shared fields per platform

A field a platform can't show is dropped, never faked.

| Field | iOS / macOS | Android | Windows | Linux | Web |
| --- | --- | --- | --- | --- | --- |
| subtitle | `subtitle` | sub-text | a line of its own | folded into the body | folded into the body |
| actions | category actions (max 4) | `addAction` (max 3) | toast `<action>` (max 5) | `actions` | through the service worker: buttons on Chrome and Edge (max 2 on Chrome); others show the notification without them. Dropped on the page-level fallback. |
| reply field | `UNTextInputNotificationAction` | `RemoteInput` | toast `<input>` | KDE `inline-reply` (one) | dropped: the action shows as a plain button, reported without text |
| priority | interruption level: Low passive, Default/High active, Urgent time-sensitive | one channel per level (Low → low importance, High/Urgent → high importance, heads-up) | Low → no popup, High/Urgent → high priority | `urgency` hint 0/1/2 | Urgent → `requireInteraction` |
| replace (same id) | alerts again | alerts again | alerts again | the daemon updates it in place (whether it pops up again is the daemon's) | alerts again: each post gets a fresh tag, and the one shown for the id is closed after it (a same-tag post to an entry still in macOS Notification Center is silent, and closing that entry first holds back the new banner too) |
| `alert_once()` while one is shown | no sound, passive level, list only in the foreground | `setOnlyAlertOnce` | popup suppressed (the toast is still in the notification history) | `suppress-sound` | reuses the shown one's tag with `renotify: false` |
| silent | no sound set | the silent channel (normal importance whatever the priority, since sound belongs to the channel) | `<audio silent>` | `suppress-sound` | `silent` |
| group | `threadIdentifier` | `setGroup` | dropped | dropped | dropped |
| image | attachment (the OS moves the file into its store) | large icon + big picture | hero image | `image-path` | `image` (URL) |

## Responses per platform

| Platform | Tap / actions / reply | Dismiss | While the app is not running |
| --- | --- | --- | --- |
| iOS / macOS | `UNUserNotificationCenter` delegate | yes (categories carry `customDismissAction`) | launches or wakes the app; delivered once it boots |
| Android | a translucent activity (taps and opening actions), a receiver (background actions) | delete intent | queued in `SharedPreferences`, delivered on the next launch |
| Windows | toast `Activated` | `Dismissed` with `UserCanceled` | not delivered: an unpackaged app needs a COM activator; scheduled toasts have no events |
| Linux | `ActionInvoked` / `NotificationReplied` signals | `NotificationClosed` reason 2 | not delivered (signals reach running clients only) |
| Web | the worker's `notificationclick` (focuses an open tab, or opens the app, unless the action has `opens_app(false)`); the page-level fallback reports a body click only | the worker's `notificationclose`: closing it (its ✕, or clearing it from the notification center). Swiping a banner away on macOS only moves it into Notification Center, so it is not a dismissal. | the click opens the app, and the response waits in the worker's outbox until the opened page listens. Lost on the page-level fallback. |

Every response removes its notification, as iOS does on its own: Android cancels it after an action, Windows and Linux close it, and web closes it on click.

On web, notifications go through the app's service worker whenever one is active: the web build composes it from every dependency's handlers, this crate's `sw/notifications.js` included, and the page registers it at boot ([`docs/service-worker.md`](../../../../docs/service-worker.md)). Without an active worker (an insecure origin, or a post in the moment before the worker first activates, which waits up to 3 s), the page-level `new Notification` is used. Chrome for Android only has the worker path.

## Per-platform hooks

The hook setters exist only on their own target (`#[cfg]`-gated). Each receives the platform object after the shared fields are filled in and before posting:

| Target | Setter | Receives |
| --- | --- | --- |
| iOS / macOS / tvOS | `.apple(\|content: &AnyObject\| …)` | the `UNMutableNotificationContent` (objc2) |
| Android | `.android(\|env, builder\| …)` | the `Notification.Builder` (jni) |
| Windows | `.windows(\|doc: &XmlDocument\| …)` | the toast XML document |
| Linux | `.linux(\|hints\| …)` | the `Notify` hints map (zvariant values) |
| Web | `.web(\|options\| …)` | the `NotificationOptions` JSON object |

```rust
#[cfg(target_os = "android")]
let n = n.android(|env, builder| {
    env.call_method(builder, "setProgress", "(IIZ)Landroid/app/Notification$Builder;",
        &[100.into(), 40.into(), false.into()])?;
    Ok(())
});
```

## Per-platform mechanism

| Target | Post / schedule | Push token |
| --- | --- | --- |
| web (wasm32) | `registration.showNotification` through the app's service worker, else `new Notification(title, options)`; `cancel` closes both (`getNotifications`, and a page-wide map by id). `schedule` → `NotSupported`. **Runnable** (browser tests; the worker path also live in Chromium). | the worker registration's `PushSubscription` JSON, subscribed with `PushConfig::web_key`. **Verified** end to end against FCM's web push service (Chrome engine). |
| iOS / macOS / tvOS | `UNUserNotificationCenter`. Categories are registered on demand and awaited before the post (`getNotificationCategories` answers once the set is applied). `schedule` → `UNTimeIntervalNotificationTrigger`. Without an app bundle (a test binary) every call reports `Backend` instead of aborting. Run on macOS through the GPU host's probe; iOS not yet on a device. | `registerForRemoteNotifications`; the hex device token from the app delegate's callback. Needs the `push` capability. **Compile-checked only ⚠️** |
| Android | Kotlin shim (`runtime/kotlin/…/RustNotifications.kt`) + manifest fragment, both picked up by the run tool. `schedule` → `AlarmManager`; the alarm carries the built notification. It is exact with `SCHEDULE_EXACT_ALARM`, inexact otherwise, and lost on reboot. **Compile-checked only ⚠️** (Rust and Kotlin) | the FCM token, with the `notifications-fcm` crate (`NotSupported` without it). **Compile-checked only ⚠️** |
| Linux (desktop) | `org.freedesktop.Notifications` over the session D-Bus (`zbus`); re-posting an id replaces via `replaces_id`. `schedule` → `NotSupported`. | `NotSupported` |
| Windows | WinRT toasts; the id is the toast `Tag`. `schedule` → `ScheduledToastNotification`. Posting and scheduling **verified on a Windows 11 VM**; actions and responses compile-checked only ⚠️ | `NotSupported` (WNS needs a packaged app) |
| other native (incl. test host) | `notify`/`schedule` are no-op successes; nothing responds | `NotSupported` |

## Remote push

Push has two halves. This crate registers the device and shows what arrives. The [`push`](../../server/push) server crate sends.

1. **At boot,** install the config and, for iOS and macOS buttons, the action lists your server sends:

   ```rust
   notifications::configure_push(PushConfig::new().web_key("BMo_yo…")); // the VAPID *public* key
   notifications::register_push_actions(&[
       Action::new("reply", "Reply").text_input("Send", "Message"),
       Action::new("mute", "Mute").opens_app(false).destructive(),
   ]).await;
   ```

2. **Once the permission is granted,** read the token and hand it to your server along with the platform it came from. The server needs that platform to pick `push::Device::Web`, `Apple` or `Android`.

   ```rust
   if authorize().await.is_granted() {
       let token = notifications::push_token().await?;
       // Your own server function; `platform` says web, Apple or Android.
       register_device(platform, token.as_str().to_string()).await?;
   }
   ```

   Ask again at every launch: the token can change, and asking for an unchanged one is cheap.

3. **On the server,** send a `push::PushMessage` with the same shape as a `Notification` (title, body, id, payload, buttons, priority). On the device the push is shown like a local post, so a tap, button or dismissal reaches `on_response` with its id and payload. A later push or local post with the same id replaces it.

`push_token()` errors:

- `NotAuthorized`: the notification permission isn't granted.
- `NotSupported`: this platform can't register here. Causes: web without `web_key` or without an active service worker; Android without the `notifications-fcm` crate; Windows, Linux.
- `Backend`: the platform refused. On iOS that is usually a missing entitlement ("no valid aps-environment entitlement"). On Android, Firebase not configured or Play services missing. On web, a browser with push switched off: Brave, until "Use Google services for push messaging" is on, answers `AbortError: Registration failed - push service error`.

### Per platform

| | Registering (`push_token`) | Showing a push | Not available |
| --- | --- | --- | --- |
| **Web** | `pushManager.subscribe({ userVisibleOnly, applicationServerKey })` on the app's service worker. A subscription made with a different key is replaced, since a subscription is bound to its key. | `sw/notifications.js`'s `push` handler shows any payload marked `"idealyst": 1`, with the same options and replace rules as `notify` through the worker. Other pushes are left to the app's own worker handlers. | Reply field and group (as for a local post). Browsers allow only visible pushes. |
| **iOS / macOS** | `registerForRemoteNotifications`. The token arrives at the *application* delegate, which belongs to the host, so this crate adds the two callbacks to the delegate's class at runtime. Under the AppKit backend, which sets no delegate, a stand-in delegate holds them. A host delegate that implements the callbacks itself keeps them, and `push_token` reports a `Backend` error. | The system shows it. The `apns-collapse-id` becomes the notification's identifier (the response's `id`), the payload entries sit beside `aps` (the response's `data`), and buttons come from the category `register_push_actions` registered (same id hash on both sides). | Image (needs a notification service extension), `alert_once` (the push alerts again). |
| **Android** | The [`notifications-fcm`](../notifications-fcm) crate, which the app adds: Firebase's messaging library and its configuration strings. `RustFcm.token`, loaded through the app's class loader and asked on a thread of its own (Firebase refuses the main thread). | FCM data messages reach that crate's messaging service, even with the app not running. It posts them through `RustNotifications.showPush`: the same builder, channels and response intents as a local post, under the same int tag, so a push and a local post with one id replace each other. | Nothing beyond what a local post lacks. |
| **Windows, Linux** | No push service for an unpackaged app / a desktop session. `NotSupported`. | | |

### Build setup

- **Web:** generate a VAPID key pair once (`cargo run -p push --example send -- --generate`). The public half goes in `web_key`. The private half stays on the server.
- **iOS:** the app declares the `push` capability, which signs the `aps-environment` entitlement into device builds (`development`; exporting for distribution re-signs it as `production`). Simulator builds get it too, signed locally, so the simulator can register.

  ```toml
  [package.metadata.idealyst]
  capabilities = ["push"]
  ```

  Local notifications alone don't need it, and declaring it makes the provisioning profile carry the Push Notifications capability.
- **Android:** add the `notifications-fcm` crate and copy four values from `google-services.json` into `[package.metadata.idealyst.app.android.strings]` (see [its README](../notifications-fcm)). The device needs Google Play services.
- **macOS:** the entitlement is `com.apple.developer.aps-environment` and needs a provisioning profile. The build doesn't add it.

### Trying it by hand

The SDK gallery (`examples/sdk-gallery`) has a **Push token** button that copies the token. Build the web gallery with `GALLERY_VAPID_KEY=<public key>` and send from the `push` crate's example:

```sh
VAPID_PRIVATE_KEY=<private key> cargo run -p push --example send -- web "$(pbpaste)" chat
```

## Permissions

Declares the `notifications` capability in `[package.metadata.idealyst]`. The CLI injects the per-target requirement:

- **Android** → `android.permission.POST_NOTIFICATIONS` (runtime, API 33+), plus this crate's `NotificationOpenActivity` and `NotificationReceiver` (`manifest/application.xml`).
- **iOS / macOS** → no plist key; the runtime prompt is shown by `authorize()`. Links `UserNotifications`. On macOS the app must run as a `.app` whose bundle is code-signed (ad hoc is enough): UserNotifications ignores a process without a bundle id, and never registers a bundle whose Info.plist the signature doesn't seal (a binary carrying only the Rust linker's signature), so `authorize()` comes back `Undetermined` with no prompt and posts fail `NotAuthorized`. `idealyst run --macos` bundles and signs an app that uses this crate; a bundle you make yourself (a GPU-host binary) needs `codesign --force --sign - <App>.app` after it is laid out. `crates/gpu-backend/host/winit/examples/notify_probe.sh` shows the difference. `Priority::Urgent` (time-sensitive) needs the `com.apple.developer.usernotifications.time-sensitive` entitlement, declared by the app; without it the OS delivers the notification as active.
- **web** → no manifest entry; `authorize()` calls `Notification.requestPermission()`.

Remote push on iOS additionally needs the app's own `push` capability (see [Build setup](#build-setup)).

## Robot test controls

A test can't read the device's notification shade or tap it. A robot (dev) build logs what the app posted and lets the test act as the user. Register the controls once at boot (a no-op in release builds):

```rust
notifications::register_robot_controls();
```

| Function | Does |
|---|---|
| `notifications.log` | Returns, oldest first: every `notify` / `schedule` since launch (`{op, id, title, body, subtitle, data, actions, delay_ms, error}`, with `error` set when the post failed), every `cancel` / `cancel_all`, and every response the handlers received (`{op: "response", id, action: "open"\|"dismiss"\|"action", action_id, text, data}`). |
| `notifications.clear_log` | Empties the log. |
| `notifications.respond` | `{id, action?, text?, data?}`: delivers a response to the `on_response` handlers exactly as a real one is. `action` is `"open"` (the default), `"dismiss"`, or an action id. `data` defaults to the payload of the last post logged under `id`. |

```rust
app.test_id("ask").click();
app.call_function("notifications.respond", json!({ "id": "chat-sam", "action": "reply", "text": "yes" }));
assert_eq!(app.call_function("notifications.log", json!({}))[1]["op"], "response");
```

## Testing checklist

An unchecked **native** box means the code compiles for that target but isn't confirmed on real hardware yet.

**Automated**
- [x] `cargo test -p notifications`: builder, labels, the response queue (launch response held for the first handler), Apple category ids, the no-bundle guard and a refused post reading `NotAuthorized` (macOS), Linux hint/action mapping and signal handling (Linux), Windows toast XML and activation arguments (Windows), Android shim encodings (Android), robot log + respond.
- [x] `cargo build -p notifications --features catalog`: recipes compile.
- [x] `cargo test -p notifications --target wasm32-unknown-unknown` (through the workspace runner): `tests/web_notify.rs` (page-level path) and `tests/web_worker.rs` (the worker path: the real prelude and `sw/notifications.js` in a stand-in worker scope — show with actions and data, click, actions with and without `opens_app`, dismiss, a click with no tab open, cancel, and the push side: `push_token` subscribing with the key, replacing a subscription made for another key, `NotAuthorized` / `NotSupported`; a push shown like a post and its click reported, replace rules, only `"idealyst": 1` pushes shown). The pushed payload is the `push` crate's own fixture (`crates/sdk/server/push/tests/fixtures/chat-push.json`), which its test pins too.
- [x] Kotlin shim compiles against `android.jar` (API 36).

**Behavior**
- [ ] **Web**: through the worker, the buttons show (Chrome, Edge), a click focuses the tab and reports `Open` with the payload, a button reports its id, swiping it away reports `Dismiss`, and a click with every tab closed opens the app and reaches `on_response`; re-posting the same id replaces; `cancel` closes. Chrome for Android shows notifications at all.
- [x] **macOS, GPU host** (`notify_probe.sh`, 2026-12-11): the delegate is installed, a signed bundle gets the system prompt, an unsigned one is refused with no prompt.
- [ ] **iOS / macOS**: banner while in the foreground; action buttons and the reply field show on the first post; tap, button, reply and swipe-away each report once; the tap that launches a killed app reaches a boot-time handler.
- [ ] **Android**:
  - tap, opening action, background action, reply and swipe-away each report once;
  - a tap on a killed app is delivered after launch, and a background action on a killed app on the next launch;
  - the trampoline activity never shows;
  - `schedule` fires, and `cancel` / `cancel_all` remove the pending alarm.
- [ ] **Windows**: buttons and the reply field show; the reply text arrives; dismissing reports `Dismiss`.
- [ ] **Linux**: GNOME (buttons) and KDE (inline reply); an action is not followed by a `Dismiss`.
- [x] **Web push**: a token from the gallery's **Push token**, sent with `push`'s `send` example through FCM's web push service, shows; clicking it reports `Open` with the payload.
- [ ] **Web push** in Firefox (Mozilla's push service) and Safari (Apple's).
- [ ] **Android push**: see the [`notifications-fcm` checklist](../notifications-fcm/README.md#testing).
- [ ] **iOS push**: `push_token()` returns a token on a device and on the simulator with the `push` capability; an APNs push shows with its buttons; its tap reports the collapse id and payload; `xcrun simctl push` shows one in the simulator.
