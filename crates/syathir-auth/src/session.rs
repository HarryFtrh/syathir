//! Cookie session helpers for Web / Inertia.js clients.

use axum::http::HeaderMap;

/// Name of the session cookie used by Syathir.
pub const SESSION_COOKIE_NAME: &str = "_syathir_session";

/// Build a `Set-Cookie` header value for the auth session.
pub fn build_session_cookie(token: &str, max_age_secs: Option<u64>, secure: bool) -> String {
    let mut parts = vec![
        format!("{SESSION_COOKIE_NAME}={token}"),
        "Path=/".to_string(),
        "HttpOnly".to_string(),
        "SameSite=Lax".to_string(),
    ];

    if let Some(max_age) = max_age_secs {
        parts.push(format!("Max-Age={max_age}"));
    }

    if secure {
        parts.push("Secure".to_string());
    }

    parts.join("; ")
}

/// Build a `Set-Cookie` header value that expires/clears the session cookie immediately.
pub fn build_clear_session_cookie() -> String {
    format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

/// Extract session token from `Cookie` request headers.
/// Inspects all incoming cookie headers to support HTTP/1.1, HTTP/2, and HTTP/3.
pub fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    for cookie_header in headers.get_all(axum::http::header::COOKIE) {
        let Ok(cookie_str) = cookie_header.to_str() else {
            continue;
        };
        for cookie in cookie_str.split(';') {
            let cookie = cookie.trim();
            if let Some(val) = cookie.strip_prefix(SESSION_COOKIE_NAME) {
                if let Some(val) = val.strip_prefix('=') {
                    let val = val.trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn cookie_generation_and_clearing() {
        let cookie = build_session_cookie("tok123", Some(86400), false);
        assert!(cookie.contains("_syathir_session=tok123"));
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Lax"));
        assert!(cookie.contains("Max-Age=86400"));
        assert!(!cookie.contains("Secure"));

        let secure_cookie = build_session_cookie("tok123", Some(86400), true);
        assert!(secure_cookie.contains("Secure"));

        let clear = build_clear_session_cookie();
        assert!(clear.contains("Max-Age=0"));
    }

    #[test]
    fn cookie_extraction() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_static("other=123; _syathir_session=token_abc; foo=bar"),
        );

        assert_eq!(
            extract_session_token(&headers).as_deref(),
            Some("token_abc")
        );
    }
}
