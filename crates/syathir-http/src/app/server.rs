use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use syathir_core::Result;
use tracing::{info, warn};

use crate::drain::ConnectionDrainState;

pub async fn serve_router(app_name: String, addr: SocketAddr, router: Router) -> Result<()> {
    serve_router_with_drain(app_name, addr, router, None).await
}

pub async fn serve_router_with_drain(
    app_name: String,
    addr: SocketAddr,
    router: Router,
    drain_state: Option<ConnectionDrainState>,
) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!("{app_name} listening on http://{addr}");
    run_graceful_server(app_name, listener, router, drain_state).await
}

pub async fn serve_router_on<A>(app_name: String, addr: A, router: Router) -> Result<()>
where
    A: tokio::net::ToSocketAddrs + std::fmt::Display,
{
    serve_router_on_with_drain(app_name, addr, router, None).await
}

pub async fn serve_router_on_with_drain<A>(
    app_name: String,
    addr: A,
    router: Router,
    drain_state: Option<ConnectionDrainState>,
) -> Result<()>
where
    A: tokio::net::ToSocketAddrs + std::fmt::Display,
{
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    if let Ok(la) = listener.local_addr() {
        info!("{app_name} listening on http://{la}");
    } else {
        info!("{app_name} listening on http://{addr}");
    }
    run_graceful_server(app_name, listener, router, drain_state).await
}

async fn run_graceful_server(
    app_name: String,
    listener: tokio::net::TcpListener,
    router: Router,
    drain_state: Option<ConnectionDrainState>,
) -> Result<()> {
    let req_timeout_secs =
        syathir_core::env_parse("HTTP_REQUEST_TIMEOUT_SECS", 60u64).unwrap_or(60);
    let router = if req_timeout_secs > 0 {
        let dur = Duration::from_secs(req_timeout_secs);
        router.layer(axum::middleware::from_fn(
            move |req: axum::http::Request<axum::body::Body>, next: axum::middleware::Next| async move {
                match tokio::time::timeout(dur, next.run(req)).await {
                    Ok(resp) => resp,
                    Err(_) => axum::response::IntoResponse::into_response((
                        axum::http::StatusCode::REQUEST_TIMEOUT,
                        "Request timed out",
                    )),
                }
            },
        ))
    } else {
        router
    };
    let drain_secs = syathir_core::env_parse("HTTP_DRAIN_TIMEOUT_SECS", 15u64).unwrap_or(15);
    let drain_timeout = Duration::from_secs(drain_secs.max(1));
    let (tx_done, rx_done) = tokio::sync::oneshot::channel::<()>();

    let name_for_sig = app_name.clone();
    let server_fut = std::future::IntoFuture::into_future(
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            if let Some(ref ds) = drain_state {
                ds.start_draining();
                info!(
                    "{name_for_sig} entering connection drain state (timeout={}s)",
                    drain_secs.max(1)
                );
            }
            let _ = tx_done.send(());
        }),
    );

    tokio::pin!(server_fut);
    tokio::select! {
        res = &mut server_fut => {
            res?;
        }
        _ = rx_done => {
            match tokio::time::timeout(drain_timeout, &mut server_fut).await {
                Ok(res) => res?,
                Err(_) => {
                    warn!("{app_name} HTTP graceful drain timed out after {:?}; forcing shutdown", drain_timeout);
                }
            }
        }
    }
    info!("{app_name} stopped");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut stream) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            stream.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

