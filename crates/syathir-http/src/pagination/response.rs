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
        let last_page = ((total + per_page.saturating_sub(1)) / per_page.max(1)).max(1);
        let count = items.len() as u64;
        let from = if count > 0 {
            Some((page.saturating_sub(1) * per_page) + 1)
        } else {
            None
        };
        let to = from.map(|f| f + count - 1);

        Self {
            success: true,
            data: items,
            meta: PaginationMeta {
                current_page: page,
                per_page,
                total,
                last_page,
                from,
                to,
            },
        }
    }
}
