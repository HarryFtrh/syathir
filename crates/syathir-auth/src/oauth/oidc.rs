use serde_json::Value;
use syathir_core::{Result, SyathirError};

use super::OAuth;
#[cfg(feature = "oauth")]
use super::{providers::read_oauth_json_bounded, SafeOAuthDnsResolver};

impl OAuth {
    /// Build an `OAuth` client from a parsed OpenID Connect Discovery JSON document
    /// (`/.well-known/openid-configuration`, compatible with Keycloak, Okta, Auth0, Cognito, Authentik).
    pub fn from_oidc_discovery_doc(
        doc: &Value,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Result<Self> {
        let extract_url = |field: &str| -> Result<String> {
            let raw = doc
                .get(field)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    SyathirError::Config(format!(
                        "OIDC discovery document missing required '{field}'"
                    ))
                })?;
            if syathir_core::is_production_like() {
                if !raw.starts_with("https://") {
                    return Err(SyathirError::Config(format!(
                        "OIDC discovery '{field}' must use https:// in production/staging"
                    )));
                }
            } else if !raw.starts_with("https://") && !raw.starts_with("http://") {
                return Err(SyathirError::Config(format!(
                    "OIDC discovery '{field}' must be an http(s):// URL"
                )));
            }
            Ok(raw.to_string())
        };

        let auth_url = extract_url("authorization_endpoint")?;
        let token_url = extract_url("token_endpoint")?;
        let userinfo_url = extract_url("userinfo_endpoint")?;

        Self::try_custom(
            client_id,
            client_secret,
            redirect_uri,
            auth_url,
            token_url,
            userinfo_url,
        )
    }

    /// Automatically discover OAuth2/OIDC endpoints by fetching
    /// `{issuer_url}/.well-known/openid-configuration`.
    #[cfg(feature = "oauth")]
    pub async fn discover_oidc(
        issuer_url: impl AsRef<str>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Result<Self> {
        let issuer = issuer_url.as_ref().trim().trim_end_matches('/');
        if syathir_core::is_production_like() && !issuer.starts_with("https://") {
            return Err(SyathirError::Config(
                "OIDC issuer_url must use https:// in production/staging".into(),
            ));
        }
        if !issuer.starts_with("https://") && !issuer.starts_with("http://") {
            return Err(SyathirError::Config(
                "OIDC issuer_url must start with https:// or http://".into(),
            ));
        }
        let expected_issuer = issuer
            .strip_suffix("/.well-known/openid-configuration")
            .unwrap_or(issuer);
        let discovery_url = if issuer.ends_with("/.well-known/openid-configuration") {
            issuer.to_string()
        } else {
            format!("{issuer}/.well-known/openid-configuration")
        };
        syathir_core::proxy::validate_outbound_url(&discovery_url)?;
        static OIDC_HTTP_CLIENT: std::sync::OnceLock<Option<reqwest::Client>> =
            std::sync::OnceLock::new();
        let client = OIDC_HTTP_CLIENT
            .get_or_init(|| {
                let timeout_secs = syathir_core::env_parse("OAUTH_HTTP_TIMEOUT_SECS", 10u64)
                    .unwrap_or(10)
                    .max(1);
                reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(timeout_secs))
                    .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .ok()
            })
            .clone()
            .ok_or_else(|| SyathirError::Internal("OIDC HTTP client init failed".into()))?;
        let resp =
            client.get(&discovery_url).send().await.map_err(|e| {
                SyathirError::Internal(format!("OIDC discovery request failed: {e}"))
            })?;
        if !resp.status().is_success() {
            return Err(SyathirError::Config(format!(
                "OIDC discovery endpoint returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let doc: Value = read_oauth_json_bounded(resp, "OIDC discovery JSON")
            .await
            .map_err(|e| SyathirError::Config(e.to_string()))?;
        let doc_issuer = doc
            .get("issuer")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().trim_end_matches('/'))
            .ok_or_else(|| {
                SyathirError::Config("OIDC discovery document missing required 'issuer'".into())
            })?;
        if doc_issuer != expected_issuer {
            return Err(SyathirError::Config(format!(
                "OIDC discovery issuer mismatch: expected '{expected_issuer}', got '{doc_issuer}'"
            )));
        }
        Self::from_oidc_discovery_doc(&doc, client_id, client_secret, redirect_uri)
    }
}
