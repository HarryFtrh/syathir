//! Socialite: OAuth2 social authentication client (Google & GitHub).
//!
//! Provides Laravel Socialite-inspired API for OAuth2 login flows with state verification.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};

/// Standardized social user profile returned after OAuth2 token exchange.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SocialUser {
    pub id: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub token: String,
    pub raw: Value,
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

/// Socialite OAuth2 coordinator.
#[derive(Clone)]
pub struct Socialite {
    provider: SocialProvider,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    scopes: Vec<String>,
    #[cfg(feature = "socialite")]
    client: reqwest::Client,
}

impl std::fmt::Debug for Socialite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Socialite")
            .field("provider", &self.provider)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("redirect_uri", &self.redirect_uri)
            .field("scopes", &self.scopes)
            .finish()
    }
}

impl Socialite {
    /// Construct a new `Socialite` instance for the given provider.
    pub fn new(
        provider: SocialProvider,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> Self {
        #[cfg(feature = "socialite")]
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            provider,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes,
            #[cfg(feature = "socialite")]
            client,
        }
    }

    /// Generate a cryptographically random CSRF `state` token for OAuth2 authorization redirects.
    pub fn generate_state() -> String {
        crate::token::generate_secure_token()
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

    /// Exchange authorization `code` for an access token and fetch user profile.
    #[cfg(feature = "socialite")]
    pub async fn user_from_code(&self, code: &str) -> Result<SocialUser> {
        let http = &self.client;

        match self.provider {
            SocialProvider::Google => self.fetch_google_user(http, code).await,
            SocialProvider::GitHub => self.fetch_github_user(http, code).await,
            SocialProvider::Custom {
                ref token_url,
                ref userinfo_url,
                ..
            } => self.fetch_custom_user(http, code, token_url, userinfo_url).await,
        }
    }

    #[cfg(feature = "socialite")]
    async fn fetch_custom_user(
        &self,
        http: &reqwest::Client,
        code: &str,
        token_url: &str,
        userinfo_url: &str,
    ) -> Result<SocialUser> {
        let params = [
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
            ("grant_type", "authorization_code"),
        ];

        let token_resp = http
            .post(token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OAuth2 token exchange network error: {e}")))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse token response JSON: {e}")))?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile = http
            .get(userinfo_url)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("OAuth2 userinfo fetch error: {e}")))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse userinfo JSON: {e}")))?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());
        let email = profile["email"].as_str().map(|s| s.to_string());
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

    #[cfg(feature = "socialite")]
    async fn fetch_google_user(&self, http: &reqwest::Client, code: &str) -> Result<SocialUser> {
        let params = [
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
            ("grant_type", "authorization_code"),
        ];

        let token_resp = http
            .post("https://oauth2.googleapis.com/token")
            .form(&params)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Google token exchange network error: {e}")))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse Google token JSON: {e}")))?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile = http
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Google profile fetch error: {e}")))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse Google profile JSON: {e}")))?;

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

    #[cfg(feature = "socialite")]
    async fn fetch_github_user(&self, http: &reqwest::Client, code: &str) -> Result<SocialUser> {
        let params = [
            ("code", code),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", &self.redirect_uri),
        ];

        let token_resp = http
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .form(&params)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("GitHub token exchange network error: {e}")))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse GitHub token JSON: {e}")))?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile = http
            .get("https://api.github.com/user")
            .header("User-Agent", "Syathir-Socialite")
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("GitHub profile fetch error: {e}")))?
            .json::<Value>()
            .await
            .map_err(|e| SyathirError::Internal(format!("Failed to parse GitHub profile JSON: {e}")))?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"].as_str().map(|s| s.to_string());
        let mut email = profile["email"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());

        if email.is_none() {
            if let Ok(resp) = http
                .get("https://api.github.com/user/emails")
                .header("User-Agent", "Syathir-Socialite")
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
        let social = Socialite::google("client-123", "secret", "https://app.com/auth/google/callback");
        let url = social.redirect_url("state-xyz");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth"));
        assert!(url.contains("client_id=client-123"));
        assert!(url.contains("state=state-xyz"));
        assert!(url.contains("scope=openid%20email%20profile"));
    }

    #[test]
    fn test_github_redirect_url() {
        let social = Socialite::github("gh-client", "gh-sec", "https://app.com/auth/github/callback");
        let url = social.redirect_url("random-state-token");
        assert!(url.starts_with("https://github.com/login/oauth/authorize"));
        assert!(url.contains("client_id=gh-client"));
        assert!(url.contains("state=random-state-token"));
        assert!(url.contains("scope=read%3Auser%20user%3Aemail"));
    }

    #[test]
    fn test_custom_redirect_url() {
        let social = Socialite::custom(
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
    fn test_socialite_debug_redacts_secret_and_state_verification() {
        let social = Socialite::github("gh-id", "top-secret-client-secret", "https://app.com/cb");
        let debug_str = format!("{social:?}");
        assert!(debug_str.contains("[REDACTED]"));
        assert!(!debug_str.contains("top-secret-client-secret"));

        let state = Socialite::generate_state();
        assert_eq!(state.len(), 64);
        assert!(Socialite::verify_state(&state, &state).is_ok());
        assert!(Socialite::verify_state(&state, "wrong").is_err());
        assert!(Socialite::verify_state("", "").is_err());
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
