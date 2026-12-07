//! Integration tests for enterprise ORM features:
//! - Nested Transaction Savepoints (`with_savepoint`, partial rollback)
//! - Keyset O(1) `chunk_by_id`
//! - Application-level `GlobalScope` + `without_global_scope()`
//! - Fluent Window Functions (`select_running_sum`, `select_row_number`) for stock cards / GL

use syathir::orm::{ConnectionTrait, DatabaseBackend, Db, GlobalScope, SqlExt, Statement, TransactionTrait};

#[tokio::test]
async fn test_nested_savepoint_partial_rollback_keeps_outer_transaction() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE ledger (id INTEGER PRIMARY KEY AUTOINCREMENT, note TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let tx = db.conn.begin().await.unwrap();
    tx.execute(Statement::from_string(
        DatabaseBackend::Sqlite,
        "INSERT INTO ledger (note) VALUES ('outer-header')",
    ))
    .await
    .unwrap();

    // Inner savepoint fails and rolls back partially
    let inner_res: Result<(), syathir::orm::DbErr> = tx
        .with_savepoint("sp_bad_line", async {
            tx.execute(Statement::from_string(
                DatabaseBackend::Sqlite,
                "INSERT INTO ledger (note) VALUES ('bad-line-should-rollback')",
            ))
            .await?;
            Err(syathir::orm::DbErr::custom("insufficient stock"))
        })
        .await;
    assert!(inner_res.is_err());

    // Second savepoint succeeds
    tx.with_savepoint("sp_good_line", async {
        tx.execute(Statement::from_string(
            DatabaseBackend::Sqlite,
            "INSERT INTO ledger (note) VALUES ('good-line')",
        ))
        .await?;
        Ok::<(), syathir::orm::DbErr>(())
    })
    .await
    .unwrap();

    tx.commit().await.unwrap();

    let notes: Vec<String> = db.table("ledger").order_asc("id").pluck("note").await.unwrap();
    assert_eq!(notes, vec!["outer-header", "good-line"]);
}

#[tokio::test]
async fn test_keyset_chunk_by_id_processes_all_batches_without_offset() {
    let db = Db::memory().await.unwrap();
    db.exec("CREATE TABLE events (id INTEGER PRIMARY KEY, label TEXT NOT NULL)", ())
        .await
        .unwrap();
    for i in 1..=7_i64 {
        db.exec("INSERT INTO events (id, label) VALUES (?, ?)", (i, format!("ev-{i}")))
            .await
            .unwrap();
    }

    let mut seen = Vec::new();
    let mut batches = 0usize;
    let total = db
        .table("events")
        .chunk_by_id("id", 3, |rows| {
            batches += 1;
            for r in rows {
                let id: i64 = r.try_get("", "id").unwrap();
                seen.push(id);
            }
            async { Ok(true) }
        })
        .await
        .unwrap();

    assert_eq!(total, 7);
    assert_eq!(batches, 3); // 3 + 3 + 1
    assert_eq!(seen, vec![1, 2, 3, 4, 5, 6, 7]);
}

#[tokio::test]
async fn test_global_scope_isolation_and_without_global_scope_bypass() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, code TEXT NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec("INSERT INTO orders (id, tenant_id, code) VALUES (1, 10, 'SO-1')", ())
        .await
        .unwrap();
    db.exec("INSERT INTO orders (id, tenant_id, code) VALUES (2, 20, 'SO-2')", ())
        .await
        .unwrap();

    // Scoped to tenant 10
    let count_t10 = db
        .table("orders")
        .with_global_scope(GlobalScope::eq("tenant_id", 10_i64))
        .count()
        .await
        .unwrap();
    assert_eq!(count_t10, 1);

    // Explicitly bypass tenant_id global scope (e.g. superadmin report)
    let count_all = db
        .table("orders")
        .with_global_scope(GlobalScope::eq("tenant_id", 10_i64))
        .without_global_scope("tenant_id")
        .count()
        .await
        .unwrap();
    assert_eq!(count_all, 2);
}

#[tokio::test]
async fn test_fluent_window_functions_running_balance_and_row_number() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE stock_moves (id INTEGER PRIMARY KEY, sku TEXT NOT NULL, qty_delta INTEGER NOT NULL)",
        (),
    )
    .await
    .unwrap();
    db.exec("INSERT INTO stock_moves (id, sku, qty_delta) VALUES (1, 'A', 100)", ()).await.unwrap();
    db.exec("INSERT INTO stock_moves (id, sku, qty_delta) VALUES (2, 'A', -30)", ()).await.unwrap();
    db.exec("INSERT INTO stock_moves (id, sku, qty_delta) VALUES (3, 'A', 50)", ()).await.unwrap();
    db.exec("INSERT INTO stock_moves (id, sku, qty_delta) VALUES (4, 'B', 20)", ()).await.unwrap();

    let rows = db
        .table("stock_moves")
        .select_running_sum("qty_delta", &["sku"], &[("id", "ASC")], "running_qty")
        .select_row_number(&["sku"], &[("id", "ASC")], "seq")
        .where_eq("sku", "A")
        .order_asc("id")
        .rows()
        .await
        .unwrap();

    assert_eq!(rows.len(), 3);
    let balances: Vec<i64> = rows.iter().map(|r| r.try_get("", "running_qty").unwrap()).collect();
    let seqs: Vec<i64> = rows.iter().map(|r| r.try_get("", "seq").unwrap()).collect();
    assert_eq!(balances, vec![100, 70, 120]);
    assert_eq!(seqs, vec![1, 2, 3]);
}

#[test]
fn test_postgres_partitioning_and_materialized_view_ddl() {
    use syathir::orm::Schema;

    let create_sql = Schema::create("audit_events", |t| {
        t.big_integer("id");
        t.string("action");
        t.timestamp("created_at");
        t.partition_by_range("created_at");
    })
    .to_sql(DatabaseBackend::Postgres)
    .unwrap();
    assert!(create_sql[0].contains("PARTITION BY RANGE (created_at)"));

    let part_sql = Schema::create_range_partition(
        "audit_events",
        "audit_events_2026_12",
        "2026-12-01",
        "2027-01-01",
    )
    .to_sql(DatabaseBackend::Postgres)
    .unwrap();
    assert_eq!(
        part_sql[0],
        "CREATE TABLE IF NOT EXISTS audit_events_2026_12 PARTITION OF audit_events FOR VALUES FROM ('2026-12-01') TO ('2027-01-01')"
    );

    let mv_create = Schema::create_materialized_view(
        "mv_daily_sales",
        "SELECT DATE(created_at) AS day, SUM(total) AS revenue FROM orders GROUP BY 1",
    )
    .to_sql(DatabaseBackend::Postgres)
    .unwrap();
    assert!(mv_create[0].starts_with("CREATE MATERIALIZED VIEW IF NOT EXISTS mv_daily_sales AS SELECT"));

    let mv_refresh = Schema::refresh_materialized_view("mv_daily_sales", true)
        .to_sql(DatabaseBackend::Postgres)
        .unwrap();
    assert_eq!(mv_refresh[0], "REFRESH MATERIALIZED VIEW CONCURRENTLY mv_daily_sales");

    let mv_drop = Schema::drop_materialized_view("mv_daily_sales")
        .to_sql(DatabaseBackend::Postgres)
        .unwrap();
    assert_eq!(mv_drop[0], "DROP MATERIALIZED VIEW IF EXISTS mv_daily_sales");
}
