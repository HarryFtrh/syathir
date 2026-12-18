//! Live PostgreSQL & Redis integration test suite.
//!
//! Runs automatically when `SYATHIR_TEST_POSTGRES_URL` and/or `SYATHIR_TEST_REDIS_URL`
//! are set in the environment; skips cleanly when absent so offline `cargo test` stays green.

use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "queue")]
use async_trait::async_trait;
use syathir::prelude::*;

#[tokio::test]
async fn live_postgres_orm_transactions_locking_outbox_queue_and_auth() {
    let Ok(pg_url) = std::env::var("SYATHIR_TEST_POSTGRES_URL") else {
        return;
    };

    let db = Db::connect(&pg_url).await.expect("connect live postgres");
    db.ping().await.expect("ping live postgres");
    assert_eq!(db.backend(), syathir::orm::Backend::Postgres);

    // Clean slate for repeatable runs
    for sql in [
        "DROP MATERIALIZED VIEW IF EXISTS live_pg_top_products",
        "DROP TABLE IF EXISTS live_pg_events_2026",
        "DROP TABLE IF EXISTS live_pg_events",
        "DROP TABLE IF EXISTS live_pg_order_items",
        "DROP TABLE IF EXISTS live_pg_products",
        "DROP TABLE IF EXISTS syathir_outbox",
    ] {
        db.exec(sql, ()).await.expect("cleanup ddl");
    }

    // 1. Schema Blueprint DDL on Postgres
    Schema::create("live_pg_products", |t| {
        t.big_increments("id");
        t.big_integer("tenant_id");
        t.string("sku").unique();
        t.string("name");
        t.big_integer("price");
        t.big_integer("version").default("1");
        t.json("meta").nullable();
    })
    .run(&db)
    .await
    .expect("create live_pg_products");

    Schema::create("live_pg_order_items", |t| {
        t.big_increments("id");
        t.big_integer("product_id");
        t.big_integer("qty");
    })
    .run(&db)
    .await
    .expect("create live_pg_order_items");

    // 2. Bulk insert_many_returning_rows + upsert_many + update_many
    let inserted = db
        .table("live_pg_products")
        .insert_many_returning_rows(
            &["tenant_id", "sku", "name", "price", "version"],
            &[
                vec![1i64.into_param(), "SKU-1".into_param(), "Keyboard".into_param(), 100i64.into_param(), 1i64.into_param()],
                vec![1i64.into_param(), "SKU-2".into_param(), "Mouse".into_param(), 50i64.into_param(), 1i64.into_param()],
                vec![2i64.into_param(), "SKU-3".into_param(), "Monitor".into_param(), 300i64.into_param(), 1i64.into_param()],
            ],
        )
        .await
        .expect("insert_many_returning_rows");
    assert_eq!(inserted.len(), 3);
    let p1_id: i64 = inserted[0].try_get("", "id").expect("p1 id");

    // Upsert updates existing SKU-1 price on conflict
    db.table("live_pg_products")
        .upsert_many(
            &["tenant_id", "sku", "name", "price", "version"],
            &[vec![1i64.into_param(), "SKU-1".into_param(), "Keyboard Pro".into_param(), 120i64.into_param(), 1i64.into_param()]],
            &["sku"],
            &["name", "price"],
        )
        .await
        .expect("upsert_many");

    let price_1: Option<i64> = db
        .table("live_pg_products")
        .where_eq("sku", "SKU-1")
        .value("price")
        .await
        .expect("fetch SKU-1 price");
    assert_eq!(price_1, Some(120));

    // update_many updates SKU-2 in bulk
    let updated_many = db
        .table("live_pg_products")
        .update_many(
            "sku",
            &["price"],
            &[("SKU-2".into_param(), vec![65i64.into_param()])],
        )
        .await
        .expect("update_many");
    assert_eq!(updated_many, 1);

    // 3. Optimistic Locking (update_versioned)
    let updated = db
        .table("live_pg_products")
        .where_eq("id", p1_id)
        .update_versioned("version", 1, &[("price", 135i64.into_param())])
        .await
        .expect("optimistic lock v1 -> v2 succeeds");
    assert_eq!(updated, 1);

    let conflict = db
        .table("live_pg_products")
        .where_eq("id", p1_id)
        .update_versioned("version", 1, &[("price", 999i64.into_param())])
        .await;
    assert!(
        matches!(conflict, Err(SyathirError::Conflict(_))),
        "stale optimistic lock version must return Conflict, got: {conflict:?}"
    );

    // 4. Snapshot (REPEATABLE READ READ ONLY), Read-Write REPEATABLE READ + FOR UPDATE SKIP LOCKED, and SERIALIZABLE retry
    let snap_tx = db.begin_snapshot().await.expect("begin_snapshot");
    let snap_count = snap_tx
        .table("live_pg_products")
        .where_eq("tenant_id", 1i64)
        .count()
        .await
        .expect("read-only snapshot count");
    assert_eq!(snap_count, 2);
    snap_tx.commit().await.expect("commit snapshot tx");

    let rw_tx = db
        .begin_with_isolation(syathir::orm::IsolationLevel::RepeatableRead, false)
        .await
        .expect("begin_with_isolation RepeatableRead");
    let locked_rows = rw_tx
        .table("live_pg_products")
        .where_eq("tenant_id", 1i64)
        .order_asc("id")
        .for_update_skip_locked()
        .rows()
        .await
        .expect("FOR UPDATE SKIP LOCKED");
    assert_eq!(locked_rows.len(), 2);
    rw_tx.commit().await.expect("commit rw_tx");

    let serial_count: i64 = db
        .transaction_with_options_retry(
            TxOptions::serializable()
                .lock_timeout(Duration::from_secs(3))
                .statement_timeout(Duration::from_secs(5)),
            3,
            Duration::from_millis(20),
            |tx: &syathir::orm::Tx| Box::pin(async move { tx.table("live_pg_products").count().await }),
        )
        .await
        .expect("serializable retry tx");
    assert_eq!(serial_count, 3);

    // 5. Window Function + LATERAL JOIN on Postgres
    db.exec(
        "INSERT INTO live_pg_order_items (product_id, qty) VALUES ($1, $2), ($1, $3)",
        (p1_id, 2i64, 5i64),
    )
    .await
    .expect("insert order items");

    let ranked = db
        .table("live_pg_products")
        .select(&["sku", "tenant_id", "price"])
        .select_row_number(&["tenant_id"], &[("price", "DESC")], "rn")
        .order_asc("tenant_id")
        .rows()
        .await
        .expect("window function query");
    assert_eq!(ranked.len(), 3);
    assert_eq!(ranked[0].try_get::<i64>("", "rn").expect("rn"), 1);

    let lateral_rows = db
        .table("live_pg_products")
        .select(&["live_pg_products.sku", "latest_item.qty"])
        .left_join_lateral(
            "SELECT qty FROM live_pg_order_items WHERE live_pg_order_items.product_id = live_pg_products.id ORDER BY id DESC LIMIT 1",
            "latest_item",
            vec![],
        )
        .where_eq("live_pg_products.id", p1_id)
        .rows()
        .await
        .expect("left_join_lateral on postgres");
    assert_eq!(lateral_rows.len(), 1);
    assert_eq!(lateral_rows[0].try_get::<i64>("", "qty").expect("qty"), 5);

    // 6. Materialized View + Range Partitioning on Postgres
    let mv_sql = syathir::orm::create_materialized_view_sql(
        "live_pg_top_products",
        "SELECT id, sku, price FROM live_pg_products WHERE price >= 100",
    )
    .expect("mv sql");
    db.exec(&mv_sql, ()).await.expect("create materialized view");
    syathir::orm::refresh_materialized_view(&db, "live_pg_top_products", false)
        .await
        .expect("refresh materialized view");
    let mv_count = db
        .table("live_pg_top_products")
        .count()
        .await
        .expect("count materialized view");
    assert_eq!(mv_count, 2);

    let parent_sql = syathir::orm::create_range_partition_table_sql(
        "live_pg_events",
        "id BIGINT NOT NULL, created_at DATE NOT NULL",
        "created_at",
    )
    .expect("parent partition sql");
    db.exec(&parent_sql, ()).await.expect("create partitioned parent");
    syathir::orm::create_range_partition(
        &db,
        "live_pg_events",
        "live_pg_events_2026",
        "2026-01-01",
        "2027-01-01",
    )
    .await
    .expect("create range partition");
    db.exec(
        "INSERT INTO live_pg_events (id, created_at) VALUES (1, '2026-06-15')",
        (),
    )
    .await
    .expect("insert into range partition");

    // 7. ScopedDb tenant isolation on Postgres (cannot read tenant 2)
    #[derive(Debug, Clone, Serialize, Deserialize, Record)]
    #[table("live_pg_products")]
    struct LivePgProduct {
        #[pk]
        id: i64,
        #[tenant]
        tenant_id: i64,
        sku: String,
        name: String,
        price: i64,
        version: i64,
    }
    let tenant1 = db.for_tenant("1").expect("tenant 1 scope");
    let t1_rows = LivePgProduct::query(&tenant1)
        .get()
        .await
        .expect("scoped Record::query on postgres");
    assert_eq!(t1_rows.len(), 2);
    assert!(t1_rows.iter().all(|r| r.tenant_id == 1));

    // 8. Transactional Outbox on Postgres (rollback discards, commit persists & claim_batch with SKIP LOCKED)
    syathir::orm::Outbox::ensure_table(&db)
        .await
        .expect("outbox ensure_table");
    let tx_rb = db.begin().await.expect("begin rollback tx");
    syathir::orm::Outbox::enqueue(&tx_rb, "pg.rolled.back", "agg-1", &json!({ "ok": false }))
        .await
        .expect("enqueue in tx");
    tx_rb.rollback().await.expect("rollback tx");

    let tx_ok = db.begin().await.expect("begin commit tx");
    syathir::orm::Outbox::enqueue(&tx_ok, "pg.committed", "agg-2", &json!({ "ok": true }))
        .await
        .expect("enqueue committed");
    tx_ok.commit().await.expect("commit tx");

    let claim_tx = db.begin().await.expect("begin claim tx");
    let claimed = syathir::orm::Outbox::claim_batch(&claim_tx, 50)
        .await
        .expect("claim_batch FOR UPDATE SKIP LOCKED");
    claim_tx.commit().await.expect("commit claim tx");
    assert!(claimed.iter().any(|m| m.topic == "pg.committed"));
    assert!(!claimed.iter().any(|m| m.topic == "pg.rolled.back"));

    // 9. DatabaseTokenStore on Postgres
    let tok_store = syathir::auth::DatabaseTokenStore::new(Arc::new(db.conn.clone()));
    tok_store.ensure_table().await.expect("token ensure_table");
    let tok = tok_store
        .issue_with_ttl("pg-user-42", Some(Duration::from_secs(300)))
        .await
        .expect("issue token on pg");
    assert_eq!(
        tok_store.subject(&tok).await.expect("lookup token").as_deref(),
        Some("pg-user-42")
    );
    tok_store.revoke(&tok).await.expect("revoke token");
    assert_eq!(tok_store.subject(&tok).await.expect("lookup revoked"), None);

    // 10. DatabaseQueue on Postgres
    #[cfg(feature = "queue")]
    {
        let db_queue = syathir::queue::DatabaseQueue::new(db.conn.clone());
        db_queue.ensure_table().await.expect("queue ensure_table");

        struct PgSmokeJob;
        #[async_trait]
        impl syathir::queue::Job for PgSmokeJob {
            async fn handle(&self) -> Result<()> {
                Ok(())
            }
            fn job_name(&self) -> &str {
                "PgSmokeJob"
            }
            fn serialize_payload(&self) -> Result<String> {
                Ok(json!({ "pg": true }).to_string())
            }
        }

        db_queue.push(Box::new(PgSmokeJob)).await.expect("pg queue push");
        let stats = db_queue.stats().await.expect("pg queue stats");
        assert!(stats.pending >= 1);
    }
}

