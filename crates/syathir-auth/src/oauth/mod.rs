mod oidc;
mod providers;
mod state_store;

#[cfg(test)]
mod tests;

pub use providers::extract_profile_id;
pub use state_store::OAuthStateStore;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};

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

#[derive(Clone)]
pub struct OAuth {
    provider: SocialProvider,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    scopes: Vec<String>,
    user_agent: String,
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
            let addrs = syathir_core::proxy::resolve_safe_host(&host)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

impl OAuth {
    pub fn try_new(
        provider: SocialProvider,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> Result<Self> {
        #[cfg(feature = "oauth")]
        let timeout_secs = syathir_core::env_parse("OAUTH_HTTP_TIMEOUT_SECS", 10u64)
            .unwrap_or(10)
            .max(1);
        #[cfg(feature = "oauth")]
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "failed to build SSRF-hardened OAuth reqwest::Client: {e}"
                ))
            })?;

        Ok(Self {
            provider,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_uri: redirect_uri.into(),
            scopes,
            user_agent: "Syathir-OAuth".to_string(),
            #[cfg(feature = "oauth")]
            client,
        })
    }

    /// Panicking convenience wrapper around [`Self::try_new`].
    /// Prefer [`Self::try_new`] in production code so HTTP client errors return `Err`.
    pub fn new(
        provider: SocialProvider,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        scopes: Vec<String>,
    ) -> Self {
        Self::try_new(provider, client_id, client_secret, redirect_uri, scopes)
            .expect("failed to build SSRF-hardened OAuth reqwest::Client")
    }

    #[cfg_attr(not(feature = "oauth"), allow(unused_mut, unused_variables))]
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        #[cfg(feature = "oauth")]
        if let Ok(client) = reqwest::Client::builder()
            .timeout(timeout)
            .dns_resolver(std::sync::Arc::new(SafeOAuthDnsResolver))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            self.client = client;
        }
        self
    }

    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    #[cfg(feature = "oauth")]
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        tracing::warn!(
            "OAuth::with_client() replaces the default SSRF-hardened HTTP client (SafeOAuthDnsResolver and disabled redirects); ensure the custom client enforces equivalent outbound protections"
        );
        self.client = client;
        self
    }

    pub fn try_generate_state() -> Result<String> {
        crate::token::try_generate_secure_token()
    }

    pub fn try_generate_pkce() -> Result<(String, String)> {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let verifier = crate::token::try_generate_secure_token()?;
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        Ok((verifier, challenge))
    }

    pub fn generate_state() -> String {
        crate::token::generate_secure_token()
    }

    pub fn generate_pkce() -> (String, String) {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let verifier = crate::token::generate_secure_token();
        let digest = Sha256::digest(verifier.as_bytes());
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
        (verifier, challenge)
    }

    pub fn verify_state(expected: &str, actual: &str) -> Result<()> {
        if expected.is_empty()
            || actual.is_empty()
            || !crate::provider::constant_time_compare(expected, actual)
        {
            return Err(SyathirError::Unauthorized);
        }
        Ok(())
    }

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

    /// Microsoft Entra ID / Azure AD OAuth2 + OIDC preset.
    /// Pass `tenant = "common"`, `"organizations"`, `"consumers"`, or a specific tenant GUID.
    pub fn microsoft(
        tenant: impl AsRef<str>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        let raw_t = tenant.as_ref().trim();
        let valid_tenant = !raw_t.is_empty()
            && !raw_t.contains("..")
            && raw_t
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        let t = if valid_tenant { raw_t } else { "common" };
        Self::custom(
            client_id,
            client_secret,
            redirect_uri,
            format!("https://login.microsoftonline.com/{t}/oauth2/v2.0/authorize"),
            format!("https://login.microsoftonline.com/{t}/oauth2/v2.0/token"),
            "https://graph.microsoft.com/oidc/userinfo",
        )
    }

    /// GitLab OAuth2 + OIDC preset (pass `"https://gitlab.com"` or your self-hosted GitLab URL).
    pub fn gitlab(
        base_url: impl AsRef<str>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        let base = base_url.as_ref().trim().trim_end_matches('/');
        let base = if base.is_empty() {
            "https://gitlab.com"
        } else {
            base
        };
        Self::custom(
            client_id,
            client_secret,
            redirect_uri,
            format!("{base}/oauth/authorize"),
            format!("{base}/oauth/token"),
            format!("{base}/oauth/userinfo"),
        )
        .with_scopes(vec![
            "openid".to_string(),
            "read_user".to_string(),
            "email".to_string(),
            "profile".to_string(),
        ])
    }

    /// Discord OAuth2 preset.
    pub fn discord(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
    ) -> Self {
        Self::custom(
            client_id,
            client_secret,
            redirect_uri,
            "https://discord.com/api/oauth2/authorize",
            "https://discord.com/api/oauth2/token",
            "https://discord.com/api/users/@me",
        )
        .with_scopes(vec!["identify".to_string(), "email".to_string()])
    }

    pub fn try_custom(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
        redirect_uri: impl Into<String>,
        auth_url: impl Into<String>,
        token_url: impl Into<String>,
        userinfo_url: impl Into<String>,
    ) -> Result<Self> {
        Self::try_new(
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

    pub fn with_scopes(mut self, scopes: Vec<String>) -> Self {
        self.scopes = scopes;
        self
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn client_secret(&self) -> &str {
        &self.client_secret
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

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

    pub fn redirect_url_with_pkce(&self, state: &str, code_challenge: &str) -> String {
        let base = self.redirect_url(state);
        format!(
            "{base}&code_challenge={}&code_challenge_method=S256",
            urlencoding::encode(code_challenge)
        )
    }
}
