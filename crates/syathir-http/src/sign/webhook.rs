use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_WEBHOOK_TOLERANCE_SECS: u64 = 300;

pub const HEADER_WEBHOOK_ID: &str = "webhook-id";
pub const HEADER_WEBHOOK_TIMESTAMP: &str = "webhook-timestamp";
pub const HEADER_WEBHOOK_SIGNATURE: &str = "webhook-signature";

pub struct WebhookVerifier;

impl WebhookVerifier {
    pub fn verify_hmac_sha256(secret: &[u8], payload: &[u8], signature_hex: &str) -> bool {
        if secret.is_empty() {
            return false;
        }
        let Ok(sig_bytes) = hex::decode(signature_hex.trim()) else {
            return false;
        };
        let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
            return false;
        };
        mac.update(payload);
        mac.verify_slice(&sig_bytes).is_ok()
    }

    pub fn verify_timestamped_hmac(
        secret: &[u8],
        payload: &[u8],
        timestamp: u64,
        signature_hex: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
        if secret.is_empty() {
            return Err(SyathirError::Validation(
                "Webhook secret must not be empty".into(),
            ));
        }
        let now = now_secs();
        if now.abs_diff(timestamp) > tolerance_secs {
            return Err(SyathirError::Validation(format!(
                "Webhook timestamp drift too large (timestamp: {timestamp}, now: {now}, tolerance: {tolerance_secs}s)"
            )));
        }

        let mut signed_data = Vec::with_capacity(20 + payload.len());
        signed_data.extend_from_slice(timestamp.to_string().as_bytes());
        signed_data.push(b'.');
        signed_data.extend_from_slice(payload);

        Ok(Self::verify_hmac_sha256(
            secret,
            &signed_data,
            signature_hex,
        ))
    }

    pub fn verify_stripe(
        secret: &str,
        payload: &[u8],
        sig_header: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
        if secret.trim().is_empty() {
            return Err(SyathirError::Validation(
                "Stripe webhook secret must not be empty".into(),
            ));
        }
        let mut timestamp = None;
        let mut signatures = Vec::new();

        for item in sig_header.split(',') {
            let item = item.trim();
            if let Some((k, v)) = item.split_once('=') {
                match k.trim() {
                    "t" => {
                        if timestamp.is_some() {
                            return Err(SyathirError::Validation(
                                "Malformed Stripe signature header: duplicate timestamp 't'".into(),
                            ));
                        }
                        let parsed = v.trim().parse::<u64>().map_err(|_| {
                            SyathirError::Validation(
                                "Malformed Stripe signature header: invalid timestamp 't'".into(),
                            )
                        })?;
                        timestamp = Some(parsed);
                    }
                    "v1" => {
                        if signatures.len() >= 10 {
                            return Err(SyathirError::Validation(
                                "Malformed Stripe signature header: too many 'v1' signatures"
                                    .into(),
                            ));
                        }
                        signatures.push(v.trim());
                    }
                    _ => {}
                }
            }
        }

        let Some(ts) = timestamp else {
            return Err(SyathirError::Validation(
                "Malformed Stripe signature header: missing timestamp 't'".into(),
            ));
        };

        if signatures.is_empty() {
            return Err(SyathirError::Validation(
                "Malformed Stripe signature header: missing 'v1' signature".into(),
            ));
        }

        for sig in signatures {
            if Self::verify_timestamped_hmac(secret.as_bytes(), payload, ts, sig, tolerance_secs)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    pub fn verify_github(secret: &str, payload: &[u8], sig_header: &str) -> bool {
        if secret.trim().is_empty() {
            return false;
        }
        let clean_sig = sig_header.trim();
        let Some(sig_hex) = clean_sig.strip_prefix("sha256=") else {
            return false;
        };

        Self::verify_hmac_sha256(secret.as_bytes(), payload, sig_hex)
    }

    pub fn verify_sha512_parts(parts: &[&[u8]], signature_hex: &str) -> bool {
        use subtle::ConstantTimeEq;
        let Ok(sig_bytes) = hex::decode(signature_hex.trim()) else {
            return false;
        };
        let mut hasher = Sha512::new();
        for part in parts {
            hasher.update(part);
        }
        let expected = hasher.finalize();

        bool::from(sig_bytes.as_slice().ct_eq(expected.as_slice()))
    }

    pub fn sign_standard_webhook(
        secret: &str,
        msg_id: &str,
        timestamp: u64,
        payload: &[u8],
    ) -> Result<String> {
        let key_bytes = decode_webhook_secret(secret)?;
        let mut mac = HmacSha256::new_from_slice(&key_bytes)
            .map_err(|e| SyathirError::Validation(format!("Invalid HMAC key: {e}")))?;
        mac.update(msg_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b".");
        mac.update(payload);
        use base64::Engine;
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        Ok(format!("v1,{sig_b64}"))
    }

    /// Sign a Standard Webhook payload with one or more secrets (space-separated `v1,<sig>` tokens)
    /// for zero-downtime secret rotation.
    pub fn sign_standard_webhook_multi<S: AsRef<str>>(
        secrets: &[S],
        msg_id: &str,
        timestamp: u64,
        payload: &[u8],
    ) -> Result<String> {
        if secrets.is_empty() {
            return Err(SyathirError::Validation(
                "At least one signing secret is required".into(),
            ));
        }
        let mut parts = Vec::with_capacity(secrets.len());
        for s in secrets {
            parts.push(Self::sign_standard_webhook(
                s.as_ref(),
                msg_id,
                timestamp,
                payload,
            )?);
        }
        Ok(parts.join(" "))
    }

    /// Constant-time verification of Xendit's `x-callback-token` webhook header.
    pub fn verify_xendit(expected_token: &str, header_token: &str) -> bool {
        use subtle::ConstantTimeEq;
        let a = expected_token.trim().as_bytes();
        let b = header_token.trim().as_bytes();
        if a.is_empty() || a.len() != b.len() {
            return false;
        }
        bool::from(a.ct_eq(b))
    }

    /// Verify Slack webhook signature (`X-Slack-Signature: v0=<hex>` + `X-Slack-Request-Timestamp`).
    pub fn verify_slack(
        signing_secret: &str,
        timestamp: u64,
        payload: &[u8],
        signature_header: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
        if signing_secret.trim().is_empty() {
            return Err(SyathirError::Validation(
                "Slack signing secret must not be empty".into(),
            ));
        }
        let now = now_secs();
        if now.abs_diff(timestamp) > tolerance_secs {
            return Err(SyathirError::Validation(format!(
                "Slack webhook timestamp drift too large (timestamp: {timestamp}, now: {now}, tolerance: {tolerance_secs}s)"
            )));
        }
        let Some(sig_hex) = signature_header.trim().strip_prefix("v0=") else {
            return Ok(false);
        };
        let Ok(candidate) = hex::decode(sig_hex.trim()) else {
            return Ok(false);
        };
        let mut mac = HmacSha256::new_from_slice(signing_secret.as_bytes())
            .map_err(|e| SyathirError::Validation(format!("Invalid Slack signing secret: {e}")))?;
        mac.update(b"v0:");
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b":");
        mac.update(payload);
        let expected = mac.finalize().into_bytes();
        use subtle::ConstantTimeEq;
        Ok(bool::from(candidate.as_slice().ct_eq(expected.as_slice())))
    }

    /// Verify Shopify webhook signature (`X-Shopify-Hmac-Sha256`, standard base64 HMAC-SHA256).
    pub fn verify_shopify(secret: &[u8], payload: &[u8], hmac_b64_header: &str) -> bool {
        if secret.is_empty() {
            return false;
        }
        use base64::Engine;
        use subtle::ConstantTimeEq;
        let Ok(candidate) =
            base64::engine::general_purpose::STANDARD.decode(hmac_b64_header.trim())
        else {
            return false;
        };
        let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
            return false;
        };
        mac.update(payload);
        let expected = mac.finalize().into_bytes();
        bool::from(candidate.as_slice().ct_eq(expected.as_slice()))
    }

    pub fn verify_standard_webhook(
        secret: &str,
        msg_id: &str,
        timestamp: u64,
        payload: &[u8],
        signature_header: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
        let key_bytes = decode_webhook_secret(secret)?;

        if msg_id.trim().is_empty() {
            return Err(SyathirError::Validation(
                "Missing or empty webhook-id".to_string(),
            ));
        }

        let now = now_secs();
        if now.abs_diff(timestamp) > tolerance_secs {
            return Err(SyathirError::Validation(format!(
                "Standard Webhook timestamp drift too large (timestamp: {timestamp}, now: {now}, tolerance: {tolerance_secs}s)"
            )));
        }

        let mut mac = HmacSha256::new_from_slice(&key_bytes)
            .map_err(|e| SyathirError::Validation(format!("Invalid HMAC key: {e}")))?;
        mac.update(msg_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b".");
        mac.update(payload);
        let expected_bytes = mac.finalize().into_bytes();

        use base64::Engine;
        use subtle::ConstantTimeEq;
        for part in signature_header.split_whitespace() {
            if let Some(candidate_b64) = part.strip_prefix("v1,") {
                if let Ok(candidate_bytes) =
                    base64::engine::general_purpose::STANDARD.decode(candidate_b64.trim())
                {
                    if bool::from(candidate_bytes.as_slice().ct_eq(expected_bytes.as_slice())) {
                        return Ok(true);
                    }
                }
            }
        }

        Ok(false)
    }
}

