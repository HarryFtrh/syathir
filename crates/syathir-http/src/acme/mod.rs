//! Automated ACME (Let's Encrypt) TLS certificate management (Salvo-inspired architecture).
//!
//! Enables standalone, zero-reverse-proxy deployments with automatic SSL provisioning
//! on ports 80 and 443.

use std::path::PathBuf;

/// Automated ACME SSL certificate configuration.
#[derive(Debug, Clone)]
pub struct AcmeConfig {
    /// Domain names to request certificates for (e.g. `["velora.co.id", "www.velora.co.id"]`).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_acme_config_builder() {
        let config = AcmeConfig::new("velora.co.id", "dev@velora.co.id")
            .with_alt_domain("api.velora.co.id")
            .staging();

        assert_eq!(config.domains.len(), 2);
        assert_eq!(config.domains[0], "velora.co.id");
        assert_eq!(config.domains[1], "api.velora.co.id");
        assert_eq!(config.contact_email, "dev@velora.co.id");
        assert!(!config.production);
    }
}
