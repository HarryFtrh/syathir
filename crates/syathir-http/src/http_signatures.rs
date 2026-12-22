use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

pub const HEADER_SIGNATURE_INPUT: &str = "signature-input";
pub const HEADER_SIGNATURE: &str = "signature";

pub const DEFAULT_SIGNATURE_TOLERANCE_SECS: u64 = 300;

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

fn verify_hmac_signature(
    secret: &[u8],
    label: &str,
    signature_input_hdr: &str,
    signature_hdr: &str,
    tolerance_secs: u64,
    build_base_string: impl FnOnce(&str) -> String,
) -> Result<bool> {
    if secret.is_empty() {
        return Err(SyathirError::Validation(
            "HTTP signature HMAC secret must not be empty".into(),
        ));
    }
    let prefix = format!("{label}=");
    let Some(sig_params) = signature_input_hdr.strip_prefix(&prefix) else {
        return Ok(false);
    };

    let created_str = sig_params
        .split(';')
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

    if let Some(exp_str) = sig_params
        .split(';')
        .find_map(|part| part.strip_prefix("expires="))
    {
        let expires: u64 = exp_str.parse().map_err(|_| {
            SyathirError::Validation("Invalid expires timestamp in signature-input".to_string())
        })?;
        if now > expires {
            return Err(SyathirError::Validation(format!(
                "Signature expired (expires: {expires}, now: {now})"
            )));
        }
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

    Ok(bool::from(
        expected_bytes.as_slice().ct_eq(computed.as_slice()),
    ))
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
        verify_hmac_signature(
            secret,
            label,
            signature_input_hdr,
            signature_hdr,
            tolerance_secs,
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
        use sha2::Digest;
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
        use sha2::Digest;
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
            secret,
            label,
            signature_input_hdr,
            signature_hdr,
            tolerance_secs,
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
}
