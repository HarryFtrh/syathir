//! O(1) Keyset Cursor Pagination primitives (zero `OFFSET`, zero `COUNT(*)`).
//!
//! Designed for billion-row tables indexed on `(date_col DESC, id DESC)`.

use serde::{Deserialize, Serialize};

/// Query parameters for keyset cursor pagination with date-range filtering.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CursorQuery {
    pub cursor_date: Option<String>,
    pub cursor_id: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub limit: Option<i64>,
}

impl CursorQuery {
    /// Returns a safe page size clamped between `1` and `max_limit` (default `50`).
    pub fn clamped_limit(&self, default_limit: i64, max_limit: i64) -> i64 {
        self.limit.unwrap_or(default_limit).clamp(1, max_limit.max(1))
    }

    /// Returns `clamped_limit + 1` so callers can detect `has_more` without a `COUNT(*)` scan.
    pub fn fetch_limit(&self, default_limit: i64, max_limit: i64) -> i64 {
        self.clamped_limit(default_limit, max_limit).saturating_add(1)
    }

    /// Returns `Some((cursor_date, cursor_id))` when both cursor fields are present and non-empty.
    pub fn cursor_pair(&self) -> Option<(&str, i64)> {
        let d = self.cursor_date.as_deref().filter(|s| !s.is_empty())?;
        let id = self.cursor_id?;
        Some((d, id))
    }
}

/// Cursor bookmark pointing to the last item of a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPoint {
    pub cursor_date: Option<String>,
    pub cursor_id: Option<i64>,
}

/// Paginated response envelope for O(1) keyset cursor queries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    pub has_more: bool,
    pub next_cursor: Option<CursorPoint>,
    pub limit: i64,
}

impl<T> CursorPage<T> {
    /// Builds a [`CursorPage`] from an oversampled vector fetched with `LIMIT (limit + 1)`.
    pub fn from_oversampled<F>(mut rows: Vec<T>, limit: i64, extract_cursor: F) -> Self
    where
        F: Fn(&T) -> CursorPoint,
    {
        let lim = limit.max(1) as usize;
        let has_more = rows.len() > lim;
        if has_more {
            rows.truncate(lim);
        }
        let next_cursor = if has_more {
            rows.last().map(extract_cursor)
        } else {
            None
        };
        Self {
            items: rows,
            has_more,
            next_cursor,
            limit: lim as i64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cursor_query_clamping_and_fetch_limit() {
        let q = CursorQuery {
            limit: Some(9999),
            ..Default::default()
        };
        assert_eq!(q.clamped_limit(50, 200), 200);
        assert_eq!(q.fetch_limit(50, 200), 201);

        let q_zero = CursorQuery {
            limit: Some(0),
            ..Default::default()
        };
        assert_eq!(q_zero.clamped_limit(50, 200), 1);
    }

    #[test]
    fn test_cursor_page_from_oversampled() {
        let rows = vec![("2026-12-04", 10), ("2026-12-03", 9), ("2026-12-02", 8)];
        let page = CursorPage::from_oversampled(rows, 2, |&(d, id)| CursorPoint {
            cursor_date: Some(d.to_string()),
            cursor_id: Some(id),
        });
        assert!(page.has_more);
        assert_eq!(page.items.len(), 2);
        assert_eq!(
            page.next_cursor,
            Some(CursorPoint {
                cursor_date: Some("2026-12-03".to_string()),
                cursor_id: Some(9),
            })
        );
    }

    #[test]
    fn test_cursor_page_last_page() {
        let rows = vec![("2026-12-04", 10)];
        let page = CursorPage::from_oversampled(rows, 2, |&(d, id)| CursorPoint {
            cursor_date: Some(d.to_string()),
            cursor_id: Some(id),
        });
        assert!(!page.has_more);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.next_cursor, None);
    }
}
