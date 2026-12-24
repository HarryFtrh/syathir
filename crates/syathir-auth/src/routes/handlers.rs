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
                        return code_err(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "TOTP_STORE_UNAVAILABLE",
                            "Two-factor verification is temporarily unavailable",
                        );
                    }
                };
                if let Some(state) = loaded {
                    if state.enabled {
                        let totp_email_key =
                            format!("totp:email:{}", creds.email.trim().to_ascii_lowercase());
                        if let Err(retry_after) = auth.throttler().check(&totp_email_key).await {
                            let _ = auth.logout(&token).await;
                            return throttled_err(
                                retry_after,
                                "Too many failed 2FA attempts. Please try again later.",
                                true,
                            );
                        }
                        let supplied = body.totp_code.as_deref().map(str::trim).unwrap_or("");
                        if supplied.is_empty() {
                            let _ = auth.logout(&token).await;
                            return code_err(
                                StatusCode::FORBIDDEN,
                                "TOTP_REQUIRED",
                                "Two-factor authentication code is required",
                            );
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
                                    return code_err(
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        ERR_CODE_INTERNAL_ERROR,
                                        "Failed to persist recovery code consumption",
                                    );
                                }
                            }
                        };
                        if !totp_ok && !recovery_ok {
                            let _ = auth.logout(&token).await;
                            auth.throttler().record_failure(&totp_email_key).await;
                            return code_err(
                                StatusCode::UNAUTHORIZED,
                                "INVALID_TOTP",
                                "Invalid two-factor authentication code",
                            );
                        }
                        auth.throttler().clear(&totp_email_key).await;
                    }
                }
            }

            let is_prod = syathir_core::is_production_like();

            let max_age = if body.remember_me {
                Some(auth.config().remember_me_max_age_secs)
            } else {
                Some(auth.config().session_max_age_secs)
            };

            let cookie = build_session_cookie_with_config(auth.config(), &token, max_age, is_prod);

            let mut payload = json!({ "token": token, "user": user });
            if let Some(Extension(rstore)) = refresh_store {
                match rstore.try_issue_refresh_only(&user.id.to_string()).await {
                    Ok(refresh_token) => {
                        if let Some(reg) = auth.session_registry() {
                            if let Some(fam) = rstore.family_of(&refresh_token).await {
                                let sid =
                                    crate::enterprise::SessionRegistry::derive_session_id(&token);
                                let _ = reg.attach_refresh_family_async(&sid, &fam).await;
                            }
                        }
                        payload["refresh_token"] = json!(refresh_token);
                    }
                    Err(e) => {
                        let _ = auth.logout(&token).await;
                        tracing::error!("Failed to generate refresh token: {e}");
                        return json_err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "Failed to issue refresh token",
                        );
                    }
                }
            }

            let mut res = (StatusCode::OK, Json(payload)).into_response();

            if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
                res.headers_mut().append(header::SET_COOKIE, cookie_val);
            }

            res
        }
        Err(syathir_core::SyathirError::TooManyRequests(retry_after)) => throttled_err(
            retry_after,
            "Too many failed login attempts. Please try again later.",
            true,
        ),
        Err(syathir_core::SyathirError::Forbidden) => problem_err(
            StatusCode::FORBIDDEN,
            "account-suspended",
            "Forbidden",
            ERR_CODE_ACCOUNT_SUSPENDED,
            "Account is inactive or suspended",
        ),
        Err(_) => problem_err(
            StatusCode::UNAUTHORIZED,
            "invalid-credentials",
            "Unauthorized",
            ERR_CODE_INVALID_CREDENTIALS,
            "Invalid email or password",
        ),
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
        .filter(|s| !s.is_empty())
        .or_else(|| extract_session_token_with_name(headers, cookie_name))
}

pub async fn list_sessions(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
) -> Response {
    let Some(reg) = auth.session_registry() else {
        return success_err(
            StatusCode::NOT_IMPLEMENTED,
            "Session registry is not configured",
        );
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
            success_err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to load sessions")
        }
    }
}

