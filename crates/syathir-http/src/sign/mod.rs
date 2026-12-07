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

    /// Build a [`UrlSigner`] from the `APP_KEY` environment variable.
    ///
    /// Rejects missing or empty keys (fail-closed) so signed URLs are never generated
    /// or verified with an empty secret.
    pub fn from_app_key() -> Result<Self> {
        let key = std::env::var("APP_KEY")
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .ok_or_else(|| {
                SyathirError::Config(
                    "APP_KEY must be set and non-empty to use UrlSigner".into(),
                )
            })?;
        Ok(Self::new(key))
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

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Axum extractor that asserts the request URI was cryptographically signed with [`UrlSigner`].
///
/// Rejects with HTTP 403 Forbidden and RFC 9457 `application/problem+json` if signature is invalid,
/// missing, or expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidSignature;

impl<S: Send + Sync> FromRequestParts<S> for ValidSignature {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let signer = parts
            .extensions
            .get::<UrlSigner>()
            .cloned()
            .or_else(|| UrlSigner::from_app_key().ok());

        let Some(signer) = signer else {
            let body = json!({
                "type": "https://syathir.dev/problems/missing-signer",
                "title": "URL Signer Not Configured",
                "status": 500,
                "detail": "Application key or UrlSigner extension is not available"
            });
            let mut res = (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(body)).into_response();
            res.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("application/problem+json"),
            );
            return Err(res);
        };

        let path_and_query = parts
            .uri
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("");

        match signer.validate(path_and_query) {
            Ok(true) => Ok(ValidSignature),
            Ok(false) => {
                let body = json!({
                    "type": "https://syathir.dev/problems/invalid-signature",
                    "title": "Invalid or Expired Signature",
                    "status": 403,
                    "detail": "The signed URL signature is invalid or has expired."
                });
                let mut res = (StatusCode::FORBIDDEN, axum::Json(body)).into_response();
                res.headers_mut().insert(
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("application/problem+json"),
                );
                Err(res)
            }
            Err(e) => {
                let body = json!({
                    "type": "https://syathir.dev/problems/malformed-signed-url",
                    "title": "Malformed Signed URL",
                    "status": 400,
                    "detail": e.to_string()
                });
                let mut res = (StatusCode::BAD_REQUEST, axum::Json(body)).into_response();
                res.headers_mut().insert(
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("application/problem+json"),
                );
                Err(res)
            }
        }
    }
}

/// Axum middleware that validates incoming request signed URLs.
pub async fn signed_middleware(req: Request, next: Next) -> Response {
    let (mut parts, body) = req.into_parts();
    match ValidSignature::from_request_parts(&mut parts, &()).await {
        Ok(_) => {
            let req = Request::from_parts(parts, body);
            next.run(req).await
        }
        Err(rejection) => rejection,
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

    #[tokio::test]
    async fn test_signed_middleware_and_valid_signature_extractor() {
        use axum::routing::get;
        use axum::Router;
        use tower::ServiceExt;

        let signer = UrlSigner::new("test-key-32-bytes-long-secret");
        let app = Router::new()
            .route(
                "/protected",
                get(|_: ValidSignature| async { "access_granted" }),
            )
            .layer(axum::Extension(signer.clone()));

        // 1. Valid signed link
        let mut params = BTreeMap::new();
        params.insert("action".to_string(), "unsubscribe".to_string());
        let signed_url = signer.sign("/protected", params, 300).unwrap();

        let req = Request::builder()
            .uri(&signed_url)
            .body(axum::body::Body::empty())
            .unwrap();

        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        assert_eq!(body, "access_granted");

        // 2. Tampered query parameter
        let tampered_url = format!("{signed_url}&tampered=true");
        let req_tampered = Request::builder()
            .uri(&tampered_url)
            .body(axum::body::Body::empty())
            .unwrap();

        let res_tampered = app.clone().oneshot(req_tampered).await.unwrap();
        assert_eq!(res_tampered.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            res_tampered.headers().get("content-type").unwrap(),
            "application/problem+json"
        );

        // 3. Unsigned request
        let req_unsigned = Request::builder()
            .uri("/protected")
            .body(axum::body::Body::empty())
            .unwrap();

        let res_unsigned = app.oneshot(req_unsigned).await.unwrap();
        assert_eq!(res_unsigned.status(), StatusCode::BAD_REQUEST);
    }
}
