//! Cookie session helpers for Web / Inertia.js clients.

use axum::http::HeaderMap;

/// Name of the default session cookie used by Syathir.
pub const SESSION_COOKIE_NAME: &str = syathir_core::config::DEFAULT_SESSION_COOKIE_NAME;

/// Build a `Set-Cookie` header value using typed [`syathir_core::config::AuthConfig`].
pub fn build_session_cookie_with_config(
    config: &syathir_core::config::AuthConfig,
    token: &str,
    max_age_secs: Option<u64>,
    secure: bool,
) -> String {
    let mut parts = vec![
        format!("{}={token}", config.cookie_name),
        format!("Path={}", config.cookie_path),
        "HttpOnly".to_string(),
        format!("SameSite={}", config.cookie_same_site),
    ];

    if let Some(domain) = &config.cookie_domain {
        parts.push(format!("Domain={domain}"));
    }

    if let Some(max_age) = max_age_secs {
        parts.push(format!("Max-Age={max_age}"));
    }

    if secure || syathir_core::is_production() || config.cookie_same_site.eq_ignore_ascii_case("none")
    {
        parts.push("Secure".to_string());
    }

    parts.join("; ")
}

/// Build a `Set-Cookie` header value that expires/clears a session cookie using typed [`syathir_core::config::AuthConfig`].
pub fn build_clear_session_cookie_with_config(config: &syathir_core::config::AuthConfig) -> String {
    let mut parts = vec![
        format!("{}=", config.cookie_name),
        format!("Path={}", config.cookie_path),
        "HttpOnly".to_string(),
        format!("SameSite={}", config.cookie_same_site),
        "Max-Age=0".to_string(),
    ];

    if let Some(domain) = &config.cookie_domain {
        parts.push(format!("Domain={domain}"));
    }

    if syathir_core::is_production() || config.cookie_same_site.eq_ignore_ascii_case("none") {
        parts.push("Secure".to_string());
    }

    parts.join("; ")
}

/// Build a `Set-Cookie` header value with custom cookie name.
pub fn build_session_cookie_with_name(
    cookie_name: &str,
    token: &str,
    max_age_secs: Option<u64>,
    secure: bool,
) -> String {
    let config = syathir_core::config::AuthConfig {
        cookie_name: cookie_name.to_string(),
        ..Default::default()
    };
    build_session_cookie_with_config(&config, token, max_age_secs, secure)
}

/// Build a `Set-Cookie` header value for the auth session using default cookie name.
pub fn build_session_cookie(token: &str, max_age_secs: Option<u64>, secure: bool) -> String {
    build_session_cookie_with_name(SESSION_COOKIE_NAME, token, max_age_secs, secure)
}

/// Build a `Set-Cookie` header value that expires/clears a custom session cookie immediately.
pub fn build_clear_session_cookie_with_name(cookie_name: &str) -> String {
    let config = syathir_core::config::AuthConfig {
        cookie_name: cookie_name.to_string(),
        ..Default::default()
    };
    build_clear_session_cookie_with_config(&config)
}

/// Build a `Set-Cookie` header value that expires/clears the default session cookie immediately.
pub fn build_clear_session_cookie() -> String {
    build_clear_session_cookie_with_name(SESSION_COOKIE_NAME)
}

/// Extract session token from `Cookie` request headers with custom cookie name.
pub fn extract_session_token_with_name(headers: &HeaderMap, cookie_name: &str) -> Option<String> {
    for cookie_header in headers.get_all(axum::http::header::COOKIE) {
        let Ok(cookie_str) = cookie_header.to_str() else {
            continue;
        };
        for cookie in cookie_str.split(';') {
            let cookie = cookie.trim();
            if let Some(val) = cookie.strip_prefix(cookie_name) {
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

/// Extract session token from `Cookie` request headers using default cookie name.
pub fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    extract_session_token_with_name(headers, SESSION_COOKIE_NAME)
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
        assert!(!clear.contains("=;;"), "clear cookie must not contain double semicolon: {clear}");
        assert!(clear.starts_with("_syathir_session=; Path=/"));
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
