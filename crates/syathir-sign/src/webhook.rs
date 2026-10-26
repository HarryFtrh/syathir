//! Webhook signature verification helpers for payment gateways and third-party webhooks.
//!
//! Provides constant-time HMAC-SHA256 signature verification with replay attack
//! mitigation (timestamp tolerance) for Stripe, GitHub, Midtrans, and generic webhooks.

use std::time::{SystemTime, UNIX_EPOCH};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256, Sha512};
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

/// Default timestamp tolerance (300 seconds / 5 minutes) to protect against replay attacks.
pub const DEFAULT_WEBHOOK_TOLERANCE_SECS: u64 = 300;

/// Webhook signature verification utility.
pub struct WebhookVerifier;

impl WebhookVerifier {
    /// Verify a generic raw HMAC-SHA256 signature against payload bytes using constant-time comparison.
    pub fn verify_hmac_sha256(secret: &[u8], payload: &[u8], signature_hex: &str) -> bool {
        let Ok(sig_bytes) = hex::decode(signature_hex.trim()) else {
            return false;
        };
        let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
            return false;
        };
        mac.update(payload);
        mac.verify_slice(&sig_bytes).is_ok()
    }

    /// Verify payload with explicit timestamp tolerance to prevent replay attacks.
    ///
    /// Computes HMAC over `<timestamp>.<payload>` (standard convention).
    pub fn verify_timestamped_hmac(
        secret: &[u8],
        payload: &[u8],
        timestamp: u64,
        signature_hex: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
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

        Ok(Self::verify_hmac_sha256(secret, &signed_data, signature_hex))
    }

    /// Verify a Stripe webhook signature header (`Stripe-Signature`).
    ///
    /// Stripe format: `t=1492774577,v1=5257a869e7ecebeda32affa62cdca3fa51cad7e77a0e56ff536d0ce8e108d8bd`
    pub fn verify_stripe(
        secret: &str,
        payload: &[u8],
        sig_header: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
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

    /// Verify a GitHub webhook signature header (`X-Hub-Signature-256`).
    ///
    /// GitHub format: `sha256=d57c68d10b93d85d5028161443ec91f60c46fb2629c5a4224034857433ad44ac`
    pub fn verify_github(secret: &str, payload: &[u8], sig_header: &str) -> bool {
        let clean_sig = sig_header.trim();
        let Some(sig_hex) = clean_sig.strip_prefix("sha256=") else {
            return false;
        };

        Self::verify_hmac_sha256(secret.as_bytes(), payload, sig_hex)
    }

    /// Verify a Midtrans payment notification `signature_key` (`SHA512(order_id + status_code + gross_amount + server_key)`).
    /// Uses constant-time byte comparison.
    pub fn verify_midtrans(
        server_key: &str,
        order_id: &str,
        status_code: &str,
        gross_amount: &str,
        signature_key_hex: &str,
    ) -> bool {
        use subtle::ConstantTimeEq;
        let Ok(sig_bytes) = hex::decode(signature_key_hex.trim()) else {
            return false;
        };
        let mut hasher = Sha512::new();
        hasher.update(order_id.as_bytes());
        hasher.update(status_code.as_bytes());
        hasher.update(gross_amount.as_bytes());
        hasher.update(server_key.as_bytes());
        let expected = hasher.finalize();

        bool::from(sig_bytes.as_slice().ct_eq(expected.as_slice()))
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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

        assert!(WebhookVerifier::verify_hmac_sha256(secret, payload, &valid_hex));
        assert!(!WebhookVerifier::verify_hmac_sha256(secret, payload, "invalid_hex"));
        assert!(!WebhookVerifier::verify_hmac_sha256(secret, b"altered payload", &valid_hex));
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
        assert!(!WebhookVerifier::verify_github(secret, payload, "sha256=wrong"));
        // Rejects raw hex without sha256= prefix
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

        // Reject duplicate t= timestamps
        let dup_header = format!("t=1,t={now},v1={sig_hex}");
        assert!(WebhookVerifier::verify_stripe(secret, payload, &dup_header, 300).is_err());

        // Test expired timestamp (> 300s)
        let old_ts = now - 500;
        let old_header = format!("t={old_ts},v1={sig_hex}");
        assert!(WebhookVerifier::verify_stripe(secret, payload, &old_header, 300).is_err());
    }

    #[test]
    fn test_midtrans_webhook_verification() {
        let server_key = "SB-Mid-server-xyz123";
        let order_id = "ORD-2026-0001";
        let status_code = "200";
        let gross_amount = "150000.00";

        let mut hasher = Sha512::new();
        hasher.update(format!("{order_id}{status_code}{gross_amount}{server_key}").as_bytes());
        let valid_sig = hex::encode(hasher.finalize());

        assert!(WebhookVerifier::verify_midtrans(
            server_key,
            order_id,
            status_code,
            gross_amount,
            &valid_sig
        ));
        assert!(!WebhookVerifier::verify_midtrans(
            server_key,
            order_id,
            status_code,
            "999999.00",
            &valid_sig
        ));
    }
}
