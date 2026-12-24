use crate::db::Db;
use crate::driver::ConnectionTrait;
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

fn validate_ddl_ident(ident: &str) -> Result<String> {
    crate::validate_sql_ident(ident).map(str::to_string)
}

fn escape_sql_literal(val: &str) -> String {
    val.replace('\'', "''")
}

/// Build `CREATE MATERIALIZED VIEW IF NOT EXISTS <name> AS <select_sql>`.
pub fn create_materialized_view_sql(name: &str, select_sql: &str) -> Result<String> {
    let view = validate_ddl_ident(name)?;
    let body = select_sql.trim().trim_end_matches(';');
    if body.is_empty()
        || body.contains(';')
        || body.contains('\0')
        || crate::replicated::classify_statement(body) != crate::replicated::QueryIntent::Read
    {
        return Err(SyathirError::Validation(
            "Materialized view SELECT SQL must be a single read-only query".into(),
        ));
    }
    Ok(format!(
        "CREATE MATERIALIZED VIEW IF NOT EXISTS {view} AS {body}"
    ))
}

/// Build `REFRESH MATERIALIZED VIEW [CONCURRENTLY] <name>`.
pub fn refresh_materialized_view_sql(name: &str, concurrently: bool) -> Result<String> {
    let view = validate_ddl_ident(name)?;
    if concurrently {
        Ok(format!("REFRESH MATERIALIZED VIEW CONCURRENTLY {view}"))
    } else {
        Ok(format!("REFRESH MATERIALIZED VIEW {view}"))
    }
}

/// Build `DROP MATERIALIZED VIEW IF EXISTS <name>`.
pub fn drop_materialized_view_sql(name: &str) -> Result<String> {
    let view = validate_ddl_ident(name)?;
    Ok(format!("DROP MATERIALIZED VIEW IF EXISTS {view}"))
}

/// Execute `REFRESH MATERIALIZED VIEW [CONCURRENTLY] <name>` on the database.
pub async fn refresh_materialized_view(db: &Db, name: &str, concurrently: bool) -> Result<()> {
    let sql = refresh_materialized_view_sql(name, concurrently)?;
    db.conn
        .execute_unprepared(&sql)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(())
}

/// Build a PostgreSQL declarative `PARTITION BY RANGE (<partition_col>)` table DDL statement.
pub fn create_range_partition_table_sql(
    table: &str,
    columns_ddl: &str,
    partition_col: &str,
) -> Result<String> {
    let tbl = validate_ddl_ident(table)?;
    let pcol = validate_ddl_ident(partition_col)?;
    let cols = columns_ddl.trim();
    if cols.is_empty()
        || cols.contains(';')
        || cols.contains("--")
        || cols.contains("/*")
        || cols.contains("*/")
        || cols.contains('\0')
    {
        return Err(SyathirError::Validation(
            "Invalid partitioned table columns DDL".into(),
        ));
    }
    let mut in_single = false;
    let mut depth: i32 = 0;
    let bytes = cols.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth < 0 {
                        return Err(SyathirError::Validation(
                            "Unbalanced parentheses in partitioned table columns DDL".into(),
                        ));
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    if in_single || depth != 0 {
        return Err(SyathirError::Validation(
            "Unclosed string literal or unbalanced parentheses in partitioned table columns DDL"
                .into(),
        ));
    }
    Ok(format!(
        "CREATE TABLE IF NOT EXISTS {tbl} ({cols}) PARTITION BY RANGE ({pcol})"
    ))
}

/// Build a PostgreSQL child range partition DDL:
/// `CREATE TABLE IF NOT EXISTS <partition_name> PARTITION OF <parent> FOR VALUES FROM ('<from>') TO ('<to>')`.
pub fn create_range_partition_sql(
    parent: &str,
    partition_name: &str,
    from_bound: &str,
    to_bound: &str,
) -> Result<String> {
    let p = validate_ddl_ident(parent)?;
    let child = validate_ddl_ident(partition_name)?;
    let from = escape_sql_literal(from_bound);
    let to = escape_sql_literal(to_bound);
    Ok(format!(
        "CREATE TABLE IF NOT EXISTS {child} PARTITION OF {p} FOR VALUES FROM ('{from}') TO ('{to}')"
    ))
}

/// Build `DROP TABLE IF EXISTS <partition_name>` for fast partition archival/retention drop.
pub fn drop_partition_sql(partition_name: &str) -> Result<String> {
    let child = validate_ddl_ident(partition_name)?;
    Ok(format!("DROP TABLE IF EXISTS {child}"))
}

/// Execute `CREATE TABLE IF NOT EXISTS <partition_name> PARTITION OF <parent> ...`.
pub async fn create_range_partition(
    db: &Db,
    parent: &str,
    partition_name: &str,
    from_bound: &str,
    to_bound: &str,
) -> Result<()> {
    let sql = create_range_partition_sql(parent, partition_name, from_bound, to_bound)?;
    db.conn
        .execute_unprepared(&sql)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(())
}

/// Execute `DROP TABLE IF EXISTS <partition_name>`.
pub async fn drop_partition(db: &Db, partition_name: &str) -> Result<()> {
    let sql = drop_partition_sql(partition_name)?;
    db.conn
        .execute_unprepared(&sql)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(())
}

/// A zero-downtime migration safety warning produced by [`lint_migration_sql`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationWarning {
    pub rule: &'static str,
    pub statement_index: usize,
    pub message: String,
}

