//! Server-tier remote push: send a notification to a device that gave your
//! server its push token.
//!
//! The client half is the `notifications` SDK: `push_token()` on the device
//! returns a token, the app sends it to your server, and the server sends
//! it a [`PushMessage`] through a [`Pusher`] holding the credentials of
//! each platform's push service. The message arrives as a notification the
//! client SDK shows the way it shows a local one — same id, payload and
//! buttons — so the user's tap, button or dismissal reaches the app's
//! `on_response` handlers as a local notification's does.
//!
//! ```ignore
//! use push::{ApnsEnvironment, ApnsKey, Device, FcmAccount, PushMessage, Pusher, VapidKey};
//!
//! let pusher = Pusher::new()
//!     .web(VapidKey::from_private_key(&env("VAPID_PRIVATE_KEY"))?, "mailto:ops@example.com")
//!     .apple(ApnsKey::from_p8(&p8, "KEY_ID", "TEAM_ID")?, "com.example.app", ApnsEnvironment::Production)
//!     .android(FcmAccount::from_json(&service_account_json)?);
//!
//! // The token the client sent, under the platform it came from.
//! let device = Device::Web(subscription_json);
//! match pusher.send(&device, &PushMessage::new("Sam", "Lunch?").id("chat-sam").with("chat", "sam")).await {
//!     Err(push::PushError::Gone) => forget(device), // the app no longer holds it
//!     other => other?,
//! }
//! ```
//!
//! # Per platform
//!
//! - **Web** ([`Device::Web`]): Web Push (RFC 8030) to the subscription's
//!   endpoint, the payload encrypted to its keys (RFC 8291, `aes128gcm`),
//!   signed with the app's [`VapidKey`] (RFC 8292). The client's service
//!   worker shows it.
//! - **Apple** ([`Device::Apple`]): APNs over HTTP/2 with an [`ApnsKey`]
//!   (`.p8`). The system shows it; `apns-collapse-id` is the id, which
//!   UserNotifications uses as the notification's identifier, so a
//!   response reports it. Buttons come from a category the app registered
//!   on the device (`notifications::register_push_actions`); an image
//!   needs a notification service extension and is left out.
//! - **Android** ([`Device::Android`]): FCM HTTP v1 with a service
//!   [`FcmAccount`], as a data message: the client's `notifications-fcm`
//!   crate's messaging service builds the notification, so its taps go
//!   where a local one's do.
//!
//! [`PushError::Gone`] means the device no longer holds the token (the app
//! was uninstalled, or the subscription dropped): stop sending to it.

mod android;
mod apple;
mod jwt;
mod message;
mod web;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub use android::FcmAccount;
pub use apple::{ApnsEnvironment, ApnsKey};
pub use message::{Device, Priority, PushAction, PushMessage, DEFAULT_TTL};
pub use web::VapidKey;

/// Why a send failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PushError {
    /// The device no longer holds this token — the app was removed, the
    /// user revoked the permission, or the subscription expired. Delete it.
    #[error("the device no longer holds this push token")]
    Gone,
    /// The token isn't one this platform's service accepts (malformed, for
    /// another app, or an APNs token for the other environment).
    #[error("invalid push token: {0}")]
    InvalidToken(String),
    /// The message is over the platform's 4 KB payload limit.
    #[error("push payload too large")]
    TooLarge,
    /// No credentials for the device's platform, or unusable ones.
    #[error("push configuration: {0}")]
    Config(String),
    /// The push service refused the send.
    #[error("push service answered {status}: {reason}")]
    Rejected {
        /// The HTTP status.
        status: u16,
        /// The service's reason.
        reason: String,
    },
    /// The push service could not be reached.
    #[error("push transport: {0}")]
    Transport(String),
}

/// Sends [`PushMessage`]s to devices, holding each platform's credentials.
/// Cheap to clone; clones share the HTTP connections and cached tokens.
#[derive(Clone, Default)]
pub struct Pusher {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    http: reqwest::Client,
    web: Option<(VapidKey, String)>,
    apple: Option<AppleConfig>,
    android: Option<FcmAccount>,
    /// FCM's API root; a test points it at a local server.
    fcm_base: Option<String>,
}

struct AppleConfig {
    key: ApnsKey,
    topic: String,
    base: String,
}

impl std::fmt::Debug for Pusher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pusher")
            .field("web", &self.inner.web.as_ref().map(|(k, s)| (k.public_key(), s)))
            .field("apple", &self.inner.apple.as_ref().map(|a| (&a.topic, &a.base)))
            .field("android", &self.inner.android)
            .finish()
    }
}

impl Pusher {
    /// A pusher with no platform configured yet.
    pub fn new() -> Self {
        Self::default()
    }

    fn edit(mut self, f: impl FnOnce(&mut Inner)) -> Self {
        let inner = Arc::get_mut(&mut self.inner).expect("configured before it is cloned");
        f(inner);
        self
    }

    /// Web push, signed with `key`. `subject` is a `mailto:` or `https:`
    /// contact the push service can reach you at (RFC 8292).
    pub fn web(self, key: VapidKey, subject: impl Into<String>) -> Self {
        let subject = subject.into();
        self.edit(|i| i.web = Some((key, subject)))
    }

    /// APNs for the app with bundle id `topic`.
    pub fn apple(self, key: ApnsKey, topic: impl Into<String>, environment: ApnsEnvironment) -> Self {
        let topic = topic.into();
        self.edit(|i| i.apple = Some(AppleConfig { key, topic, base: environment.base().to_string() }))
    }

