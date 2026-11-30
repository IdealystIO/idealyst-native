//! Base64url and compact JWTs, as the three push services want them.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::Value;

use crate::PushError;

/// Base64url without padding.
pub(crate) fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Base64url, padded or not; the standard alphabet's `+` `/` are read as
/// `-` `_`, since keys get pasted from tools that print either.
pub(crate) fn b64_decode(s: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let s: String = s
        .trim()
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    URL_SAFE_NO_PAD.decode(s)
}

/// `header.claims.signature`, with `sign` producing the signature of the
/// first two parts.
pub(crate) fn signed_jwt(
    alg: &str,
    claims: &Value,
    sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, PushError>,
) -> Result<String, PushError> {
    signed_jwt_with_header(serde_json::json!({ "alg": alg, "typ": "JWT" }), claims, sign)
}

pub(crate) fn signed_jwt_with_header(
    header: Value,
    claims: &Value,
    sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, PushError>,
) -> Result<String, PushError> {
    let input = format!("{}.{}", b64(header.to_string().as_bytes()), b64(claims.to_string().as_bytes()));
    let signature = sign(input.as_bytes())?;
    Ok(format!("{input}.{}", b64(&signature)))
}

/// The DER body of a PEM block (`-----BEGIN …-----`), or the input itself
/// when it is base64 with no armor.
pub(crate) fn pem_body(pem: &str) -> Result<Vec<u8>, PushError> {
    use base64::engine::general_purpose::STANDARD;
    // A service-account JSON's key arrives with literal `\n`s when copied
    // out of the file by hand.
    let pem = pem.replace("\\n", "\n");
    let body: String = pem.lines().map(str::trim).filter(|l| !l.starts_with("-----")).collect();
    STANDARD.decode(body.trim()).map_err(|_| PushError::Config("key is not PEM".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_reads_either_alphabet_with_or_without_padding() {
        let bytes = [0xfb, 0xff, 0x01];
        assert_eq!(b64(&bytes), "-_8B");
        assert_eq!(b64_decode("-_8B").unwrap(), bytes);
        assert_eq!(b64_decode("+/8B").unwrap(), bytes);
        assert_eq!(b64_decode("AQ==").unwrap(), [1]);
    }

    #[test]
    fn pem_bodies_drop_the_armor_and_escaped_newlines() {
        assert_eq!(pem_body("-----BEGIN PRIVATE KEY-----\nAQID\nBA==\n-----END PRIVATE KEY-----\n").unwrap(), [1, 2, 3, 4]);
        assert_eq!(pem_body("-----BEGIN PRIVATE KEY-----\\nAQID\\nBA==\\n-----END PRIVATE KEY-----\\n").unwrap(), [1, 2, 3, 4]);
    }
}
