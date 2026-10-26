//! Axum middleware for locale resolution.

use crate::locale::{parse_accept_language, Locale};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

/// Inspects request query `?lang=...` or `Accept-Language` header and injects `Locale` into request extensions.
pub async fn locale_middleware(mut req: Request, next: Next) -> Response {
    // 1. Check query parameter ?lang= (must be <= 16 chars and valid ASCII alphanumeric/hyphen/underscore)
    let query_lang = req.uri().query().and_then(|q| {
        q.split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(k, _)| *k == "lang")
            .map(|(_, v)| v.trim())
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 16
                    && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
            .map(|v| v.split(['-', '_']).next().unwrap_or(v).to_lowercase())
            .filter(|v| !v.is_empty())
    });

    let default_locale = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.i18n.default_locale.clone())
        .unwrap_or_else(|| {
            syathir_core::env_or(
                "APP_LOCALE",
                crate::translator::DEFAULT_LOCALE,
            )
        });

    let detected = if let Some(lang) = query_lang {
        lang
    } else if let Some(header_val) = req
        .headers()
        .get("accept-language")
        .and_then(|h| h.to_str().ok())
    {
        parse_accept_language(header_val)
            .into_iter()
            .next()
            .unwrap_or_else(|| default_locale.clone())
    } else {
        default_locale
    };

    req.extensions_mut().insert(Locale(detected));
    next.run(req).await
}
