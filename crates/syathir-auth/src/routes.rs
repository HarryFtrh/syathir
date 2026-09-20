//! Built-in auth HTTP routes — nest under `/auth`.

use axum::http::{header, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde_json::{json, Value};

use crate::{Auth, AuthUser, Credentials, User};

/// Router to nest at `/auth` → `/auth/login`, `/auth/me`, `/auth/logout`.
pub fn router() -> Router {
    Router::new()
        .route("/login", post(login))
        .route("/me", get(me))
        .route("/logout", post(logout))
}

/// `POST /auth/login` body: `{ "email", "password" }` → `{ "token", "user" }`.
pub async fn login(
    Extension(auth): Extension<Auth>,
    Json(body): Json<Credentials>,
) -> std::result::Result<Json<Value>, StatusCode> {
    let (token, user) = auth
        .attempt(&body)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    Ok(Json(json!({ "token": token, "user": user })))
}

/// `GET /auth/me` — requires `Authorization: Bearer …`.
pub async fn me(AuthUser(user): AuthUser) -> Json<User> {
    Json(user)
}

/// `POST /auth/logout` — revokes the active bearer token (requires valid Authorization header).
pub async fn logout(
    Extension(auth): Extension<Auth>,
    req: axum::extract::Request,
) -> std::result::Result<Json<Value>, StatusCode> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let _ = auth.logout(&token).await;
    Ok(Json(json!({ "ok": true })))
}
