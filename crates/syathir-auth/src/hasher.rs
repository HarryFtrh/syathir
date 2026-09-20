//! Password hashing and verification using Argon2id with cryptographically secure random salt.

use argon2::{
    password_hash::{
        phc::PasswordHash, PasswordHasher, PasswordVerifier,
    },
    Argon2,
};
use syathir_core::{Result, SyathirError};

use crate::provider::constant_time_compare;

/// Trait defining password hashing and verification services.
pub trait Hasher: Send + Sync {
    /// Hash a plaintext password using Argon2id with a fresh random salt.
    fn hash(&self, password: &str) -> Result<String>;

    /// Verify a plaintext password against a stored hash or constant-time plaintext fallback.
    fn verify(&self, hash_or_plain: &str, password: &str) -> bool;
}

/// Production-grade Argon2id password hasher using cryptographically secure random salt.
#[derive(Clone, Default)]
pub struct Argon2Hasher;

impl Argon2Hasher {
    pub fn new() -> Self {
        Self
    }
}

impl Hasher for Argon2Hasher {
    fn hash(&self, password: &str) -> Result<String> {
        let argon2 = Argon2::default();
        let password_hash = argon2
            .hash_password(password.as_bytes())
            .map_err(|e| SyathirError::Config(format!("password hashing failed: {e}")))?
            .to_string();
        Ok(password_hash)
    }

    fn verify(&self, hash_or_plain: &str, password: &str) -> bool {
        if hash_or_plain.starts_with("$argon2") {
            if let Ok(parsed_hash) = PasswordHash::new(hash_or_plain) {
                return Argon2::default()
                    .verify_password(password.as_bytes(), &parsed_hash)
                    .is_ok();
            }
            false
        } else {
            let is_prod = std::env::var("APP_ENV")
                .map(|e| e.eq_ignore_ascii_case("production"))
                .unwrap_or(false);
            if is_prod {
                tracing::error!("Plaintext password comparison rejected in production environment");
                return false;
            }
            // Constant-time fallback for dev/test environments only
            constant_time_compare(hash_or_plain, password)
        }
    }
}

/// Hash a plaintext password with Argon2id and a secure random salt.
pub fn hash_password(password: &str) -> Result<String> {
    Argon2Hasher.hash(password)
}

/// Verify a plaintext password against an Argon2id hash (or constant-time fallback).
pub fn verify_password(hash_or_plain: &str, password: &str) -> bool {
    Argon2Hasher.verify(hash_or_plain, password)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_argon2_hashing_and_verification() {
        let raw = "super-secret-password-123!";
        let hash = hash_password(raw).unwrap();

        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password(&hash, raw));
        assert!(!verify_password(&hash, "wrong-password"));
    }

    #[test]
    fn test_unique_salts_for_same_password() {
        let raw = "identical_password";
        let hash1 = hash_password(raw).unwrap();
        let hash2 = hash_password(raw).unwrap();

        // Fresh random salts guarantee hashes are distinct
        assert_ne!(hash1, hash2);
        assert!(verify_password(&hash1, raw));
        assert!(verify_password(&hash2, raw));
    }

    #[test]
    fn test_constant_time_fallback_for_plaintext() {
        let plain = "plaintext-dev-password";
        assert!(verify_password(plain, plain));
        assert!(!verify_password(plain, "wrong"));
    }
}
