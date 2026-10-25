//! Strongly-typed query string extractor for pagination, sorting, and field filtering.

use std::collections::HashMap;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use serde::{Deserialize, Serialize};

/// Direction of sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

/// Standardized query parameters for paginated and filtered list endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaginationParams {
    /// 1-indexed page number (default: 1)
    #[serde(default = "default_page")]
    pub page: u64,
    /// Number of records per page (default: 15, max: 100)
    #[serde(default = "default_per_page")]
    pub per_page: u64,
    /// Column or field to sort by
    pub sort: Option<String>,
    /// Sort direction (Asc or Desc)
    #[serde(default)]
    pub direction: SortDirection,
    /// Map of key-value filters extracted from `filter[key]=val`
    #[serde(default)]
    pub filter: HashMap<String, String>,
}

fn default_page() -> u64 {
    1
}

fn default_per_page() -> u64 {
    15
}

impl Default for PaginationParams {
    fn default() -> Self {
        Self {
            page: 1,
            per_page: 15,
            sort: None,
            direction: SortDirection::Asc,
            filter: HashMap::new(),
        }
    }
}

impl PaginationParams {
    /// SQL `OFFSET` calculation for database queries (overflow-safe).
    pub fn offset(&self) -> u64 {
        self.page.saturating_sub(1).saturating_mul(self.per_page)
    }

    /// SQL `LIMIT` value for database queries.
    pub fn limit(&self) -> u64 {
        self.per_page
    }

    /// Returns `per_page` clamped to a safe maximum (default: 100) to prevent volumetric OOM queries.
    pub fn safe_limit(&self) -> u64 {
        self.limit_capped(100)
    }

    /// Returns `per_page` clamped to a custom maximum limit.
    pub fn limit_capped(&self, max_limit: u64) -> u64 {
        self.per_page.clamp(1, max_limit.max(1))
    }

    /// Returns the offset computed with `safe_limit()`.
    pub fn safe_offset(&self) -> u64 {
        self.safe_offset_capped(100)
    }

    /// Returns the offset computed with a custom maximum limit.
    pub fn safe_offset_capped(&self, max_limit: u64) -> u64 {
        let per_page = self.limit_capped(max_limit);
        self.page.saturating_sub(1).saturating_mul(per_page)
    }

    /// Retrieve filter value for a specific field name.
    pub fn filter_val(&self, key: &str) -> Option<&str> {
        self.filter.get(key).map(|s| s.as_str())
    }
}

fn url_decode(input: &str) -> String {
    let mut out = Vec::with_capacity(input.len());
    let bytes = input.replace('+', " ").into_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..=i + 2]).unwrap_or(""), 16)
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

impl<S> FromRequestParts<S> for PaginationParams
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let query_str = parts.uri.query().unwrap_or("");

        let mut page = 1u64;
        let mut per_page = 15u64;
        let mut sort = None;
        let mut direction = SortDirection::Asc;
        let mut filter = HashMap::new();

        for pair in query_str.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_k, raw_v) = if let Some((k, v)) = pair.split_once('=') {
                (k, v)
            } else {
                (pair, "")
            };

            let key = url_decode(raw_k);
            let val = url_decode(raw_v);

            match key.as_str() {
                "page" => {
                    if let Ok(p) = val.parse::<u64>() {
                        page = p.max(1);
                    }
                }
                "per_page" | "limit" => {
                    if let Ok(pp) = val.parse::<u64>() {
                        per_page = pp.clamp(1, 100);
                    }
                }
                "sort" => {
                    if let Some(stripped) = val.strip_prefix('-') {
                        sort = Some(stripped.to_string());
                        direction = SortDirection::Desc;
                    } else if let Some(stripped) = val.strip_prefix('+') {
                        sort = Some(stripped.to_string());
                        direction = SortDirection::Asc;
                    } else {
                        sort = Some(val);
                    }
                }
                "direction" => {
                    if val.eq_ignore_ascii_case("desc") {
                        direction = SortDirection::Desc;
                    } else {
                        direction = SortDirection::Asc;
                    }
                }
                _ => {
                    if let Some(field) = key
                        .strip_prefix("filter[")
                        .and_then(|k| k.strip_suffix(']'))
                    {
                        // Guard against query string cardinality and memory explosion
                        if filter.len() < 50 && field.len() <= 64 && val.len() <= 256 {
                            filter.insert(field.to_string(), val);
                        }
                    }
                }
            }
        }

        Ok(Self {
            page,
            per_page,
            sort,
            direction,
            filter,
        })
    }
}
