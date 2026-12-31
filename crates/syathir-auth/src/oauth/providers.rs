use serde_json::Value;
use syathir_core::{Result, SyathirError};

#[cfg(feature = "oauth")]
use super::{OAuth, SocialProvider, SocialUser};

#[cfg(feature = "oauth")]
impl OAuth {
    pub async fn user_from_code(&self, code: &str) -> Result<SocialUser> {
        self.user_from_code_internal(code, None).await
    }

    pub async fn user_from_code_with_pkce(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<SocialUser> {
        self.user_from_code_internal(code, Some(code_verifier))
            .await
    }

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

        let token_raw = http
            .post(token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "OAuth2 token exchange network error: {}",
                    e.without_url()
                ))
            })?;
        let token_resp: Value =
            read_oauth_json_bounded(token_raw, "Failed to parse token response JSON").await?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile_raw = http
            .get(userinfo_url)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("OAuth2 userinfo fetch error: {}", e.without_url()))
            })?;
        let profile: Value =
            read_oauth_json_bounded(profile_raw, "Failed to parse userinfo JSON").await?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"]
            .as_str()
            .map(std::string::ToString::to_string);

        let email_verified = profile["email_verified"].as_bool() == Some(true)
            || profile["verified"].as_bool() == Some(true);
        let email = if email_verified {
            profile["email"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(std::string::ToString::to_string)
        } else {
            None
        };
        let avatar_url = profile["picture"]
            .as_str()
            .or_else(|| profile["avatar_url"].as_str())
            .map(std::string::ToString::to_string);

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }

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

        let token_raw = http
            .post("https://oauth2.googleapis.com/token")
            .form(&params)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "Google token exchange network error: {}",
                    e.without_url()
                ))
            })?;
        let token_resp: Value =
            read_oauth_json_bounded(token_raw, "Failed to parse Google token JSON").await?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile_raw = http
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Google profile fetch error: {}", e.without_url()))
            })?;
        let profile: Value =
            read_oauth_json_bounded(profile_raw, "Failed to parse Google profile JSON").await?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"]
            .as_str()
            .map(std::string::ToString::to_string);

        let email_verified = profile["email_verified"].as_bool() == Some(true)
            || profile["verified"].as_bool() == Some(true);
        let email = if email_verified {
            profile["email"]
                .as_str()
                .map(std::string::ToString::to_string)
        } else {
            None
        };
        let avatar_url = profile["picture"]
            .as_str()
            .map(std::string::ToString::to_string);

        Ok(SocialUser {
            id,
            name,
            email,
            avatar_url,
            token: access_token,
            raw: profile,
        })
    }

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

        let token_raw = http
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .form(&params)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!(
                    "GitHub token exchange network error: {}",
                    e.without_url()
                ))
            })?;
        let token_resp: Value =
            read_oauth_json_bounded(token_raw, "Failed to parse GitHub token JSON").await?;

        let access_token = token_resp["access_token"]
            .as_str()
            .ok_or_else(|| SyathirError::Unauthorized)?
            .to_string();

        let profile_raw = http
            .get("https://api.github.com/user")
            .header("User-Agent", &self.user_agent)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("GitHub profile fetch error: {}", e.without_url()))
            })?;
        let profile: Value =
            read_oauth_json_bounded(profile_raw, "Failed to parse GitHub profile JSON").await?;

        let id = extract_profile_id(&profile)?;
        let name = profile["name"]
            .as_str()
            .map(std::string::ToString::to_string);

        let mut email = None;
        if let Ok(resp) = http
            .get("https://api.github.com/user/emails")
            .header("User-Agent", &self.user_agent)
            .header("Accept", "application/json")
            .bearer_auth(&access_token)
            .send()
            .await
        {
            if let Ok(emails) =
                read_oauth_json_bounded::<Vec<Value>>(resp, "Failed to parse GitHub emails JSON")
                    .await
            {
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
                    .map(std::string::ToString::to_string);
            }
        }

        let avatar_url = profile["avatar_url"]
            .as_str()
            .map(std::string::ToString::to_string);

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

#[cfg(feature = "oauth")]
const MAX_OAUTH_RESPONSE_BYTES: usize = 1024 * 1024;

#[cfg(feature = "oauth")]
pub(super) async fn read_oauth_json_bounded<T: serde::de::DeserializeOwned>(
    mut resp: reqwest::Response,
    context: &str,
) -> Result<T> {
    let status = resp.status();
    if !status.is_success() {
        return Err(SyathirError::Internal(format!(
            "{context}: upstream returned HTTP {}",
            status.as_u16()
        )));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_OAUTH_RESPONSE_BYTES as u64 {
            return Err(SyathirError::Internal(format!(
                "{context}: response exceeds {MAX_OAUTH_RESPONSE_BYTES} bytes"
            )));
        }
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| SyathirError::Internal(format!("{context}: {}", e.without_url())))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_OAUTH_RESPONSE_BYTES {
            return Err(SyathirError::Internal(format!(
                "{context}: response exceeds {MAX_OAUTH_RESPONSE_BYTES} bytes"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).map_err(|e| SyathirError::Internal(format!("{context}: {e}")))
}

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
