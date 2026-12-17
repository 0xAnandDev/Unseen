//! Case numbers and recovery PINs for intake cases.
//!
//! Both use Crockford's base32 alphabet (no I, L, O or U), so they are easy to read
//! aloud and to type back: lowercase, dashes, spaces, `I`/`L` for `1` and `O` for `0`
//! are all accepted on the way in.
//!
//! - Case number: `UNS-XXXX-XXXX-XXXX`, 60 random bits. Not secret, but unguessable.
//! - Recovery PIN: `XXXX-XXXX-XXXX-XXXX`, 80 random bits. Shown once; only an
//!   Argon2id hash (OWASP minimum: 19 MiB, 2 passes, 1 lane) is stored.

use std::sync::LazyLock;

use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use rand::RngCore;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const CASE_NUMBER_PREFIX: &str = "UNS";
const CASE_NUMBER_CHARS: usize = 12;
pub const PIN_CHARS: usize = 16;

/// A real hash of a PIN nobody has. Checked against when a case number is unknown,
/// so a wrong number takes as long to answer as a wrong PIN.
static DUMMY_PIN_HASH: LazyLock<String> =
    LazyLock::new(|| hash_pin(&new_recovery_pin()).expect("hashing works"));

fn argon2() -> Argon2<'static> {
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default())
}

/// `n` random Crockford base32 characters (5 random bits each).
fn random_chars(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    rand::rng().fill_bytes(&mut bytes);
    // 256 is a multiple of 32, so `% 32` keeps every character equally likely.
    bytes
        .iter()
        .map(|b| ALPHABET[(*b % 32) as usize] as char)
        .collect()
}

fn groups_of_four(chars: &str) -> String {
    chars
        .as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).expect("ASCII"))
        .collect::<Vec<_>>()
        .join("-")
}

/// A new case number, e.g. `UNS-7K4Q-9M2X-ZP3D`.
pub fn new_case_number() -> String {
    format!(
        "{CASE_NUMBER_PREFIX}-{}",
        groups_of_four(&random_chars(CASE_NUMBER_CHARS))
    )
}

/// A new recovery PIN, e.g. `8F3K-Q2MZ-7TND-W1XA`.
pub fn new_recovery_pin() -> String {
    groups_of_four(&random_chars(PIN_CHARS))
}

/// Uppercase, drop dashes and spaces, read ambiguous letters the Crockford way.
/// `None` if a character can't be part of a code.
fn clean(input: &str) -> Option<String> {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' => continue,
            'I' | 'L' => '1',
            'O' => '0',
            c if ALPHABET.contains(&(c as u8)) && c.is_ascii() => c,
            _ => return None,
        };
        out.push(c);
    }
    Some(out)
}

/// The canonical form of a typed PIN (16 characters, no dashes), or `None`.
pub fn normalize_pin(input: &str) -> Option<String> {
    clean(input).filter(|p| p.len() == PIN_CHARS)
}

/// The canonical form of a typed case number (`UNS-XXXX-XXXX-XXXX`), or `None`.
pub fn normalize_case_number(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let rest = trimmed
        .get(..CASE_NUMBER_PREFIX.len())
        .filter(|p| p.eq_ignore_ascii_case(CASE_NUMBER_PREFIX))
        .map(|_| &trimmed[CASE_NUMBER_PREFIX.len()..])?;
    let body = clean(rest).filter(|b| b.len() == CASE_NUMBER_CHARS)?;
    Some(format!("{CASE_NUMBER_PREFIX}-{}", groups_of_four(&body)))
}

/// Argon2id PHC string (`$argon2id$v=19$m=19456,t=2,p=1$...`) of a PIN.
/// Slow on purpose (tens of milliseconds): call it from `spawn_blocking`.
pub fn hash_pin(pin: &str) -> Result<String, argon2::password_hash::Error> {
    let canonical = normalize_pin(pin).ok_or(argon2::password_hash::Error::PasswordInvalid)?;
    Ok(argon2().hash_password(canonical.as_bytes())?.to_string())
}

