//! Typed Inertia.js protocol header constants.

use axum::http::HeaderName;

/// `X-Inertia`: Sent by client on Inertia requests (`true`), sent by server on Inertia responses.
pub static X_INERTIA: HeaderName = HeaderName::from_static("x-inertia");

/// `X-Inertia-Version`: Server asset version. Checked on GET requests for 409 Conflict mismatch.
pub static X_INERTIA_VERSION: HeaderName = HeaderName::from_static("x-inertia-version");

/// `X-Inertia-Location`: URL to trigger client-side hard window reload (409 Conflict or external redirect).
pub static X_INERTIA_LOCATION: HeaderName = HeaderName::from_static("x-inertia-location");

/// `X-Inertia-Partial-Data`: Comma-separated list of props to reload during partial reloads.
pub static X_INERTIA_PARTIAL_DATA: HeaderName = HeaderName::from_static("x-inertia-partial-data");

/// `X-Inertia-Partial-Component`: Target component name for partial reloads.
pub static X_INERTIA_PARTIAL_COMPONENT: HeaderName =
    HeaderName::from_static("x-inertia-partial-component");

/// `X-Inertia-Partial-Except`: Comma-separated list of props to exclude during partial reloads (Inertia v2).
pub static X_INERTIA_PARTIAL_EXCEPT: HeaderName =
    HeaderName::from_static("x-inertia-partial-except");

/// `X-Inertia-Reset`: Comma-separated list of props to reset instead of merge (Inertia v2).
pub static X_INERTIA_RESET: HeaderName = HeaderName::from_static("x-inertia-reset");
