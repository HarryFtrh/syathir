pub mod format;
pub mod locale;
pub mod translator;

pub use format::{format_currency, format_currency_with, format_int, format_number, CurrencySpec};
pub use locale::{parse_accept_language, Locale};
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
            .unwrap_or_else(|| {
                let default_loc = parts
                    .extensions
                    .get::<std::sync::Arc<crate::AppState>>()
                    .map(|state| state.app_config.i18n.default_locale.clone())
                    .unwrap_or_else(|| crate::I18nConfig::default().default_locale);
                Locale::new(default_loc)
            }))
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
