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
    Router::new()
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
        .route("/passkeys/register/start", post(passkey_register_start))
        .route("/passkeys/register/finish", post(passkey_register_finish))
        .route("/passkeys/login/start", post(passkey_login_start))
        .route("/passkeys/login/finish", post(passkey_login_finish))
        .route("/me", get(me))
        .route("/sessions", get(list_sessions))
        .route("/sessions/{session_id}", delete(revoke_session))
        .route("/sessions/revoke-others", post(revoke_other_sessions))
        .route("/logout", post(logout))
        .route("/logout-all", post(logout_all))
        .route("/forgot-password", post(forgot_password))
        .route("/reset-password", post(reset_password))
        .route("/introspect", post(introspect))
        .route("/.well-known/oauth-authorization-server", get(oauth_metadata))
        .route("/.well-known/openid-configuration", get(oauth_metadata))
        .route("/oauth-authorization-server", get(oauth_metadata))
        .route("/.well-known/jwks.json", get(jwks_handler))
        .route("/jwks.json", get(jwks_handler))
}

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
        if !trimmed.is_empty() && (trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
            trimmed.to_string()
        } else {
            let server = syathir_core::ServerConfig::default();
            format!("http://{}:{}", server.host, server.port)
        }
    } else {
        let host = headers
            .get("host")
            .and_then(|h| h.to_str().ok())
            .map(|h| h.trim())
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
                let server = syathir_core::ServerConfig::default();
                format!("http://{}:{}", server.host, server.port)
            }
        }
    };
    let clean_base = clean_base.trim_end_matches('/');
    let raw_prefix = auth
        .as_ref()
        .map(|Extension(a)| a.config().mount_prefix.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            std::env::var("AUTH_MOUNT_PREFIX")
                .or_else(|_| std::env::var("AUTH_PREFIX"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| syathir_core::config::DEFAULT_AUTH_MOUNT_PREFIX.to_string())
        });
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
        token_endpoint_auth_methods_supported: vec!["bearer".to_string(), "client_secret_post".to_string()],
    })
}

#[derive(Debug, Deserialize)]
pub struct IntrospectRequest {
    pub token: String,
    #[serde(default)]
    pub token_type_hint: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub remember_me: bool,
    #[serde(default)]
    pub totp_code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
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
        .map(|Extension(state)| state.app_config.server.trusted_proxies.clone())
        .unwrap_or_else(syathir_core::default_trusted_proxies);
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

pub async fn login(
    Extension(auth): Extension<Auth>,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let ip_key = format!("ip:{client_ip}");

    if has_known_ip {
        if let Err(retry_after) = auth.throttler().check(&ip_key).await {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_TOO_MANY_REQUESTS,
                    "error": "Too many failed login attempts from your IP. Please try again later.",
                    "retry_after": retry_after
                })),
            )
                .into_response();
        }
    }

    let creds = Credentials {
        email: body.email,
        password: body.password,
    };
    let ip_opt = if has_known_ip { Some(client_ip) } else { None };
    let ua_opt = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(255).collect::<String>());

    match auth
        .attempt_with_session(&creds, body.remember_me, ip_opt, ua_opt)
        .await
    {
        Ok((token, user)) => {
            if let Some(Extension(store)) = totp_store {
                let loaded = match store.load(user.id).await {
                    Ok(opt) => opt,
                    Err(e) => {
                        let _ = auth.logout(&token).await;
                        tracing::error!(user_id = user.id, error = %e, "TotpStore load failed during login; failing closed");
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({
                                "success": false,
                                "code": "TOTP_STORE_UNAVAILABLE",
                                "error": "Two-factor verification is temporarily unavailable"
                            })),
                        )
                            .into_response();
                    }
                };
                if let Some(mut state) = loaded {
                    if state.enabled {
                        let supplied = body.totp_code.as_deref().map(str::trim).unwrap_or("");
                        if supplied.is_empty() {
                            let _ = auth.logout(&token).await;
                            return (
                                StatusCode::FORBIDDEN,
                                Json(json!({
                                    "success": false,
                                    "code": "TOTP_REQUIRED",
                                    "error": "Two-factor authentication code is required"
                                })),
                            )
                                .into_response();
                        }
                        let totp_ok = crate::totp::Totp::new(&state.secret_base32)
                            .ok()
                            .map(|t| t.verify(supplied))
                            .unwrap_or(false);
                        let recovery_ok = if totp_ok {
                            false
                        } else {
                            crate::totp::RecoveryCodeSet::verify_and_consume(
                                &mut state.recovery_codes,
                                supplied,
                            )
                        };
                        if !totp_ok && !recovery_ok {
                            let _ = auth.logout(&token).await;
                            if has_known_ip {
                                auth.throttler().record_failure(&ip_key).await;
                            }
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(json!({
                                    "success": false,
                                    "code": "INVALID_TOTP",
                                    "error": "Invalid two-factor authentication code"
                                })),
                            )
                                .into_response();
                        }
                        if recovery_ok {
                            let _ = store.save(user.id, state).await;
                        }
                    }
                }
            }

            if has_known_ip {
                auth.throttler().clear(&ip_key).await;
            }

            let is_prod = syathir_core::is_production();

            let max_age = if body.remember_me {
                Some(auth.config().remember_me_max_age_secs)
            } else {
                Some(auth.config().session_max_age_secs)
            };

            let cookie =
                build_session_cookie_with_config(auth.config(), &token, max_age, is_prod);

            let mut payload = json!({ "token": token, "user": user });
            if let Some(Extension(rstore)) = refresh_store {
                if let Ok(pair) = rstore.issue_pair(auth.tokens(), &user.id.to_string()).await {
                    payload["refresh_token"] = json!(pair.refresh_token);
                }
            }

            let mut res = (StatusCode::OK, Json(payload)).into_response();

            if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
                res.headers_mut().append(header::SET_COOKIE, cookie_val);
            }

            res
        }
        Err(syathir_core::SyathirError::TooManyRequests(retry_after)) => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
            Json(json!({
                "success": false,
                "code": ERR_CODE_TOO_MANY_REQUESTS,
                "error": "Too many failed login attempts. Please try again later.",
                "retry_after": retry_after
            })),
        )
            .into_response(),
        Err(syathir_core::SyathirError::Forbidden) => {
            if has_known_ip {
                auth.throttler().record_failure(&ip_key).await;
            }
            (
                StatusCode::FORBIDDEN,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                )],
                Json(json!({
                    "type": syathir_core::problem_type_uri("account-suspended"),
                    "title": "Forbidden",
                    "status": 403,
                    "detail": "Account is inactive or suspended",
                    "success": false,
                    "code": ERR_CODE_ACCOUNT_SUSPENDED,
                    "error": "Account is inactive or suspended"
                })),
            )
                .into_response()
        }
        Err(_) => {
            if has_known_ip {
                auth.throttler().record_failure(&ip_key).await;
            }
            (
                StatusCode::UNAUTHORIZED,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                )],
                Json(json!({
                    "type": syathir_core::problem_type_uri("invalid-credentials"),
                    "title": "Unauthorized",
                    "status": 401,
                    "detail": "Invalid email or password",
                    "success": false,
                    "code": ERR_CODE_INVALID_CREDENTIALS,
                    "error": "Invalid email or password"
                })),
            )
                .into_response()
        }
    }
}

