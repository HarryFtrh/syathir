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
        .verify_credentials_with_ip(&creds, ip_opt.as_deref())
        .await
    {
        Ok(user) => {
            if let Some(Extension(store)) = totp_store {
                let loaded = match store.load(user.id).await {
                    Ok(opt) => opt,
                    Err(e) => {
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
                            return throttled_err(
                                retry_after,
                                "Too many failed 2FA attempts. Please try again later.",
                                true,
                            );
                        }
                        let supplied = body.totp_code.as_deref().map_or("", str::trim);
                        if supplied.is_empty() {
                            return code_err(
                                StatusCode::FORBIDDEN,
                                "TOTP_REQUIRED",
                                "Two-factor authentication code is required",
                            );
                        }
                        let verified = match verify_totp_or_recovery(
                            store.as_ref(),
                            user.id,
                            supplied,
                            true,
                        )
                        .await
                        {
                            Ok(ok) => ok,
                            Err(e) => {
                                tracing::error!(user_id = user.id, error = %e, "Failed to verify 2FA or consume recovery code");
                                return code_err(
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    ERR_CODE_INTERNAL_ERROR,
                                    "Failed to persist recovery code consumption",
                                );
                            }
                        };
                        if !verified {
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

            let token = match auth
                .issue_session_for_user(&user, body.remember_me, ip_opt, ua_opt)
                .await
            {
                Ok(t) => t,
                Err(e) => {
                    tracing::error!(user_id = user.id, error = %e, "Failed to issue session token after verification");
                    return code_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        ERR_CODE_INTERNAL_ERROR,
                        "Failed to create session",
                    );
                }
            };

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
        match reg.list_for_user_async(user.id).await {
            Ok(sessions) => sessions,
            Err(e) => {
                tracing::error!(user_id = user.id, error = %e, "Failed to list user sessions before revoking other sessions");
                return code_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ERR_CODE_INTERNAL_ERROR,
                    "Failed to enumerate active sessions for revocation",
                );
            }
        }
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

fn target_within_caller_scopes(
    caller: &crate::user::User,
    request_scopes: Option<&syathir_core::scope::IsolationScopes>,
    target: &crate::user::User,
) -> bool {
    let target_scopes = syathir_core::scope::IsolationScopes::from(target.scopes.clone());
    for (k, v) in &caller.scopes {
        if !v.trim().is_empty() && target_scopes.get(k) != Some(v.as_str()) {
            return false;
        }
    }
    if let Some(iso) = request_scopes {
        for (k, v) in &iso.0 {
            if !v.trim().is_empty() && target_scopes.get(k) != Some(v.as_str()) {
                return false;
            }
        }
    }
    true
}

pub async fn introspect(
    AuthUser(caller): AuthUser,
    Extension(auth): Extension<Auth>,
    #[cfg(feature = "database")] rbac_store: Option<Extension<crate::rbac::DatabaseRbacStore>>,
    isolation_scopes: Option<Extension<syathir_core::scope::IsolationScopes>>,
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
                    eff_role_ok || eff_perm_ok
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

    let req_scopes = isolation_scopes.as_ref().map(|Extension(iso)| iso);
    match auth.user_from_token(token).await {
        Ok(Some(user))
            if user.id == caller.id
                || (is_privileged && target_within_caller_scopes(&caller, req_scopes, &user)) =>
        {
            (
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
                .into_response()
        }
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
