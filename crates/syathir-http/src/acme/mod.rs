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

impl AcmeConfig {
    /// Create new ACME configuration for a primary domain and contact email.
    pub fn new(domain: impl Into<String>, contact_email: impl Into<String>) -> Self {
        Self {
            domains: vec![domain.into()],
            contact_email: contact_email.into(),
            cache_dir: PathBuf::from("storage/acme"),
            production: true,
        }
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
        Self {
            domains: Vec::new(),
            contact_email: "admin@localhost".into(),
            cache_dir: PathBuf::from("storage/acme"),
            production: false,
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
