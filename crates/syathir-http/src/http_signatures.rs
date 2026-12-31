use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

pub const HEADER_SIGNATURE_INPUT: &str = "signature-input";
pub const HEADER_SIGNATURE: &str = "signature";

pub const DEFAULT_SIGNATURE_TOLERANCE_SECS: u64 = 300;

const BASIC_COVERED_COMPONENTS: &str = "(\"@method\" \"@path\" \"@authority\")";
const FULL_COVERED_COMPONENTS: &str =
    "(\"@method\" \"@path\" \"@query\" \"@authority\" \"content-digest\")";

/// Bounded in-memory replay guard tracking seen RFC 9421 signatures until expiry.
#[derive(Clone, Debug)]
pub struct SignatureReplayGuard {
    seen: Arc<Mutex<HashMap<String, u64>>>,
    max_entries: usize,
}

impl Default for SignatureReplayGuard {
    fn default() -> Self {
        Self::new(10_000)
    }
}

impl SignatureReplayGuard {
    pub fn new(max_entries: usize) -> Self {
        Self {
            seen: Arc::new(Mutex::new(HashMap::new())),
            max_entries: max_entries.max(64),
        }
    }

    /// Returns `true` if the signature key has not been seen (and records it until `expires_at_unix`),
    /// or `false` if it was already recorded and has not yet expired.
    pub fn check_and_record(
        &self,
        signature_key: &str,
        now_unix: u64,
        expires_at_unix: u64,
    ) -> bool {
        let mut guard = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= self.max_entries {
            guard.retain(|_, &mut exp| exp >= now_unix);
        }
        if let Some(&existing_exp) = guard.get(signature_key) {
            if existing_exp >= now_unix {
                return false;
            }
        }
        if guard.len() >= self.max_entries {
            // Fail closed rather than evicting unexpired replay entries under load.
            return false;
        }
        guard.insert(signature_key.to_string(), expires_at_unix);
        true
    }
}

/// `HttpMessageSigner` type for http signatures.
pub struct HttpMessageSigner;

impl HttpMessageSigner {
    pub fn sign(
        key_id: &str,
        secret: &[u8],
        label: &str,
        method: &str,
        path: &str,
        authority: &str,
    ) -> Result<(String, String)> {
        if secret.is_empty() {
            return Err(SyathirError::Validation(
                "HTTP signature HMAC secret must not be empty".into(),
            ));
        }
        if label.is_empty()
            || !label.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
            })
        {
            return Err(SyathirError::Validation(
                "Invalid RFC 9421 signature label".into(),
            ));
        }
        if key_id.is_empty()
            || key_id
                .bytes()
                .any(|b| matches!(b, b'"' | b'\\' | b';' | b'\r' | b'\n') || b < 0x20 || b == 0x7F)
        {
            return Err(SyathirError::Validation(
                "Invalid RFC 9421 keyid parameter".into(),
            ));
        }

        if [method, path, authority]
            .iter()
            .any(|v| v.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0))
        {
            return Err(SyathirError::Validation(
                "HTTP signature components must not contain CR/LF or NUL bytes".into(),
            ));
        }

        let created = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let sig_params =
            format!("(\"@method\" \"@path\" \"@authority\");created={created};keyid=\"{key_id}\"");

        let base_string = format!(
            "\"@method\": {}\n\"@path\": {}\n\"@authority\": {}\n\"@signature-params\": {}",
            method.to_uppercase(),
            path,
            authority.to_lowercase(),
            sig_params
        );

        let mut mac = HmacSha256::new_from_slice(secret)
            .map_err(|e| SyathirError::Validation(format!("Invalid HMAC key: {e}")))?;
        mac.update(base_string.as_bytes());
        let sig_bytes = mac.finalize().into_bytes();
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig_bytes);

        let signature_val = format!("{label}=:{sig_b64}:");
        let input_val = format!("{label}={sig_params}");

        Ok((input_val, signature_val))
    }
}

struct HmacVerifyParams<'a> {
    secret: &'a [u8],
    label: &'a str,
    expected_components: &'a str,
    signature_input_hdr: &'a str,
    signature_hdr: &'a str,
    tolerance_secs: u64,
    replay_guard: Option<&'a SignatureReplayGuard>,
}

