use axum::extract::{ConnectInfo, Path};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use syathir_core::AppState;

use crate::jwks::JwksSet;
use crate::session::{
    build_clear_session_cookie_with_config, build_session_cookie_with_config,
    extract_session_token_with_name,
};
use crate::{Auth, AuthUser, Credentials, User};

pub fn router() -> Router {
    let r = Router::new()
        .route("/login", post(login))
        .route("/register", post(register))
        .route("/change-password", post(change_password))
        .route("/refresh", post(refresh_token))
        .route("/verify-email", post(verify_email))
        .route("/2fa/setup", post(totp_setup))
        .route("/2fa/verify", post(totp_verify))
        .route("/2fa/disable", post(totp_disable))
        .route("/oauth/authorize", get(oauth_authorize))
        .route("/oauth/callback", post(oauth_callback))
        .route("/me", get(me))
        .route("/sessions", get(list_sessions))
        .route("/sessions/{session_id}", delete(revoke_session))
        .route("/sessions/revoke-others", post(revoke_other_sessions))
        .route("/logout", post(logout))
        .route("/logout-all", post(logout_all))
        .route("/forgot-password", post(forgot_password))
        .route("/reset-password", post(reset_password))
        .route("/introspect", post(introspect))
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth_metadata),
        )
        .route("/.well-known/openid-configuration", get(oauth_metadata))
        .route("/oauth-authorization-server", get(oauth_metadata))
        .route("/.well-known/jwks.json", get(jwks_handler))
        .route("/jwks.json", get(jwks_handler));

    #[cfg(feature = "passkey")]
    let r = r
        .route("/passkeys/register/start", post(passkey_register_start))
        .route("/passkeys/register/finish", post(passkey_register_finish))
        .route("/passkeys/login/start", post(passkey_login_start))
        .route("/passkeys/login/finish", post(passkey_login_finish));

    r
}

/// `OAuthMetadata` type for routes.
#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct OAuthMetadata {
    pub issuer: String,
    pub token_endpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jwks_uri: Option<String>,
    pub introspection_endpoint: String,
    pub revocation_endpoint: String,
    pub userinfo_endpoint: String,
    pub response_types_supported: Vec<String>,
    pub grant_types_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
}

pub async fn jwks_handler(jwks: Option<Extension<Arc<JwksSet>>>) -> Json<JwksSet> {
    match jwks {
        Some(Extension(set)) => Json((*set).clone()),
        None => Json(JwksSet::default()),
    }
}

pub async fn oauth_metadata(
    auth: Option<Extension<Auth>>,
    headers: HeaderMap,
) -> Json<OAuthMetadata> {
    let clean_base = if let Ok(app_url) = std::env::var("APP_URL") {
        let trimmed = app_url.trim().trim_end_matches('/');
        if !trimmed.is_empty()
            && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        {
            trimmed.to_string()
        } else {
            let server = syathir_core::ServerConfig::from_env();
            format!("http://{}:{}", server.host, server.port)
        }
    } else if syathir_core::is_production_like() {
        // Never trust raw Host header in production to prevent OIDC metadata cache poisoning.
        let server = syathir_core::ServerConfig::from_env();
        format!("https://{}:{}", server.host, server.port)
    } else {
        let host = headers
            .get("host")
            .and_then(|h| h.to_str().ok())
            .map(str::trim)
            .filter(|h| {
                !h.is_empty()
                    && h.len() <= 253
                    && h.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
                    })
            });
        match host {
            Some(h) => format!("https://{h}"),
            None => {
                let server = syathir_core::ServerConfig::from_env();
                format!("http://{}:{}", server.host, server.port)
            }
        }
    };
    let clean_base = clean_base.trim_end_matches('/');
    let raw_prefix = auth
        .as_ref()
        .map(|Extension(a)| a.config().mount_prefix.as_str())
        .map_or_else(
            || {
                std::env::var("AUTH_MOUNT_PREFIX")
                    .or_else(|_| std::env::var("AUTH_PREFIX"))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| syathir_core::config::DEFAULT_AUTH_MOUNT_PREFIX.to_string())
            },
            std::string::ToString::to_string,
        );
    let prefix = raw_prefix.trim().trim_end_matches('/');
    let mount = if prefix.is_empty() || prefix == "/" {
        String::new()
    } else if prefix.starts_with('/') {
        prefix.to_string()
    } else {
        format!("/{prefix}")
    };

    Json(OAuthMetadata {
        issuer: clean_base.to_string(),
        token_endpoint: format!("{clean_base}{mount}/login"),
        jwks_uri: Some(format!("{clean_base}/.well-known/jwks.json")),
        introspection_endpoint: format!("{clean_base}{mount}/introspect"),
        revocation_endpoint: format!("{clean_base}{mount}/logout"),
        userinfo_endpoint: format!("{clean_base}{mount}/me"),
        response_types_supported: vec!["token".to_string()],
        grant_types_supported: vec!["password".to_string(), "bearer".to_string()],
        token_endpoint_auth_methods_supported: vec![
            "bearer".to_string(),
            "client_secret_post".to_string(),
        ],
    })
}

/// Request or input payload `IntrospectRequest` for routes.
#[derive(Deserialize)]
pub struct IntrospectRequest {
    pub token: String,
    #[serde(default)]
    pub token_type_hint: Option<String>,
}

