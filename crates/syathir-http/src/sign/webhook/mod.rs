use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_WEBHOOK_TOLERANCE_SECS: u64 = 300;

pub const HEADER_WEBHOOK_ID: &str = "webhook-id";
pub const HEADER_WEBHOOK_TIMESTAMP: &str = "webhook-timestamp";
pub const HEADER_WEBHOOK_SIGNATURE: &str = "webhook-signature";

/// `WebhookVerifier` type for webhook.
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
        // Cap signature token parsing to prevent CPU DoS from oversized headers.
        const MAX_WEBHOOK_SIGNATURE_TOKENS: usize = 16;
        for part in signature_header
            .split_whitespace()
            .take(MAX_WEBHOOK_SIGNATURE_TOKENS)
        {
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
        let mut guard = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= self.max_entries {
            guard.retain(|_, v| *v > now);
            if guard.len() >= self.max_entries {
                // Evict only the oldest 10% of entries rather than wiping all replay protection.
                let evict_count = (self.max_entries / 10).max(1);
                let mut by_exp: Vec<(String, u64)> =
                    guard.iter().map(|(k, &v)| (k.clone(), v)).collect();
                if evict_count < by_exp.len() {
                    by_exp.select_nth_unstable_by_key(evict_count, |(_, exp)| *exp);
                }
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

    let Ok(bytes) = axum::body::to_bytes(body, cfg.max_body_bytes).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            axum::Json(serde_json::json!({ "error": "Webhook payload exceeds maximum size" })),
        )
            .into_response();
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
mod tests;
