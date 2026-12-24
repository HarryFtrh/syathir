use super::*;

#[derive(Deserialize)]
pub struct TotpVerifyRequest {
    pub code: String,
}

impl std::fmt::Debug for TotpVerifyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TotpVerifyRequest")
            .field("code", &"[REDACTED]")
            .finish()
    }
}

pub async fn totp_setup(
    AuthUser(user): AuthUser,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
) -> Response {
    let Some(Extension(store)) = totp_store else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "TotpStore extension is not configured",
        );
    };
    match store.load(user.id).await {
        Ok(Some(existing)) if existing.enabled => {
            return json_err(
                StatusCode::CONFLICT,
                "2FA is already enabled; disable it before reconfiguring",
            );
        }
        Ok(_) => {}
        Err(e) => {
            tracing::error!(user_id = user.id, error = %e, "TotpStore load failed during totp_setup; failing closed");
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Two-factor store temporarily unavailable",
            );
        }
    }
    let secret = match crate::totp::Totp::try_generate_secret() {
        Ok(s) => s,
        Err(e) => return internal_err("totp_setup.generate_secret", e),
    };
    let totp = match crate::totp::Totp::new(&secret) {
        Ok(t) => t,
        Err(e) => return internal_err("totp_setup.init", e),
    };
    let (plain_codes, code_set) = match crate::totp::RecoveryCodeSet::generate(8) {
        Ok(pair) => pair,
        Err(e) => return internal_err("totp_setup.recovery_codes", e),
    };
    let state = crate::totp::UserTotpState {
        secret_base32: secret.clone(),
        enabled: false,
        recovery_codes: code_set,
    };
    if let Err(e) = store.save(user.id, state).await {
        return internal_err("totp_setup.save", e);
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
    auth_ext: Option<Extension<Auth>>,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
    Json(body): Json<TotpVerifyRequest>,
) -> Response {
    let throttle_key = format!("totp_verify:user:{}", user.id);
    if let Some(Extension(ref auth)) = auth_ext {
        if let Err(retry_after) = auth.throttler().check(&throttle_key).await {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
                Json(json!({ "verified": false, "error": "Too many 2FA verification attempts", "retry_after": retry_after })),
            )
                .into_response();
        }
    }
    let Some(Extension(store)) = totp_store else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "TotpStore extension is not configured",
        );
    };
    let Ok(Some(mut state)) = store.load(user.id).await else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "TOTP has not been initialized for this user",
        );
    };
    let valid_totp = match store.verify_and_record_totp(user.id, &body.code).await {
        Ok(ok) => ok,
        Err(e) => return internal_err("totp_verify.verify", e),
    };
    // Disallow activating 2FA with a recovery code; for already-enabled 2FA, consume atomically.
    let valid_recovery = if !valid_totp && state.enabled {
        match store.consume_recovery_code(user.id, &body.code).await {
            Ok(ok) => ok,
            Err(e) => return internal_err("totp_verify.recovery", e),
        }
    } else {
        false
    };
    if !valid_totp && !valid_recovery {
        if let Some(Extension(ref auth)) = auth_ext {
            auth.throttler().record_failure(&throttle_key).await;
        }
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "verified": false, "error": "Invalid TOTP or recovery code" })),
        )
            .into_response();
    }
    if let Some(Extension(ref auth)) = auth_ext {
        auth.throttler().clear(&throttle_key).await;
    }
    if !state.enabled {
        state.enabled = true;
        if let Err(e) = store.save(user.id, state).await {
            return internal_err("totp_verify.save", e);
        }
    }
    (
        StatusCode::OK,
        Json(json!({ "verified": true, "enabled": true })),
    )
        .into_response()
}

