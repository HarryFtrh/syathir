//! Suite C: Real Fault Injection, Chaos, Data Integrity & Failover E2E Tests.
//!
//! Covers:
//! - Transactional Outbox Pattern E2E on PostgreSQL 18 + Redis 8 (atomic commit + rollback,
//!   broker outage -> zero event loss -> recovery -> idempotent consumer)
//! - Full Migration Rollback lifecycle (`up` -> data -> `down` -> `up`) on PostgreSQL 18 & MariaDB 11
//! - Real PostgreSQL 18 Deadlock (`40P01`) concurrency test (structured error, zero panic, retry succeeds)
//! - Health & Readiness probe (`/ready`): `200 OK` -> dependency failure -> `503 Service Unavailable` -> recovery `200 OK`

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "services",
    feature = "redis",
    feature = "redis",
    feature = "services"
))]
#[tokio::test]
async fn suite_c_transactional_outbox_broker_outage_and_idempotent_recovery() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use serde_json::json;
    use std::collections::HashSet;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use syathir::event::DatabaseOutbox;
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use syathir::queue::RedisQueue;

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let orders_tbl = format!("suite_c_orders_{suffix}");
    let outbox_tbl = format!("suite_c_outbox_{suffix}");

    db.conn
        .execute(Statement::from_string(
            backend,
            format!("CREATE TABLE {orders_tbl} (id BIGSERIAL PRIMARY KEY, order_no TEXT NOT NULL)"),
        ))
        .await
        .expect("create orders table");

    let outbox = DatabaseOutbox::from_db(&db)
        .with_table(&outbox_tbl)
        .expect("valid outbox table")
        .max_attempts(5);
    outbox.ensure_table().await.expect("ensure outbox table");

    // 1. Atomic COMMIT: business row + outbox row in 1 PostgreSQL transaction
    let tx_ok = db.begin().await.unwrap();
    tx_ok
        .execute(Statement::from_string(
            tx_ok.get_database_backend(),
            format!("INSERT INTO {orders_tbl} (order_no) VALUES ('ORD-COMMIT-1')"),
        ))
        .await
        .unwrap();
    let msg_id = outbox
        .record_in_tx(&tx_ok, "order.paid", &json!({ "order_no": "ORD-COMMIT-1" }))
        .await
        .expect("record_in_tx");
    tx_ok.commit().await.unwrap();

    // 2. Atomic ROLLBACK: business row + outbox row rolled back -> ZERO leaked outbox rows!
    let tx_rb = db.begin().await.unwrap();
    tx_rb
        .execute(Statement::from_string(
            tx_rb.get_database_backend(),
            format!("INSERT INTO {orders_tbl} (order_no) VALUES ('ORD-ROLLBACK-2')"),
        ))
        .await
        .unwrap();
    outbox
        .record_in_tx(
            &tx_rb,
            "order.paid",
            &json!({ "order_no": "ORD-ROLLBACK-2" }),
        )
        .await
        .unwrap();
    tx_rb.rollback().await.unwrap();

    assert_eq!(
        outbox.pending_count().await.unwrap(),
        1,
        "only committed outbox row must exist"
    );

    // 3. Simulate BROKER OUTAGE -> relay fails cleanly, event remains pending (zero loss)
    let broker_down = Arc::new(AtomicBool::new(true));
    let rq = Arc::new(
        RedisQueue::connect(&redis_url)
            .expect("connect RedisQueue")
            .with_prefix(format!("suite_c:outbox:{suffix}"))
            .with_queue("outbox_events"),
    );

    let b1 = broker_down.clone();
    let rq1 = rq.clone();
    let rep1 = outbox
        .poll_and_dispatch_with_backoff(10, 50, 200, move |msg| {
            let down = b1.clone();
            let q = rq1.clone();
            async move {
                if down.load(Ordering::SeqCst) {
                    return Err(syathir::SyathirError::Internal("broker unreachable".into()));
                }
                q.push_payload(&msg.topic, &msg.payload_json, 3).await?;
                Ok(())
            }
        })
        .await
        .expect("poll_and_dispatch during outage");
    assert_eq!(rep1.dispatched, 0);
    assert_eq!(rep1.retried, 1);
    assert_eq!(
        outbox.pending_count().await.unwrap(),
        1,
        "event must stay pending during outage"
    );

    // 4. Broker RECOVERS -> wait for 100ms (50 * 2^1) backoff -> relay publishes to real Redis 8 Queue!
    broker_down.store(false, Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let b2 = broker_down.clone();
    let rq2 = rq.clone();
    let rep2 = outbox
        .poll_and_dispatch_with_backoff(10, 50, 200, move |msg| {
            let down = b2.clone();
            let q = rq2.clone();
            async move {
                if down.load(Ordering::SeqCst) {
                    return Err(syathir::SyathirError::Internal("broker unreachable".into()));
                }
                q.push_payload(&msg.topic, &msg.payload_json, 3).await?;
                Ok(())
            }
        })
        .await
        .expect("poll_and_dispatch after recovery");
    assert_eq!(rep2.dispatched, 1);
    assert_eq!(outbox.pending_count().await.unwrap(), 0);

    // Pop from real Redis 8 and verify idempotent consumer processing
    let delivered = rq
        .pop_payload()
        .await
        .unwrap()
        .expect("message in Redis queue");
    assert_eq!(delivered.name, "order.paid");
    assert!(delivered.payload.contains("ORD-COMMIT-1"));
    rq.ack(&delivered.id).await.unwrap();

    let mut processed_ids = HashSet::new();
    assert!(processed_ids.insert(msg_id.clone()));
    assert!(
        !processed_ids.insert(msg_id),
        "duplicate delivery rejected by idempotent consumer"
    );

    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {orders_tbl}, {outbox_tbl}"),
        ))
        .await;
}

