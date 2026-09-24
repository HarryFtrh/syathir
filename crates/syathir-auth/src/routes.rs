//! Built-in auth HTTP routes — nest under `/auth`.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::session::{
    build_clear_session_cookie_with_name, build_session_cookie_with_name,
    extract_session_token_with_name,
};
use crate::{
    Auth, AuthUser, Credentials, User, DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS,
    DEFAULT_REMEMBER_ME_MAX_AGE_SECS, DEFAULT_SESSION_MAX_AGE_SECS,
};

/// Router to nest at `/auth` →
/// - `POST /auth/login`
/// - `GET /auth/me`
/// - `POST /auth/logout`
/// - `POST /auth/logout-all`
/// - `POST /auth/forgot-password`
/// - `POST /auth/reset-password`
pub fn router() -> Router {
    Router::new()
        .route("/login", post(login))
        .route("/me", get(me))
        .route("/logout", post(logout))
        .route("/logout-all", post(logout_all))
        .route("/forgot-password", post(forgot_password))
        .route("/reset-password", post(reset_password))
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

/// Machine-readable authentication error codes.
pub const ERR_CODE_TOO_MANY_REQUESTS: &str = "AUTH_TOO_MANY_REQUESTS";
pub const ERR_CODE_ACCOUNT_SUSPENDED: &str = "AUTH_ACCOUNT_SUSPENDED";
pub const ERR_CODE_INVALID_CREDENTIALS: &str = "AUTH_INVALID_CREDENTIALS";
pub const ERR_CODE_SESSION_REVOCATION_FAILED: &str = "AUTH_SESSION_REVOCATION_FAILED";
pub const ERR_CODE_INVALID_RESET_TOKEN: &str = "AUTH_INVALID_RESET_TOKEN";
pub const ERR_CODE_HASHING_FAILED: &str = "AUTH_HASHING_FAILED";
pub const ERR_CODE_PASSWORD_UPDATE_FAILED: &str = "AUTH_PASSWORD_UPDATE_FAILED";
pub const ERR_CODE_INTERNAL_ERROR: &str = "AUTH_INTERNAL_ERROR";

/// `POST /auth/login` body: `{ "email", "password", "remember_me"?: bool }`.
///
/// Sets `Set-Cookie: _syathir_session=...` and returns `{ "token": "...", "user": {...} }`.
/// If rate-limited / locked out, returns 429 Too Many Requests with `Retry-After`.
pub async fn login(
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Response {
    let client_ip = headers
        .get("x-forwarded-for")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(|s| s.trim().to_string());

    if let Some(ref ip) = client_ip {
        if let Err(retry_after) = auth.throttler().check(ip).await {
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
            if let Some(ref ip) = client_ip {
                auth.throttler().clear(ip).await;
            }

            let is_prod = syathir_core::is_production();

            let max_age = if body.remember_me {
                Some(DEFAULT_REMEMBER_ME_MAX_AGE_SECS)
            } else {
                Some(DEFAULT_SESSION_MAX_AGE_SECS)
            };

            let cookie =
                build_session_cookie_with_name(auth.cookie_name(), &token, max_age, is_prod);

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
            if let Some(ref ip) = client_ip {
                auth.throttler().record_failure(ip).await;
            }
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_ACCOUNT_SUSPENDED,
                    "error": "Account is inactive or suspended"
                })),
            )
                .into_response()
        }
        Err(_) => {
            if let Some(ref ip) = client_ip {
                auth.throttler().record_failure(ip).await;
            }
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_INVALID_CREDENTIALS,
                    "error": "Invalid email or password"
                })),
            )
                .into_response()
        }
    }
}

/// `GET /auth/me` — requires active authentication (Bearer token or session cookie).
pub async fn me(AuthUser(user): AuthUser) -> Json<User> {
    Json(user)
}

/// `POST /auth/logout` — revokes the active token and clears session cookie.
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
        HeaderValue::from_str(&build_clear_session_cookie_with_name(auth.cookie_name()))
    {
        res.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }
    res
}

/// `POST /auth/logout-all` — revokes all active sessions for the authenticated user and clears cookie.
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
        HeaderValue::from_str(&build_clear_session_cookie_with_name(auth.cookie_name()))
    {
        res.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }
    res
}

/// `POST /auth/forgot-password` body: `{ "email": "..." }`.
/// Emits uniform response message to prevent email enumeration.
pub async fn forgot_password(
    Extension(auth): Extension<Auth>,
    Json(body): Json<ForgotPasswordRequest>,
) -> Response {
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

    if user.is_some() {
        if let Ok(token) = crate::reset::generate_reset_token(
            &normalized_email,
            auth.secret(),
            DEFAULT_PASSWORD_RESET_TOKEN_TTL_SECS,
        ) {
            // In non-production environments, expose token for automated API/CLI testing
            if !is_prod {
                res_data.insert("reset_token".into(), json!(token));
            }
        }
    }

    (StatusCode::OK, Json(Value::Object(res_data))).into_response()
}

/// `POST /auth/reset-password` body: `{ "token": "...", "password": "..." }`.
pub async fn reset_password(
    Extension(auth): Extension<Auth>,
    Json(body): Json<ResetPasswordRequest>,
) -> Response {
    let email = match crate::reset::verify_reset_token(&body.token, auth.secret()) {
        Ok(email) => email.trim().to_lowercase(),
        Err(_) => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_INVALID_RESET_TOKEN,
                    "error": "Invalid or expired password reset token"
                })),
            )
                .into_response();
        }
    };

    // Hash new password with Argon2id + salt
    let hashed = match crate::hasher::hash_password(&body.password) {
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

    // Revoke all existing sessions for this user so old sessions cannot be hijacked
    if let Ok(Some(record)) = auth.users().find_by_email(&email).await {
        if let Err(e) = auth.logout_all(&record.user).await {
            tracing::warn!(error = %e, user = %record.user.id, "Failed to revoke sessions after password reset");
        }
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
        HeaderValue::from_str(&build_clear_session_cookie_with_name(auth.cookie_name()))
    {
        res.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }

    res
}
