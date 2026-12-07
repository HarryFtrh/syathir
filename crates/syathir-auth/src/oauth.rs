//! OAuth: OAuth2 social authentication client (Google & GitHub).
//!
//! Provides an ergonomic OAuth2 social login API with state verification.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};

/// Standardized social user profile returned after OAuth2 token exchange.
#[derive(Clone, Serialize, Deserialize)]
pub struct SocialUser {
    pub id: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub token: String,
    pub raw: Value,
}

impl std::fmt::Debug for SocialUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocialUser")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("email", &self.email)
            .field("avatar_url", &self.avatar_url)
            .field("token", &"[REDACTED]")
            .field("raw", &"[REDACTED]")
            .finish()
    }
}

/// Supported social authentication providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SocialProvider {
    Google,
    GitHub,
    Custom {
        auth_url: String,
        token_url: String,
        userinfo_url: String,
    },
}

/// OAuth OAuth2 coordinator.
#[derive(Clone)]
pub struct OAuth {
    provider: SocialProvider,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    scopes: Vec<String>,
    #[cfg(feature = "oauth")]
    client: reqwest::Client,
}

impl std::fmt::Debug for OAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuth")
            .field("provider", &self.provider)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("redirect_uri", &self.redirect_uri)
            .field("scopes", &self.scopes)
            .finish()
    }
}

#[cfg(feature = "oauth")]
struct SafeOAuthDnsResolver;

