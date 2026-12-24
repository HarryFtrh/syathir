use super::super::*;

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
