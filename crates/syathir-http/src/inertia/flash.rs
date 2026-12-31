use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::HeaderMap;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use syathir_core::{KeyDomain, Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

pub const FLASH_COOKIE_NAME: &str = "syathir_flash";
pub const MAX_FLASH_COOKIE_BYTES: usize = 4096;
pub const DEFAULT_FLASH_TTL_SECS: u64 = 60;

/// Single-use HMAC-signed flash payload carried across a redirect (`303 See Other` / `302 Found`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FlashPayload {
    #[serde(default)]
    pub messages: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub errors: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub exp: i64,
}

impl FlashPayload {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_message(mut self, key: impl Into<String>, value: impl Serialize) -> Self {
        if let Ok(v) = serde_json::to_value(value) {
            self.messages.insert(key.into(), v);
        }
        self
    }

    pub fn with_errors(mut self, errors: BTreeMap<String, Vec<String>>) -> Self {
        self.errors = errors;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.errors.is_empty()
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn resolve_flash_key_ring() -> Option<syathir_core::DomainKeyRing> {
    if let Ok(secret) = std::env::var("FLASH_SECRET") {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            let prev: Vec<String> = std::env::var("FLASH_PREVIOUS_SECRETS")
                .or_else(|_| std::env::var("APP_PREVIOUS_KEYS"))
                .or_else(|_| std::env::var("APP_KEY_PREVIOUS"))
                .ok()
                .map(|raw| {
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            return Some(syathir_core::DomainKeyRing::from_secrets(
                trimmed,
                &prev,
                KeyDomain::Custom("flash"),
            ));
        }
    }
    match syathir_core::DomainKeyRing::resolve(
        KeyDomain::Custom("flash"),
        "syathir-dev-ephemeral-flash-key",
    ) {
        Ok(ring) => Some(ring),
        Err(_) => {
            tracing::warn!(
                "Inertia flash signing key is missing in production; set FLASH_SECRET or APP_KEY to enable flash cookies"
            );
            None
        }
    }
}

fn compute_mac(key: &[u8; 32], encoded_payload: &str) -> Result<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(key)
        .map_err(|_| SyathirError::Internal("Failed to initialize flash HMAC".into()))?;
    mac.update(b"syathir:flash:v1:");
    mac.update(encoded_payload.as_bytes());
    Ok(mac.finalize().into_bytes().to_vec())
}

/// Encode and HMAC-sign a [`FlashPayload`] into a `Set-Cookie` header value.
pub fn encode_flash_cookie(
    mut payload: FlashPayload,
    secret_key: &[u8; 32],
    ttl_secs: u64,
    secure: bool,
) -> Result<String> {
    let now = unix_now_secs();
    if payload.exp <= 0 {
        payload.exp = now.saturating_add(ttl_secs.clamp(5, 600) as i64);
    }
    let json_bytes = serde_json::to_vec(&payload)
        .map_err(|e| SyathirError::Internal(format!("Failed to serialize flash payload: {e}")))?;
    let b64 = URL_SAFE_NO_PAD.encode(&json_bytes);
    let sig = hex::encode(compute_mac(secret_key, &b64)?);
    let token = format!("{b64}.{sig}");
    let mut parts = vec![
        format!("{FLASH_COOKIE_NAME}={token}"),
        "Path=/".to_string(),
        "HttpOnly".to_string(),
        "SameSite=Lax".to_string(),
        format!("Max-Age={}", ttl_secs.clamp(5, 600)),
    ];
    if secure || syathir_core::is_production_like() {
        parts.push("Secure".to_string());
    }
    let header_value = parts.join("; ");
    if header_value.len() > MAX_FLASH_COOKIE_BYTES {
        return Err(SyathirError::Validation(format!(
            "Flash cookie exceeds maximum size ({MAX_FLASH_COOKIE_BYTES} bytes)"
        )));
    }
    Ok(header_value)
}

/// Extract, verify (constant-time HMAC + expiry), and decode a [`FlashPayload`] from request cookies.
pub fn decode_flash_cookie(headers: &HeaderMap, secret_key: &[u8; 32]) -> Option<FlashPayload> {
    decode_flash_cookie_with_keys(headers, std::iter::once(secret_key))
}

/// Extract, verify (constant-time HMAC against all keys in `key_ring` + expiry),
/// and decode a [`FlashPayload`] from request cookies, supporting seamless key rotation.
pub fn decode_flash_cookie_with_ring(
    headers: &HeaderMap,
    key_ring: &syathir_core::DomainKeyRing,
) -> Option<FlashPayload> {
    decode_flash_cookie_with_keys(headers, key_ring.all_keys())
}

fn decode_flash_cookie_with_keys<'a>(
    headers: &HeaderMap,
    mut keys: impl Iterator<Item = &'a [u8; 32]>,
) -> Option<FlashPayload> {
    let raw_token = crate::security::extract_cookie_value(headers, FLASH_COOKIE_NAME)?;
    if raw_token.len() > MAX_FLASH_COOKIE_BYTES {
        return None;
    }
    let (b64, sig_hex) = raw_token.split_once('.')?;
    let provided_sig = hex::decode(sig_hex).ok()?;
    let verified = keys.any(|key| {
        compute_mac(key, b64).is_ok_and(|expected_sig| {
            provided_sig.len() == expected_sig.len()
                && bool::from(provided_sig.ct_eq(&expected_sig))
        })
    });
    if !verified {
        return None;
    }

    let json_bytes = URL_SAFE_NO_PAD.decode(b64).ok()?;
    let payload: FlashPayload = serde_json::from_slice(&json_bytes).ok()?;
    if payload.exp < unix_now_secs() {
        return None;
    }
    Some(payload)
}

/// Build a `Set-Cookie` header that immediately expires/clears the flash cookie.
pub fn build_clear_flash_cookie(secure: bool) -> String {
    let mut parts = vec![
        format!("{FLASH_COOKIE_NAME}="),
        "Path=/".to_string(),
        "HttpOnly".to_string(),
        "SameSite=Lax".to_string(),
        "Max-Age=0".to_string(),
    ];
    if secure || syathir_core::is_production_like() {
        parts.push("Secure".to_string());
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{header, HeaderValue};

    #[test]
    fn flash_cookie_round_trip_and_tamper_rejection() {
        let key =
            syathir_core::derive_domain_key("test-app-key-1234567890", KeyDomain::Custom("flash"));
        let mut errors = BTreeMap::new();
        errors.insert("email".into(), vec!["Email is required".into()]);
        let payload = FlashPayload::new()
            .with_message("success", "Saved!")
            .with_errors(errors);

        let set_cookie = encode_flash_cookie(payload.clone(), &key, 60, false).unwrap();
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Lax"));

        let cookie_pair = set_cookie.split(';').next().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(cookie_pair).unwrap());

        let decoded = decode_flash_cookie(&headers, &key).expect("valid flash cookie");
        assert_eq!(decoded.messages.get("success").unwrap(), "Saved!");
        assert_eq!(
            decoded.errors.get("email").unwrap(),
            &vec!["Email is required".to_string()]
        );

        // Tampering with signature must fail
        let tampered = format!("{cookie_pair}ff");
        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(header::COOKIE, HeaderValue::from_str(&tampered).unwrap());
        assert!(decode_flash_cookie(&bad_headers, &key).is_none());

        // Wrong key must fail
        let wrong_key =
            syathir_core::derive_domain_key("other-key-0987654321", KeyDomain::Custom("flash"));
        assert!(decode_flash_cookie(&headers, &wrong_key).is_none());
    }

    #[test]
    fn flash_cookie_rejects_expired_payload() {
        let key =
            syathir_core::derive_domain_key("test-app-key-1234567890", KeyDomain::Custom("flash"));
        let mut payload = FlashPayload::new().with_message("info", "Old");
        payload.exp = 1; // already expired in 1970

        let set_cookie = encode_flash_cookie(payload, &key, 60, false).unwrap();
        let cookie_pair = set_cookie.split(';').next().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(cookie_pair).unwrap());

        assert!(decode_flash_cookie(&headers, &key).is_none());
    }
}