#[cfg(feature = "oauth")]
impl reqwest::dns::Resolve for SafeOAuthDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let mut safe_addrs: Vec<std::net::SocketAddr> = Vec::new();
            for sock in addrs {
                if syathir_core::proxy::is_private_or_reserved_ip(&sock.ip()) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "SSRF protection: OAuth endpoint '{host}' resolved to private/reserved IP '{}'",
                            sock.ip()
                        ),
                    )) as Box<dyn std::error::Error + Send + Sync>);
                }
                safe_addrs.push(sock);
            }
            if safe_addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    format!("SSRF protection: OAuth endpoint '{host}' resolved to no addresses"),
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(safe_addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

impl OAuth {
    /// Construct a new `OAuth` instance for the given provider.
    ///
    /// Uses connection-time SSRF DNS validation and disables HTTP redirects so OAuth2
    /// `client_secret` and `access_token` credentials are never leaked to redirect targets.
    pub fn new(
        provider: SocialProvider,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> Self {
        #[cfg(feature = "oauth")]
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            provider,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes,
            #[cfg(feature = "oauth")]
            client,
        }
    }

    /// Generate a cryptographically random CSRF `state` token for OAuth2 authorization redirects.
    pub fn generate_state() -> String {
        crate::token::generate_secure_token()
    }

    /// Generate an RFC 7636 PKCE `(code_verifier, code_challenge)` pair using `S256` (SHA-256 + base64url).
    pub fn generate_pkce() -> (String, String) {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let verifier = crate::token::generate_secure_token();
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        (verifier, challenge)
    }

    /// Verify the returned OAuth2 `state` parameter against the expected session state using constant-time comparison.
    pub fn verify_state(expected: &str, actual: &str) -> Result<()> {
        if expected.is_empty()
            || actual.is_empty()
            || !crate::provider::constant_time_compare(expected, actual)
        {
            return Err(SyathirError::Unauthorized);
        }
        Ok(())
    }

    /// Create Google OAuth2 client.
    pub fn google(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self::new(
            SocialProvider::Google,
            client_id,
            client_secret,
            redirect_uri,
            vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
        )
    }

    /// Create GitHub OAuth2 client.
    pub fn github(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self::new(
            SocialProvider::GitHub,
            client_id,
            client_secret,
            redirect_uri,
            vec!["read:user".to_string(), "user:email".to_string()],
        )
    }

    /// Create a custom generic OAuth2 / OpenID Connect (OIDC) client.
    pub fn custom(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        auth_url: impl Into<String>,
        token_url: impl Into<String>,
        userinfo_url: impl Into<String>,
    ) -> Self {
        Self::new(
            SocialProvider::Custom {
                auth_url: auth_url.into(),
                token_url: token_url.into(),
                userinfo_url: userinfo_url.into(),
            },
            client_id,
            client_secret,
            redirect_uri,
            vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
        )
    }

    /// Override OAuth2 scopes.
    pub fn with_scopes(mut self, scopes: Vec<String>) -> Self {
        self.scopes = scopes;
        self
    }

    /// Return the configured OAuth2 client ID.
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// Return the configured OAuth2 client secret.
    pub fn client_secret(&self) -> &str {
        &self.client_secret
    }

    /// Return the configured OAuth2 redirect URI.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Generate authorization redirect URL for client browser.
    pub fn redirect_url(&self, state: &str) -> String {
        let scope_str = self.scopes.join(" ");
        match self.provider {
            SocialProvider::Google => {
                format!(
                    "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&access_type=online",
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(&self.redirect_uri),
                    urlencoding::encode(&scope_str),
                    urlencoding::encode(state)
                )
            }
            SocialProvider::GitHub => {
                format!(
                    "https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}&scope={}&state={}",
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(&self.redirect_uri),
                    urlencoding::encode(&scope_str),
                    urlencoding::encode(state)
                )
            }
            SocialProvider::Custom { ref auth_url, .. } => {
                let sep = if auth_url.contains('?') { "&" } else { "?" };
                format!(
                    "{auth_url}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(&self.redirect_uri),
                    urlencoding::encode(&scope_str),
                    urlencoding::encode(state)
                )
            }
        }
    }

    /// Generate authorization redirect URL with RFC 7636 PKCE (`S256`) challenge.
    pub fn redirect_url_with_pkce(&self, state: &str, code_challenge: &str) -> String {
        let base = self.redirect_url(state);
        format!(
            "{base}&code_challenge={}&code_challenge_method=S256",
            urlencoding::encode(code_challenge)
        )
    }

    /// Exchange authorization `code` for an access token and fetch user profile.
    #[cfg(feature = "oauth")]
    pub async fn user_from_code(&self, code: &str) -> Result<SocialUser> {
        self.user_from_code_internal(code, None).await
    }

    /// Exchange authorization `code` with RFC 7636 PKCE `code_verifier` and fetch user profile.
    #[cfg(feature = "oauth")]
    pub async fn user_from_code_with_pkce(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<SocialUser> {
        self.user_from_code_internal(code, Some(code_verifier)).await
    }

    #[cfg(feature = "oauth")]
    async fn user_from_code_internal(
        &self,
        code: &str,
        code_verifier: Option<&str>,
    ) -> Result<SocialUser> {
        let http = &self.client;

        match self.provider {
            SocialProvider::Google => self.fetch_google_user(http, code, code_verifier).await,
            SocialProvider::GitHub => self.fetch_github_user(http, code, code_verifier).await,
            SocialProvider::Custom {
                ref token_url,
                ref userinfo_url,
                ..
            } => {
                syathir_core::proxy::validate_outbound_url(token_url)?;
                syathir_core::proxy::validate_outbound_url(userinfo_url)?;
                self.fetch_custom_user(http, code, code_verifier, token_url, userinfo_url)
                    .await
            }
        }
    }

    #[cfg(feature = "oauth")]
    async fn fetch_custom_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        code_verifier: Option<&str>,
        token_url: &str,
        userinfo_url: &str,
    ) -> Result<SocialUser> {
        let mut params = vec![
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
            ("grant_type", "authorization_code"),
        ];
        if let Some(verifier) = code_verifier {
            params.push(("code_verifier", verifier));
        }

        let token_resp = http
            .post(token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OAuth2 token exchange network error: {}", e.without_url())))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse token response JSON: {}", e.without_url())))?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile = http
            .get(userinfo_url)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OAuth2 userinfo fetch error: {}", e.without_url())))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse userinfo JSON: {}", e.without_url())))?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());
        // Only trust verified emails from custom OIDC/OAuth2 providers to prevent account takeover.
        let email = if profile["email_verified"].as_bool() == Some(true) {
            profile["email"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        } else {
            None
        };
        let avatar_url = profile["picture"]
            .as_str()
            .or_else(|| profile["avatar_url"].as_str())
            .map(|s| s.to_string());

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }

    #[cfg(feature = "oauth")]
    async fn fetch_google_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        code_verifier: Option<&str>,
    ) -> Result<SocialUser> {
        let mut params = vec![
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
            ("grant_type", "authorization_code"),
        ];
        if let Some(verifier) = code_verifier {
            params.push(("code_verifier", verifier));
        }

        let token_resp = http
            .post("https://oauth2.googleapis.com/token")
            .form(&params)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Google token exchange network error: {}", e.without_url())))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse Google token JSON: {}", e.without_url())))?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile = http
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Google profile fetch error: {}", e.without_url())))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse Google profile JSON: {}", e.without_url())))?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());
        // Only trust verified emails to prevent account takeover from unverified provider claims
        let email = if profile["email_verified"].as_bool() == Some(true) {
            profile["email"].as_str().map(|s| s.to_string())
        } else {
            None
        };
        let avatar_url = profile["picture"].as_str().map(|s| s.to_string());

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }

    #[cfg(feature = "oauth")]
    async fn fetch_github_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        code_verifier: Option<&str>,
    ) -> Result<SocialUser> {
        let mut params = vec![
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
        ];
        if let Some(verifier) = code_verifier {
            params.push(("code_verifier", verifier));
        }

        let token_resp = http
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .form(&params)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("GitHub token exchange network error: {}", e.without_url())))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse GitHub token JSON: {}", e.without_url())))?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile = http
            .get("https://api.github.com/user")
            .header("User-Agent", "Syathir-OAuth")
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("GitHub profile fetch error: {}", e.without_url())))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse GitHub profile JSON: {}", e.without_url())))?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());

        // Always verify GitHub email via `/user/emails` (`verified == true`) instead of trusting
        // the public `profile["email"]` field which can be unverified.
        let mut email = None;
        if let Ok(resp) = http
            .get("https://api.github.com/user/emails")
            .header("User-Agent", "Syathir-OAuth")
            .header("Accept", "application/json")
            .bearer_auth(&access_token)
            .send()
            .await
        {
            if let Ok(emails) = resp.json::<Vec<Value>>().await {
                email = emails
                    .iter()
                    .find(|e| {
                        e["primary"].as_bool().unwrap_or(false)
                            && e["verified"].as_bool().unwrap_or(false)
                    })
                    .or_else(|| {
                        emails
                            .iter()
                            .find(|e| e["verified"].as_bool().unwrap_or(false))
                    })
                    .and_then(|e| e["email"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
            }
        }

        let avatar_url = profile["avatar_url"].as_str().map(|s| s.to_string());

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }
}

