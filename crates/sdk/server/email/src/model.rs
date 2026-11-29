//! The email value types: [`Mailbox`], [`Email`], [`Header`], and the
//! send-result [`EmailId`].

use crate::EmailError;
use serde::{Deserialize, Serialize};

/// One email address, optionally with a display name. Renders as
/// `Name <addr@host>` when a name is present, else the bare address.
///
/// Construct from a string (`"a@b.com".into()`), a `(name, addr)` pair
/// (`("Sam", "sam@b.com").into()`), or the explicit [`Mailbox::new`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mailbox {
    pub address: String,
    pub name: Option<String>,
}

impl Mailbox {
    pub fn new(address: impl Into<String>) -> Self {
        Self { address: address.into(), name: None }
    }

    pub fn named(name: impl Into<String>, address: impl Into<String>) -> Self {
        Self { address: address.into(), name: Some(name.into()) }
    }

    /// RFC 5322 rendering: `Name <addr>` if named, else the bare address.
    pub fn encoded(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} <{}>", self.address),
            None => self.address.clone(),
        }
    }
}

impl From<&str> for Mailbox {
    fn from(s: &str) -> Self {
        Mailbox::new(s)
    }
}

impl From<String> for Mailbox {
    fn from(s: String) -> Self {
        Mailbox::new(s)
    }
}

impl From<(&str, &str)> for Mailbox {
    fn from((name, address): (&str, &str)) -> Self {
        Mailbox::named(name, address)
    }
}

/// A composed email message. Build it with the fluent methods; the `to`
/// recipient(s), a subject, and at least one body part (`html` or `text`) are
/// required to send. `from` may be omitted if the configured provider carries
/// a default sender.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Email {
    pub from: Option<Mailbox>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub reply_to: Option<Mailbox>,
    pub subject: String,
    /// The `text/html` part.
    pub html: Option<String>,
    /// The `text/plain` alternative part.
    pub text: Option<String>,
    /// Extra message headers, in the order they were added (e.g.
    /// `List-Unsubscribe`). See [`Email::header`] for the rules a header must
    /// meet; [`crate::send`] refuses a message that breaks them.
    #[serde(default)]
    pub headers: Vec<Header>,
}

/// One extra message header: a `name: value` line the provider adds to the
/// message as given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// Header names the crate or the provider writes itself. Setting one through
/// [`Email::header`] would duplicate or contradict it (two `From` lines, a
/// `Content-Type` that lies about the body), so it is refused. Compared
/// case-insensitively, as header names are (RFC 5322 §1.2.2).
pub const RESERVED_HEADERS: &[&str] = &[
    "From",
    "Sender",
    "To",
    "Cc",
    "Bcc",
    "Reply-To",
    "Subject",
    "Date",
    "Message-ID",
    "Return-Path",
    "MIME-Version",
    "Content-Type",
    "Content-Transfer-Encoding",
    "Content-Disposition",
];

/// Longest header name accepted (SESv2's `MessageHeader` limit).
pub const MAX_HEADER_NAME_LEN: usize = 126;
/// Longest header value accepted (SESv2's `MessageHeader` limit).
pub const MAX_HEADER_VALUE_LEN: usize = 995;
/// Longest `name` + `value` accepted together: RFC 5322 §2.1.1's 998-octet
/// line limit, less the `": "` separator.
pub const MAX_HEADER_LINE_LEN: usize = 996;

impl Header {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self { name: name.into(), value: value.into() }
    }

    /// Check this header against the rules on [`Email::header`]. Fails with
    /// [`EmailError::Invalid`] naming the header and the rule it breaks.
    pub fn validate(&self) -> Result<(), EmailError> {
        let name = &self.name;
        let invalid = |why: &str| Err(EmailError::Invalid(format!("header `{name}`: {why}")));
        if name.is_empty() {
            return Err(EmailError::Invalid("header with an empty name".into()));
        }
        // field-name = 1*(%d33-57 / %d59-126): printable ASCII, no colon,
        // no space. A CR or LF here would start a new header line.
        if !name.bytes().all(|b| (33..=126).contains(&b) && b != b':') {
            return invalid("the name may hold only printable ASCII other than `:` (no spaces, CR or LF)");
        }
        if name.len() > MAX_HEADER_NAME_LEN {
            return invalid("the name is longer than 126 characters");
        }
        if RESERVED_HEADERS.iter().any(|r| r.eq_ignore_ascii_case(name)) {
            return invalid("this header is set by the email crate or the provider, not by `Email::header`");
        }
        // Printable ASCII and space only. CR or LF would inject a header (or
        // end the header block and start the body); other control bytes and
        // non-ASCII would need RFC 2047 encoding, which the crate doesn't do.
        if !self.value.bytes().all(|b| (32..=126).contains(&b)) {
            return invalid("the value may hold only printable ASCII and spaces (no CR, LF, tab or non-ASCII)");
        }
        if self.value.len() > MAX_HEADER_VALUE_LEN {
            return invalid("the value is longer than 995 characters");
        }
        if name.len() + self.value.len() > MAX_HEADER_LINE_LEN {
            return invalid("name and value together are longer than 996 characters");
        }
        Ok(())
    }
}

