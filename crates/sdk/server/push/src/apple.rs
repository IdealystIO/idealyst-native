//! APNs: token-based (`.p8`) authentication over HTTP/2.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};

use crate::jwt::{pem_body, signed_jwt_with_header};
use crate::PushError;

/// Which APNs the device tokens belong to: a development build's tokens
/// (signed with the `development` `aps-environment`) work only against
/// the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApnsEnvironment {
    /// `api.push.apple.com`: App Store, TestFlight and ad-hoc builds.
    Production,
    /// `api.sandbox.push.apple.com`: builds signed for development.
    Sandbox,
}

impl ApnsEnvironment {
    pub(crate) fn base(self) -> &'static str {
        match self {
            ApnsEnvironment::Production => "https://api.push.apple.com",
            ApnsEnvironment::Sandbox => "https://api.sandbox.push.apple.com",
        }
    }
}

/// An APNs authentication key: the `.p8` file from the Apple Developer
/// account (Keys → Apple Push Notifications service), its key id, and the
/// team id. One key serves every app of the team.
pub struct ApnsKey {
    pkcs8: Vec<u8>,
    key_id: String,
    team_id: String,
    /// The provider token and when it was made: APNs rejects a token older
    /// than an hour and refreshes more often than every 20 minutes.
    token: Mutex<Option<(String, SystemTime)>>,
}

impl std::fmt::Debug for ApnsKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApnsKey").field("key_id", &self.key_id).field("team_id", &self.team_id).finish_non_exhaustive()
    }
}

/// How long a provider token is reused: inside APNs's hour, outside its
/// 20-minute refresh floor.
const TOKEN_REUSE: Duration = Duration::from_secs(50 * 60);

impl ApnsKey {
    /// The key from the `.p8` file's contents.
    pub fn from_p8(p8: &str, key_id: impl Into<String>, team_id: impl Into<String>) -> Result<Self, PushError> {
        let pkcs8 = pem_body(p8)?;
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &SystemRandom::new())
            .map_err(|e| PushError::Config(format!("APNs key rejected: {e}")))?;
        Ok(Self { pkcs8, key_id: key_id.into(), team_id: team_id.into(), token: Mutex::new(None) })
    }

    /// The provider token (`authorization: bearer …`), reused while fresh.
    pub(crate) fn token(&self, now: SystemTime) -> Result<String, PushError> {
        let mut cached = self.token.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((token, made)) = &*cached {
            if now.duration_since(*made).map(|age| age < TOKEN_REUSE).unwrap_or(false) {
                return Ok(token.clone());
            }
        }
        let rng = SystemRandom::new();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &self.pkcs8, &rng)
            .map_err(|e| PushError::Config(format!("APNs key rejected: {e}")))?;
        let iat = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let token = signed_jwt_with_header(
            serde_json::json!({ "alg": "ES256", "kid": self.key_id }),
            &serde_json::json!({ "iss": self.team_id, "iat": iat }),
            |input| {
                pair.sign(&rng, input).map(|s| s.as_ref().to_vec()).map_err(|_| PushError::Config("APNs signing failed".into()))
            },
        )?;
        *cached = Some((token.clone(), now));
        Ok(token)
    }
}

/// An APNs answer other than 200 as an error: `reason` is the JSON body's.
pub(crate) fn error(status: u16, body: &str) -> PushError {
    let reason = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["reason"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.to_string());
    match (status, reason.as_str()) {
        // The token is no longer active for the topic.
        (410, _) | (400, "Unregistered") => PushError::Gone,
        // Also what a sandbox token sent to production (or the reverse)
        // answers: keep the token, check the environment.
        (400, "BadDeviceToken") | (400, "DeviceTokenNotForTopic") => PushError::InvalidToken(reason),
        (413, _) | (_, "PayloadTooLarge") => PushError::TooLarge,
        _ => PushError::Rejected { status, reason },
    }
}

/// A device token as APNs's path wants it: hex, no spaces or brackets
/// (`<a1b2 …>` is how an `NSData` prints).
pub(crate) fn device_path(token: &str) -> Result<String, PushError> {
    let hex: String = token.chars().filter(|c| !matches!(c, ' ' | '<' | '>')).collect();
    if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(PushError::InvalidToken("an APNs device token is hex".into()));
    }
    Ok(hex.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jwt::b64_decode;
    use ring::signature::{KeyPair, UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};

    fn p8() -> (String, Vec<u8>) {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, doc.as_ref(), &SystemRandom::new()).unwrap();
        use base64::Engine;
        let body = base64::engine::general_purpose::STANDARD.encode(doc.as_ref());
        (format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n"), pair.public_key().as_ref().to_vec())
    }

    #[test]
    fn the_provider_token_is_an_es256_jwt_with_kid_iss_and_iat() {
        let (pem, public) = p8();
        let key = ApnsKey::from_p8(&pem, "ABC123DEFG", "TEAM456789").unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let token = key.token(now).unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(String::from_utf8(b64_decode(parts[0]).unwrap()).unwrap(), r#"{"alg":"ES256","kid":"ABC123DEFG"}"#);
        assert_eq!(String::from_utf8(b64_decode(parts[1]).unwrap()).unwrap(), r#"{"iat":1700000000,"iss":"TEAM456789"}"#);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &b64_decode(parts[2]).unwrap())
            .unwrap();
    }

    /// APNs answers TooManyProviderTokenUpdates to a token remade within 20
    /// minutes, and ExpiredProviderToken to one over an hour old.
    #[test]
    fn the_provider_token_is_reused_for_fifty_minutes() {
        let (pem, _) = p8();
        let key = ApnsKey::from_p8(&pem, "K", "T").unwrap();
        let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let first = key.token(t0).unwrap();
        assert_eq!(key.token(t0 + Duration::from_secs(49 * 60)).unwrap(), first);
        assert_ne!(key.token(t0 + Duration::from_secs(51 * 60)).unwrap(), first);
    }

    #[test]
    fn errors_map_by_status_and_reason() {
        assert_eq!(error(410, r#"{"reason":"Unregistered","timestamp":1}"#), PushError::Gone);
        assert_eq!(error(400, r#"{"reason":"BadDeviceToken"}"#), PushError::InvalidToken("BadDeviceToken".into()));
        assert_eq!(error(413, r#"{"reason":"PayloadTooLarge"}"#), PushError::TooLarge);
        assert_eq!(
            error(403, r#"{"reason":"InvalidProviderToken"}"#),
            PushError::Rejected { status: 403, reason: "InvalidProviderToken".into() }
        );
    }

    #[test]
    fn device_tokens_are_bare_lowercase_hex() {
        assert_eq!(device_path("<A1B2 c3d4>").unwrap(), "a1b2c3d4");
        assert!(device_path("not-hex").is_err());
    }
}
