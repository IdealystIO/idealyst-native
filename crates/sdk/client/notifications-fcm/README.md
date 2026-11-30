# `notifications-fcm`

Android remote push for the [`notifications`](../notifications) SDK, through Firebase Cloud Messaging (FCM). With this crate in the app:

- `notifications::push_token()` returns the device's FCM registration token on Android;
- a push the [`push`](../../server/push) server crate sends to that token (`Device::Android`) shows like a local notification. Its tap, buttons, reply and dismissal reach `on_response` with its id and payload, and a push and a local post with the same id replace each other.

It has no Rust API: it carries Android build input. It's a crate of its own so an app that only posts local notifications doesn't ship Firebase. On other platforms it adds nothing.

## Setup

1. Create a Firebase project, add an Android app with your bundle id, and download its `google-services.json`.
2. Depend on the crate:

   ```toml
   [dependencies]
   notifications = { … }
   notifications-fcm = { … }
   ```

3. Copy four values from `google-services.json` into the app's `Cargo.toml`. They are what Google's Gradle plugin would generate; Firebase reads them when the app's process starts, including when Firebase starts it to deliver a push.

   ```toml
   [package.metadata.idealyst.app.android.strings]
   google_app_id = "1:1234567890:android:abc123"   # client[].client_info.mobilesdk_app_id
   gcm_defaultSenderId = "1234567890"              # project_info.project_number
   google_api_key = "AIza…"                        # client[].api_key[].current_key
   project_id = "my-app-1234"                      # project_info.project_id
   ```

4. On the server, give `push::Pusher::android` the project's service-account key (Firebase console → Project settings → Service accounts).

The device needs Google Play services: an emulator needs a "Google Play" or "Google APIs" system image.

## What it adds

| | |
| --- | --- |
| Maven | `com.google.firebase:firebase-messaging` and its closure, resolved from Google's Maven by the run tool. Each library's own manifest entries (`FirebaseInitProvider`, `ComponentDiscoveryService` with every library's registrar, the Play services receiver) are merged into the app's. |
| Kotlin | `RustFcm.token` (what `push_token()` calls) and `IdealystMessagingService`, which posts a push through the notifications shim's `RustNotifications.showPush`. |
| Manifest | The messaging service, filtered to `com.google.firebase.MESSAGING_EVENT`. |
| Resources | The four configuration strings, empty until the app sets them. |

## How a push arrives

The `push` crate sends a **data message**: `data.idealyst` is the same JSON payload the web worker shows. FCM hands it to `IdealystMessagingService.onMessageReceived` on a background thread, even when the app isn't running, and the service posts it through the same builder as a local post:

- the channel for its priority, or the silent one; an existing channel keeps the name the app's labels gave it;
- its buttons, with a reply field;
- its group and subtitle;
- its image, downloaded from the URL;
- `alert_once`.

A data message isn't shown by the system on its own, so every push takes this path, whether the app is in the foreground, in the background, or not running.

A data message with no `idealyst` entry belongs to the app and is left alone.

## Errors from `push_token()`

| | |
| --- | --- |
| `NotAuthorized` | The notification permission isn't granted. |
| `NotSupported` | The app doesn't depend on this crate. |
| `Backend("…Firebase isn't configured…")` | `google_app_id` is empty: step 3 is missing. |
| `Backend(…)` | Firebase's own error, e.g. `SERVICE_NOT_AVAILABLE` without Play services or a network, or `AUTHENTICATION_FAILED`. |

## Testing

- [x] `cargo test -p notifications`: the Kotlin `intTag` port is pinned to the Rust `int_tag` by a shared golden value.
- [x] `cargo test -p run-android`: two libraries declaring one component merge their children, as Firebase's discovery service needs.
- [x] The SDK gallery's APK builds with it. Inside: one `ComponentDiscoveryService` carrying every library's registrar (messaging's included), `FirebaseInitProvider` under the app's authority, the Play services receiver, `IdealystMessagingService` on `MESSAGING_EVENT`, the four strings, and `RustFcm` / `FirebaseMessaging` / `Tasks` in the dex.
- [ ] On a device with a Firebase project: `push_token()` returns a token; a push from `push`'s `send` example shows with its buttons in the foreground, the background and with the app killed; its tap reports `Open` with the payload; a reply reports its text.