pub async fn me(AuthUser(user): AuthUser) -> Json<User> {
    Json(user)
}

fn extract_bearer_or_cookie(headers: &HeaderMap, cookie_name: &str) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
        .or_else(|| extract_session_token_with_name(headers, cookie_name))
}

pub async fn list_sessions(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
) -> Response {
    let Some(reg) = auth.session_registry() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "success": false, "error": "Session registry is not configured" })),
        )
            .into_response();
    };
    let current_id = extract_bearer_or_cookie(&headers, auth.cookie_name())
        .map(|tok| crate::enterprise::SessionRegistry::derive_session_id(&tok));
    match reg.list_for_user_async(user.id).await {
        Ok(sessions) => (
            StatusCode::OK,
            Json(json!({
                "success": true,
                "current_session_id": current_id,
                "sessions": sessions,
            })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, user_id = user.id, "Failed to list user device sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "error": "Failed to load sessions" })),
            )
                .into_response()
        }
    }
}

pub async fn revoke_session(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(reg) = auth.session_registry() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "success": false, "error": "Session registry is not configured" })),
        )
            .into_response();
    };
    let Ok(user_sessions) = reg.list_for_user_async(user.id).await else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "error": "Failed to verify session ownership" })),
        )
            .into_response();
    };
    if !user_sessions.iter().any(|s| s.session_id == session_id) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "error": "Session not found" })),
        )
            .into_response();
    }
    match reg.revoke_async(&session_id).await {
        Ok(true) => (StatusCode::OK, Json(json!({ "success": true, "revoked": true }))).into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "error": "Session not found" })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, session_id = %session_id, "Failed to revoke session");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "error": "Failed to revoke session" })),
            )
                .into_response()
        }
    }
}

pub async fn revoke_other_sessions(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
) -> Response {
    let Some(reg) = auth.session_registry() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "success": false, "error": "Session registry is not configured" })),
        )
            .into_response();
    };
    let Some(token) = extract_bearer_or_cookie(&headers, auth.cookie_name()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "success": false, "error": "Active token/cookie required to identify current session" })),
        )
            .into_response();
    };
    let keep_id = crate::enterprise::SessionRegistry::derive_session_id(&token);
    match reg.revoke_others_async(user.id, &keep_id).await {
        Ok(revoked) => (
            StatusCode::OK,
            Json(json!({ "success": true, "revoked_count": revoked })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, user_id = user.id, "Failed to revoke other sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "error": "Failed to revoke other sessions" })),
            )
                .into_response()
        }
    }
}

pub async fn introspect(
    AuthUser(caller): AuthUser,
    Extension(auth): Extension<Auth>,
    Json(body): Json<IntrospectRequest>,
) -> Response {
    let token = body.token.trim();
    if token.is_empty() {
        return (StatusCode::OK, Json(json!({ "active": false }))).into_response();
    }
    if let Some(ref hint) = body.token_type_hint {
        let norm = hint.trim().to_ascii_lowercase();
        if !matches!(norm.as_str(), "" | "access_token" | "refresh_token" | "bearer") {
            return (StatusCode::OK, Json(json!({ "active": false }))).into_response();
        }
    }

    let cfg = auth.config();
    let is_privileged = cfg.introspect_roles.iter().any(|r| r == &caller.role)
        || caller
            .roles
            .iter()
            .any(|r| cfg.introspect_roles.iter().any(|ir| ir == r))
        || caller
            .permissions
            .iter()
            .any(|p| cfg.introspect_permissions.iter().any(|ip| ip == p));

    match auth.user_from_token(token).await {
        Ok(Some(user)) if is_privileged || user.id == caller.id => (
            StatusCode::OK,
            Json(json!({
                "active": true,
                "sub": user.id,
                "username": user.email,
                "email": user.email,
                "name": user.name,
                "token_type": "Bearer",
                "scope": cfg.introspect_scope
            })),
        )
            .into_response(),
        _ => (StatusCode::OK, Json(json!({ "active": false }))).into_response(),
    }
}

pub async fn logout(Extension(auth): Extension<Auth>, req: axum::extract::Request) -> Response {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
        .or_else(|| extract_session_token_with_name(req.headers(), auth.cookie_name()));

    if let Some(token) = token {
        let _ = auth.logout(&token).await;
    }

    let mut res = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(clear_cookie) =
        HeaderValue::from_str(&build_clear_session_cookie_with_config(auth.config()))
    {
        res.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }

    if syathir_core::env_bool("AUTH_CLEAR_SITE_DATA", true) {
        res.headers_mut().insert(
            axum::http::header::HeaderName::from_static("clear-site-data"),
            HeaderValue::from_static("\"cache\", \"cookies\", \"storage\""),
        );
    }
    res
}