#[derive(Default, Deserialize)]
pub struct TotpDisableRequest {
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

impl std::fmt::Debug for TotpDisableRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TotpDisableRequest")
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("code", &self.code.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

pub async fn totp_disable(
    AuthUser(user): AuthUser,
    Extension(auth): Extension<Auth>,
    totp_store: Option<Extension<Arc<dyn crate::totp::TotpStore>>>,
    body: Option<Json<TotpDisableRequest>>,
) -> Response {
    let throttle_key = format!("totp_disable:user:{}", user.id);
    if let Err(retry_after) = auth.throttler().check(&throttle_key).await {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, HeaderValue::from(retry_after))],
            Json(json!({ "error": "Too many 2FA disable attempts", "retry_after": retry_after })),
        )
            .into_response();
    }
    let Some(Extension(store)) = totp_store else {
        return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "TotpStore extension is not configured",
        );
    };
    let loaded = match store.load(user.id).await {
        Ok(opt) => opt,
        Err(_) => {
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Two-factor store temporarily unavailable",
            );
        }
    };
    if let Some(state) = loaded {
        if state.enabled {
            let payload = body.map(|Json(b)| b).unwrap_or_default();
            let mut verified = false;
            if let Some(code) = payload
                .code
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let totp_ok = store
                    .verify_and_record_totp(user.id, code)
                    .await
                    .unwrap_or(false);
                verified = totp_ok
                    || store
                        .consume_recovery_code(user.id, code)
                        .await
                        .unwrap_or(false);
            }
            if !verified {
                if let Some(pw) = payload.password.as_deref().filter(|s| !s.is_empty()) {
                    if let Ok(Some(rec)) = auth.users().find_by_email(&user.email).await {
                        verified = auth
                            .users()
                            .verify_password(&rec, pw)
                            .await
                            .unwrap_or(false);
                    }
                }
            }
            if !verified {
                auth.throttler().record_failure(&throttle_key).await;
                return json_err(
                    StatusCode::UNAUTHORIZED,
                    "Current password or valid 2FA code is required to disable 2FA",
                );
            }
            auth.throttler().clear(&throttle_key).await;
        }
    }
    match store.delete(user.id).await {
        Ok(removed) => (StatusCode::OK, Json(json!({ "disabled": removed }))).into_response(),
        Err(e) => internal_err("totp_disable.delete", e),
    }
}

#[derive(Deserialize)]
pub struct VerifyEmailRequest {
    pub token: String,
}

impl std::fmt::Debug for VerifyEmailRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifyEmailRequest")
            .field("token", &"[REDACTED]")
            .finish()
    }
}

pub async fn verify_email(
    Extension(auth): Extension<Auth>,
    purpose_store: Option<Extension<Arc<dyn crate::enterprise::PurposeTokenStore>>>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    app_state: Option<Extension<Arc<AppState>>>,
    headers: HeaderMap,
    Json(body): Json<VerifyEmailRequest>,
) -> Response {
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let ip_key = has_known_ip.then(|| format!("ip:verify:{client_ip}"));
    if let Some(ref key) = ip_key {
        if let Err(retry_after) = auth.throttler().check(key).await {
            return throttled_err(
                retry_after,
                "Too many email verification attempts from this IP. Please try again later.",
                false,
            );
        }
    }
    let verified = if let Some(Extension(store)) = purpose_store {
        let mut out = Err(());
        for s in auth.verification_secrets() {
            if let Ok(email) = crate::enterprise::verify_and_consume_email_verification_token_with(
                &body.token,
                s,
                store.as_ref(),
            )
            .await
            {
                out = Ok(email);
                break;
            }
        }
        out
    } else {
        auth.verification_secrets()
            .find_map(|s| {
                crate::enterprise::verify_and_consume_email_verification_token(&body.token, s).ok()
            })
            .ok_or(())
    };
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
        Err(_) => {
            if let Some(ref key) = ip_key {
                auth.throttler().record_failure(key).await;
            }
            (
                StatusCode::UNAUTHORIZED,
                Json(
                    json!({ "verified": false, "error": "Invalid or expired verification token" }),
                ),
            )
                .into_response()
        }
    }
}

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
        store.store(&state, &verifier, 600).await;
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

