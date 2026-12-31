//! Single-binary embedded static asset serving (ETag, 304 Not Modified, immutable caching).

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use sha2::{Digest, Sha256};

use crate::app::static_mime_for_ext;

#[derive(Clone, Debug)]
struct AssetEntry {
    bytes: &'static [u8],
    mime: &'static str,
    etag: String,
    immutable: bool,
}

/// Compile-time embedded asset bundle for single-binary deployments.
#[derive(Clone, Default, Debug)]
pub struct EmbeddedAssets {
    files: Arc<HashMap<String, AssetEntry>>,
}

impl EmbeddedAssets {
    /// Create a bundle from `(relative_path, include_bytes!(...))` pairs.
    pub fn from_entries(entries: impl IntoIterator<Item = (&'static str, &'static [u8])>) -> Self {
        let mut map = HashMap::new();
        for (raw_path, bytes) in entries {
            let clean = normalize_asset_path(raw_path);
            let ext = std::path::Path::new(&clean)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            let mime = static_mime_for_ext(ext);
            let digest = Sha256::digest(bytes);
            let etag = format!("\"{}\"", hex::encode(&digest[..12]));
            let immutable = clean.starts_with("assets/") || clean.starts_with("build/assets/");
            map.insert(
                clean,
                AssetEntry {
                    bytes,
                    mime,
                    etag,
                    immutable,
                },
            );
        }
        Self {
            files: Arc::new(map),
        }
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn get(&self, path: &str) -> Option<&'static [u8]> {
        let key = normalize_asset_path(path);
        self.files.get(&key).map(|e| e.bytes)
    }

    /// Build an Axum router serving embedded assets at `/{*path}` with ETag + 304 support.
    pub fn into_router(self) -> Router {
        Router::new()
            .route("/{*path}", get(serve_embedded_asset))
            .with_state(self)
    }
}

fn normalize_asset_path(raw: &str) -> String {
    raw.trim_start_matches('/').replace('\\', "/")
}

async fn serve_embedded_asset(
    State(bundle): State<EmbeddedAssets>,
    Path(path): Path<String>,
    req_headers: HeaderMap,
) -> Response {
    let key = normalize_asset_path(&path);
    if key.contains("..") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(entry) = bundle.files.get(&key) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    if let Some(if_none_match) = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    {
        if crate::etag::matches_if_none_match(if_none_match, &entry.etag) {
            let mut res = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(etag_val) = HeaderValue::from_str(&entry.etag) {
                res.headers_mut().insert(header::ETAG, etag_val);
            }
            return res;
        }
    }

    let cache_control = if entry.immutable {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=0, must-revalidate"
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, entry.mime)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ETAG, &entry.etag)
        .header(header::CACHE_CONTROL, cache_control)
        .body(Body::from(entry.bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Declare a compile-time [`EmbeddedAssets`] bundle from static paths.
#[macro_export]
macro_rules! embed_assets {
    ( $( $path:expr => $file:expr ),* $(,)? ) => {{
        $crate::embedded::EmbeddedAssets::from_entries([
            $( ($path, include_bytes!($file) as &'static [u8]) ),*
        ])
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn embedded_assets_serves_mime_etag_and_304() {
        let bundle = EmbeddedAssets::from_entries([
            ("assets/app-abc123.js", b"console.log('syathir');" as &[u8]),
            ("favicon.svg", b"<svg></svg>" as &[u8]),
        ]);
        assert_eq!(bundle.len(), 2);

        let router = bundle.into_router();
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/assets/app-abc123.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(res
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("immutable"));
        let etag = res
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        let res_304 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/assets/app-abc123.js")
                    .header(header::IF_NONE_MATCH, &etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_304.status(), StatusCode::NOT_MODIFIED);

        // Weak ETag variant W/"..." returns 304 Not Modified
        let weak_etag = format!("W/{etag}");
        let res_weak_304 = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/assets/app-abc123.js")
                    .header(header::IF_NONE_MATCH, &weak_etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_weak_304.status(), StatusCode::NOT_MODIFIED);

        // Comma-separated ETag list returns 304 Not Modified
        let list_header = format!("\"deadbeef\", {weak_etag}, \"cafebabe\"");
        let res_list_304 = router
            .oneshot(
                Request::builder()
                    .uri("/assets/app-abc123.js")
                    .header(header::IF_NONE_MATCH, list_header)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_list_304.status(), StatusCode::NOT_MODIFIED);
    }
}