pub async fn logout_all(AuthUser(user): AuthUser, Extension(auth): Extension<Auth>) -> Response {
    let revoked = match auth.logout_all(&user).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, user = %user.id, "Failed to revoke user sessions in logout_all");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_SESSION_REVOCATION_FAILED,
                    "error": "Failed to revoke active sessions"
                })),
            )
                .into_response();
        }
    };

    let mut res = (
        StatusCode::OK,
        Json(json!({ "ok": true, "revoked_sessions": revoked })),
    )
        .into_response();

    if let Ok(clear_cookie) =
        HeaderValue::from_str(&build_clear_session_cookie_with_config(auth.config()))
    {
        res.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }

    if syathir_core::env_bool("AUTH_CLEAR_SITE_DATA", true) {
        res.headers_mut().insert(
            axum::http::header::HeaderName::from_static("clear-site-data"),
            HeaderValue::from_static("\"cache\", \"cookies\", \"storage\""),
        );
    }
    res
}

pub async fn forgot_password(
    Extension(auth): Extension<Auth>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    app_state: Option<Extension<Arc<AppState>>>,
    headers: HeaderMap,
    Json(body): Json<ForgotPasswordRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let ip_key = format!("forgot_ip:{client_ip}");

    if has_known_ip {
        if let Err(retry_after) = auth.throttler().check(&ip_key).await {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_TOO_MANY_REQUESTS,
                    "error": "Too many password reset requests from your IP. Please try again later.",
                    "retry_after": retry_after
                })),
            )
                .into_response();
        }
        auth.throttler().record_failure(&ip_key).await;
    }

    let normalized_email = body.email.trim().to_lowercase();
    let user = match auth.users().find_by_email(&normalized_email).await {
        Ok(u) => u,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_INTERNAL_ERROR,
                    "error": "Failed to process forgot password request"
                })),
            )
                .into_response();
        }
    };

    let is_prod = syathir_core::is_production();

    let mut res_data = serde_json::Map::new();
    res_data.insert("ok".into(), json!(true));
    res_data.insert(
        "message".into(),
        json!("If an account with that email exists, reset instructions have been generated."),
    );

    if let Some(ref record) = user {
        let binding = record.password();
        if let Ok(token) = crate::reset::generate_reset_token_bound(
            &normalized_email,
            binding,
            auth.secret(),
            auth.config().reset_token_ttl_secs,
        ) {

            if !is_prod {
                res_data.insert("reset_token".into(), json!(token));
            }
            if let Some(sender) = auth.password_reset_sender() {
                if let Err(e) = sender.send_reset_instructions(&normalized_email, &token).await {
                    tracing::error!(error = %e, email = %normalized_email, "Failed to dispatch password reset instructions");
                }
            }
        }
    } else {

        let _ = crate::reset::generate_reset_token_bound(
            &normalized_email,
            "dummy_constant_time_binding_hash",
            auth.secret(),
            auth.config().reset_token_ttl_secs,
        );
    }

    (StatusCode::OK, Json(Value::Object(res_data))).into_response()
}

pub async fn reset_password(
    Extension(auth): Extension<Auth>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    app_state: Option<Extension<Arc<AppState>>>,
    headers: HeaderMap,
    Json(body): Json<ResetPasswordRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let ip_key = format!("ip:{client_ip}");

    if has_known_ip {
        if let Err(retry_after) = auth.throttler().check(&ip_key).await {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_TOO_MANY_REQUESTS,
                    "error": "Too many password reset attempts from your IP. Please try again later.",
                    "retry_after": retry_after
                })),
            )
                .into_response();
        }
    }

    let email = match crate::reset::extract_token_email(&body.token) {
        Ok(email) => email.trim().to_lowercase(),
        Err(_) => {
            if has_known_ip {
                auth.throttler().record_failure(&ip_key).await;
            }
            return (
                StatusCode::UNAUTHORIZED,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                )],
                Json(json!({
                    "type": syathir_core::problem_type_uri("invalid-reset-token"),
                    "title": "Unauthorized",
                    "status": 401,
                    "detail": "Invalid or expired password reset token",
                    "success": false,
                    "code": ERR_CODE_INVALID_RESET_TOKEN,
                    "error": "Invalid or expired password reset token"
                })),
            )
                .into_response();
        }
    };

    let user_record = match auth.users().find_by_email(&email).await {
        Ok(Some(u)) => u,
        _ => {
            if has_known_ip {
                auth.throttler().record_failure(&ip_key).await;
            }
            return (
                StatusCode::UNAUTHORIZED,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/problem+json"),
                )],
                Json(json!({
                    "type": syathir_core::problem_type_uri("invalid-reset-token"),
                    "title": "Unauthorized",
                    "status": 401,
                    "detail": "Invalid or expired password reset token",
                    "success": false,
                    "code": ERR_CODE_INVALID_RESET_TOKEN,
                    "error": "Invalid or expired password reset token"
                })),
            )
                .into_response();
        }
    };

    let reset_ok = auth
        .verification_secrets()
        .any(|s| crate::reset::verify_reset_token_bound(&body.token, user_record.password(), s).is_ok());
    if !reset_ok {
        if has_known_ip {
            auth.throttler().record_failure(&ip_key).await;
        }
        return (
            StatusCode::UNAUTHORIZED,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/problem+json"),
            )],
            Json(json!({
                "type": syathir_core::problem_type_uri("invalid-reset-token"),
                "title": "Unauthorized",
                "status": 401,
                "detail": "Invalid or expired password reset token",
                "success": false,
                "code": ERR_CODE_INVALID_RESET_TOKEN,
                "error": "Invalid or expired password reset token"
            })),
        )
            .into_response();
    }

    let min_len = auth.config().min_password_length.max(1);
    if body.password.trim().len() < min_len {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "success": false,
                "code": ERR_CODE_PASSWORD_TOO_SHORT,
                "error": format!("Password must be at least {min_len} characters long")
            })),
        )
            .into_response();
    }

    let max_len = crate::hasher::max_password_len();
    if body.password.len() > max_len {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "success": false,
                "code": ERR_CODE_PASSWORD_TOO_LONG,
                "error": format!("Password must be at most {max_len} bytes")
            })),
        )
            .into_response();
    }

    let hashed = match crate::hasher::hash_password_async(body.password.clone()).await {
        Ok(h) => h,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_HASHING_FAILED,
                    "error": format!("Hashing failure: {e}")
                })),
            )
                .into_response();
        }
    };

    let updated = auth
        .users()
        .update_password(&email, &hashed)
        .await
        .unwrap_or(false);

    if !updated {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "success": false,
                "code": ERR_CODE_PASSWORD_UPDATE_FAILED,
                "error": "Unable to update password for specified account"
            })),
        )
            .into_response();
    }

    if let Err(e) = auth.logout_all(&user_record.user).await {
        tracing::warn!(error = %e, user = %user_record.user.id, "Failed to revoke sessions after password reset");
    }

    let mut res = (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "message": "Password has been successfully reset. Please log in with your new password."
        })),
    )
        .into_response();

    if let Ok(clear_cookie) =
        HeaderValue::from_str(&build_clear_session_cookie_with_config(auth.config()))
    {
        res.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }

    res
}

