//! SaaS & ERP auth primitives:
//! - Device/Session tracking & per-device revocation ([`DeviceSession`], [`SessionRegistry`])
//! - Audited support impersonation ([`ImpersonationContext`], [`ImpersonationAuditEvent`])
//! - HMAC-signed Magic Link & Email Verification tokens (constant-time verified, zero DB required)

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

/// Metadata for an active authenticated device session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceSession {
    pub session_id: String,
    pub user_id: i64,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub scopes: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_used_at: chrono::DateTime<chrono::Utc>,
}

/// Thread-safe device/session registry supporting multi-device listing, touch, and selective revocation.
#[derive(Clone, Default)]
pub struct SessionRegistry {
    sessions: Arc<RwLock<HashMap<String, DeviceSession>>>,
}

impl SessionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a newly authenticated device session.
    pub fn register(
        &self,
        session_id: impl Into<String>,
        user_id: i64,
        ip_address: Option<String>,
        user_agent: Option<String>,
        scopes: Vec<String>,
    ) -> DeviceSession {
        let now = chrono::Utc::now();
        let rec = DeviceSession {
            session_id: session_id.into(),
            user_id,
            ip_address,
            user_agent,
            scopes,
            created_at: now,
            last_used_at: now,
        };
        self.sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(rec.session_id.clone(), rec.clone());
        rec
    }

    /// Update `last_used_at` for an active session.
    pub fn touch(&self, session_id: &str) -> bool {
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = map.get_mut(session_id) {
            s.last_used_at = chrono::Utc::now();
            true
        } else {
            false
        }
    }

    /// List all active sessions for `user_id`.
    pub fn list_for_user(&self, user_id: i64) -> Vec<DeviceSession> {
        self.sessions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|s| s.user_id == user_id)
            .cloned()
            .collect()
    }

    /// Revoke a single device session by ID.
    pub fn revoke(&self, session_id: &str) -> bool {
        self.sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
            .is_some()
    }

    /// Revoke all sessions for `user_id` except `keep_session_id` (useful for "Log out other devices").
    pub fn revoke_others(&self, user_id: i64, keep_session_id: &str) -> usize {
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        let before = map.len();
        map.retain(|id, s| s.user_id != user_id || id == keep_session_id);
        before - map.len()
    }
}

/// Audited impersonation context when an admin/support actor operates as another user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpersonationContext {
    pub actor_user_id: i64,
    pub target_user_id: i64,
    pub reason: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
}

/// Structured audit record emitted when impersonation starts or ends.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpersonationAuditEvent {
    pub action: String,
    pub actor_user_id: i64,
    pub target_user_id: i64,
    pub reason: String,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

impl ImpersonationContext {
    pub fn start(actor_user_id: i64, target_user_id: i64, reason: impl Into<String>) -> (Self, ImpersonationAuditEvent) {
        let now = chrono::Utc::now();
        let reason_str = reason.into();
        let ctx = Self {
            actor_user_id,
            target_user_id,
            reason: reason_str.clone(),
            started_at: now,
        };
        let event = ImpersonationAuditEvent {
            action: "impersonation.started".to_string(),
            actor_user_id,
            target_user_id,
            reason: reason_str,
            timestamp: now,
        };
        (ctx, event)
    }

    pub fn stop(&self) -> ImpersonationAuditEvent {
        ImpersonationAuditEvent {
            action: "impersonation.stopped".to_string(),
            actor_user_id: self.actor_user_id,
            target_user_id: self.target_user_id,
            reason: self.reason.clone(),
            timestamp: chrono::Utc::now(),
        }
    }
}

fn sign_purpose_token(purpose: &str, subject: &str, ttl_secs: u64, secret: &str) -> Result<String> {
    let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
    let exp = chrono::Utc::now().timestamp().saturating_add(ttl_i64);
    let encoded_subject = URL_SAFE_NO_PAD.encode(subject.as_bytes());
    let payload = format!("{purpose}|{encoded_subject}|{exp}");
    let encoded_payload = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| SyathirError::Config("Invalid signing secret".into()))?;
    mac.update(encoded_payload.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{encoded_payload}.{sig}"))
}

