//! Server-tier transactional-email SDK. See `Cargo.toml` for the pitch.
//!
//! Compose a message — from raw strings or an idealyst template — and hand it
//! to the configured provider:
//!
//! ```ignore
//! use email::{Email, Mailbox};
//!
//! // ----- configure once at startup -----
//! email::configure(
//!     email::SesProvider::from_env().await.with_default_from("no-reply@app.dev"),
//! );
//!
//! // ----- send from anywhere server-side -----
//! email::send(
//!     Email::to("sam@example.com")
//!         .subject("Welcome!")
//!         .template(|| WelcomeEmail(WelcomeEmailProps { name: "Sam".into() })),
//! )
//! .await?;
//! ```
//!
//! # Shape
//!
//! - [`EmailProvider`] is the delivery abstraction; [`MemoryProvider`] is the
//!   in-process capture default (dev + tests). The SES provider is
//!   feature-gated (`ses`).
//! - [`Email`] is the message + a fluent builder. [`Email::template`] renders
//!   an idealyst component to email-safe HTML via `backend-email` (styles
//!   inlined, theme tokens resolved to literals) — no WASM.
//! - [`send`] validates + dispatches through the configured provider;
//!   [`configure`] / [`configure_from_env`] install it.

mod config;
mod error;
mod model;
mod provider;

pub use config::{configure, configure_from_env, configured_provider, send};
pub use error::EmailError;
pub use model::{
    Email, EmailId, Header, Mailbox, MAX_HEADER_LINE_LEN, MAX_HEADER_NAME_LEN, MAX_HEADER_VALUE_LEN,
    RESERVED_HEADERS,
};
pub use provider::EmailProvider;

// Re-export the rendering surface so `email::render(...)` works without a
// separate `backend-email` dependency in app code. The render entries live
// in `backend_email::newcore`; this re-export keeps `email::render_email` as
// the stable author path regardless of where the backend hosts them.
pub use backend_email::newcore::{render_email, render_email_with};
pub use backend_email::{EmailBackend, RenderedEmail};

#[cfg(feature = "memory")]
mod memory;
#[cfg(feature = "memory")]
pub use memory::MemoryProvider;

#[cfg(feature = "ses")]
mod ses;
#[cfg(feature = "ses")]
pub use ses::SesProvider;

#[cfg(test)]
mod tests {
    use super::*;

