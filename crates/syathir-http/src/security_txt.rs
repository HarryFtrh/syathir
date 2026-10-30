//! IETF RFC 9116 — A File Format to Aid in Security Vulnerability Disclosure (`security.txt`).
//!
//! Provides automated rendering of `/.well-known/security.txt` and `/security.txt`
//! according to official RFC 9116 specification.

use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

/// RFC 9116 `security.txt` configuration builder and descriptor.
#[derive(Debug, Clone)]
pub struct SecurityTxtConfig {
    /// Contact URIs for security reports (e.g. `mailto:security@example.com` or `https://example.com/security`).
    pub contacts: Vec<String>,
    /// Expiration date in RFC 3339 format (e.g. `2027-12-31T23:59:59Z`). Required by RFC 9116.
    pub expires: String,
    /// Optional URI to public encryption key (e.g. PGP key URI).
    pub encryption: Option<String>,
    /// Optional URI to security acknowledgements / hall of fame.
    pub acknowledgements: Option<String>,
    /// Optional comma-separated language tags (e.g. `"en, id"`).
    pub preferred_languages: Option<String>,
    /// Optional canonical URI where security.txt is hosted.
    pub canonical: Option<String>,
    /// Optional URI to vulnerability disclosure policy.
    pub policy: Option<String>,
    /// Optional URI to security job openings.
    pub hiring: Option<String>,
}

impl SecurityTxtConfig {
    /// Create a new `SecurityTxtConfig` with required fields.
    pub fn new(contact: impl Into<String>, expires: impl Into<String>) -> Self {
        Self {
            contacts: vec![contact.into()],
            expires: expires.into(),
            encryption: None,
            acknowledgements: None,
            preferred_languages: None,
            canonical: None,
            policy: None,
            hiring: None,
        }
    }

    /// Add an additional contact URI.
    pub fn add_contact(mut self, contact: impl Into<String>) -> Self {
        self.contacts.push(contact.into());
        self
    }

    /// Set encryption key URI.
    pub fn with_encryption(mut self, uri: impl Into<String>) -> Self {
        self.encryption = Some(uri.into());
        self
    }

    /// Set acknowledgements URI.
    pub fn with_acknowledgements(mut self, uri: impl Into<String>) -> Self {
        self.acknowledgements = Some(uri.into());
        self
    }

    /// Set preferred languages (e.g. `"en, id"`).
    pub fn with_preferred_languages(mut self, languages: impl Into<String>) -> Self {
        self.preferred_languages = Some(languages.into());
        self
    }

    /// Set canonical URI.
    pub fn with_canonical(mut self, canonical: impl Into<String>) -> Self {
        self.canonical = Some(canonical.into());
        self
    }

    /// Set disclosure policy URI.
    pub fn with_policy(mut self, policy: impl Into<String>) -> Self {
        self.policy = Some(policy.into());
        self
    }

    /// Set hiring URI.
    pub fn with_hiring(mut self, hiring: impl Into<String>) -> Self {
        self.hiring = Some(hiring.into());
        self
    }

    /// Render standard RFC 9116 text/plain representation.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for contact in &self.contacts {
            out.push_str(&format!("Contact: {contact}\n"));
        }
        out.push_str(&format!("Expires: {}\n", self.expires));

        if let Some(ref enc) = self.encryption {
            out.push_str(&format!("Encryption: {enc}\n"));
        }
        if let Some(ref ack) = self.acknowledgements {
            out.push_str(&format!("Acknowledgements: {ack}\n"));
        }
        if let Some(ref lang) = self.preferred_languages {
            out.push_str(&format!("Preferred-Languages: {lang}\n"));
        }
        if let Some(ref can) = self.canonical {
            out.push_str(&format!("Canonical: {can}\n"));
        }
        if let Some(ref pol) = self.policy {
            out.push_str(&format!("Policy: {pol}\n"));
        }
        if let Some(ref hir) = self.hiring {
            out.push_str(&format!("Hiring: {hir}\n"));
        }

        out
    }
}

/// Create an Axum router mounting `/.well-known/security.txt` and legacy `/security.txt`.
pub fn security_txt_router(config: SecurityTxtConfig) -> Router {
    let body = config.render();
    let handler = move || {
        let content = body.clone();
        async move {
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                content,
            )
                .into_response()
        }
    };

    Router::new()
        .route("/.well-known/security.txt", get(handler.clone()))
        .route("/security.txt", get(handler))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_security_txt_rendering() {
        let config = SecurityTxtConfig::new("mailto:security@syathir.dev", "2027-12-31T23:59:59Z")
            .with_canonical("https://syathir.dev/.well-known/security.txt")
            .with_policy("https://syathir.dev/security-policy")
            .with_preferred_languages("en, id");

        let rendered = config.render();
        assert!(rendered.contains("Contact: mailto:security@syathir.dev\n"));
        assert!(rendered.contains("Expires: 2027-12-31T23:59:59Z\n"));
        assert!(rendered.contains("Canonical: https://syathir.dev/.well-known/security.txt\n"));
        assert!(rendered.contains("Policy: https://syathir.dev/security-policy\n"));
        assert!(rendered.contains("Preferred-Languages: en, id\n"));
    }
}
