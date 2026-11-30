//! Web Push: the payload encrypted to the subscription's keys (RFC 8291,
//! `aes128gcm`) and the request signed with the app's VAPID key (RFC 8292).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use p256::elliptic_curve::sec1::ToEncodedPoint;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde::Deserialize;

use crate::jwt::{b64, b64_decode, signed_jwt};
use crate::PushError;

/// The app's VAPID key pair. Its public half is what the client passes to
/// `PushConfig::web_key`; the browser's push service accepts only sends
/// signed with the private half.
pub struct VapidKey {
    private: [u8; 32],
    public: [u8; 65],
}

impl std::fmt::Debug for VapidKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VapidKey").field("public", &self.public_key()).finish_non_exhaustive()
    }
}

impl Clone for VapidKey {
    fn clone(&self) -> Self {
        Self { private: self.private, public: self.public }
    }
}

impl VapidKey {
    /// The key from its private half as base64url (the raw 32-byte scalar,
    /// as `web-push generate-vapid-keys` and most generators print it).
    pub fn from_private_key(private: &str) -> Result<Self, PushError> {
        let bytes = b64_decode(private).map_err(|_| PushError::Config("VAPID private key is not base64url".into()))?;
        let secret = p256::SecretKey::from_slice(&bytes)
            .map_err(|_| PushError::Config("VAPID private key is not a P-256 scalar".into()))?;
        Ok(Self::from_secret(&secret))
    }

    /// A new random key pair. Keep [`private_key`](Self::private_key)
    /// secret and stable: every subscription is bound to the public half.
    pub fn generate() -> Self {
        Self::from_secret(&random_secret())
    }

    fn from_secret(secret: &p256::SecretKey) -> Self {
        let mut private = [0u8; 32];
        private.copy_from_slice(&secret.to_bytes());
        let mut public = [0u8; 65];
        public.copy_from_slice(secret.public_key().to_encoded_point(false).as_bytes());
        Self { private, public }
    }

    /// The public half, base64url — the client's `PushConfig::web_key`.
    pub fn public_key(&self) -> String {
        b64(&self.public)
    }

    /// The private half, base64url — what [`from_private_key`](Self::from_private_key) reads.
    pub fn private_key(&self) -> String {
        b64(&self.private)
    }

    /// The `Authorization` header for a send to `endpoint`: a JWT for the
    /// push service's origin, signed ES256, with the public key beside it.
    fn authorization(&self, endpoint: &str, subject: &str, now: SystemTime) -> Result<String, PushError> {
        let audience = origin(endpoint).ok_or_else(|| PushError::InvalidToken("endpoint is not an https URL".into()))?;
        // At most 24 hours ahead (RFC 8292 §2); 12 leaves room for clock skew.
        let exp = now.duration_since(UNIX_EPOCH).unwrap_or_default() + Duration::from_secs(12 * 60 * 60);
        let claims = serde_json::json!({ "aud": audience, "exp": exp.as_secs(), "sub": subject });
        let rng = SystemRandom::new();
        let pair = EcdsaKeyPair::from_private_key_and_public_key(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            &self.private,
            &self.public,
            &rng,
        )
        .map_err(|e| PushError::Config(format!("VAPID key rejected: {e}")))?;
        let jwt = signed_jwt("ES256", &claims, |input| {
            pair.sign(&rng, input).map(|s| s.as_ref().to_vec()).map_err(|_| PushError::Config("VAPID signing failed".into()))
        })?;
        Ok(format!("vapid t={jwt}, k={}", self.public_key()))
    }
}

/// A random P-256 private key from the system RNG.
fn random_secret() -> p256::SecretKey {
    let rng = SystemRandom::new();
    loop {
        let mut bytes = [0u8; 32];
        rng.fill(&mut bytes).expect("the system RNG is available");
        // A 32-byte string is a valid scalar except for 0 and values ≥ n,
        // about 2^-32 of them: draw again.
        if let Ok(secret) = p256::SecretKey::from_slice(&bytes) {
            return secret;
        }
    }
}