pub async fn revoke_session(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
    Path(session_id): Path<String>,
) -> Response {
    let Some(reg) = auth.session_registry() else {
        return success_err(
            StatusCode::NOT_IMPLEMENTED,
            "Session registry is not configured",
        );
    };
    let Ok(user_sessions) = reg.list_for_user_async(user.id).await else {
        return success_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to verify session ownership",
        );
    };
    let Some(target) = user_sessions.iter().find(|s| s.session_id == session_id) else {
        return success_err(StatusCode::NOT_FOUND, "Session not found");
    };
    let target_family = target.refresh_family_id.clone();
    match reg.revoke_async(&session_id).await {
        Ok(true) => {
            if let (Some(Extension(rstore)), Some(fam)) = (refresh_store, target_family.as_deref())
            {
                rstore.revoke_family(fam).await;
            }
            (
                StatusCode::OK,
                Json(json!({ "success": true, "revoked": true })),
            )
                .into_response()
        }
        Ok(false) => success_err(StatusCode::NOT_FOUND, "Session not found"),
        Err(err) => {
            tracing::error!(error = %err, session_id = %session_id, "Failed to revoke session");
            success_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to revoke session",
            )
        }
    }
}

pub async fn revoke_other_sessions(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
    headers: HeaderMap,
) -> Response {
    let Some(reg) = auth.session_registry() else {
        return success_err(
            StatusCode::NOT_IMPLEMENTED,
            "Session registry is not configured",
        );
    };
    let Some(token) = extract_bearer_or_cookie(&headers, auth.cookie_name()) else {
        return success_err(
            StatusCode::BAD_REQUEST,
            "Active token/cookie required to identify current session",
        );
    };
    let keep_id = crate::enterprise::SessionRegistry::derive_session_id(&token);
    let prior_sessions = if refresh_store.is_some() {
        reg.list_for_user_async(user.id).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    match reg.revoke_others_async(user.id, &keep_id).await {
        Ok(revoked) => {
            if let Some(Extension(rstore)) = refresh_store {
                let keep_family = prior_sessions
                    .iter()
                    .find(|s| s.session_id == keep_id)
                    .and_then(|s| s.refresh_family_id.as_deref());
                for sess in &prior_sessions {
                    if sess.session_id != keep_id {
                        if let Some(fam) = sess.refresh_family_id.as_deref() {
                            if Some(fam) != keep_family {
                                rstore.revoke_family(fam).await;
                            }
                        }
                    }
                }
            }
            (
                StatusCode::OK,
                Json(json!({ "success": true, "revoked_count": revoked })),
            )
                .into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, user_id = user.id, "Failed to revoke other sessions");
            success_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to revoke other sessions",
            )
        }
    }
}

