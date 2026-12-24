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
                vec![
                    1i64.into_param(),
                    "SKU-1".into_param(),
                    "Keyboard".into_param(),
                    100i64.into_param(),
                    1i64.into_param(),
                ],
                vec![
                    1i64.into_param(),
                    "SKU-2".into_param(),
                    "Mouse".into_param(),
                    50i64.into_param(),
                    1i64.into_param(),
                ],
                vec![
                    2i64.into_param(),
                    "SKU-3".into_param(),
                    "Monitor".into_param(),
                    300i64.into_param(),
                    1i64.into_param(),
                ],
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
            &[vec![
                1i64.into_param(),
                "SKU-1".into_param(),
                "Keyboard Pro".into_param(),
                120i64.into_param(),
                1i64.into_param(),
            ]],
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
            |tx: &syathir::orm::Tx| {
                Box::pin(async move { tx.table("live_pg_products").count().await })
            },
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
    db.exec(&mv_sql, ())
        .await
        .expect("create materialized view");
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
    db.exec(&parent_sql, ())
        .await
        .expect("create partitioned parent");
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

    // 8. Transactional Outbox on Postgres (rollback discards, commit persists & poll_and_dispatch)
    {
        let outbox = syathir::event::DatabaseOutbox::from_db(&db);
        outbox.ensure_table().await.expect("outbox ensure_table");
        let tx_rb = db.begin().await.expect("begin rollback tx");
        outbox
            .record_in_tx(&tx_rb, "pg.rolled.back", &json!({ "ok": false }))
            .await
            .expect("enqueue in tx");
        tx_rb.rollback().await.expect("rollback tx");

        let tx_ok = db.begin().await.expect("begin commit tx");
        outbox
            .record_in_tx(&tx_ok, "pg.committed", &json!({ "ok": true }))
            .await
            .expect("enqueue committed");
        tx_ok.commit().await.expect("commit tx");

        let seen = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let seen_c = seen.clone();
        outbox
            .poll_and_dispatch(50, move |msg| {
                let seen_c = seen_c.clone();
                async move {
                    seen_c.lock().await.push(msg.topic);
                    Ok(())
                }
            })
            .await
            .expect("poll_and_dispatch");
        let topics = seen.lock().await;
        assert!(topics.iter().any(|t| t == "pg.committed"));
        assert!(!topics.iter().any(|t| t == "pg.rolled.back"));
    }

    // 9. DatabaseTokenStore on Postgres
    let tok_store = syathir::auth::DatabaseTokenStore::new(Arc::new(db.conn.clone()));
    tok_store.ensure_table().await.expect("token ensure_table");
    let tok = tok_store
        .issue_with_ttl("pg-user-42", Some(Duration::from_secs(300)))
        .await
        .expect("issue token on pg");
    assert_eq!(
        tok_store
            .subject(&tok)
            .await
            .expect("lookup token")
            .as_deref(),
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

        db_queue
            .push(Box::new(PgSmokeJob))
            .await
            .expect("pg queue push");
        let stats = db_queue.stats().await.expect("pg queue stats");
        assert!(stats.pending >= 1);
    }

    // 11. DatabaseRbacStore on live Postgres 18 (roles, permissions, explicit !deny)
    let rbac = syathir::auth::DatabaseRbacStore::from_db(&db);
    rbac.ensure_tables().await.expect("pg rbac ensure_tables");
    for perm in ["posts.read", "posts.write", "!posts.delete"] {
        rbac.upsert_permission(perm, perm, Some("posts"))
            .await
            .expect("pg rbac upsert_permission");
    }
    let role_id = rbac
        .upsert_role("pg_editor", "PG Editor", Some("Live PG test role"), false)
        .await
        .expect("pg rbac upsert_role");
    rbac.set_role_permissions(
        role_id,
        &[
            "posts.read".to_string(),
            "posts.write".to_string(),
            "!posts.delete".to_string(),
        ],
    )
    .await
    .expect("pg rbac set_role_permissions");
    rbac.assign_role(77, "pg_editor")
        .await
        .expect("pg rbac assign_role");
    let eff = rbac
        .effective_user_permissions(77, None)
        .await
        .expect("pg rbac effective_user_permissions");
    assert!(eff.permissions.iter().any(|p| p == "posts.write"));
    assert!(eff.permissions.iter().any(|p| p == "!posts.delete"));

    // 12. DatabaseDriver cache + DatabaseLimiter on live Postgres 18
    #[cfg(feature = "database-cache")]
    {
        let db_cache = syathir::cache::DatabaseDriver::new(db.conn.clone());
        db_cache
            .ensure_table()
            .await
            .expect("pg cache ensure_table");
        db_cache
            .set("pg:k1", "val-pg", Duration::from_secs(60))
            .await
            .expect("pg cache set");
        assert_eq!(
            db_cache
                .get("pg:k1")
                .await
                .expect("pg cache get")
                .as_deref(),
            Some("val-pg")
        );
    }
    #[cfg(feature = "database-limiter")]
    {
        let pg_lim = DatabaseLimiter::new(db.conn.clone());
        pg_lim
            .ensure_table()
            .await
            .expect("pg limiter ensure_table");
        let lim_st = syathir::http::limiter::LimiterDriver::hit(
            &pg_lim,
            "pg:rl:1",
            2,
            Duration::from_secs(60),
        )
        .await
        .expect("pg limiter hit");
        assert!(lim_st.allowed);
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
    let limiter =
        syathir::http::limiter::RedisLimiter::new(&redis_url).expect("redis limiter connect");
    let rl_key = format!("syathir:live:rl:{run_id}");
    let s1 = limiter
        .hit(&rl_key, 2, Duration::from_secs(60))
        .await
        .expect("rl 1");
    let s2 = limiter
        .hit(&rl_key, 2, Duration::from_secs(60))
        .await
        .expect("rl 2");
    let s3 = limiter
        .hit(&rl_key, 2, Duration::from_secs(60))
        .await
        .expect("rl 3");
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
        tok_store
            .subject(&tok)
            .await
            .expect("redis subject")
            .as_deref(),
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

    rq.push(Box::new(RedisLuaJob))
        .await
        .expect("redis queue push");
    let job = rq
        .pop()
        .await
        .expect("redis queue pop")
        .expect("job popped");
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

    // 5. RedisBroadcastClusterDriver cross-node pub/sub on live Redis 8
    let pub_hub = syathir::http::realtime::broadcast::BroadcastHub::new()
        .with_redis_cluster(&redis_url)
        .expect("pub redis cluster");
    let sub_hub = syathir::http::realtime::broadcast::BroadcastHub::new()
        .with_redis_cluster(&redis_url)
        .expect("sub redis cluster");
    let sub_prefix = format!("syathir:live:bcast:{run_id}");
    let sub_task = sub_hub.spawn_redis_subscriber_with_prefix(&redis_url, &sub_prefix);
    let mut rx = sub_hub.subscribe("orders").await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let driver = syathir::http::realtime::broadcast::RedisBroadcastClusterDriver::new(&redis_url)
        .expect("driver")
        .with_prefix(&sub_prefix);
    let pub_hub2 = syathir::http::realtime::broadcast::BroadcastHub::new().with_cluster(driver);
    let _ = pub_hub;
    pub_hub2
        .publish("orders", "order.created", json!({ "id": 999 }))
        .await;
    let received = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("redis pubsub timeout")
        .expect("redis pubsub msg");
    assert_eq!(received.event, "order.created");
    assert_eq!(received.data["id"], 999);
    sub_task.abort();
}

