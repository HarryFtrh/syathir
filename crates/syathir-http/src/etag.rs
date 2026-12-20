use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};

pub const DEFAULT_MAX_ETAG_BUFFER_BYTES: usize = 8 * 1024 * 1024;

pub fn compute_etag(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let hash = hasher.finalize();
    let hex = hash[..16].iter().map(|b| format!("{:02x}", b)).collect::<String>();
    format!("W/\"{hex}\"")
}

pub fn matches_if_none_match(client_header: &str, etag: &str) -> bool {
    let trimmed_etag = etag.trim();
    let etag_unquoted = trimmed_etag
        .strip_prefix("W/")
        .unwrap_or(trimmed_etag)
        .trim_matches('"');

    for candidate in client_header.split(',') {
        let clean = candidate.trim();
        if clean == "*" {
            return true;
        }
        let candidate_unquoted = clean
            .strip_prefix("W/")
            .unwrap_or(clean)
            .trim_matches('"');
        if candidate_unquoted == etag_unquoted {
            return true;
        }
    }
    false
}

pub async fn etag_middleware(req: Request, next: Next) -> Response {
    let is_cacheable_method = req.method() == Method::GET || req.method() == Method::HEAD;
    let if_none_match = req
        .headers()
        .get(IF_NONE_MATCH)
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_string());

    let response = next.run(req).await;

    if !is_cacheable_method || response.status() != StatusCode::OK {
        return response;
    }

    if response.headers().contains_key(ETAG) {
        return response;
    }

    if let Some(ct) = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        let ct_lower = ct.to_ascii_lowercase();
        if ct_lower.starts_with("text/event-stream")
            || ct_lower.starts_with("application/octet-stream")
        {
            return response;
        }
    }
    let max_etag_bytes = syathir_core::env_parse("ETAG_MAX_BYTES", DEFAULT_MAX_ETAG_BUFFER_BYTES)
        .unwrap_or(DEFAULT_MAX_ETAG_BUFFER_BYTES)
        .max(1024);
    if let Some(cl) = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
    {
        if cl > max_etag_bytes {
            return response;
        }
    }

    let (parts, body) = response.into_parts();

    let mut stream = body.into_data_stream();
    let mut buffered_chunks: Vec<Bytes> = Vec::new();
    let mut total_len: usize = 0;

    while let Some(next_item) = stream.next().await {
        match next_item {
            Ok(chunk) => {
                if total_len.saturating_add(chunk.len()) > max_etag_bytes {
                    buffered_chunks.push(chunk);
                    let prefix = futures_util::stream::iter(
                        buffered_chunks
                            .into_iter()
                            .map(Ok::<Bytes, axum::Error>),
                    );
                    let combined = prefix.chain(stream);
                    return Response::from_parts(parts, Body::from_stream(combined));
                }
                total_len += chunk.len();
                buffered_chunks.push(chunk);
            }
            Err(e) => {
                if buffered_chunks.is_empty() {
                    return (StatusCode::BAD_GATEWAY, "Upstream response stream error")
                        .into_response();
                }
                let prefix = futures_util::stream::iter(
                    buffered_chunks
                        .into_iter()
                        .map(Ok::<Bytes, axum::Error>),
                );
                let tail_err = futures_util::stream::once(async move { Err(e) });
                let combined = prefix.chain(tail_err);
                return Response::from_parts(parts, Body::from_stream(combined));
            }
        }
    }

    let mut bytes = Vec::with_capacity(total_len);
    for chunk in buffered_chunks {
        bytes.extend_from_slice(&chunk);
    }

    let etag_str = compute_etag(&bytes);

    if let Some(ref client_inm) = if_none_match {
        if matches_if_none_match(client_inm, &etag_str) {
            let mut not_modified = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(etag_val) = HeaderValue::from_str(&etag_str) {
                not_modified.headers_mut().insert(ETAG, etag_val);
            }
            return not_modified;
        }
    }

    let mut full_response = Response::from_parts(parts, Body::from(bytes));
    if let Ok(etag_val) = HeaderValue::from_str(&etag_str) {
        full_response.headers_mut().insert(ETAG, etag_val);
    }

    full_response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::middleware::from_fn;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[test]
    fn test_compute_etag_determinism() {
        let b1 = b"{\"message\":\"hello world\"}";
        let b2 = b"{\"message\":\"hello world\"}";
        let b3 = b"{\"message\":\"different\"}";

        assert_eq!(compute_etag(b1), compute_etag(b2));
        assert_ne!(compute_etag(b1), compute_etag(b3));
        assert!(compute_etag(b1).starts_with("W/\""));
    }

    #[test]
    fn test_matches_if_none_match_variations() {
        let etag = "W/\"abcdef123456\"";

        assert!(matches_if_none_match("W/\"abcdef123456\"", etag));

        assert!(matches_if_none_match("\"abcdef123456\"", etag));

        assert!(matches_if_none_match("*", etag));

        assert!(matches_if_none_match("\"other\", W/\"abcdef123456\", \"another\"", etag));

        assert!(!matches_if_none_match("\"nomatch\"", etag));
    }

    #[tokio::test]
    async fn test_etag_returns_304_when_matched() {
        async fn handler() -> impl IntoResponse {
            "{\"user\":\"alice\",\"role\":\"admin\"}"
        }

        let app = Router::new()
            .route("/api/user", get(handler))
            .layer(from_fn(etag_middleware));

        let req1 = axum::http::Request::builder()
            .uri("/api/user")
            .body(Body::empty())
            .unwrap();

        let res1 = app.clone().oneshot(req1).await.unwrap();
        assert_eq!(res1.status(), StatusCode::OK);
        let etag = res1.headers().get(ETAG).unwrap().to_str().unwrap().to_string();
        assert!(etag.starts_with("W/\""));

        let req2 = axum::http::Request::builder()
            .uri("/api/user")
            .header("if-none-match", &etag)
            .body(Body::empty())
            .unwrap();

        let res2 = app.oneshot(req2).await.unwrap();
        assert_eq!(res2.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(res2.headers().get(ETAG).unwrap().to_str().unwrap(), &etag);
    }
}
