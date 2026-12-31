use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

const MAX_MEMORY_DEVICE_SESSIONS: usize = 20_000;

/// `DeviceSession` type for enterprise.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceSession {
    pub session_id: String,
    pub user_id: i64,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub scopes: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_used_at: chrono::DateTime<chrono::Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_family_id: Option<String>,
}

/// Trait defining `SessionRegistryStore` behavior for enterprise.
#[async_trait]
pub trait SessionRegistryStore: Send + Sync {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession>;
    async fn touch_session(&self, session_id: &str) -> Result<bool>;
    async fn get_session(&self, session_id: &str) -> Result<Option<DeviceSession>> {
        let _ = session_id;
        Ok(None)
    }
    async fn attach_refresh_family(&self, session_id: &str, family_id: &str) -> Result<bool> {
        let _ = (session_id, family_id);
        Ok(false)
    }
    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>>;
    async fn revoke_session(&self, session_id: &str) -> Result<bool>;
    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize>;
    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize>;
    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        let _ = session_id;
        Ok(false)
    }
    async fn prune_expired(&self) -> Result<usize>;
}

/// Storage or driver implementation `MemorySessionRegistryStore` for enterprise.
#[derive(Clone, Default)]
pub struct MemorySessionRegistryStore {
    sessions: Arc<RwLock<HashMap<String, DeviceSession>>>,
    revoked: Arc<RwLock<HashMap<String, chrono::DateTime<chrono::Utc>>>>,
}

impl MemorySessionRegistryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn revoked_retention() -> chrono::Duration {
        let days = syathir_core::env_parse("AUTH_SESSION_REVOKED_RETENTION_DAYS", 30i64)
            .unwrap_or(30)
            .max(1);
        chrono::Duration::try_days(days).unwrap_or_else(|| chrono::Duration::days(365))
    }

    fn revoked_expiry(now: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
        now.checked_add_signed(Self::revoked_retention())
            .or_else(|| now.checked_add_signed(chrono::Duration::days(365)))
            .unwrap_or(now)
    }

    fn prune_locked(
        map: &mut HashMap<String, DeviceSession>,
        rev: &mut HashMap<String, chrono::DateTime<chrono::Utc>>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> usize {
        let before = map.len();
        map.retain(|_, s| s.expires_at.is_none_or(|exp| exp > now));
        let mut removed = before - map.len();
        while map.len() >= MAX_MEMORY_DEVICE_SESSIONS {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, s)| s.last_used_at)
                .map(|(k, _)| k.clone())
            {
                if map.remove(&oldest_key).is_some() {
                    if rev.len() >= MAX_MEMORY_DEVICE_SESSIONS {
                        Self::prune_revoked_locked(rev, now);
                    }
                    rev.insert(oldest_key, Self::revoked_expiry(now));
                    removed += 1;
                }
            } else {
                break;
            }
        }
        removed
    }

    fn prune_revoked_locked(
        rev: &mut HashMap<String, chrono::DateTime<chrono::Utc>>,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        rev.retain(|_, exp| *exp > now);
        while rev.len() >= MAX_MEMORY_DEVICE_SESSIONS {
            if let Some(oldest_key) = rev
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone())
            {
                rev.remove(&oldest_key);
            } else {
                break;
            }
        }
    }

    pub fn register_sync(&self, rec: DeviceSession) -> DeviceSession {
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rev = self
            .revoked
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = chrono::Utc::now();
        if map.len() >= MAX_MEMORY_DEVICE_SESSIONS {
            Self::prune_locked(&mut map, &mut rev, now);
        }
        // Refuse to resurrect an actively revoked session ID (matching DatabaseSessionRegistryStore).
        if rev.get(&rec.session_id).is_some_and(|exp| *exp > now) {
            return rec;
        }
        map.insert(rec.session_id.clone(), rec.clone());
        rec
    }

    pub fn touch_sync(&self, session_id: &str) -> bool {
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = chrono::Utc::now();
        if let Some(s) = map.get_mut(session_id) {
            if s.expires_at.is_some_and(|exp| exp <= now) {
                map.remove(session_id);
                return false;
            }
            s.last_used_at = now;
            true
        } else {
            false
        }
    }

    pub fn get_sync(&self, session_id: &str) -> Option<DeviceSession> {
        let now = chrono::Utc::now();
        self.sessions
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .filter(|s| s.expires_at.is_none_or(|exp| exp > now))
            .cloned()
    }

    pub fn attach_refresh_family_sync(&self, session_id: &str, family_id: &str) -> bool {
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(s) = map.get_mut(session_id) {
            s.refresh_family_id = Some(family_id.to_string());
            true
        } else {
            false
        }
    }

    pub fn list_for_user_sync(&self, user_id: i64) -> Vec<DeviceSession> {
        let now = chrono::Utc::now();
        self.sessions
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|s| s.user_id == user_id && s.expires_at.is_none_or(|exp| exp > now))
            .cloned()
            .collect()
    }

    pub fn revoke_sync(&self, session_id: &str) -> bool {
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rev = self
            .revoked
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let removed = map.remove(session_id).is_some();
        let now = chrono::Utc::now();
        if rev.len() >= MAX_MEMORY_DEVICE_SESSIONS {
            Self::prune_revoked_locked(&mut rev, now);
        }
        // Always record the revocation marker even if the session was previously LRU-evicted.
        rev.insert(session_id.to_string(), Self::revoked_expiry(now));
        removed
    }

    pub fn revoke_others_sync(&self, user_id: i64, keep_session_id: &str) -> usize {
        let to_revoke: Vec<String> = {
            let mut map = self
                .sessions
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let ids: Vec<String> = map
                .iter()
                .filter(|(id, s)| s.user_id == user_id && id.as_str() != keep_session_id)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &ids {
                map.remove(id);
            }
            ids
        };
        if !to_revoke.is_empty() {
            let now = chrono::Utc::now();
            let exp = Self::revoked_expiry(now);
            let mut rev = self
                .revoked
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if rev.len().saturating_add(to_revoke.len()) >= MAX_MEMORY_DEVICE_SESSIONS {
                Self::prune_revoked_locked(&mut rev, now);
            }
            for id in &to_revoke {
                rev.insert(id.clone(), exp);
            }
        }
        to_revoke.len()
    }

    pub fn revoke_all_sync(&self, user_id: i64) -> usize {
        let to_revoke: Vec<String> = {
            let mut map = self
                .sessions
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let ids: Vec<String> = map
                .iter()
                .filter(|(_, s)| s.user_id == user_id)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &ids {
                map.remove(id);
            }
            ids
        };
        if !to_revoke.is_empty() {
            let now = chrono::Utc::now();
            let exp = Self::revoked_expiry(now);
            let mut rev = self
                .revoked
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if rev.len().saturating_add(to_revoke.len()) >= MAX_MEMORY_DEVICE_SESSIONS {
                Self::prune_revoked_locked(&mut rev, now);
            }
            for id in &to_revoke {
                rev.insert(id.clone(), exp);
            }
        }
        to_revoke.len()
    }
}