#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

pub async fn refresh_token(
    Extension(auth): Extension<Auth>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
    Json(body): Json<RefreshRequest>,
) -> Response {
    let Some(Extension(store)) = refresh_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "success": false, "error": "RefreshTokenStore extension is not configured" })),
        )
            .into_response();
    };
    match store.rotate(auth.tokens(), &body.refresh_token).await {
        Ok(pair) => {
            let is_prod = syathir_core::is_production();
            let cookie = build_session_cookie_with_config(
                auth.config(),
                &pair.access_token,
                Some(pair.expires_in),
                is_prod,
            );
            let mut res = (StatusCode::OK, Json(pair)).into_response();
            if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
                res.headers_mut().append(header::SET_COOKIE, cookie_val);
            }
            res
        }
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "success": false, "error": "Invalid or reused refresh token" })),
        )
            .into_response(),
    }
}

async fn issue_user_session_response(auth: &Auth, user: User, status: StatusCode) -> Response {
    let ttl = std::time::Duration::from_secs(auth.config().session_max_age_secs);
    let token = match auth.tokens().issue_with_ttl(&user.id.to_string(), Some(ttl)).await {
        Ok(t) => t,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    if let Some(reg) = auth.session_registry() {
        let sess_id = crate::SessionRegistry::derive_session_id(&token);
        let mut scopes: Vec<String> = user
            .scopes
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect();
        scopes.sort();
        let _ = reg
            .register_async(sess_id, user.id, None, None, scopes, Some(ttl))
            .await;
    }
    let is_prod = syathir_core::is_production();
    let cookie = build_session_cookie_with_config(
        auth.config(),
        &token,
        Some(auth.config().session_max_age_secs),
        is_prod,
    );
    let mut res = (status, Json(json!({ "token": token, "user": user }))).into_response();
    if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
        res.headers_mut().append(header::SET_COOKIE, cookie_val);
    }
    res
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}

pub async fn register(
    Extension(auth): Extension<Auth>,
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<RegisterRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let reg_ip_key = format!("register:{client_ip}");
    if has_known_ip {
        if let Err(retry_after) = auth.throttler().check(&reg_ip_key).await {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
                Json(json!({
                    "code": ERR_CODE_TOO_MANY_REQUESTS,
                    "error": "Too many registration attempts. Please try again later.",
                    "retry_after": retry_after
                })),
            )
                .into_response();
        }
        auth.throttler().record_failure(&reg_ip_key).await;
    }
    let email = body.email.trim().to_lowercase();
    let name = body.name.trim();
    if name.is_empty() || !email.contains('@') || email.len() > 254 {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "Valid name and email are required" })),
        )
            .into_response();
    }
    let min_len = auth.config().min_password_length.max(8);
    let max_len = crate::hasher::max_password_len();
    if body.password.len() < min_len {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "code": ERR_CODE_PASSWORD_TOO_SHORT,
                "error": format!("Password must be at least {min_len} characters")
            })),
        )
            .into_response();
    }
    if body.password.len() > max_len {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "code": ERR_CODE_PASSWORD_TOO_LONG,
                "error": format!("Password must be at most {max_len} characters")
            })),
        )
            .into_response();
    }
    let hashed = match crate::hasher::hash_password_async(body.password).await {
        Ok(h) => h,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": ERR_CODE_HASHING_FAILED, "error": "Failed to hash password" })),
            )
                .into_response();
        }
    };
    match auth.users().create_user(name, &email, &hashed).await {
        Ok(Some(user)) => issue_user_session_response(&auth, user, StatusCode::CREATED).await,
        Ok(None) => (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "User registration is not supported by the configured UserProvider" })),
        )
            .into_response(),
        Err(syathir_core::SyathirError::Validation(msg)) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": msg })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    Json(body): Json<ChangePasswordRequest>,
) -> Response {
    let min_len = auth.config().min_password_length.max(8);
    let max_len = crate::hasher::max_password_len();
    if body.new_password.len() < min_len {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "code": ERR_CODE_PASSWORD_TOO_SHORT,
                "error": format!("New password must be at least {min_len} characters")
            })),
        )
            .into_response();
    }
    if body.new_password.len() > max_len {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "code": ERR_CODE_PASSWORD_TOO_LONG,
                "error": format!("New password must be at most {max_len} characters")
            })),
        )
            .into_response();
    }
    let record = match auth.users().find_by_email(&user.email).await {
        Ok(Some(r)) => r,
        _ => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "code": ERR_CODE_INVALID_CREDENTIALS, "error": "User not found" })),
            )
                .into_response();
        }
    };
    let ok = auth
        .users()
        .verify_password(&record, &body.current_password)
        .await
        .unwrap_or(false);
    if !ok {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": ERR_CODE_INVALID_CREDENTIALS, "error": "Current password is incorrect" })),
        )
            .into_response();
    }
    let hashed = match crate::hasher::hash_password_async(body.new_password).await {
        Ok(h) => h,
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": ERR_CODE_HASHING_FAILED, "error": "Failed to hash password" })),
            )
                .into_response();
        }
    };
    match auth.users().update_password(&user.email, &hashed).await {
        Ok(true) => {
            let _ = auth.logout_all(&user).await;
            (StatusCode::OK, Json(json!({ "updated": true }))).into_response()
        }
        Ok(false) | Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": ERR_CODE_PASSWORD_UPDATE_FAILED, "error": "Failed to update password" })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct TotpVerifyRequest {
    pub code: String,
}