/// Does `pin` match `stored`? With `stored = None` (unknown case) it still does the
/// same amount of work and answers `false`. Slow on purpose: call from `spawn_blocking`.
pub fn verify_pin(pin: &str, stored: Option<&str>) -> bool {
    let hash = stored.unwrap_or(DUMMY_PIN_HASH.as_str());
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    // A badly formed PIN is checked as an empty one, again so it isn't answered faster.
    let canonical = normalize_pin(pin).unwrap_or_default();
    let ok = argon2()
        .verify_password(canonical.as_bytes(), &parsed)
        .is_ok();
    ok && stored.is_some()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn is_code_char(c: char) -> bool {
        ALPHABET.contains(&(c as u8))
    }

    #[test]
    fn pins_have_four_groups_of_four_crockford_characters() {
        for _ in 0..200 {
            let pin = new_recovery_pin();
            assert_eq!(pin.len(), 19, "{pin}");
            let groups: Vec<&str> = pin.split('-').collect();
            assert_eq!(groups.len(), 4);
            assert!(groups.iter().all(|g| g.len() == 4));
            assert!(pin.chars().filter(|c| *c != '-').all(is_code_char), "{pin}");
            assert!(!pin.contains(['I', 'L', 'O', 'U']));
        }
    }

    #[test]
    fn pins_do_not_repeat() {
        let pins: HashSet<String> = (0..5_000).map(|_| new_recovery_pin()).collect();
        assert_eq!(pins.len(), 5_000);
        // Every one of the 32 characters turns up: the generator isn't stuck on part of the alphabet.
        let seen: HashSet<char> = pins.iter().flat_map(|p| p.chars()).collect();
        assert_eq!(seen.len(), 33, "32 characters plus the dash");
    }

    #[test]
    fn case_numbers_look_right_and_round_trip() {
        let n = new_case_number();
        assert!(n.starts_with("UNS-"), "{n}");
        assert_eq!(n.len(), 18);
        assert_eq!(normalize_case_number(&n).as_deref(), Some(n.as_str()));
        assert_eq!(
            normalize_case_number(&n.to_lowercase().replace('-', " ")).as_deref(),
            Some(n.as_str())
        );
        assert_eq!(normalize_case_number("UNS-ABCD"), None);
        assert_eq!(normalize_case_number("XYZ-7K4Q-9M2X-ZP3D"), None);
    }

    #[test]
    fn typed_pins_are_forgiving_but_strict_on_length_and_letters() {
        assert_eq!(
            normalize_pin("8f3k-q2mz-7tnd-w1xa").as_deref(),
            Some("8F3KQ2MZ7TNDW1XA")
        );
        // I and L read as 1, O as 0.
        assert_eq!(
            normalize_pin("IL0O 0000 0000 0000").as_deref(),
            Some("1100000000000000")
        );
        assert_eq!(normalize_pin("8F3K-Q2MZ-7TND"), None, "too short");
        assert_eq!(normalize_pin("8F3K-Q2MZ-7TND-W1XU"), None, "U is not used");
        assert_eq!(normalize_pin("8F3K-Q2MZ-7TND-W1X!"), None);
    }

    #[test]
    fn a_pin_verifies_against_its_argon2id_hash_only() {
        let pin = new_recovery_pin();
        let hash = hash_pin(&pin).unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{hash}"
        );
        assert!(verify_pin(&pin, Some(&hash)));
        assert!(
            verify_pin(&pin.to_lowercase().replace('-', ""), Some(&hash)),
            "typed differently"
        );
        assert!(!verify_pin(&new_recovery_pin(), Some(&hash)));
        assert!(!verify_pin("not a pin", Some(&hash)));
        assert!(!verify_pin(&pin, None), "unknown case never matches");
        assert_ne!(hash, hash_pin(&pin).unwrap(), "each hash has its own salt");
    }
}
