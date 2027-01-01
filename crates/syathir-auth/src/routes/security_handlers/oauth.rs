use super::super::*;

pub async fn oauth_authorize(
    oauth: Option<Extension<crate::OAuth>>,
    state_store: Option<Extension<crate::OAuthStateStore>>,
) -> Response {
    let Some(Extension(provider)) = oauth else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "OAuth extension is not configured",
        );
    };
    let Ok(state) = crate::OAuth::try_generate_state() else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to generate OAuth state",
        );
    };
    let Ok((verifier, challenge)) = crate::OAuth::try_generate_pkce() else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to generate OAuth PKCE challenge",
        );
    };
    let url = provider.redirect_url_with_pkce(&state, &challenge);
    let secure = if syathir_core::is_production_like() {
        "; Secure"
    } else {
        ""
    };
    let state_cookie = format!(
        "_syathir_oauth_state={state}; Path=/; HttpOnly; SameSite=Lax; Max-Age=600{secure}"
    );
    let body = if let Some(Extension(store)) = state_store {
        if let Err(err) = store.try_store(&state, &verifier, 600).await {
            tracing::error!(error = %err, "Failed to persist OAuth authorization state");
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "OAuth state store is temporarily unavailable",
            );
        }
        json!({ "authorize_url": url, "state": state })
    } else {
        json!({ "authorize_url": url, "state": state, "code_verifier": verifier })
    };
    let mut res = (StatusCode::OK, Json(body)).into_response();
    if let Ok(hv) = HeaderValue::from_str(&state_cookie) {
        res.headers_mut().append(header::SET_COOKIE, hv);
    }
    res
}

/// Request or input payload `OAuthCallbackRequest` for oauth.
#[derive(Deserialize)]
pub struct OAuthCallbackRequest {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub state: String,
    pub expected_state: Option<String>,
    pub code_verifier: Option<String>,
    #[serde(default)]
    pub totp_code: Option<String>,
    #[serde(default)]
    pub mfa_pending_token: Option<String>,
}

impl std::fmt::Debug for OAuthCallbackRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCallbackRequest")
            .field("code", &"[REDACTED]")
            .field("state", &"[REDACTED]")
            .field(
                "expected_state",
                &self.expected_state.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "code_verifier",
                &self.code_verifier.as_ref().map(|_| "[REDACTED]"),
            )
            .field("totp_code", &self.totp_code.as_ref().map(|_| "[REDACTED]"))
            .field(
                "mfa_pending_token",
                &self.mfa_pending_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[cfg(any(feature = "oauth", test))]
pub(in crate::routes) fn oauth_subject_marker(subject_id: &str) -> String {
    let trimmed = subject_id.trim();
    if trimmed.len() <= 200 {
        format!("!oauth:{trimmed}")
    } else {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(trimmed.as_bytes());
        format!("!oauth:sha256:{}", hex::encode(digest))
    }
}

#[cfg(any(feature = "oauth", test))]
pub(in crate::routes) async fn resolve_oauth_user_login(
    auth: &Auth,
    state_store: &crate::OAuthStateStore,
    totp_store: Option<&Arc<dyn crate::totp::TotpStore>>,
    social_user: &crate::SocialUser,
    totp_code: Option<&str>,
) -> Response {
    let Some(email) = social_user.email.as_deref() else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "OAuth provider did not return an email address",
        );
    };
    if social_user.id.trim().is_empty() {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "OAuth provider did not return a valid subject identifier",
        );
    }
    let expected_marker = oauth_subject_marker(&social_user.id);
    match auth.users().find_by_email(email).await {
        Ok(Some(rec)) => {
            let password = rec.password().trim();
            let is_oauth_linked =
                crate::provider::constant_time_compare(password, &expected_marker)
                    || rec.user.scopes.get("oauth_sub").is_some_and(|sub| {
                        crate::provider::constant_time_compare(sub, &social_user.id)
                    });

            if !is_oauth_linked && !auth.oauth_auto_link_by_email() {
                tracing::warn!(
                    user_id = rec.user.id,
                    "Refused implicit email-only OAuth login for existing password-protected account"
                );
                return code_err(
                    StatusCode::CONFLICT,
                    "OAUTH_ACCOUNT_LINK_REQUIRED",
                    "An account with this email already exists. Please sign in with your password and link your OAuth provider.",
                );
            }

            finish_oauth_user_login(auth, state_store, totp_store, rec.user, totp_code).await
        }
        Ok(None) => {
            let display_name = social_user
                .name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(email);
            if let Ok(Some(created)) = auth
                .users()
                .create_user(display_name, email, &expected_marker)
                .await
            {
                let _ = auth.users().mark_email_verified(email).await;
                return issue_user_session_response(auth, created, StatusCode::CREATED).await;
            }
            json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to provision OAuth user account",
            )
        }
        Err(_) => json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "User store temporarily unavailable",
        ),
    }
}

