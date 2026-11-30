//! FCM HTTP v1, authorized by a Google service account.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde::Deserialize;

use crate::jwt::{pem_body, signed_jwt};
use crate::PushError;

/// The OAuth scope FCM sends need.
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";

/// A Firebase project's service account: the JSON key file from the
/// Firebase console (Project settings → Service accounts → Generate new
/// private key).
pub struct FcmAccount {
    pub(crate) project_id: String,
    client_email: String,
    pkcs8: Vec<u8>,
    pub(crate) token_uri: String,
    /// The OAuth access token and when it stops being usable.
    access: Mutex<Option<(String, SystemTime)>>,
}

impl std::fmt::Debug for FcmAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FcmAccount")
            .field("project_id", &self.project_id)
            .field("client_email", &self.client_email)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct KeyFile {
    project_id: String,
    client_email: String,
    private_key: String,
    #[serde(default = "default_token_uri")]
    token_uri: String,
}

fn default_token_uri() -> String {
    "https://oauth2.googleapis.com/token".to_string()
}

impl FcmAccount {
    /// The account from its JSON key file's contents.
    pub fn from_json(json: &str) -> Result<Self, PushError> {
        let file: KeyFile =
            serde_json::from_str(json).map_err(|e| PushError::Config(format!("service account JSON: {e}")))?;
        let pkcs8 = pem_body(&file.private_key)?;
        RsaKeyPair::from_pkcs8(&pkcs8).map_err(|e| PushError::Config(format!("service account key rejected: {e}")))?;
        Ok(Self {
            project_id: file.project_id,
            client_email: file.client_email,
            pkcs8,
            token_uri: file.token_uri,
            access: Mutex::new(None),
        })
    }

    /// The signed assertion exchanged for an access token (RFC 7523).
    pub(crate) fn assertion(&self, now: SystemTime) -> Result<String, PushError> {
        let iat = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let pair = RsaKeyPair::from_pkcs8(&self.pkcs8)
            .map_err(|e| PushError::Config(format!("service account key rejected: {e}")))?;
        let claims = serde_json::json!({
            "iss": self.client_email,
            "scope": SCOPE,
            "aud": self.token_uri,
            "iat": iat,
            "exp": iat + 3600,
        });
        signed_jwt("RS256", &claims, |input| {
            let mut sig = vec![0u8; pair.public().modulus_len()];
            pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), input, &mut sig)
                .map_err(|_| PushError::Config("service account signing failed".into()))?;
            Ok(sig)
        })
    }

    /// The cached access token, while it has a minute left.
    pub(crate) fn cached(&self, now: SystemTime) -> Option<String> {
        let cached = self.access.lock().unwrap_or_else(|e| e.into_inner());
        cached.as_ref().filter(|(_, until)| now + Duration::from_secs(60) < *until).map(|(t, _)| t.clone())
    }

    pub(crate) fn store(&self, token: String, until: SystemTime) {
        *self.access.lock().unwrap_or_else(|e| e.into_inner()) = Some((token, until));
    }
}

/// The token endpoint's answer.
#[derive(Deserialize)]
pub(crate) struct AccessToken {
    pub access_token: String,
    pub expires_in: u64,
}

/// An FCM answer other than 200 as an error. The v1 API names the cause in
/// `error.details[].errorCode` (`UNREGISTERED` for a token the app no
/// longer holds) and `error.status`.
pub(crate) fn error(status: u16, body: &str) -> PushError {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let code = v["error"]["details"]
        .as_array()
        .and_then(|d| d.iter().find_map(|e| e["errorCode"].as_str()))
        .or_else(|| v["error"]["status"].as_str())
        .unwrap_or("")
        .to_string();
    let message = v["error"]["message"].as_str().unwrap_or(body).to_string();
    match code.as_str() {
        "UNREGISTERED" => PushError::Gone,
        "INVALID_ARGUMENT" if message.contains("registration token") => PushError::InvalidToken(message),
        "SENDER_ID_MISMATCH" => PushError::InvalidToken(message),
        _ if status == 413 => PushError::TooLarge,
        _ => PushError::Rejected { status, reason: if code.is_empty() { message } else { format!("{code}: {message}") } },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A throwaway 2048-bit RSA key in PKCS#8, for tests only.
    pub(crate) const TEST_KEY: &str = include_str!("../tests/fixtures/test-rsa.pem");

    pub(crate) fn key_file(token_uri: &str) -> String {
        serde_json::json!({
            "type": "service_account",
            "project_id": "demo-app",
            "client_email": "push@demo-app.iam.gserviceaccount.com",
            "private_key": TEST_KEY,
            "token_uri": token_uri,
        })
        .to_string()
    }

    #[test]
    fn the_assertion_is_an_rs256_jwt_for_the_messaging_scope() {
        let account = FcmAccount::from_json(&key_file("https://oauth2.googleapis.com/token")).unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let jwt = account.assertion(now).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        let claims: serde_json::Value =
            serde_json::from_slice(&crate::jwt::b64_decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "push@demo-app.iam.gserviceaccount.com");
        assert_eq!(claims["scope"], SCOPE);
        assert_eq!(claims["aud"], "https://oauth2.googleapis.com/token");
        assert_eq!(claims["exp"], 1_700_003_600);
        let pair = RsaKeyPair::from_pkcs8(&account.pkcs8).unwrap();
        ring::signature::UnparsedPublicKey::new(&ring::signature::RSA_PKCS1_2048_8192_SHA256, pair.public().as_ref())
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &crate::jwt::b64_decode(parts[2]).unwrap())
            .unwrap();
    }

    #[test]
    fn errors_map_by_error_code() {
        let unregistered = r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND",
            "details":[{"@type":"type.googleapis.com/google.firebase.fcm.v1.FcmError","errorCode":"UNREGISTERED"}]}}"#;
        assert_eq!(error(404, unregistered), PushError::Gone);
        let bad = r#"{"error":{"code":400,"message":"The registration token is not a valid FCM registration token","status":"INVALID_ARGUMENT"}}"#;
        assert!(matches!(error(400, bad), PushError::InvalidToken(_)));
        assert!(matches!(error(401, "nope"), PushError::Rejected { status: 401, .. }));
    }
}
