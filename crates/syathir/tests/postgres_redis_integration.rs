use syathir::orm::{ConnectionTrait, DatabaseBackend, Db, SqlExt, Statement, Value};

#[tokio::test]
async fn test_postgres_rls_jsonb_fts_and_skip_locked() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    let db = Db::postgres(&pg_url)
        .await
        .expect("connect to TEST_POSTGRES_URL");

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
    db.exec(
        "ALTER TABLE _syathir_ci_items ENABLE ROW LEVEL SECURITY",
        (),
    )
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
                ),
            )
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
    syathir::queue::Queue::push(&*pg_queue, Box::new(PgCiJob))
        .await
        .unwrap();
    let worker = syathir::queue::Worker::new(pg_queue).without_restart_signal();
    assert!(worker.process_next().await.unwrap());

    let _ = db
        .exec("DROP TABLE IF EXISTS _syathir_pg_ci_jobs_failed", ())
        .await;
    let _ = db
        .exec("DROP TABLE IF EXISTS _syathir_pg_ci_jobs", ())
        .await;
    let _ = migrator.down(&db, 1).await;
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(all(
    feature = "redis-cache",
    feature = "redis-feature",
    feature = "redis-limiter"
))]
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
        .put(
            "syathir:ci:ping",
            &"pong",
            std::time::Duration::from_secs(30),
        )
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

#[cfg(all(
    feature = "postgres",
    feature = "database-queue",
    feature = "database-auth"
))]
#[tokio::test]
async fn test_postgres_migrator_seeder_outbox_and_rbac_integration() {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };

    use syathir::auth::{DatabaseRbacStore, RbacPolicy};
    use syathir::event::DatabaseOutbox;
    use syathir::orm::{Db, Migrator, SqlExt, SqlSeeder};

    let db = Db::connect(&db_url).await.expect("connect live postgres");

    let tmp = std::env::temp_dir().join(format!("syathir_pg_ext_{}", std::process::id()));
    let mig_dir = tmp.join("migrations");
    let seed_dir = tmp.join("seeders");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&mig_dir).unwrap();
    std::fs::create_dir_all(&seed_dir).unwrap();

    std::fs::write(
        mig_dir.join("20261214000001_ci_items.sql"),
        "-- migrate:up\nCREATE TABLE IF NOT EXISTS ci_items (id SERIAL PRIMARY KEY, code TEXT NOT NULL UNIQUE);\n-- migrate:down\nDROP TABLE IF EXISTS ci_items;\n",
    )
    .unwrap();
    std::fs::write(
        mig_dir.join("20261214000002_ci_items_idx.sql"),
        "-- migrate:up\n-- migrate:no-transaction\nCREATE INDEX CONCURRENTLY IF NOT EXISTS idx_ci_items_code ON ci_items (code);\n-- migrate:down\nDROP INDEX IF EXISTS idx_ci_items_code;\n",
    )
    .unwrap();
    std::fs::write(
        seed_dir.join("001_ci_seed.sql"),
        "INSERT INTO ci_items (code) VALUES ('CI-001') ON CONFLICT (code) DO NOTHING;\n",
    )
    .unwrap();

    let migrator = Migrator::new(&mig_dir).with_table("ci_syathir_migrations");
    let _ = db
        .exec("DROP TABLE IF EXISTS ci_syathir_migrations", ())
        .await;
    let _ = db.exec("DROP TABLE IF EXISTS ci_items", ()).await;
    let ran = migrator.up(&db).await.expect("pg migrator up");
    assert_eq!(ran.len(), 2);

    let seeder = SqlSeeder::new(&seed_dir);
    let _ = db
        .exec(
            "DELETE FROM syathir_seeders WHERE seeder = '001_ci_seed'",
            (),
        )
        .await;
    assert_eq!(seeder.run(&db, false).await.unwrap(), vec!["001_ci_seed"]);
    assert!(seeder.run(&db, false).await.unwrap().is_empty());

    let outbox = DatabaseOutbox::from_db(&db)
        .with_table("ci_event_outbox")
        .unwrap();
    outbox.ensure_table().await.unwrap();
    let tx = db.begin().await.unwrap();
    outbox
        .record_in_tx(&tx, "order.created", &serde_json::json!({ "id": 1 }))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let report = outbox
        .poll_and_dispatch(10, |_msg| async { Ok(()) })
        .await
        .unwrap();
    assert!(report.dispatched >= 1);

    let rbac = DatabaseRbacStore::from_db(&db);
    rbac.ensure_tables().await.unwrap();
    let role_id = rbac
        .upsert_role("CI_MANAGER", "CI Manager", None, false)
        .await
        .unwrap();
    rbac.seed_permissions(&[
        ("ci:read", "ci", "Read CI"),
        ("ci:delete", "ci", "Delete CI"),
    ])
    .await
    .unwrap();
    rbac.set_role_permissions(role_id, &["ci:read".into(), "ci:delete".into()])
        .await
        .unwrap();
    rbac.assign_scoped_role(9001, "CI_MANAGER", "branch", "B1")
        .await
        .unwrap();
    rbac.deny_permission_for_user(9001, "ci:delete", "branch", "B1")
        .await
        .unwrap();
    let eff = rbac
        .effective_user_permissions(9001, Some(("branch", "B1")))
        .await
        .unwrap();
    let policy = RbacPolicy::default();
    assert!(policy.allows_multi(&eff.roles, &eff.permissions, "ci:read"));
    assert!(!policy.allows_multi(&eff.roles, &eff.permissions, "ci:delete"));

    let _ = db.exec("DROP TABLE IF EXISTS ci_event_outbox", ()).await;
    let _ = db.exec("DROP TABLE IF EXISTS ci_items", ()).await;
    let _ = db
        .exec("DROP TABLE IF EXISTS ci_syathir_migrations", ())
        .await;
    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(all(feature = "redis", feature = "auth"))]
#[tokio::test]
async fn test_redis_token_store_roundtrip_and_revoke_all() {
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use std::time::Duration;
    use syathir::auth::{RedisTokenStore, TokenStore};

    let store = RedisTokenStore::new(&redis_url)
        .expect("connect redis token store")
        .with_prefix("syathir:ci:tok");

    let long_tok = store
        .issue_with_ttl("ci-user-1", Some(Duration::from_secs(300)))
        .await
        .unwrap();
    let short_tok = store
        .issue_with_ttl("ci-user-1", Some(Duration::from_secs(30)))
        .await
        .unwrap();

    assert_eq!(
        store.subject(&long_tok).await.unwrap().as_deref(),
        Some("ci-user-1")
    );
    assert_eq!(
        store.subject(&short_tok).await.unwrap().as_deref(),
        Some("ci-user-1")
    );

    let revoked = store.revoke_all_for_subject("ci-user-1").await.unwrap();
    assert!(revoked >= 2);
    assert_eq!(store.subject(&long_tok).await.unwrap(), None);
}