/// Inspect raw SQL migration text for PostgreSQL production lock hazards.
///
/// Rules checked:
/// - `non-concurrent-index`: `CREATE [UNIQUE] INDEX` without `CONCURRENTLY` blocks writes.
/// - `alter-column-type`: `ALTER TABLE ... ALTER COLUMN ... TYPE` takes an `ACCESS EXCLUSIVE` lock.
/// - `add-not-null-without-default`: `ADD COLUMN ... NOT NULL` without `DEFAULT` fails on non-empty tables.
/// - `destructive-drop`: `DROP TABLE` / `DROP COLUMN` can break in-flight rolling-deploy instances.
pub fn lint_migration_sql(sql: &str) -> Vec<MigrationWarning> {
    let mut warnings = Vec::new();
    for (idx, raw_stmt) in sql.split(';').enumerate() {
        let cleaned = raw_stmt
            .lines()
            .filter(|l| !l.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join(" ");
        let norm: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if norm.is_empty() {
            continue;
        }
        let upper = norm.to_ascii_uppercase();

        if (upper.starts_with("CREATE INDEX ") || upper.starts_with("CREATE UNIQUE INDEX "))
            && !upper.contains(" CONCURRENTLY ")
        {
            warnings.push(MigrationWarning {
                rule: "non-concurrent-index",
                statement_index: idx,
                message: "Use `CREATE INDEX CONCURRENTLY` to avoid locking table writes during production deploys.".into(),
            });
        }

        if upper.contains("ALTER TABLE ")
            && upper.contains(" ALTER COLUMN ")
            && upper.contains(" TYPE ")
        {
            warnings.push(MigrationWarning {
                rule: "alter-column-type",
                statement_index: idx,
                message: "`ALTER COLUMN ... TYPE` rewrites the table under an ACCESS EXCLUSIVE lock; prefer expand-and-contract.".into(),
            });
        }

        if upper.contains("ALTER TABLE ")
            && upper.contains(" ADD COLUMN ")
            && upper.contains(" NOT NULL")
            && !upper.contains(" DEFAULT ")
        {
            warnings.push(MigrationWarning {
                rule: "add-not-null-without-default",
                statement_index: idx,
                message: "`ADD COLUMN ... NOT NULL` without `DEFAULT` fails on populated tables; add nullable, backfill, then add NOT VALID constraint.".into(),
            });
        }

        if upper.starts_with("DROP TABLE ")
            || (upper.contains("ALTER TABLE ") && upper.contains(" DROP COLUMN "))
        {
            warnings.push(MigrationWarning {
                rule: "destructive-drop",
                statement_index: idx,
                message: "Destructive `DROP TABLE` / `DROP COLUMN` can break old app instances during rolling deployments.".into(),
            });
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_materialized_view_and_partition_sql() {
        assert_eq!(
            create_materialized_view_sql("mv_daily_sales", "SELECT date, SUM(total) FROM orders GROUP BY date")
                .unwrap(),
            "CREATE MATERIALIZED VIEW IF NOT EXISTS mv_daily_sales AS SELECT date, SUM(total) FROM orders GROUP BY date"
        );
        assert_eq!(
            refresh_materialized_view_sql("mv_daily_sales", true).unwrap(),
            "REFRESH MATERIALIZED VIEW CONCURRENTLY mv_daily_sales"
        );
        assert_eq!(
            create_range_partition_table_sql(
                "pos_transactions",
                "id BIGINT NOT NULL, created_at TIMESTAMPTZ NOT NULL, total BIGINT NOT NULL",
                "created_at"
            )
            .unwrap(),
            "CREATE TABLE IF NOT EXISTS pos_transactions (id BIGINT NOT NULL, created_at TIMESTAMPTZ NOT NULL, total BIGINT NOT NULL) PARTITION BY RANGE (created_at)"
        );
        assert_eq!(
            create_range_partition_sql("pos_transactions", "pos_transactions_2026_12", "2026-12-01", "2027-01-01")
                .unwrap(),
            "CREATE TABLE IF NOT EXISTS pos_transactions_2026_12 PARTITION OF pos_transactions FOR VALUES FROM ('2026-12-01') TO ('2027-01-01')"
        );
    }

    #[test]
    fn migration_linter_catches_production_lock_hazards() {
        let sql = r#"
            CREATE INDEX idx_orders_created ON orders (created_at);
            CREATE INDEX CONCURRENTLY idx_orders_safe ON orders (status);
            ALTER TABLE products ADD COLUMN sku TEXT NOT NULL;
            ALTER TABLE products ALTER COLUMN price TYPE NUMERIC(12,2);
            ALTER TABLE products DROP COLUMN legacy_code;
        "#;
        let warnings = lint_migration_sql(sql);
        let rules: Vec<&str> = warnings.iter().map(|w| w.rule).collect();
        assert_eq!(
            rules,
            vec![
                "non-concurrent-index",
                "add-not-null-without-default",
                "alter-column-type",
                "destructive-drop",
            ]
        );
    }
}