#[cfg(all(feature = "redis", feature = "redis-queue"))]
#[tokio::test]
async fn live_redis_cache_limiter_tokens_and_atomic_lua_queue() {
    use syathir::http::limiter::LimiterDriver;

    let Ok(redis_url) = std::env::var("SYATHIR_TEST_REDIS_URL") else {
        return;
    };

    // 1. RedisCache
    let run_id = syathir::core::now_ms();
    let cache = syathir::cache::RedisDriver::connect(&redis_url).expect("redis cache connect");
    let key = format!("syathir:live:cache:{run_id}");
    cache
        .set(&key, "hello-redis-8", Duration::from_secs(60))
        .await
        .expect("redis set");
    assert_eq!(
        cache.get(&key).await.expect("redis get").as_deref(),
        Some("hello-redis-8")
    );
    assert!(!cache
        .add(&key, "overwrite", Duration::from_secs(60))
        .await
        .expect("redis add NX"));
    cache.delete(&key).await.expect("redis delete");
    assert_eq!(cache.get(&key).await.expect("redis get deleted"), None);

    // 2. RedisLimiter
    let limiter = syathir::http::limiter::RedisLimiter::new(&redis_url)
        .expect("redis limiter connect");
    let rl_key = format!("syathir:live:rl:{run_id}");
    let s1 = limiter.hit(&rl_key, 2, Duration::from_secs(60)).await.expect("rl 1");
    let s2 = limiter.hit(&rl_key, 2, Duration::from_secs(60)).await.expect("rl 2");
    let s3 = limiter.hit(&rl_key, 2, Duration::from_secs(60)).await.expect("rl 3");
    assert!(s1.allowed);
    assert!(s2.allowed);
    assert!(!s3.allowed);

    // 3. RedisTokenStore
    let tok_store = syathir::auth::RedisTokenStore::new(&redis_url).expect("redis token store");
    let tok = tok_store
        .issue_with_ttl("redis-user-99", Some(Duration::from_secs(120)))
        .await
        .expect("issue redis token");
    assert_eq!(
        tok_store.subject(&tok).await.expect("redis subject").as_deref(),
        Some("redis-user-99")
    );
    let revoked = tok_store
        .revoke_all_for_subject("redis-user-99")
        .await
        .expect("revoke_all redis");
    assert!(revoked >= 1);
    assert_eq!(tok_store.subject(&tok).await.expect("after revoke"), None);

    // 4. RedisQueue atomic Lua scripts (push, pop, extend_lease, dead_letter, retry_failed, ack)
    let registry = Arc::new(syathir::queue::JobRegistry::new());
    registry.register("RedisLuaJob", |_payload| async { Ok(()) });
    let prefix = format!("syathir:live:q:{run_id}");
    let rq = syathir::queue::RedisQueue::connect(&redis_url)
        .expect("redis queue")
        .with_prefix(&prefix)
        .with_registry(registry);

    struct RedisLuaJob;
    #[async_trait]
    impl syathir::queue::Job for RedisLuaJob {
        async fn handle(&self) -> Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            "RedisLuaJob"
        }
        fn max_retries(&self) -> u32 {
            2
        }
        fn serialize_payload(&self) -> Result<String> {
            Ok(json!({ "lua": true }).to_string())
        }
    }

    rq.push(Box::new(RedisLuaJob)).await.expect("redis queue push");
    let job = rq.pop().await.expect("redis queue pop").expect("job popped");
    let job_id = job.job_id().expect("job has id").to_string();

    // Atomic extend_lease Lua script
    rq.extend_lease(&job_id)
        .await
        .expect("extend_lease lua must succeed for in-flight job");

    // Atomic dead_letter Lua script
    rq.dead_letter(&job_id, "simulated poison error")
        .await
        .expect("dead_letter lua");
    let failed = rq.list_failed().await.expect("list_failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].metadata.job_id, job_id);

    // Retry from DLQ back to pending
    assert!(rq.retry_failed(&job_id).await.expect("retry_failed"));
    let retried = rq.pop().await.expect("pop retried").expect("retried job");
    let retried_id = retried.job_id().expect("retried job id").to_string();
    rq.ack(&retried_id).await.expect("ack retried");
}
