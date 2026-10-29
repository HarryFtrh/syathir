//! Paginated response and metadata structures.

use serde::{Deserialize, Serialize};

/// Standard pagination metadata payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaginationMeta {
    pub current_page: u64,
    pub per_page: u64,
    pub total: u64,
    pub last_page: u64,
    pub from: Option<u64>,
    pub to: Option<u64>,
}

impl PaginationMeta {
    /// Generate an RFC 8288 `Link` header value for the given base URI.
    ///
    /// Formats relations according to standard: `first`, `prev`, `next`, `last`.
    /// Example: `<https://api.example.com/items?page=1>; rel="first", <https://api.example.com/items?page=2>; rel="next"`
    pub fn to_rfc8288_link_header(&self, base_uri: &str) -> String {
        let sep = if base_uri.contains('?') { '&' } else { '?' };
        let mut links = Vec::new();

        // 1. first
        links.push(format!("<{}{sep}page=1>; rel=\"first\"", base_uri));

        // 2. prev
        if self.current_page > 1 {
            links.push(format!(
                "<{}{sep}page={}>; rel=\"prev\"",
                base_uri,
                self.current_page.saturating_sub(1)
            ));
        }

        // 3. next
        if self.current_page < self.last_page {
            links.push(format!(
                "<{}{sep}page={}>; rel=\"next\"",
                base_uri,
                self.current_page.saturating_add(1)
            ));
        }

        // 4. last
        links.push(format!(
            "<{}{sep}page={}>; rel=\"last\"",
            base_uri, self.last_page
        ));

        links.join(", ")
    }
}

/// Standard envelope for paginated JSON API responses.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaginatedResponse<T> {
    pub success: bool,
    pub data: Vec<T>,
    pub meta: PaginationMeta,
}

impl<T> PaginatedResponse<T> {
    /// Constructs a standardized paginated response.
    pub fn new(items: Vec<T>, page: u64, per_page: u64, total: u64) -> Self {
        let safe_per_page = per_page.max(1);
        let last_page = total.div_ceil(safe_per_page).max(1);
        let count = items.len() as u64;
        let from = if count > 0 {
            Some(page.saturating_sub(1).saturating_mul(safe_per_page).saturating_add(1))
        } else {
            None
        };
        let to = from.map(|f| f.saturating_add(count).saturating_sub(1));

        Self {
            success: true,
            data: items,
            meta: PaginationMeta {
                current_page: page,
                per_page: safe_per_page,
                total,
                last_page,
                from,
                to,
            },
        }
    }

    /// Converts into an Axum [`Response`] containing JSON payload and standard RFC 8288 `Link` header.
    pub fn into_response_with_link(self, base_uri: &str) -> axum::response::Response
    where
        T: Serialize,
    {
        use axum::http::{header, HeaderValue, StatusCode};
        use axum::response::IntoResponse;

        let link_val = self.meta.to_rfc8288_link_header(base_uri);
        let mut resp = (StatusCode::OK, axum::Json(self)).into_response();
        if let Ok(hdr) = HeaderValue::from_str(&link_val) {
            resp.headers_mut().insert(header::LINK, hdr);
        }
        resp
    }
}

impl<T: Serialize> axum::response::IntoResponse for PaginatedResponse<T> {
    fn into_response(self) -> axum::response::Response {
        (axum::http::StatusCode::OK, axum::Json(self)).into_response()
    }
}