pub async fn totp_setup(
    AuthUser(user): AuthUser,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
) -> Response {
    let Some(Extension(store)) = totp_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "TotpStore extension is not configured" })),
        )
            .into_response();
    };
    if let Ok(Some(existing)) = store.load(user.id).await {
        if existing.enabled {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "2FA is already enabled; disable it before reconfiguring" })),
            )
                .into_response();
        }
    }
    let secret = match crate::totp::Totp::try_generate_secret() {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let totp = match crate::totp::Totp::new(&secret) {
        Ok(t) => t,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let (plain_codes, code_set) = match crate::totp::RecoveryCodeSet::generate(8) {
        Ok(pair) => pair,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let state = crate::totp::UserTotpState {
        secret_base32: secret.clone(),
        enabled: false,
        recovery_codes: code_set,
    };
    if let Err(e) = store.save(user.id, state).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    let issuer = syathir_core::env_or("APP_NAME", "Syathir");
    let uri = totp.provisioning_uri(&issuer, &user.email);
    (
        StatusCode::OK,
        Json(json!({
            "secret": secret,
            "otpauth_uri": uri,
            "recovery_codes": plain_codes,
        })),
    )
        .into_response()
}

pub async fn totp_verify(
    AuthUser(user): AuthUser,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
    Json(body): Json<TotpVerifyRequest>,
) -> Response {
    let Some(Extension(store)) = totp_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "TotpStore extension is not configured" })),
        )
            .into_response();
    };
    let Ok(Some(mut state)) = store.load(user.id).await else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "TOTP has not been initialized for this user" })),
        )
            .into_response();
    };
    let Ok(totp) = crate::totp::Totp::new(&state.secret_base32) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Stored TOTP secret is invalid" })),
        )
            .into_response();
    };
    let valid_totp = totp.verify(&body.code);
    let valid_recovery = if !valid_totp {
        crate::totp::RecoveryCodeSet::verify_and_consume(&mut state.recovery_codes, &body.code)
    } else {
        false
    };
    if !valid_totp && !valid_recovery {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "verified": false, "error": "Invalid TOTP or recovery code" })),
        )
            .into_response();
    }
    state.enabled = true;
    if let Err(e) = store.save(user.id, state).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    (StatusCode::OK, Json(json!({ "verified": true, "enabled": true }))).into_response()
}

#[derive(Debug, Default, Deserialize)]
pub struct TotpDisableRequest {
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

pub async fn totp_disable(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
    body: Option<Json<TotpDisableRequest>>,
) -> Response {
    let Some(Extension(store)) = totp_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "TotpStore extension is not configured" })),
        )
            .into_response();
    };
    if let Ok(Some(mut state)) = store.load(user.id).await {
        if state.enabled {
            let payload = body.map(|Json(b)| b).unwrap_or_default();
            let mut verified = false;
            if let Some(code) = payload.code.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let totp_ok = crate::totp::Totp::new(&state.secret_base32)
                    .ok()
                    .map(|t| t.verify(code))
                    .unwrap_or(false);
                verified = totp_ok
                    || crate::totp::RecoveryCodeSet::verify_and_consume(
                        &mut state.recovery_codes,
                        code,
                    );
            }
            if !verified {
                if let Some(pw) = payload.password.as_deref().filter(|s| !s.is_empty()) {
                    if let Ok(Some(rec)) = auth.users().find_by_email(&user.email).await {
                        verified = auth.users().verify_password(&rec, pw).await.unwrap_or(false);
                    }
                }
            }
            if !verified {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "Current password or valid 2FA code is required to disable 2FA" })),
                )
                    .into_response();
            }
        }
    }
    match store.delete(user.id).await {
        Ok(removed) => (StatusCode::OK, Json(json!({ "disabled": removed }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct VerifyEmailRequest {
    pub token: String,
}

pub async fn verify_email(
    Extension(auth): Extension<Auth>,
    Json(body): Json<VerifyEmailRequest>,
) -> Response {
    let verified = auth
        .verification_secrets()
        .find_map(|s| crate::enterprise::verify_email_verification_token(&body.token, s).ok())
        .ok_or(());
    match verified {
        Ok(email) => match auth.users().mark_email_verified(&email).await {
            Ok(true) => (
                StatusCode::OK,
                Json(json!({ "verified": true, "email": email, "persisted": true })),
            )
                .into_response(),
            Ok(false) | Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "verified": false, "error": "Failed to persist email verification" })),
            )
                .into_response(),
        },
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "verified": false, "error": "Invalid or expired verification token" })),
        )
            .into_response(),
    }
}

