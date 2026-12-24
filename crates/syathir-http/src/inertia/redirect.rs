use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};

use super::extractor::Inertia;
use super::headers::{X_INERTIA, X_INERTIA_LOCATION};

fn sanitize_redirect_target(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| !(0x20..0x7f).contains(&b))
        || trimmed.starts_with("//")
        || trimmed.starts_with("/\\")
    {
        return "/";
    }
    if trimmed.starts_with('/') || trimmed.starts_with("https://") || trimmed.starts_with("http://")
    {
        trimmed
    } else {
        "/"
    }
}

impl Inertia {
    pub fn location(&self, url: impl Into<String>) -> Response {
        let raw = url.into();
        let target = sanitize_redirect_target(&raw);

        if self.is_inertia {
            Self::hard_location(target)
        } else {
            let mut res = StatusCode::FOUND.into_response();
            let val =
                HeaderValue::try_from(target).unwrap_or_else(|_| HeaderValue::from_static("/"));
            res.headers_mut().insert(header::LOCATION, val);
            res
        }
    }

    pub fn hard_location(url: &str) -> Response {
        let target = sanitize_redirect_target(url);
        let mut res = Response::builder()
            .status(StatusCode::CONFLICT)
            .header(header::VARY, "X-Inertia")
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

        res.headers_mut()
            .insert(&X_INERTIA, HeaderValue::from_static("true"));
        let val = HeaderValue::try_from(target).unwrap_or_else(|_| HeaderValue::from_static("/"));
        res.headers_mut().insert(&X_INERTIA_LOCATION, val);
        res
    }

    pub fn redirect(&self, url: impl Into<String>) -> Response {
        let raw = url.into();
        let target = sanitize_redirect_target(&raw);

        let status = match self.method {
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE => StatusCode::SEE_OTHER,
            _ => StatusCode::FOUND,
        };

        let mut res = Response::builder()
            .status(status)
            .header(header::VARY, "X-Inertia")
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

        let val = HeaderValue::try_from(target).unwrap_or_else(|_| HeaderValue::from_static("/"));
        res.headers_mut().insert(header::LOCATION, val);

        if self.is_inertia {
            res.headers_mut()
                .insert(&X_INERTIA, HeaderValue::from_static("true"));
        }

        res
    }
}