#[cfg(feature = "mysql")]
#[tokio::test]
async fn live_mysql_mariadb_orm_cache_limiter_queue_and_notifications() {
    let Ok(mysql_url) = std::env::var("SYATHIR_TEST_MYSQL_URL") else {
        return;
    };

    let db = Db::connect(&mysql_url)
        .await
        .expect("connect live mysql/mariadb");
    db.ping().await.expect("ping live mysql/mariadb");
    assert_eq!(db.backend(), syathir::orm::Backend::MySql);

    db.exec("DROP TABLE IF EXISTS live_my_items", ())
        .await
        .expect("drop live_my_items");
    Schema::create("live_my_items", |t| {
        t.big_increments("id");
        t.string("sku").unique();
        t.big_integer("qty");
    })
    .run(&db)
    .await
    .expect("create live_my_items on mysql");

    // ON DUPLICATE KEY UPDATE upsert_many on live MySQL/MariaDB
    db.table("live_my_items")
        .upsert_many(
            &["sku", "qty"],
            &[
                vec!["MY-1".into_param(), 10i64.into_param()],
                vec!["MY-2".into_param(), 20i64.into_param()],
            ],
            &["sku"],
            &["qty"],
        )
        .await
        .expect("mysql upsert_many insert");
    db.table("live_my_items")
        .upsert_many(
            &["sku", "qty"],
            &[vec!["MY-1".into_param(), 55i64.into_param()]],
            &["sku"],
            &["qty"],
        )
        .await
        .expect("mysql upsert_many update");
    let qty: Option<i64> = db
        .table("live_my_items")
        .where_eq("sku", "MY-1")
        .value("qty")
        .await
        .expect("mysql select value");
    assert_eq!(qty, Some(55));

    // DatabaseLimiter on MySQL (verifies `key` backtick quoting!)
    #[cfg(feature = "database-limiter")]
    {
        let lim = DatabaseLimiter::new(db.conn.clone());
        lim.ensure_table()
            .await
            .expect("mysql limiter ensure_table");
        let rl_key = format!("my:rl:{}", syathir::core::now_ms());
        let r1 =
            syathir::http::limiter::LimiterDriver::hit(&lim, &rl_key, 2, Duration::from_secs(60))
                .await
                .expect("mysql limiter hit 1");
        let r2 =
            syathir::http::limiter::LimiterDriver::hit(&lim, &rl_key, 2, Duration::from_secs(60))
                .await
                .expect("mysql limiter hit 2");
        let r3 =
            syathir::http::limiter::LimiterDriver::hit(&lim, &rl_key, 2, Duration::from_secs(60))
                .await
                .expect("mysql limiter hit 3");
        assert!(r1.allowed && r2.allowed && !r3.allowed);
    }

    // DatabaseDriver cache on MySQL
    #[cfg(feature = "database-cache")]
    {
        let c = syathir::cache::DatabaseDriver::new(db.conn.clone());
        c.ensure_table().await.expect("mysql cache ensure_table");
        c.set("my:c1", "hello-mariadb", Duration::from_secs(60))
            .await
            .expect("mysql cache set");
        assert_eq!(
            c.get("my:c1").await.expect("mysql cache get").as_deref(),
            Some("hello-mariadb")
        );
    }

    // SqlDatabaseChannel on MySQL (verifies `read` backtick quoting!)
    #[cfg(feature = "notify")]
    {
        let ch = syathir::notify::SqlDatabaseChannel::new(db.conn.clone());
        ch.ensure_table().await.expect("mysql notify ensure_table");
        let n = DatabaseNotification::new(
            "user-1",
            json!({ "event": "order.shipped", "tracking": "#123" }),
        );
        DatabaseChannel::store(&ch, n)
            .await
            .expect("mysql notify store");
        let unread = ch
            .unread_for_user("user-1", 10)
            .await
            .expect("mysql notify unread_for_user");
        assert!(!unread.is_empty());
        ch.mark_all_as_read("user-1")
            .await
            .expect("mysql notify mark_all_as_read");
    }
}

