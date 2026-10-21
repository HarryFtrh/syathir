//! User lookup — plug SeaORM / DB behind this trait (auth never imports ORM).

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::Result;
use tokio::sync::RwLock;

use crate::User;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Credentials {
    pub email: String,
    pub password: String,
}

/// Stored user + password material.
#[derive(Clone)]
pub struct UserRecord {
    pub user: User,
    /// Dev/test: plaintext or password hash string.
    pub(crate) password: String,
}

impl UserRecord {
    pub fn new(user: User, password: impl Into<String>) -> Self {
        Self {
            user,
            password: password.into(),
        }
    }

    pub fn password(&self) -> &str {
        &self.password
    }
}

#[async_trait]
pub trait UserProvider: Send + Sync {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>>;
    async fn find_by_id(&self, id: i64) -> Result<Option<User>>;

    async fn verify_password(&self, record: &UserRecord, password: &str) -> Result<bool> {
        Ok(crate::hasher::verify_password(&record.password, password))
    }

    /// Update user password hash. Default returns false (unsupported).
    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        let _ = (email, new_password_hash);
        Ok(false)
    }
}

/// Constant-time byte slice comparison to mitigate timing side-channel attacks.
///
/// Hashes both inputs to fixed 32-byte SHA-256 digests and folds length comparison
/// to ensure uniform execution time regardless of input length disparities.
pub fn constant_time_compare(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};

    let mut hasher_a = Sha256::new();
    hasher_a.update(a.as_bytes());
    let hash_a = hasher_a.finalize();

    let mut hasher_b = Sha256::new();
    hasher_b.update(b.as_bytes());
    let hash_b = hasher_b.finalize();

    let mut diff = 0u8;
    for (x, y) in hash_a.iter().zip(hash_b.iter()) {
        diff |= x ^ y;
    }
    let len_diff = (a.len() ^ b.len()) as u64;
    diff == 0 && len_diff == 0
}

/// In-memory users — ideal for tests and early modular monolith demos.
#[derive(Clone, Default)]
pub struct MemoryUserProvider {
    by_email: Arc<RwLock<HashMap<String, UserRecord>>>,
    by_id: Arc<RwLock<HashMap<i64, User>>>,
}

impl MemoryUserProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_users(users: impl IntoIterator<Item = (User, impl Into<String>)>) -> Self {
        let mut by_email = HashMap::new();
        let mut by_id = HashMap::new();
        for (user, password) in users {
            by_id.insert(user.id, user.clone());
            by_email.insert(
                user.email.trim().to_lowercase(),
                UserRecord {
                    user,
                    password: password.into(),
                },
            );
        }
        Self {
            by_email: Arc::new(RwLock::new(by_email)),
            by_id: Arc::new(RwLock::new(by_id)),
        }
    }

    pub async fn insert(&self, user: User, password: impl Into<String>) {
        let email_key = user.email.trim().to_lowercase();
        let id = user.id;
        let record = UserRecord {
            user: user.clone(),
            password: password.into(),
        };
        self.by_email.write().await.insert(email_key, record);
        self.by_id.write().await.insert(id, user);
    }

    pub async fn count(&self) -> usize {
        self.by_id.read().await.len()
    }
}

#[async_trait]
impl UserProvider for MemoryUserProvider {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>> {
        let key = email.trim().to_lowercase();
        Ok(self.by_email.read().await.get(&key).cloned())
    }

    async fn find_by_id(&self, id: i64) -> Result<Option<User>> {
        Ok(self.by_id.read().await.get(&id).cloned())
    }

    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        let key = email.trim().to_lowercase();
        let mut by_email = self.by_email.write().await;
        if let Some(record) = by_email.get_mut(&key) {
            record.password = new_password_hash.to_string();
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