#[cfg_attr(not(any(feature = "oauth", test)), allow(dead_code))]
pub(super) async fn finish_oauth_user_login(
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
                let supplied = totp_code.map(str::trim).unwrap_or("");
                if supplied.is_empty() {
                    let Ok(rand_part) = crate::token::try_generate_secure_token() else {
                        return json_err(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "Failed to generate MFA pending token",
                        );
                    };
                    let pending_token = format!("mfa_pending:{rand_part}");
                    state_store
                        .store(&pending_token, &user.id.to_string(), 300)
                        .await;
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
                let totp_ok = store
                    .verify_and_record_totp(user.id, supplied)
                    .await
                    .unwrap_or(false);
                let recovery_ok = if totp_ok {
                    false
                } else {
                    match store.consume_recovery_code(user.id, supplied).await {
                        Ok(ok) => ok,
                        Err(_) => {
                            return json_err(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "Failed to persist recovery code consumption",
                            );
                        }
                    }
                };
                if !totp_ok && !recovery_ok {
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
        let supplied = body.totp_code.as_deref().map(str::trim).unwrap_or("");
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
        let totp_ok = totp
            .verify_and_record_totp(user.id, supplied)
            .await
            .unwrap_or(false);
        let recovery_ok = if totp_ok {
            false
        } else {
            match totp.consume_recovery_code(user.id, supplied).await {
                Ok(ok) => ok,
                Err(_) => {
                    return json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Failed to persist recovery code consumption",
                    );
                }
            }
        };
        if !totp_ok && !recovery_ok {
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
        return issue_user_session_response(&auth, user, StatusCode::OK).await;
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
                    let Some(email) = social_user.email.as_deref() else {
                        return json_err(
                            StatusCode::BAD_REQUEST,
                            "OAuth provider did not return an email address",
                        );
                    };
                    match auth.users().find_by_email(email).await {
                        Ok(Some(rec)) => {
                            return finish_oauth_user_login(
                                &auth,
                                &state_store_ref,
                                totp_store.as_ref().map(|Extension(s)| s),
                                rec.user,
                                body.totp_code.as_deref(),
                            )
                            .await;
                        }
                        Ok(None) => {
                            let display_name = social_user
                                .name
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(email);
                            if let Ok(random_pw) = crate::token::try_generate_secure_token() {
                                if let Ok(hashed) =
                                    crate::hasher::hash_password_async(random_pw).await
                                {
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
                            return json_err(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "Failed to provision OAuth user account",
                            );
                        }
                        Err(_) => {
                            return json_err(
                                StatusCode::SERVICE_UNAVAILABLE,
                                "User store temporarily unavailable",
                            );
                        }
                    }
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

#[cfg(feature = "passkey")]
mod passkey_impl {
    use super::*;

    #[derive(Debug, Deserialize)]
    pub struct PasskeyRegisterStartRequest {
        pub rp_id: String,
        pub rp_name: String,
    }

    pub const DEFAULT_PASSKEY_CHALLENGE_TTL_SECS: u64 = 300;

    fn passkey_challenge_ttl_secs() -> u64 {
        syathir_core::env_parse(
            "PASSKEY_CHALLENGE_TTL_SECS",
            DEFAULT_PASSKEY_CHALLENGE_TTL_SECS,
        )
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
        if syathir_core::is_production_like() {
            return Err("PASSKEY_RP_ID or APP_URL must be configured in production");
        }
        if req.is_empty() {
            Ok("localhost".to_string())
        } else {
            Ok(req)
        }
    }

    fn validate_passkey_origin(
        client_json: &serde_json::Value,
        expected_rp_id: &str,
    ) -> std::result::Result<(), &'static str> {
        let explicit_origin = std::env::var("PASSKEY_ORIGIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("APP_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
        let origin = client_json
            .get("origin")
            .and_then(|v| v.as_str())
            .map(str::trim);
        if let Some(o) = origin {
            if o.contains('@') || o.bytes().any(|b| b <= 0x20 || b == 0x7f) {
                return Err("clientDataJSON origin contains illegal characters");
            }
        }
        match (explicit_origin, origin) {
            (Some(expected), Some(actual)) => {
                if actual
                    .trim_end_matches('/')
                    .eq_ignore_ascii_case(expected.trim_end_matches('/'))
                {
                    Ok(())
                } else {
                    Err("clientDataJSON origin mismatch")
                }
            }
            (Some(_), None) => Err("clientDataJSON missing required origin"),
            (None, Some(actual)) => {
                let https_ok = actual
                    .strip_prefix("https://")
                    .map(|h| {
                        h.split(':')
                            .next()
                            .unwrap_or("")
                            .eq_ignore_ascii_case(expected_rp_id)
                    })
                    .unwrap_or(false);
                let dev_http_ok = !syathir_core::is_production_like()
                    && actual
                        .strip_prefix("http://")
                        .map(|h| {
                            h.split(':')
                                .next()
                                .unwrap_or("")
                                .eq_ignore_ascii_case(expected_rp_id)
                        })
                        .unwrap_or(false);
                if https_ok || dev_http_ok {
                    Ok(())
                } else {
                    Err("clientDataJSON origin does not match rp_id")
                }
            }
            (None, None) if syathir_core::is_production_like() => {
                Err("clientDataJSON missing required origin")
            }
            (None, None) => Ok(()),
        }
    }

    /// When full attested credential data is present (bytes 37..: 16B AAGUID + 2B credIdLen + credId + COSE_Key),
    /// bind the submitted `credential_id` (and optionally the COSE public key) to the authenticated
    /// `authenticatorData` bytes.
    fn verify_attested_credential_binding(
        auth_data: &[u8],
        cred_id: &str,
        expected_pub_key: Option<(i32, &[u8])>,
    ) -> std::result::Result<Option<Vec<u8>>, Response> {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;

        let mut canonical_raw_key = None;
        if (auth_data[32] & 0x40) != 0 {
            if auth_data.len() < 55 {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    "Malformed attested credential data in authenticatorData",
                ));
            }
            let attested_cred_len = u16::from_be_bytes([auth_data[53], auth_data[54]]) as usize;
            if attested_cred_len == 0 || auth_data.len() <= 55 + attested_cred_len {
                return Err(json_err(
                    StatusCode::BAD_REQUEST,
                    "Truncated credential ID or missing COSE public key in authenticatorData",
                ));
            }
            let attested_cred_bytes = &auth_data[55..55 + attested_cred_len];
            let cred_matches = attested_cred_bytes == cred_id.as_bytes()
                || URL_SAFE_NO_PAD
                    .decode(cred_id)
                    .is_ok_and(|decoded| decoded.as_slice() == attested_cred_bytes);
            if !cred_matches {
                return Err(json_err(
                    StatusCode::UNAUTHORIZED,
                    "credential_id does not match authenticatorData attested credential",
                ));
            }
            if let Some((alg, pub_key_bytes)) = expected_pub_key {
                let cose_bytes = &auth_data[55 + attested_cred_len..];
                match crate::passkey::extract_and_verify_cose_public_key(
                    cose_bytes,
                    alg,
                    pub_key_bytes,
                ) {
                    Ok(raw) => canonical_raw_key = Some(raw),
                    Err(msg) => return Err(json_err(StatusCode::UNAUTHORIZED, msg)),
                }
            }
        }
        Ok(canonical_raw_key)
    }

    pub async fn passkey_register_start(
        AuthUser(user): AuthUser,
        passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
        Json(body): Json<PasskeyRegisterStartRequest>,
    ) -> Response {
        let Some(Extension(store)) = passkey_store else {
            return json_err(
                StatusCode::NOT_IMPLEMENTED,
                "PasskeyStore extension is not configured",
            );
        };
        let rp_id = match validate_passkey_rp_id(&body.rp_id) {
            Ok(id) => id,
            Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
        };
        match crate::passkey::PasskeyRegistrationChallenge::new(
            rp_id.clone(),
            body.rp_name,
            user.id.to_string(),
            user.email,
        ) {
            Ok(challenge) => {
                let scoped_binding = format!("register:{}:{rp_id}", user.id);
                if let Err(e) = store
                    .store_challenge(
                        &challenge.challenge,
                        &scoped_binding,
                        passkey_challenge_ttl_secs(),
                    )
                    .await
                {
                    return internal_err("passkey_register_start.store", e);
                }
                (StatusCode::OK, Json(challenge)).into_response()
            }
            Err(e) => internal_err("passkey_register_start.new", e),
        }
    }

    #[derive(Debug, Deserialize)]
    pub struct PasskeyRegisterFinishRequest {
        pub credential_id: String,
        pub public_key_b64: String,
        pub alg: i32,
        pub client_data_json_b64: String,
        pub authenticator_data_b64: String,
        #[serde(default)]
        pub attestation_fmt: Option<String>,
        #[serde(default)]
        pub attestation_sig_b64: Option<String>,
    }

    pub async fn passkey_register_finish(
        AuthUser(user): AuthUser,
        passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
        Json(body): Json<PasskeyRegisterFinishRequest>,
    ) -> Response {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        use sha2::{Digest, Sha256};

        let Some(Extension(store)) = passkey_store else {
            return json_err(
                StatusCode::NOT_IMPLEMENTED,
                "PasskeyStore extension is not configured",
            );
        };
        let cred_id = body.credential_id.trim();
        if cred_id.is_empty()
            || cred_id.len() > 512
            || !cred_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'=' | b'+' | b'/'))
        {
            return json_err(StatusCode::BAD_REQUEST, "Invalid passkey credential_id");
        }
        if !matches!(body.alg, -7 | -8 | -257) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "Unsupported COSE algorithm (supported: -7 ES256, -8 EdDSA, -257 RS256)",
            );
        }
        let Ok(pub_key_bytes) = URL_SAFE_NO_PAD.decode(body.public_key_b64.trim()) else {
            return json_err(StatusCode::BAD_REQUEST, "Invalid public_key_b64 encoding");
        };
        let key_len_ok = match body.alg {
            -7 => pub_key_bytes.len() >= 65,
            -8 => pub_key_bytes.len() >= 32,
            -257 => pub_key_bytes.len() >= 256,
            _ => false,
        };
        if !key_len_ok {
            return json_err(
                StatusCode::BAD_REQUEST,
                "Invalid passkey public key length for selected algorithm",
            );
        }
        let Ok(auth_data) = URL_SAFE_NO_PAD.decode(body.authenticator_data_b64.trim()) else {
            return json_err(
                StatusCode::BAD_REQUEST,
                "Invalid authenticator_data_b64 encoding",
            );
        };
        let Ok(client_data) = URL_SAFE_NO_PAD.decode(body.client_data_json_b64.trim()) else {
            return json_err(StatusCode::BAD_REQUEST, "Invalid client_data_json encoding");
        };
        let att_sig_bytes = match body.attestation_sig_b64.as_deref() {
            Some(s) if !s.trim().is_empty() => match URL_SAFE_NO_PAD.decode(s.trim()) {
                Ok(b) => Some(b),
                Err(_) => {
                    return json_err(
                        StatusCode::BAD_REQUEST,
                        "Invalid attestation_sig_b64 encoding",
                    )
                }
            },
            _ => None,
        };
        let Ok(client_json) = serde_json::from_slice::<serde_json::Value>(&client_data) else {
            return json_err(StatusCode::BAD_REQUEST, "Invalid clientDataJSON payload");
        };
        let is_create = client_json.get("type").and_then(|v| v.as_str()) == Some("webauthn.create");
        let challenge = client_json
            .get("challenge")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !is_create || challenge.is_empty() {
            return json_err(
                StatusCode::BAD_REQUEST,
                "clientDataJSON must contain type='webauthn.create' and challenge",
            );
        }
        let expected_prefix = format!("register:{}:", user.id);
        let expected_rp_id = match store.consume_challenge(challenge).await {
            Ok(Some(binding)) => match binding.strip_prefix(&expected_prefix) {
                Some(rp) if !rp.is_empty() => rp.to_string(),
                _ => {
                    return json_err(
                        StatusCode::UNAUTHORIZED,
                        "Passkey registration challenge ceremony or user mismatch",
                    );
                }
            },
            _ => {
                return json_err(
                    StatusCode::UNAUTHORIZED,
                    "Invalid or expired passkey registration challenge",
                );
            }
        };
        if let Err(msg) = validate_passkey_origin(&client_json, &expected_rp_id) {
            return json_err(StatusCode::UNAUTHORIZED, msg);
        }
        if auth_data.len() < 37 {
            return json_err(StatusCode::BAD_REQUEST, "authenticatorData is too short");
        }
        let expected_rp_hash = Sha256::digest(expected_rp_id.as_bytes());
        if auth_data[..32] != expected_rp_hash[..] {
            return json_err(
                StatusCode::UNAUTHORIZED,
                "authenticatorData rpIdHash mismatch",
            );
        }
        if syathir_core::env_bool("PASSKEY_REQUIRE_UV", false) && (auth_data[32] & 0x04) == 0 {
            return json_err(
                StatusCode::UNAUTHORIZED,
                "Authenticator did not perform User Verification (UV)",
            );
        }
        let canonical_key = match verify_attested_credential_binding(
            &auth_data,
            cred_id,
            Some((body.alg, &pub_key_bytes)),
        ) {
            Ok(k) => k,
            Err(resp) => return resp,
        };
        let key_for_verify: &[u8] = canonical_key.as_deref().unwrap_or(&pub_key_bytes);
        let att_fmt = body.attestation_fmt.as_deref().unwrap_or("none");
        if let Err(msg) = crate::passkey::verify_attestation_statement(
            att_fmt,
            &auth_data,
            &client_data,
            body.alg,
            key_for_verify,
            att_sig_bytes.as_deref(),
        ) {
            return json_err(StatusCode::UNAUTHORIZED, msg);
        }
        let stored_public_key_b64 = match canonical_key {
            Some(raw) => URL_SAFE_NO_PAD.encode(&raw),
            None => body.public_key_b64,
        };
        let rec = crate::passkey::PasskeyRecord {
            credential: crate::passkey::StoredPasskeyCredential {
                credential_id: cred_id.to_string(),
                public_key_spki: stored_public_key_b64,
                counter: 0,
                user_id: user.id.to_string(),
                created_at_ms: syathir_core::now_ms(),
            },
            alg: body.alg,
        };
        if let Err(e) = store.save_credential(rec).await {
            return match e {
                syathir_core::SyathirError::Conflict(_) => {
                    json_err(StatusCode::CONFLICT, e.to_string())
                }
                other => internal_err("passkey_register_finish.save", other),
            };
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
            return json_err(
                StatusCode::NOT_IMPLEMENTED,
                "PasskeyStore extension is not configured",
            );
        };
        let rp_id = match validate_passkey_rp_id(&body.rp_id) {
            Ok(id) => id,
            Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
        };
        match crate::passkey::PasskeyAuthenticationChallenge::new(
            rp_id.clone(),
            &body.allowed_credential_ids,
        ) {
            Ok(challenge) => {
                let scoped_binding = format!("login:{rp_id}");
                if let Err(e) = store
                    .store_challenge(
                        &challenge.challenge,
                        &scoped_binding,
                        passkey_challenge_ttl_secs(),
                    )
                    .await
                {
                    return internal_err("passkey_login_start.store", e);
                }
                (StatusCode::OK, Json(challenge)).into_response()
            }
            Err(e) => internal_err("passkey_login_start.new", e),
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
            return json_err(
                StatusCode::BAD_REQUEST,
                "Invalid authenticator_data encoding",
            );
        };
        let Ok(client_data) = URL_SAFE_NO_PAD.decode(body.client_data_json_b64.trim()) else {
            return json_err(StatusCode::BAD_REQUEST, "Invalid client_data_json encoding");
        };
        let Ok(sig) = URL_SAFE_NO_PAD.decode(body.signature_b64.trim()) else {
            return json_err(StatusCode::BAD_REQUEST, "Invalid signature encoding");
        };
        if auth_data.len() < 37 || (auth_data[32] & 0x01) == 0 {
            return json_err(
                StatusCode::BAD_REQUEST,
                "Invalid authenticatorData or missing User Present flag",
            );
        }
        if syathir_core::env_bool("PASSKEY_REQUIRE_UV", false) && (auth_data[32] & 0x04) == 0 {
            return json_err(
                StatusCode::UNAUTHORIZED,
                "Authenticator did not perform User Verification (UV)",
            );
        }
        let Ok(client_json) = serde_json::from_slice::<serde_json::Value>(&client_data) else {
            return json_err(StatusCode::BAD_REQUEST, "Invalid clientDataJSON payload");
        };
        let is_get = client_json.get("type").and_then(|v| v.as_str()) == Some("webauthn.get");
        let challenge = client_json
            .get("challenge")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !is_get || challenge.is_empty() {
            return json_err(
                StatusCode::BAD_REQUEST,
                "clientDataJSON must contain type='webauthn.get' and non-empty challenge",
            );
        }

        let Some(Extension(store)) = passkey_store else {
            return json_err(
            StatusCode::NOT_IMPLEMENTED,
            "PasskeyStore extension is not configured; mount Arc<dyn PasskeyStore> to enable passkey login.",
        );
        };
        let Some(cred_id) = body
            .credential_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            return json_err(StatusCode::BAD_REQUEST, "credential_id is required");
        };
        let passkey_throttle_key = format!("passkey:login:{cred_id}");
        if let Some(Extension(ref auth)) = auth_ext {
            if let Err(retry_after) = auth.throttler().check(&passkey_throttle_key).await {
                return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, retry_after.to_string())],
                Json(json!({ "error": "Too many passkey login attempts", "retry_after": retry_after })),
            )
                .into_response();
            }
        }
        let expected_rp_id = match store.consume_challenge(challenge).await {
            Ok(Some(binding)) => match binding.strip_prefix("login:") {
                Some(rp) if !rp.is_empty() => rp.to_string(),
                _ => {
                    return json_err(
                        StatusCode::UNAUTHORIZED,
                        "Passkey login challenge ceremony mismatch",
                    )
                }
            },
            _ => {
                return json_err(
                    StatusCode::UNAUTHORIZED,
                    "Invalid or expired passkey login challenge",
                )
            }
        };
        if let Err(msg) = validate_passkey_origin(&client_json, &expected_rp_id) {
            return json_err(StatusCode::UNAUTHORIZED, msg);
        }
        let expected_rp_hash = Sha256::digest(expected_rp_id.as_bytes());
        if auth_data[..32] != expected_rp_hash[..] {
            return json_err(
                StatusCode::UNAUTHORIZED,
                "authenticatorData rpIdHash mismatch",
            );
        }
        if let Err(resp) = verify_attested_credential_binding(&auth_data, cred_id, None) {
            return resp;
        }
        let Ok(Some(mut record)) = store.find_credential(cred_id).await else {
            return json_err(StatusCode::UNAUTHORIZED, "Unknown passkey credential");
        };
        let Ok(pk) = URL_SAFE_NO_PAD.decode(record.credential.public_key_spki.trim()) else {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Stored passkey public key is malformed",
            );
        };
        let incoming_counter =
            u32::from_be_bytes([auth_data[33], auth_data[34], auth_data[35], auth_data[36]]);
        if let Err(msg) = record
            .credential
            .verify_and_increment_counter(incoming_counter)
        {
            return json_err(StatusCode::UNAUTHORIZED, msg);
        }
        if let Err(msg) = crate::passkey::verify_webauthn_assertion(
            &pk,
            record.alg,
            &auth_data,
            &client_data,
            &sig,
        ) {
            if let Some(Extension(ref auth)) = auth_ext {
                auth.throttler().record_failure(&passkey_throttle_key).await;
            }
            return json_err(StatusCode::UNAUTHORIZED, msg);
        }
        if let Some(Extension(ref auth)) = auth_ext {
            auth.throttler().clear(&passkey_throttle_key).await;
        }
        if let Err(e) = store
            .update_counter(cred_id, record.credential.counter)
            .await
        {
            return match e {
                syathir_core::SyathirError::Conflict(_) => json_err(
                    StatusCode::UNAUTHORIZED,
                    "Replay attack detected: passkey sign counter did not advance",
                ),
                other => internal_err("passkey_login_finish.update_counter", other),
            };
        }
        if let Some(Extension(auth)) = auth_ext {
            let Ok(uid) = record.credential.user_id.parse::<i64>() else {
                return json_err(
                    StatusCode::UNAUTHORIZED,
                    "Passkey credential is bound to an invalid user identifier",
                );
            };
            return match auth.users().find_by_id(uid).await {
                Ok(Some(user)) => {
                    if !user.is_active {
                        json_err(StatusCode::FORBIDDEN, "Account is inactive or suspended")
                    } else {
                        issue_user_session_response(&auth, user, StatusCode::OK).await
                    }
                }
                Ok(None) => json_err(
                    StatusCode::UNAUTHORIZED,
                    "User account associated with this passkey no longer exists",
                ),
                Err(_) => json_err(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "User store temporarily unavailable",
                ),
            };
        }
        (
            StatusCode::OK,
            Json(json!({ "verified": true, "next_counter": record.credential.counter })),
        )
            .into_response()
    }
}

#[cfg(feature = "passkey")]
pub use passkey_impl::*;
