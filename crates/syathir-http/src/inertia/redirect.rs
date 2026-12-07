//! Smart redirect and location response abstractions for Inertia.js.

use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};

use super::extractor::Inertia;
use super::headers::{X_INERTIA, X_INERTIA_LOCATION};

impl Inertia {
    /// Perform a location response instructing the browser to execute a hard window reload.
    ///
    /// - For Inertia requests: Returns HTTP 409 Conflict with header `X-Inertia-Location: <url>`.
    /// - For standard browser visits: Returns a standard HTTP 302 redirect.
    pub fn location(&self, url: impl Into<String>) -> Response {
        let target = url.into();

        if self.is_inertia {
            Self::hard_location(&target)
        } else {
            let mut res = StatusCode::FOUND.into_response();
            if let Ok(val) = HeaderValue::try_from(target) {
                res.headers_mut().insert(header::LOCATION, val);
            }
            res
        }
    }

    /// Hard location response (409 Conflict + X-Inertia-Location) regardless of request context.
    pub fn hard_location(url: &str) -> Response {
        let mut res = Response::builder()
            .status(StatusCode::CONFLICT)
            .header(header::VARY, "X-Inertia")
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

        res.headers_mut()
            .insert(&X_INERTIA, HeaderValue::from_static("true"));
        if let Ok(val) = HeaderValue::try_from(url) {
            res.headers_mut().insert(&X_INERTIA_LOCATION, val);
        }
        res
    }

    /// Smart redirect adhering to Inertia protocol semantics.
    ///
    /// Per Inertia specification:
    /// - Mutating HTTP methods (`POST`, `PUT`, `PATCH`, `DELETE`) MUST redirect via HTTP 303 See Other
    ///   so that the client is guaranteed to follow the redirect using a `GET` request.
    /// - Standard requests receive an appropriate redirect status.
    pub fn redirect(&self, url: impl Into<String>) -> Response {
        let target = url.into();

        let status = match self.method {
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE => StatusCode::SEE_OTHER,
            _ => StatusCode::FOUND,
        };

        let mut res = Response::builder()
            .status(status)
            .header(header::VARY, "X-Inertia")
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

        if let Ok(val) = HeaderValue::try_from(target) {
            res.headers_mut().insert(header::LOCATION, val);
        }

        if self.is_inertia {
            res.headers_mut()
                .insert(&X_INERTIA, HeaderValue::from_static("true"));
        }

        res
    }
}
