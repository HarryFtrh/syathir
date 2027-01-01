use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use syathir_core::{Result, SyathirError};

use crate::provider::constant_time_compare;

/// Trait defining `Hasher` behavior for hasher.
pub trait Hasher: Send + Sync {
    fn hash(&self, password: &str) -> Result<String>;

    fn verify(&self, hash_or_plain: &str, password: &str) -> bool;
}

/// `Argon2Hasher` type for hasher.
#[derive(Clone, Default)]
pub struct Argon2Hasher {
    params: argon2::Params,
    allow_plaintext_dev: bool,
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

pub fn max_password_len() -> usize {
    syathir_core::env_parse("AUTH_MAX_PASSWORD_LEN", MAX_PASSWORD_LEN)
        .unwrap_or(MAX_PASSWORD_LEN)
        .max(1)
}

impl Hasher for Argon2Hasher {
    fn hash(&self, password: &str) -> Result<String> {
        let max_len = max_password_len();
        if password.len() > max_len {
            return Err(SyathirError::Validation(format!(
                "Password exceeds maximum allowed length of {max_len} bytes"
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
        if password.len() > max_password_len() {
            return false;
        }
        if hash_or_plain.starts_with("$argon2id$") {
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
        } else if hash_or_plain.starts_with("$argon2") {
            tracing::warn!("Rejected non-Argon2id password hash variant");
            false
        } else {
            if !self.allow_plaintext_dev {
                tracing::error!(
                    "Plaintext password comparison rejected (plaintext fallback is disabled)"
                );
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

fn hash_concurrency_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| {
        let default_permits = std::thread::available_parallelism()
            .map_or(2, std::num::NonZeroUsize::get)
            .clamp(1, 8);
        let permits = syathir_core::env_parse("AUTH_HASH_MAX_CONCURRENCY", default_permits)
            .unwrap_or(default_permits)
            .max(1);
        tokio::sync::Semaphore::new(permits)
    })
}

pub async fn hash_password_async(password: String) -> Result<String> {
    let max_len = max_password_len();
    if password.len() > max_len {
        return Err(SyathirError::Validation(format!(
            "Password exceeds maximum allowed length of {max_len} bytes"
        )));
    }
    let _permit = hash_concurrency_semaphore()
        .acquire()
        .await
        .map_err(|_| SyathirError::Internal("password hashing semaphore closed".into()))?;
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|e| SyathirError::Config(format!("password hashing task failed: {e}")))?
}

pub async fn verify_password_async(hash_or_plain: String, password: String) -> bool {
    if password.len() > max_password_len() {
        return false;
    }
    let Ok(_permit) = hash_concurrency_semaphore().acquire().await else {
        return false;
    };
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
    fn test_plaintext_rejected_by_default() {
        assert!(!Argon2Hasher::default().verify("plain", "plain"));
        assert!(!verify_password("plain", "plain"));
    }

    #[test]
    fn test_constant_time_fallback_for_plaintext() {
        let plain = "plaintext-dev-password";
        let hasher = Argon2Hasher::default().with_plaintext_fallback(true);
        assert!(hasher.verify(plain, plain));
        assert!(!hasher.verify(plain, "wrong"));
    }

    #[test]
    fn test_non_argon2id_variants_rejected() {
        let raw = "super-secret-password-123!";
        let argon2i_hash = Argon2::new(
            argon2::Algorithm::Argon2i,
            argon2::Version::V0x13,
            argon2::Params::default(),
        )
        .hash_password(raw.as_bytes())
        .unwrap()
        .to_string();
        let argon2d_hash = Argon2::new(
            argon2::Algorithm::Argon2d,
            argon2::Version::V0x13,
            argon2::Params::default(),
        )
        .hash_password(raw.as_bytes())
        .unwrap()
        .to_string();

        assert!(argon2i_hash.starts_with("$argon2i$"));
        assert!(argon2d_hash.starts_with("$argon2d$"));

        let default_hasher = Argon2Hasher::default();
        assert!(!default_hasher.verify(&argon2i_hash, raw));
        assert!(!default_hasher.verify(&argon2d_hash, raw));

        let dev_hasher = Argon2Hasher::default().with_plaintext_fallback(true);
        assert!(!dev_hasher.verify(&argon2i_hash, raw));
        assert!(!dev_hasher.verify(&argon2d_hash, raw));
    }
}
