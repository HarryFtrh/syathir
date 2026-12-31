use serde::de::DeserializeOwned;
use std::borrow::Cow;

use crate::clickhouse::client::{is_valid_sql_ident, ClickHouseClient};

/// Converts a Rust value into a typed ClickHouse HTTP query parameter (`{name:Type}`).
pub trait IntoClickHouseParam {
    fn clickhouse_type(&self) -> &'static str;
    fn clickhouse_value(&self) -> String;
}

impl<T: IntoClickHouseParam + ?Sized> IntoClickHouseParam for &T {
    fn clickhouse_type(&self) -> &'static str {
        (*self).clickhouse_type()
    }
    fn clickhouse_value(&self) -> String {
        (*self).clickhouse_value()
    }
}

impl IntoClickHouseParam for str {
    fn clickhouse_type(&self) -> &'static str {
        "String"
    }
    fn clickhouse_value(&self) -> String {
        self.to_string()
    }
}

impl IntoClickHouseParam for String {
    fn clickhouse_type(&self) -> &'static str {
        "String"
    }
    fn clickhouse_value(&self) -> String {
        self.clone()
    }
}

impl IntoClickHouseParam for Cow<'_, str> {
    fn clickhouse_type(&self) -> &'static str {
        "String"
    }
    fn clickhouse_value(&self) -> String {
        self.as_ref().to_string()
    }
}

impl IntoClickHouseParam for bool {
    fn clickhouse_type(&self) -> &'static str {
        "Bool"
    }
    fn clickhouse_value(&self) -> String {
        if *self {
            "true".to_string()
        } else {
            "false".to_string()
        }
    }
}

macro_rules! impl_ch_int_param {
    ($ch_type:literal => $($ty:ty),* $(,)?) => {
        $(
            impl IntoClickHouseParam for $ty {
                fn clickhouse_type(&self) -> &'static str {
                    $ch_type
                }
                fn clickhouse_value(&self) -> String {
                    self.to_string()
                }
            }
        )*
    };
}

impl_ch_int_param!("Int64" => i8, i16, i32, i64, isize);
impl_ch_int_param!("UInt64" => u8, u16, u32, u64, usize);

impl IntoClickHouseParam for f32 {
    fn clickhouse_type(&self) -> &'static str {
        "Float64"
    }
    fn clickhouse_value(&self) -> String {
        self.to_string()
    }
}

impl IntoClickHouseParam for f64 {
    fn clickhouse_type(&self) -> &'static str {
        "Float64"
    }
    fn clickhouse_value(&self) -> String {
        self.to_string()
    }
}

/// `ClickHouseQuery` type for query.
#[derive(Clone)]
pub struct ClickHouseQuery<'a> {
    client: &'a ClickHouseClient,
    table: String,
    select_cols: Vec<String>,
    wheres: Vec<String>,
    params: Vec<(String, String)>,
    group_by: Vec<String>,
    order_by: Vec<(String, &'static str)>,
    limit: Option<u64>,
    offset: Option<u64>,
    invalid: bool,
}

fn is_valid_ch_ident_or_dotted(s: &str) -> bool {
    !s.is_empty() && s.split('.').all(is_valid_sql_ident)
}

fn validate_select_expr(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }
    if trimmed == "*" {
        return Some("*".to_string());
    }
    // Optional `AS <alias>` suffix (case-insensitive)
    let (lhs, alias) = {
        let upper = trimmed.to_ascii_uppercase();
        if let Some(pos) = upper.rfind(" AS ") {
            let a = trimmed[pos + 4..].trim();
            if !is_valid_sql_ident(a) {
                return None;
            }
            (trimmed[..pos].trim(), Some(a))
        } else {
            (trimmed, None)
        }
    };

    // Case 1: plain identifier (`col` or `table.col`)
    let canonical_lhs = if is_valid_ch_ident_or_dotted(lhs) {
        lhs.to_string()
    } else if let (Some(open), Some(close)) = (lhs.find('('), lhs.rfind(')')) {
        // Case 2: strictly allowlisted aggregate function `agg(*)` or `agg(col)`
        if close != lhs.len() - 1 || open == 0 {
            return None;
        }
        let func = lhs[..open].trim();
        let arg = lhs[open + 1..close].trim();
        let func_lower = func.to_ascii_lowercase();
        let allowed_func = match func_lower.as_str() {
            "count" => "count",
            "sum" => "sum",
            "avg" => "avg",
            "min" => "min",
            "max" => "max",
            "uniq" => "uniq",
            "uniqexact" => "uniqExact",
            "any" => "any",
            _ => return None,
        };
        if arg.is_empty() && allowed_func == "count" {
            "count()".to_string()
        } else if arg == "*" && allowed_func == "count" {
            "count(*)".to_string()
        } else if is_valid_ch_ident_or_dotted(arg) {
            format!("{allowed_func}({arg})")
        } else {
            return None;
        }
    } else {
        return None;
    };

    match alias {
        Some(a) => Some(format!("{canonical_lhs} AS {a}")),
        None => Some(canonical_lhs),
    }
}