fn verify_purpose_token(purpose: &str, token: &str, secret: &str) -> Result<String> {
    let (encoded_payload, encoded_sig) = token
        .split_once('.')
        .ok_or(SyathirError::Unauthorized)?;
    let provided_sig = URL_SAFE_NO_PAD
        .decode(encoded_sig)
        .map_err(|_| SyathirError::Unauthorized)?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| SyathirError::Config("Invalid signing secret".into()))?;
    mac.update(encoded_payload.as_bytes());
    let expected_sig = mac.finalize().into_bytes();
    if provided_sig.len() != expected_sig.len()
        || !bool::from(provided_sig.ct_eq(expected_sig.as_slice()))
    {
        return Err(SyathirError::Unauthorized);
    }

    let raw = URL_SAFE_NO_PAD
        .decode(encoded_payload)
        .map_err(|_| SyathirError::Unauthorized)?;
    let payload = String::from_utf8(raw).map_err(|_| SyathirError::Unauthorized)?;
    let mut parts = payload.splitn(3, '|');
    let tok_purpose = parts.next().ok_or(SyathirError::Unauthorized)?;
    let encoded_subject = parts.next().ok_or(SyathirError::Unauthorized)?;
    let exp: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(SyathirError::Unauthorized)?;

    if tok_purpose != purpose || chrono::Utc::now().timestamp() > exp {
        return Err(SyathirError::Unauthorized);
    }
    let subject_bytes = URL_SAFE_NO_PAD
        .decode(encoded_subject)
        .map_err(|_| SyathirError::Unauthorized)?;
    String::from_utf8(subject_bytes).map_err(|_| SyathirError::Unauthorized)
}

/// Generate a time-limited, HMAC-signed passwordless magic-link token for `email`.
pub fn generate_magic_link_token(email: &str, ttl_secs: u64, secret: &str) -> Result<String> {
    sign_purpose_token("magic_link", email, ttl_secs, secret)
}

/// Verify a magic-link token and return the authenticated email address.
pub fn verify_magic_link_token(token: &str, secret: &str) -> Result<String> {
    verify_purpose_token("magic_link", token, secret)
}

/// Generate a time-limited, HMAC-signed email verification token for `email`.
pub fn generate_email_verification_token(
    email: &str,
    ttl_secs: u64,
    secret: &str,
) -> Result<String> {
    sign_purpose_token("email_verify", email, ttl_secs, secret)
}

/// Verify an email verification token and return the verified email address.
pub fn verify_email_verification_token(token: &str, secret: &str) -> Result<String> {
    verify_purpose_token("email_verify", token, secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_session_registry_tracks_and_revokes_other_devices() {
        let reg = SessionRegistry::new();
        reg.register("sess-1", 42, Some("10.0.0.1".into()), Some("Chrome".into()), vec!["read".into()]);
        reg.register("sess-2", 42, Some("10.0.0.2".into()), Some("Safari".into()), vec!["read".into(), "write".into()]);
        reg.register("sess-3", 99, None, None, vec![]);

        assert_eq!(reg.list_for_user(42).len(), 2);
        assert!(reg.touch("sess-1"));
        assert_eq!(reg.revoke_others(42, "sess-1"), 1);
        assert_eq!(reg.list_for_user(42).len(), 1);
        assert_eq!(reg.list_for_user(99).len(), 1);
        assert!(reg.revoke("sess-1"));
        assert!(reg.list_for_user(42).is_empty());
    }

    #[test]
    fn impersonation_emits_start_and_stop_audit_events() {
        let (ctx, start_ev) = ImpersonationContext::start(1, 77, "Support ticket #1042");
        assert_eq!(start_ev.action, "impersonation.started");
        assert_eq!(start_ev.actor_user_id, 1);
        assert_eq!(start_ev.target_user_id, 77);

        let stop_ev = ctx.stop();
        assert_eq!(stop_ev.action, "impersonation.stopped");
        assert_eq!(stop_ev.reason, "Support ticket #1042");
    }

    #[test]
    fn magic_link_and_email_verification_tokens_are_purpose_isolated() {
        let secret = "super-secret-32-byte-signing-key-for-tests";
        let magic = generate_magic_link_token("alice@example.com", 300, secret).unwrap();
        assert_eq!(verify_magic_link_token(&magic, secret).unwrap(), "alice@example.com");
        // Must not be accepted as an email verification token (purpose separation)
        assert!(verify_email_verification_token(&magic, secret).is_err());

        let verify = generate_email_verification_token("bob@example.com", 300, secret).unwrap();
        assert_eq!(verify_email_verification_token(&verify, secret).unwrap(), "bob@example.com");
        assert!(verify_magic_link_token(&verify, secret).is_err());
        assert!(verify_email_verification_token(&verify, "wrong-secret").is_err());
    }
}
