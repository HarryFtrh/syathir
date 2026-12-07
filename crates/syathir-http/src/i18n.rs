//! HTTP locale detection middleware & i18n re-exports for Syathir.

pub use syathir_core::i18n::{
    format_currency, format_int, format_number, parse_accept_language, Locale, Translator,
};

use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/// Inspects request query `?lang=...` or `Accept-Language` header and injects `Locale` into request extensions.
///
/// Dual-emits RFC 9110 Section 8.7 `Content-Language` and RFC 9110 Section 12.5.5 `Vary: Accept-Language`
/// on the response to enable standard CDN caching, client content negotiation, and SEO indexing.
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
                syathir_core::i18n::translator::DEFAULT_LOCALE,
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

    req.extensions_mut().insert(Locale(detected.clone()));
    let mut response = next.run(req).await;

    // RFC 9110 Section 8.7: Content-Language
    if let Ok(val) = HeaderValue::from_str(&detected) {
        response
            .headers_mut()
            .entry(header::CONTENT_LANGUAGE)
            .or_insert(val);
    }

    // RFC 9110 Section 12.5.5: Vary Accept-Language
    match response.headers_mut().entry(header::VARY) {
        axum::http::header::Entry::Occupied(mut entry) => {
            if let Ok(existing) = entry.get().to_str() {
                if !existing.to_lowercase().contains("accept-language") {
                    let combined = format!("{}, Accept-Language", existing);
                    if let Ok(new_val) = HeaderValue::from_str(&combined) {
                        entry.insert(new_val);
                    }
                }
            }
        }
        axum::http::header::Entry::Vacant(entry) => {
            entry.insert(HeaderValue::from_static("Accept-Language"));
        }
    }

    response
}
