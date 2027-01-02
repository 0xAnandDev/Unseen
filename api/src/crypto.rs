//! Encryption of complaints and takedown reports at rest, with AES-256-GCM and `COMPLAINT_ENC_KEY`.
//!
//! Every save uses a new random 96-bit nonce. What the data is for, the case ID and the key
//! version are passed as associated data: they aren't secret, but decryption fails if any is
//! changed, so a ciphertext moved to another case's row or to the other table is refused
//! instead of being shown to the wrong person or in the wrong place.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::RngCore;
use uuid::Uuid;

/// The version written next to everything encrypted with the current `COMPLAINT_ENC_KEY`.
/// Rotating keys later means adding a version here, and re-encrypting older rows.
pub const KEY_VERSION: i16 = 1;

/// What is encrypted. Each has a context of its own, which keeps the uses of the key apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// `case_complaints`
    Complaint,
    /// `case_reports`
    Reports,
    /// `reviewers.totp_secret_enc`
    ReviewerTotp,
    /// `partners.signing_secret_enc`
    PartnerSecret,
}

impl Purpose {
    /// Never change one: everything saved with it would stop decrypting.
    fn context(self) -> &'static [u8] {
        match self {
            Purpose::Complaint => b"unseen/case-complaint",
            Purpose::Reports => b"unseen/case-reports",
            Purpose::ReviewerTotp => b"unseen/reviewer-totp",
            Purpose::PartnerSecret => b"unseen/partner-secret",
        }
    }
}

/// Parse a 32-byte key from 64 hex characters (any case). Anything else is refused, so a
/// short or mistyped key can't silently weaken what it protects. `name` is for the message.
pub fn key_from_hex(name: &str, input: &str) -> Result<[u8; 32], String> {
    let input = input.trim();
    if input.len() != 64 {
        return Err(format!(
            "{name} must be 64 hex characters (32 bytes), got {}",
            input.len()
        ));
    }
    let mut key = [0u8; 32];
    hex::decode_to_slice(input, &mut key)
        .map_err(|_| format!("{name} must be 64 hex characters (0-9, a-f)"))?;
    if key.iter().all(|b| *b == key[0]) {
        return Err(format!("{name} must be random, not one repeated byte"));
    }
    Ok(key)
}

/// Refuse the same value for two secrets: each should only protect one thing. Case and
/// surrounding spaces don't count, and empty ones are left to whoever reads them. The
/// message names the variables, never the value.
pub fn check_distinct(secrets: &[(&str, String)]) -> Result<(), String> {
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    for (i, (name, value)) in secrets.iter().enumerate() {
        if value.trim().is_empty() {
            continue;
        }
        if let Some((earlier, _)) = secrets[..i].iter().find(|(_, v)| same(v, value)) {
            return Err(format!("{name} must not be the same as {earlier}"));
        }
    }
    Ok(())
}

/// The key that encrypts complaints and takedown reports (`COMPLAINT_ENC_KEY`, 64 hex characters).
#[derive(Clone)]
pub struct ComplaintKey(Aes256Gcm);

/// Something encrypted, as stored in `case_complaints` and `case_reports`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Sealed {
    /// Ends with the 16-byte authentication tag.
    pub ciphertext: Vec<u8>,
    pub nonce: Vec<u8>,
    pub key_version: i16,
}

/// Why something couldn't be encrypted or decrypted. Never says anything about the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CryptoError {
    #[error("the data was encrypted with key version {0}, which this server doesn't have")]
    UnknownKeyVersion(i16),
    #[error("the stored data doesn't decrypt: wrong COMPLAINT_ENC_KEY, or changed data")]
    Decrypt,
    #[error("the data could not be encrypted")]
    Encrypt,
}

impl ComplaintKey {
    pub fn from_hex(input: &str) -> Result<Self, String> {
        Ok(Self::new(&key_from_hex("COMPLAINT_ENC_KEY", input)?))
    }

