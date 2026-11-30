//! Sends against a local HTTP server standing in for each push service:
//! what goes on the wire, and how answers map to errors.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use p256::elliptic_curve::sec1::ToEncodedPoint;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::*;
use crate::jwt::{b64, b64_decode};

#[derive(Debug, Clone)]
struct Seen {
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// A local HTTP/1.1 server answering each request with `answer(path)`,
/// recording what it was sent. Returns its base URL.
async fn serve(
    answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let log = log.clone();
            let answer = answer.clone();
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split(' ').nth(1).unwrap_or("").to_string();
                    let mut headers = HashMap::new();
                    loop {
                        let mut h = String::new();
                        stream.read_line(&mut h).await.unwrap();
                        let h = h.trim_end();
                        if h.is_empty() {
                            break;
                        }
                        let (k, v) = h.split_once(':').unwrap();
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                    }
                    let len: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
                    let mut body = vec![0u8; len];
                    stream.read_exact(&mut body).await.unwrap();
                    let (status, text) = answer(&path);
                    log.lock().unwrap().push(Seen { path, headers, body });
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{text}",
                        text.len()
                    );
                    stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            });
        }
    });
    (base, seen)
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let mut ctx = ring::hmac::Context::with_key(&key);
    for p in parts {
        ctx.update(p);
    }
    ctx.sign().as_ref().to_vec()
}

/// What the browser does with a push body (RFC 8291 §3.4, receiving side).
fn decrypt(ua_secret: &p256::SecretKey, auth: &[u8], body: &[u8]) -> Vec<u8> {
    let (salt, rest) = body.split_at(16);
    let idlen = rest[4] as usize;
    let as_public = &rest[5..5 + idlen];
    let mut record = rest[5 + idlen..].to_vec();
    let ua_public = ua_secret.public_key().to_encoded_point(false);
    let shared = p256::ecdh::diffie_hellman(
        ua_secret.to_nonzero_scalar(),
        p256::PublicKey::from_sec1_bytes(as_public).unwrap().as_affine(),
    );
    let prk_key = hmac(auth, &[shared.raw_secret_bytes().as_slice()]);
    let ikm = hmac(&prk_key, &[b"WebPush: info\0", ua_public.as_bytes(), as_public, &[1]]);
    let prk = hmac(salt, &[&ikm]);
    let cek = hmac(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]]);
    let nonce = hmac(&prk, &[b"Content-Encoding: nonce\0", &[1]]);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek[..16]).unwrap());
    let plain = key
        .open_in_place(Nonce::try_assume_unique_for_key(&nonce[..12]).unwrap(), Aad::empty(), &mut record)
        .unwrap();
    assert_eq!(plain.last(), Some(&2), "one record, marked last");
    plain[..plain.len() - 1].to_vec()
}

fn chat() -> PushMessage {
    PushMessage::new("Sam", "Lunch?").id("chat-sam").with("chat", "sam").priority(Priority::High)
}

/// A web push reaches the subscription's endpoint encrypted so that only
/// the browser holding its keys reads the client payload, with the VAPID
/// authorization and the headers RFC 8030 asks for.
#[tokio::test]
async fn a_web_push_is_encrypted_to_the_subscription_and_signed() {
    let (base, seen) = serve(|_| (201, String::new())).await;
    let ua = VapidKey::generate();
    let ua_secret = p256::SecretKey::from_slice(&b64_decode(&ua.private_key()).unwrap()).unwrap();
    let auth = [7u8; 16];
    let subscription = serde_json::json!({
        "endpoint": format!("{base}/push/abc"),
        "expirationTime": null,
        "keys": { "p256dh": ua.public_key(), "auth": b64(&auth) },
    })
    .to_string();
    let key = VapidKey::generate();
    let pusher = Pusher::new().web(key.clone(), "mailto:ops@example.com");

    pusher.send(&Device::Web(subscription), &chat()).await.unwrap();

    let seen = seen.lock().unwrap()[0].clone();
    assert_eq!(seen.path, "/push/abc");
    assert_eq!(seen.headers["content-encoding"], "aes128gcm");
    assert_eq!(seen.headers["ttl"], DEFAULT_TTL.as_secs().to_string());
    assert_eq!(seen.headers["urgency"], "high");
    assert!(seen.headers["authorization"].ends_with(&format!(", k={}", key.public_key())));
    let plain = decrypt(&ua_secret, &auth, &seen.body);
    assert_eq!(String::from_utf8(plain).unwrap(), chat().client_payload().to_string());
}