#[async_trait]
impl SessionRegistryStore for MemorySessionRegistryStore {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession> {
        Ok(self.register_sync(session))
    }

    async fn touch_session(&self, session_id: &str) -> Result<bool> {
        Ok(self.touch_sync(session_id))
    }

    async fn get_session(&self, session_id: &str) -> Result<Option<DeviceSession>> {
        Ok(self.get_sync(session_id))
    }

    async fn attach_refresh_family(&self, session_id: &str, family_id: &str) -> Result<bool> {
        Ok(self.attach_refresh_family_sync(session_id, family_id))
    }

    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        Ok(self.list_for_user_sync(user_id))
    }

    async fn revoke_session(&self, session_id: &str) -> Result<bool> {
        Ok(self.revoke_sync(session_id))
    }

    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        Ok(self.revoke_others_sync(user_id, keep_session_id))
    }

    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize> {
        Ok(self.revoke_all_sync(user_id))
    }

    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        let now = chrono::Utc::now();
        let rev = self
            .revoked
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(rev.get(session_id).is_some_and(|exp| *exp > now))
    }

    async fn prune_expired(&self) -> Result<usize> {
        let now = chrono::Utc::now();
        // Acquire locks in the same order as register_sync (sessions -> revoked) to avoid deadlock.
        let mut map = self
            .sessions
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rev = self
            .revoked
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        rev.retain(|_, exp| *exp > now);
        Ok(Self::prune_locked(&mut map, &mut rev, now))
    }
}

#[cfg(feature = "database")]
use syathir_orm::SqlExt;

#[cfg(any(feature = "database", feature = "redis"))]
mod stores;
mod tokens;

#[cfg(any(feature = "database", feature = "redis"))]
pub use stores::*;
pub use tokens::*;

#[cfg(test)]
mod tests;
