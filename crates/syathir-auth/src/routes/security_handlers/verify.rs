use super::super::*;

/// Request or input payload `VerifyEmailRequest` for verify.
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
        if syathir_core::is_production_like() {
            tracing::error!(
                "PurposeTokenStore extension is not configured in production/staging; refusing process-local email verification replay fallback"
            );
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Email verification store is not configured",
            );
        }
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
