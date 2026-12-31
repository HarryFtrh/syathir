pub mod webhook;
pub use webhook::{
    verify_standard_webhook_middleware, StandardWebhookConfig, WebhookReplayGuard, WebhookVerifier,
    DEFAULT_WEBHOOK_MAX_BODY_BYTES, DEFAULT_WEBHOOK_REPLAY_MAX_ENTRIES,
    DEFAULT_WEBHOOK_TOLERANCE_SECS, HEADER_WEBHOOK_ID, HEADER_WEBHOOK_SIGNATURE,
    HEADER_WEBHOOK_TIMESTAMP,
};

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

pub const SIGNED_URL_EXPIRES_PARAM: &str = syathir_core::config::DEFAULT_SIGNED_URL_EXPIRES_PARAM;

pub const SIGNED_URL_SIGNATURE_PARAM: &str =
    syathir_core::config::DEFAULT_SIGNED_URL_SIGNATURE_PARAM;

pub const MIN_SIGNING_KEY_BYTES: usize = 16;

/// `UrlSigner` type for sign.
#[derive(Clone)]
pub struct UrlSigner {
    key: Vec<u8>,
    previous_keys: Vec<Vec<u8>>,
}

impl UrlSigner {
    pub fn try_new(key: impl AsRef<[u8]>) -> Result<Self> {
        let bytes = key.as_ref();
        if bytes.len() < MIN_SIGNING_KEY_BYTES {
            return Err(SyathirError::Config(format!(
                "UrlSigner key must be at least {MIN_SIGNING_KEY_BYTES} bytes"
            )));
        }
        Ok(Self {
            key: bytes.to_vec(),
            previous_keys: Vec::new(),
        })
    }

