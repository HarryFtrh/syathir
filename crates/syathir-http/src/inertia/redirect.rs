use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};

use super::extractor::Inertia;
use super::headers::{X_INERTIA, X_INERTIA_LOCATION};

fn sanitize_redirect_target(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| b <= 0x1f || b == 0x7f)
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

    /// Redirect (`303 See Other` for mutating methods, `302 Found` for GET) while attaching
    /// an HMAC-signed, single-use flash message cookie (`props.flash.<key>`).
    pub fn redirect_with_flash(
        &self,
        url: impl Into<String>,
        key: impl Into<String>,
        value: impl serde::Serialize,
    ) -> Response {
        let payload = super::flash::FlashPayload::new().with_message(key, value);
        self.redirect_with_payload(url, payload)
    }

    /// Redirect while attaching an HMAC-signed, single-use validation error bag (`props.errors`).
    pub fn redirect_with_errors(
        &self,
        url: impl Into<String>,
        errors: std::collections::BTreeMap<String, Vec<String>>,
    ) -> Response {
        let payload = super::flash::FlashPayload::new().with_errors(errors);
        self.redirect_with_payload(url, payload)
    }

    /// Redirect while attaching a custom [`super::flash::FlashPayload`].
    pub fn redirect_with_payload(
        &self,
        url: impl Into<String>,
        payload: super::flash::FlashPayload,
    ) -> Response {
        let mut res = self.redirect(url);
        if !payload.is_empty() {
            if let Some(key_ring) = super::flash::resolve_flash_key_ring() {
                if let Ok(cookie) = super::flash::encode_flash_cookie(
                    payload,
                    key_ring.primary_bytes(),
                    super::flash::DEFAULT_FLASH_TTL_SECS,
                    false,
                ) {
                    if let Ok(val) = HeaderValue::from_str(&cookie) {
                        res.headers_mut().append(header::SET_COOKIE, val);
                    }
                }
            }
        }
        res
    }
}