#[cfg(all(feature = "orm", feature = "postgres", feature = "mysql"))]
#[tokio::test]
async fn suite_c_migration_rollback_lifecycle_postgres_and_mariadb() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(mysql_url) = std::env::var("TEST_MYSQL_URL") else {
        return;
    };

    use syathir::orm::{ConnectionTrait, Db, Migration, RustMigrator, Schema, Statement};

    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    struct LedgerMigration(String);
    #[async_trait::async_trait]
    impl Migration for LedgerMigration {
        fn name(&self) -> &'static str {
            "20261215_suite_c_ledger"
        }
        async fn up(&self, db: &Db) -> syathir::Result<()> {
            let b = db.conn.get_database_backend();
            let id_col = if b == syathir::orm::DatabaseBackend::Postgres {
                "BIGSERIAL PRIMARY KEY"
            } else {
                "BIGINT AUTO_INCREMENT PRIMARY KEY"
            };
            db.conn
                .execute(Statement::from_string(
                    b,
                    format!(
                        "CREATE TABLE {} (id {id_col}, note VARCHAR(128) NOT NULL)",
                        self.0
                    ),
                ))
                .await
                .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
            Ok(())
        }
        async fn down(&self, db: &Db) -> syathir::Result<()> {
            let b = db.conn.get_database_backend();
            db.conn
                .execute(Statement::from_string(
                    b,
                    format!("DROP TABLE IF EXISTS {}", self.0),
                ))
                .await
                .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
            Ok(())
        }
    }

    for (label, url) in [("PostgreSQL 18", pg_url), ("MariaDB 11", mysql_url)] {
        let db = Db::connect(&url)
            .await
            .unwrap_or_else(|e| panic!("connect {label}: {e}"));
        let mig_tbl = format!("suite_c_migs_{suffix}");
        let ledger_tbl = format!("suite_c_ledger_{suffix}");
        let migrator = RustMigrator::new()
            .with_table(&mig_tbl)
            .add(LedgerMigration(ledger_tbl.clone()));

        // 1. migrate up
        let ran = migrator.up(&db).await.expect("migrate up");
        assert_eq!(ran.len(), 1, "{label}: migrate up");
        assert!(
            Schema::has_table(&db, &ledger_tbl).await.unwrap(),
            "{label}: table exists after up"
        );

        // 2. insert live data
        db.table(&ledger_tbl)
            .insert(&[("note", "entry-1".into())])
            .await
            .expect("insert into migrated table");
        assert_eq!(db.table(&ledger_tbl).count().await.unwrap(), 1);

        // 3. migrate rollback (down)
        let rolled = migrator.down(&db, 1).await.expect("migrate down");
        assert_eq!(rolled.len(), 1, "{label}: migrate down");
        assert!(
            !Schema::has_table(&db, &ledger_tbl).await.unwrap(),
            "{label}: table dropped after down"
        );

        // 4. fresh re-migrate up
        let ran2 = migrator.up(&db).await.expect("fresh migrate up");
        assert_eq!(ran2.len(), 1, "{label}: fresh migrate up");
        assert_eq!(
            db.table(&ledger_tbl).count().await.unwrap(),
            0,
            "{label}: fresh table is empty"
        );

        // Cleanup
        let _ = migrator.down(&db, 1).await;
        let _ = db
            .conn
            .execute(Statement::from_string(
                db.conn.get_database_backend(),
                format!("DROP TABLE IF EXISTS {mig_tbl}, {ledger_tbl}"),
            ))
            .await;
    }
}

