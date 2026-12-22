pub mod format;
pub mod locale;
pub mod translator;

pub use format::{format_currency, format_currency_with, format_int, format_number, CurrencySpec};
pub use locale::{parse_accept_language, Locale};
pub use translator::Translator;

use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Locale {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<Locale>()
            .cloned()
            .unwrap_or_else(|| {
                let default_loc = parts
                    .extensions
                    .get::<std::sync::Arc<syathir_core::AppState>>()
                    .map(|state| state.app_config.i18n.default_locale.clone())
                    .unwrap_or_else(|| syathir_core::I18nConfig::default().default_locale);
                Locale::new(default_loc)
            }))
    }
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Translator {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Translator>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Translator extension missing — call app.with_i18n(translator)",
        ))
    }
}

pub async fn locale_middleware(mut req: Request, next: Next) -> Response {
    let query_lang = req.uri().query().and_then(|q| {
        q.split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(k, _)| *k == "lang")
            .map(|(_, v)| v.trim())
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 16
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
            .map(|v| v.split(['-', '_']).next().unwrap_or(v).to_lowercase())
            .filter(|v| !v.is_empty())
    });

    let default_locale = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.i18n.default_locale.clone())
        .unwrap_or_else(|| syathir_core::env_or("APP_LOCALE", translator::DEFAULT_LOCALE));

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

    if let Ok(val) = HeaderValue::from_str(&detected) {
        response
            .headers_mut()
            .entry(header::CONTENT_LANGUAGE)
            .or_insert(val);
    }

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
