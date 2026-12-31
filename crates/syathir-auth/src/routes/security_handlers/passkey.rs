use super::super::*;

/// Request or input payload `PasskeyRegisterStartRequest` for passkey.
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
        let trimmed_url = url.trim();
        let stripped = trimmed_url
            .strip_prefix("https://")
            .or_else(|| trimmed_url.strip_prefix("http://"))
            .unwrap_or(trimmed_url);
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
            let matches_host_and_optional_port = |h: &str| -> bool {
                match h.split_once(':') {
                    None => h.eq_ignore_ascii_case(expected_rp_id),
                    Some((host, port)) => {
                        host.eq_ignore_ascii_case(expected_rp_id)
                            && !port.is_empty()
                            && port.bytes().all(|b| b.is_ascii_digit())
                            && port.parse::<u16>().is_ok()
                    }
                }
            };
            let https_ok = actual
                .strip_prefix("https://")
                .is_some_and(matches_host_and_optional_port);
            let dev_http_ok = !syathir_core::is_production_like()
                && actual
                    .strip_prefix("http://")
                    .is_some_and(matches_host_and_optional_port);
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
            match crate::passkey::extract_and_verify_cose_public_key(cose_bytes, alg, pub_key_bytes)
            {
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

/// Request or input payload `PasskeyRegisterFinishRequest` for passkey.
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
    // WebAuthn Level 2 §7.1: require User Present (UP, 0x01) and Attested Credential Data (AT, 0x40).
    if (auth_data[32] & 0x01) == 0 {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "Authenticator did not verify User Presence (UP)",
        );
    }
    if (auth_data[32] & 0x40) == 0 {
        return json_err(
            StatusCode::BAD_REQUEST,
            "authenticatorData missing Attested Credential Data (AT) flag",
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

/// Request or input payload `PasskeyLoginStartRequest` for passkey.
#[derive(Debug, Deserialize)]
pub struct PasskeyLoginStartRequest {
    pub rp_id: String,
    pub allowed_credential_ids: Vec<String>,
}

pub async fn passkey_login_start(
    passkey_store: Option<Extension<Arc<dyn crate::passkey::PasskeyStore>>>,
    auth_ext: Option<Extension<Auth>>,
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<PasskeyLoginStartRequest>,
) -> Response {
    if let Some(Extension(ref auth)) = auth_ext {
        let (client_ip, has_known_ip) =
            resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
        if has_known_ip {
            let key = format!("ip:passkey_start:{client_ip}");
            if let Err(retry_after) = auth.throttler().check(&key).await {
                return throttled_err(
                    retry_after,
                    "Too many passkey challenge requests. Please try again later.",
                    false,
                );
            }
            auth.throttler().record_failure(&key).await;
        }
    }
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

/// Request or input payload `PasskeyLoginFinishRequest` for passkey.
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
    connect_info: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    app_state: Option<Extension<std::sync::Arc<syathir_core::AppState>>>,
    headers: HeaderMap,
    Json(body): Json<PasskeyLoginFinishRequest>,
) -> Response {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use sha2::{Digest, Sha256};

    if let Some(Extension(ref auth)) = auth_ext {
        let (client_ip, has_known_ip) =
            resolve_client_ip(&headers, connect_info.as_ref(), app_state.as_ref());
        if has_known_ip {
            let key = format!("ip:passkey_login:{client_ip}");
            if let Err(retry_after) = auth.throttler().check(&key).await {
                return throttled_err(
                    retry_after,
                    "Too many passkey login attempts. Please try again later.",
                    false,
                );
            }
        }
    }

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
        Ok(None) => {
            return json_err(
                StatusCode::UNAUTHORIZED,
                "Invalid or expired passkey login challenge",
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "Passkey store failed to consume login challenge");
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Passkey store is temporarily unavailable",
            );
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
    // WebAuthn Level 2 §7.2: require User Present (UP, 0x01) on assertion (AT is registration-only).
    if (auth_data[32] & 0x01) == 0 {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "Authenticator did not verify User Presence (UP)",
        );
    }
    if let Err(resp) = verify_attested_credential_binding(&auth_data, cred_id, None) {
        return resp;
    }
    let mut record = match store.find_credential(cred_id).await {
        Ok(Some(record)) => record,
        Ok(None) => return json_err(StatusCode::UNAUTHORIZED, "Unknown passkey credential"),
        Err(e) => {
            tracing::error!(error = %e, "Passkey store failed to look up credential");
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "Passkey store is temporarily unavailable",
            );
        }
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
    if let Err(msg) =
        crate::passkey::verify_webauthn_assertion(&pk, record.alg, &auth_data, &client_data, &sig)
    {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_passkey_origin_strictly_checks_host_and_optional_port() {
        let _lock = crate::test_env::LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g1 = crate::test_env::EnvGuard::remove("PASSKEY_ORIGIN");
        let _g2 = crate::test_env::EnvGuard::remove("APP_URL");

        assert!(validate_passkey_origin(
            &serde_json::json!({ "origin": "https://example.com" }),
            "example.com"
        )
        .is_ok());
        assert!(validate_passkey_origin(
            &serde_json::json!({ "origin": "https://example.com:8443" }),
            "example.com"
        )
        .is_ok());

        for bad in [
            "https://example.com:443.evil.com",
            "https://example.com:443/path",
            "https://example.com:99999",
            "https://example.com:notaport",
            "https://example.com:",
        ] {
            assert!(
                validate_passkey_origin(&serde_json::json!({ "origin": bad }), "example.com")
                    .is_err(),
                "malformed origin `{bad}` must be rejected"
            );
        }
    }
}