    pub fn new(key: impl AsRef<[u8]>) -> Self {
        Self::try_new(key).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Registers a rotated or legacy key accepted during signature validation.
    pub fn with_previous_key(mut self, key: impl AsRef<[u8]>) -> Self {
        let bytes = key.as_ref();
        if bytes.len() >= MIN_SIGNING_KEY_BYTES {
            self.previous_keys.push(bytes.to_vec());
        }
        self
    }

    pub fn from_app_key() -> Result<Self> {
        let ring = syathir_core::DomainKeyRing::resolve_required(syathir_core::KeyDomain::Sign)?;
        let mut signer = Self::try_new(ring.primary_bytes())?;
        for prev in ring.all_keys().skip(1) {
            signer = signer.with_previous_key(prev);
        }
        for legacy_raw in ring.legacy_raw_secrets() {
            signer = signer.with_previous_key(legacy_raw.as_bytes());
        }
        Ok(signer)
    }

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

    pub fn validate(&self, path_and_query: &str) -> Result<bool> {
        self.ensure_valid_key()?;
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
        let Some(expires) = map
            .get(SIGNED_URL_EXPIRES_PARAM)
            .and_then(|e| e.parse::<u64>().ok())
        else {
            return Ok(false);
        };
        if now_secs() > expires {
            return Ok(false);
        }
        let payload = canonical(path, &map);
        for candidate in std::iter::once(&self.key).chain(self.previous_keys.iter()) {
            if candidate.len() < MIN_SIGNING_KEY_BYTES {
                continue;
            }
            let mut mac = HmacSha256::new_from_slice(candidate)
                .map_err(|e| SyathirError::Config(e.to_string()))?;
            mac.update(payload.as_bytes());
            if mac.verify_slice(&sig_bytes).is_ok() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Signs a URL (including scheme/host/path/query) bound to a specific HTTP `method`.
    pub fn sign_for_method(&self, method: &str, url: &str, expires_in: Duration) -> Result<String> {
        let method_upper = method.trim().to_ascii_uppercase();
        if method_upper.is_empty() {
            return Err(SyathirError::Validation(
                "HTTP method must not be empty".into(),
            ));
        }
        let expires = now_secs()
            .checked_add(expires_in.as_secs())
            .ok_or_else(|| SyathirError::Config("ttl overflow".into()))?;

        let (base_url, mut all) = if let Some((base, inline_query)) = url.split_once('?') {
            (base, decode_query(inline_query)?)
        } else {
            (url, BTreeMap::new())
        };

        all.remove(SIGNED_URL_EXPIRES_PARAM);
        all.remove(SIGNED_URL_SIGNATURE_PARAM);
        all.insert(SIGNED_URL_EXPIRES_PARAM.into(), expires.to_string());

        let payload = format!("{method_upper}\n{}", canonical(base_url, &all));
        let sig = hex::encode(self.mac(&payload)?);
        all.insert(SIGNED_URL_SIGNATURE_PARAM.into(), sig);

        Ok(format!("{base_url}?{}", encode_query(&all)))
    }

    /// Verifies a URL signed with [`Self::sign_for_method`], enforcing both HTTP method
    /// and full URL (scheme/host/path/query) binding as well as expiration.
    pub fn verify_for_method(&self, method: &str, url: &str) -> Result<()> {
        self.ensure_valid_key()?;
        let method_upper = method.trim().to_ascii_uppercase();
        if method_upper.is_empty() {
            return Err(SyathirError::Validation(
                "HTTP method must not be empty".into(),
            ));
        }
        let (base_url, query) = url.split_once('?').ok_or_else(|| {
            SyathirError::Validation("Malformed signed URL: missing query string".into())
        })?;
        let mut map = decode_query(query)?;
        let Some(sig) = map.remove(SIGNED_URL_SIGNATURE_PARAM) else {
            return Err(SyathirError::Forbidden);
        };
        let Ok(sig_bytes) = hex::decode(&sig) else {
            return Err(SyathirError::Forbidden);
        };
        let Some(expires) = map
            .get(SIGNED_URL_EXPIRES_PARAM)
            .and_then(|e| e.parse::<u64>().ok())
        else {
            return Err(SyathirError::Forbidden);
        };
        if now_secs() > expires {
            return Err(SyathirError::Forbidden);
        }
        let payload = format!("{method_upper}\n{}", canonical(base_url, &map));
        for candidate in std::iter::once(&self.key).chain(self.previous_keys.iter()) {
            if candidate.len() < MIN_SIGNING_KEY_BYTES {
                continue;
            }
            let mut mac = HmacSha256::new_from_slice(candidate)
                .map_err(|e| SyathirError::Config(e.to_string()))?;
            mac.update(payload.as_bytes());
            if mac.verify_slice(&sig_bytes).is_ok() {
                return Ok(());
            }
        }
        Err(SyathirError::Forbidden)
    }

    fn ensure_valid_key(&self) -> Result<()> {
        if self.key.len() < MIN_SIGNING_KEY_BYTES {
            return Err(SyathirError::Config(format!(
                "UrlSigner key must be at least {MIN_SIGNING_KEY_BYTES} bytes"
            )));
        }
        Ok(())
    }

    fn mac(&self, payload: &str) -> Result<Vec<u8>> {
        self.ensure_valid_key()?;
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

fn signature_problem_response(
    status: StatusCode,
    slug: &str,
    title: &str,
    detail: &str,
) -> Response {
    let body = json!({
        "type": syathir_core::problem_type_uri(slug),
        "title": title,
        "status": status.as_u16(),
        "detail": detail
    });
    let mut res = (status, axum::Json(body)).into_response();
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/problem+json"),
    );
    res
}

fn is_valid_host_header(host: &str) -> bool {
    !host.is_empty()
        && !host
            .bytes()
            .any(|b| matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@') || b <= 0x20 || b == 0x7F)
}

/// Optional request extension specifying the canonical scheme (`"http"` or `"https"`)
/// for direct TLS termination or custom listeners when reconstructing signed URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestScheme(pub String);

fn build_request_url(parts: &Parts) -> std::result::Result<String, &'static str> {
    let path_and_query = parts
        .uri
        .path_and_query()
        .map_or("", axum::http::uri::PathAndQuery::as_str);
    if let (Some(scheme), Some(authority)) = (parts.uri.scheme_str(), parts.uri.authority()) {
        if authority.as_str().contains('@') {
            return Err("Invalid authority in request URI");
        }
        return Ok(format!(
            "{}://{}{}",
            scheme.to_ascii_lowercase(),
            authority.as_str(),
            path_and_query
        ));
    }
    if let Some(raw_host) = parts.headers.get(axum::http::header::HOST) {
        let host = raw_host.to_str().map_err(|_| "Invalid Host header")?.trim();
        if !is_valid_host_header(host) {
            return Err("Invalid Host header");
        }
        let peer_is_trusted = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .is_some_and(|ci| {
                if let Some(state) = parts
                    .extensions
                    .get::<std::sync::Arc<syathir_core::AppState>>()
                {
                    syathir_core::proxy::is_trusted_proxy(
                        &ci.0.ip(),
                        &state.app_config.server.trusted_proxies,
                    )
                } else {
                    let trusted = syathir_core::config::parse_trusted_proxies_from_env();
                    syathir_core::proxy::is_trusted_proxy(&ci.0.ip(), &trusted)
                }
            });
        let scheme = parts
            .uri
            .scheme_str()
            .map(str::to_ascii_lowercase)
            .or_else(|| {
                parts
                    .extensions
                    .get::<RequestScheme>()
                    .map(|rs| rs.0.trim().to_ascii_lowercase())
                    .filter(|s| s == "http" || s == "https")
            })
            .or_else(|| {
                if !peer_is_trusted {
                    return None;
                }
                let mut xfp_iter = parts.headers.get_all("x-forwarded-proto").iter();
                match (xfp_iter.next(), xfp_iter.next()) {
                    (Some(v), None) => v
                        .to_str()
                        .ok()
                        .and_then(|p| p.split(',').map(str::trim).rfind(|s| !s.is_empty()))
                        .map(str::to_ascii_lowercase),
                    _ => None,
                }
                .filter(|s| s == "http" || s == "https")
            })
            .unwrap_or_else(|| "http".to_string());
        return Ok(format!("{scheme}://{host}{path_and_query}"));
    }
    Ok(path_and_query.to_string())
}

/// `ValidSignature` type for sign.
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
            return Err(signature_problem_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "missing-signer",
                "URL Signer Not Configured",
                "Application key or UrlSigner extension is not available",
            ));
        };

        let request_url = match build_request_url(parts) {
            Ok(url) => url,
            Err(detail) => {
                return Err(signature_problem_response(
                    StatusCode::BAD_REQUEST,
                    "malformed-signed-url",
                    "Malformed Signed URL",
                    detail,
                ));
            }
        };

        match signer.verify_for_method(parts.method.as_str(), &request_url) {
            Ok(()) => Ok(Self),
            Err(SyathirError::Forbidden) => Err(signature_problem_response(
                StatusCode::FORBIDDEN,
                "invalid-signature",
                "Invalid or Expired Signature",
                "The signed URL signature is invalid or has expired.",
            )),
            Err(SyathirError::Config(_)) => Err(signature_problem_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "missing-signer",
                "URL Signer Not Configured",
                "URL signer key configuration is invalid",
            )),
            Err(e) => Err(signature_problem_response(
                StatusCode::BAD_REQUEST,
                "malformed-signed-url",
                "Malformed Signed URL",
                &e.to_string(),
            )),
        }
    }
}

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
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_signed_url() {
        let signer = UrlSigner::new("secret-key-16bytes");
        let mut params = BTreeMap::new();
        params.insert("user".into(), "7".into());
        let url = signer.sign("/download", params, 60).unwrap();
        assert!(signer.validate(&url).unwrap());

        let rotated =
            UrlSigner::new("rotated-new-secret-key").with_previous_key("secret-key-16bytes");
        assert!(rotated.validate(&url).unwrap());
    }

    #[test]
    fn rejects_tamper() {
        let signer = UrlSigner::new("secret-key-16bytes");
        let url = signer
            .sign("/download", BTreeMap::new(), 60)
            .unwrap()
            .replace("download", "other");
        assert!(!signer.validate(&url).unwrap());
    }

    #[test]
    fn rejects_malformed_url() {
        let signer = UrlSigner::new("secret-key-16bytes");
        assert!(signer.validate("/download-no-query").is_err());
        assert!(signer
            .validate("/download?bad_param_without_equal")
            .is_err());
    }

    #[test]
    fn rejects_duplicate_query_params_hpp() {
        let signer = UrlSigner::new("secret-key-16bytes");
        let mut params = BTreeMap::new();
        params.insert("user".into(), "999".into());
        let signed = signer.sign("/download", params, 60).unwrap();

        let polluted = signed.replacen("/download?", "/download?user=1&", 1);
        assert!(signer.validate(&polluted).is_err());
    }

    #[test]
    fn sign_path_with_inline_query_and_reserved_params() {
        let signer = UrlSigner::new("secret-key-16bytes");
        let mut params = BTreeMap::new();
        params.insert("signature".into(), "stale_sig".into());
        params.insert("expires".into(), "0".into());

        let signed = signer
            .sign("/download?file=report.pdf&mode=inline", params, 60)
            .unwrap();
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
                get(|_: ValidSignature| async { "access_granted" })
                    .delete(|_: ValidSignature| async { "deleted" }),
            )
            .layer(axum::Extension(signer.clone()));

        let signed_https = signer
            .sign_for_method(
                "GET",
                "https://api.example.com/protected?action=unsubscribe",
                Duration::from_secs(300),
            )
            .unwrap();
        let path_and_query = signed_https
            .strip_prefix("https://api.example.com")
            .unwrap();

        // Full URI matches method, scheme, and host.
        let req = Request::builder()
            .method("GET")
            .uri(&signed_https)
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        assert_eq!(body, "access_granted");

        // Wrong method is rejected with 403.
        let req_wrong_method = Request::builder()
            .method("DELETE")
            .uri(&signed_https)
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(req_wrong_method)
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );

        // Wrong Host header is rejected with 403.
        let signed_http = signer
            .sign_for_method(
                "GET",
                "http://api.example.com/protected?action=unsubscribe",
                Duration::from_secs(300),
            )
            .unwrap();
        let http_pq = signed_http.strip_prefix("http://api.example.com").unwrap();
        let req_ok_host = Request::builder()
            .method("GET")
            .uri(http_pq)
            .header(axum::http::header::HOST, "api.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(req_ok_host).await.unwrap().status(),
            StatusCode::OK
        );

        let req_wrong_host = Request::builder()
            .method("GET")
            .uri(http_pq)
            .header(axum::http::header::HOST, "other.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(req_wrong_host).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );

        // Untrusted X-Forwarded-Proto cannot satisfy an HTTPS-bound signature.
        let req_spoof_proto = Request::builder()
            .method("GET")
            .uri(path_and_query)
            .header(axum::http::header::HOST, "api.example.com")
            .header("x-forwarded-proto", "https")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(req_spoof_proto).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );

        // Trusted proxy ConnectInfo may assert X-Forwarded-Proto: https.
        let mut req_trusted_proto = Request::builder()
            .method("GET")
            .uri(path_and_query)
            .header(axum::http::header::HOST, "api.example.com")
            .header("x-forwarded-proto", "https")
            .body(axum::body::Body::empty())
            .unwrap();
        req_trusted_proto
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                54321,
            ))));
        assert_eq!(
            app.clone()
                .oneshot(req_trusted_proto)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        // Invalid Host header fails with 400.
        let req_bad_host = Request::builder()
            .method("GET")
            .uri(http_pq)
            .header(axum::http::header::HOST, "evil.example.com/inject")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(req_bad_host).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );

        // Legacy methodless signature is rejected.
        let legacy_url = signer.sign("/protected", BTreeMap::new(), 300).unwrap();
        let req_legacy = Request::builder()
            .method("GET")
            .uri(&legacy_url)
            .header(axum::http::header::HOST, "api.example.com")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(req_legacy).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );

        let tampered_url = format!("{signed_https}&tampered=true");
        let req_tampered = Request::builder()
            .method("GET")
            .uri(&tampered_url)
            .body(axum::body::Body::empty())
            .unwrap();
        let res_tampered = app.clone().oneshot(req_tampered).await.unwrap();
        assert_eq!(res_tampered.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            res_tampered.headers().get("content-type").unwrap(),
            "application/problem+json"
        );

        let req_unsigned = Request::builder()
            .uri("/protected")
            .body(axum::body::Body::empty())
            .unwrap();
        let res_unsigned = app.oneshot(req_unsigned).await.unwrap();
        assert_eq!(res_unsigned.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn sign_and_verify_for_method_binds_method_and_host() {
        let signer = UrlSigner::new("secret-key-16bytes");
        let signed = signer
            .sign_for_method(
                "get",
                "https://tenant-a.example.com/files/42?download=1",
                Duration::from_secs(60),
            )
            .unwrap();

        assert!(signer.verify_for_method("GET", &signed).is_ok());
        assert!(signer.verify_for_method("DELETE", &signed).is_err());

        let swapped_host = signed.replace("tenant-a.example.com", "tenant-b.example.com");
        assert!(signer.verify_for_method("GET", &swapped_host).is_err());

        let rotated = UrlSigner::new("new-secret-16bytes").with_previous_key("secret-key-16bytes");
        assert!(rotated.verify_for_method("GET", &signed).is_ok());
    }

    #[test]
    fn rejects_empty_and_short_keys() {
        assert!(UrlSigner::try_new("").is_err());
        assert!(UrlSigner::try_new("15-bytes-secret").is_err());
        assert!(UrlSigner::try_new("16-bytes-secret!").is_ok());

        let signer = UrlSigner::new("16-bytes-secret!")
            .with_previous_key("")
            .with_previous_key("short");
        assert!(signer.previous_keys.is_empty());

        for bad_key in [Vec::new(), b"short".to_vec()] {
            let weak = UrlSigner {
                key: bad_key,
                previous_keys: Vec::new(),
            };
            assert!(weak.sign("/p", BTreeMap::new(), 60).is_err());
            assert!(weak.validate("/p?expires=9999999999&signature=aa").is_err());
            assert!(weak
                .sign_for_method("GET", "https://a.test/p", Duration::from_secs(60))
                .is_err());
            assert!(weak
                .verify_for_method("GET", "https://a.test/p?expires=9999999999&signature=aa")
                .is_err());
        }
    }

    #[test]
    #[should_panic]
    fn new_panics_on_short_key() {
        let _ = UrlSigner::new("too-short");
    }
}
