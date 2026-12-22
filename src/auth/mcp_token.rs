//! The single bearer token that guards `/mcp`. Only its argon2 hash is stored.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::password;

/// 32 random bytes as unpadded base64url (43 characters).
pub fn generate() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Argon2 hash of `token` in PHC format.
pub fn hash(token: &str) -> Result<String, String> {
    password::hash_password(token).map_err(|e| e.to_string())
}

/// Whether `token` matches `hash`. A malformed hash never matches.
pub fn verify(token: &str, hash: &str) -> bool {
    // `verify_password` logs a message about the login password for a bad
    // hash, which would mislead here, so reject a malformed hash first.
    is_well_formed_hash(hash) && password::verify_password(token, hash)
}

/// Whether `hash` parses as an argon2 PHC string.
pub fn is_well_formed_hash(hash: &str) -> bool {
    password::is_valid_hash(hash)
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
    fn a_generated_token_verifies_against_its_hash() {
        let token = generate();
        let h = hash(&token).unwrap();
        assert!(is_well_formed_hash(&h));
        assert!(verify(&token, &h));
    }

    #[test]
    fn a_different_token_does_not_verify() {
        let h = hash(&generate()).unwrap();
        assert!(!verify(&generate(), &h));
    }

    #[test]
    fn verify_is_false_for_a_malformed_hash() {
        assert!(!verify("token", "not-a-hash"));
        assert!(!verify("token", ""));
        assert!(!is_well_formed_hash("=19=19456,t=2,p=1"));
    }
}
