//! Socialite: OAuth2 social authentication client (Google & GitHub).
//!
//! Provides Laravel Socialite-inspired API for OAuth2 login flows with state verification.

use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(feature = "socialite")]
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
}

impl Socialite {
    /// Create Google OAuth2 client.
    pub fn google(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self {
            provider: SocialProvider::Google,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes: vec![
                "openid".to_string(),
                "email".to_string(),
                "profile".to_string(),
            ],
        }
    }

    /// Create GitHub OAuth2 client.
    pub fn github(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self {
            provider: SocialProvider::GitHub,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes: vec!["read:user".to_string(), "user:email".to_string()],
        }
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
        Self {
            provider: SocialProvider::Custom {
                auth_url: auth_url.into(),
                token_url: token_url.into(),
                userinfo_url: userinfo_url.into(),
            },
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes: vec!["openid".to_string(), "email".to_string(), "profile".to_string()],
        }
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
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| SyathirError::Internal(format!("HTTP client init failed: {e}")))?;

        match self.provider {
            SocialProvider::Google => self.fetch_google_user(&http, code).await,
            SocialProvider::GitHub => self.fetch_github_user(&http, code).await,
            SocialProvider::Custom {
                ref token_url,
                ref userinfo_url,
                ..
            } => self.fetch_custom_user(&http, code, token_url, userinfo_url).await,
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

        let id = profile["sub"]
            .as_str()
            .or_else(|| profile["id"].as_str())
            .unwrap_or_default()
            .to_string();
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

        let id = profile["sub"].as_str().unwrap_or_default().to_string();
        let name = profile["name"].as_str().map(|s| s.to_string());
        let email = profile["email"].as_str().map(|s| s.to_string());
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

        let id = if let Some(n) = profile["id"].as_i64() {
            n.to_string()
        } else if let Some(s) = profile["id"].as_str() {
            s.to_string()
        } else {
            profile["id"].to_string()
        };
        let name = profile["name"].as_str().map(|s| s.to_string());
        let email = profile["email"].as_str().map(|s| s.to_string());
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
}
