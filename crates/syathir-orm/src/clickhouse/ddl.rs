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
            ddl.push_str(&format!("    {col_name} {col_type},\n"));
        }
        ddl.push_str("    created_at DateTime DEFAULT now()\n) ENGINE = ReplacingMergeTree()\n");

        if let Some(part) = partition_by {
            ddl.push_str(&format!("PARTITION BY {part}\n"));
        }

        if order_by.is_empty() {
            ddl.push_str("ORDER BY (created_at);");
        } else {
            ddl.push_str(&format!("ORDER BY ({});", order_by.join(", ")));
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
            "velora_analytics",
            "192.168.10.138",
            6532,
            "velora_db",
            "postgres",
            "secret",
        );
        assert!(ddl.contains("CREATE DATABASE IF NOT EXISTS velora_analytics"));
        assert!(ddl.contains("ENGINE = MaterializedPostgreSQL('192.168.10.138:6532', 'velora_db', 'postgres', 'secret')"));
    }

    #[test]
    fn test_federated_postgres_table_ddl() {
        let ddl = ClickHouseDdl::create_federated_postgres_table(
            "pg_orders",
            "192.168.10.138",
            6532,
            "velora_db",
            "orders",
            "postgres",
            "secret",
        );
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS pg_orders"));
        assert!(ddl.contains("ENGINE = PostgreSQL('192.168.10.138:6532', 'velora_db', 'orders', 'postgres', 'secret')"));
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
}