pub async fn introspect(
    AuthUser(caller): AuthUser,
    Extension(auth): Extension<Auth>,
    #[cfg(feature = "database")] rbac_store: Option<Extension<crate::rbac::DatabaseRbacStore>>,
    #[cfg(feature = "database")] isolation_scopes: Option<
        Extension<syathir_core::scope::IsolationScopes>,
    >,
    Json(body): Json<IntrospectRequest>,
) -> Response {
    let token = body.token.trim();
    if token.is_empty() {
        return (StatusCode::OK, Json(json!({ "active": false }))).into_response();
    }
    if let Some(ref hint) = body.token_type_hint {
        let norm = hint.trim().to_ascii_lowercase();
        if !matches!(
            norm.as_str(),
            "" | "access_token" | "refresh_token" | "bearer"
        ) {
            return (StatusCode::OK, Json(json!({ "active": false }))).into_response();
        }
    }

    let cfg = auth.config();
    let caller_is_denied = |perm: &str| {
        caller.permissions.iter().any(|dp| {
            dp.trim()
                .strip_prefix('!')
                .is_some_and(|denied| crate::rbac::permission_matches(denied, perm))
        })
    };
    let caller_deny_all =
        caller.permissions.iter().any(|p| p.trim() == "!*") || caller_is_denied("*");
    let role_privileged = cfg.introspect_roles.iter().any(|r| r == &caller.role)
        || caller
            .roles
            .iter()
            .any(|r| cfg.introspect_roles.iter().any(|ir| ir == r));
    let caller_any_specific_denied = cfg
        .introspect_permissions
        .iter()
        .map(|ip| ip.trim())
        .filter(|ip| !ip.is_empty() && *ip != "*")
        .any(&caller_is_denied);
    let caller_perm_privileged = !caller_deny_all
        && !caller_any_specific_denied
        && caller.permissions.iter().any(|p| {
            let trimmed = p.trim();
            !trimmed.starts_with('!')
                && cfg
                    .introspect_permissions
                    .iter()
                    .any(|ip| !caller_is_denied(ip) && crate::rbac::permission_matches(trimmed, ip))
        });

    #[cfg(feature = "database")]
    let is_privileged = if let Some(Extension(store)) = rbac_store {
        let scopes: Vec<(&str, &str)> = isolation_scopes
            .as_ref()
            .map(|Extension(iso)| iso.as_slice())
            .unwrap_or_default();
        match store.effective_for_scopes(caller.id, &scopes).await {
            Ok(eff) => {
                let is_denied = |perm: &str| {
                    caller_is_denied(perm)
                        || eff.permissions.iter().any(|dp| {
                            dp.trim()
                                .strip_prefix('!')
                                .is_some_and(|denied| crate::rbac::permission_matches(denied, perm))
                        })
                };
                let deny_all = caller_deny_all
                    || eff.permissions.iter().any(|p| p.trim() == "!*")
                    || is_denied("*");
                let any_specific_denied = cfg
                    .introspect_permissions
                    .iter()
                    .map(|ip| ip.trim())
                    .filter(|ip| !ip.is_empty() && *ip != "*")
                    .any(&is_denied);
                if deny_all || any_specific_denied {
                    false
                } else {
                    let eff_role_ok = eff
                        .roles
                        .iter()
                        .any(|r| cfg.introspect_roles.iter().any(|ir| ir == r));
                    let eff_perm_ok = eff.permissions.iter().any(|p| {
                        let trimmed = p.trim();
                        !trimmed.starts_with('!')
                            && cfg.introspect_permissions.iter().any(|ip| {
                                !is_denied(ip) && crate::rbac::permission_matches(trimmed, ip)
                            })
                    });
                    let caller_perm_ok = caller.permissions.iter().any(|p| {
                        let trimmed = p.trim();
                        !trimmed.starts_with('!')
                            && cfg.introspect_permissions.iter().any(|ip| {
                                !is_denied(ip) && crate::rbac::permission_matches(trimmed, ip)
                            })
                    });
                    role_privileged || eff_role_ok || eff_perm_ok || caller_perm_ok
                }
            }
            Err(err) => {
                tracing::error!(
                    error = %err,
                    user_id = caller.id,
                    "Failed to evaluate RBAC store during introspect; failing closed"
                );
                return json_err(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Authorization store temporarily unavailable",
                );
            }
        }
    } else {
        !caller_deny_all
            && !caller_any_specific_denied
            && (role_privileged || caller_perm_privileged)
    };

    #[cfg(not(feature = "database"))]
    let is_privileged = !caller_deny_all
        && !caller_any_specific_denied
        && (role_privileged || caller_perm_privileged);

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

pub async fn logout(
    Extension(auth): Extension<Auth>,
    refresh_store: Option<Extension<crate::token::RefreshTokenStore>>,
    req: axum::extract::Request,
) -> Response {
    if let Some(token) = extract_bearer_or_cookie(req.headers(), auth.cookie_name()) {
        if let (Some(reg), Some(Extension(rstore))) = (auth.session_registry(), refresh_store) {
            let sid = crate::enterprise::SessionRegistry::derive_session_id(&token);
            if let Ok(Some(sess)) = reg.get_async(&sid).await {
                if let Some(fam) = sess.refresh_family_id.as_deref() {
                    rstore.revoke_family(fam).await;
                }
            }
        }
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
            return code_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ERR_CODE_SESSION_REVOCATION_FAILED,
                "Failed to revoke active sessions",
            );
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
    let user = match auth.users().find_by_email(&normalized_email).await {
        Ok(u) => u,
        Err(_) => {
            return code_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                ERR_CODE_INTERNAL_ERROR,
                "Failed to process forgot password request",
            );
        }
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

    let user_record = match auth.users().find_by_email(&email).await {
        Ok(Some(u)) => u,
        _ => {
            auth.throttler().record_failure(&token_key).await;
            auth.throttler().record_failure(&email_key).await;
            if let Some(ref key) = ip_key {
                auth.throttler().record_failure(key).await;
            }
            return invalid_reset();
        }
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
        return success_err(
            StatusCode::NOT_IMPLEMENTED,
            "RefreshTokenStore extension is not configured",
        );
    };
    let subject_before_rotate = store.subject_of(&body.refresh_token).await;
    let family_before_rotate = store.family_of(&body.refresh_token).await;
    if let Some(ref subj) = subject_before_rotate {
        if let Ok(uid) = subj.parse::<i64>() {
            match auth.users().find_by_id(uid).await {
                Ok(Some(u)) if u.is_active => {}
                Ok(Some(_)) => {
                    store.revoke_all_for_subject(subj).await;
                    let _ = auth.tokens().revoke_all_for_subject(subj).await;
                    if let Some(reg) = auth.session_registry() {
                        let _ = reg.revoke_all_for_user_async(uid).await;
                    }
                    return code_err(
                        StatusCode::FORBIDDEN,
                        ERR_CODE_ACCOUNT_SUSPENDED,
                        "Account is inactive or suspended",
                    );
                }
                Ok(None) => {
                    store.revoke_all_for_subject(subj).await;
                    let _ = auth.tokens().revoke_all_for_subject(subj).await;
                    if let Some(reg) = auth.session_registry() {
                        let _ = reg.revoke_all_for_user_async(uid).await;
                    }
                    return success_err(
                        StatusCode::UNAUTHORIZED,
                        "Invalid or reused refresh token",
                    );
                }
                Err(_) => {
                    return success_err(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "User store temporarily unavailable",
                    );
                }
            }
        }
    }
    match store.rotate(auth.tokens(), &body.refresh_token).await {
        Ok(pair) => {
            if let (Some(reg), Some(uid)) = (
                auth.session_registry(),
                subject_before_rotate
                    .as_deref()
                    .and_then(|s| s.parse::<i64>().ok()),
            ) {
                let sid = crate::enterprise::SessionRegistry::derive_session_id(&pair.access_token);
                let _ = reg
                    .register_async(
                        sid.clone(),
                        uid,
                        None,
                        None,
                        Vec::new(),
                        Some(std::time::Duration::from_secs(pair.expires_in)),
                    )
                    .await;
                if let Some(ref fam) = family_before_rotate {
                    let _ = reg.attach_refresh_family_async(&sid, fam).await;
                }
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
        Err(_) => success_err(StatusCode::UNAUTHORIZED, "Invalid or reused refresh token"),
    }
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
    if body.password.len() < min_len {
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
    let hashed = match crate::hasher::hash_password_async(body.password).await {
        Ok(h) => h,
        Err(_) => {
            return code_err_plain(
                StatusCode::INTERNAL_SERVER_ERROR,
                ERR_CODE_HASHING_FAILED,
                "Failed to hash password",
            );
        }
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
    if body.new_password.len() < min_len {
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
    let record = match auth.users().find_by_email(&user.email).await {
        Ok(Some(r)) => r,
        _ => {
            return code_err_plain(
                StatusCode::UNAUTHORIZED,
                ERR_CODE_INVALID_CREDENTIALS,
                "User not found",
            )
        }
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
    let hashed = match crate::hasher::hash_password_async(body.new_password).await {
        Ok(h) => h,
        Err(_) => {
            return code_err_plain(
                StatusCode::INTERNAL_SERVER_ERROR,
                ERR_CODE_HASHING_FAILED,
                "Failed to hash password",
            );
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
        Ok(false) | Err(_) => code_err_plain(
            StatusCode::INTERNAL_SERVER_ERROR,
            ERR_CODE_PASSWORD_UPDATE_FAILED,
            "Failed to update password",
        ),
    }
}