fn decode_webhook_secret(secret: &str) -> Result<Vec<u8>> {
    let raw = secret.trim();
    if raw.is_empty() {
        return Err(SyathirError::Validation(
            "Webhook secret must not be empty".into(),
        ));
    }
    if let Some(rest) = raw.strip_prefix("whsec_") {
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(rest)
            .map_err(|e| {
                SyathirError::Validation(format!(
                    "Invalid base64 encoding in whsec_ webhook secret: {e}"
                ))
            })?;
        if decoded.is_empty() {
            return Err(SyathirError::Validation(
                "Decoded whsec_ webhook secret must not be empty".into(),
            ));
        }
        return Ok(decoded);
    }
    Ok(raw.as_bytes().to_vec())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub const DEFAULT_WEBHOOK_REPLAY_MAX_ENTRIES: usize = 50_000;
pub const DEFAULT_WEBHOOK_MAX_BODY_BYTES: usize = 1024 * 1024;

/// Bounded in-memory TTL deduplication guard to reject replayed webhook IDs
/// (prevents double-processing / double-charging within the replay tolerance window).
#[derive(Clone)]
pub struct WebhookReplayGuard {
    seen: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>,
    ttl_secs: u64,
    max_entries: usize,
}

fn replay_ttl_for_tolerance(tolerance_secs: u64) -> u64 {
    tolerance_secs.saturating_mul(2).saturating_add(1)
}

impl Default for WebhookReplayGuard {
    fn default() -> Self {
        Self::new(replay_ttl_for_tolerance(DEFAULT_WEBHOOK_TOLERANCE_SECS))
    }
}

impl WebhookReplayGuard {
    pub fn new(ttl_secs: u64) -> Self {
        Self {
            seen: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            ttl_secs: ttl_secs.max(1),
            max_entries: DEFAULT_WEBHOOK_REPLAY_MAX_ENTRIES,
        }
    }

    pub fn ttl_secs(&self) -> u64 {
        self.ttl_secs
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(64);
        self
    }

    /// Returns `true` if `msg_id` is fresh (and records it); returns `false` if already seen
    /// within the TTL window (replay detected).
    pub fn check_and_record(&self, msg_id: &str) -> bool {
        let now = now_secs();
        let exp = now.saturating_add(self.ttl_secs);
        let mut guard = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= self.max_entries {
            guard.retain(|_, v| *v > now);
            if guard.len() >= self.max_entries {
                // Evict only the oldest 10% of entries rather than wiping all replay protection.
                let evict_count = (self.max_entries / 10).max(1);
                let mut by_exp: Vec<(String, u64)> =
                    guard.iter().map(|(k, &v)| (k.clone(), v)).collect();
                by_exp.sort_unstable_by_key(|(_, exp)| *exp);
                for (k, _) in by_exp.into_iter().take(evict_count) {
                    guard.remove(&k);
                }
            }
        }
        if let Some(&existing_exp) = guard.get(msg_id) {
            if existing_exp > now {
                return false;
            }
        }
        guard.insert(msg_id.to_string(), exp);
        true
    }
}

/// Configuration for `verify_standard_webhook_middleware`.
#[derive(Clone)]
pub struct StandardWebhookConfig {
    pub secrets: Vec<String>,
    pub tolerance_secs: u64,
    pub max_body_bytes: usize,
    pub replay_guard: Option<WebhookReplayGuard>,
}

impl StandardWebhookConfig {
    pub fn try_new(secret: impl Into<String>) -> Result<Self> {
        let secret = secret.into();
        let _ = decode_webhook_secret(&secret)?;
        Ok(Self {
            secrets: vec![secret],
            tolerance_secs: DEFAULT_WEBHOOK_TOLERANCE_SECS,
            max_body_bytes: DEFAULT_WEBHOOK_MAX_BODY_BYTES,
            replay_guard: Some(WebhookReplayGuard::new(replay_ttl_for_tolerance(
                DEFAULT_WEBHOOK_TOLERANCE_SECS,
            ))),
        })
    }

    pub fn new(secret: impl Into<String>) -> Self {
        Self::try_new(secret)
            .unwrap_or_else(|e| panic!("Invalid StandardWebhookConfig secret: {e}"))
    }

    pub fn with_previous_secret(mut self, secret: impl Into<String>) -> Self {
        let s = secret.into();
        if !s.trim().is_empty() {
            self.secrets.push(s);
        }
        self
    }

    pub fn with_tolerance_secs(mut self, secs: u64) -> Self {
        self.tolerance_secs = secs;
        let ttl = replay_ttl_for_tolerance(secs);
        if let Some(ref mut guard) = self.replay_guard {
            guard.ttl_secs = ttl;
        }
        self
    }

    pub fn with_max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes.max(1024);
        self
    }

    pub fn with_replay_guard(mut self, guard: Option<WebhookReplayGuard>) -> Self {
        let min_ttl = replay_ttl_for_tolerance(self.tolerance_secs);
        self.replay_guard = guard.map(|mut g| {
            g.ttl_secs = g.ttl_secs.max(min_ttl);
            g
        });
        self
    }
}