fn verify_hmac_signature(
    params: HmacVerifyParams<'_>,
    build_base_string: impl FnOnce(&str) -> String,
) -> Result<bool> {
    let HmacVerifyParams {
        secret,
        label,
        expected_components,
        signature_input_hdr,
        signature_hdr,
        tolerance_secs,
        replay_guard,
    } = params;
    if secret.is_empty() {
        return Err(SyathirError::Validation(
            "HTTP signature HMAC secret must not be empty".into(),
        ));
    }
    let prefix = format!("{label}=");
    let Some(sig_params) = signature_input_hdr.strip_prefix(&prefix) else {
        return Ok(false);
    };

    let Some(params_rest) = sig_params.strip_prefix(expected_components) else {
        return Err(SyathirError::Validation(format!(
            "Invalid or mismatched RFC 9421 covered components; expected {expected_components}"
        )));
    };
    if !params_rest.starts_with(';') {
        return Err(SyathirError::Validation(
            "Invalid RFC 9421 signature-input parameter delimiter".to_string(),
        ));
    }

    let created_str = params_rest
        .split(';')
        .skip(1)
        .map(str::trim)
        .find_map(|part| part.strip_prefix("created="))
        .ok_or_else(|| {
            SyathirError::Validation("Missing created parameter in signature-input".to_string())
        })?;

    let created: u64 = created_str.parse().map_err(|_| {
        SyathirError::Validation("Invalid created timestamp in signature-input".to_string())
    })?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if now.abs_diff(created) > tolerance_secs {
        return Err(SyathirError::Validation(format!(
            "Signature created timestamp expired (created: {created}, now: {now}, tolerance: {tolerance_secs}s)"
        )));
    }

    let mut expires_opt: Option<u64> = None;
    if let Some(exp_str) = params_rest
        .split(';')
        .skip(1)
        .map(str::trim)
        .find_map(|part| part.strip_prefix("expires="))
    {
        let expires: u64 = exp_str.parse().map_err(|_| {
            SyathirError::Validation("Invalid expires timestamp in signature-input".to_string())
        })?;
        if expires < created {
            return Err(SyathirError::Validation(format!(
                "Signature expires timestamp precedes created (expires: {expires}, created: {created})"
            )));
        }
        if now > expires {
            return Err(SyathirError::Validation(format!(
                "Signature expired (expires: {expires}, now: {now})"
            )));
        }
        expires_opt = Some(expires);
    }

    let Some(sig_entry) = signature_hdr.strip_prefix(&prefix) else {
        return Ok(false);
    };
    let Some(trimmed_sig) = sig_entry
        .trim()
        .strip_prefix(':')
        .and_then(|s| s.strip_suffix(':'))
    else {
        return Err(SyathirError::Validation(
            "Invalid RFC 9421 byte-sequence delimiter in signature header".to_string(),
        ));
    };
    let expected_bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed_sig)
        .map_err(|_| SyathirError::Validation("Invalid base64 in signature header".to_string()))?;

    let base_string = build_base_string(sig_params);
    let mut mac = HmacSha256::new_from_slice(secret)
        .map_err(|e| SyathirError::Validation(format!("Invalid HMAC key: {e}")))?;
    mac.update(base_string.as_bytes());
    let computed = mac.finalize().into_bytes();

    let is_valid = bool::from(expected_bytes.as_slice().ct_eq(computed.as_slice()));
    if is_valid {
        if let Some(guard) = replay_guard {
            let mut hasher = Sha256::new();
            hasher.update(label.as_bytes());
            hasher.update(b"\0");
            hasher.update(sig_params.as_bytes());
            hasher.update(b"\0");
            hasher.update(trimmed_sig.as_bytes());
            let replay_key = hex::encode(hasher.finalize());
            let max_replay_until = created.saturating_add(tolerance_secs);
            let replay_until =
                expires_opt.map_or(max_replay_until, |exp| exp.min(max_replay_until));
            if !guard.check_and_record(&replay_key, now, replay_until) {
                return Err(SyathirError::Validation(
                    "Replayed HTTP signature rejected".to_string(),
                ));
            }
        }
    }

    Ok(is_valid)
}