pub async fn oauth_authorize(
    oauth: Option<Extension<crate::OAuth>>,
    state_store: Option<Extension<crate::OAuthStateStore>>,
) -> Response {
    let Some(Extension(provider)) = oauth else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "OAuth extension is not configured" })),
        )
            .into_response();
    };
    let state = crate::OAuth::generate_state();
    let (verifier, challenge) = crate::OAuth::generate_pkce();
    let url = provider.redirect_url_with_pkce(&state, &challenge);
    if let Some(Extension(store)) = state_store {
        store.store(&state, &verifier, 600).await;
        return (
            StatusCode::OK,
            Json(json!({
                "authorize_url": url,
                "state": state,
            })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        Json(json!({
            "authorize_url": url,
            "state": state,
            "code_verifier": verifier,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct OAuthCallbackRequest {
    pub code: String,
    pub state: String,
    pub expected_state: Option<String>,
    pub code_verifier: Option<String>,
}

pub async fn oauth_callback(
    oauth: Option<Extension<crate::OAuth>>,
    state_store: Option<Extension<crate::OAuthStateStore>>,
    auth_ext: Option<Extension<Auth>>,
    Json(body): Json<OAuthCallbackRequest>,
) -> Response {
    let resolved_verifier = if let Some(Extension(store)) = state_store {
        let Some(verifier) = store.consume(&body.state).await else {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Invalid or expired OAuth state" })),
            )
                .into_response();
        };
        Some(verifier)
    } else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "OAuthStateStore extension is required for CSRF-safe OAuth callbacks" })),
        )
            .into_response();
    };

    let Some(Extension(provider)) = oauth else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "OAuth extension is not configured" })),
        )
            .into_response();
    };
    #[cfg(feature = "oauth")]
    {
        let res = match resolved_verifier.as_deref() {
            Some(v) if !v.is_empty() => provider.user_from_code_with_pkce(&body.code, v).await,
            _ => provider.user_from_code(&body.code).await,
        };
        match res {
            Ok(social_user) => {
                if let (Some(Extension(auth)), Some(email)) = (auth_ext, social_user.email.as_deref()) {
                    if let Ok(Some(rec)) = auth.users().find_by_email(email).await {
                        if !rec.user.is_active {
                            return (
                                StatusCode::FORBIDDEN,
                                Json(json!({ "error": "Account is inactive or suspended" })),
                            )
                                .into_response();
                        }
                        return issue_user_session_response(&auth, rec.user, StatusCode::OK).await;
                    }
                    let display_name = social_user
                        .name
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(email);
                    if let Ok(random_pw) = crate::token::try_generate_secure_token() {
                        if let Ok(hashed) = crate::hasher::hash_password_async(random_pw).await {
                            if let Ok(Some(created)) =
                                auth.users().create_user(display_name, email, &hashed).await
                            {
                                let _ = auth.users().mark_email_verified(email).await;
                                return issue_user_session_response(
                                    &auth,
                                    created,
                                    StatusCode::CREATED,
                                )
                                .await;
                            }
                        }
                    }
                }
                (StatusCode::OK, Json(social_user)).into_response()
            }
            Err(e) => (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response(),
        }
    }
    #[cfg(not(feature = "oauth"))]
    {
        let _ = (provider, resolved_verifier, auth_ext);
        (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "OAuth Cargo feature is not enabled" })),
        )
            .into_response()
    }
}

#[derive(Debug, Deserialize)]
pub struct PasskeyRegisterStartRequest {
    pub rp_id: String,
    pub rp_name: String,
}

pub const DEFAULT_PASSKEY_CHALLENGE_TTL_SECS: u64 = 300;

fn passkey_challenge_ttl_secs() -> u64 {
    syathir_core::env_parse("PASSKEY_CHALLENGE_TTL_SECS", DEFAULT_PASSKEY_CHALLENGE_TTL_SECS)
        .unwrap_or(DEFAULT_PASSKEY_CHALLENGE_TTL_SECS)
        .max(30)
}

fn configured_passkey_rp_id() -> Option<String> {
    if let Ok(rp) = std::env::var("PASSKEY_RP_ID") {
        let trimmed = rp.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_ascii_lowercase());
        }
    }
    if let Ok(url) = std::env::var("APP_URL") {
        let stripped = url
            .trim()
            .strip_prefix("https://")
            .or_else(|| url.trim().strip_prefix("http://"))
            .unwrap_or(url.trim());
        let host = stripped
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .trim();
        if !host.is_empty() {
            return Some(host.to_ascii_lowercase());
        }
    }
    None
}

fn validate_passkey_rp_id(requested: &str) -> std::result::Result<String, &'static str> {
    let req = requested.trim().to_ascii_lowercase();
    if let Some(expected) = configured_passkey_rp_id() {
        if req.is_empty() || req == expected {
            return Ok(expected);
        }
        return Err("Passkey rp_id does not match server PASSKEY_RP_ID / APP_URL");
    }
    if syathir_core::is_production() {
        return Err("PASSKEY_RP_ID or APP_URL must be configured in production");
    }
    if req.is_empty() {
        Ok("localhost".to_string())
    } else {
        Ok(req)
    }
}

fn validate_passkey_origin(client_json: &serde_json::Value, expected_rp_id: &str) -> std::result::Result<(), &'static str> {
    let explicit_origin = std::env::var("PASSKEY_ORIGIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("APP_URL").ok().filter(|s| !s.trim().is_empty()));
    let origin = client_json.get("origin").and_then(|v| v.as_str()).map(str::trim);
    match (explicit_origin, origin) {
        (Some(expected), Some(actual)) => {
            if actual.trim_end_matches('/').eq_ignore_ascii_case(expected.trim_end_matches('/')) {
                Ok(())
            } else {
                Err("clientDataJSON origin mismatch")
            }
        }
        (Some(_), None) => Err("clientDataJSON missing required origin"),
        (None, Some(actual)) => {
            let https_ok = actual
                .strip_prefix("https://")
                .map(|h| h.split(':').next().unwrap_or("").eq_ignore_ascii_case(expected_rp_id))
                .unwrap_or(false);
            let dev_http_ok = !syathir_core::is_production()
                && actual
                    .strip_prefix("http://")
                    .map(|h| h.split(':').next().unwrap_or("").eq_ignore_ascii_case(expected_rp_id))
                    .unwrap_or(false);
            if https_ok || dev_http_ok {
                Ok(())
            } else {
                Err("clientDataJSON origin does not match rp_id")
            }
        }
        (None, None) if syathir_core::is_production() => Err("clientDataJSON missing required origin"),
        (None, None) => Ok(()),
    }
}