/// Ready-to-use Axum middleware (`axum::middleware::from_fn_with_state`) that verifies incoming
/// Standard Webhooks (`webhook-id`, `webhook-timestamp`, `webhook-signature`), enforces replay
/// deduplication (`409 Conflict`), rejects invalid/expired signatures (`401 Unauthorized`),
/// and preserves the raw body for downstream `Json<T>` / `Bytes` handlers.
pub async fn verify_standard_webhook_middleware(
    axum::extract::State(cfg): axum::extract::State<StandardWebhookConfig>,
    req: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let (parts, body) = req.into_parts();
    let msg_id = match parts
        .headers
        .get(HEADER_WEBHOOK_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(v) => v.to_string(),
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({ "error": "Missing webhook-id header" })),
            )
                .into_response();
        }
    };
    let timestamp: u64 = match parts
        .headers
        .get(HEADER_WEBHOOK_TIMESTAMP)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
    {
        Some(ts) => ts,
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(
                    serde_json::json!({ "error": "Missing or invalid webhook-timestamp header" }),
                ),
            )
                .into_response();
        }
    };
    let sig_header = match parts
        .headers
        .get(HEADER_WEBHOOK_SIGNATURE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(v) => v.to_string(),
        None => {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({ "error": "Missing webhook-signature header" })),
            )
                .into_response();
        }
    };

    let bytes = match axum::body::to_bytes(body, cfg.max_body_bytes).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                axum::Json(serde_json::json!({ "error": "Webhook payload exceeds maximum size" })),
            )
                .into_response();
        }
    };

    if cfg.secrets.is_empty() {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({ "error": "Invalid webhook signature" })),
        )
            .into_response();
    }

    let mut verified = false;
    for secret in &cfg.secrets {
        match WebhookVerifier::verify_standard_webhook(
            secret,
            &msg_id,
            timestamp,
            &bytes,
            &sig_header,
            cfg.tolerance_secs,
        ) {
            Ok(true) => {
                verified = true;
                break;
            }
            Ok(false) => continue,
            Err(_) => {
                return (
                    StatusCode::UNAUTHORIZED,
                    axum::Json(
                        serde_json::json!({ "error": "Invalid or expired webhook signature" }),
                    ),
                )
                    .into_response();
            }
        }
    }

    if !verified {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({ "error": "Invalid webhook signature" })),
        )
            .into_response();
    }

    if let Some(ref guard) = cfg.replay_guard {
        if !guard.check_and_record(&msg_id) {
            return (
                StatusCode::CONFLICT,
                axum::Json(serde_json::json!({ "error": "Duplicate webhook-id replay rejected" })),
            )
                .into_response();
        }
    }

    let rebuilt = axum::http::Request::from_parts(parts, axum::body::Body::from(bytes));
    next.run(rebuilt).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generic_hmac_verification() {
        let secret = b"my-super-secret";
        let payload = b"{\"event\":\"charge.success\",\"amount\":5000}";

        let mut mac = HmacSha256::new_from_slice(secret).unwrap();
        mac.update(payload);
        let valid_hex = hex::encode(mac.finalize().into_bytes());

        assert!(WebhookVerifier::verify_hmac_sha256(
            secret, payload, &valid_hex
        ));
        assert!(!WebhookVerifier::verify_hmac_sha256(
            secret,
            payload,
            "invalid_hex"
        ));
        assert!(!WebhookVerifier::verify_hmac_sha256(
            secret,
            b"altered payload",
            &valid_hex
        ));
    }

    #[test]
    fn test_github_webhook_verification() {
        let secret = "github_secret_key";
        let payload = b"{\"action\":\"push\",\"ref\":\"refs/heads/main\"}";

        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(payload);
        let sig_hex = hex::encode(mac.finalize().into_bytes());
        let header = format!("sha256={sig_hex}");

        assert!(WebhookVerifier::verify_github(secret, payload, &header));
        assert!(!WebhookVerifier::verify_github(
            secret,
            payload,
            "sha256=wrong"
        ));

        assert!(!WebhookVerifier::verify_github(secret, payload, &sig_hex));
    }

    #[test]
    fn test_stripe_webhook_verification() {
        let secret = "whsec_test_stripe";
        let payload = b"{\"id\":\"evt_12345\"}";
        let now = now_secs();

        let mut signed_data = Vec::new();
        signed_data.extend_from_slice(now.to_string().as_bytes());
        signed_data.push(b'.');
        signed_data.extend_from_slice(payload);

        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(&signed_data);
        let sig_hex = hex::encode(mac.finalize().into_bytes());

        let header = format!("t={now},v1={sig_hex}");
        assert!(WebhookVerifier::verify_stripe(secret, payload, &header, 300).unwrap());

        let dup_header = format!("t=1,t={now},v1={sig_hex}");
        assert!(WebhookVerifier::verify_stripe(secret, payload, &dup_header, 300).is_err());

        let old_ts = now - 500;
        let old_header = format!("t={old_ts},v1={sig_hex}");
        assert!(WebhookVerifier::verify_stripe(secret, payload, &old_header, 300).is_err());
    }

    #[test]
    fn test_sha512_parts_webhook_verification() {
        let secret = "wh-secret-xyz123";
        let order_id = "ORD-2026-0001";
        let status_code = "200";
        let gross_amount = "150000.00";

        let mut hasher = Sha512::new();
        hasher.update(format!("{order_id}{status_code}{gross_amount}{secret}").as_bytes());
        let valid_sig = hex::encode(hasher.finalize());

        assert!(WebhookVerifier::verify_sha512_parts(
            &[
                order_id.as_bytes(),
                status_code.as_bytes(),
                gross_amount.as_bytes(),
                secret.as_bytes(),
            ],
            &valid_sig,
        ));
        assert!(!WebhookVerifier::verify_sha512_parts(
            &[
                order_id.as_bytes(),
                status_code.as_bytes(),
                b"999999.00",
                secret.as_bytes(),
            ],
            &valid_sig,
        ));
    }

    #[test]
    fn test_standard_webhook_verification() {
        let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
        let msg_id = "msg_2DqU7A8y9b01";
        let payload = br#"{"event":"user.created","id":"usr_100"}"#;
        let now = now_secs();

        let sig = WebhookVerifier::sign_standard_webhook(secret, msg_id, now, payload).unwrap();
        assert!(sig.starts_with("v1,"));

        let ok = WebhookVerifier::verify_standard_webhook(secret, msg_id, now, payload, &sig, 300)
            .unwrap();
        assert!(ok);

        let multi_sig = format!("v1,invalidSigBase64== {sig}");
        let ok_multi =
            WebhookVerifier::verify_standard_webhook(secret, msg_id, now, payload, &multi_sig, 300)
                .unwrap();
        assert!(ok_multi);

        let altered =
            WebhookVerifier::verify_standard_webhook(secret, msg_id, now, b"tampered", &sig, 300)
                .unwrap();
        assert!(!altered);

        let old_ts = now - 400;
        assert!(WebhookVerifier::verify_standard_webhook(
            secret, msg_id, old_ts, payload, &sig, 300
        )
        .is_err());
    }

    #[test]
    fn test_xendit_slack_shopify_and_multi_secret_rotation() {
        assert!(WebhookVerifier::verify_xendit("xnd_tok_123", "xnd_tok_123"));
        assert!(!WebhookVerifier::verify_xendit(
            "xnd_tok_123",
            "xnd_tok_wrong"
        ));
        assert!(!WebhookVerifier::verify_xendit("", ""));

        let slack_sec = "slack_signing_secret_xyz";
        let ts = now_secs();
        let body = b"token=abc&event=app_mention";
        let mut mac = HmacSha256::new_from_slice(slack_sec.as_bytes()).unwrap();
        mac.update(format!("v0:{ts}:").as_bytes());
        mac.update(body);
        let slack_sig = format!("v0={}", hex::encode(mac.finalize().into_bytes()));
        assert!(WebhookVerifier::verify_slack(slack_sec, ts, body, &slack_sig, 300).unwrap());
        assert!(
            !WebhookVerifier::verify_slack(slack_sec, ts, b"tampered", &slack_sig, 300).unwrap()
        );

        use base64::Engine;
        let shop_sec = b"shopify_secret";
        let mut smac = HmacSha256::new_from_slice(shop_sec).unwrap();
        smac.update(body);
        let shop_sig =
            base64::engine::general_purpose::STANDARD.encode(smac.finalize().into_bytes());
        assert!(WebhookVerifier::verify_shopify(shop_sec, body, &shop_sig));
        assert!(!WebhookVerifier::verify_shopify(
            shop_sec, b"other", &shop_sig
        ));

        let multi = WebhookVerifier::sign_standard_webhook_multi(
            &["whsec_bmV3a2V5", "whsec_b2xka2V5"],
            "msg_rot_1",
            ts,
            body,
        )
        .unwrap();
        assert!(WebhookVerifier::verify_standard_webhook(
            "whsec_bmV3a2V5",
            "msg_rot_1",
            ts,
            body,
            &multi,
            300
        )
        .unwrap());
        assert!(WebhookVerifier::verify_standard_webhook(
            "whsec_b2xka2V5",
            "msg_rot_1",
            ts,
            body,
            &multi,
            300
        )
        .unwrap());
    }

    #[test]
    fn test_whsec_invalid_base64_secret_is_rejected() {
        let ts = now_secs();
        assert!(WebhookVerifier::sign_standard_webhook(
            "whsec_not!valid!base64",
            "msg_bad_1",
            ts,
            b"{}"
        )
        .is_err());
        assert!(WebhookVerifier::verify_standard_webhook(
            "whsec_not!valid!base64",
            "msg_bad_1",
            ts,
            b"{}",
            "v1,AAAA",
            300
        )
        .is_err());
        assert!(WebhookVerifier::sign_standard_webhook("whsec_", "msg_bad_2", ts, b"{}").is_err());
    }

    #[tokio::test]
    async fn test_standard_webhook_axum_middleware_and_replay_guard() {
        use axum::routing::post;
        use axum::{Json, Router};
        use tower::ServiceExt;

        let cfg = StandardWebhookConfig::new("whsec_bmV3X3NlY3JldA==")
            .with_previous_secret("whsec_b2xkX3NlY3JldA==");

        let app = Router::new()
            .route(
                "/webhooks/incoming",
                post(|Json(body): Json<serde_json::Value>| async move { Json(body) }),
            )
            .layer(axum::middleware::from_fn_with_state(
                cfg,
                verify_standard_webhook_middleware,
            ));

        let now = now_secs();
        let payload = br#"{"event":"order.paid","id":42}"#;
        let sig = WebhookVerifier::sign_standard_webhook(
            "whsec_b2xkX3NlY3JldA==",
            "msg_mw_1",
            now,
            payload,
        )
        .unwrap();

        let make_req = |sig_val: &str| {
            axum::http::Request::builder()
                .method("POST")
                .uri("/webhooks/incoming")
                .header("content-type", "application/json")
                .header(HEADER_WEBHOOK_ID, "msg_mw_1")
                .header(HEADER_WEBHOOK_TIMESTAMP, now.to_string())
                .header(HEADER_WEBHOOK_SIGNATURE, sig_val)
                .body(axum::body::Body::from(payload.to_vec()))
                .unwrap()
        };

        let bad = app.clone().oneshot(make_req("v1,invalid")).await.unwrap();
        assert_eq!(bad.status(), axum::http::StatusCode::UNAUTHORIZED);

        let ok = app.clone().oneshot(make_req(&sig)).await.unwrap();
        assert_eq!(ok.status(), axum::http::StatusCode::OK);
        let ok_body = axum::body::to_bytes(ok.into_body(), 1024).await.unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&ok_body).unwrap();
        assert_eq!(parsed["id"], 42);

        let replay = app.oneshot(make_req(&sig)).await.unwrap();
        assert_eq!(replay.status(), axum::http::StatusCode::CONFLICT);
    }

    #[test]
    fn test_empty_webhook_secrets_fail_closed() {
        let now = now_secs();
        let payload = b"{\"event\":\"test\"}";

        assert!(!WebhookVerifier::verify_hmac_sha256(b"", payload, ""));
        assert!(WebhookVerifier::verify_timestamped_hmac(b"", payload, now, "", 300).is_err());

        let mut mac = HmacSha256::new_from_slice(b"").unwrap();
        mac.update(format!("{now}.").as_bytes());
        mac.update(payload);
        let empty_ts_sig = hex::encode(mac.finalize().into_bytes());
        assert!(!WebhookVerifier::verify_hmac_sha256(
            b"",
            payload,
            &empty_ts_sig
        ));
        assert!(WebhookVerifier::verify_stripe(
            "",
            payload,
            &format!("t={now},v1={empty_ts_sig}"),
            300
        )
        .is_err());
        assert!(WebhookVerifier::verify_stripe(
            "   ",
            payload,
            &format!("t={now},v1={empty_ts_sig}"),
            300
        )
        .is_err());

        let mut gmac = HmacSha256::new_from_slice(b"").unwrap();
        gmac.update(payload);
        let empty_gh_sig = format!("sha256={}", hex::encode(gmac.finalize().into_bytes()));
        assert!(!WebhookVerifier::verify_github("", payload, &empty_gh_sig));
        assert!(!WebhookVerifier::verify_github(
            "   ",
            payload,
            &empty_gh_sig
        ));

        let mut smac = HmacSha256::new_from_slice(b"").unwrap();
        smac.update(format!("v0:{now}:").as_bytes());
        smac.update(payload);
        let empty_slack_sig = format!("v0={}", hex::encode(smac.finalize().into_bytes()));
        assert!(WebhookVerifier::verify_slack("", now, payload, &empty_slack_sig, 300).is_err());
        assert!(WebhookVerifier::verify_slack("   ", now, payload, &empty_slack_sig, 300).is_err());

        use base64::Engine;
        let mut shmac = HmacSha256::new_from_slice(b"").unwrap();
        shmac.update(payload);
        let empty_shop_sig =
            base64::engine::general_purpose::STANDARD.encode(shmac.finalize().into_bytes());
        assert!(!WebhookVerifier::verify_shopify(
            b"",
            payload,
            &empty_shop_sig
        ));

        assert!(WebhookVerifier::sign_standard_webhook("", "msg_1", now, payload).is_err());
        assert!(WebhookVerifier::sign_standard_webhook("   ", "msg_1", now, payload).is_err());
        assert!(WebhookVerifier::verify_standard_webhook(
            "", "msg_1", now, payload, "v1,AAAA", 300
        )
        .is_err());
        assert!(WebhookVerifier::verify_standard_webhook(
            "   ", "msg_1", now, payload, "v1,AAAA", 300
        )
        .is_err());
        assert!(StandardWebhookConfig::try_new("").is_err());
        assert!(StandardWebhookConfig::try_new("   ").is_err());
        assert!(StandardWebhookConfig::try_new("whsec_").is_err());
    }

    #[test]
    #[should_panic]
    fn test_standard_webhook_config_new_rejects_empty_secret() {
        let _ = StandardWebhookConfig::new("");
    }

    #[tokio::test]
    async fn test_standard_webhook_middleware_rejects_empty_config_secrets() {
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let now = now_secs();
        let payload = br#"{"event":"x"}"#;
        let make_req = || {
            axum::http::Request::builder()
                .method("POST")
                .uri("/webhooks")
                .header(HEADER_WEBHOOK_ID, "msg_empty_cfg")
                .header(HEADER_WEBHOOK_TIMESTAMP, now.to_string())
                .header(HEADER_WEBHOOK_SIGNATURE, "v1,AAAA")
                .body(axum::body::Body::from(payload.to_vec()))
                .unwrap()
        };

        for secrets in [vec![], vec![String::new()]] {
            let cfg = StandardWebhookConfig {
                secrets,
                tolerance_secs: 300,
                max_body_bytes: DEFAULT_WEBHOOK_MAX_BODY_BYTES,
                replay_guard: Some(WebhookReplayGuard::default()),
            };
            let app = Router::new()
                .route("/webhooks", post(|| async { "ok" }))
                .layer(axum::middleware::from_fn_with_state(
                    cfg,
                    verify_standard_webhook_middleware,
                ));
            let res = app.oneshot(make_req()).await.unwrap();
            assert_eq!(res.status(), axum::http::StatusCode::UNAUTHORIZED);
        }
    }

    #[test]
    fn test_replay_guard_ttl_scales_with_tolerance() {
        assert!(WebhookReplayGuard::default().ttl_secs() >= 2 * DEFAULT_WEBHOOK_TOLERANCE_SECS);
        let cfg = StandardWebhookConfig::new("whsec_bmV3X3NlY3JldA==");
        assert!(
            cfg.replay_guard.as_ref().unwrap().ttl_secs() >= 2 * DEFAULT_WEBHOOK_TOLERANCE_SECS
        );

        let longer = cfg.with_tolerance_secs(600);
        assert!(longer.replay_guard.as_ref().unwrap().ttl_secs() >= 1200);

        let shorter = longer.with_tolerance_secs(10);
        assert_eq!(shorter.replay_guard.as_ref().unwrap().ttl_secs(), 21);

        let clamped = shorter.with_replay_guard(Some(WebhookReplayGuard::new(5)));
        assert!(clamped.replay_guard.as_ref().unwrap().ttl_secs() >= 20);
    }

    #[tokio::test]
    async fn test_standard_webhook_replay_rejected_after_tolerance_within_window() {
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let secret = "whsec_bmV3X3NlY3JldA==";
        let tolerance = 2u64;
        let cfg = StandardWebhookConfig::new(secret).with_tolerance_secs(tolerance);
        assert!(cfg.replay_guard.as_ref().unwrap().ttl_secs() >= 2 * tolerance);

        let app = Router::new()
            .route("/webhooks/replay", post(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(
                cfg,
                verify_standard_webhook_middleware,
            ));

        // Sign at the forward edge of the tolerance window (now + tolerance).
        let ts = now_secs() + tolerance;
        let payload = br#"{"event":"invoice.paid","id":99}"#;
        let sig = WebhookVerifier::sign_standard_webhook(secret, "msg_replay_window", ts, payload)
            .unwrap();

        let make_req = || {
            axum::http::Request::builder()
                .method("POST")
                .uri("/webhooks/replay")
                .header(HEADER_WEBHOOK_ID, "msg_replay_window")
                .header(HEADER_WEBHOOK_TIMESTAMP, ts.to_string())
                .header(HEADER_WEBHOOK_SIGNATURE, &sig)
                .body(axum::body::Body::from(payload.to_vec()))
                .unwrap()
        };

        let first = app.clone().oneshot(make_req()).await.unwrap();
        assert_eq!(first.status(), axum::http::StatusCode::OK);

        // Wait past `tolerance` seconds while remaining inside the signed timestamp window.
        tokio::time::sleep(std::time::Duration::from_millis(2100)).await;

        let replay = app.oneshot(make_req()).await.unwrap();
        assert_eq!(replay.status(), axum::http::StatusCode::CONFLICT);
    }
}
