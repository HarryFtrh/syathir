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
                .map(str::trim)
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

fn is_valid_ttl_ident(tok: &str) -> bool {
    !tok.is_empty()
        && tok.len() <= 64
        && !tok.starts_with(|c: char| c.is_ascii_digit())
        && tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_ttl_target_literal(tok: &str) -> bool {
    if let Some(inner) = tok.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        !inner.is_empty()
            && inner.len() <= 64
            && inner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    } else {
        false
    }
}

fn is_valid_ttl_base_expr(tok: &str) -> bool {
    if is_valid_ttl_ident(tok) {
        return true;
    }
    for prefix in ["toDateTime(", "toDate("] {
        if let Some(inner) = tok.strip_prefix(prefix).and_then(|s| s.strip_suffix(')')) {
            return is_valid_ttl_ident(inner.trim());
        }
    }
    false
}

fn is_valid_clickhouse_ttl_clause(clause: &str) -> bool {
    let tokens: Vec<&str> = clause.split(' ').filter(|t| !t.is_empty()).collect();
    if tokens.len() < 5 {
        return false;
    }
    if !is_valid_ttl_base_expr(tokens[0]) {
        return false;
    }
    if tokens[1] != "+" {
        return false;
    }
    if !tokens[2].eq_ignore_ascii_case("INTERVAL") {
        return false;
    }
    if tokens[3].is_empty() || !tokens[3].chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let unit = tokens[4].to_ascii_uppercase();
    if !matches!(
        unit.as_str(),
        "SECOND"
            | "SECONDS"
            | "MINUTE"
            | "MINUTES"
            | "HOUR"
            | "HOURS"
            | "DAY"
            | "DAYS"
            | "WEEK"
            | "WEEKS"
            | "MONTH"
            | "MONTHS"
            | "QUARTER"
            | "QUARTERS"
            | "YEAR"
            | "YEARS"
    ) {
        return false;
    }
    match &tokens[5..] {
        [] => true,
        [action] => action.eq_ignore_ascii_case("DELETE"),
        [to, kind, target] => {
            to.eq_ignore_ascii_case("TO")
                && (kind.eq_ignore_ascii_case("DISK") || kind.eq_ignore_ascii_case("VOLUME"))
                && is_valid_ttl_target_literal(target)
        }
        _ => false,
    }
}

fn normalize_clickhouse_ttl(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return None;
    }
    if trimmed.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\r' | '\n')) || c == ';' || c == '"' || c == '`'
    }) {
        return None;
    }
    if trimmed.contains("--") || trimmed.contains("/*") || trimmed.contains("*/") {
        return None;
    }
    let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let clauses: Vec<&str> = normalized.split(',').map(str::trim).collect();
    if clauses.is_empty() || clauses.len() > 8 {
        return None;
    }
    if clauses.into_iter().all(is_valid_clickhouse_ttl_clause) {
        Some(normalized)
    } else {
        None
    }
}

fn validate_ch_expr(expr: &str) -> String {
    let mut cleaned: String = expr
        .chars()
        .filter_map(|c| match c {
            ';' | '\0' => None,
            '\r' | '\n' => Some(' '),
            other => Some(other),
        })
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

/// Enumeration of `ClickHouseEngine` variants for ddl.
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

/// Builder for constructing `ClickHouseTableBuilder` in ddl.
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
        let raw = expr.into();
        if let Some(normalized) = normalize_clickhouse_ttl(&raw) {
            self.ttl = Some(normalized);
        } else {
            tracing::warn!(
                table = %self.table,
                ttl = %raw,
                "Ignoring invalid ClickHouse TTL expression"
            );
        }
        self
    }

    pub fn try_ttl(&mut self, expr: impl Into<String>) -> syathir_core::Result<&mut Self> {
        let raw = expr.into();
        if let Some(normalized) = normalize_clickhouse_ttl(&raw) {
            self.ttl = Some(normalized);
            Ok(self)
        } else {
            Err(syathir_core::SyathirError::Validation(format!(
                "Invalid ClickHouse TTL expression: '{raw}'"
            )))
        }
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
        let allowed_type = is_valid_clickhouse_skip_index_type(&raw_type);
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

/// Strictly validates a ClickHouse data-skipping index `TYPE` specification:
/// either a bare allowlisted name (`minmax`, `bloom_filter`) or `<name>(<numeric_args>)`
/// with no trailing tokens or nested/unbalanced parentheses.
fn is_valid_clickhouse_skip_index_type(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return false;
    }
    if !trimmed.contains('(') {
        return !trimmed.contains(')') && matches!(trimmed, "minmax" | "bloom_filter");
    }
    let Some((name, rest)) = trimmed.split_once('(') else {
        return false;
    };
    let Some(args) = rest.strip_suffix(')') else {
        return false;
    };
    if args.contains('(') || args.contains(')') {
        return false;
    }
    if !matches!(
        name.trim(),
        "minmax" | "set" | "bloom_filter" | "ngrambf_v1" | "tokenbf_v1"
    ) {
        return false;
    }
    let args = args.trim();
    if args.is_empty() {
        return matches!(name.trim(), "minmax" | "bloom_filter");
    }
    args.split(',').all(|arg| {
        let a = arg.trim();
        !a.is_empty()
            && a.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && a.bytes().filter(|&b| b == b'.').count() <= 1
            && a.bytes().any(|b| b.is_ascii_digit())
    })
}

