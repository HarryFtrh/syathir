use super::*;

/// Request or input payload `RefreshRequest` for refresh.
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
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<RefreshRequest>,
) -> Response {
    let Some(Extension(store)) = refresh_store else {
        return success_err(
            StatusCode::NOT_IMPLEMENTED,
            "RefreshTokenStore extension is not configured",
        );
    };
    let (client_ip, has_known_ip) =
        resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
    let refresh_ip_key = if has_known_ip {
        Some(format!("ip:refresh:{client_ip}"))
    } else {
        None
    };
    if let Some(ref key) = refresh_ip_key {
        if let Err(retry_after) = auth.throttler().check(key).await {
            return throttled_err(
                retry_after,
                "Too many token refresh attempts. Please try again later.",
                false,
            );
        }
    }
    let req_ip = if has_known_ip { Some(client_ip) } else { None };
    let req_ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(255).collect::<String>());
    let prev_access_token = extract_bearer_or_cookie(&headers, auth.cookie_name());
    let subject_before_rotate = store.subject_of(&body.refresh_token).await;
    let replay_subject_before_rotate = if subject_before_rotate.is_none() {
        store.subject_of_any(&body.refresh_token).await
    } else {
        None
    };
    let family_before_rotate = store.family_of(&body.refresh_token).await;
    let mut loaded_user_scopes: Option<Vec<String>> = None;
    if let Some(ref subj) = subject_before_rotate {
        if let Ok(uid) = subj.parse::<i64>() {
            match auth.users().find_by_id(uid).await {
                Ok(Some(u)) if u.is_active => {
                    let mut scopes: Vec<String> =
                        u.scopes.iter().map(|(k, v)| format!("{k}:{v}")).collect();
                    scopes.sort();
                    loaded_user_scopes = Some(scopes);
                }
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
                let prev_session = if let Some(ref prev_tok) = prev_access_token {
                    let prev_sid = crate::enterprise::SessionRegistry::derive_session_id(prev_tok);
                    reg.get_async(&prev_sid)
                        .await
                        .ok()
                        .flatten()
                        .filter(|s| s.user_id == uid)
                } else {
                    None
                };
                let ip_opt =
                    req_ip.or_else(|| prev_session.as_ref().and_then(|s| s.ip_address.clone()));
                let ua_opt =
                    req_ua.or_else(|| prev_session.as_ref().and_then(|s| s.user_agent.clone()));
                let scopes = loaded_user_scopes.unwrap_or_else(|| {
                    prev_session
                        .as_ref()
                        .map(|s| s.scopes.clone())
                        .unwrap_or_default()
                });
                let sid = crate::enterprise::SessionRegistry::derive_session_id(&pair.access_token);
                let _ = reg
                    .register_async(
                        sid.clone(),
                        uid,
                        ip_opt,
                        ua_opt,
                        scopes,
                        Some(std::time::Duration::from_secs(pair.expires_in)),
                    )
                    .await;
                if let Some(ref fam) = family_before_rotate {
                    let _ = reg.attach_refresh_family_async(&sid, fam).await;
                }
            }
            if let Some(ref prev_tok) = prev_access_token {
                if prev_tok != &pair.access_token {
                    let owned_by_subject = match (
                        &subject_before_rotate,
                        auth.tokens().subject(prev_tok).await,
                    ) {
                        (Some(expected_sub), Ok(Some(prev_sub))) => prev_sub == *expected_sub,
                        _ => false,
                    };
                    if owned_by_subject {
                        let _ = auth.logout(prev_tok).await;
                    }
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
        Err(err) => {
            if matches!(err, syathir_core::SyathirError::Unauthorized) {
                if let Some(uid) = replay_subject_before_rotate
                    .as_deref()
                    .or(subject_before_rotate.as_deref())
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    if let Some(reg) = auth.session_registry() {
                        let _ = reg.revoke_all_for_user_async(uid).await;
                    }
                }
            }
            if let Some(ref key) = refresh_ip_key {
                auth.throttler().record_failure(key).await;
            }
            success_err(StatusCode::UNAUTHORIZED, "Invalid or reused refresh token")
        }
    }
}
