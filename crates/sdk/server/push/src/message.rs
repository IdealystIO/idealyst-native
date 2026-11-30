//! What a push says, and where it goes.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Map, Value};

/// A device's push registration: the client's `notifications::push_token()`
/// under the platform it came from. The token string is the client's as-is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    /// A web-push `PushSubscription` as JSON.
    Web(String),
    /// An APNs device token (hex), from iOS or macOS.
    Apple(String),
    /// An FCM registration token, from Android.
    Android(String),
}

/// How insistently the notification arrives. Mirrors the client SDK's
/// `Priority`, mapped the same way on each platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    /// Quiet: no banner where the platform allows it.
    Low,
    /// The platform's normal alert.
    #[default]
    Default,
    /// Delivered promptly, as a heads-up where the platform has one.
    High,
    /// Breaks through focus modes where allowed; stays until acted on (web).
    Urgent,
}

impl Priority {
    fn as_str(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Default => "default",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }
}

/// A button on a pushed notification. Mirrors the client SDK's `Action`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushAction {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) opens_app: bool,
    pub(crate) destructive: bool,
    pub(crate) requires_unlock: bool,
    pub(crate) input: Option<(String, String)>,
}

impl PushAction {
    /// A button reported to `on_response` as `ResponseAction::Action(id)`.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            opens_app: true,
            destructive: false,
            requires_unlock: false,
            input: None,
        }
    }

    /// Whether pressing it brings the app up (default `true`).
    pub fn opens_app(mut self, opens: bool) -> Self {
        self.opens_app = opens;
        self
    }

    /// Show it as destructive where the platform styles that.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// Require the device to be unlocked first (Apple).
    pub fn requires_unlock(mut self) -> Self {
        self.requires_unlock = true;
        self
    }

    /// Give it a reply field; the text arrives as the response's `text`.
    pub fn text_input(mut self, button_title: impl Into<String>, placeholder: impl Into<String>) -> Self {
        self.input = Some((button_title.into(), placeholder.into()));
        self
    }
}

/// One push: what the notification shows, its id and payload.
///
/// Built like the client SDK's `Notification`, and shown by it the same
/// way: posting an id that is still shown replaces it (and alerts again
/// unless [`alert_once`](Self::alert_once)), and a response carries the id
/// and the [`with`](Self::with) payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushMessage {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) subtitle: Option<String>,
    pub(crate) data: BTreeMap<String, String>,
    pub(crate) actions: Vec<PushAction>,
    pub(crate) priority: Priority,
    pub(crate) silent: bool,
    pub(crate) image: Option<String>,
    pub(crate) group: Option<String>,
    pub(crate) alert_once: bool,
    pub(crate) ttl: Duration,
}

/// How long a push service keeps an undelivered message: FCM's own
/// default, applied to every platform so an offline device behaves alike.
pub const DEFAULT_TTL: Duration = Duration::from_secs(28 * 24 * 60 * 60);

impl PushMessage {
    /// A notification with a title and a body.
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id: None,
            title: title.into(),
            body: body.into(),
            subtitle: None,
            data: BTreeMap::new(),
            actions: Vec::new(),
            priority: Priority::Default,
            silent: false,
            image: None,
            group: None,
            alert_once: false,
            ttl: DEFAULT_TTL,
        }
    }

    /// The notification's id: a later push (or local post) with the same id
    /// replaces it, and responses report it. Without one, each push is its
    /// own notification.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// A line between the title and the body (the body's first line on
    /// platforms without one).
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Add a payload entry, handed back with every response.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.data.insert(key.into(), value.into());
        self
    }

    /// Add a button. Apple shows a push's buttons only from a set the app
    /// registered on the device beforehand (`notifications::
    /// register_push_actions` with the same list).
    pub fn action(mut self, action: PushAction) -> Self {
        self.actions.push(action);
        self
    }

    /// How insistently it arrives.
    pub fn priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    /// No sound.
    pub fn silent(mut self) -> Self {
        self.silent = true;
        self
    }

    /// An image URL shown with it (web and Android).
    pub fn image(mut self, url: impl Into<String>) -> Self {
        self.image = Some(url.into());
        self
    }

    /// Group it with others under this key (Apple's thread, Android's group).
    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// Replace a still-shown notification with this id without alerting
    /// again (web and Android; Apple alerts).
    pub fn alert_once(mut self) -> Self {
        self.alert_once = true;
        self
    }

    /// How long the push service keeps it for an offline device
    /// ([`DEFAULT_TTL`] unless set).
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// The payload the client SDK shows on web (the worker's `push` handler)
    /// and Android (its messaging service): `"idealyst": 1` marks it.
    pub(crate) fn client_payload(&self) -> Value {
        let mut m = Map::new();
        m.insert("idealyst".into(), json!(1));
        if let Some(id) = &self.id {
            m.insert("id".into(), json!(id));
        }
        m.insert("title".into(), json!(self.title));
        m.insert("body".into(), json!(self.body));
        if let Some(sub) = &self.subtitle {
            m.insert("subtitle".into(), json!(sub));
        }
        if !self.data.is_empty() {
            m.insert("data".into(), json!(self.data));
        }
        if !self.actions.is_empty() {
            let actions: Vec<Value> = self
                .actions
                .iter()
                .map(|a| {
                    let mut o = Map::new();
                    o.insert("id".into(), json!(a.id));
                    o.insert("title".into(), json!(a.title));
                    if !a.opens_app {
                        o.insert("opens_app".into(), json!(false));
                    }
                    if a.destructive {
                        o.insert("destructive".into(), json!(true));
                    }
                    if a.requires_unlock {
                        o.insert("requires_unlock".into(), json!(true));
                    }
                    if let Some((button, placeholder)) = &a.input {
                        o.insert("input".into(), json!({ "button": button, "placeholder": placeholder }));
                    }
                    Value::Object(o)
                })
                .collect();
            m.insert("actions".into(), Value::Array(actions));
        }
        if self.priority != Priority::Default {
            m.insert("priority".into(), json!(self.priority.as_str()));
        }
        if self.silent {
            m.insert("silent".into(), json!(true));
        }
        if let Some(image) = &self.image {
            m.insert("image".into(), json!(image));
        }
        if let Some(group) = &self.group {
            m.insert("group".into(), json!(group));
        }
        if self.alert_once {
            m.insert("alert_once".into(), json!(true));
        }
        Value::Object(m)
    }

    /// The APNs payload: `aps` for the system, the payload's entries beside
    /// it (the client reads them back from `userInfo`).
    pub(crate) fn apns_payload(&self) -> Value {
        let mut alert = Map::new();
        alert.insert("title".into(), json!(self.title));
        if let Some(sub) = &self.subtitle {
            alert.insert("subtitle".into(), json!(sub));
        }
        alert.insert("body".into(), json!(self.body));
        let mut aps = Map::new();
        aps.insert("alert".into(), Value::Object(alert));
        if !self.silent {
            aps.insert("sound".into(), json!("default"));
        }
        if let Some(group) = &self.group {
            aps.insert("thread-id".into(), json!(group));
        }
        aps.insert("category".into(), json!(category_id(&self.actions)));
        let level = match self.priority {
            Priority::Low => "passive",
            Priority::Default | Priority::High => "active",
            Priority::Urgent => "time-sensitive",
        };
        aps.insert("interruption-level".into(), json!(level));
        let mut root = Map::new();
        for (k, v) in &self.data {
            root.insert(k.clone(), json!(v));
        }
        root.insert("aps".into(), Value::Object(aps));
        Value::Object(root)
    }
}

