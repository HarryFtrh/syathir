use super::*;

mod account;
mod refresh;
mod session;

pub use account::{
    change_password, forgot_password, register, reset_password, ChangePasswordRequest,
    RegisterRequest,
};
pub use refresh::{refresh_token, RefreshRequest};
pub use session::{
    introspect, list_sessions, login, logout, logout_all, me, revoke_other_sessions, revoke_session,
};

pub(super) fn extract_bearer_or_cookie(headers: &HeaderMap, cookie_name: &str) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| extract_session_token_with_name(headers, cookie_name))
}

pub(super) async fn issue_user_session_response(
    auth: &Auth,
    user: User,
    status: StatusCode,
) -> Response {
    let ttl = std::time::Duration::from_secs(auth.config().session_max_age_secs);
    let token = match auth
        .tokens()
        .issue_with_ttl(&user.id.to_string(), Some(ttl))
        .await
    {
        Ok(t) => t,
        Err(e) => return internal_err("issue_user_session.issue", e),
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
    let is_prod = syathir_core::is_production_like();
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
