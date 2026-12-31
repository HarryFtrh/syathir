use axum::http::HeaderMap;

pub const SESSION_COOKIE_NAME: &str = syathir_core::config::DEFAULT_SESSION_COOKIE_NAME;

fn sanitize_cookie_part(input: &str) -> String {
    input
        .chars()
        .filter(|&c| !c.is_ascii_control() && c != ';')
        .collect()
}

fn build_cookie_header(
    config: &syathir_core::config::AuthConfig,
    cookie_name: &str,
    value: &str,
    max_age_secs: Option<u64>,
    http_only: bool,
    force_secure: bool,
) -> String {
    let clean_name = sanitize_cookie_part(cookie_name);
    let clean_value = sanitize_cookie_part(value);
    let is_host_prefix = clean_name.starts_with("__Host-");
    let path = if is_host_prefix {
        "/".to_string()
    } else {
        sanitize_cookie_part(config.cookie_path.as_str())
    };
    let clean_same_site = sanitize_cookie_part(&config.cookie_same_site);
    let mut parts = vec![
        format!("{clean_name}={clean_value}"),
        format!("Path={path}"),
    ];
    if http_only {
        parts.push("HttpOnly".to_string());
    }
    parts.push(format!("SameSite={clean_same_site}"));

    if !is_host_prefix {
        if let Some(domain) = &config.cookie_domain {
            let clean_domain = sanitize_cookie_part(domain);
            if !clean_domain.is_empty() {
                parts.push(format!("Domain={clean_domain}"));
            }
        }
    }

    if let Some(max_age) = max_age_secs {
        parts.push(format!("Max-Age={max_age}"));
    }

    if force_secure
        || syathir_core::is_production_like()
        || clean_same_site.eq_ignore_ascii_case("none")
        || is_host_prefix
        || clean_name.starts_with("__Secure-")
    {
        parts.push("Secure".to_string());
    }

    parts.join("; ")
}

pub fn build_session_cookie_with_config(
    config: &syathir_core::config::AuthConfig,
    token: &str,
    max_age_secs: Option<u64>,
    secure: bool,
) -> String {
    build_cookie_header(
        config,
        &config.cookie_name,
        token,
        max_age_secs,
        true,
        secure,
    )
}

pub fn build_clear_session_cookie_with_config(config: &syathir_core::config::AuthConfig) -> String {
    build_cookie_header(config, &config.cookie_name, "", Some(0), true, false)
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
    build_cookie_header(config, cookie_name, "1", max_age_secs, false, secure)
}

pub fn build_clear_session_hint_cookie_with_config(
    config: &syathir_core::config::AuthConfig,
    cookie_name: &str,
) -> String {
    build_cookie_header(config, cookie_name, "", Some(0), false, false)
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
