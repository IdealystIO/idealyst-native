//! AWS SESv2 provider (feature `ses`).
//!
//! Delivers through Amazon SES using the v2 `SendEmail` API with simple
//! content. Extra headers ([`Email::header`]) ride on the simple message's
//! `Headers` list (SESv2 `MessageHeader`), so no raw MIME is built; SES adds
//! them to the message it assembles. Credentials and
//! region come from the standard AWS provider chain (env vars, shared config,
//! IAM role) via [`aws_config`], so a deployment configures SES the same way
//! it configures any other AWS SDK.

use crate::{Email, EmailError, EmailId, EmailProvider, Mailbox};
use async_trait::async_trait;
use aws_sdk_sesv2::types::{Body, Content, Destination, EmailContent, Message, MessageHeader};
use aws_sdk_sesv2::Client;

/// An [`EmailProvider`] backed by AWS SESv2.
pub struct SesProvider {
    client: Client,
    default_from: Option<Mailbox>,
    /// Optional SES configuration set (for dedicated IP pools, event
    /// publishing, etc.). Applied to every send when present.
    configuration_set: Option<String>,
}

impl SesProvider {
    /// Build a provider from the ambient AWS environment (env vars / shared
    /// config / IAM role, resolved region).
    pub async fn from_env() -> Self {
        let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        Self::new(Client::new(&config))
    }

    /// Build a provider from an already-constructed SESv2 client (lets a
    /// caller customize region / credentials / retries).
    pub fn new(client: Client) -> Self {
        Self { client, default_from: None, configuration_set: None }
    }

    /// Build a provider from a resolved AWS [`SdkConfig`](aws_config::SdkConfig)
    /// — the shape `idealyst-config` produces from a `[connections.<name>]`
    /// AWS profile, so email and jobs can share one account.
    pub fn from_aws(config: &aws_config::SdkConfig) -> Self {
        Self::new(Client::new(config))
    }

    /// Set a default sender used for messages that omit `from`. SES requires
    /// this address to be a verified identity.
    pub fn with_default_from(mut self, from: impl Into<Mailbox>) -> Self {
        self.default_from = Some(from.into());
        self
    }

    /// Attach an SES configuration set to every send.
    pub fn with_configuration_set(mut self, name: impl Into<String>) -> Self {
        self.configuration_set = Some(name.into());
        self
    }
}

/// Encode a list of mailboxes into SES `Name <addr>` address strings.
fn encode_all(boxes: &[Mailbox]) -> Vec<String> {
    boxes.iter().map(Mailbox::encoded).collect()
}

/// A `Content` (SES's charset-tagged string) or a provider error.
fn content(data: &str) -> Result<Content, EmailError> {
    Content::builder()
        .data(data)
        .charset("UTF-8")
        .build()
        .map_err(EmailError::provider)
}

/// The SESv2 simple `Message` for `email`: subject, whichever body parts are
/// present, and the extra headers. A message with no extra headers leaves
/// `Headers` unset, so the request is the same as one built without header
/// support.
fn build_message(email: &Email) -> Result<Message, EmailError> {
    email.validate_headers()?;

    // Body: whichever parts are present. SES accepts html-only, text-only,
    // or both (a multipart/alternative message).
    let mut body = Body::builder();
    if let Some(html) = &email.html {
        body = body.html(content(html)?);
    }
    if let Some(text) = &email.text {
        body = body.text(content(text)?);
    }

    let headers = if email.headers.is_empty() {
        None
    } else {
        Some(
            email
                .headers
                .iter()
                .map(|h| {
                    MessageHeader::builder()
                        .name(&h.name)
                        .value(&h.value)
                        .build()
                        .map_err(EmailError::provider)
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
    };

    Ok(Message::builder()
        .subject(content(&email.subject)?)
        .body(body.build())
        .set_headers(headers)
        .build())
}

#[async_trait]
impl EmailProvider for SesProvider {
    async fn send(&self, email: &Email) -> Result<EmailId, EmailError> {
        // `from` is resolved by `crate::send` before dispatch.
        let from = email
            .from
            .as_ref()
            .ok_or_else(|| EmailError::Invalid("SES send without a sender".into()))?;

        let destination = Destination::builder()
            .set_to_addresses(Some(encode_all(&email.to)))
            .set_cc_addresses((!email.cc.is_empty()).then(|| encode_all(&email.cc)))
            .set_bcc_addresses((!email.bcc.is_empty()).then(|| encode_all(&email.bcc)))
            .build();

        let message = build_message(email)?;

        let reply_to = email.reply_to.as_ref().map(|m| vec![m.encoded()]);

        let result = self
            .client
            .send_email()
            .from_email_address(from.encoded())
            .destination(destination)
            .content(EmailContent::builder().simple(message).build())
            .set_reply_to_addresses(reply_to)
            .set_configuration_set_name(self.configuration_set.clone())
            .send()
            .await
            .map_err(EmailError::provider)?;

        Ok(EmailId(result.message_id().unwrap_or_default().to_string()))
    }

    fn default_from(&self) -> Option<Mailbox> {
        self.default_from.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ses_message_carries_headers_in_order() {
        let email = Email::to("sam@example.com")
            .from("no-reply@app.dev")
            .subject("Digest")
            .text("hi")
            .header("List-Unsubscribe", "<https://app.dev/unsub?t=abc>")
            .header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click");
        let message = build_message(&email).expect("valid message");
        let headers: Vec<(&str, &str)> =
            message.headers().iter().map(|h| (h.name(), h.value())).collect();
        assert_eq!(
            headers,
            [
                ("List-Unsubscribe", "<https://app.dev/unsub?t=abc>"),
                ("List-Unsubscribe-Post", "List-Unsubscribe=One-Click"),
            ]
        );
        assert_eq!(message.subject().unwrap().data(), "Digest");
        assert_eq!(message.body().unwrap().text().unwrap().data(), "hi");
    }

    #[test]
    fn ses_message_without_headers_leaves_headers_unset() {
        let email = Email::to("sam@example.com").subject("x").html("<p>x</p>");
        let message = build_message(&email).expect("valid message");
        assert!(message.headers.is_none());
        assert_eq!(message.body().unwrap().html().unwrap().data(), "<p>x</p>");
        assert!(message.body().unwrap().text().is_none());
    }

    #[test]
    fn ses_message_refuses_header_injection() {
        let email = Email::to("sam@example.com")
            .subject("x")
            .text("x")
            .header("X-Campaign", "spring\r\nBcc: victim@example.com");
        let err = build_message(&email).expect_err("CRLF in a value must be refused");
        assert!(matches!(err, EmailError::Invalid(_)), "got: {err:?}");
    }
}