impl Email {
    /// Start a message to one recipient. Add more with [`Email::to_also`].
    pub fn to(addr: impl Into<Mailbox>) -> Self {
        Email { to: vec![addr.into()], ..Default::default() }
    }

    /// Start a message with no recipients yet (add them with `to_also`).
    pub fn builder() -> Self {
        Email::default()
    }

    pub fn to_also(mut self, addr: impl Into<Mailbox>) -> Self {
        self.to.push(addr.into());
        self
    }

    pub fn from(mut self, addr: impl Into<Mailbox>) -> Self {
        self.from = Some(addr.into());
        self
    }

    pub fn cc(mut self, addr: impl Into<Mailbox>) -> Self {
        self.cc.push(addr.into());
        self
    }

    pub fn bcc(mut self, addr: impl Into<Mailbox>) -> Self {
        self.bcc.push(addr.into());
        self
    }

    pub fn reply_to(mut self, addr: impl Into<Mailbox>) -> Self {
        self.reply_to = Some(addr.into());
        self
    }

    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = subject.into();
        self
    }

    /// Set the `text/html` body from a raw string.
    pub fn html(mut self, html: impl Into<String>) -> Self {
        self.html = Some(html.into());
        self
    }

    /// Set the `text/plain` body from a raw string.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Add a message header, e.g. the RFC 8058 one-click unsubscribe pair
    /// that Gmail and Yahoo require of bulk senders:
    ///
    /// ```
    /// # use email::Email;
    /// let email = Email::to("sam@example.com")
    ///     .header("List-Unsubscribe", "<https://app.dev/unsub?t=abc>, <mailto:unsub@app.dev>")
    ///     .header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click");
    /// assert_eq!(email.headers.len(), 2);
    /// ```
    ///
    /// Headers keep the order they were added in; adding a name twice sends
    /// two lines. Every provider passes them through as given. [`crate::send`]
    /// refuses the message ([`EmailError::Invalid`]) when a header:
    ///
    /// - has a name outside printable ASCII or containing `:` (so no CR/LF —
    ///   a header can't smuggle in another one), or longer than 126 characters;
    /// - has a value outside printable ASCII and space (no CR, LF, tab or
    ///   non-ASCII; the crate doesn't RFC 2047-encode values), or longer than
    ///   995 characters, or longer than 996 with its name;
    /// - names one the crate or provider sets itself ([`RESERVED_HEADERS`]:
    ///   `From`, `To`, `Cc`, `Bcc`, `Reply-To`, `Subject`, `Content-Type`,
    ///   `MIME-Version`, …) — use the matching builder method instead.
    ///
    /// [`Header::validate`] checks one header the same way.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push(Header::new(name, value));
        self
    }

    /// The value of the first header named `name` (case-insensitive), if any.
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }

    /// Check every header against the rules on [`Email::header`].
    pub fn validate_headers(&self) -> Result<(), EmailError> {
        self.headers.iter().try_for_each(Header::validate)
    }

    /// Render an idealyst template into this email's `html` + `text` parts via
    /// [`backend_email`]. Styles are inlined and theme tokens resolved to
    /// literals — no WASM, no browser. If the template declares a page
    /// metadata title and no [`Email::subject`] was set yet, it becomes the
    /// subject.
    ///
    /// ```ignore
    /// Email::to(addr).template(|| Welcome(WelcomeProps { name }))
    /// ```
    pub fn template<F>(self, app: F) -> Self
    where
        F: FnOnce() -> runtime_core::Element,
    {
        self.template_with(|_| {}, app)
    }

    /// Like [`Email::template`] but runs `setup` against the email backend
    /// first — the hook to install theme tokens / app background for the
    /// render (e.g. your theme's `install`).
    pub fn template_with<S, F>(mut self, setup: S, app: F) -> Self
    where
        S: FnOnce(&mut backend_email::EmailBackend),
        F: FnOnce() -> runtime_core::Element,
    {
        let rendered = backend_email::newcore::render_email_with(setup, app);
        self.html = Some(rendered.html);
        self.text = Some(rendered.text);
        if self.subject.is_empty() {
            if let Some(subject) = rendered.subject {
                self.subject = subject;
            }
        }
        self
    }
}

/// A provider-assigned identifier for an accepted message (e.g. the SES
/// `MessageId`). Opaque; useful for logging / correlating delivery events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailId(pub String);

impl std::fmt::Display for EmailId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
