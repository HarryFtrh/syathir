fn sanitize_identifier(ident: &str) -> String {
    let clean: String = ident
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if clean.is_empty() {
        "unnamed".to_string()
    } else {
        clean
    }
}

fn sanitize_partition_expr(expr: &str) -> String {
    let trimmed = expr.trim();
    if let Some((fn_name, rest)) = trimmed.split_once('(') {
        if let Some(args_str) = rest.strip_suffix(')') {
            let safe_fn = sanitize_identifier(fn_name);
            let safe_args: Vec<String> = args_str
                .split(',')
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .map(sanitize_identifier)
                .collect();
            return format!("{safe_fn}({})", safe_args.join(", "));
        }
    }
    sanitize_identifier(trimmed)
}

fn is_allowed_clickhouse_type_name(name: &str) -> bool {
    matches!(
        name,
        "UInt8"
            | "UInt16"
            | "UInt32"
            | "UInt64"
            | "UInt128"
            | "UInt256"
            | "Int8"
            | "Int16"
            | "Int32"
            | "Int64"
            | "Int128"
            | "Int256"
            | "Float32"
            | "Float64"
            | "Decimal"
            | "Decimal32"
            | "Decimal64"
            | "Decimal128"
            | "Decimal256"
            | "Bool"
            | "Boolean"
            | "String"
            | "FixedString"
            | "UUID"
            | "Date"
            | "Date32"
            | "DateTime"
            | "DateTime64"
            | "IPv4"
            | "IPv6"
            | "JSON"
            | "Nullable"
            | "LowCardinality"
            | "Array"
            | "Map"
            | "Tuple"
    )
}

fn is_safe_timezone_literal(s: &str) -> bool {
    if let Some(inner) = s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        !inner.is_empty()
            && inner.len() <= 64
            && inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+' | ':'))
    } else {
        false
    }
}