/// `ClickHouseDdl` type for ddl.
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

    /// Creates a `MaterializedPostgreSQL` database using a ClickHouse Named Collection
    /// so PostgreSQL credentials are never embedded in DDL or recorded in `system.query_log`.
    pub fn create_materialized_postgres_db_named(
        ch_db_name: &str,
        named_collection: &str,
    ) -> String {
        let db_name = sanitize_identifier(ch_db_name);
        let collection = sanitize_identifier(named_collection);
        format!(
            "CREATE DATABASE IF NOT EXISTS {db_name}\n\
             ENGINE = MaterializedPostgreSQL({collection})\n\
             SETTINGS materialized_postgresql_tables_list = '',\n\
                      materialized_postgresql_max_block_size = 65536;"
        )
    }

    /// Creates a federated `PostgreSQL` table using a ClickHouse Named Collection
    /// so PostgreSQL credentials are never embedded in DDL or recorded in `system.query_log`.
    pub fn create_federated_postgres_table_named(
        ch_table_name: &str,
        named_collection: &str,
        pg_table: &str,
    ) -> String {
        let table_name = sanitize_identifier(ch_table_name);
        let collection = sanitize_identifier(named_collection);
        let table = escape_sql_literal(pg_table);
        format!(
            "CREATE TABLE IF NOT EXISTS {table_name}\n\
             ENGINE = PostgreSQL({collection}, table = '{table}');"
        )
    }

    /// Prefer [`Self::create_materialized_postgres_db_named`] in production so credentials
    /// are not embedded in DDL / `system.query_log`.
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

    #[test]
    fn test_clickhouse_ttl_strict_structural_validation() {
        let ddl_basic = ClickHouseDdl::table("events")
            .column("created_at", "DateTime")
            .ttl("created_at + INTERVAL 30 DAY")
            .build();
        assert!(ddl_basic.contains("TTL created_at + INTERVAL 30 DAY;"));

        let ddl_delete = ClickHouseDdl::table("events")
            .column("created_at", "DateTime")
            .ttl("created_at + INTERVAL 90 DAY DELETE")
            .build();
        assert!(ddl_delete.contains("TTL created_at + INTERVAL 90 DAY DELETE;"));

        let ddl_tiered = ClickHouseDdl::table("events")
            .column("ts", "DateTime")
            .ttl("ts + INTERVAL 7 DAY TO DISK 'cold_ssd', ts + INTERVAL 30 DAY TO VOLUME 's3-archive', ts + INTERVAL 365 DAY DELETE")
            .build();
        assert!(ddl_tiered.contains("TTL ts + INTERVAL 7 DAY TO DISK 'cold_ssd'"));

        let ddl_plural_and_fn = ClickHouseDdl::table("events")
            .column("ts", "UInt32")
            .ttl("toDateTime(ts) + INTERVAL 30 DAYS\nDELETE")
            .build();
        assert!(ddl_plural_and_fn.contains("TTL toDateTime(ts) + INTERVAL 30 DAYS DELETE;"));

        let ddl_date_fn = ClickHouseDdl::table("events")
            .column("day", "String")
            .ttl("toDate(day) + INTERVAL 12 MONTHS\tTO VOLUME 'cold'")
            .build();
        assert!(ddl_date_fn.contains("TTL toDate(day) + INTERVAL 12 MONTHS TO VOLUME 'cold';"));

        let mut try_builder = ClickHouseDdl::table("events").column("created_at", "DateTime");
        assert!(try_builder
            .try_ttl("created_at + INTERVAL 7 WEEKS DELETE")
            .is_ok());
        assert!(try_builder
            .try_ttl("created_at + INTERVAL 30 DAY; DROP TABLE users")
            .is_err());

        for malicious in [
            "created_at + INTERVAL 30 DAY; DROP TABLE users",
            "created_at + INTERVAL 30 DAY\0DELETE",
            "created_at + INTERVAL 30 DAY -- comment",
            "created_at + INTERVAL 30 DAY /* comment */",
            "created_at + INTERVAL 30 DAY WHERE id IN (SELECT 1)",
            "created_at + INTERVAL 30 DAY TO DISK 'cold'; DROP TABLE x",
            "created_at + INTERVAL 30 DAY TO DISK 'a/b'",
            "1bad_col + INTERVAL 30 DAY",
            "toDateTime(1bad) + INTERVAL 30 DAYS",
            "evilFunc(created_at) + INTERVAL 30 DAYS",
            "created_at + INTERVAL 30 MILLENNIUM",
        ] {
            let ddl = ClickHouseDdl::table("events")
                .column("created_at", "DateTime")
                .ttl(malicious)
                .build();
            assert!(
                !ddl.contains("TTL "),
                "expected malicious TTL '{malicious}' to be rejected, got: {ddl}"
            );
        }
    }

    #[test]
    fn test_validate_ch_expr_replaces_newlines_with_spaces() {
        let cleaned = validate_ch_expr("SELECT a\nFROM t\r\nWHERE b = 1");
        assert_eq!(cleaned, "SELECT a FROM t  WHERE b = 1");
        assert!(!cleaned.contains("aFROM"));
    }
}
