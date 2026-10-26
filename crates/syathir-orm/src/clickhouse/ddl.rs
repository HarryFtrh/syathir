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

fn sanitize_column_type(col_type: &str) -> String {
    let without_line_comment = col_type.split("--").next().unwrap_or("");
    let without_comments = without_line_comment.replace("/*", "").replace("*/", "");
    let clean: String = without_comments
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')' | ',' | ' ' | '\''))
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        "String".to_string()
    } else {
        trimmed.to_string()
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
        assert!(ddl.contains("idDROPTABLEx UInt64 DROP TABLE y,"));
        assert!(ddl.contains("PARTITION BY tenantidDROP"));
        assert!(ddl.contains("ORDER BY (tenantid, id);"));
        assert!(!ddl.contains("--"));
    }
}