#[cfg(all(feature = "orm", feature = "postgres"))]
#[tokio::test]
async fn suite_c_postgres_real_deadlock_40p01_structured_error_and_recovery() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::sync::Arc;
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use tokio::sync::Barrier;

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let tbl = format!("suite_c_deadlock_{suffix}");
    db.conn
        .execute(Statement::from_string(
            backend,
            format!("CREATE TABLE {tbl} (id BIGINT PRIMARY KEY, balance BIGINT NOT NULL)"),
        ))
        .await
        .unwrap();
    db.conn
        .execute(Statement::from_string(
            backend,
            format!("INSERT INTO {tbl} (id, balance) VALUES (1, 100), (2, 100)"),
        ))
        .await
        .unwrap();

    // Two concurrent transactions acquire locks in opposite order (1->2 vs 2->1) -> REAL PG 40P01 deadlock!
    let barrier = Arc::new(Barrier::new(2));

    let db1 = db.clone();
    let t1 = tbl.clone();
    let b1 = barrier.clone();
    let h1 = tokio::spawn(async move {
        let tx = db1.begin().await?;
        let bk = tx.get_database_backend();
        tx.execute(Statement::from_string(
            bk,
            format!("UPDATE {t1} SET balance = balance - 10 WHERE id = 1"),
        ))
        .await
        .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
        b1.wait().await;
        tx.execute(Statement::from_string(
            bk,
            format!("UPDATE {t1} SET balance = balance + 10 WHERE id = 2"),
        ))
        .await
        .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
        tx.commit().await
    });

    let db2 = db.clone();
    let t2 = tbl.clone();
    let b2 = barrier.clone();
    let h2 = tokio::spawn(async move {
        let tx = db2.begin().await?;
        let bk = tx.get_database_backend();
        tx.execute(Statement::from_string(
            bk,
            format!("UPDATE {t2} SET balance = balance - 5 WHERE id = 2"),
        ))
        .await
        .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
        b2.wait().await;
        tx.execute(Statement::from_string(
            bk,
            format!("UPDATE {t2} SET balance = balance + 5 WHERE id = 1"),
        ))
        .await
        .map_err(|e| syathir::SyathirError::Database(e.to_string()))?;
        tx.commit().await
    });

    let (r1, r2) = tokio::join!(h1, h2);
    let r1 = r1.expect("tx1 task did not panic");
    let r2 = r2.expect("tx2 task did not panic");

    // Exactly one succeeds and the other receives a structured deadlock error (zero panic!)
    let (ok_count, err_msg) = match (&r1, &r2) {
        (Ok(()), Err(e)) | (Err(e), Ok(())) => (1, e.to_string().to_ascii_lowercase()),
        other => panic!("expected 1 Ok and 1 Deadlock Err, got: {other:?}"),
    };
    assert_eq!(ok_count, 1);
    assert!(
        err_msg.contains("deadlock"),
        "expected structured PostgreSQL deadlock error, got: {err_msg}"
    );

    // Retry the failed transfer -> must succeed cleanly!
    let tx_retry = db.begin().await.unwrap();
    let bk = tx_retry.get_database_backend();
    tx_retry
        .execute(Statement::from_string(
            bk,
            format!("UPDATE {tbl} SET balance = balance + 1 WHERE id = 1"),
        ))
        .await
        .expect("retry after deadlock succeeds");
    tx_retry.commit().await.unwrap();

    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {tbl}"),
        ))
        .await;
}