pub async fn passkey_register_start(
    AuthUser(user): AuthUser,
    passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
    Json(body): Json<PasskeyRegisterStartRequest>,
) -> Response {
    let Some(Extension(store)) = passkey_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "PasskeyStore extension is not configured" })),
        )
            .into_response();
    };
    let rp_id = match validate_passkey_rp_id(&body.rp_id) {
        Ok(id) => id,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response();
        }
    };
    match crate::passkey::PasskeyRegistrationChallenge::new(
        rp_id.clone(),
        body.rp_name,
        user.id.to_string(),
        user.email,
    ) {
        Ok(challenge) => {
            if let Err(e) = store
                .store_challenge(&challenge.challenge, &rp_id, passkey_challenge_ttl_secs())
                .await
            {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response();
            }
            (StatusCode::OK, Json(challenge)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct PasskeyRegisterFinishRequest {
    pub credential_id: String,
    pub public_key_b64: String,
    pub alg: i32,
    pub client_data_json_b64: String,
}

pub async fn passkey_register_finish(
    AuthUser(user): AuthUser,
    passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
    Json(body): Json<PasskeyRegisterFinishRequest>,
) -> Response {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    let Some(Extension(store)) = passkey_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "PasskeyStore extension is not configured" })),
        )
            .into_response();
    };
    if !matches!(body.alg, -7 | -8 | -257) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Unsupported COSE algorithm (supported: -7 ES256, -8 EdDSA, -257 RS256)" })),
        )
            .into_response();
    }
    if URL_SAFE_NO_PAD.decode(body.public_key_b64.trim()).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid public_key_b64 encoding" })),
        )
            .into_response();
    }
    let Ok(client_data) = URL_SAFE_NO_PAD.decode(body.client_data_json_b64.trim()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid client_data_json encoding" })),
        )
            .into_response();
    };
    let Ok(client_json) = serde_json::from_slice::<serde_json::Value>(&client_data) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid clientDataJSON payload" })),
        )
            .into_response();
    };
    let is_create = client_json.get("type").and_then(|v| v.as_str()) == Some("webauthn.create");
    let challenge = client_json
        .get("challenge")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !is_create || challenge.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "clientDataJSON must contain type='webauthn.create' and challenge" })),
        )
            .into_response();
    }
    let expected_rp_id = match store.consume_challenge(challenge).await {
        Ok(Some(rp_id)) => rp_id,
        _ => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Invalid or expired passkey registration challenge" })),
            )
                .into_response();
        }
    };
    if let Err(msg) = validate_passkey_origin(&client_json, &expected_rp_id) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response();
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let rec = crate::passkey::PasskeyRecord {
        credential: crate::passkey::StoredPasskeyCredential {
            credential_id: body.credential_id.clone(),
            public_key_spki: body.public_key_b64,
            counter: 0,
            user_id: user.id.to_string(),
            created_at_ms: now_ms,
        },
        alg: body.alg,
    };
    if let Err(e) = store.save_credential(rec).await {
        let status = match e {
            syathir_core::SyathirError::Conflict(_) => StatusCode::CONFLICT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        return (status, Json(json!({ "error": e.to_string() }))).into_response();
    }
    (
        StatusCode::CREATED,
        Json(json!({ "registered": true, "credential_id": body.credential_id })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct PasskeyLoginStartRequest {
    pub rp_id: String,
    pub allowed_credential_ids: Vec<String>,
}

pub async fn passkey_login_start(
    passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
    Json(body): Json<PasskeyLoginStartRequest>,
) -> Response {
    let Some(Extension(store)) = passkey_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "PasskeyStore extension is not configured" })),
        )
            .into_response();
    };
    let rp_id = match validate_passkey_rp_id(&body.rp_id) {
        Ok(id) => id,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response();
        }
    };
    match crate::passkey::PasskeyAuthenticationChallenge::new(
        rp_id.clone(),
        &body.allowed_credential_ids,
    ) {
        Ok(challenge) => {
            if let Err(e) = store
                .store_challenge(&challenge.challenge, &rp_id, passkey_challenge_ttl_secs())
                .await
            {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response();
            }
            (StatusCode::OK, Json(challenge)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct PasskeyLoginFinishRequest {
    pub credential_id: Option<String>,
    pub authenticator_data_b64: String,
    pub client_data_json_b64: String,
    pub signature_b64: String,
}

pub async fn passkey_login_finish(
    passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
    auth_ext: Option<Extension<Auth>>,
    Json(body): Json<PasskeyLoginFinishRequest>,
) -> Response {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use sha2::{Digest, Sha256};

    let Ok(auth_data) = URL_SAFE_NO_PAD.decode(body.authenticator_data_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid authenticator_data encoding" }))).into_response();
    };
    let Ok(client_data) = URL_SAFE_NO_PAD.decode(body.client_data_json_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid client_data_json encoding" }))).into_response();
    };
    let Ok(sig) = URL_SAFE_NO_PAD.decode(body.signature_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid signature encoding" }))).into_response();
    };
    if auth_data.len() < 37 || (auth_data[32] & 0x01) == 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid authenticatorData or missing User Present flag" })),
        )
            .into_response();
    }
    let Ok(client_json) = serde_json::from_slice::<serde_json::Value>(&client_data) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid clientDataJSON payload" }))).into_response();
    };
    let is_get = client_json.get("type").and_then(|v| v.as_str()) == Some("webauthn.get");
    let challenge = client_json
        .get("challenge")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !is_get || challenge.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "clientDataJSON must contain type='webauthn.get' and non-empty challenge" })),
        )
            .into_response();
    }

    let Some(Extension(store)) = passkey_store else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({
                "error": "PasskeyStore extension is not configured; mount Arc<dyn PasskeyStore> to enable passkey login."
            })),
        )
            .into_response();
    };
    let Some(cred_id) = body.credential_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "credential_id is required" })),
        )
            .into_response();
    };
    let Ok(Some(expected_rp_id)) = store.consume_challenge(challenge).await else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Invalid or expired passkey login challenge" })),
        )
            .into_response();
    };
    if let Err(msg) = validate_passkey_origin(&client_json, &expected_rp_id) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response();
    }
    let expected_rp_hash = Sha256::digest(expected_rp_id.as_bytes());
    if auth_data[..32] != expected_rp_hash[..] {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "authenticatorData rpIdHash mismatch" })),
        )
            .into_response();
    }
    let Ok(Some(mut record)) = store.find_credential(cred_id).await else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Unknown passkey credential" })),
        )
            .into_response();
    };
    let Ok(pk) = URL_SAFE_NO_PAD.decode(record.credential.public_key_spki.trim()) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Stored passkey public key is malformed" })),
        )
            .into_response();
    };
    let incoming_counter = u32::from_be_bytes([auth_data[33], auth_data[34], auth_data[35], auth_data[36]]);
    if let Err(msg) = record.credential.verify_and_increment_counter(incoming_counter) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response();
    }
    if let Err(msg) = crate::passkey::verify_webauthn_assertion(
        &pk,
        record.alg,
        &auth_data,
        &client_data,
        &sig,
    ) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response();
    }
    if let Err(e) = store.update_counter(cred_id, record.credential.counter).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    if let Some(Extension(auth)) = auth_ext {
        if let Ok(uid) = record.credential.user_id.parse::<i64>() {
            if let Ok(Some(user)) = auth.users().find_by_id(uid).await {
                if !user.is_active {
                    return (
                        StatusCode::FORBIDDEN,
                        Json(json!({ "error": "Account is inactive or suspended" })),
                    )
                        .into_response();
                }
                return issue_user_session_response(&auth, user, StatusCode::OK).await;
            }
        }
    }
    (
        StatusCode::OK,
        Json(json!({ "verified": true, "next_counter": record.credential.counter })),
    )
        .into_response()
}

