//! Internationalization (i18n) and Localization for Syathir Framework.
//!
//! Provides:
//! - JSON translation catalog with dot-notation support (`auth.failed`)
//! - Parameter interpolation (`:attribute`, `:min`)
//! - Pluralization helper (`choice`)
//! - HTTP locale detection middleware from `Accept-Language` or `?lang=`

#![forbid(unsafe_code)]

pub mod locale;
pub mod middleware;
pub mod translator;

pub use locale::{parse_accept_language, Locale};
pub use middleware::locale_middleware;
pub use translator::Translator;
