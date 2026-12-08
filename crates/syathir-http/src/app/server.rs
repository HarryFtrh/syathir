use std::net::SocketAddr;

use axum::Router;
use syathir_core::Result;
use tracing::info;

pub async fn serve_router(app_name: String, addr: SocketAddr, router: Router) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!("{app_name} listening on http://{addr}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    info!("{app_name} stopped");
    Ok(())
}

pub async fn serve_router_on<A>(app_name: String, addr: A, router: Router) -> Result<()>
where
    A: tokio::net::ToSocketAddrs + std::fmt::Display,
{
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    if let Ok(la) = listener.local_addr() {
        info!("{app_name} listening on http://{la}");
    } else {
        info!("{app_name} listening on http://{addr}");
    }
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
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
    let orig_host = orig_rest.split(':').next().unwrap_or(orig_rest);

    if let Some((pat_scheme, pat_rest)) = pattern.split_once("://") {
        if !orig_scheme.eq_ignore_ascii_case(pat_scheme) {
            return false;
        }
        if let Some(suffix) = pat_rest.strip_prefix("*.") {

            return orig_host.len() > suffix.len() + 1
                && orig_host
                    .to_ascii_lowercase()
                    .ends_with(&format!(".{}", suffix.to_ascii_lowercase()));
        }
        return false;
    }

    if let Some(suffix) = pattern.strip_prefix("*.") {
        return orig_host.len() > suffix.len() + 1
            && orig_host
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", suffix.to_ascii_lowercase()));
    }

    false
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

pub(super) async fn serve_spa_fallback(public_dir: &std::path::Path, uri: axum::http::Uri) -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::{Html, IntoResponse};

    let raw_path = uri.path().trim_start_matches('/');
    if raw_path.starts_with("api/") || raw_path == "api" {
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
        if candidate.is_file() {
            if let (Ok(canon_root), Ok(canon_cand)) =
                (public_dir.canonicalize(), candidate.canonicalize())
            {
                if !canon_cand.starts_with(&canon_root) {
                    return (StatusCode::FORBIDDEN, "Forbidden").into_response();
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
    match tokio::fs::read_to_string(public_dir.join("index.html")).await {
        Ok(html) => Html(html).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}

#[cfg(test)]
mod kiri_cors_tests {
    use super::*;

    #[test]
    fn test_kiri_local_wildcard_origin_matching_enforces_dot_boundary() {
        assert!(origin_matches_pattern(
            "https://myapp_web.kiri.local",
            "https://*.kiri.local"
        ));
        assert!(origin_matches_pattern(
            "https://api.myapp.kiri.local:8443",
            "https://*.kiri.local"
        ));
        assert!(!origin_matches_pattern(
            "http://myapp.kiri.local",
            "https://*.kiri.local"
        ));

        assert!(!origin_matches_pattern(
            "https://evil-kiri.local",
            "https://*.kiri.local"
        ));
        assert!(!origin_matches_pattern(
            "https://kiri.local",
            "https://*.kiri.local"
        ));
    }
}
