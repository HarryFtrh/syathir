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

/// Strictly validate a ClickHouse column type expression (e.g. `UInt64`, `String`,
/// `Nullable(DateTime64(3, 'UTC'))`, `DateTime('Asia/Jakarta')`, `Decimal(18, 2)`,
/// `Array(LowCardinality(String))`).
/// Rejects arbitrary SQL keywords (`DEFAULT(...)`, `MATERIALIZED(...)`, `ALIAS(...)`),
/// comments, semicolons, and unbalanced parens; falls back to `"String"`.
fn is_valid_clickhouse_type(expr: &str, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let s = expr.trim();
    if s.is_empty() || s.len() > 128 {
        return false;
    }
    // Inside parameterized types, allow unsigned integer precision (e.g. `3`, `18`) or safe timezone literal (`'UTC'`)
    if depth > 0 && (s.chars().all(|c| c.is_ascii_digit()) || is_safe_timezone_literal(s)) {
        return true;
    }
    // Plain whitelisted type name (e.g. `UInt64`, `String`, `DateTime`)
    if !s.contains('(') {
        return is_allowed_clickhouse_type_name(s);
    }
    // Parameterized type: `WhitelistedTypeName(arg1, arg2, ...)`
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

/// ClickHouse DDL generator for zero-Kafka PostgreSQL synchronization.
pub struct ClickHouseDdl;

impl ClickHouseDdl {
    /// Generate `CREATE DATABASE ... ENGINE = MaterializedPostgreSQL(...)` statement.
    ///
    /// This connects directly to PostgreSQL's Logical Replication slot (WAL),
    /// replicating tables in real time into ClickHouse with ZERO Kafka/Debezium overhead!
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

    /// Generate `CREATE TABLE ... ENGINE = PostgreSQL(...)` federated table engine.
    ///
    /// Allows ClickHouse queries to read live data directly from PostgreSQL operational tables.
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

    /// Generate `CREATE TABLE ... ENGINE = ReplacingMergeTree(...)` for application async dual-write.
    pub fn create_analytics_mergetree_table(
        table_name: &str,
        columns: &[(&str, &str)],
        order_by: &[&str],
        partition_by: Option<&str>,
    ) -> String {
        let safe_table = sanitize_identifier(table_name);
        let mut ddl = format!("CREATE TABLE IF NOT EXISTS {safe_table} (\n");
        for (col_name, col_type) in columns {
            let safe_col = sanitize_identifier(col_name);
            let safe_type = sanitize_column_type(col_type);
            ddl.push_str(&format!("    {safe_col} {safe_type},\n"));
        }
        ddl.push_str("    created_at DateTime DEFAULT now()\n) ENGINE = ReplacingMergeTree()\n");

        if let Some(part) = partition_by {
            let safe_part = sanitize_partition_expr(part);
            ddl.push_str(&format!("PARTITION BY {safe_part}\n"));
        }

        if order_by.is_empty() {
            ddl.push_str("ORDER BY (created_at);");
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
            "192.168.10.138",
            6532,
            "app_db",
            "postgres",
            "secret",
        );
        assert!(ddl.contains("CREATE DATABASE IF NOT EXISTS app_analytics"));
        assert!(ddl.contains("ENGINE = MaterializedPostgreSQL('192.168.10.138:6532', 'app_db', 'postgres', 'secret')"));
    }

    #[test]
    fn test_federated_postgres_table_ddl() {
        let ddl = ClickHouseDdl::create_federated_postgres_table(
            "pg_orders",
            "192.168.10.138",
            6532,
            "app_db",
            "orders",
            "postgres",
            "secret",
        );
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS pg_orders"));
        assert!(ddl.contains("ENGINE = PostgreSQL('192.168.10.138:6532', 'app_db', 'orders', 'postgres', 'secret')"));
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