/// The most buttons Apple shows; the client registers only these.
const APPLE_MAX_ACTIONS: usize = 4;

/// The id of the UserNotifications category that carries `actions` — the
/// one the client SDK registers for the same list (`category_id` in its
/// `src/apple.rs`): `idealyst.plain` without actions, else an FNV-1a hash
/// of every field that shapes the buttons, over the first four. The two
/// must agree byte for byte; both crates pin it with the same golden test.
pub(crate) fn category_id(actions: &[PushAction]) -> String {
    let actions = &actions[..actions.len().min(APPLE_MAX_ACTIONS)];
    if actions.is_empty() {
        return "idealyst.plain".to_string();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    for a in actions {
        eat(a.id.as_bytes());
        eat(a.title.as_bytes());
        if let Some((button, placeholder)) = &a.input {
            eat(button.as_bytes());
            eat(placeholder.as_bytes());
        }
        eat(&[a.opens_app as u8, a.destructive as u8, a.requires_unlock as u8, a.input.is_some() as u8]);
    }
    format!("idealyst.{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat() -> PushMessage {
        PushMessage::new("Sam", "Lunch?")
            .id("chat-sam")
            .subtitle("Team")
            .with("chat", "sam")
            .action(PushAction::new("reply", "Reply").text_input("Send", "Message"))
            .action(PushAction::new("mute", "Mute").opens_app(false).destructive())
            .priority(Priority::Urgent)
            .group("chats")
    }

    /// The client SDK's worker test shows this same fixture
    /// (`notifications/tests/web_worker.rs`), so a change to the payload
    /// shape fails on both sides.
    #[test]
    fn the_client_payload_carries_every_field_the_client_shows() {
        let fixture: Value = serde_json::from_str(include_str!("../tests/fixtures/chat-push.json")).unwrap();
        assert_eq!(chat().client_payload(), fixture);
        assert_eq!(
            PushMessage::new("t", "b").client_payload().to_string(),
            r#"{"body":"b","idealyst":1,"title":"t"}"#,
            "defaults are left out"
        );
    }

    #[test]
    fn the_apns_payload_maps_onto_aps_with_the_data_beside_it() {
        assert_eq!(
            chat().apns_payload().to_string(),
            r#"{"aps":{"alert":{"body":"Lunch?","subtitle":"Team","title":"Sam"},"category":"idealyst.30fa9ac4574190f9","interruption-level":"time-sensitive","sound":"default","thread-id":"chats"},"chat":"sam"}"#
        );
        let quiet = PushMessage::new("t", "b").silent().priority(Priority::Low).apns_payload();
        assert_eq!(quiet["aps"]["category"], "idealyst.plain", "dismissals are reported without actions too");
        assert_eq!(quiet["aps"]["interruption-level"], "passive");
        assert!(quiet["aps"].get("sound").is_none());
    }

    /// Golden values shared with the client SDK's `category_id` test
    /// (`notifications/src/apple.rs`): a push's buttons show on Apple only
    /// when both crates hash an action list alike.
    #[test]
    fn category_ids_match_the_client_sdk() {
        let reply = PushAction::new("reply", "Reply").text_input("Send", "Message");
        let mute = PushAction::new("mute", "Mute").opens_app(false).destructive();
        assert_eq!(category_id(&[]), "idealyst.plain");
        assert_eq!(category_id(&[reply.clone()]), "idealyst.980c117f8506c57f");
        assert_eq!(category_id(&[reply, mute]), "idealyst.30fa9ac4574190f9");
    }

    #[test]
    fn only_the_first_four_actions_shape_the_category() {
        let a = |i: usize| PushAction::new(format!("a{i}"), format!("A{i}"));
        let four: Vec<_> = (0..4).map(a).collect();
        let five: Vec<_> = (0..5).map(a).collect();
        assert_eq!(category_id(&four), category_id(&five));
    }
}
