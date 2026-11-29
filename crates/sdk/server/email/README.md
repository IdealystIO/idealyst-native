# `email` — transactional email SDK (server tier)

Send email with a pluggable provider, and render the message body from an
**idealyst template** — the same primitives and `ui!` your app uses, rendered
to email-safe HTML with no browser and no WASM ("SSG for emails").

```rust
use email::{Email, Mailbox};

#[server]
async fn welcome(addr: String) -> Result<(), ServerError> {
    email::send(
        Email::to(addr)
            .subject("Welcome!")
            .template(|| WelcomeEmail(&WelcomeEmailProps { name: "Sam".into() })),
    )
    .await
    .map_err(ServerError::failed)?;
    Ok(())
}
```

`.template(...)` renders the component through
[`backend-email`](../../../backend/email): styles are inlined on every node,
theme tokens are resolved to literal values (email clients have no CSS
variables), and interaction / `@media` overlays are dropped. It also derives a
`text/plain` alternative and, if the template set a page-metadata title, the
subject.

## Surface

- **`Email`** — the message + a fluent builder: `Email::to(addr)`, then
  `.from` / `.cc` / `.bcc` / `.reply_to` / `.subject` / `.header(name, value)`,
  and a body via `.html(str)` / `.text(str)` or `.template(|| Component())` /
  `.template_with(setup, || …)`.
- **`Mailbox`** — one address, optionally named. `From<&str>` / `From<String>`
  / `From<(name, addr)>`; `encoded()` renders `Name <addr>`.
- **`send(Email)`** — validates (recipient present, sender resolvable, a body
  part exists) and dispatches through the configured provider.
- **`configure(provider)`** installs the process-wide provider;
  **`configure_from_env()`** reads `IDEALYST_EMAIL_PROVIDER` /
  `IDEALYST_EMAIL_FROM`. For the file-based, connection-profile surface use
  [`idealyst-config`](../config)'s `configure_all()`.
- **`EmailProvider`** trait — implement your own delivery. A provider must
  pass every `Email::headers` entry through.
- Re-exports the rendering surface (`render_email` / `RenderedEmail` /
  `EmailBackend`) from `backend-email`.

## Extra headers

`.header(name, value)` adds a message header, passed through by every
provider. The one bulk senders need is RFC 8058 one-click unsubscribe (Gmail
and Yahoo require it):

```rust
Email::to(addr)
    .subject("Your weekly digest")
    .header("List-Unsubscribe", "<https://app.dev/unsub?t=abc>, <mailto:unsub@app.dev>")
    .header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click")
    .template(|| Digest());
```

Headers keep the order they were added in, and adding a name twice sends two
lines. `email::send` refuses the message (`EmailError::Invalid`) when a header
breaks a rule, so nothing malformed reaches the provider:

- **No header injection.** A name is printable ASCII without `:` (no spaces,
  CR or LF); a value is printable ASCII and spaces (no CR, LF, tab or
  non-ASCII — values are not RFC 2047-encoded). A CR or LF anywhere is refused,
  never passed through.
- **Lengths.** Name ≤ 126 characters, value ≤ 995, both together ≤ 996 (the
  RFC 5322 line limit; also SES's).
- **Headers the crate or provider sets are reserved**: `From`, `Sender`, `To`,
  `Cc`, `Bcc`, `Reply-To`, `Subject`, `Date`, `Message-ID`, `Return-Path`,
  `MIME-Version`, `Content-Type`, `Content-Transfer-Encoding`,
  `Content-Disposition` (any case; `email::RESERVED_HEADERS`). Use the builder
  method for the ones it has.

`Header::validate` / `Email::validate_headers` run the same check.
`MemoryProvider::sent()` keeps each message's headers; `email.header_value(name)`
looks one up case-insensitively.

## Providers (feature-gated)

| Feature   | Provider         | Delivery |
| --------- | ---------------- | -------- |
| `memory`  | `MemoryProvider` | In-process **capture** — records every send, never hits the network (default). The dev + test substrate: inspect `.sent()`, preview the HTML. |
| `ses`     | `SesProvider`    | AWS SESv2 (`SendEmail`, simple content; extra headers go in the message's `Headers` list, so no raw MIME is built). Credentials + region via the standard AWS provider chain; `SesProvider::from_aws(&SdkConfig)` takes a resolved config so [`idealyst-config`](../config) can share one AWS account with the `jobs` SDK's SQS. |

## Email-safe rendering

The template is rendered by a dedicated backend, not the web backend, because
email clients break the browser's assumptions:

- **Gmail strips `<style>`/`<head>` CSS** → every style is inline on its node.
- **No CSS custom properties** → theme tokens are resolved to literals at
  render time (never `var(--…)`).
- **No interaction, unreliable `@media`** → hover/press/focus, breakpoint, and
  container overlays are dropped; only the resolved base style ships.

The backend stays layout-neutral (`view`→`div`, `text`→`span`, `link`→`a`).
Email-safe, opinionated building blocks (centered column, sections, CTA button,
divider) live in [`idea-ui-mail`](../../../ui/idea-ui-mail), the same way
`idea-ui` is the opinion layer over the web backend.

## Server-tier only

`email` runs in the server binary. Apps depend on it as an **optional** dep
enabled by their `server` feature, so the wasm client never compiles it. See
[`examples/email-demo`](./examples/email-demo).

## Testing checklist

`cargo test -p email` runs the memory-provider suite (send/capture, validation,
mailbox encoding, template render + subject derivation, headers + injection
refusal). `cargo test -p email --features ses` adds the SES message builder's
tests (headers carried in order, none set when there are none) — no network.
`cargo test -p backend-email` covers the renderer (inline styles, token
resolution, overlay dropping, document wrapping).

| Provider  | Tests | Verification |
| --------- | ----- | ------------ |
| `memory`  | 🧪 unit (send/capture, validation, headers, template render) | ✅ host-verified; `crates/sdk/server/email/examples/email-demo` writes an HTML preview |
| `ses`     | 🧪 unit (the `Message` it builds: headers, body parts) | ⚠️ **no live AWS run** — the request shape is tested, delivery is not |

```sh
cargo test -p email
cargo test -p email --features ses
cargo run  -p email-demo -- you@example.com      # memory: renders + previews
```
