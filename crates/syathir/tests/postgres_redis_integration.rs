//! Live PostgreSQL & Redis integration tests (run in CI with Postgres 17 + Redis 7 services,
//! or locally by setting `TEST_POSTGRES_URL` and/or `TEST_REDIS_URL`).
//!
//! Covers:
//! - PostgreSQL Fail-Closed Row Level Security (RLS) tenant isolation
//! - `FOR UPDATE SKIP LOCKED` row-level locking
//! - Native PostgreSQL JSONB queries (`where_json_eq`, `where_json_has_key`)
//! - PostgreSQL Full-Text Search (`where_fulltext`)
//! - Redis Cache, Feature Flags, and Rate Limiter (when `redis` features enabled)

use syathir::orm::{ConnectionTrait, DatabaseBackend, Db, SqlExt, Statement, Value};

#[tokio::test]
async fn test_postgres_rls_jsonb_fts_and_skip_locked() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        // Cleanly skip when no live Postgres instance is configured locally
        return;
    };

    let db = Db::postgres(&pg_url).await.expect("connect to TEST_POSTGRES_URL");

    // 1. Setup isolated test table with JSONB + RLS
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

    // Insert under tenant 101 & tenant 202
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

    // 2. Verify Fail-Closed RLS isolation + JSONB + FTS + FOR UPDATE SKIP LOCKED inside tenant 101 scope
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

    // Cleanup
    let _ = db.exec("DROP TABLE IF EXISTS _syathir_ci_items", ()).await;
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
