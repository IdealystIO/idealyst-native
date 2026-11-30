# `push` — remote push sender (server tier)

Send a notification to a device that gave your server its push token. This is the server half of the [`notifications`](../../client/notifications) client SDK:

1. The app calls `notifications::push_token()` and sends the token to your server.
2. The server sends that device a `PushMessage` through a `Pusher`, which holds the credentials of each platform's push service.
3. The device shows the push the way it shows a local notification. A tap, button or dismissal reaches the app's `on_response` handlers with the message's id and payload.

```rust
use push::{Device, PushAction, PushError, PushMessage, Pusher, VapidKey};

let pusher = Pusher::new()
    .web(VapidKey::from_private_key(&std::env::var("VAPID_PRIVATE_KEY")?)?, "mailto:ops@example.com");

let message = PushMessage::new("Sam", "Lunch at noon?")
    .id("chat-sam")                     // a later push with this id replaces it
    .with("chat", "sam")                // payload, handed back with every response
    .action(PushAction::new("reply", "Reply").text_input("Send", "Message"))
    .action(PushAction::new("mute", "Mute").opens_app(false).destructive());

match pusher.send(&Device::Web(subscription_json), &message).await {
    Ok(()) => {}
    Err(PushError::Gone) => forget_device(),   // the browser dropped the subscription
    Err(e) => return Err(e.into()),
}
```

Server-tier only: depend on it as an optional dependency enabled by your app's `server` feature, so the wasm client never compiles it. Build one `Pusher` at startup and share it (clones share the HTTP connections and cached auth tokens).

## The surface

- **`Pusher::new()`** and one setter per platform you send to. A send to a platform with no credentials is `PushError::Config`.
  - `.web(VapidKey, subject)`: `subject` is a `mailto:` or `https:` contact for the push service.
  - `.apple(ApnsKey, topic, ApnsEnvironment)`: `topic` is the app's bundle id; `Sandbox` for development-signed builds, `Production` for TestFlight and the App Store.
  - `.android(FcmAccount)`.
- **`pusher.send(&Device, &PushMessage)`**. `Device` is the client's token under the platform it came from: `Device::Web(json)`, `Device::Apple(hex)`, `Device::Android(token)`. The client doesn't label its token, so store the platform beside it.
- **`PushMessage::new(title, body)`** and its setters, which mirror the client's `Notification`:
  - `.id(...)`, `.subtitle(...)`, `.with(k, v)`, `.action(PushAction)`;
  - `.priority(Priority)`: `Low`, `Default`, `High`, `Urgent`;
  - `.silent()`, `.image(url)`, `.group(...)`, `.alert_once()`;
  - `.ttl(Duration)`: how long the service keeps it for an offline device (`DEFAULT_TTL`, 28 days).
- **`PushAction::new(id, title)`** with `.opens_app(bool)`, `.destructive()`, `.requires_unlock()`, `.text_input(button, placeholder)`.
- **Credentials:**
  - `VapidKey::from_private_key(base64url)` (the raw 32-byte key most generators print), `VapidKey::generate()`, `.public_key()` (the client's `PushConfig::web_key`), `.private_key()`.
  - `ApnsKey::from_p8(contents, key_id, team_id)`: the `.p8` from Apple Developer → Keys (Apple Push Notifications service). One key serves every app of the team.
  - `FcmAccount::from_json(contents)`: the service-account key file from the Firebase console (Project settings → Service accounts).

## Errors

| `PushError` | Means | Do |
| --- | --- | --- |
| `Gone` | The device no longer holds this token: uninstalled, permission revoked, subscription expired (web 404/410, APNs 410 `Unregistered`, FCM `UNREGISTERED`). | Delete the token. |
| `InvalidToken(why)` | Malformed, for another app, or an APNs token for the other environment (`BadDeviceToken`). | Check the environment before deleting. |
| `TooLarge` | Over the platform's 4 KB payload limit. | Send less; fetch the rest when the app opens. |
| `Config(why)` | No or unusable credentials for that platform. | Fix the configuration. |
| `Rejected { status, reason }` | The service refused for another reason (expired auth, rate limit…). | Log it; `reason` is the service's. |
| `Transport(why)` | The service could not be reached. | Retry later. |

## Per platform

| | Protocol | What arrives on the device |
| --- | --- | --- |
| **Web** | Web Push ([RFC 8030](https://www.rfc-editor.org/rfc/rfc8030)) to the subscription's endpoint. The payload is encrypted to the subscription's keys (`aes128gcm`, [RFC 8291](https://www.rfc-editor.org/rfc/rfc8291)) and the request is signed with the VAPID key ([RFC 8292](https://www.rfc-editor.org/rfc/rfc8292)). `TTL` and `Urgency` follow the message. | The client's service worker shows the JSON payload marked `"idealyst": 1` as `notify` does through the worker. |
| **Apple** | APNs over HTTP/2, `apns-push-type: alert`, with a provider token signed by the `.p8` key (reused for 50 minutes: APNs rejects tokens older than an hour and refreshes within 20). `apns-collapse-id` is the id (at most 64 bytes). | The system shows `aps.alert`. The collapse id is the notification's identifier, the payload entries sit beside `aps`, and `aps.category` names the button set the app registered with `notifications::register_push_actions` (the same hash on both sides). Images and `alert_once` aren't supported. |
| **Android** | FCM HTTP v1 as a data message (`data.idealyst` = the client payload), with an OAuth token from the service account (cached until a minute before it expires). The id is the `collapse_key`. | The [`notifications-fcm`](../../client/notifications-fcm) crate's messaging service posts it through the notifications shim like a local post, whether or not the app is running. |

The client payload's shape is pinned by `tests/fixtures/chat-push.json`. This crate's test and the client's service-worker test both use that file, so a change on either side fails a test.

## Setup

- **Web:** generate a key pair once and keep the private half secret and stable. Every subscription is bound to the public half, so changing the key orphans every existing subscription.

  ```sh
  cargo run -p push --example send -- --generate
  ```

- **Apple:** create an APNs key in the Apple Developer account and give the app the `push` capability (see the client README). A development build's tokens only work with `ApnsEnvironment::Sandbox`.
- **Android:** create a Firebase project, set the app up as the [`notifications-fcm` README](../../client/notifications-fcm) says, and download a service-account key for the server.

## Trying it by hand

`examples/send.rs` sends one push to a token:

```sh
# web: the gallery's "Push token" button copies the token
VAPID_PRIVATE_KEY=… cargo run -p push --example send -- web "$(pbpaste)"        # plain
VAPID_PRIVATE_KEY=… cargo run -p push --example send -- web "$(pbpaste)" chat   # with buttons

# apple
APNS_P8=key.p8 APNS_KEY_ID=… APNS_TEAM_ID=… APNS_TOPIC=com.example.app APNS_SANDBOX=1 \
  cargo run -p push --example send -- apple <hex token>
```

## Testing

- [x] `cargo test -p push`:
  - payload mapping and the Apple category id, with golden values shared with the client;
  - the RFC 8291 example encrypted byte for byte;
  - VAPID, APNs and FCM JWTs verified against their keys;
  - APNs token reuse;
  - error mapping;
  - sends against a local server standing in for each service (the web body decrypted as a browser would, APNs headers and body, FCM's token exchange happening once).
- [x] Web push through FCM's web push service to Chrome engine browsers, by hand: shown, and its click reached `on_response`.
- [ ] Web push to Firefox (Mozilla autopush) and Safari (`web.push.apple.com`).
- [ ] APNs to a device and to the simulator.
- [ ] FCM to an Android device.