    /// Read `COMPLAINT_ENC_KEY`. Required: the API won't start without a valid one, or if
    /// it is the same as `JWT_CASE_KEY` (each secret should only protect one thing).
    pub fn from_env() -> Result<Self, String> {
        let get = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_lowercase());
        let key = get("COMPLAINT_ENC_KEY")
            .filter(|v| !v.is_empty())
            .ok_or("COMPLAINT_ENC_KEY must be set: 64 random hex characters (see .env.example)")?;
        if get("JWT_CASE_KEY").as_ref() == Some(&key) {
            return Err("COMPLAINT_ENC_KEY must not be the same as JWT_CASE_KEY".into());
        }
        Self::from_hex(&key)
    }

    /// A fresh random key, for tests.
    pub fn generate() -> Self {
        let mut key = [0u8; 32];
        rand::rng().fill_bytes(&mut key);
        Self::new(&key)
    }

    fn new(key: &[u8; 32]) -> Self {
        ComplaintKey(Aes256Gcm::new_from_slice(key).expect("AES-256 takes a 32-byte key"))
    }

    /// Encrypt `plaintext` for one case.
    pub fn seal(
        &self,
        purpose: Purpose,
        case_id: Uuid,
        plaintext: &[u8],
    ) -> Result<Sealed, CryptoError> {
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let ciphertext = self
            .0
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad: &associated_data(purpose, case_id, KEY_VERSION),
                },
            )
            .map_err(|_| CryptoError::Encrypt)?;
        Ok(Sealed {
            ciphertext,
            nonce: nonce.to_vec(),
            key_version: KEY_VERSION,
        })
    }

    /// Decrypt what [`seal`](Self::seal) made for the same purpose and case.
    pub fn open(
        &self,
        purpose: Purpose,
        case_id: Uuid,
        sealed: &Sealed,
    ) -> Result<Vec<u8>, CryptoError> {
        if sealed.key_version != KEY_VERSION {
            return Err(CryptoError::UnknownKeyVersion(sealed.key_version));
        }
        let nonce: [u8; 12] = sealed
            .nonce
            .as_slice()
            .try_into()
            .map_err(|_| CryptoError::Decrypt)?;
        self.0
            .decrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: &sealed.ciphertext,
                    aad: &associated_data(purpose, case_id, sealed.key_version),
                },
            )
            .map_err(|_| CryptoError::Decrypt)
    }
}

impl std::fmt::Debug for ComplaintKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ComplaintKey(<redacted>)")
    }
}