    // `configure` installs a PROCESS-GLOBAL provider, and `send` reads it, so
    // tests that touch the global must not run concurrently. Hold this lock
    // for the whole test body (poison-tolerant — a panicking test shouldn't
    // wedge the rest). `#[tokio::test]` uses a current-thread runtime, so
    // holding the guard across `.await` is fine.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn mailbox_encodes_named_and_bare() {
        assert_eq!(Mailbox::new("a@b.com").encoded(), "a@b.com");
        assert_eq!(Mailbox::named("Sam Doe", "sam@b.com").encoded(), "Sam Doe <sam@b.com>");
        assert_eq!(Mailbox::from(("Sam", "sam@b.com")).encoded(), "Sam <sam@b.com>");
    }

    #[tokio::test]
    async fn send_captures_via_memory_provider() {
        let _g = serial();
        let provider = MemoryProvider::new().with_default_from("no-reply@app.dev");
        configure(provider.clone());

        let id = send(
            Email::to("sam@example.com")
                .subject("Hello")
                .html("<div>Hi</div>")
                .text("Hi"),
        )
        .await
        .expect("send ok");

        assert_eq!(id.0, "mem-1");
        let sent = provider.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].to[0].address, "sam@example.com");
        assert_eq!(sent[0].subject, "Hello");
        // `from` was filled from the provider default.
        assert_eq!(sent[0].from.as_ref().unwrap().address, "no-reply@app.dev");
    }

    #[tokio::test]
    async fn send_rejects_message_without_body() {
        let _g = serial();
        configure(MemoryProvider::new().with_default_from("no-reply@app.dev"));
        let err = send(Email::to("sam@example.com").subject("Empty"))
            .await
            .expect_err("no body must fail");
        assert!(matches!(err, EmailError::Invalid(_)), "got: {err:?}");
    }

    #[tokio::test]
    async fn send_rejects_message_without_resolvable_sender() {
        let _g = serial();
        // A provider with no default_from + a message with no `from`.
        configure(MemoryProvider::new());
        let err = send(Email::to("sam@example.com").subject("x").text("x"))
            .await
            .expect_err("no sender must fail");
        assert!(matches!(err, EmailError::Invalid(_)), "got: {err:?}");
    }

    #[tokio::test]
    async fn template_renders_html_and_derives_subject() {
        let _g = serial();
        use runtime_core::{text, view};
        configure(MemoryProvider::new().with_default_from("no-reply@app.dev"));

        // A template with no explicit subject; body from the idealyst tree.
        let email = Email::to("sam@example.com")
            .template(|| view(vec![text("Welcome aboard").into()]).into());

        // HTML rendered inline, plaintext derived.
        assert!(email.html.as_ref().unwrap().contains("Welcome aboard"));
        assert!(email.html.as_ref().unwrap().starts_with("<!DOCTYPE html"));
        assert_eq!(email.text.as_deref(), Some("Welcome aboard"));

        send(email).await.expect("send ok");
    }

    #[tokio::test]
    async fn explicit_subject_survives_template() {
        let _g = serial();
        use runtime_core::{text, view};
        configure(MemoryProvider::new().with_default_from("no-reply@app.dev"));
        let email = Email::to("sam@example.com")
            .subject("Explicit")
            .template(|| view(vec![text("body").into()]).into());
        assert_eq!(email.subject, "Explicit");
    }

    #[test]
    fn header_builder_keeps_headers_in_order() {
        let email = Email::to("sam@example.com")
            .header("List-Unsubscribe", "<mailto:unsub@app.dev>")
            .header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click")
            .header("X-Tag", "a")
            .header("X-Tag", "b");
        assert_eq!(
            email.headers,
            [
                Header::new("List-Unsubscribe", "<mailto:unsub@app.dev>"),
                Header::new("List-Unsubscribe-Post", "List-Unsubscribe=One-Click"),
                Header::new("X-Tag", "a"),
                Header::new("X-Tag", "b"),
            ]
        );
        assert_eq!(email.header_value("list-unsubscribe-post"), Some("List-Unsubscribe=One-Click"));
        assert_eq!(email.header_value("X-Tag"), Some("a"));
        assert!(email.validate_headers().is_ok());
    }

    #[test]
    fn header_injection_is_refused() {
        for (name, value) in [
            ("X-Campaign", "spring\r\nBcc: victim@example.com"),
            ("X-Campaign", "spring\nBcc: victim@example.com"),
            ("X-Campaign", "spring\rx"),
            ("X-Campaign\r\nBcc", "victim@example.com"),
            ("X-Campaign\n", "x"),
            ("X Campaign", "x"),
            ("X-Campaign:", "x"),
            ("", "x"),
            ("X-Campaign", "tab\there"),
            ("X-Campaign", "caf\u{e9}"),
        ] {
            let err = Header::new(name, value).validate().expect_err(&format!("{name:?}: {value:?}"));
            assert!(matches!(err, EmailError::Invalid(_)), "got: {err:?}");
        }
    }

    #[test]
    fn header_length_limits() {
        assert!(Header::new("X".repeat(126), "v").validate().is_ok());
        assert!(Header::new("X".repeat(127), "v").validate().is_err());
        assert!(Header::new("X", "v".repeat(995)).validate().is_ok());
        assert!(Header::new("X", "v".repeat(996)).validate().is_err());
        assert!(Header::new("XX", "v".repeat(995)).validate().is_err());
    }

    #[test]
    fn reserved_headers_are_refused_in_any_case() {
        for name in ["From", "to", "CC", "Bcc", "reply-to", "Subject", "content-type", "MIME-Version"] {
            assert!(Header::new(name, "x").validate().is_err(), "{name} must be refused");
        }
        assert!(Header::new("X-From", "x").validate().is_ok());
    }

    #[tokio::test]
    async fn memory_provider_captures_headers() {
        let _g = serial();
        let provider = MemoryProvider::new().with_default_from("no-reply@app.dev");
        configure(provider.clone());
        send(
            Email::to("sam@example.com")
                .subject("Digest")
                .text("hi")
                .header("List-Unsubscribe", "<https://app.dev/unsub?t=abc>")
                .header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click"),
        )
        .await
        .expect("send ok");
        let sent = provider.sent();
        assert_eq!(sent[0].header_value("List-Unsubscribe"), Some("<https://app.dev/unsub?t=abc>"));
        assert_eq!(sent[0].header_value("List-Unsubscribe-Post"), Some("List-Unsubscribe=One-Click"));
    }

    #[tokio::test]
    async fn send_refuses_injected_header() {
        let _g = serial();
        let provider = MemoryProvider::new().with_default_from("no-reply@app.dev");
        configure(provider.clone());
        let err = send(
            Email::to("sam@example.com")
                .subject("x")
                .text("x")
                .header("X-Campaign", "a\r\nBcc: victim@example.com"),
        )
        .await
        .expect_err("injected header must be refused");
        assert!(matches!(err, EmailError::Invalid(_)), "got: {err:?}");
        assert_eq!(provider.count(), 0, "nothing reaches the provider");
    }

    #[tokio::test]
    async fn send_refuses_reserved_header() {
        let _g = serial();
        configure(MemoryProvider::new().with_default_from("no-reply@app.dev"));
        let err = send(Email::to("sam@example.com").subject("x").text("x").header("Bcc", "x@y.z"))
            .await
            .expect_err("reserved header must be refused");
        assert!(matches!(err, EmailError::Invalid(_)), "got: {err:?}");
    }
}