/// Extract and validate the provider user ID from a JSON profile payload.
pub fn extract_profile_id(profile: &Value) -> Result<String> {
    let raw_id = if let Some(s) = profile["sub"].as_str() {
        s.trim().to_string()
    } else if let Some(n) = profile["id"].as_i64() {
        n.to_string()
    } else if let Some(u) = profile["id"].as_u64() {
        u.to_string()
    } else if let Some(s) = profile["id"].as_str() {
        s.trim().to_string()
    } else {
        String::new()
    };

    if raw_id.is_empty() || raw_id.eq_ignore_ascii_case("null") {
        return Err(SyathirError::Validation(
            "OAuth provider profile missing user id".into(),
        ));
    }
    Ok(raw_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_google_redirect_url() {
        let social = OAuth::google("client-123", "secret", "https://app.com/auth/google/callback");
        let url = social.redirect_url("state-xyz");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth"));
        assert!(url.contains("client_id=client-123"));
        assert!(url.contains("state=state-xyz"));
        assert!(url.contains("scope=openid%20email%20profile"));
    }

    #[test]
    fn test_github_redirect_url() {
        let social = OAuth::github("gh-client", "gh-sec", "https://app.com/auth/github/callback");
        let url = social.redirect_url("random-state-token");
        assert!(url.starts_with("https://github.com/login/oauth/authorize"));
        assert!(url.contains("client_id=gh-client"));
        assert!(url.contains("state=random-state-token"));
        assert!(url.contains("scope=read%3Auser%20user%3Aemail"));
    }

    #[test]
    fn test_custom_redirect_url() {
        let social = OAuth::custom(
            "keycloak-client",
            "keycloak-sec",
            "https://app.com/callback",
            "https://sso.corp.com/auth",
            "https://sso.corp.com/token",
            "https://sso.corp.com/userinfo",
        );
        let url = social.redirect_url("custom-state");
        assert!(url.starts_with("https://sso.corp.com/auth?"));
        assert!(url.contains("client_id=keycloak-client"));
        assert!(url.contains("state=custom-state"));
    }

    #[test]
    fn test_oauth_debug_redacts_secret_and_state_verification() {
        let social = OAuth::github("gh-id", "top-secret-client-secret", "https://app.com/cb");
        let debug_str = format!("{social:?}");
        assert!(debug_str.contains("[REDACTED]"));
        assert!(!debug_str.contains("top-secret-client-secret"));

        let state = OAuth::generate_state();
        assert_eq!(state.len(), 64);
        assert!(OAuth::verify_state(&state, &state).is_ok());
        assert!(OAuth::verify_state(&state, "wrong").is_err());
        assert!(OAuth::verify_state("", "").is_err());
    }

    #[test]
    fn test_extract_profile_id_rejects_missing_or_null() {
        assert!(extract_profile_id(&serde_json::json!({})).is_err());
        assert!(extract_profile_id(&serde_json::json!({"id": null})).is_err());
        assert!(extract_profile_id(&serde_json::json!({"id": "null"})).is_err());
        assert!(extract_profile_id(&serde_json::json!({"id": ""})).is_err());
        assert_eq!(
            extract_profile_id(&serde_json::json!({"id": 12345})).unwrap(),
            "12345"
        );
        assert_eq!(
            extract_profile_id(&serde_json::json!({"sub": "google-sub-1"})).unwrap(),
            "google-sub-1"
        );
    }
}
