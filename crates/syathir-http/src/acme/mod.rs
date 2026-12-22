//! ACME HTTP-01 challenge endpoint (`/.well-known/acme-challenge/{token}`) and
//! configuration descriptor for reverse-proxy / external ACME agents (e.g. Certbot, Caddy, Traefik).
//!
//! Note: This module does **not** implement an automatic ACME TLS certificate issuance or renewal
//! client; it provides the HTTP-01 challenge responder and domain/contact configuration metadata.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AcmeConfig {
    pub domains: Vec<String>,

    pub contact_email: String,

    pub cache_dir: PathBuf,

    pub production: bool,
}

pub const DEFAULT_ACME_CACHE_DIR: &str = "storage/acme";
pub const DEFAULT_ACME_CONTACT_EMAIL: &str = "admin@example.com";

pub fn resolve_acme_cache_dir() -> PathBuf {
    let storage_root =
        syathir_core::env_or("STORAGE_ROOT", syathir_core::config::DEFAULT_STORAGE_DIR);
    let default_cache = PathBuf::from(storage_root).join("acme");
    match std::env::var("ACME_CACHE_DIR") {
        Ok(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
        _ => default_cache,
    }
}

impl AcmeConfig {
    pub fn from_env() -> syathir_core::Result<Self> {
        let contact_email = syathir_core::env_required("ACME_EMAIL")?;
        let domains_str = syathir_core::env_required("ACME_DOMAINS")?;
        let domains: Vec<String> = domains_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        if domains.is_empty() {
            return Err(syathir_core::SyathirError::Config(
                "ACME_DOMAINS must contain at least one valid domain".into(),
            ));
        }

        let cache_dir = resolve_acme_cache_dir();
        let production = syathir_core::env_bool("ACME_PRODUCTION", true);

        Ok(Self {
            domains,
            contact_email,
            cache_dir,
            production,
        })
    }

    #[deprecated(
        since = "3.1.0",
        note = "Use `AcmeConfig::try_new()` instead to avoid panicking on invalid input."
    )]
    pub fn new(domain: impl Into<String>, contact_email: impl Into<String>) -> Self {
        Self::try_new(domain, contact_email).unwrap_or_else(|e| panic!("Invalid AcmeConfig: {e}"))
    }

    pub fn try_new(
        domain: impl Into<String>,
        contact_email: impl Into<String>,
    ) -> syathir_core::Result<Self> {
        let domain = domain.into();
        let contact_email = contact_email.into();
        if domain.trim().is_empty() {
            return Err(syathir_core::SyathirError::Config(
                "ACME domain cannot be empty".into(),
            ));
        }
        if contact_email.trim().is_empty() {
            return Err(syathir_core::SyathirError::Config(
                "ACME contact_email is required and cannot be empty".into(),
            ));
        }

        let cache_dir = resolve_acme_cache_dir();

        Ok(Self {
            domains: vec![domain],
            contact_email,
            cache_dir,
            production: true,
        })
    }

    pub fn with_alt_domain(mut self, domain: impl Into<String>) -> Self {
        self.domains.push(domain.into());
        self
    }

    pub fn cache_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.cache_dir = path.into();
        self
    }

    pub fn staging(mut self) -> Self {
        self.production = false;
        self
    }
}

impl Default for AcmeConfig {
    fn default() -> Self {
        let contact_email = syathir_core::env_or("ACME_EMAIL", DEFAULT_ACME_CONTACT_EMAIL);
        let cache_dir = resolve_acme_cache_dir();
        let production = syathir_core::env_bool("ACME_PRODUCTION", false);
        Self {
            domains: Vec::new(),
            contact_email,
            cache_dir,
            production,
        }
    }
}

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Default)]
pub struct AcmeChallengeStore {
    tokens: Arc<RwLock<HashMap<String, String>>>,
    webroot_dir: Option<PathBuf>,
}

const MAX_ACME_CHALLENGE_BYTES: usize = 4096;