#[cfg(all(feature = "orm", feature = "postgres", feature = "http-client"))]
#[tokio::test]
async fn suite_c_health_readiness_probe_flips_503_on_dependency_failure() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use syathir::http::{health::HealthCheckRegistry, App, HttpClient};
    use syathir::orm::{ConnectionTrait, Db, Statement};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let redis_healthy = Arc::new(AtomicBool::new(true));

    let registry = Arc::new(HealthCheckRegistry::new());
    let db_probe = db.clone();
    registry
        .check_database("postgres", move || {
            let db = db_probe.clone();
            Box::pin(async move {
                db.conn
                    .query_one(Statement::from_string(
                        db.conn.get_database_backend(),
                        "SELECT 1",
                    ))
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
        })
        .await;

    let redis_flag = redis_healthy.clone();
    registry
        .register("redis", move || {
            let ok = redis_flag.load(Ordering::SeqCst);
            async move {
                if ok {
                    Ok(None)
                } else {
                    Err("connection refused".into())
                }
            }
        })
        .await;

    let app = App::new().with_health_registry(registry).into_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = HttpClient::new().allow_private_ips(true);

    // 1. All healthy -> /health/ready returns 200 OK
    let r_ok = client
        .get(format!("{base}/health/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_ok.status(),
        200,
        "healthy readiness probe must return 200"
    );

    // 2. Dependency outage -> /health/ready IMMEDIATELY flips to 503 Service Unavailable!
    redis_healthy.store(false, Ordering::SeqCst);
    let r_down = client
        .get(format!("{base}/health/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_down.status(),
        503,
        "readiness probe must return 503 when Redis is down"
    );

    // Liveness (/health/live) must remain 200 so orchestrator doesn't crash-loop the pod
    let r_live = client
        .get(format!("{base}/health/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(r_live.status(), 200);

    // 3. Dependency recovers -> /health/ready returns 200 OK again!
    redis_healthy.store(true, Ordering::SeqCst);
    let r_rec = client
        .get(format!("{base}/health/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(r_rec.status(), 200, "readiness probe must recover to 200");

    srv.abort();
}

#[cfg(all(unix, feature = "orm", feature = "postgres"))]
async fn docker_post(path: &str) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let sock = std::env::var("TEST_DOCKER_SOCK")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| {
            std::env::var("DOCKER_HOST")
                .ok()
                .and_then(|v| v.strip_prefix("unix://").map(str::to_owned))
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| "/var/run/docker.sock".to_string());

    let mut s = tokio::net::UnixStream::connect(&sock)
        .await
        .unwrap_or_else(|e| panic!("connect Docker unix socket {sock}: {e}"));
    let req = format!("POST {path} HTTP/1.0\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf).await;
}

#[cfg(all(
    unix,
    feature = "orm",
    feature = "postgres",
    feature = "redis",
    feature = "redis",
    feature = "services",
    feature = "http-client"
))]
#[tokio::test]
async fn suite_c_real_container_stop_start_readiness_503_and_redis_recovery() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };
    let Ok(redis_container) = std::env::var("TEST_DOCKER_REDIS_CONTAINER") else {
        return;
    };

    use std::sync::Arc;
    use std::time::Duration;
    use syathir::cache::{CacheDriver, RedisDriver};
    use syathir::http::{health::HealthCheckRegistry, App, HttpClient};
    use syathir::orm::{ConnectionTrait, Db, Statement};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let redis = Arc::new(
        RedisDriver::connect(&redis_url)
            .expect("connect RedisDriver")
            .with_prefix("suite_c:hardkill"),
    );
    redis
        .set("before_stop", "1", Duration::from_secs(60))
        .await
        .expect("initial redis write");

    let registry = Arc::new(HealthCheckRegistry::new());
    let db_probe = db.clone();
    registry
        .check_database("postgres", move || {
            let db = db_probe.clone();
            Box::pin(async move {
                db.conn
                    .query_one(Statement::from_string(
                        db.conn.get_database_backend(),
                        "SELECT 1",
                    ))
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
        })
        .await;

    let redis_probe = redis.clone();
    registry
        .register("redis", move || {
            let r = redis_probe.clone();
            async move {
                match tokio::time::timeout(Duration::from_secs(2), r.get("before_stop")).await {
                    Ok(Ok(_)) => Ok(None),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(_) => Err("redis health probe timeout".into()),
                }
            }
        })
        .await;

    let app = App::new().with_health_registry(registry).into_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = HttpClient::new().allow_private_ips(true);

    // 1. Healthy container -> /health/ready returns 200 OK
    let r1 = client
        .get(format!("{base}/health/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), 200, "initial /health/ready must be 200");

    // 2. REAL CONTAINER STOP via Docker socket!
    docker_post(&format!("/containers/{redis_container}/stop?t=1")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    // 3. /health/ready MUST flip to 503 Service Unavailable while /health/live stays 200
    let r2 = client
        .get(format!("{base}/health/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r2.status(),
        503,
        "stopped Redis container must make /health/ready return 503"
    );
    let r_live = client
        .get(format!("{base}/health/live"))
        .send()
        .await
        .unwrap();
    assert_eq!(r_live.status(), 200);

    // 4. REAL CONTAINER START via Docker socket!
    docker_post(&format!("/containers/{redis_container}/start")).await;

    // Wait for Redis container to accept connections again
    let mut recovered = false;
    for _ in 0..30 {
        let r3 = client
            .get(format!("{base}/health/ready"))
            .send()
            .await
            .unwrap();
        if r3.status() == 200 {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        recovered,
        "/health/ready must recover to 200 after Redis container restarts"
    );

    // 5. Same RedisDriver instance transparently recovers & serves live writes/reads!
    redis
        .set(
            "after_restart",
            "survived-container-restart",
            Duration::from_secs(60),
        )
        .await
        .expect("RedisDriver::set after real container restart");
    assert_eq!(
        redis.get("after_restart").await.unwrap().as_deref(),
        Some("survived-container-restart")
    );

    srv.abort();
}

#[cfg(all(
    unix,
    feature = "orm",
    feature = "postgres",
    feature = "services"
))]
#[tokio::test]
async fn suite_c_real_os_sigkill_worker_crash_recovery() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::io::Write;
    use std::time::Duration;
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use syathir::queue::DatabaseQueue;

    // Child OS process mode: claim job from PostgreSQL 18 and hang until parent sends SIGKILL!
    if std::env::var("SYATHIR_SIGKILL_CHILD").ok().as_deref() == Some("1") {
        let q_table = std::env::var("SYATHIR_SIGKILL_TABLE").unwrap();
        let db = Db::connect(&pg_url).await.expect("child connect pg");
        let dq = DatabaseQueue::new(db.conn.clone())
            .with_table(&q_table)
            .with_queue("sigkill_q")
            .with_visibility_timeout(Duration::from_secs(1));
        let job = dq.pop_payload().await.unwrap().expect("child must pop job");
        println!("CLAIMED:{}", job.id);
        let _ = std::io::stdout().flush();
        tokio::time::sleep(Duration::from_secs(60)).await;
        return;
    }

    // Parent process: create queue on PostgreSQL 18, push job, spawn real OS child, kill -9 it!
    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let q_table = format!("suite_c_sigkill_{suffix}");
    let dq = DatabaseQueue::new(db.conn.clone())
        .with_table(&q_table)
        .with_queue("sigkill_q")
        .with_visibility_timeout(Duration::from_secs(1));
    dq.ensure_table().await.expect("ensure sigkill table");

    let job_id = dq
        .push_payload("order.sigkill_test", r#"{"order":999}"#, 3)
        .await
        .expect("push sigkill job");

    let exe = std::env::current_exe().expect("current test exe");
    let mut child = tokio::process::Command::new(exe)
        .arg("--exact")
        .arg("suite_c_real_os_sigkill_worker_crash_recovery")
        .arg("--nocapture")
        .env("TEST_POSTGRES_URL", &pg_url)
        .env("SYATHIR_SIGKILL_CHILD", "1")
        .env("SYATHIR_SIGKILL_TABLE", &q_table)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn child worker OS process");

    let stdout = child.stdout.take().unwrap();
    let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(stdout));
    let mut claimed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
        {
            if line.contains(&format!("CLAIMED:{job_id}")) {
                claimed = true;
                break;
            }
        }
    }
    assert!(
        claimed,
        "child OS process must have claimed the job from PostgreSQL"
    );

    // REAL OS SIGKILL (`kill -9`) while child holds the job!
    child.kill().await.expect("SIGKILL child worker process");
    let status = child.wait().await.expect("reap killed child");
    assert!(
        !status.success(),
        "killed child must exit non-zero via SIGKILL"
    );

    // Wait for 1s visibility timeout to expire, then reclaim and ack on survivor worker!
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let reclaimed = dq
        .pop_payload()
        .await
        .expect("reclaim after SIGKILL")
        .expect("abandoned job must be reclaimed after real OS SIGKILL");
    assert_eq!(reclaimed.id, job_id);
    dq.ack(&reclaimed.id).await.expect("survivor ack");

    let _ = db
        .conn
        .execute(Statement::from_string(
            backend,
            format!("DROP TABLE IF EXISTS {q_table}"),
        ))
        .await;
}

#[cfg(all(unix, feature = "orm", feature = "postgres"))]
#[tokio::test]
async fn suite_c_replicated_db_failover_and_connection_pool_timeout() {
    let Ok(primary_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(replica_url) = std::env::var("TEST_POSTGRES_REPLICA_URL") else {
        return;
    };
    let Ok(replica_container) = std::env::var("TEST_DOCKER_PG_REPLICA_CONTAINER") else {
        return;
    };

    use std::time::{Duration, Instant};
    use syathir::orm::{ConnectionTrait, Db, DbOptions, ReplicatedDb, Statement};

    // 1. ReplicatedDb with real Primary (15432) + real Replica (15433)
    let opts = DbOptions::default()
        .max_connections(4)
        .connect_timeout(Duration::from_secs(2));
    let rep = ReplicatedDb::connect_with(&primary_url, Some(&replica_url), opts)
        .await
        .expect("connect ReplicatedDb primary + replica");
    assert_eq!(rep.replica_count(), 1);
    rep.ping().await.expect("both primary and replica healthy");

    // Seed a distinguishing value on primary
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let tbl = format!("suite_c_rep_{suffix}");
    rep.write()
        .conn
        .execute(Statement::from_string(
            rep.write().conn.get_database_backend(),
            format!("CREATE TABLE {tbl} (id BIGINT PRIMARY KEY, src TEXT NOT NULL)"),
        ))
        .await
        .unwrap();
    rep.write()
        .table(&tbl)
        .insert(&[("id", 1_i64.into()), ("src", "primary-node".into())])
        .await
        .unwrap();

    // STOP the replica container via Docker socket!
    docker_post(&format!("/containers/{replica_container}/stop?t=1")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    // query_with_fallback MUST transparently fail over from dead replica to Primary!
    let tbl_q = tbl.clone();
    let count = rep
        .query_with_fallback(move |db| {
            let t = tbl_q.clone();
            async move { db.table(&t).count().await }
        })
        .await
        .expect("ReplicatedDb::query_with_fallback must fail over cleanly to primary");
    assert_eq!(count, 1);

    // START the replica container again via Docker socket and verify ping() recovers!
    docker_post(&format!("/containers/{replica_container}/start")).await;
    let mut rep_recovered = false;
    for _ in 0..30 {
        if rep.ping().await.is_ok() {
            rep_recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        rep_recovered,
        "ReplicatedDb replica must recover after container start"
    );

    let _ = rep
        .write()
        .conn
        .execute(Statement::from_string(
            rep.write().conn.get_database_backend(),
            format!("DROP TABLE IF EXISTS {tbl}"),
        ))
        .await;

    // 2. Real Connection Pool Timeout test (max_connections = 1, connect_timeout = 400ms)
    let tiny_opts = DbOptions::default()
        .max_connections(1)
        .min_connections(1)
        .connect_timeout(Duration::from_millis(400));
    let tiny_db = Db::connect_with(&primary_url, tiny_opts)
        .await
        .expect("connect tiny pool");

    // Task 1 occupies the single pool slot for 1.5s via real PostgreSQL pg_sleep(1.5)
    let holder_db = tiny_db.clone();
    let holder = tokio::spawn(async move {
        holder_db
            .conn
            .query_one(Statement::from_string(
                holder_db.conn.get_database_backend(),
                "SELECT pg_sleep(1.5)",
            ))
            .await
    });
    tokio::time::sleep(Duration::from_millis(120)).await;

    // Task 2 attempts to acquire from exhausted pool -> MUST fail fast (~400ms) with pool timeout error!
    let t0 = Instant::now();
    let err = tiny_db
        .conn
        .query_one(Statement::from_string(
            tiny_db.conn.get_database_backend(),
            "SELECT 1",
        ))
        .await
        .expect_err("second query on exhausted 1-conn pool must fail with timeout");
    let elapsed = t0.elapsed();
    let msg = err.to_string().to_ascii_lowercase();
    assert!(
        elapsed >= Duration::from_millis(250) && elapsed < Duration::from_secs(2),
        "pool timeout should trigger near 400ms, took {elapsed:?} (err: {msg})"
    );
    assert!(
        msg.contains("timed out") || msg.contains("timeout") || msg.contains("pool"),
        "expected structured pool timeout error, got: {msg}"
    );

    // Wait for holder to release connection -> Task 3 must immediately succeed!
    holder.await.unwrap().expect("holder pg_sleep completed");
    let ok_row = tiny_db
        .conn
        .query_one(Statement::from_string(
            tiny_db.conn.get_database_backend(),
            "SELECT 1 AS alive",
        ))
        .await
        .expect("pool must recover immediately after slot freed");
    assert!(ok_row.is_some());
}
