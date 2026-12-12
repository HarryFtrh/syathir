use axum::extract::ConnectInfo;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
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
        .route("/refresh", post(refresh_token))
        .route("/verify-email", post(verify_email))
        .route("/oauth/authorize", get(oauth_authorize))
        .route("/oauth/callback", post(oauth_callback))
        .route("/passkeys/register/start", post(passkey_register_start))
        .route("/passkeys/login/start", post(passkey_login_start))
        .route("/passkeys/login/finish", post(passkey_login_finish))
        .route("/me", get(me))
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

pub async fn oauth_metadata(headers: HeaderMap) -> Json<OAuthMetadata> {
    let clean_base = if let Ok(app_url) = std::env::var("APP_URL") {
        let trimmed = app_url.trim().trim_end_matches('/');
        if !trimmed.is_empty() && (trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
            trimmed.to_string()
        } else {
            "https://syathir.dev".to_string()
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
            None => "https://syathir.dev".to_string(),
        }
    };
    let clean_base = clean_base.trim_end_matches('/');

    Json(OAuthMetadata {
        issuer: clean_base.to_string(),
        token_endpoint: format!("{clean_base}/auth/login"),
        jwks_uri: Some(format!("{clean_base}/.well-known/jwks.json")),
        introspection_endpoint: format!("{clean_base}/auth/introspect"),
        revocation_endpoint: format!("{clean_base}/auth/logout"),
        userinfo_endpoint: format!("{clean_base}/auth/me"),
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
        .map(|Extension(state)| state.config.trusted_proxies.clone())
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

    match auth.attempt_with_remember(&creds, body.remember_me).await {
        Ok((token, user)) => {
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

            let mut res = (
                StatusCode::OK,
                Json(json!({ "token": token, "user": user })),
            )
                .into_response();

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
                    "type": "https://syathir.dev/problems/account-suspended",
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
                    "type": "https://syathir.dev/problems/invalid-credentials",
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

pub async fn introspect(
    AuthUser(caller): AuthUser,
    Extension(auth): Extension<Auth>,
    Json(body): Json<IntrospectRequest>,
) -> Response {
    let token = body.token.trim();
    if token.is_empty() {
        return (StatusCode::OK, Json(json!({ "active": false }))).into_response();
    }

    let is_privileged = matches!(
        caller.role.as_str(),
        "admin" | "super_admin" | "service" | "introspect"
    ) || caller
        .roles
        .iter()
        .any(|r| matches!(r.as_str(), "admin" | "super_admin" | "service" | "introspect"))
        || caller
            .permissions
            .iter()
            .any(|p| p == "auth.introspect" || p == "*");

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
                "scope": "read write"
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

    res.headers_mut().insert(
        axum::http::header::HeaderName::from_static("clear-site-data"),
        HeaderValue::from_static("\"cache\", \"cookies\", \"storage\""),
    );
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

    res.headers_mut().insert(
        axum::http::header::HeaderName::from_static("clear-site-data"),
        HeaderValue::from_static("\"cache\", \"cookies\", \"storage\""),
    );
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
                    "type": "https://syathir.dev/problems/invalid-reset-token",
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
                    "type": "https://syathir.dev/problems/invalid-reset-token",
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

    if crate::reset::verify_reset_token_bound(&body.token, user_record.password(), auth.secret()).is_err() {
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
                "type": "https://syathir.dev/problems/invalid-reset-token",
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

    if body.password.trim().len() < 8 {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "success": false,
                "code": "PASSWORD_TOO_SHORT",
                "error": "Password must be at least 8 characters long"
            })),
        )
            .into_response();
    }

    if body.password.len() > crate::hasher::MAX_PASSWORD_LEN {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "success": false,
                "code": "PASSWORD_TOO_LONG",
                "error": format!("Password must be at most {} bytes", crate::hasher::MAX_PASSWORD_LEN)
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

#[derive(Debug, Deserialize)]
pub struct VerifyEmailRequest {
    pub token: String,
}

pub async fn verify_email(
    Extension(auth): Extension<Auth>,
    Json(body): Json<VerifyEmailRequest>,
) -> Response {
    match crate::enterprise::verify_email_verification_token(&body.token, auth.secret()) {
        Ok(email) => (
            StatusCode::OK,
            Json(json!({ "verified": true, "email": email })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "verified": false, "error": "Invalid or expired verification token" })),
        )
            .into_response(),
    }
}

pub async fn oauth_authorize(oauth: Option<Extension<crate::OAuth>>) -> Response {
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
    pub expected_state: String,
    pub code_verifier: Option<String>,
}

pub async fn oauth_callback(
    oauth: Option<Extension<crate::OAuth>>,
    Json(body): Json<OAuthCallbackRequest>,
) -> Response {
    if crate::OAuth::verify_state(&body.expected_state, &body.state).is_err() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Invalid OAuth state" })),
        )
            .into_response();
    }
    let Some(Extension(provider)) = oauth else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({ "error": "OAuth extension is not configured" })),
        )
            .into_response();
    };
    #[cfg(feature = "oauth")]
    {
        let res = match body.code_verifier.as_deref() {
            Some(v) if !v.is_empty() => provider.user_from_code_with_pkce(&body.code, v).await,
            _ => provider.user_from_code(&body.code).await,
        };
        match res {
            Ok(social_user) => (StatusCode::OK, Json(social_user)).into_response(),
            Err(e) => (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response(),
        }
    }
    #[cfg(not(feature = "oauth"))]
    {
        let _ = provider;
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

pub async fn passkey_register_start(
    AuthUser(user): AuthUser,
    Json(body): Json<PasskeyRegisterStartRequest>,
) -> Response {
    let challenge = crate::passkey::PasskeyRegistrationChallenge::new(
        body.rp_id,
        body.rp_name,
        user.id.to_string(),
        user.email,
    );
    (StatusCode::OK, Json(challenge)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct PasskeyLoginStartRequest {
    pub rp_id: String,
    pub allowed_credential_ids: Vec<String>,
}

pub async fn passkey_login_start(Json(body): Json<PasskeyLoginStartRequest>) -> Response {
    let challenge = crate::passkey::PasskeyAuthenticationChallenge::new(
        body.rp_id,
        &body.allowed_credential_ids,
    );
    (StatusCode::OK, Json(challenge)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct PasskeyLoginFinishRequest {
    pub public_key_b64: String,
    pub alg: i32,
    pub authenticator_data_b64: String,
    pub client_data_json_b64: String,
    pub signature_b64: String,
    pub counter: u32,
    pub previous_counter: u32,
}

pub async fn passkey_login_finish(Json(body): Json<PasskeyLoginFinishRequest>) -> Response {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;

    let Ok(pk) = URL_SAFE_NO_PAD.decode(body.public_key_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid public key encoding" }))).into_response();
    };
    let Ok(auth_data) = URL_SAFE_NO_PAD.decode(body.authenticator_data_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid authenticator_data encoding" }))).into_response();
    };
    let Ok(client_data) = URL_SAFE_NO_PAD.decode(body.client_data_json_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid client_data_json encoding" }))).into_response();
    };
    let Ok(sig) = URL_SAFE_NO_PAD.decode(body.signature_b64.trim()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid signature encoding" }))).into_response();
    };

    let mut cred = crate::passkey::StoredPasskeyCredential {
        credential_id: "cred".to_string(),
        public_key_spki: body.public_key_b64,
        counter: body.previous_counter,
        user_id: "0".to_string(),
        created_at_ms: 0,
    };
    if let Err(msg) = cred.verify_and_increment_counter(body.counter) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response();
    }
    if let Err(msg) = crate::passkey::verify_webauthn_assertion(
        &pk,
        body.alg,
        &auth_data,
        &client_data,
        &sig,
    ) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))).into_response();
    }
    (
        StatusCode::OK,
        Json(json!({ "verified": true, "next_counter": cred.counter })),
    )
        .into_response()
}