/// `scheme://host[:port]` of an https endpoint (`http` too, for a local
/// test server).
fn origin(endpoint: &str) -> Option<String> {
    let (scheme, rest) = endpoint.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// The client's `PushSubscription` JSON.
#[derive(Deserialize)]
struct Subscription {
    endpoint: String,
    keys: SubscriptionKeys,
}

#[derive(Deserialize)]
struct SubscriptionKeys {
    p256dh: String,
    auth: String,
}

/// The parts of a send: where, and the encrypted body.
pub(crate) struct WebRequest {
    pub endpoint: String,
    pub authorization: String,
    pub body: Vec<u8>,
}

/// The whole request body may be at most 4096 bytes (RFC 8291 §4: one
/// record of the push service's maximum size).
const MAX_BODY: usize = 4096;

pub(crate) fn request(
    key: &VapidKey,
    subject: &str,
    subscription: &str,
    payload: &[u8],
) -> Result<WebRequest, PushError> {
    let sub: Subscription = serde_json::from_str(subscription)
        .map_err(|e| PushError::InvalidToken(format!("not a PushSubscription: {e}")))?;
    let ua_public = b64_decode(&sub.keys.p256dh).map_err(|_| PushError::InvalidToken("p256dh is not base64url".into()))?;
    let auth = b64_decode(&sub.keys.auth).map_err(|_| PushError::InvalidToken("auth is not base64url".into()))?;
    let mut salt = [0u8; 16];
    SystemRandom::new().fill(&mut salt).expect("the system RNG is available");
    let body = encrypt(&random_secret(), &ua_public, &auth, &salt, payload)?;
    if body.len() > MAX_BODY {
        return Err(PushError::TooLarge);
    }
    let authorization = key.authorization(&sub.endpoint, subject, SystemTime::now())?;
    Ok(WebRequest { endpoint: sub.endpoint, authorization, body })
}

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let mut ctx = hmac::Context::with_key(&key);
    for p in parts {
        ctx.update(p);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(ctx.sign().as_ref());
    out
}

/// The record size the body declares: its one record fits in it.
const RECORD_SIZE: u32 = 4096;

/// RFC 8291 §3.4: `plaintext` encrypted to the user agent's key
/// `ua_public` and `auth` secret from the sender key `as_secret`, as one
/// `aes128gcm` record with its header (RFC 8188 §2).
fn encrypt(
    as_secret: &p256::SecretKey,
    ua_public: &[u8],
    auth: &[u8],
    salt: &[u8; 16],
    plaintext: &[u8],
) -> Result<Vec<u8>, PushError> {
    let ua_key =
        p256::PublicKey::from_sec1_bytes(ua_public).map_err(|_| PushError::InvalidToken("p256dh is not a P-256 key".into()))?;
    let as_public = as_secret.public_key().to_encoded_point(false);
    let as_public = as_public.as_bytes();
    let shared = p256::ecdh::diffie_hellman(as_secret.to_nonzero_scalar(), ua_key.as_affine());
    let ecdh_secret = shared.raw_secret_bytes();

    // HKDF-SHA-256 written out: each expand here needs only one block.
    let prk_key = hmac_sha256(auth, &[ecdh_secret.as_slice()]);
    let ikm = hmac_sha256(&prk_key, &[b"WebPush: info\0", ua_public, as_public, &[1]]);
    let prk = hmac_sha256(salt, &[&ikm]);
    let cek = hmac_sha256(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]]);
    let nonce = hmac_sha256(&prk, &[b"Content-Encoding: nonce\0", &[1]]);

    // One record, so it is the last: the 0x02 delimiter, no padding.
    let mut record = Vec::with_capacity(plaintext.len() + 17);
    record.extend_from_slice(plaintext);
    record.push(2);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek[..16]).expect("16-byte key"));
    let nonce = Nonce::try_assume_unique_for_key(&nonce[..12]).expect("12-byte nonce");
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut record)
        .map_err(|_| PushError::Config("encryption failed".into()))?;

    let mut out = Vec::with_capacity(16 + 4 + 1 + as_public.len() + record.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    out.push(as_public.len() as u8);
    out.extend_from_slice(as_public);
    out.extend_from_slice(&record);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_FIXED};

    /// RFC 8291 Appendix A, end to end: the sender key and salt fixed, the
    /// body must come out byte for byte.
    #[test]
    fn encrypts_the_rfc_8291_example() {
        let as_secret = p256::SecretKey::from_slice(&b64_decode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").unwrap()).unwrap();
        let ua_public = b64_decode(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        )
        .unwrap();
        let auth = b64_decode("BTBZMqHH6r4Tts7J_aSIgg").unwrap();
        let salt: [u8; 16] = b64_decode("DGv6ra1nlYgDCS1FRnbzlw").unwrap().try_into().unwrap();
        let body = encrypt(&as_secret, &ua_public, &auth, &salt, b"When I grow up, I want to be a watermelon").unwrap();
        assert_eq!(
            b64(&body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn a_generated_key_reads_back_from_its_private_half() {
        let key = VapidKey::generate();
        let again = VapidKey::from_private_key(&key.private_key()).unwrap();
        assert_eq!(again.public_key(), key.public_key());
        assert_eq!(b64_decode(&key.public_key()).unwrap().len(), 65);
    }

    /// RFC 8292: `vapid t=<JWT for the endpoint's origin>, k=<public key>`,
    /// the JWT signed ES256 by that key.
    #[test]
    fn the_authorization_is_a_vapid_jwt_for_the_endpoint_origin() {
        let key = VapidKey::generate();
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let header = key.authorization("https://fcm.googleapis.com/fcm/send/abc?x=1", "mailto:ops@example.com", now).unwrap();
        let (t, k) = header.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
        assert_eq!(k, key.public_key());
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(String::from_utf8(b64_decode(parts[0]).unwrap()).unwrap(), r#"{"alg":"ES256","typ":"JWT"}"#);
        let claims: serde_json::Value = serde_json::from_slice(&b64_decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["sub"], "mailto:ops@example.com");
        assert_eq!(claims["exp"], 1_700_000_000 + 12 * 60 * 60);
        let signed = format!("{}.{}", parts[0], parts[1]);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, b64_decode(k).unwrap())
            .verify(signed.as_bytes(), &b64_decode(parts[2]).unwrap())
            .expect("signed by the key it names");
    }

    #[test]
    fn a_payload_over_the_record_limit_is_too_large() {
        let key = VapidKey::generate();
        let ua = VapidKey::generate();
        let sub = format!(
            r#"{{"endpoint":"https://push.example/x","keys":{{"p256dh":"{}","auth":"BTBZMqHH6r4Tts7J_aSIgg"}}}}"#,
            ua.public_key()
        );
        assert!(request(&key, "mailto:a@b.c", &sub, &[b'x'; 3900]).is_ok());
        assert!(matches!(request(&key, "mailto:a@b.c", &sub, &[b'x'; 4000]), Err(PushError::TooLarge)));
        assert!(matches!(request(&key, "mailto:a@b.c", "{}", b"x"), Err(PushError::InvalidToken(_))));
    }
}
