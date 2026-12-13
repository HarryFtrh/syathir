use syathir::orm::{ConnectionTrait, DatabaseBackend, Db, SqlExt, Statement, Value};

#[tokio::test]
async fn test_postgres_rls_jsonb_fts_and_skip_locked() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {

        return;
    };

    let db = Db::postgres(&pg_url).await.expect("connect to TEST_POSTGRES_URL");

    db.exec("DROP TABLE IF EXISTS _syathir_ci_items", ())
        .await
        .unwrap();
    db.exec(
        "CREATE TABLE _syathir_ci_items (
            id BIGSERIAL PRIMARY KEY,
            tenant_id BIGINT NOT NULL,
            name TEXT NOT NULL,
            meta JSONB NOT NULL DEFAULT '{}'::jsonb
        )",
        (),
    )
    .await
    .unwrap();
    db.exec("ALTER TABLE _syathir_ci_items ENABLE ROW LEVEL SECURITY", ())
        .await
        .unwrap();
    db.exec("ALTER TABLE _syathir_ci_items FORCE ROW LEVEL SECURITY", ())
        .await
        .unwrap();
    db.exec(
        "CREATE POLICY ci_items_tenant_rls ON _syathir_ci_items
         FOR ALL USING (
            tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
         )",
        (),
    )
    .await
    .unwrap();

    db.with_tenant_transaction("101", |txn| {
        Box::pin(async move {
            txn.execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO _syathir_ci_items (tenant_id, name, meta) VALUES ($1, $2, $3::jsonb)",
                vec![
                    Value::from(101_i64),
                    Value::from("Industrial Packing Tape"),
                    Value::from(r#"{"tier":"gold","tags":["warehouse"]}"#),
                ],
            ))
            .await
            .map_err(|e| syathir::SyathirError::Internal(e.to_string()))?;
            Ok(())
        })
    })
    .await
    .unwrap();

    db.with_tenant_transaction("202", |txn| {
        Box::pin(async move {
            txn.execute(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO _syathir_ci_items (tenant_id, name, meta) VALUES ($1, $2, $3::jsonb)",
                vec![
                    Value::from(202_i64),
                    Value::from("Secret Other Tenant Item"),
                    Value::from(r#"{"tier":"silver"}"#),
                ],
            ))
            .await
            .map_err(|e| syathir::SyathirError::Internal(e.to_string()))?;
            Ok(())
        })
    })
    .await
    .unwrap();

    db.with_tenant_transaction("101", |txn| {
        Box::pin(async move {
            let rows = ConnectionTrait::query_all(
                txn,
                Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT id, name FROM _syathir_ci_items
                     WHERE meta->>'tier' = $1
                       AND meta ? $2
                       AND to_tsvector('simple', name) @@ plainto_tsquery('simple', $3)
                     FOR UPDATE SKIP LOCKED",
                    vec![
                        Value::from("gold"),
                        Value::from("tags"),
                        Value::from("Packing Tape"),
                    ],
                ))
                .await
                .map_err(|e| syathir::SyathirError::Internal(e.to_string()))?;
            assert_eq!(rows.len(), 1);
            Ok(())
        })
    })
    .await
    .unwrap();

    let _ = db.exec("DROP TABLE IF EXISTS _syathir_ci_items", ()).await;

    // Verify Migrator SQL execution + DatabaseQueue FOR UPDATE SKIP LOCKED + Worker on live Postgres
    let tmp = std::env::temp_dir().join(format!("syathir_pg_mig_{}", syathir::UuidV7::new()));
    let mig_dir = tmp.join("migrations");
    std::fs::create_dir_all(&mig_dir).unwrap();
    std::fs::write(
        mig_dir.join("20261213000001_create_pg_ci_orders.sql"),
        "-- migrate:up\n\
         CREATE TABLE IF NOT EXISTS _syathir_pg_ci_orders (\n\
           id BIGSERIAL PRIMARY KEY,\n\
           tenant_id BIGINT NOT NULL,\n\
           status TEXT NOT NULL\n\
         );\n\
         -- migrate:down\n\
         DROP TABLE IF EXISTS _syathir_pg_ci_orders;\n",
    )
    .unwrap();
    let migrator = syathir::orm::Migrator::new(&mig_dir);
    let _ = migrator.down(&db, 1).await;
    let applied = migrator.up(&db).await.unwrap();
    assert_eq!(applied.len(), 1);

    let registry = std::sync::Arc::new(syathir::queue::JobRegistry::new());
    registry.register("PgCiJob", |_| async { Ok(()) });
    let pg_queue = std::sync::Arc::new(
        syathir::queue::DatabaseQueue::new(db.conn.clone())
            .with_table("_syathir_pg_ci_jobs")
            .with_registry(registry),
    );
    pg_queue.ensure_table().await.unwrap();

    struct PgCiJob;
    #[async_trait::async_trait]
    impl syathir::queue::Job for PgCiJob {
        async fn handle(&self) -> syathir::Result<()> {
            Ok(())
        }
        fn job_name(&self) -> &str {
            "PgCiJob"
        }
    }
    syathir::queue::Queue::push(&*pg_queue, Box::new(PgCiJob)).await.unwrap();
    let worker = syathir::queue::Worker::new(pg_queue).without_restart_signal();
    assert!(worker.process_next().await.unwrap());

    let _ = db.exec("DROP TABLE IF EXISTS _syathir_pg_ci_jobs_failed", ()).await;
    let _ = db.exec("DROP TABLE IF EXISTS _syathir_pg_ci_jobs", ()).await;
    let _ = migrator.down(&db, 1).await;
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(all(feature = "redis-cache", feature = "redis-feature", feature = "redis-limiter"))]
#[tokio::test]
async fn test_redis_cache_feature_and_limiter_roundtrip() {
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use syathir::cache::{Cache, RedisDriver};
    use syathir::feature::{FeatureManager, RedisFeatureDriver};
    use syathir::limiter::{LimiterDriver, RedisLimiter};

    let cache = Cache::new(std::sync::Arc::new(
        RedisDriver::connect(&redis_url).expect("connect redis cache"),
    ));
    cache
        .put("syathir:ci:ping", &"pong", std::time::Duration::from_secs(30))
        .await
        .unwrap();
    let got: Option<String> = cache.get("syathir:ci:ping").await.unwrap();
    assert_eq!(got.as_deref(), Some("pong"));

    let feat = FeatureManager::with_driver(std::sync::Arc::new(
        RedisFeatureDriver::connect(&redis_url).expect("connect redis feature"),
    ));
    feat.activate("ci_flag").await;
    assert!(feat.active("ci_flag").await);
    feat.deactivate("ci_flag").await;

    let limiter = RedisLimiter::new(&redis_url).expect("connect redis limiter");
    let status = limiter
        .hit("syathir:ci:rl", 10, std::time::Duration::from_secs(60))
        .await
        .unwrap();
    assert!(status.allowed);
}