fn is_valid_acme_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 256
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn read_challenge_file_bounded(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_ACME_CHALLENGE_BYTES as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_ACME_CHALLENGE_BYTES));
    file.take((MAX_ACME_CHALLENGE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_ACME_CHALLENGE_BYTES {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    Some(text.trim().to_string())
}

async fn read_challenge_file_bounded_async(path: &std::path::Path) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.ok()?;
    let meta = file.metadata().await.ok()?;
    if !meta.is_file() || meta.len() > MAX_ACME_CHALLENGE_BYTES as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_ACME_CHALLENGE_BYTES));
    file.take((MAX_ACME_CHALLENGE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .await
        .ok()?;
    if buf.len() > MAX_ACME_CHALLENGE_BYTES {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    Some(text.trim().to_string())
}

impl AcmeChallengeStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_webroot(path: impl Into<PathBuf>) -> Self {
        Self {
            tokens: Arc::new(RwLock::new(HashMap::new())),
            webroot_dir: Some(path.into()),
        }
    }

    pub fn register(&self, token: impl Into<String>, key_auth: impl Into<String>) {
        if let Ok(mut lock) = self.tokens.write() {
            lock.insert(token.into(), key_auth.into());
        }
    }

    pub fn unregister(&self, token: &str) {
        if let Ok(mut lock) = self.tokens.write() {
            lock.remove(token);
        }
    }

    pub fn resolve(&self, token: &str) -> Option<String> {
        if !is_valid_acme_token(token) {
            return None;
        }

        if let Ok(lock) = self.tokens.read() {
            if let Some(val) = lock.get(token) {
                return Some(val.clone());
            }
        }

        if let Some(ref webroot) = self.webroot_dir {
            let challenge_file = webroot.join(".well-known/acme-challenge").join(token);
            return read_challenge_file_bounded(&challenge_file);
        }
        None
    }

    pub async fn resolve_async(&self, token: &str) -> Option<String> {
        if !is_valid_acme_token(token) {
            return None;
        }
        if let Ok(lock) = self.tokens.read() {
            if let Some(val) = lock.get(token) {
                return Some(val.clone());
            }
        }
        if let Some(ref webroot) = self.webroot_dir {
            let challenge_file = webroot.join(".well-known/acme-challenge").join(token);
            return read_challenge_file_bounded_async(&challenge_file).await;
        }
        None
    }
}

pub fn acme_challenge_router(store: AcmeChallengeStore) -> Router {
    Router::new().route(
        "/.well-known/acme-challenge/{token}",
        get(move |Path(token): Path<String>| {
            let store = store.clone();
            async move {
                match store.resolve_async(&token).await {
                    Some(key_auth) => (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                        key_auth,
                    )
                        .into_response(),
                    None => {
                        (StatusCode::NOT_FOUND, "ACME challenge token not found").into_response()
                    }
                }
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_acme_config_builder() {
        let config = AcmeConfig::try_new("example.com", "dev@example.com")
            .unwrap()
            .with_alt_domain("api.example.com")
            .staging();

        assert_eq!(config.domains.len(), 2);
        assert_eq!(config.domains[0], "example.com");
        assert_eq!(config.domains[1], "api.example.com");
        assert_eq!(config.contact_email, "dev@example.com");
        assert!(!config.production);
    }

    #[test]
    fn test_acme_challenge_store() {
        let store = AcmeChallengeStore::new();
        store.register("test-token-123", "test-token-123.auth-key-456");
        assert_eq!(
            store.resolve("test-token-123"),
            Some("test-token-123.auth-key-456".to_string())
        );
        assert_eq!(store.resolve("unknown-token"), None);

        store.unregister("test-token-123");
        assert_eq!(store.resolve("test-token-123"), None);
    }

    #[tokio::test]
    async fn test_acme_token_charset_and_file_size_cap() {
        let dir = tempfile::tempdir().unwrap();
        let challenge_dir = dir.path().join(".well-known/acme-challenge");
        std::fs::create_dir_all(&challenge_dir).unwrap();
        std::fs::write(challenge_dir.join("valid_token-01"), "  key-auth-ok  \n").unwrap();
        std::fs::write(
            challenge_dir.join("oversized_token"),
            vec![b'a'; MAX_ACME_CHALLENGE_BYTES + 1],
        )
        .unwrap();

        let store = AcmeChallengeStore::with_webroot(dir.path());
        assert_eq!(
            store.resolve("valid_token-01"),
            Some("key-auth-ok".to_string())
        );
        assert_eq!(
            store.resolve_async("valid_token-01").await,
            Some("key-auth-ok".to_string())
        );
        assert_eq!(store.resolve("oversized_token"), None);
        assert_eq!(store.resolve_async("oversized_token").await, None);

        for invalid in ["", "../secret", "bad.token", "has space", "a/b", "a\\b"] {
            assert_eq!(store.resolve(invalid), None);
            assert_eq!(store.resolve_async(invalid).await, None);
        }
    }
}