impl std::fmt::Debug for IntrospectRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IntrospectRequest")
            .field("token", &"[REDACTED]")
            .field("token_type_hint", &self.token_type_hint)
            .finish()
    }
}

/// Request or input payload `LoginRequest` for routes.
#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub remember_me: bool,
    #[serde(default)]
    pub totp_code: Option<String>,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("email", &self.email)
            .field("password", &"[REDACTED]")
            .field("remember_me", &self.remember_me)
            .field("totp_code", &self.totp_code.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Request or input payload `ForgotPasswordRequest` for routes.
#[derive(Debug, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

/// Request or input payload `ResetPasswordRequest` for routes.
#[derive(Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
}

impl std::fmt::Debug for ResetPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetPasswordRequest")
            .field("token", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .finish()
    }
}

pub const ERR_CODE_TOO_MANY_REQUESTS: &str = "AUTH_TOO_MANY_REQUESTS";
pub const ERR_CODE_ACCOUNT_SUSPENDED: &str = "AUTH_ACCOUNT_SUSPENDED";
pub const ERR_CODE_INVALID_CREDENTIALS: &str = "AUTH_INVALID_CREDENTIALS";
pub const ERR_CODE_SESSION_REVOCATION_FAILED: &str = "AUTH_SESSION_REVOCATION_FAILED";
pub const ERR_CODE_INVALID_RESET_TOKEN: &str = "AUTH_INVALID_RESET_TOKEN";
pub const ERR_CODE_PASSWORD_TOO_SHORT: &str = "PASSWORD_TOO_SHORT";
pub const ERR_CODE_PASSWORD_TOO_LONG: &str = "PASSWORD_TOO_LONG";
pub const ERR_CODE_HASHING_FAILED: &str = "AUTH_HASHING_FAILED";
pub const ERR_CODE_PASSWORD_UPDATE_FAILED: &str = "AUTH_PASSWORD_UPDATE_FAILED";
pub const ERR_CODE_INTERNAL_ERROR: &str = "AUTH_INTERNAL_ERROR";

fn join_header_values(headers: &HeaderMap, name: &str) -> Option<String> {
    let joined: Vec<&str> = headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if joined.is_empty() {
        None
    } else {
        Some(joined.join(", "))
    }
}

fn resolve_client_ip(
    headers: &HeaderMap,
    connect_info: Option<&Extension<ConnectInfo<SocketAddr>>>,
    app_state: Option<&Extension<Arc<AppState>>>,
) -> (String, bool) {
    let forwarded = join_header_values(headers, "forwarded");
    let xff = join_header_values(headers, "x-forwarded-for");
    let x_real = headers.get("x-real-ip").and_then(|v| v.to_str().ok());
    let peer_ip = connect_info.map(|Extension(ci)| ci.0.ip());
    let trusted_proxies = app_state
        .map_or_else(syathir_core::default_trusted_proxies, |Extension(state)| {
            state.app_config.server.trusted_proxies.clone()
        });
    let ip = syathir_core::extract_client_ip_from_headers(
        peer_ip,
        forwarded.as_deref(),
        xff.as_deref(),
        x_real,
        &trusted_proxies,
        "unknown",
    );
    let known = ip != "unknown";
    (ip, known)
}

pub(crate) fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

pub(crate) fn success_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "success": false, "error": msg.into() })),
    )
        .into_response()
}

pub(crate) fn code_err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "success": false, "code": code, "error": msg.into() })),
    )
        .into_response()
}

pub(crate) fn code_err_plain(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "code": code, "error": msg.into() }))).into_response()
}

pub(crate) fn throttled_err(retry_after: u64, msg: &str, with_success: bool) -> Response {
    let body = if with_success {
        json!({
            "success": false,
            "code": ERR_CODE_TOO_MANY_REQUESTS,
            "error": msg,
            "retry_after": retry_after
        })
    } else {
        json!({
            "code": ERR_CODE_TOO_MANY_REQUESTS,
            "error": msg,
            "retry_after": retry_after
        })
    };
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
        Json(body),
    )
        .into_response()
}

pub(crate) fn problem_err(
    status: StatusCode,
    slug: &str,
    title: &str,
    code: &str,
    detail: &str,
) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        )],
        Json(json!({
            "type": syathir_core::problem_type_uri(slug),
            "title": title,
            "status": status.as_u16(),
            "detail": detail,
            "success": false,
            "code": code,
            "error": detail
        })),
    )
        .into_response()
}

pub(crate) fn internal_err(ctx: &str, err: impl std::fmt::Display) -> Response {
    tracing::error!(context = ctx, error = %err, "Auth handler internal error");
    let msg = if syathir_core::is_production_like() {
        "Internal authentication error".to_string()
    } else {
        err.to_string()
    };
    json_err(StatusCode::INTERNAL_SERVER_ERROR, msg)
}

pub(crate) async fn verify_totp_or_recovery(
    store: &dyn crate::totp::TotpStore,
    user_id: i64,
    code: &str,
    allow_recovery: bool,
) -> syathir_core::Result<bool> {
    if store.verify_and_record_totp(user_id, code).await? {
        return Ok(true);
    }
    if allow_recovery {
        return store.consume_recovery_code(user_id, code).await;
    }
    Ok(false)
}

mod handlers;
mod security_handlers;

pub use handlers::*;
pub use security_handlers::*;

#[cfg(test)]
mod tests;