#[cfg(all(feature = "smtp", feature = "search", feature = "clickhouse"))]
#[tokio::test]
async fn live_smtp_meilisearch_and_clickhouse() {
    // 1. Live SMTP delivery to Mailpit
    if let Ok(port_str) = std::env::var("SYATHIR_TEST_SMTP_PORT") {
        let port: u16 = port_str.parse().expect("valid smtp port");
        let mailer = syathir::mail::Mail::smtp(
            syathir::mail::SmtpConfig::new("127.0.0.1", port)
                .from_address("noreply@syathir.dev")
                .from_name("Syathir Live Test")
                .starttls(false),
        );
        let msg = syathir::mail::Message::to("qa@syathir.dev")
            .subject("Live SMTP Verification")
            .body("Hello from Syathir live SMTP test!");
        mailer.send(msg).await.expect("live SMTP send to Mailpit");
    }

    // 2. Live Meilisearch 1.12
    if let Ok(meili_url) = std::env::var("SYATHIR_TEST_MEILI_URL") {
        use syathir::search::{SearchDocument, SearchEngine, SearchQuery};
        let key = std::env::var("SYATHIR_TEST_MEILI_KEY").ok();
        let engine = syathir::search::MeilisearchEngine::new(&meili_url, key);
        let idx = format!("syathir_live_{}", syathir::core::now_ms());
        let mut fields = serde_json::Map::new();
        fields.insert("title".into(), json!("Mechanical Keyboard Pro"));
        fields.insert("sku".into(), json!("KB-9000"));
        let doc = SearchDocument::new("doc-1", fields);
        engine
            .index_documents(&idx, &[doc])
            .await
            .expect("meili index_documents");
        let mut found = false;
        for _ in 0..30 {
            if let Ok(res) = engine.search(&SearchQuery::new(&idx, "Mechanical")).await {
                if res.total >= 1 {
                    found = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        assert!(found, "Meilisearch must return indexed document");
        engine
            .delete_documents(&idx, &["doc-1".to_string()])
            .await
            .expect("meili delete_documents");
    }

    // 3. Live ClickHouse 24.8
    if let Ok(ch_url) = std::env::var("SYATHIR_TEST_CLICKHOUSE_URL") {
        let cfg = syathir::orm::ClickHouseConfig::new(&ch_url, "default")
            .with_auth("default", "syathir_ch_pw");
        let ch = syathir::orm::ClickHouseClient::new(cfg);
        ch.ping().await.expect("clickhouse ping");
        ch.execute("DROP TABLE IF EXISTS syathir_live_metrics", &[])
            .await
            .expect("ch drop");
        ch.execute(
            "CREATE TABLE syathir_live_metrics (id UInt64, name String, val Int64) ENGINE = MergeTree() ORDER BY id",
            &[],
        )
        .await
        .expect("ch create table");
        ch.insert_rows(
            "syathir_live_metrics",
            &[
                json!({ "id": 1, "name": "orders", "val": 42 }),
                json!({ "id": 2, "name": "orders", "val": 58 }),
            ],
        )
        .await
        .expect("ch insert_rows");
        let total: Option<i64> = ch
            .query_scalar("SELECT sum(val) FROM syathir_live_metrics", &[])
            .await
            .expect("ch query_scalar");
        assert_eq!(total, Some(100));
    }
}
