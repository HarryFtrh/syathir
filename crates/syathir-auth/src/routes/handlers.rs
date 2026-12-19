use super::*;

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
                if let Some(state) = loaded {
                    if state.enabled {
                        let totp_email_key = format!("totp:email:{}", creds.email.trim().to_ascii_lowercase());
                        if let Err(retry_after) = auth.throttler().check(&totp_email_key).await {
                            let _ = auth.logout(&token).await;
                            return (
                                StatusCode::TOO_MANY_REQUESTS,
                                [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
                                Json(json!({
                                    "success": false,
                                    "code": ERR_CODE_TOO_MANY_REQUESTS,
                                    "error": "Too many failed 2FA attempts. Please try again later.",
                                    "retry_after": retry_after
                                })),
                            )
                                .into_response();
                        }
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
                        let totp_ok = store
                            .verify_and_record_totp(user.id, supplied)
                            .await
                            .unwrap_or(false);
                        let recovery_ok = if totp_ok {
                            false
                        } else {
                            match store.consume_recovery_code(user.id, supplied).await {
                                Ok(ok) => ok,
                                Err(e) => {
                                    let _ = auth.logout(&token).await;
                                    tracing::error!(user_id = user.id, error = %e, "Failed to atomically consume recovery code");
                                    return (
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        Json(json!({
                                            "success": false,
                                            "code": ERR_CODE_INTERNAL_ERROR,
                                            "error": "Failed to persist recovery code consumption"
                                        })),
                                    )
                                        .into_response();
                                }
                            }
                        };
                        if !totp_ok && !recovery_ok {
                            let _ = auth.logout(&token).await;
                            auth.throttler().record_failure(&totp_email_key).await;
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
                        auth.throttler().clear(&totp_email_key).await;
                    }
                }
            }

            // Note: intentionally do NOT clear `ip_key` on login success — clearing
            // the per-IP counter would let an attacker with one valid account reset
            // brute-force throttling for all other accounts from the same IP.

            let is_prod = syathir_core::is_production_like();

            let max_age = if body.remember_me {
                Some(auth.config().remember_me_max_age_secs)
            } else {
                Some(auth.config().session_max_age_secs)
            };

            let cookie =
                build_session_cookie_with_config(auth.config(), &token, max_age, is_prod);

            let mut payload = json!({ "token": token, "user": user });
            if let Some(Extension(rstore)) = refresh_store {
                match rstore.try_issue_refresh_only(&user.id.to_string()).await {
                    Ok(refresh_token) => {
                        payload["refresh_token"] = json!(refresh_token);
                    }
                    Err(e) => {
                        tracing::error!("Failed to generate refresh token: {e}");
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "error": "Failed to issue refresh token" })),
                        )
                            .into_response();
                    }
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

pub async fn logout_all(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
) -> Response {
    if let Some(Extension(rstore)) = refresh_store {
        rstore.revoke_all_for_subject(&user.id.to_string()).await;
    }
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

    // Only expose reset_token in HTTP response during local development/test (never in production or staging).
    let app_env = std::env::var("APP_ENV")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let is_prod_or_staging = syathir_core::is_production() || app_env == "staging" || app_env == "stage";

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
            if !is_prod_or_staging {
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
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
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
            tracing::error!("Password reset hashing failure: {e}");
            let msg = if syathir_core::is_production_like() {
                "Internal server error".to_string()
            } else {
                format!("Hashing failure: {e}")
            };
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "success": false,
                    "code": ERR_CODE_HASHING_FAILED,
                    "error": msg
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

    if let Some(Extension(rstore)) = refresh_store {
        rstore.revoke_all_for_subject(&user_record.user.id.to_string()).await;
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

#[derive(Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

impl std::fmt::Debug for RefreshRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshRequest")
            .field("refresh_token", &"[REDACTED]")
            .finish()
    }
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
    let subject_before_rotate = store.subject_of(&body.refresh_token).await;
    if let Some(ref subj) = subject_before_rotate {
        if let Ok(uid) = subj.parse::<i64>() {
            match auth.users().find_by_id(uid).await {
                Ok(Some(u)) if u.is_active => {}
                Ok(Some(_)) => {
                    store.revoke_all_for_subject(subj).await;
                    let _ = auth.tokens().revoke_all_for_subject(subj).await;
                    return (
                        StatusCode::FORBIDDEN,
                        Json(json!({ "success": false, "code": ERR_CODE_ACCOUNT_SUSPENDED, "error": "Account is inactive or suspended" })),
                    )
                        .into_response();
                }
                Ok(None) => {
                    store.revoke_all_for_subject(subj).await;
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "success": false, "error": "Invalid or reused refresh token" })),
                    )
                        .into_response();
                }
                Err(_) => {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({ "success": false, "error": "User store temporarily unavailable" })),
                    )
                        .into_response();
                }
            }
        }
    }
    match store.rotate(auth.tokens(), &body.refresh_token).await {
        Ok(pair) => {
            if let (Some(reg), Some(uid)) = (
                auth.session_registry(),
                subject_before_rotate.as_deref().and_then(|s| s.parse::<i64>().ok()),
            ) {
                let sid = crate::enterprise::SessionRegistry::derive_session_id(&pair.access_token);
                let _ = reg
                    .register_async(
                        sid,
                        uid,
                        None,
                        None,
                        Vec::new(),
                        Some(std::time::Duration::from_secs(pair.expires_in)),
                    )
                    .await;
            }
            let is_prod = syathir_core::is_production_like();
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

pub(super) async fn issue_user_session_response(auth: &Auth, user: User, status: StatusCode) -> Response {
    let ttl = std::time::Duration::from_secs(auth.config().session_max_age_secs);
    let token = match auth.tokens().issue_with_ttl(&user.id.to_string(), Some(ttl)).await {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("Session token issue failure: {e}");
            let msg = if syathir_core::is_production_like() {
                "Internal server error".to_string()
            } else {
                e.to_string()
            };
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": msg })),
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

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}

impl std::fmt::Debug for RegisterRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisterRequest")
            .field("name", &self.name)
            .field("email", &self.email)
            .field("password", &"[REDACTED]")
            .finish()
    }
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
        Err(e) => {
            tracing::error!("User registration failed: {e}");
            let msg = if syathir_core::is_production_like() {
                "Internal server error".to_string()
            } else {
                e.to_string()
            };
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": msg })),
            )
                .into_response()
        }
    }
}
#[derive(Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

impl std::fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &"[REDACTED]")
            .field("new_password", &"[REDACTED]")
            .finish()
    }
}

pub async fn change_password(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
    Json(body): Json<ChangePasswordRequest>,
) -> Response {
    let pw_key = format!("change_pw:user:{}", user.id);
    if let Err(retry_after) = auth.throttler().check(&pw_key).await {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
            Json(json!({ "code": ERR_CODE_TOO_MANY_REQUESTS, "error": "Too many password change attempts", "retry_after": retry_after })),
        )
            .into_response();
    }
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
        auth.throttler().record_failure(&pw_key).await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": ERR_CODE_INVALID_CREDENTIALS, "error": "Current password is incorrect" })),
        )
            .into_response();
    }
    auth.throttler().clear(&pw_key).await;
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
            if let Some(Extension(rstore)) = refresh_store {
                rstore.revoke_all_for_subject(&user.id.to_string()).await;
            }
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
