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
}
