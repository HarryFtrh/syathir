use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use syathir_core::{Result, SyathirError};

use crate::provider::constant_time_compare;

pub trait Hasher: Send + Sync {

    fn hash(&self, password: &str) -> Result<String>;

    fn verify(&self, hash_or_plain: &str, password: &str) -> bool;
}

#[derive(Clone)]
pub struct Argon2Hasher {
    params: argon2::Params,
    allow_plaintext_dev: bool,
}

impl Default for Argon2Hasher {
    fn default() -> Self {
        Self {
            params: argon2::Params::default(),
            allow_plaintext_dev: !syathir_core::is_production(),
        }
    }
}

impl Argon2Hasher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_params(mut self, params: argon2::Params) -> Self {
        self.params = params;
        self
    }

    pub fn with_plaintext_fallback(mut self, allow: bool) -> Self {
        self.allow_plaintext_dev = allow;
        self
    }
}

pub const MAX_PASSWORD_LEN: usize = 1024;

impl Hasher for Argon2Hasher {
    fn hash(&self, password: &str) -> Result<String> {
        if password.len() > MAX_PASSWORD_LEN {
            return Err(SyathirError::Validation(format!(
                "Password exceeds maximum allowed length of {MAX_PASSWORD_LEN} bytes"
            )));
        }
        let argon2 = Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            self.params.clone(),
        );
        let password_hash = argon2
            .hash_password(password.as_bytes())
            .map_err(|e| SyathirError::Config(format!("password hashing failed: {e}")))?
            .to_string();
        Ok(password_hash)
    }

    fn verify(&self, hash_or_plain: &str, password: &str) -> bool {
        if password.len() > MAX_PASSWORD_LEN {
            return false;
        }
        if hash_or_plain.starts_with("$argon2") {
            if let Ok(parsed_hash) = PasswordHash::new(hash_or_plain) {
                let argon2 = Argon2::new(
                    argon2::Algorithm::Argon2id,
                    argon2::Version::V0x13,
                    self.params.clone(),
                );
                return argon2
                    .verify_password(password.as_bytes(), &parsed_hash)
                    .is_ok();
            }
            false
        } else {
            if !self.allow_plaintext_dev {
                tracing::error!("Plaintext password comparison rejected in production environment");
                return false;
            }

            constant_time_compare(hash_or_plain, password)
        }
    }
}

pub fn hash_password(password: &str) -> Result<String> {
    Argon2Hasher::default().hash(password)
}

pub fn verify_password(hash_or_plain: &str, password: &str) -> bool {
    Argon2Hasher::default().verify(hash_or_plain, password)
}

pub async fn hash_password_async(password: String) -> Result<String> {
    if password.len() > MAX_PASSWORD_LEN {
        return Err(SyathirError::Validation(format!(
            "Password exceeds maximum allowed length of {MAX_PASSWORD_LEN} bytes"
        )));
    }
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|e| SyathirError::Config(format!("password hashing task failed: {e}")))?
}

pub async fn verify_password_async(hash_or_plain: String, password: String) -> bool {
    if password.len() > MAX_PASSWORD_LEN {
        return false;
    }
    tokio::task::spawn_blocking(move || verify_password(&hash_or_plain, &password))
        .await
        .unwrap_or(false)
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
