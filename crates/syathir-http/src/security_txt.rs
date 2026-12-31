use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

/// Configuration options for `SecurityTxtConfig` in security txt.
#[derive(Debug, Clone)]
pub struct SecurityTxtConfig {
    pub contacts: Vec<String>,

    pub expires: String,

    pub encryption: Option<String>,

    pub acknowledgements: Option<String>,

    pub preferred_languages: Option<String>,

    pub canonical: Option<String>,

    pub policy: Option<String>,

    pub hiring: Option<String>,
}

impl SecurityTxtConfig {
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

    pub fn add_contact(mut self, contact: impl Into<String>) -> Self {
        self.contacts.push(contact.into());
        self
    }

    pub fn with_encryption(mut self, uri: impl Into<String>) -> Self {
        self.encryption = Some(uri.into());
        self
    }

    pub fn with_acknowledgements(mut self, uri: impl Into<String>) -> Self {
        self.acknowledgements = Some(uri.into());
        self
    }

    pub fn with_preferred_languages(mut self, languages: impl Into<String>) -> Self {
        self.preferred_languages = Some(languages.into());
        self
    }

    pub fn with_canonical(mut self, canonical: impl Into<String>) -> Self {
        self.canonical = Some(canonical.into());
        self
    }

    pub fn with_policy(mut self, policy: impl Into<String>) -> Self {
        self.policy = Some(policy.into());
        self
    }

    pub fn with_hiring(mut self, hiring: impl Into<String>) -> Self {
        self.hiring = Some(hiring.into());
        self
    }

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