    /// FCM for the account's Firebase project.
    pub fn android(self, account: FcmAccount) -> Self {
        self.edit(|i| i.android = Some(account))
    }

    /// Send `message` to `device`.
    pub async fn send(&self, device: &Device, message: &PushMessage) -> Result<(), PushError> {
        match device {
            Device::Web(subscription) => self.send_web(subscription, message).await,
            Device::Apple(token) => self.send_apple(token, message).await,
            Device::Android(token) => self.send_android(token, message).await,
        }
    }

    async fn send_web(&self, subscription: &str, message: &PushMessage) -> Result<(), PushError> {
        let (key, subject) =
            self.inner.web.as_ref().ok_or_else(|| PushError::Config("no web push key (Pusher::web)".into()))?;
        let payload = message.client_payload().to_string();
        let req = web::request(key, subject, subscription, payload.as_bytes())?;
        let urgency = match message.priority {
            Priority::Low => "low",
            Priority::Default => "normal",
            Priority::High | Priority::Urgent => "high",
        };
        let res = self
            .inner
            .http
            .post(&req.endpoint)
            .header("authorization", req.authorization)
            .header("content-encoding", "aes128gcm")
            .header("content-type", "application/octet-stream")
            .header("ttl", message.ttl.as_secs().to_string())
            .header("urgency", urgency)
            .body(req.body)
            .send()
            .await
            .map_err(transport)?;
        let status = res.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body = res.text().await.unwrap_or_default();
        Err(match status {
            404 | 410 => PushError::Gone,
            413 => PushError::TooLarge,
            _ => PushError::Rejected { status, reason: body },
        })
    }

    async fn send_apple(&self, token: &str, message: &PushMessage) -> Result<(), PushError> {
        let apple = self.inner.apple.as_ref().ok_or_else(|| PushError::Config("no APNs key (Pusher::apple)".into()))?;
        let body = message.apns_payload().to_string();
        if body.len() > 4096 {
            return Err(PushError::TooLarge);
        }
        let now = SystemTime::now();
        let expiration = now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default() + message.ttl;
        let mut req = self
            .inner
            .http
            .post(format!("{}/3/device/{}", apple.base, apple::device_path(token)?))
            .header("authorization", format!("bearer {}", apple.key.token(now)?))
            .header("apns-topic", &apple.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", if message.priority == Priority::Low { "5" } else { "10" })
            .header("apns-expiration", expiration.as_secs().to_string())
            .header("content-type", "application/json");
        if let Some(id) = &message.id {
            // At most 64 bytes; UserNotifications makes it the request's
            // identifier, which a response reports as the id.
            if id.len() > 64 {
                return Err(PushError::Config("an APNs notification id is at most 64 bytes".into()));
            }
            req = req.header("apns-collapse-id", id);
        }
        let res = req.body(body).send().await.map_err(transport)?;
        let status = res.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        Err(apple::error(status, &res.text().await.unwrap_or_default()))
    }

    async fn send_android(&self, token: &str, message: &PushMessage) -> Result<(), PushError> {
        let account =
            self.inner.android.as_ref().ok_or_else(|| PushError::Config("no FCM account (Pusher::android)".into()))?;
        let payload = message.client_payload().to_string();
        // FCM's limit on a message's data.
        if payload.len() > 4000 {
            return Err(PushError::TooLarge);
        }
        let mut android = serde_json::json!({
            "priority": if matches!(message.priority, Priority::High | Priority::Urgent) { "HIGH" } else { "NORMAL" },
            "ttl": format!("{}s", message.ttl.as_secs()),
        });
        if let Some(id) = &message.id {
            android["collapse_key"] = serde_json::json!(id);
        }
        let body = serde_json::json!({
            "message": { "token": token, "data": { "idealyst": payload }, "android": android }
        });
        let base = self.inner.fcm_base.as_deref().unwrap_or("https://fcm.googleapis.com");
        let res = self
            .inner
            .http
            .post(format!("{base}/v1/projects/{}/messages:send", account.project_id))
            .bearer_auth(self.fcm_access_token(account).await?)
            .json(&body)
            .send()
            .await
            .map_err(transport)?;
        let status = res.status().as_u16();
        if status == 200 {
            return Ok(());
        }
        Err(android::error(status, &res.text().await.unwrap_or_default()))
    }

    async fn fcm_access_token(&self, account: &FcmAccount) -> Result<String, PushError> {
        let now = SystemTime::now();
        if let Some(token) = account.cached(now) {
            return Ok(token);
        }
        let assertion = account.assertion(now)?;
        let res = self
            .inner
            .http
            .post(&account.token_uri)
            .form(&[("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", &assertion)])
            .send()
            .await
            .map_err(transport)?;
        let status = res.status().as_u16();
        let text = res.text().await.unwrap_or_default();
        if status != 200 {
            return Err(PushError::Config(format!("service account token refused ({status}): {text}")));
        }
        let token: android::AccessToken =
            serde_json::from_str(&text).map_err(|e| PushError::Config(format!("token answer: {e}")))?;
        account.store(token.access_token.clone(), now + Duration::from_secs(token.expires_in));
        Ok(token.access_token)
    }
}

fn transport(e: reqwest::Error) -> PushError {
    PushError::Transport(e.to_string())
}

#[cfg(test)]
mod tests;
