use super::*;

pub async fn forgot_password(
    Extension(auth): Extension<Auth>,
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<ForgotPasswordRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let ip_key = has_known_ip.then(|| format!("ip:forgot:{client_ip}"));
    if let Some(ref key) = ip_key {
        if let Err(retry_after) = auth.throttler().check(key).await {
            return throttled_err(
                retry_after,
                "Too many password reset requests from this IP. Please try again later.",
                true,
            );
        }
    }
    let normalized_email = body.email.trim().to_lowercase();
    let throttle_key = format!("forgot:email:{normalized_email}");
    if let Err(retry_after) = auth.throttler().check(&throttle_key).await {
        return throttled_err(
            retry_after,
            "Too many password reset requests for this account. Please try again later.",
            true,
        );
    }
    auth.throttler().record_failure(&throttle_key).await;
    if let Some(ref key) = ip_key {
        auth.throttler().record_failure(key).await;
    }
    let Ok(user) = auth.users().find_by_email(&normalized_email).await else {
        return code_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            ERR_CODE_INTERNAL_ERROR,
            "Failed to process forgot password request",
        );
    };

    // Fail closed: only expose reset_token in HTTP response when explicitly opted in via
    // AUTH_EXPOSE_RESET_TOKEN=true AND running in a non-production environment.
    let expose_reset_token = !syathir_core::is_production_like()
        && syathir_core::env_bool("AUTH_EXPOSE_RESET_TOKEN", false);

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
            if expose_reset_token {
                res_data.insert("reset_token".into(), json!(token));
            }
            if let Some(sender) = auth.password_reset_sender() {
                if let Err(e) = sender
                    .send_reset_instructions(&normalized_email, &token)
                    .await
                {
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
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<ResetPasswordRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let ip_key = has_known_ip.then(|| format!("ip:reset:{client_ip}"));
    if let Some(ref key) = ip_key {
        if let Err(retry_after) = auth.throttler().check(key).await {
            return throttled_err(
                retry_after,
                "Too many password reset attempts from this IP. Please try again later.",
                true,
            );
        }
    }
    let token_key = format!("reset:token:{}", crate::token::hash_token(&body.token));
    if let Err(retry_after) = auth.throttler().check(&token_key).await {
        return throttled_err(
            retry_after,
            "Too many password reset attempts. Please try again later.",
            true,
        );
    }

    let invalid_reset = || {
        problem_err(
            StatusCode::UNAUTHORIZED,
            "invalid-reset-token",
            "Unauthorized",
            ERR_CODE_INVALID_RESET_TOKEN,
            "Invalid or expired password reset token",
        )
    };

    let email = match crate::reset::extract_token_email(&body.token) {
        Ok(email) => email.trim().to_lowercase(),
        Err(_) => {
            auth.throttler().record_failure(&token_key).await;
            if let Some(ref key) = ip_key {
                auth.throttler().record_failure(key).await;
            }
            return invalid_reset();
        }
    };

    let email_key = format!("reset:email:{email}");
    if let Err(retry_after) = auth.throttler().check(&email_key).await {
        return throttled_err(
            retry_after,
            "Too many password reset attempts for this account. Please try again later.",
            true,
        );
    }

    let Ok(Some(user_record)) = auth.users().find_by_email(&email).await else {
        auth.throttler().record_failure(&token_key).await;
        auth.throttler().record_failure(&email_key).await;
        if let Some(ref key) = ip_key {
            auth.throttler().record_failure(key).await;
        }
        return invalid_reset();
    };

    let reset_ok = auth.verification_secrets().any(|s| {
        crate::reset::verify_reset_token_bound(&body.token, user_record.password(), s).is_ok()
    });
    if !reset_ok {
        auth.throttler().record_failure(&token_key).await;
        auth.throttler().record_failure(&email_key).await;
        if let Some(ref key) = ip_key {
            auth.throttler().record_failure(key).await;
        }
        return invalid_reset();
    }
    auth.throttler().clear(&token_key).await;
    auth.throttler().clear(&email_key).await;

    let min_len = auth.config().min_password_length.max(8);
    if body.password.trim().len() < min_len {
        return code_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            ERR_CODE_PASSWORD_TOO_SHORT,
            format!("Password must be at least {min_len} characters long"),
        );
    }

    let max_len = crate::hasher::max_password_len();
    if body.password.len() > max_len {
        return code_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            ERR_CODE_PASSWORD_TOO_LONG,
            format!("Password must be at most {max_len} bytes"),
        );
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
            return code_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ERR_CODE_HASHING_FAILED,
                msg,
            );
        }
    };

    let updated = auth
        .users()
        .update_password(&email, &hashed)
        .await
        .unwrap_or(false);

    if !updated {
        return code_err(
            StatusCode::BAD_REQUEST,
            ERR_CODE_PASSWORD_UPDATE_FAILED,
            "Unable to update password for specified account",
        );
    }

    if let Some(Extension(rstore)) = refresh_store {
        rstore
            .revoke_all_for_subject(&user_record.user.id.to_string())
            .await;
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

/// Request or input payload `RegisterRequest` for account.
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
    let ip_key = has_known_ip.then(|| format!("ip:register:{client_ip}"));
    if let Some(ref key) = ip_key {
        if let Err(retry_after) = auth.throttler().check(key).await {
            return throttled_err(
                retry_after,
                "Too many registration attempts from this IP. Please try again later.",
                false,
            );
        }
    }
    let email = body.email.trim().to_lowercase();
    let reg_key = format!("register:email:{email}");
    if let Err(retry_after) = auth.throttler().check(&reg_key).await {
        return throttled_err(
            retry_after,
            "Too many registration attempts. Please try again later.",
            false,
        );
    }
    auth.throttler().record_failure(&reg_key).await;
    if let Some(ref key) = ip_key {
        auth.throttler().record_failure(key).await;
    }
    let name = body.name.trim();
    if name.is_empty() || !email.contains('@') || email.len() > 254 {
        return json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Valid name and email are required",
        );
    }
    let min_len = auth.config().min_password_length.max(8);
    let max_len = crate::hasher::max_password_len();
    if body.password.trim().len() < min_len {
        return code_err_plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            ERR_CODE_PASSWORD_TOO_SHORT,
            format!("Password must be at least {min_len} characters"),
        );
    }
    if body.password.len() > max_len {
        return code_err_plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            ERR_CODE_PASSWORD_TOO_LONG,
            format!("Password must be at most {max_len} characters"),
        );
    }
    let Ok(hashed) = crate::hasher::hash_password_async(body.password).await else {
        return code_err_plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            ERR_CODE_HASHING_FAILED,
            "Failed to hash password",
        );
    };
    match auth.users().create_user(name, &email, &hashed).await {
        Ok(Some(user)) => issue_user_session_response(&auth, user, StatusCode::CREATED).await,
        Ok(None) => json_err(
            StatusCode::NOT_IMPLEMENTED,
            "User registration is not supported by the configured UserProvider",
        ),
        Err(syathir_core::SyathirError::Validation(msg)) => json_err(StatusCode::CONFLICT, msg),
        Err(e) => internal_err("register.create_user", e),
    }
}

