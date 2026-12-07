//! ACME (Let's Encrypt) TLS configuration descriptor.
//!
//! Holds domain and contact email configuration used by ACME webroot challenge companions
//! or deployment orchestrators.

use std::path::PathBuf;

/// Automated ACME SSL certificate configuration.
#[derive(Debug, Clone)]
pub struct AcmeConfig {
    /// Domain names to request certificates for (e.g. `["example.com", "www.example.com"]`).
    pub domains: Vec<String>,
    /// Contact email address sent to Let's Encrypt for certificate expiry warnings.
    pub contact_email: String,
    /// Directory where issued certificates and account keys are cached on disk.
    pub cache_dir: PathBuf,
    /// Whether to use Let's Encrypt production directory (true) or staging (false).
    pub production: bool,
}

pub const DEFAULT_ACME_CACHE_DIR: &str = "storage/acme";
pub const DEFAULT_ACME_CONTACT_EMAIL: &str = "admin@example.com";

impl AcmeConfig {
    /// Load ACME configuration from environment variables with fail-fast validation.
    /// Requires `ACME_EMAIL` and `ACME_DOMAINS` (comma-separated).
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

        let storage_root = syathir_core::env_or("STORAGE_ROOT", syathir_core::config::DEFAULT_STORAGE_DIR);
        let default_cache = PathBuf::from(storage_root).join("acme");
        let cache_dir = match std::env::var("ACME_CACHE_DIR") {
            Ok(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
            _ => default_cache,
        };
        let production = syathir_core::env_bool("ACME_PRODUCTION", true);

        Ok(Self {
            domains,
            contact_email,
            cache_dir,
            production,
        })
    }

    /// Create new ACME configuration for a primary domain and contact email.
    /// Panics if contact_email or domain is empty.
    pub fn new(domain: impl Into<String>, contact_email: impl Into<String>) -> Self {
        Self::try_new(domain, contact_email).unwrap_or_else(|e| panic!("Invalid AcmeConfig: {e}"))
    }

    /// Try to create new ACME configuration with fail-fast validation.
    pub fn try_new(domain: impl Into<String>, contact_email: impl Into<String>) -> syathir_core::Result<Self> {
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

        let storage_root = syathir_core::env_or("STORAGE_ROOT", syathir_core::config::DEFAULT_STORAGE_DIR);
        let default_cache = PathBuf::from(storage_root).join("acme");
        let cache_dir = match std::env::var("ACME_CACHE_DIR") {
            Ok(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
            _ => default_cache,
        };

        Ok(Self {
            domains: vec![domain],
            contact_email,
            cache_dir,
            production: true,
        })
    }

    /// Add an alternative domain name (SAN).
    pub fn with_alt_domain(mut self, domain: impl Into<String>) -> Self {
        self.domains.push(domain.into());
        self
    }

    /// Set custom cache directory for certificates.
    pub fn cache_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.cache_dir = path.into();
        self
    }

    /// Use Let's Encrypt staging environment for local/staging testing.
    pub fn staging(mut self) -> Self {
        self.production = false;
        self
    }
}

impl Default for AcmeConfig {
    fn default() -> Self {
        let contact_email = syathir_core::env_or("ACME_EMAIL", DEFAULT_ACME_CONTACT_EMAIL);
        let cache_dir = PathBuf::from(syathir_core::env_or(
            "ACME_CACHE_DIR",
            DEFAULT_ACME_CACHE_DIR,
        ));
        let production = syathir_core::env_bool("ACME_PRODUCTION", false);
        Self {
            domains: Vec::new(),
            contact_email,
            cache_dir,
            production,
        }
    }
}

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

/// In-memory & file-based ACME HTTP-01 key authorization storage (RFC 8555 Section 8.3).
#[derive(Debug, Clone, Default)]
pub struct AcmeChallengeStore {
    tokens: Arc<RwLock<HashMap<String, String>>>,
    webroot_dir: Option<PathBuf>,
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
        if token.is_empty() || token.contains('/') || token.contains('\\') || token.contains("..") {
            return None;
        }
        // First check in-memory tokens
        if let Ok(lock) = self.tokens.read() {
            if let Some(val) = lock.get(token) {
                return Some(val.clone());
            }
        }
        // Then check webroot on disk if configured
        if let Some(ref webroot) = self.webroot_dir {
            let challenge_file = webroot.join(".well-known/acme-challenge").join(token);
            if let Ok(content) = std::fs::read_to_string(challenge_file) {
                return Some(content.trim().to_string());
            }
        }
        None
    }

    /// Non-blocking async variant for HTTP handlers (uses `tokio::fs`).
    pub async fn resolve_async(&self, token: &str) -> Option<String> {
        if token.is_empty() || token.contains('/') || token.contains('\\') || token.contains("..") {
            return None;
        }
        if let Ok(lock) = self.tokens.read() {
            if let Some(val) = lock.get(token) {
                return Some(val.clone());
            }
        }
        if let Some(ref webroot) = self.webroot_dir {
            let challenge_file = webroot.join(".well-known/acme-challenge").join(token);
            if let Ok(content) = tokio::fs::read_to_string(challenge_file).await {
                return Some(content.trim().to_string());
            }
        }
        None
    }
}

/// Create an Axum router for RFC 8555 HTTP-01 challenge responder.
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
                    None => (StatusCode::NOT_FOUND, "ACME challenge token not found").into_response(),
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
        let config = AcmeConfig::new("example.com", "dev@example.com")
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
}
