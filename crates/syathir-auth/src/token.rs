//! Swappable opaque token drivers — memory default; plug Redis/DB via [`TokenStore`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::Result;
use tokio::sync::RwLock;

/// Generate a 256-bit cryptographically secure random bearer token (64 hex characters).
pub fn generate_secure_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("Failed to sample OS CSPRNG entropy for bearer token");
    hex::encode(bytes)
}

/// Hash a raw token with SHA-256 for secure storage at rest.
pub fn hash_token(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

/// Persistence for opaque bearer tokens.
///
/// Stores only a **subject** (stable identity key), not the full user model.
/// Tokens are hashed at rest to prevent token theft in the event of storage dumps.
/// [`crate::Auth`] resolves the subject through [`crate::UserProvider`].
#[async_trait]
pub trait TokenStore: Send + Sync {
    /// Issue a new opaque token bound to `subject` with default TTL.
    async fn issue(&self, subject: &str) -> Result<String> {
        self.issue_with_ttl(subject, None).await
    }

    /// Issue a new opaque token bound to `subject` with an explicit TTL.
    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String>;

    /// Look up the subject for a token, if still valid.
    async fn subject(&self, token: &str) -> Result<Option<String>>;

    /// Revoke a token (idempotent).
    async fn revoke(&self, token: &str) -> Result<()>;

    /// Revoke all tokens issued for a specific subject (multi-device logout).
    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize>;
}

struct Entry {
    subject: String,
    expires_at: Option<Instant>,
}

/// In-process token bag with SHA-256 token hashing at rest.
///
/// Not shared across instances and lost on restart. Optional TTL via
/// [`MemoryTokenStore::with_ttl`].
#[derive(Clone)]
pub struct MemoryTokenStore {
    inner: Arc<RwLock<HashMap<String, Entry>>>,
    ttl: Option<Duration>,
    explicit_ttl: bool,
    last_pruned: Arc<RwLock<Instant>>,
}

/// Default token lifetime for memory store (24 hours, aligns with core session TTL).
pub const DEFAULT_TOKEN_LIFETIME: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_SESSION_TTL_SECS);

/// Maximum token store cache capacity before bounded eviction kicks in.
pub const MAX_TOKEN_CACHE_SIZE: usize = 10_000;

impl Default for MemoryTokenStore {
    fn default() -> Self {
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
            ttl: Some(DEFAULT_TOKEN_LIFETIME),
            explicit_ttl: false,
            last_pruned: Arc::new(RwLock::new(Instant::now())),
        }
    }
}

impl MemoryTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tokens expire after `ttl` (checked on read).
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
            ttl: Some(ttl),
            explicit_ttl: true,
            last_pruned: Arc::new(RwLock::new(Instant::now())),
        }
    }

    /// Check if a hashed token key exists directly in the underlying store (for audit/test).
    pub async fn contains_hash(&self, hashed: &str) -> bool {
        self.inner.read().await.contains_key(hashed)
    }
}

#[async_trait]
impl TokenStore for MemoryTokenStore {
    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String> {
        let token = generate_secure_token();
        let hashed = hash_token(&token);
        let effective_ttl = if self.explicit_ttl {
            match (ttl, self.ttl) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        } else {
            ttl.or(self.ttl)
        };
        let expires_at = effective_ttl.map(|d| Instant::now() + d);

        let mut map = self.inner.write().await;
        // Bounded garbage collection: prune expired sessions periodically when map size exceeds threshold
        if map.len() > MAX_TOKEN_CACHE_SIZE {
            let now = Instant::now();
            let should_prune = {
                let last = *self.last_pruned.read().await;
                now.duration_since(last) >= Duration::from_secs(10)
            };
            if should_prune {
                *self.last_pruned.write().await = now;
                map.retain(|_, entry| entry.expires_at.map(|exp| exp > now).unwrap_or(true));
                if map.len() > MAX_TOKEN_CACHE_SIZE {
                    let evict_count = (map.len() - MAX_TOKEN_CACHE_SIZE).max(1_000).min(map.len());
                    let keys_to_remove: Vec<String> =
                        map.keys().take(evict_count).cloned().collect();
                    for k in keys_to_remove {
                        map.remove(&k);
                    }
                }
            }
        }

        map.insert(
            hashed,
            Entry {
                subject: subject.to_string(),
                expires_at,
            },
        );
        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        let hashed = hash_token(token);
        let (subject, is_expired) = {
            let map = self.inner.read().await;
            let Some(entry) = map.get(&hashed) else {
                return Ok(None);
            };
            if let Some(exp) = entry.expires_at {
                if Instant::now() >= exp {
                    (None, true)
                } else {
                    (Some(entry.subject.clone()), false)
                }
            } else {
                (Some(entry.subject.clone()), false)
            }
        };

        if is_expired {
            self.inner.write().await.remove(&hashed);
            return Ok(None);
        }

        Ok(subject)
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        let hashed = hash_token(token);
        self.inner.write().await.remove(&hashed);
        Ok(())
    }

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        let mut map = self.inner.write().await;
        let before = map.len();
        map.retain(|_, entry| entry.subject != subject);
        let revoked = before - map.len();
        Ok(revoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tokens_are_hashed_at_rest() {
        let store = MemoryTokenStore::new();
        let token = store.issue("user-42").await.unwrap();

        // Plaintext token is NOT present in the store's keys
        assert!(!store.contains_hash(&token).await);

        // SHA-256 hash of the token IS present in the store's keys
        let hashed = hash_token(&token);
        assert!(store.contains_hash(&hashed).await);

        // Resolves correctly
        assert_eq!(
            store.subject(&token).await.unwrap().as_deref(),
            Some("user-42")
        );
    }

    #[tokio::test]
    async fn revoke_all_for_subject_clears_all_user_sessions() {
        let store = MemoryTokenStore::new();
        let tok1 = store.issue("user-1").await.unwrap();
        let tok2 = store.issue("user-1").await.unwrap();
        let tok3 = store.issue("user-2").await.unwrap();

        assert_eq!(
            store.subject(&tok1).await.unwrap().as_deref(),
            Some("user-1")
        );
        assert_eq!(
            store.subject(&tok2).await.unwrap().as_deref(),
            Some("user-1")
        );
        assert_eq!(
            store.subject(&tok3).await.unwrap().as_deref(),
            Some("user-2")
        );

        let revoked = store.revoke_all_for_subject("user-1").await.unwrap();
        assert_eq!(revoked, 2);

        assert!(store.subject(&tok1).await.unwrap().is_none());
        assert!(store.subject(&tok2).await.unwrap().is_none());
        assert_eq!(
            store.subject(&tok3).await.unwrap().as_deref(),
            Some("user-2")
        );
    }
}
