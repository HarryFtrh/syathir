//! Internationalization (i18n) and Localization for Syathir Framework.
//!
//! Provides:
//! - JSON translation catalog with dot-notation support (`auth.failed`)
//! - Parameter interpolation (`:attribute`, `:min`)
//! - Pluralization helper (`choice`)
//! - HTTP locale detection middleware from `Accept-Language` or `?lang=`


pub mod format;
pub mod locale;
#[cfg(feature = "http")]
pub mod middleware;
pub mod translator;

pub use format::{format_currency, format_int, format_number};
pub use locale::{parse_accept_language, Locale};
#[cfg(feature = "http")]
pub use middleware::locale_middleware;
pub use translator::Translator;

#[cfg(feature = "http")]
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
            .unwrap_or_else(|| Locale::new("en")))
    }
}

#[cfg(feature = "http")]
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
