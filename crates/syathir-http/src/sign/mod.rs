//! Signed URLs — temporary HMAC links.

pub mod webhook;
pub use webhook::{
    WebhookVerifier, DEFAULT_WEBHOOK_TOLERANCE_SECS, HEADER_WEBHOOK_ID, HEADER_WEBHOOK_SIGNATURE,
    HEADER_WEBHOOK_TIMESTAMP,
};

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sha2::Sha256;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

/// Query parameter name carrying the UNIX timestamp expiration for signed URLs.
pub const SIGNED_URL_EXPIRES_PARAM: &str = syathir_core::config::DEFAULT_SIGNED_URL_EXPIRES_PARAM;
/// Query parameter name carrying the HMAC signature for signed URLs.
pub const SIGNED_URL_SIGNATURE_PARAM: &str = syathir_core::config::DEFAULT_SIGNED_URL_SIGNATURE_PARAM;

#[derive(Clone)]
pub struct UrlSigner {
    key: Vec<u8>,
}

impl UrlSigner {
    pub fn new(key: impl AsRef<[u8]>) -> Self {
        Self {
            key: key.as_ref().to_vec(),
        }
    }

    /// Sign `path` with query params; expires after `ttl_secs`.
    /// Returns `path?k=v&expires=...&signature=...`
    pub fn sign(
        &self,
        path: &str,
        params: BTreeMap<String, String>,
        ttl_secs: u64,
    ) -> Result<String> {
        let expires = now_secs()
            .checked_add(ttl_secs)
            .ok_or_else(|| SyathirError::Config("ttl overflow".into()))?;

        let (base_path, mut all) = if let Some((base, inline_query)) = path.split_once('?') {
            let mut merged = decode_query(inline_query)?;
            merged.extend(params);
            (base, merged)
        } else {
            (path, params)
        };

        all.remove(SIGNED_URL_EXPIRES_PARAM);
        all.remove(SIGNED_URL_SIGNATURE_PARAM);
        all.insert(SIGNED_URL_EXPIRES_PARAM.into(), expires.to_string());

        let payload = canonical(base_path, &all);
        let sig = hex::encode(self.mac(&payload)?);
        all.insert(SIGNED_URL_SIGNATURE_PARAM.into(), sig);

        Ok(format!("{base_path}?{}", encode_query(&all)))
    }

    /// Validate a full path+query string previously produced by [`sign`].
    pub fn validate(&self, path_and_query: &str) -> Result<bool> {
        let (path, query) = path_and_query.split_once('?').ok_or_else(|| {
            SyathirError::Validation("Malformed signed URL: missing query string".into())
        })?;
        let mut map = decode_query(query)?;
        let Some(sig) = map.remove(SIGNED_URL_SIGNATURE_PARAM) else {
            return Ok(false);
        };
        let Ok(sig_bytes) = hex::decode(&sig) else {
            return Ok(false);
        };
        let Some(expires) = map.get(SIGNED_URL_EXPIRES_PARAM).and_then(|e| e.parse::<u64>().ok()) else {
            return Ok(false);
        };
        if now_secs() > expires {
            return Ok(false);
        }
        let payload = canonical(path, &map);
        let mut mac = HmacSha256::new_from_slice(&self.key)
            .map_err(|e| SyathirError::Config(e.to_string()))?;
        mac.update(payload.as_bytes());
        Ok(mac.verify_slice(&sig_bytes).is_ok())
    }

    fn mac(&self, payload: &str) -> Result<Vec<u8>> {
        let mut mac = HmacSha256::new_from_slice(&self.key)
            .map_err(|e| SyathirError::Config(e.to_string()))?;
        mac.update(payload.as_bytes());
        Ok(mac.finalize().into_bytes().to_vec())
    }
}

fn canonical(path: &str, params: &BTreeMap<String, String>) -> String {
    format!("{path}?{}", encode_query(params))
}

fn encode_query(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn decode_query(query: &str) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').ok_or_else(|| {
            SyathirError::Validation(format!("Malformed query parameter '{part}': missing '='"))
        })?;
        let decoded_k = urlencoding::decode(k)
            .map_err(|e| {
                SyathirError::Validation(format!("Invalid URL encoding for key '{k}': {e}"))
            })?
            .into_owned();
        let decoded_v = urlencoding::decode(v)
            .map_err(|e| {
                SyathirError::Validation(format!("Invalid URL encoding for value '{v}': {e}"))
            })?
            .into_owned();
        if map.insert(decoded_k.clone(), decoded_v).is_some() {
            return Err(SyathirError::Validation(format!(
                "Duplicate query parameter key '{decoded_k}' is not allowed in signed URLs"
            )));
        }
    }
    Ok(map)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_signed_url() {
        let signer = UrlSigner::new("secret-key");
        let mut params = BTreeMap::new();
        params.insert("user".into(), "7".into());
        let url = signer.sign("/download", params, 60).unwrap();
        assert!(signer.validate(&url).unwrap());
    }

    #[test]
    fn rejects_tamper() {
        let signer = UrlSigner::new("secret-key");
        let url = signer
            .sign("/download", BTreeMap::new(), 60)
            .unwrap()
            .replace("download", "other");
        assert!(!signer.validate(&url).unwrap());
    }

    #[test]
    fn rejects_malformed_url() {
        let signer = UrlSigner::new("secret-key");
        assert!(signer.validate("/download-no-query").is_err());
        assert!(signer
            .validate("/download?bad_param_without_equal")
            .is_err());
    }

    #[test]
    fn rejects_duplicate_query_params_hpp() {
        let signer = UrlSigner::new("secret-key");
        let mut params = BTreeMap::new();
        params.insert("user".into(), "999".into());
        let signed = signer.sign("/download", params, 60).unwrap();
        // Prepend user=1 before the signed query parameters (HTTP Parameter Pollution attempt)
        let polluted = signed.replacen("/download?", "/download?user=1&", 1);
        assert!(signer.validate(&polluted).is_err());
    }

    #[test]
    fn sign_path_with_inline_query_and_reserved_params() {
        let signer = UrlSigner::new("secret-key");
        let mut params = BTreeMap::new();
        params.insert("signature".into(), "stale_sig".into());
        params.insert("expires".into(), "0".into());

        let signed = signer.sign("/download?file=report.pdf&mode=inline", params, 60).unwrap();
        assert_eq!(signed.matches('?').count(), 1);
        assert!(signer.validate(&signed).unwrap());
    }
}