/// Request or input payload `ChangePasswordRequest` for account.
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
        return throttled_err(retry_after, "Too many password change attempts", false);
    }
    let min_len = auth.config().min_password_length.max(8);
    let max_len = crate::hasher::max_password_len();
    if body.new_password.trim().len() < min_len {
        return code_err_plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            ERR_CODE_PASSWORD_TOO_SHORT,
            format!("New password must be at least {min_len} characters"),
        );
    }
    if body.new_password.len() > max_len {
        return code_err_plain(
            StatusCode::UNPROCESSABLE_ENTITY,
            ERR_CODE_PASSWORD_TOO_LONG,
            format!("New password must be at most {max_len} characters"),
        );
    }
    let Ok(Some(record)) = auth.users().find_by_email(&user.email).await else {
        return code_err_plain(
            StatusCode::UNAUTHORIZED,
            ERR_CODE_INVALID_CREDENTIALS,
            "User not found",
        );
    };
    let ok = auth
        .users()
        .verify_password(&record, &body.current_password)
        .await
        .unwrap_or(false);
    if !ok {
        auth.throttler().record_failure(&pw_key).await;
        return code_err_plain(
            StatusCode::UNAUTHORIZED,
            ERR_CODE_INVALID_CREDENTIALS,
            "Current password is incorrect",
        );
    }
    auth.throttler().clear(&pw_key).await;
    let Ok(hashed) = crate::hasher::hash_password_async(body.new_password).await else {
        return code_err_plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            ERR_CODE_HASHING_FAILED,
            "Failed to hash password",
        );
    };
    match auth.users().update_password(&user.email, &hashed).await {
        Ok(true) => {
            if let Some(Extension(rstore)) = refresh_store {
                rstore.revoke_all_for_subject(&user.id.to_string()).await;
            }
            if let Err(e) = auth.logout_all(&user).await {
                tracing::warn!(error = %e, user = %user.id, "Failed to revoke sessions after password change");
            }
            let mut res = (StatusCode::OK, Json(json!({ "updated": true }))).into_response();
            if let Ok(clear_cookie) =
                HeaderValue::from_str(&build_clear_session_cookie_with_config(auth.config()))
            {
                res.headers_mut().append(header::SET_COOKIE, clear_cookie);
            }
            res
        }
        Ok(false) | Err(_) => code_err_plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            ERR_CODE_PASSWORD_UPDATE_FAILED,
            "Failed to update password",
        ),
    }
}
