//! The single bearer token that guards `/mcp`. Only its SHA-256 digest is
//! stored.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

// A generated token is 32 random bytes, which is 43 unpadded base64url
// characters. With 256 bits of entropy it cannot be guessed, so a fast digest
// protects it as well as a slow password hash would, and an unauthenticated
// request costs the server almost nothing to refuse.
const TOKEN_LEN: usize = 43;

/// 32 random bytes as unpadded base64url (43 characters).
pub fn generate() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// The SHA-256 digest of `token`'s UTF-8 bytes, as 64 lowercase hex
/// characters.
pub fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `token` matches `hash`. A token that is not 43 base64url characters
/// never matches, and neither does a malformed hash.
pub fn verify(token: &str, hash: &str) -> bool {
    if token.len() != TOKEN_LEN
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return false;
    }
    let Some(stored) = decode_hex(hash) else {
        return false;
    };
    let presented = Sha256::digest(token.as_bytes());
    presented.as_slice().ct_eq(&stored).into()
}

/// Whether `hash` is exactly 64 lowercase hex characters.
pub fn is_well_formed_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn decode_hex(hash: &str) -> Option<[u8; 32]> {
    if !is_well_formed_hash(hash) {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(hash.as_bytes().as_chunks::<2>().0) {
        let pair = std::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_is_43_url_safe_chars_and_differs_each_call() {
        let a = generate();
        let b = generate();
        assert_eq!(a.len(), 43);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert_ne!(a, b);
    }

    #[test]
    fn hash_is_the_lowercase_hex_sha256_digest() {
        assert_eq!(
            hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_generated_token_verifies_against_its_hash() {
        let token = generate();
        let h = hash(&token);
        assert!(is_well_formed_hash(&h));
        assert!(verify(&token, &h));
    }

    #[test]
    fn a_different_token_does_not_verify() {
        let h = hash(&generate());
        assert!(!verify(&generate(), &h));
    }

    #[test]
    fn verify_rejects_a_token_of_the_wrong_length_without_hashing() {
        let long = "a".repeat(44);
        assert!(!verify(&long, &hash(&long)));
        let huge = "a".repeat(10_000);
        assert!(!verify(&huge, &hash(&huge)));
    }

    #[test]
    fn verify_rejects_a_token_with_a_character_outside_base64url() {
        let token = format!("{}+", &generate()[..42]);
        assert_eq!(token.len(), 43);
        assert!(!verify(&token, &hash(&token)));
        let token = format!("{}é", &generate()[..41]);
        assert_eq!(token.len(), 43);
        assert!(!verify(&token, &hash(&token)));
    }

    #[test]
    fn verify_is_false_for_a_malformed_hash() {
        let token = generate();
        let upper = hash(&token).to_uppercase();
        assert!(!verify(&token, &upper));
        assert!(!verify(&token, "not-a-hash"));
        assert!(!verify(&token, ""));
        assert!(!is_well_formed_hash(&upper));
        assert!(!is_well_formed_hash(&hash(&token)[..63]));
        assert!(!is_well_formed_hash("=19=19456,t=2,p=1"));
    }
}