#[cfg(test)]
mod route_lifecycle_tests {
    use super::*;
    use crate::provider::{MemoryUserProvider, UserProvider};
    use crate::totp::{MemoryTotpStore, Totp};

    #[tokio::test]
    async fn test_register_change_password_and_2fa_lifecycle() {
        let users = Arc::new(MemoryUserProvider::new());
        let auth = Auth::with_all(
            users.clone(),
            Arc::new(crate::MemoryTokenStore::new()),
            Arc::new(crate::LoginThrottler::default()),
            "0123456789abcdef0123456789abcdef",
        );
        let totp_store: Arc<dyn crate::TotpStore> = Arc::new(MemoryTotpStore::new());

        // 1. Register new user
        let reg_resp = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                email: "newuser@example.com".into(),
                password: "StrongPassword123!".into(),
                name: "New User".into(),
            }),
        )
        .await;
        assert_eq!(reg_resp.status(), StatusCode::CREATED);

        let dup_resp = register(
            Extension(auth.clone()),
            None,
            None,
            HeaderMap::new(),
            Json(RegisterRequest {
                email: "newuser@example.com".into(),
                password: "StrongPassword123!".into(),
                name: "Dup User".into(),
            }),
        )
        .await;
        assert_eq!(dup_resp.status(), StatusCode::CONFLICT);

        let user = users
            .find_by_email("newuser@example.com")
            .await
            .unwrap()
            .unwrap()
            .user;

        // 2. Change password with valid current password
        let chg_resp = change_password(
            AuthUser(user.clone()),
            Extension(auth.clone()),
            Json(ChangePasswordRequest {
                current_password: "StrongPassword123!".into(),
                new_password: "EvenStrongerPassword456!".into(),
            }),
        )
        .await;
        assert_eq!(chg_resp.status(), StatusCode::OK);
        let updated = users
            .find_by_email("newuser@example.com")
            .await
            .unwrap()
            .unwrap();
        assert!(users
            .verify_password(&updated, "EvenStrongerPassword456!")
            .await
            .unwrap());

        // 3. 2FA setup -> verify -> disable
        let setup_resp = totp_setup(
            AuthUser(user.clone()),
            Some(Extension(totp_store.clone())),
        )
        .await;
        assert_eq!(setup_resp.status(), StatusCode::OK);
        let state = totp_store.load(user.id).await.unwrap().unwrap();
        assert!(!state.enabled);

        let code = Totp::new(&state.secret_base32)
            .unwrap()
            .generate_current_code()
            .unwrap();
        let verify_resp = totp_verify(
            AuthUser(user.clone()),
            Some(Extension(totp_store.clone())),
            Json(TotpVerifyRequest { code }),
        )
        .await;
        assert_eq!(verify_resp.status(), StatusCode::OK);
        assert!(totp_store.load(user.id).await.unwrap().unwrap().enabled);

        let re_setup_resp = totp_setup(
            AuthUser(user.clone()),
            Some(Extension(totp_store.clone())),
        )
        .await;
        assert_eq!(re_setup_resp.status(), StatusCode::CONFLICT);

        let unauth_disable = totp_disable(
            AuthUser(user.clone()),
            Extension(auth.clone()),
            Some(Extension(totp_store.clone())),
            None,
        )
        .await;
        assert_eq!(unauth_disable.status(), StatusCode::UNAUTHORIZED);

        let disable_resp = totp_disable(
            AuthUser(user.clone()),
            Extension(auth.clone()),
            Some(Extension(totp_store.clone())),
            Some(Json(TotpDisableRequest {
                password: Some("EvenStrongerPassword456!".into()),
                code: None,
            })),
        )
        .await;
        assert_eq!(disable_resp.status(), StatusCode::OK);
        assert!(totp_store.load(user.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_oauth_state_store_one_time_consume() {
        let store = crate::OAuthStateStore::new();
        store.store("st-123", "verifier-abc", 300).await;
        assert_eq!(store.consume("st-123").await.as_deref(), Some("verifier-abc"));
        assert_eq!(store.consume("st-123").await, None);
    }
}
