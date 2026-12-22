use axum::http::HeaderMap;

pub const SESSION_COOKIE_NAME: &str = syathir_core::config::DEFAULT_SESSION_COOKIE_NAME;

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

    if secure
        || syathir_core::is_production_like()
        || config.cookie_same_site.eq_ignore_ascii_case("none")
        || config.cookie_name.starts_with("__Host-")
        || config.cookie_name.starts_with("__Secure-")
    {
        parts.push("Secure".to_string());
    }

    parts.join("; ")
}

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

    let env = syathir_core::env_or("APP_ENV", "local").to_ascii_lowercase();
    let is_prod_like = syathir_core::is_production() || matches!(env.as_str(), "staging" | "stage");
    if is_prod_like
        || config.cookie_same_site.eq_ignore_ascii_case("none")
        || config.cookie_name.starts_with("__Host-")
        || config.cookie_name.starts_with("__Secure-")
    {
        parts.push("Secure".to_string());
    }

    parts.join("; ")
}

pub fn build_session_cookie(token: &str, max_age_secs: Option<u64>, secure: bool) -> String {
    let config = syathir_core::config::AuthConfig::from_env();
    build_session_cookie_with_config(&config, token, max_age_secs, secure)
}

pub fn build_clear_session_cookie() -> String {
    let config = syathir_core::config::AuthConfig::from_env();
    build_clear_session_cookie_with_config(&config)
}

/// Non-HttpOnly session-hint cookie (`<name>=1`) so SPAs know whether to call `/auth/me`
/// on cold boot without triggering noisy unauthenticated `401` requests.
pub fn build_session_hint_cookie_with_config(
    config: &syathir_core::config::AuthConfig,
    cookie_name: &str,
    max_age_secs: Option<u64>,
    secure: bool,
) -> String {
    let mut parts = vec![
        format!("{cookie_name}=1"),
        format!("Path={}", config.cookie_path),
        format!("SameSite={}", config.cookie_same_site),
    ];
    if let Some(domain) = &config.cookie_domain {
        parts.push(format!("Domain={domain}"));
    }
    if let Some(max_age) = max_age_secs {
        parts.push(format!("Max-Age={max_age}"));
    }
    if secure
        || syathir_core::is_production_like()
        || config.cookie_same_site.eq_ignore_ascii_case("none")
        || cookie_name.starts_with("__Host-")
        || cookie_name.starts_with("__Secure-")
    {
        parts.push("Secure".to_string());
    }
    parts.join("; ")
}

pub fn build_clear_session_hint_cookie_with_config(
    config: &syathir_core::config::AuthConfig,
    cookie_name: &str,
) -> String {
    let mut parts = vec![
        format!("{cookie_name}="),
        format!("Path={}", config.cookie_path),
        format!("SameSite={}", config.cookie_same_site),
        "Max-Age=0".to_string(),
    ];
    if let Some(domain) = &config.cookie_domain {
        parts.push(format!("Domain={domain}"));
    }
    let env = syathir_core::env_or("APP_ENV", "local").to_ascii_lowercase();
    let is_prod_like = syathir_core::is_production() || matches!(env.as_str(), "staging" | "stage");
    if is_prod_like
        || config.cookie_same_site.eq_ignore_ascii_case("none")
        || cookie_name.starts_with("__Host-")
        || cookie_name.starts_with("__Secure-")
    {
        parts.push("Secure".to_string());
    }
    parts.join("; ")
}

pub fn build_session_hint_cookie(
    cookie_name: &str,
    max_age_secs: Option<u64>,
    secure: bool,
) -> String {
    build_session_hint_cookie_with_config(
        &syathir_core::config::AuthConfig::from_env(),
        cookie_name,
        max_age_secs,
        secure,
    )
}

pub fn build_clear_session_hint_cookie(cookie_name: &str) -> String {
    build_clear_session_hint_cookie_with_config(
        &syathir_core::config::AuthConfig::from_env(),
        cookie_name,
    )
}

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

pub fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    let cookie_name = syathir_core::config::AuthConfig::from_env().cookie_name;
    extract_session_token_with_name(headers, &cookie_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn cookie_generation_and_clearing() {
        let _lock = crate::test_env::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _g_cookie = crate::test_env::EnvGuard::remove("AUTH_COOKIE_NAME");
        let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "local");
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
        assert!(
            !clear.contains("=;;"),
            "clear cookie must not contain double semicolon: {clear}"
        );
        assert!(clear.starts_with("_syathir_session=; Path=/"));
    }

    #[test]
    fn cookie_extraction() {
        let _lock = crate::test_env::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _g_cookie = crate::test_env::EnvGuard::remove("AUTH_COOKIE_NAME");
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

    #[test]
    fn cookie_helpers_honor_auth_cookie_name_env() {
        let _lock = crate::test_env::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _g_cookie = crate::test_env::EnvGuard::set("AUTH_COOKIE_NAME", "env_test_sess");
        let _g_path = crate::test_env::EnvGuard::set("AUTH_COOKIE_PATH", "/api");
        let _g_env = crate::test_env::EnvGuard::set("APP_ENV", "local");

        let cookie = build_session_cookie("tok9", Some(60), false);
        assert!(cookie.starts_with("env_test_sess=tok9; Path=/api"));

        let clear = build_clear_session_cookie();
        assert!(clear.starts_with("env_test_sess=; Path=/api"));

        let hint = build_session_hint_cookie("env_hint", Some(60), false);
        assert!(hint.starts_with("env_hint=1; Path=/api"));

        let clear_hint = build_clear_session_hint_cookie("env_hint");
        assert!(clear_hint.starts_with("env_hint=; Path=/api"));

        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_static("env_test_sess=from_env_tok"),
        );
        assert_eq!(
            extract_session_token(&headers).as_deref(),
            Some("from_env_tok")
        );
    }

    #[test]
    fn hint_cookie_honors_auth_config() {
        let cfg = syathir_core::config::AuthConfig {
            cookie_name: "custom_sess".to_string(),
            cookie_path: "/admin".to_string(),
            cookie_same_site: "Strict".to_string(),
            cookie_domain: Some("app.example.test".to_string()),
            ..Default::default()
        };
        let hint = build_session_hint_cookie_with_config(&cfg, "custom_hint", Some(3600), true);
        assert!(hint.contains("custom_hint=1"));
        assert!(hint.contains("Path=/admin"));
        assert!(hint.contains("SameSite=Strict"));
        assert!(hint.contains("Domain=app.example.test"));
        assert!(hint.contains("Max-Age=3600"));
        assert!(hint.contains("Secure"));
        assert!(!hint.contains("HttpOnly"));

        let cleared = build_clear_session_hint_cookie_with_config(&cfg, "custom_hint");
        assert!(cleared.contains("custom_hint="));
        assert!(cleared.contains("Path=/admin"));
        assert!(cleared.contains("Domain=app.example.test"));
        assert!(cleared.contains("Max-Age=0"));
    }
}