impl HttpMessageSigner {
    #[allow(clippy::too_many_arguments)]
    pub fn verify(
        secret: &[u8],
        label: &str,
        method: &str,
        path: &str,
        authority: &str,
        signature_input_hdr: &str,
        signature_hdr: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
        Self::verify_with_replay_guard(
            secret,
            label,
            method,
            path,
            authority,
            signature_input_hdr,
            signature_hdr,
            tolerance_secs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn verify_with_replay_guard(
        secret: &[u8],
        label: &str,
        method: &str,
        path: &str,
        authority: &str,
        signature_input_hdr: &str,
        signature_hdr: &str,
        tolerance_secs: u64,
        replay_guard: Option<&SignatureReplayGuard>,
    ) -> Result<bool> {
        verify_hmac_signature(
            HmacVerifyParams {
                secret,
                label,
                expected_components: BASIC_COVERED_COMPONENTS,
                signature_input_hdr,
                signature_hdr,
                tolerance_secs,
                replay_guard,
            },
            |sig_params| {
                format!(
                    "\"@method\": {}\n\"@path\": {}\n\"@authority\": {}\n\"@signature-params\": {}",
                    method.to_uppercase(),
                    path,
                    authority.to_lowercase(),
                    sig_params
                )
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sign_full(
        key_id: &str,
        secret: &[u8],
        label: &str,
        method: &str,
        path: &str,
        query: &str,
        authority: &str,
        body: &[u8],
        ttl_secs: u64,
    ) -> Result<(String, String, String)> {
        if secret.is_empty() {
            return Err(SyathirError::Validation(
                "HTTP signature HMAC secret must not be empty".into(),
            ));
        }
        if label.is_empty()
            || !label.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
            })
        {
            return Err(SyathirError::Validation(
                "Invalid RFC 9421 signature label".into(),
            ));
        }
        if key_id.is_empty()
            || key_id
                .bytes()
                .any(|b| matches!(b, b'"' | b'\\' | b';' | b'\r' | b'\n') || b < 0x20 || b == 0x7F)
        {
            return Err(SyathirError::Validation(
                "Invalid RFC 9421 keyid parameter".into(),
            ));
        }

        if [method, path, authority]
            .iter()
            .any(|v| v.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0))
        {
            return Err(SyathirError::Validation(
                "HTTP signature components must not contain CR/LF or NUL bytes".into(),
            ));
        }

        let created = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let expires = created.saturating_add(ttl_secs);
        let body_digest_b64 =
            base64::engine::general_purpose::STANDARD.encode(Sha256::digest(body));
        let content_digest = format!("sha-256=:{body_digest_b64}:");

        let sig_params = format!(
            "(\"@method\" \"@path\" \"@query\" \"@authority\" \"content-digest\");created={created};expires={expires};keyid=\"{key_id}\""
        );

        let normalized_query = if query.is_empty() {
            "?".to_string()
        } else if query.starts_with('?') {
            query.to_string()
        } else {
            format!("?{query}")
        };

        let base_string = format!(
            "\"@method\": {}\n\"@path\": {}\n\"@query\": {}\n\"@authority\": {}\n\"content-digest\": {}\n\"@signature-params\": {}",
            method.to_uppercase(),
            path,
            normalized_query,
            authority.to_lowercase(),
            content_digest,
            sig_params
        );

        let mut mac = HmacSha256::new_from_slice(secret)
            .map_err(|e| SyathirError::Validation(format!("Invalid HMAC key: {e}")))?;
        mac.update(base_string.as_bytes());
        let sig_bytes = mac.finalize().into_bytes();
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig_bytes);

        Ok((
            format!("{label}={sig_params}"),
            format!("{label}=:{sig_b64}:"),
            content_digest,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn verify_full(
        secret: &[u8],
        label: &str,
        method: &str,
        path: &str,
        query: &str,
        authority: &str,
        body: &[u8],
        signature_input_hdr: &str,
        signature_hdr: &str,
        tolerance_secs: u64,
    ) -> Result<bool> {
        Self::verify_full_with_replay_guard(
            secret,
            label,
            method,
            path,
            query,
            authority,
            body,
            signature_input_hdr,
            signature_hdr,
            tolerance_secs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn verify_full_with_replay_guard(
        secret: &[u8],
        label: &str,
        method: &str,
        path: &str,
        query: &str,
        authority: &str,
        body: &[u8],
        signature_input_hdr: &str,
        signature_hdr: &str,
        tolerance_secs: u64,
        replay_guard: Option<&SignatureReplayGuard>,
    ) -> Result<bool> {
        let body_digest_b64 =
            base64::engine::general_purpose::STANDARD.encode(Sha256::digest(body));
        let content_digest = format!("sha-256=:{body_digest_b64}:");
        let normalized_query = if query.is_empty() {
            "?".to_string()
        } else if query.starts_with('?') {
            query.to_string()
        } else {
            format!("?{query}")
        };
        verify_hmac_signature(
            HmacVerifyParams {
                secret,
                label,
                expected_components: FULL_COVERED_COMPONENTS,
                signature_input_hdr,
                signature_hdr,
                tolerance_secs,
                replay_guard,
            },
            |sig_params| {
                format!(
                    "\"@method\": {}\n\"@path\": {}\n\"@query\": {}\n\"@authority\": {}\n\"content-digest\": {}\n\"@signature-params\": {}",
                    method.to_uppercase(),
                    path,
                    normalized_query,
                    authority.to_lowercase(),
                    content_digest,
                    sig_params
                )
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rfc9421_sign_and_verify_roundtrip() {
        let secret = b"my_super_secret_signing_key_123";
        let key_id = "test-key-2026";
        let label = "sig1";
        let method = "POST";
        let path = "/api/v1/transfers";
        let authority = "bank.example.com";

        let (sig_input, signature) =
            HttpMessageSigner::sign(key_id, secret, label, method, path, authority).unwrap();

        assert!(sig_input.starts_with("sig1=(\"@method\" \"@path\" \"@authority\");created="));
        assert!(signature.starts_with("sig1=:"));

        let ok = HttpMessageSigner::verify(
            secret, label, method, path, authority, &sig_input, &signature, 300,
        )
        .unwrap();
        assert!(ok);

        let tampered = HttpMessageSigner::verify(
            secret,
            label,
            method,
            "/api/v1/transfers_tampered",
            authority,
            &sig_input,
            &signature,
            300,
        )
        .unwrap();
        assert!(!tampered);
    }

    #[test]
    fn test_rfc9421_rejects_empty_secret() {
        assert!(HttpMessageSigner::sign("k1", b"", "sig1", "GET", "/a", "ex.com").is_err());
        assert!(HttpMessageSigner::sign_full(
            "k1", b"", "sig1", "GET", "/a", "", "ex.com", b"", 60
        )
        .is_err());
        assert!(
            HttpMessageSigner::verify(b"", "sig1", "GET", "/a", "ex.com", "", "", 300).is_err()
        );
        assert!(HttpMessageSigner::verify_full(
            b"", "sig1", "GET", "/a", "", "ex.com", b"", "", "", 300
        )
        .is_err());
    }

    #[test]
    fn test_rfc9421_enforces_expires_components_and_replay_guard() {
        let secret = b"super_secret_hmac_key_for_tests";
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // 1. Expired `expires` parameter is rejected even when `created` is within tolerance.
        let created = now.saturating_sub(10);
        let expired = now.saturating_sub(1);
        let expired_input = format!(
            "sig1=(\"@method\" \"@path\" \"@authority\");created={created};expires={expired};keyid=\"k1\""
        );
        let res = HttpMessageSigner::verify(
            secret,
            "sig1",
            "GET",
            "/test",
            "ex.com",
            &expired_input,
            "sig1=:AAAA:",
            300,
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("expired"));

        // 2. Mismatched covered components prefix is rejected.
        let bad_components_input = format!("sig1=(\"@method\");created={now};keyid=\"k1\"");
        let res = HttpMessageSigner::verify(
            secret,
            "sig1",
            "GET",
            "/test",
            "ex.com",
            &bad_components_input,
            "sig1=:AAAA:",
            300,
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("covered components"));

        // 3. Replay guard allows first valid verification and rejects replay.
        let guard = SignatureReplayGuard::new(128);
        let (sig_input, sig, _) = HttpMessageSigner::sign_full(
            "k1",
            secret,
            "sig1",
            "POST",
            "/orders",
            "a=1",
            "api.example.com",
            b"{\"amount\":100}",
            60,
        )
        .unwrap();

        let first = HttpMessageSigner::verify_full_with_replay_guard(
            secret,
            "sig1",
            "POST",
            "/orders",
            "a=1",
            "api.example.com",
            b"{\"amount\":100}",
            &sig_input,
            &sig,
            300,
            Some(&guard),
        )
        .unwrap();
        assert!(first);

        let replay = HttpMessageSigner::verify_full_with_replay_guard(
            secret,
            "sig1",
            "POST",
            "/orders",
            "a=1",
            "api.example.com",
            b"{\"amount\":100}",
            &sig_input,
            &sig,
            300,
            Some(&guard),
        );
        assert!(replay.is_err());
        assert!(replay.unwrap_err().to_string().contains("Replayed"));
    }
}
