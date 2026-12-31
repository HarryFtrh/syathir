use std::collections::HashMap;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use serde::{Deserialize, Serialize};

/// Enumeration of `SortDirection` variants for params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

/// Request or input payload `PaginationParams` for params.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaginationParams {
    #[serde(default = "default_page")]
    pub page: u64,

    #[serde(default = "default_per_page")]
    pub per_page: u64,

    pub sort: Option<String>,

    #[serde(default)]
    pub direction: SortDirection,

    #[serde(default)]
    pub filter: HashMap<String, String>,
}

fn default_page() -> u64 {
    1
}

fn default_per_page() -> u64 {
    syathir_core::env_parse("PAGINATION_DEFAULT_PER_PAGE", 15u64)
        .unwrap_or(15)
        .max(1)
}

impl Default for PaginationParams {
    fn default() -> Self {
        Self {
            page: 1,
            per_page: default_per_page(),
            sort: None,
            direction: SortDirection::Asc,
            filter: HashMap::new(),
        }
    }
}

impl PaginationParams {
    pub fn offset(&self) -> u64 {
        self.page.saturating_sub(1).saturating_mul(self.per_page)
    }

    pub fn limit(&self) -> u64 {
        self.per_page
    }

    pub fn safe_limit(&self) -> u64 {
        let max = syathir_core::env_parse("PAGINATION_MAX_PER_PAGE", 100u64)
            .unwrap_or(100)
            .max(1);
        self.limit_capped(max)
    }

    pub fn limit_capped(&self, max_limit: u64) -> u64 {
        self.per_page.clamp(1, max_limit.max(1))
    }

    pub fn safe_offset(&self) -> u64 {
        let max = syathir_core::env_parse("PAGINATION_MAX_PER_PAGE", 100u64)
            .unwrap_or(100)
            .max(1);
        self.safe_offset_capped(max)
    }

    pub fn safe_offset_capped(&self, max_limit: u64) -> u64 {
        let per_page = self.limit_capped(max_limit);
        self.page.saturating_sub(1).saturating_mul(per_page)
    }

    pub fn filter_val(&self, key: &str) -> Option<&str> {
        self.filter.get(key).map(std::string::String::as_str)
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

        let default_per_page = syathir_core::env_parse("PAGINATION_DEFAULT_PER_PAGE", 15u64)
            .unwrap_or(15)
            .max(1);
        let max_per_page = syathir_core::env_parse("PAGINATION_MAX_PER_PAGE", 100u64)
            .unwrap_or(100)
            .max(1);

        let mut page = 1u64;
        let mut per_page = default_per_page.clamp(1, max_per_page);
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
                        per_page = pp.clamp(1, max_per_page);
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