/// Fixed-length parts after one of a few constants of different lengths, so two different
/// inputs never look the same.
fn associated_data(purpose: Purpose, case_id: Uuid, key_version: i16) -> Vec<u8> {
    [
        purpose.context(),
        case_id.as_bytes().as_slice(),
        &key_version.to_be_bytes(),
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "वह मुझे धमका रहा है 😟 <script>";

    #[test]
    fn what_is_sealed_opens_again_and_is_unreadable_meanwhile() {
        let key = ComplaintKey::generate();
        let case = Uuid::new_v4();
        let sealed = key.seal(Purpose::Complaint, case, TEXT.as_bytes()).unwrap();
        assert_eq!(sealed.nonce.len(), 12);
        assert_eq!(sealed.ciphertext.len(), TEXT.len() + 16);
        assert_eq!(sealed.key_version, 1);
        assert!(
            !sealed
                .ciphertext
                .windows(8)
                .any(|w| w == &TEXT.as_bytes()[..8])
        );
        assert_eq!(
            key.open(Purpose::Complaint, case, &sealed).unwrap(),
            TEXT.as_bytes()
        );
    }

    #[test]
    fn the_same_text_never_looks_the_same_twice() {
        let key = ComplaintKey::generate();
        let case = Uuid::new_v4();
        let a = key.seal(Purpose::Complaint, case, b"same").unwrap();
        let b = key.seal(Purpose::Complaint, case, b"same").unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.ciphertext, b.ciphertext);
    }

    #[test]
    fn another_case_key_or_version_or_a_changed_byte_is_refused() {
        let key = ComplaintKey::generate();
        let case = Uuid::new_v4();
        let sealed = key.seal(Purpose::Complaint, case, b"private").unwrap();
        assert_eq!(
            key.open(Purpose::Complaint, Uuid::new_v4(), &sealed),
            Err(CryptoError::Decrypt),
            "copied into another case"
        );
        assert_eq!(
            ComplaintKey::generate().open(Purpose::Complaint, case, &sealed),
            Err(CryptoError::Decrypt)
        );
        for i in 0..sealed.ciphertext.len() {
            let mut changed = sealed.clone();
            changed.ciphertext[i] ^= 1;
            assert_eq!(
                key.open(Purpose::Complaint, case, &changed),
                Err(CryptoError::Decrypt)
            );
        }
        let mut changed = sealed.clone();
        changed.nonce[0] ^= 1;
        assert_eq!(
            key.open(Purpose::Complaint, case, &changed),
            Err(CryptoError::Decrypt)
        );
        changed.nonce.pop();
        assert_eq!(
            key.open(Purpose::Complaint, case, &changed),
            Err(CryptoError::Decrypt)
        );
        let mut changed = sealed;
        changed.key_version = 2;
        assert_eq!(
            key.open(Purpose::Complaint, case, &changed),
            Err(CryptoError::UnknownKeyVersion(2))
        );
    }

    #[test]
    fn complaints_reports_totp_and_partner_secrets_cannot_stand_in_for_each_other() {
        let key = ComplaintKey::generate();
        let id = Uuid::new_v4();
        let purposes = [
            Purpose::Complaint,
            Purpose::Reports,
            Purpose::ReviewerTotp,
            Purpose::PartnerSecret,
        ];
        for from in purposes {
            let sealed = key.seal(from, id, b"private").unwrap();
            assert_eq!(key.open(from, id, &sealed).unwrap(), b"private");
            for to in purposes.into_iter().filter(|p| *p != from) {
                assert_eq!(key.open(to, id, &sealed), Err(CryptoError::Decrypt));
            }
        }
    }

    #[test]
    fn complaints_saved_before_the_tracker_still_open() {
        assert_eq!(
            associated_data(Purpose::Complaint, Uuid::nil(), 1),
            [b"unseen/case-complaint".as_slice(), &[0; 16], &[0, 1]].concat()
        );
    }

    #[test]
    fn two_secrets_may_not_share_a_value() {
        let list = |a: &str, b: &str, c: &str| {
            check_distinct(&[("A", a.into()), ("B", b.into()), ("C", c.into())])
        };
        assert_eq!(list("ab", "cd", "ef"), Ok(()));
        assert_eq!(
            list("", "", "ef"),
            Ok(()),
            "missing ones are reported elsewhere"
        );
        assert_eq!(
            list("ab", "cd", " AB\n"),
            Err("C must not be the same as A".into())
        );
    }

    #[test]
    fn keys_must_be_64_random_hex_characters() {
        let good = "9f".repeat(16) + &"a1".repeat(16);
        assert!(ComplaintKey::from_hex(&good).is_ok());
        assert!(ComplaintKey::from_hex(&format!(" {}\n", good.to_uppercase())).is_ok());
        for bad in [
            String::new(),
            good[..62].into(),
            format!("{}zz", &good[..62]),
            "0".repeat(64),
        ] {
            let err = ComplaintKey::from_hex(&bad).unwrap_err();
            assert!(err.starts_with("COMPLAINT_ENC_KEY"), "{err}");
        }
        assert_eq!(
            format!("{:?}", ComplaintKey::from_hex(&good).unwrap()),
            "ComplaintKey(<redacted>)"
        );
    }
}