impl<'a> ClickHouseQuery<'a> {
    pub fn new(client: &'a ClickHouseClient, table: impl Into<String>) -> Self {
        let t = table.into();
        let invalid = !is_valid_sql_ident(&t);
        Self {
            client,
            table: t,
            select_cols: Vec::new(),
            wheres: Vec::new(),
            params: Vec::new(),
            group_by: Vec::new(),
            order_by: Vec::new(),
            limit: None,
            offset: None,
            invalid,
        }
    }

    pub fn select(mut self, cols: &[&str]) -> Self {
        for c in cols {
            match validate_select_expr(c) {
                Some(valid) => self.select_cols.push(valid),
                None => self.invalid = true,
            }
        }
        self
    }

    fn push_cmp(mut self, col: &str, op: &str, val: impl IntoClickHouseParam) -> Self {
        if !is_valid_sql_ident(col) {
            self.invalid = true;
            return self;
        }
        let pname = format!("p{}", self.params.len());
        let ty = val.clickhouse_type();
        self.wheres.push(format!("{col} {op} {{{pname}:{ty}}}"));
        self.params.push((pname, val.clickhouse_value()));
        self
    }

    pub fn where_eq(self, col: &str, val: impl IntoClickHouseParam) -> Self {
        self.push_cmp(col, "=", val)
    }

    pub fn where_ne(self, col: &str, val: impl IntoClickHouseParam) -> Self {
        self.push_cmp(col, "!=", val)
    }

    pub fn where_gt(self, col: &str, val: impl IntoClickHouseParam) -> Self {
        self.push_cmp(col, ">", val)
    }

    pub fn where_gte(self, col: &str, val: impl IntoClickHouseParam) -> Self {
        self.push_cmp(col, ">=", val)
    }

    pub fn where_lt(self, col: &str, val: impl IntoClickHouseParam) -> Self {
        self.push_cmp(col, "<", val)
    }

    pub fn where_lte(self, col: &str, val: impl IntoClickHouseParam) -> Self {
        self.push_cmp(col, "<=", val)
    }