#[cfg(any(feature = "oauth", test))]
pub(in crate::routes) async fn finish_oauth_user_login(
    auth: &Auth,
    state_store: &crate::OAuthStateStore,
    totp_store: Option<&Arc<dyn crate::totp::TotpStore>>,
    user: User,
    totp_code: Option<&str>,
) -> Response {
    if !user.is_active {
        return json_err(StatusCode::FORBIDDEN, "Account is inactive or suspended");
    }
    if let Some(store) = totp_store {
        match store.load(user.id).await {
            Ok(Some(state)) if state.enabled => {
                let oauth_totp_key = format!("totp:oauth:{}", user.id);
                if let Err(retry_after) = auth.throttler().check(&oauth_totp_key).await {
                    return throttled_err(
                        retry_after,
                        "Too many failed 2FA attempts. Please try again later.",
                        true,
                    );
                }
                let supplied = totp_code.map_or("", str::trim);
                if supplied.is_empty() {
                    let Ok(rand_part) = crate::token::try_generate_secure_token() else {
                        return json_err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "Failed to generate MFA pending token",
                        );
                    };
                    let pending_token = format!("mfa_pending:{rand_part}");
                    if let Err(err) = state_store
                        .try_store(&pending_token, &user.id.to_string(), 300)
                        .await
                    {
                        tracing::error!(
                            error = %err,
                            user_id = user.id,
                            "Failed to persist OAuth MFA pending token"
                        );
                        return json_err(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "Authentication state store is temporarily unavailable",
                        );
                    }
                    return (
                        StatusCode::FORBIDDEN,
                        Json(json!({
                            "success": false,
                            "code": "TOTP_REQUIRED",
                            "error": "Two-factor authentication code is required",
                            "mfa_pending_token": pending_token,
                        })),
                    )
                        .into_response();
                }
                let Ok(verified) =
                    verify_totp_or_recovery(store.as_ref(), user.id, supplied, true).await
                else {
                    return json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Failed to persist recovery code consumption",
                    );
                };
                if !verified {
                    auth.throttler().record_failure(&oauth_totp_key).await;
                    return code_err(
                        StatusCode::UNAUTHORIZED,
                        "INVALID_TOTP",
                        "Invalid two-factor authentication code",
                    );
                }
                auth.throttler().clear(&oauth_totp_key).await;
            }
            Ok(_) => {}
            Err(_) => {
                return json_err(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Two-factor verification is temporarily unavailable",
                );
            }
        }
    }
    issue_user_session_response(auth, user, StatusCode::OK).await
}

async fn complete_oauth_mfa_callback(
    pending_token: &str,
    totp_code: Option<&str>,
    state_store: Option<Extension<crate::OAuthStateStore>>,
    auth_ext: Option<Extension<Auth>>,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
) -> Response {
    if !pending_token.starts_with("mfa_pending:") {
        return json_err(StatusCode::UNAUTHORIZED, "Invalid MFA pending token");
    }
    let Some(Extension(store)) = state_store else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "OAuthStateStore extension is required for MFA pending tokens",
        );
    };
    let Some(Extension(auth)) = auth_ext else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "Auth extension is required to complete OAuth MFA login",
        );
    };
    let Some(Extension(totp)) = totp_store else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "TotpStore extension is required to complete OAuth MFA login",
        );
    };
    let Some(uid_str) = store.peek(pending_token).await else {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "Invalid or expired MFA pending token",
        );
    };
    let Ok(uid) = uid_str.parse::<i64>() else {
        return json_err(StatusCode::UNAUTHORIZED, "Invalid MFA pending token");
    };
    let user = match auth.users().find_by_id(uid).await {
        Ok(Some(u)) => u,
        Ok(None) => {
            return json_err(StatusCode::UNAUTHORIZED, "User account no longer exists");
        }
        Err(_) => {
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "User store temporarily unavailable",
            );
        }
    };
    if !user.is_active {
        return json_err(StatusCode::FORBIDDEN, "Account is inactive or suspended");
    }
    let oauth_totp_key = format!("totp:oauth:{}", user.id);
    if let Err(retry_after) = auth.throttler().check(&oauth_totp_key).await {
        return throttled_err(
            retry_after,
            "Too many failed 2FA attempts. Please try again later.",
            true,
        );
    }
    let supplied = totp_code.map_or("", str::trim);
    if supplied.is_empty() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "success": false,
                "code": "TOTP_REQUIRED",
                "error": "Two-factor authentication code is required",
                "mfa_pending_token": pending_token,
            })),
        )
            .into_response();
    }
    let Ok(verified) = verify_totp_or_recovery(totp.as_ref(), user.id, supplied, true).await else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to persist recovery code consumption",
        );
    };
    if !verified {
        auth.throttler().record_failure(&oauth_totp_key).await;
        return code_err(
            StatusCode::UNAUTHORIZED,
            "INVALID_TOTP",
            "Invalid two-factor authentication code",
        );
    }
    auth.throttler().clear(&oauth_totp_key).await;
    // Consume only after successful TOTP verification so a typo does not force restarting OAuth,
    // and verify single-use consumption succeeded to prevent concurrent replay.
    if store.consume(pending_token).await.is_none() {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "Invalid or expired MFA pending token",
        );
    }
    issue_user_session_response(&auth, user, StatusCode::OK).await
}