#[tokio::test]
async fn a_web_subscription_that_is_gone_says_so() {
    let (base, _) = serve(|_| (410, String::new())).await;
    let ua = VapidKey::generate();
    let subscription = format!(
        r#"{{"endpoint":"{base}/push/x","keys":{{"p256dh":"{}","auth":"BTBZMqHH6r4Tts7J_aSIgg"}}}}"#,
        ua.public_key()
    );
    let pusher = Pusher::new().web(VapidKey::generate(), "mailto:a@b.c");
    assert_eq!(pusher.send(&Device::Web(subscription), &chat()).await, Err(PushError::Gone));
}

fn apple_pusher(base: &str) -> Pusher {
    let doc = ring::signature::EcdsaKeyPair::generate_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        &ring::rand::SystemRandom::new(),
    )
    .unwrap();
    use base64::Engine;
    let p8 = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        base64::engine::general_purpose::STANDARD.encode(doc.as_ref())
    );
    let mut pusher =
        Pusher::new().apple(ApnsKey::from_p8(&p8, "KEY", "TEAM").unwrap(), "com.example.app", ApnsEnvironment::Sandbox);
    Arc::get_mut(&mut pusher.inner).unwrap().apple.as_mut().unwrap().base = base.to_string();
    pusher
}

/// APNs gets the aps payload at the device's path, with the topic, the
/// provider token and the id as the collapse id (the identifier a response
/// reports).
#[tokio::test]
async fn an_apns_push_carries_topic_token_and_collapse_id() {
    let (base, seen) = serve(|_| (200, String::new())).await;
    let pusher = apple_pusher(&base);
    pusher.send(&Device::Apple("<A1B2 C3D4>".into()), &chat()).await.unwrap();
    let seen = seen.lock().unwrap()[0].clone();
    assert_eq!(seen.path, "/3/device/a1b2c3d4");
    assert_eq!(seen.headers["apns-topic"], "com.example.app");
    assert_eq!(seen.headers["apns-push-type"], "alert");
    assert_eq!(seen.headers["apns-priority"], "10");
    assert_eq!(seen.headers["apns-collapse-id"], "chat-sam");
    assert!(seen.headers["authorization"].starts_with("bearer ey"));
    let body: serde_json::Value = serde_json::from_slice(&seen.body).unwrap();
    assert_eq!(body, chat().apns_payload());
}

#[tokio::test]
async fn an_unregistered_apns_token_is_gone() {
    let (base, _) = serve(|_| (410, r#"{"reason":"Unregistered","timestamp":1}"#.into())).await;
    assert_eq!(apple_pusher(&base).send(&Device::Apple("ab".into()), &chat()).await, Err(PushError::Gone));
}

/// FCM: the service account's assertion is exchanged for an access token
/// once, and each send is a data message carrying the client payload.
#[tokio::test]
async fn an_fcm_push_is_a_data_message_sent_with_a_cached_access_token() {
    let (base, seen) = serve(|path| match path {
        "/token" => (200, r#"{"access_token":"ya29.test","expires_in":3599,"token_type":"Bearer"}"#.into()),
        _ => (200, r#"{"name":"projects/demo-app/messages/1"}"#.into()),
    })
    .await;
    let account = FcmAccount::from_json(&android::tests::key_file(&format!("{base}/token"))).unwrap();
    let mut pusher = Pusher::new().android(account);
    Arc::get_mut(&mut pusher.inner).unwrap().fcm_base = Some(base.clone());

    pusher.send(&Device::Android("tok-1".into()), &chat()).await.unwrap();
    pusher.send(&Device::Android("tok-2".into()), &PushMessage::new("t", "b")).await.unwrap();

    let seen = seen.lock().unwrap().clone();
    let paths: Vec<&str> = seen.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(
        paths,
        ["/token", "/v1/projects/demo-app/messages:send", "/v1/projects/demo-app/messages:send"],
        "one token exchange for both sends"
    );
    let form = String::from_utf8(seen[0].body.clone()).unwrap();
    assert!(form.starts_with("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=ey"), "{form}");
    assert_eq!(seen[1].headers["authorization"], "Bearer ya29.test");
    let body: serde_json::Value = serde_json::from_slice(&seen[1].body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "message": {
            "token": "tok-1",
            "data": { "idealyst": chat().client_payload().to_string() },
            "android": { "priority": "HIGH", "ttl": format!("{}s", DEFAULT_TTL.as_secs()), "collapse_key": "chat-sam" },
        }})
    );
}

#[tokio::test]
async fn a_platform_without_credentials_is_a_config_error() {
    let pusher = Pusher::new();
    for device in [Device::Web("{}".into()), Device::Apple("ab".into()), Device::Android("t".into())] {
        assert!(matches!(pusher.send(&device, &chat()).await, Err(PushError::Config(_))), "{device:?}");
    }
}