    pub fn where_in<I, S>(mut self, col: &str, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: IntoClickHouseParam,
    {
        if !is_valid_sql_ident(col) {
            self.invalid = true;
            return self;
        }
        let mut placeholders = Vec::new();
        for v in values {
            let pname = format!("p{}", self.params.len());
            let ty = v.clickhouse_type();
            placeholders.push(format!("{{{pname}:{ty}}}"));
            self.params.push((pname, v.clickhouse_value()));
        }
        if placeholders.is_empty() {
            self.wheres.push("1 = 0".to_string());
        } else {
            self.wheres
                .push(format!("{col} IN ({})", placeholders.join(", ")));
        }
        self
    }

    pub fn group_by(mut self, cols: &[&str]) -> Self {
        for c in cols {
            if is_valid_sql_ident(c) {
                self.group_by.push((*c).to_string());
            } else {
                self.invalid = true;
            }
        }
        self
    }

    pub fn order_by_asc(mut self, col: &str) -> Self {
        if is_valid_sql_ident(col) {
            self.order_by.push((col.to_string(), "ASC"));
        } else {
            self.invalid = true;
        }
        self
    }

    pub fn order_by_desc(mut self, col: &str) -> Self {
        if is_valid_sql_ident(col) {
            self.order_by.push((col.to_string(), "DESC"));
        } else {
            self.invalid = true;
        }
        self
    }

    pub fn limit(mut self, limit: u64) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn to_sql_and_params(&self) -> (String, Vec<(String, String)>) {
        if self.invalid {
            return ("SELECT 1 WHERE 1 = 0".to_string(), Vec::new());
        }
        let cols = if self.select_cols.is_empty() {
            "*".to_string()
        } else {
            self.select_cols.join(", ")
        };
        let mut sql = format!("SELECT {cols} FROM {}", self.table);
        if !self.wheres.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&self.wheres.join(" AND "));
        }
        if !self.group_by.is_empty() {
            sql.push_str(" GROUP BY ");
            sql.push_str(&self.group_by.join(", "));
        }
        if !self.order_by.is_empty() {
            let ord: Vec<String> = self
                .order_by
                .iter()
                .map(|(c, d)| format!("{c} {d}"))
                .collect();
            sql.push_str(" ORDER BY ");
            sql.push_str(&ord.join(", "));
        }
        if let Some(lim) = self.limit {
            sql.push_str(&format!(" LIMIT {lim}"));
        }
        if let Some(off) = self.offset {
            sql.push_str(&format!(" OFFSET {off}"));
        }
        (sql, self.params.clone())
    }

    pub async fn get<T: DeserializeOwned>(&self) -> syathir_core::Result<Vec<T>> {
        if self.invalid {
            return Err(syathir_core::SyathirError::Validation(
                "Invalid identifier in ClickHouse query".into(),
            ));
        }
        let (sql, owned_params) = self.to_sql_and_params();
        let refs: Vec<(&str, &str)> = owned_params
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.client.query(&sql, &refs).await
    }

    pub async fn first<T: DeserializeOwned>(self) -> syathir_core::Result<Option<T>> {
        let rows = self.limit(1).get::<T>().await?;
        Ok(rows.into_iter().next())
    }

    fn to_count_sql_and_params(&self) -> (String, Vec<(String, String)>) {
        if self.invalid {
            return ("SELECT 1 WHERE 1 = 0".to_string(), Vec::new());
        }
        let q = Self {
            client: self.client,
            table: self.table.clone(),
            select_cols: if self.group_by.is_empty() {
                vec!["count() AS cnt".to_string()]
            } else {
                vec!["1".to_string()]
            },
            wheres: self.wheres.clone(),
            group_by: self.group_by.clone(),
            order_by: Vec::new(),
            limit: None,
            offset: None,
            params: self.params.clone(),
            invalid: false,
        };
        let (sql, params) = q.to_sql_and_params();
        if !q.group_by.is_empty() {
            (format!("SELECT count() AS cnt FROM ({sql})"), params)
        } else {
            (sql, params)
        }
    }

    pub async fn count(self) -> syathir_core::Result<u64> {
        if self.invalid {
            return Err(syathir_core::SyathirError::Validation(
                "Invalid ClickHouse identifier in query".into(),
            ));
        }
        let (sql, owned_params) = self.to_count_sql_and_params();
        let refs: Vec<(&str, &str)> = owned_params
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let val: Option<serde_json::Value> = self.client.query_scalar(&sql, &refs).await?;
        Ok(match val {
            Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
            Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0),
            _ => 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clickhouse::ClickHouseConfig;

    #[test]
    fn test_clickhouse_query_builder_builds_parameterized_sql() {
        let client = ClickHouseClient::new(ClickHouseConfig::default());
        let (sql, params) = client
            .table("events")
            .select(&["tenant", "count()"])
            .where_eq("tenant", "acme")
            .where_gte("created_at", "2026-01-01")
            .where_in("status", ["paid", "shipped"])
            .group_by(&["tenant"])
            .order_by_desc("tenant")
            .limit(50)
            .offset(10)
            .to_sql_and_params();

        assert_eq!(
            sql,
            "SELECT tenant, count() FROM events WHERE tenant = {p0:String} AND created_at >= {p1:String} AND status IN ({p2:String}, {p3:String}) GROUP BY tenant ORDER BY tenant DESC LIMIT 50 OFFSET 10"
        );
        assert_eq!(params.len(), 4);
        assert_eq!(params[0], ("p0".into(), "acme".into()));

        let (bad_sql, _) = client
            .table("events; DROP TABLE users")
            .where_eq("id", "1")
            .to_sql_and_params();
        assert_eq!(bad_sql, "SELECT 1 WHERE 1 = 0");

        let (typed_sql, typed_params) = client
            .table("metrics")
            .where_eq("tenant_id", 42i64)
            .where_gt("score", 98.5f64)
            .where_eq("active", true)
            .where_in("code", [1i32, 2i32])
            .to_sql_and_params();
        assert_eq!(
            typed_sql,
            "SELECT * FROM metrics WHERE tenant_id = {p0:Int64} AND score > {p1:Float64} AND active = {p2:Bool} AND code IN ({p3:Int64}, {p4:Int64})"
        );
        assert_eq!(typed_params[0], ("p0".into(), "42".into()));
        assert_eq!(typed_params[1], ("p1".into(), "98.5".into()));
        assert_eq!(typed_params[2], ("p2".into(), "true".into()));
    }

    #[test]
    fn test_clickhouse_count_wraps_grouped_queries() {
        let client = ClickHouseClient::new(ClickHouseConfig::default());
        let (plain_sql, plain_params) = client
            .table("events")
            .where_eq("tenant", "acme")
            .order_by_desc("id")
            .limit(10)
            .offset(5)
            .to_count_sql_and_params();
        assert_eq!(
            plain_sql,
            "SELECT count() AS cnt FROM events WHERE tenant = {p0:String}"
        );
        assert_eq!(plain_params.len(), 1);

        let (grouped_sql, grouped_params) = client
            .table("events")
            .where_eq("tenant", "acme")
            .group_by(&["user_id"])
            .order_by_desc("user_id")
            .limit(10)
            .to_count_sql_and_params();
        assert_eq!(
            grouped_sql,
            "SELECT count() AS cnt FROM (SELECT 1 FROM events WHERE tenant = {p0:String} GROUP BY user_id)"
        );
        assert_eq!(grouped_params.len(), 1);
    }
}