pub async fn oauth_callback(
    headers: axum::http::HeaderMap,
    oauth: Option<Extension<crate::OAuth>>,
    state_store: Option<Extension<crate::OAuthStateStore>>,
    auth_ext: Option<Extension<Auth>>,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
    Json(body): Json<OAuthCallbackRequest>,
) -> Response {
    // Step 2 of OAuth + TOTP 2FA: complete login using the single-use pending token without
    // re-consuming the upstream OAuth authorization code or state.
    if let Some(pending_token) = body
        .mfa_pending_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return complete_oauth_mfa_callback(
            pending_token,
            body.totp_code.as_deref(),
            state_store,
            auth_ext,
            totp_store,
        )
        .await;
    }

    #[cfg(not(feature = "oauth"))]
    let _ = &totp_store;
    // OAuth Login-CSRF protection: bind `state` to the browser session cookie when present
    // (and enforce it in production/staging unless explicitly disabled via OAUTH_REQUIRE_STATE_COOKIE=false).
    let cookie_state =
        crate::session::extract_session_token_with_name(&headers, "_syathir_oauth_state");
    let require_state_cookie = syathir_core::env_bool(
        "OAUTH_REQUIRE_STATE_COOKIE",
        syathir_core::is_production_like(),
    );
    if let Some(ref c_state) = cookie_state {
        if !crate::provider::constant_time_compare(c_state, &body.state) {
            return json_err(
                StatusCode::UNAUTHORIZED,
                "OAuth state cookie mismatch (possible Login CSRF)",
            );
        }
    } else if require_state_cookie {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "Missing OAuth state binding cookie",
        );
    }
    let Some(Extension(state_store_ref)) = state_store else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "OAuthStateStore extension is required for CSRF-safe OAuth callbacks",
        );
    };
    if body.state.trim().starts_with("mfa_pending:") {
        return json_err(StatusCode::UNAUTHORIZED, "Invalid or expired OAuth state");
    }
    let Some(verifier) = state_store_ref.consume(&body.state).await else {
        return json_err(StatusCode::UNAUTHORIZED, "Invalid or expired OAuth state");
    };
    let resolved_verifier = Some(verifier);

    let Some(Extension(provider)) = oauth else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "OAuth extension is not configured",
        );
    };
    #[cfg(feature = "oauth")]
    {
        let res = match resolved_verifier.as_deref() {
            Some(v) if !v.is_empty() => provider.user_from_code_with_pkce(&body.code, v).await,
            _ => provider.user_from_code(&body.code).await,
        };
        match res {
            Ok(social_user) => {
                if let Some(Extension(auth)) = auth_ext {
                    return resolve_oauth_user_login(
                        &auth,
                        &state_store_ref,
                        totp_store.as_ref().map(|Extension(s)| s),
                        &social_user,
                        body.totp_code.as_deref(),
                    )
                    .await;
                }
                // Never leak upstream OAuth access tokens to HTTP clients
                (
                    StatusCode::OK,
                    Json(json!({
                        "id": social_user.id,
                        "email": social_user.email,
                        "name": social_user.name,
                        "avatar_url": social_user.avatar_url,
                    })),
                )
                    .into_response()
            }
            Err(e) => {
                tracing::warn!(error = %e, "OAuth callback authentication failed");
                let msg = if syathir_core::is_production_like() {
                    "OAuth authentication failed".to_string()
                } else {
                    e.to_string()
                };
                json_err(StatusCode::UNAUTHORIZED, msg)
            }
        }
    }
    #[cfg(not(feature = "oauth"))]
    {
        let _ = (provider, resolved_verifier, auth_ext);
        json_err(
            StatusCode::NOT_IMPLEMENTED,
            "OAuth Cargo feature is not enabled",
        )
    }
}
