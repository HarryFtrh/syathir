//! Axum middleware for locale resolution.

use crate::locale::{parse_accept_language, Locale};
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

/// Inspects request query `?lang=...` or `Accept-Language` header and injects `Locale` into request extensions.
pub async fn locale_middleware(mut req: Request, next: Next) -> Response {
    // 1. Check query parameter ?lang=
    let query_lang = req.uri().query().and_then(|q| {
        q.split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(k, _)| *k == "lang")
            .map(|(_, v)| v.to_string())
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
                .unwrap_or_else(|| crate::translator::DEFAULT_LOCALE.to_string())
        } else {
            crate::translator::DEFAULT_LOCALE.to_string()
        };

    req.extensions_mut().insert(Locale(detected));
    next.run(req).await
}
