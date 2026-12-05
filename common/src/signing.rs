//! Webhook signatures with HMAC-SHA256.
//!
//! The worker and the platform share a secret. The worker computes
//! `HMAC-SHA256(secret, "<timestamp>.<body>")` and sends it in a header.
//! The platform recomputes it: if the body was changed, or someone without the
//! secret made up the request, the two values won't match.
//!
//! The timestamp is part of what is signed, and the platform refuses old ones,
//! so a captured webhook can't be "replayed" days later.

use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub const SIGNATURE_HEADER: &str = "x-unseen-signature";
pub const TIMESTAMP_HEADER: &str = "x-unseen-timestamp";
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
pub const EVENT_HEADER: &str = "x-unseen-event";

/// How far (in seconds) a webhook's timestamp may be from the receiver's clock.
pub const DEFAULT_TOLERANCE_SECS: i64 = 300;

const PREFIX: &str = "sha256=";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("missing or malformed timestamp")]
    BadTimestamp,
    #[error("timestamp is too old or too far in the future")]
    Expired,
    #[error("missing or malformed signature")]
    Malformed,
    #[error("signature does not match")]
    Mismatch,
}

fn mac(secret: &[u8], timestamp: i64, body: &[u8]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts keys of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    mac
}

/// The value for the signature header, like `sha256=3f1a...`.
pub fn sign(secret: &[u8], timestamp: i64, body: &[u8]) -> String {
    format!(
        "{PREFIX}{}",
        hex::encode(mac(secret, timestamp, body).finalize().into_bytes())
    )
}

/// Check a received webhook. `now` is the receiver's clock in Unix seconds.
pub fn verify(
    secret: &[u8],
    timestamp: &str,
    signature: &str,
    body: &[u8],
    now: i64,
    tolerance_secs: i64,
) -> Result<(), VerifyError> {
    let ts: i64 = timestamp
        .trim()
        .parse()
        .map_err(|_| VerifyError::BadTimestamp)?;
    if (now - ts).abs() > tolerance_secs {
        return Err(VerifyError::Expired);
    }
    let hex_sig = signature
        .trim()
        .strip_prefix(PREFIX)
        .ok_or(VerifyError::Malformed)?;
    let expected = hex::decode(hex_sig).map_err(|_| VerifyError::Malformed)?;
    // verify_slice compares in constant time, so timing doesn't leak how much matched.
    mac(secret, ts, body)
        .verify_slice(&expected)
        .map_err(|_| VerifyError::Mismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"test-secret";
    const BODY: &[u8] = br#"{"event":"hash.added"}"#;
    const NOW: i64 = 1_765_000_000;

    #[test]
    fn signature_has_the_expected_shape() {
        let sig = sign(SECRET, NOW, BODY);
        assert!(sig.starts_with("sha256="));
        assert_eq!(sig.len(), "sha256=".len() + 64);
    }

    #[test]
    fn matches_a_known_hmac_value() {
        // Independent check, e.g. Python:
        // hmac.new(b"key", b"0.The quick brown fox jumps over the lazy dog", hashlib.sha256).hexdigest()
        let sig = sign(b"key", 0, b"The quick brown fox jumps over the lazy dog");
        assert_eq!(
            sig,
            "sha256=8511f28f7a1949f0c42772b447d68b2daf760f5f0439a20a17e3b4e7cd395763"
        );
    }

    #[test]
    fn valid_signature_passes() {
        let sig = sign(SECRET, NOW, BODY);
        assert_eq!(
            verify(SECRET, &NOW.to_string(), &sig, BODY, NOW + 10, 300),
            Ok(())
        );
    }

    #[test]
    fn changed_body_fails() {
        let sig = sign(SECRET, NOW, BODY);
        let tampered = br#"{"event":"hash.removed"}"#;
        assert_eq!(
            verify(SECRET, &NOW.to_string(), &sig, tampered, NOW, 300),
            Err(VerifyError::Mismatch)
        );
    }

    #[test]
    fn wrong_secret_fails() {
        let sig = sign(b"someone-else", NOW, BODY);
        assert_eq!(
            verify(SECRET, &NOW.to_string(), &sig, BODY, NOW, 300),
            Err(VerifyError::Mismatch)
        );
    }

    #[test]
    fn changed_timestamp_fails() {
        let sig = sign(SECRET, NOW, BODY);
        assert_eq!(
            verify(SECRET, &(NOW + 1).to_string(), &sig, BODY, NOW, 300),
            Err(VerifyError::Mismatch)
        );
    }

    #[test]
    fn old_timestamp_is_refused() {
        let sig = sign(SECRET, NOW, BODY);
        assert_eq!(
            verify(SECRET, &NOW.to_string(), &sig, BODY, NOW + 301, 300),
            Err(VerifyError::Expired)
        );
    }

    #[test]
    fn garbage_headers_are_refused() {
        let sig = sign(SECRET, NOW, BODY);
        assert_eq!(
            verify(SECRET, "soon", &sig, BODY, NOW, 300),
            Err(VerifyError::BadTimestamp)
        );
        assert_eq!(
            verify(SECRET, &NOW.to_string(), "", BODY, NOW, 300),
            Err(VerifyError::Malformed)
        );
        assert_eq!(
            verify(SECRET, &NOW.to_string(), "sha256=zz", BODY, NOW, 300),
            Err(VerifyError::Malformed)
        );
        assert_eq!(
            verify(SECRET, &NOW.to_string(), "sha256=abcd", BODY, NOW, 300),
            Err(VerifyError::Mismatch)
        );
    }
}