fn is_valid_clickhouse_type(expr: &str, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let s = expr.trim();
    if s.is_empty() || s.len() > 128 {
        return false;
    }

    if depth > 0 && (s.chars().all(|c| c.is_ascii_digit()) || is_safe_timezone_literal(s)) {
        return true;
    }

    if !s.contains('(') {
        return is_allowed_clickhouse_type_name(s);
    }

    let Some(open) = s.find('(') else {
        return false;
    };
    if !s.ends_with(')') {
        return false;
    }
    let name = &s[..open];
    if !is_allowed_clickhouse_type_name(name) {
        return false;
    }
    let inner = &s[open + 1..s.len() - 1];
    if inner.trim().is_empty() {
        return false;
    }
    let mut paren_depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '(' => paren_depth += 1,
            ')' => {
                if paren_depth == 0 {
                    return false;
                }
                paren_depth -= 1;
            }
            ',' if paren_depth == 0 => {
                if !is_valid_clickhouse_type(&inner[start..idx], depth + 1) {
                    return false;
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if paren_depth != 0 {
        return false;
    }
    is_valid_clickhouse_type(&inner[start..], depth + 1)
}

fn sanitize_column_type(col_type: &str) -> String {
    let trimmed = col_type.trim();
    if is_valid_clickhouse_type(trimmed, 0) {
        trimmed.to_string()
    } else {
        "String".to_string()
    }
}

fn escape_sql_literal(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\0', "")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn validate_ch_expr(expr: &str) -> String {
    let mut cleaned: String = expr
        .chars()
        .filter(|&c| c != ';' && c != '\0' && c != '\r' && c != '\n')
        .collect();
    // Loop to a fixed point so nested/interleaved comment sequences like `/--*`
    // or `*--/` cannot re-assemble into `/*` or `*/` after a single pass.
    loop {
        let next = cleaned
            .replace("--", "")
            .replace("/*", "")
            .replace("*/", "");
        if next.len() == cleaned.len() {
            return next.trim().to_string();
        }
        cleaned = next;
    }
}

#[derive(Debug, Clone)]
pub enum ClickHouseEngine {
    MergeTree,
    ReplacingMergeTree(Option<String>),
    SummingMergeTree(Vec<String>),
    AggregatingMergeTree,
    CollapsingMergeTree(String),
    ReplicatedMergeTree {
        zk_path: String,
        replica_name: String,
    },
}

impl ClickHouseEngine {
    pub fn to_sql(&self) -> String {
        match self {
            Self::MergeTree => "MergeTree()".to_string(),
            Self::ReplacingMergeTree(None) => "ReplacingMergeTree()".to_string(),
            Self::ReplacingMergeTree(Some(ver)) => {
                format!("ReplacingMergeTree({})", sanitize_identifier(ver))
            }
            Self::SummingMergeTree(cols) if cols.is_empty() => "SummingMergeTree()".to_string(),
            Self::SummingMergeTree(cols) => {
                let safe: Vec<String> = cols.iter().map(|c| sanitize_identifier(c)).collect();
                format!("SummingMergeTree(({}))", safe.join(", "))
            }
            Self::AggregatingMergeTree => "AggregatingMergeTree()".to_string(),
            Self::CollapsingMergeTree(sign_col) => {
                format!("CollapsingMergeTree({})", sanitize_identifier(sign_col))
            }
            Self::ReplicatedMergeTree {
                zk_path,
                replica_name,
            } => format!(
                "ReplicatedMergeTree('{}', '{}')",
                escape_sql_literal(zk_path),
                escape_sql_literal(replica_name)
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClickHouseTableBuilder {
    table: String,
    columns: Vec<(String, String)>,
    indexes: Vec<(String, String, String, u32)>,
    engine: ClickHouseEngine,
    partition_by: Option<String>,
    order_by: Vec<String>,
    ttl: Option<String>,
}

impl ClickHouseTableBuilder {
    pub fn new(table: impl Into<String>) -> Self {
        Self {
            table: sanitize_identifier(&table.into()),
            columns: Vec::new(),
            indexes: Vec::new(),
            engine: ClickHouseEngine::MergeTree,
            partition_by: None,
            order_by: Vec::new(),
            ttl: None,
        }
    }

    pub fn column(mut self, name: impl Into<String>, col_type: impl Into<String>) -> Self {
        self.columns.push((
            sanitize_identifier(&name.into()),
            sanitize_column_type(&col_type.into()),
        ));
        self
    }

    pub fn engine(mut self, engine: ClickHouseEngine) -> Self {
        self.engine = engine;
        self
    }

    pub fn partition_by(mut self, expr: impl Into<String>) -> Self {
        self.partition_by = Some(sanitize_partition_expr(&expr.into()));
        self
    }

    pub fn order_by(mut self, cols: &[&str]) -> Self {
        self.order_by = cols.iter().map(|c| sanitize_identifier(c)).collect();
        self
    }

    pub fn ttl(mut self, expr: impl Into<String>) -> Self {
        let clean = validate_ch_expr(&expr.into());
        let upper = clean.to_ascii_uppercase();
        let has_forbidden = clean.contains('\'')
            || clean.contains('"')
            || clean.contains('`')
            || upper.contains("SELECT ")
            || upper.contains("UNION ")
            || upper.contains("DROP ")
            || upper.contains("ALTER ")
            || upper.contains("INSERT ");
        if !clean.is_empty() && !has_forbidden {
            self.ttl = Some(clean);
        }
        self
    }

    pub fn skip_index(
        mut self,
        name: impl Into<String>,
        expr: impl Into<String>,
        index_type: impl Into<String>,
        granularity: u32,
    ) -> Self {
        let safe_name = sanitize_identifier(&name.into());
        let safe_expr = sanitize_partition_expr(&expr.into());
        let raw_type = validate_ch_expr(&index_type.into());
        let valid_type_chars = !raw_type.is_empty()
            && raw_type
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')' | ',' | '.' | ' '))
            && raw_type.chars().filter(|&c| c == '(').count()
                == raw_type.chars().filter(|&c| c == ')').count();
        let allowed_type = valid_type_chars
            && matches!(
                raw_type.split('(').next().unwrap_or("").trim(),
                "minmax" | "set" | "bloom_filter" | "ngrambf_v1" | "tokenbf_v1"
            );
        if !safe_expr.is_empty() && allowed_type {
            self.indexes
                .push((safe_name, safe_expr, raw_type, granularity.max(1)));
        }
        self
    }

    pub fn build(&self) -> String {
        let mut lines: Vec<String> = self
            .columns
            .iter()
            .map(|(n, t)| format!("    {n} {t}"))
            .collect();
        for (name, expr, ty, gran) in &self.indexes {
            lines.push(format!(
                "    INDEX {name} {expr} TYPE {ty} GRANULARITY {gran}"
            ));
        }

        let mut ddl = format!(
            "CREATE TABLE IF NOT EXISTS {} (\n{}\n) ENGINE = {}\n",
            self.table,
            lines.join(",\n"),
            self.engine.to_sql()
        );
        if let Some(ref part) = self.partition_by {
            ddl.push_str(&format!("PARTITION BY {part}\n"));
        }
        if self.order_by.is_empty() {
            ddl.push_str("ORDER BY tuple()");
        } else {
            ddl.push_str(&format!("ORDER BY ({})", self.order_by.join(", ")));
        }
        if let Some(ref ttl) = self.ttl {
            ddl.push_str(&format!("\nTTL {ttl}"));
        }
        ddl.push(';');
        ddl
    }
}

pub struct ClickHouseDdl;

impl ClickHouseDdl {
    pub fn table(name: impl Into<String>) -> ClickHouseTableBuilder {
        ClickHouseTableBuilder::new(name)
    }

    pub fn create_materialized_view(
        view_name: &str,
        target_table: &str,
        select_sql: &str,
    ) -> String {
        let safe_view = sanitize_identifier(view_name);
        let safe_target = sanitize_identifier(target_table);
        let safe_select = validate_ch_expr(select_sql);
        format!(
            "CREATE MATERIALIZED VIEW IF NOT EXISTS {safe_view} TO {safe_target} AS\n{safe_select};"
        )
    }

    pub fn create_materialized_postgres_db(
        ch_db_name: &str,
        pg_host: &str,
        pg_port: u16,
        pg_db: &str,
        pg_user: &str,
        pg_password: &str,
    ) -> String {
        let db_name = sanitize_identifier(ch_db_name);
        let host = escape_sql_literal(pg_host);
        let db = escape_sql_literal(pg_db);
        let user = escape_sql_literal(pg_user);
        let pass = escape_sql_literal(pg_password);
        format!(
            "CREATE DATABASE IF NOT EXISTS {db_name}\n\
             ENGINE = MaterializedPostgreSQL('{host}:{pg_port}', '{db}', '{user}', '{pass}')\n\
             SETTINGS materialized_postgresql_tables_list = '',\n\
                      materialized_postgresql_max_block_size = 65536;"
        )
    }

    pub fn create_federated_postgres_table(
        ch_table_name: &str,
        pg_host: &str,
        pg_port: u16,
        pg_db: &str,
        pg_table: &str,
        pg_user: &str,
        pg_password: &str,
    ) -> String {
        let table_name = sanitize_identifier(ch_table_name);
        let host = escape_sql_literal(pg_host);
        let db = escape_sql_literal(pg_db);
        let table = escape_sql_literal(pg_table);
        let user = escape_sql_literal(pg_user);
        let pass = escape_sql_literal(pg_password);
        format!(
            "CREATE TABLE IF NOT EXISTS {table_name}\n\
             ENGINE = PostgreSQL('{host}:{pg_port}', '{db}', '{table}', '{user}', '{pass}');"
        )
    }

    pub fn create_analytics_mergetree_table(
        table_name: &str,
        columns: &[(&str, &str)],
        order_by: &[&str],
        partition_by: Option<&str>,
    ) -> String {
        let safe_table = sanitize_identifier(table_name);
        let has_created_at = columns
            .iter()
            .any(|(col_name, _)| sanitize_identifier(col_name) == "created_at");
        let needs_created_at = !has_created_at
            && (order_by.is_empty()
                || partition_by.is_some_and(|part| part.contains("created_at")));

        let mut col_defs: Vec<String> = columns
            .iter()
            .map(|(col_name, col_type)| {
                let safe_col = sanitize_identifier(col_name);
                let safe_type = sanitize_column_type(col_type);
                format!("    {safe_col} {safe_type}")
            })
            .collect();
        if needs_created_at {
            col_defs.push("    created_at DateTime DEFAULT now()".to_string());
        }

        let mut ddl = format!(
            "CREATE TABLE IF NOT EXISTS {safe_table} (\n{}\n) ENGINE = ReplacingMergeTree()\n",
            col_defs.join(",\n")
        );

        if let Some(part) = partition_by {
            let safe_part = sanitize_partition_expr(part);
            ddl.push_str(&format!("PARTITION BY {safe_part}\n"));
        }

        if order_by.is_empty() {
            if has_created_at || needs_created_at {
                ddl.push_str("ORDER BY (created_at);");
            } else if let Some((first_col, _)) = columns.first() {
                ddl.push_str(&format!("ORDER BY ({});", sanitize_identifier(first_col)));
            } else {
                ddl.push_str("ORDER BY tuple();");
            }
        } else {
            let safe_order: Vec<String> = order_by
                .iter()
                .map(|col| sanitize_identifier(col))
                .collect();
            ddl.push_str(&format!("ORDER BY ({});", safe_order.join(", ")));
        }

        ddl
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_materialized_postgres_db_ddl() {
        let ddl = ClickHouseDdl::create_materialized_postgres_db(
            "app_analytics",
            "db.example.internal",
            5432,
            "app_db",
            "postgres",
            "secret",
        );
        assert!(ddl.contains("CREATE DATABASE IF NOT EXISTS app_analytics"));
        assert!(ddl.contains("ENGINE = MaterializedPostgreSQL('db.example.internal:5432', 'app_db', 'postgres', 'secret')"));
    }

    #[test]
    fn test_federated_postgres_table_ddl() {
        let ddl = ClickHouseDdl::create_federated_postgres_table(
            "pg_orders",
            "db.example.internal",
            5432,
            "app_db",
            "orders",
            "postgres",
            "secret",
        );
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS pg_orders"));
        assert!(ddl.contains("ENGINE = PostgreSQL('db.example.internal:5432', 'app_db', 'orders', 'postgres', 'secret')"));
    }

    #[test]
    fn test_mergetree_table_ddl() {
        let cols = [
            ("id", "UInt64"),
            ("tenant_id", "UInt64"),
            ("event", "String"),
        ];
        let ddl = ClickHouseDdl::create_analytics_mergetree_table(
            "audit_logs",
            &cols,
            &["tenant_id", "id"],
            Some("toYYYYMM(created_at)"),
        );
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS audit_logs"));
        assert!(ddl.contains("ENGINE = ReplacingMergeTree()"));
        assert!(ddl.contains("PARTITION BY toYYYYMM(created_at)"));
        assert!(ddl.contains("ORDER BY (tenant_id, id);"));
    }

    #[test]
    fn test_mergetree_table_ddl_sanitizes_identifiers_and_types() {
        let cols = [
            ("id; DROP TABLE x", "UInt64; DROP TABLE y -- comment"),
            ("tenant-id", "String"),
        ];
        let ddl = ClickHouseDdl::create_analytics_mergetree_table(
            "audit_logs",
            &cols,
            &["tenant-id", "id; --"],
            Some("tenant-id; DROP"),
        );
        assert!(ddl.contains("idDROPTABLEx String,"));
        assert!(!ddl.contains("DROP TABLE y"));
        assert!(ddl.contains("PARTITION BY tenantidDROP"));
        assert!(ddl.contains("ORDER BY (tenantid, id);"));
        assert!(!ddl.contains("--"));
    }
}
