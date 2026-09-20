//! Swappable opaque token drivers — memory default; plug Redis/DB via [`TokenStore`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::RwLock;
use uuid::Uuid;

/// Persistence for opaque bearer tokens.
///
/// Stores only a **subject** (stable identity key), not the full user model.
/// [`crate::Auth`] resolves the subject through [`crate::UserProvider`].
///
/// ```ignore
/// // Multi-instance: implement TokenStore for Redis / DB, then:
/// Auth::with_store(users, Arc::new(MyRedisTokenStore::connect(...)))
/// ```
#[async_trait]
pub trait TokenStore: Send + Sync {
    /// Issue a new opaque token bound to `subject` (e.g. user id as string).
    async fn issue(&self, subject: &str) -> Result<String>;

    /// Look up the subject for a token, if still valid.
    async fn subject(&self, token: &str) -> Result<Option<String>>;

    /// Revoke a token (idempotent).
    async fn revoke(&self, token: &str) -> Result<()>;
}

struct Entry {
    subject: String,
    expires_at: Option<Instant>,
}

/// In-process token bag — fine for single-node / tests / scaffolds.
///
/// Not shared across instances and lost on restart. Optional TTL via
/// [`MemoryTokenStore::with_ttl`].
#[derive(Clone, Default)]
pub struct MemoryTokenStore {
    inner: Arc<RwLock<HashMap<String, Entry>>>,
    ttl: Option<Duration>,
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
        }
    }
}

#[async_trait]
impl TokenStore for MemoryTokenStore {
    async fn issue(&self, subject: &str) -> Result<String> {
        let token = Uuid::new_v4().to_string();
        let expires_at = self.ttl.map(|d| Instant::now() + d);
        self.inner.write().await.insert(
            token.clone(),
            Entry {
                subject: subject.to_string(),
                expires_at,
            },
        );
        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        let (subject, is_expired) = {
            let map = self.inner.read().await;
            let Some(entry) = map.get(token) else {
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
            self.inner.write().await.remove(token);
            return Ok(None);
        }

        Ok(subject)
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        self.inner.write().await.remove(token);
        Ok(())
    }
}