pub fn origin_matches_pattern(origin: &str, pattern: &str) -> bool {
    let origin = origin.trim();
    let pattern = pattern.trim();
    if origin.is_empty() || pattern.is_empty() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if origin.eq_ignore_ascii_case(pattern) {
        return true;
    }

    let Some((orig_scheme, orig_rest)) = origin.split_once("://") else {
        return false;
    };
    if !orig_scheme.eq_ignore_ascii_case("https") && !orig_scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    // Reject path, query, fragment, userinfo (`@`), or whitespace in Origin authority.
    if orig_rest.is_empty()
        || orig_rest
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\' | b' ' | b'\t'))
    {
        return false;
    }
    let (orig_host, orig_port) = match orig_rest.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        _ => (orig_rest, None),
    };
    if orig_host.is_empty()
        || !orig_host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return false;
    }

    let matches_wildcard_host = |pat_host: &str, pat_port: Option<&str>| -> bool {
        if let Some(pp) = pat_port {
            if orig_port != Some(pp) {
                return false;
            }
        }
        if let Some(suffix) = pat_host.strip_prefix("*.") {
            return orig_host.len() > suffix.len() + 1
                && orig_host
                    .to_ascii_lowercase()
                    .ends_with(&format!(".{}", suffix.to_ascii_lowercase()));
        }
        false
    };

    if let Some((pat_scheme, pat_rest)) = pattern.split_once("://") {
        if !orig_scheme.eq_ignore_ascii_case(pat_scheme) {
            return false;
        }
        let (pat_host, pat_port) = match pat_rest.rsplit_once(':') {
            Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
            _ => (pat_rest, None),
        };
        return matches_wildcard_host(pat_host, pat_port);
    }

    let (pat_host, pat_port) = match pattern.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        _ => (pattern, None),
    };
    matches_wildcard_host(pat_host, pat_port)
}

pub fn static_mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "json" => "application/json",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(super) async fn serve_spa_fallback(
    public_dir: &std::path::Path,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::{Html, IntoResponse};

    let raw_path = uri.path().trim_start_matches('/');
    let api_prefix = syathir_core::env_or("SPA_API_PREFIX", "api");
    let api_prefix = api_prefix.trim_matches('/');
    if !api_prefix.is_empty()
        && (raw_path.starts_with(&format!("{api_prefix}/")) || raw_path == api_prefix)
    {
        return crate::response::ApiError::not_found("API endpoint not found").into_response();
    }
    let lower = raw_path.to_ascii_lowercase();
    if raw_path.contains("..")
        || raw_path.contains('\\')
        || raw_path.contains('\0')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    }
    if !raw_path.is_empty() {
        let candidate = public_dir.join(raw_path);
        if let Ok(meta) = tokio::fs::metadata(&candidate).await {
            if meta.is_file() {
                if let (Ok(canon_root), Ok(canon_cand)) = (
                    tokio::fs::canonicalize(public_dir).await,
                    tokio::fs::canonicalize(&candidate).await,
                ) {
                    if !canon_cand.starts_with(&canon_root) {
                        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
                    }
                    let max_bytes: u64 =
                        syathir_core::env_parse("SPA_MAX_STATIC_BYTES", 16 * 1024 * 1024u64)
                            .unwrap_or(16 * 1024 * 1024);
                    if meta.len() > max_bytes {
                        return (
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "Static asset exceeds size limit",
                        )
                            .into_response();
                    }
                    if let Ok(bytes) = tokio::fs::read(&canon_cand).await {
                        let ext = canon_cand
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("");
                        let mime = static_mime_for_ext(ext);
                        return ([(header::CONTENT_TYPE, mime)], bytes).into_response();
                    }
                }
            }
        }
    }
    let fallback_file = syathir_core::env_or("SPA_FALLBACK_FILE", "index.html");
    match tokio::fs::read_to_string(public_dir.join(fallback_file.trim_start_matches('/'))).await {
        Ok(html) => Html(html).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}

#[cfg(test)]
mod wildcard_cors_tests {
    use super::*;

    #[test]
    fn test_wildcard_origin_matching_enforces_dot_boundary() {
        assert!(origin_matches_pattern(
            "https://web.example.test",
            "https://*.example.test"
        ));
        assert!(origin_matches_pattern(
            "https://api.app.example.test:8443",
            "https://*.example.test"
        ));
        assert!(!origin_matches_pattern(
            "http://web.example.test",
            "https://*.example.test"
        ));

        assert!(!origin_matches_pattern(
            "https://evil-example.test",
            "https://*.example.test"
        ));
        assert!(!origin_matches_pattern(
            "https://example.test",
            "https://*.example.test"
        ));
    }
}
