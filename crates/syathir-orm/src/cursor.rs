use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CursorQuery {
    pub cursor_date: Option<String>,
    pub cursor_id: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub limit: Option<i64>,
}

impl CursorQuery {

    pub fn clamped_limit(&self, default_limit: i64, max_limit: i64) -> i64 {
        self.limit.unwrap_or(default_limit).clamp(1, max_limit.max(1))
    }

    pub fn fetch_limit(&self, default_limit: i64, max_limit: i64) -> i64 {
        self.clamped_limit(default_limit, max_limit).saturating_add(1)
    }

    pub fn cursor_pair(&self) -> Option<(&str, i64)> {
        let d = self.cursor_date.as_deref().filter(|s| !s.is_empty())?;
        let id = self.cursor_id?;
        Some((d, id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPoint {
    pub cursor_date: Option<String>,
    pub cursor_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    pub has_more: bool,
    pub next_cursor: Option<CursorPoint>,
    pub limit: i64,
}

impl<T> CursorPage<T> {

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

/// Direction for keyset cursor pagination over materialized prefix-search hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorDirection {
    Desc,
    Asc,
}

/// Build a planner-proof `WITH hits AS MATERIALIZED (...)` SQL query for prefix search
/// on multi-million-row tables (requires a `LOWER(search_col) text_pattern_ops` index).
///
/// Bound parameter order:
/// - `$1`: `Option<i64>` cursor (`before_id` for `Desc`, `after_id` for `Asc`)
/// - `$2`: `String` lowercase prefix (`format!("{}%", term.to_lowercase())`)
/// - `$3`: `i64` page limit
pub fn build_materialized_prefix_ids_sql(
    table: &str,
    id_col: &str,
    search_col: &str,
    direction: CursorDirection,
    soft_delete_col: Option<&str>,
    cte_cap: usize,
) -> std::result::Result<String, &'static str> {
    fn is_safe_ident(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !s.as_bytes()[0].is_ascii_digit()
    }

    if !is_safe_ident(table) || !is_safe_ident(id_col) || !is_safe_ident(search_col) {
        return Err("invalid SQL identifier");
    }
    let soft_filter = match soft_delete_col {
        Some(col) => {
            if !is_safe_ident(col) {
                return Err("invalid soft-delete column identifier");
            }
            format!("{col} IS NULL AND ")
        }
        None => String::new(),
    };
    let cap = cte_cap.clamp(10, 5000);
    let (cmp, order) = match direction {
        CursorDirection::Desc => ("<", "DESC"),
        CursorDirection::Asc => (">", "ASC"),
    };

    Ok(format!(
        "WITH hits AS MATERIALIZED ( \
            SELECT {id_col} FROM {table} \
            WHERE {soft_filter}LOWER({search_col}) LIKE $2 \
            ORDER BY LOWER({search_col}) ASC LIMIT {cap} \
         ) \
         SELECT {id_col} FROM hits \
         WHERE ($1::bigint IS NULL OR {id_col} {cmp} $1) \
         ORDER BY {id_col} {order} LIMIT $3"
    ))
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

    #[test]
    fn test_materialized_prefix_ids_sql_desc_and_asc() {
        let sql = build_materialized_prefix_ids_sql(
            "sales_orders",
            "id",
            "so_no",
            CursorDirection::Desc,
            Some("deleted_at"),
            500,
        )
        .unwrap();
        assert!(sql.contains("WITH hits AS MATERIALIZED"));
        assert!(sql.contains("deleted_at IS NULL AND LOWER(so_no) LIKE $2"));
        assert!(sql.contains("ORDER BY LOWER(so_no) ASC LIMIT 500"));
        assert!(sql.contains("id < $1"));
        assert!(sql.contains("ORDER BY id DESC LIMIT $3"));

        let asc = build_materialized_prefix_ids_sql(
            "customers",
            "id",
            "customer_code",
            CursorDirection::Asc,
            None,
            250,
        )
        .unwrap();
        assert!(asc.contains("id > $1"));
        assert!(asc.contains("ORDER BY id ASC LIMIT $3"));

        assert!(build_materialized_prefix_ids_sql(
            "customers; DROP TABLE users",
            "id",
            "customer_code",
            CursorDirection::Asc,
            None,
            500,
        )
        .is_err());
    }
}
