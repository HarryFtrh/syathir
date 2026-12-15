//! Suite A: Real Concurrency, Worker Race, Crash Recovery, Graceful Shutdown,
//! Distributed Scheduler Lock, and W3C Trace/Prometheus Observability E2E Tests.
//!
//! Runs against live PostgreSQL 18 (`TEST_POSTGRES_URL`) and Redis 8 (`TEST_REDIS_URL`).

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "database-queue",
    feature = "redis",
    feature = "redis-queue"
))]
#[tokio::test]
async fn suite_a_multi_worker_concurrent_race_pg_and_redis() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Duration;
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use syathir::queue::{DatabaseQueue, JobRegistry, Queue, RedisQueue, Worker};
    use tokio::sync::Mutex;

    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );

    // 1. PostgreSQL 18: 20 jobs raced by 4 concurrent workers via SKIP LOCKED -> zero duplicates!
    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let q_table = format!("suite_a_race_pg_{suffix}");

    let pg_seen = Arc::new(Mutex::new(Vec::<u64>::new()));
    let pg_seen_cb = pg_seen.clone();
    let pg_reg = JobRegistry::new();
    pg_reg.register("race.pg", move |payload| {
        let seen = pg_seen_cb.clone();
        Box::pin(async move {
            let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
            let idx = v["idx"].as_u64().unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
            seen.lock().await.push(idx);
            Ok(())
        })
    });

    let dq = Arc::new(
        DatabaseQueue::new(db.conn.clone())
            .with_table(&q_table)
            .with_queue("race_pg")
            .with_registry(Arc::new(pg_reg)),
    );
    dq.ensure_table().await.expect("ensure pg race table");

    for i in 0..20u64 {
        dq.push_payload("race.pg", &format!(r#"{{"idx":{i}}}"#), 1)
            .await
            .expect("push pg race job");
    }

    let mut handles = Vec::new();
    for _ in 0..4 {
        let w = Worker::new(dq.clone()).with_sleep_interval(Duration::from_millis(5));
        handles.push(tokio::spawn(async move {
            while w.process_next().await.unwrap_or(false) {}
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    let seen_vec = pg_seen.lock().await.clone();
    let seen_set: HashSet<u64> = seen_vec.iter().copied().collect();
    assert_eq!(seen_vec.len(), 20, "PG SKIP LOCKED must execute every job strictly once (got {} runs)", seen_vec.len());
    assert_eq!(seen_set.len(), 20, "PG SKIP LOCKED had duplicate executions!");
    let stats = dq.stats().await.unwrap();
    assert_eq!((stats.pending, stats.in_flight, stats.failed), (0, 0, 0));

    let _ = db
        .conn
        .execute(Statement::from_string(backend, format!("DROP TABLE IF EXISTS {q_table}")))
        .await;

    // 2. Redis 8: 20 jobs raced by 4 concurrent workers -> zero duplicates!
    let r_seen = Arc::new(Mutex::new(Vec::<u64>::new()));
    let r_seen_cb = r_seen.clone();
    let r_reg = JobRegistry::new();
    r_reg.register("race.redis", move |payload| {
        let seen = r_seen_cb.clone();
        Box::pin(async move {
            let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
            let idx = v["idx"].as_u64().unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
            seen.lock().await.push(idx);
            Ok(())
        })
    });

    let rq = Arc::new(
        RedisQueue::connect(&redis_url)
            .expect("connect RedisQueue")
            .with_prefix(format!("suite_a:race:{suffix}"))
            .with_queue("race_redis")
            .with_registry(Arc::new(r_reg)),
    );
    for i in 0..20u64 {
        rq.push_payload("race.redis", &format!(r#"{{"idx":{i}}}"#), 1)
            .await
            .expect("push redis race job");
    }

    let mut r_handles = Vec::new();
    for _ in 0..4 {
        let w = Worker::new(rq.clone()).with_sleep_interval(Duration::from_millis(5));
        r_handles.push(tokio::spawn(async move {
            while w.process_next().await.unwrap_or(false) {}
        }));
    }
    for h in r_handles {
        h.await.unwrap();
    }

    let r_vec = r_seen.lock().await.clone();
    let r_set: HashSet<u64> = r_vec.iter().copied().collect();
    assert_eq!(r_vec.len(), 20, "RedisQueue must execute every job strictly once (got {} runs)", r_vec.len());
    assert_eq!(r_set.len(), 20, "RedisQueue had duplicate executions!");
}

#[cfg(all(feature = "orm", feature = "postgres", feature = "database-queue"))]
#[tokio::test]
async fn suite_a_worker_backoff_timeout_and_crash_visibility_recovery() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::{Duration, Instant};
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use syathir::queue::{DatabaseQueue, JobRegistry, Worker};

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let q_table = format!("suite_a_recover_{suffix}");

    // 1. Exponential backoff retry + 2. Job timeout cancellation
    let flaky_runs = Arc::new(AtomicUsize::new(0));
    let flaky_cb = flaky_runs.clone();
    let reg = JobRegistry::new();
    reg.register("job.flaky", move |_| {
        let runs = flaky_cb.clone();
        Box::pin(async move {
            let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                Err(syathir::SyathirError::Internal("transient failure".into()))
            } else {
                Ok(())
            }
        })
    });
    reg.register("job.hang", |_| {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            Ok(())
        })
    });

    let dq = Arc::new(
        DatabaseQueue::new(db.conn.clone())
            .with_table(&q_table)
            .with_queue("recover_q")
            .with_visibility_timeout(Duration::from_secs(1))
            .with_registry(Arc::new(reg)),
    );
    dq.ensure_table().await.expect("ensure recovery table");

    // Push flaky job with max_retries=3
    dq.push_payload("job.flaky", "{}", 3)
        .await
        .expect("push flaky");
    let worker = Worker::new(dq.clone()).with_job_timeout(Duration::from_millis(200));

    // Attempt 1 fails and reschedules with exponential backoff (base 1s)
    let _ = worker.process_next().await;
    assert_eq!(flaky_runs.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    // Attempt 2 succeeds!
    assert!(worker.process_next().await.expect("retry attempt 2"));
    assert_eq!(flaky_runs.load(Ordering::SeqCst), 2);

    // Push hanging job (10s) -> worker timeout (200ms) must abort it fast!
    dq.push_payload("job.hang", "{}", 1).await.expect("push hang");
    let t0 = Instant::now();
    let _ = worker.process_next().await;
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "job timeout must abort hung job quickly, took {:?}",
        t0.elapsed()
    );
    let failed = dq.failed_jobs(10).await.expect("failed jobs");
    assert!(
        failed.iter().any(|f| f.job_name == "job.hang"),
        "timed-out job must move to DLQ"
    );

    // 3. Simulated `kill -9` crash recovery via visibility timeout expiry (1s)
    let crash_id = dq
        .push_payload("job.crashed", r#"{"order":77}"#, 3)
        .await
        .expect("push crash job");
    // Worker 1 pops job and "crashes" (never acks/fails)
    let popped1 = dq
        .pop_payload()
        .await
        .expect("worker 1 pop")
        .expect("job popped by worker 1");
    assert_eq!(popped1.id, crash_id);
    // Immediately, Worker 2 cannot steal it while lease is active
    assert!(
        dq.pop_payload().await.unwrap().is_none(),
        "active lease must prevent duplicate pickup"
    );
    // Wait for 1s visibility timeout to expire (simulating dead worker)
    tokio::time::sleep(Duration::from_millis(1200)).await;
    // Worker 2 reclaims the abandoned job and acks it!
    let reclaimed = dq
        .pop_payload()
        .await
        .expect("worker 2 reclaim")
        .expect("abandoned job must be reclaimed after visibility timeout");
    assert_eq!(reclaimed.id, crash_id);
    dq.ack(&reclaimed.id).await.expect("worker 2 ack");

    let _ = db
        .conn
        .execute(Statement::from_string(backend, format!("DROP TABLE IF EXISTS {q_table}")))
        .await;
}

#[cfg(feature = "http-client")]
#[tokio::test]
async fn suite_a_real_http_graceful_shutdown_drains_in_flight() {
    use axum::{routing::get, Router};
    use std::time::Duration;
    use syathir::http::HttpClient;

    let app = Router::new().route(
        "/slow",
        get(|| async {
            tokio::time::sleep(Duration::from_millis(350)).await;
            "completed-cleanly"
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tcp");
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();

    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = rx.await;
            })
            .await;
    });

    let client = HttpClient::new().allow_private_ips(true);
    let url = format!("http://{addr}/slow");
    let req_handle = tokio::spawn(async move { client.get(url).send().await });

    // Trigger graceful shutdown while /slow is mid-flight
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = tx.send(());

    // In-flight request MUST still complete with 200 OK
    let resp = req_handle
        .await
        .unwrap()
        .expect("in-flight HTTP request must finish cleanly during graceful shutdown");
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.text_body(), "completed-cleanly");

    // Server task MUST terminate cleanly after draining
    tokio::time::timeout(Duration::from_secs(3), srv)
        .await
        .expect("server must exit after drain")
        .unwrap();

    // New connections MUST now be refused
    let client2 = HttpClient::new().allow_private_ips(true);
    assert!(
        client2.get(format!("http://{addr}/slow")).send().await.is_err(),
        "new connections must be refused after shutdown"
    );
}

#[cfg(all(feature = "schedule", feature = "redis-schedule"))]
#[tokio::test]
async fn suite_a_distributed_scheduler_on_one_server_redis_lock() {
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;
    use syathir::schedule::{RedisScheduleLockDriver, Schedule, Task};

    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let prefix = format!("suite_a:sched:{suffix}");

    let lock_a = Arc::new(
        RedisScheduleLockDriver::from_url(&redis_url)
            .expect("redis lock A")
            .with_prefix(&prefix)
            .with_owner_id("sched-node-a"),
    );
    let lock_b = Arc::new(
        RedisScheduleLockDriver::from_url(&redis_url)
            .expect("redis lock B")
            .with_prefix(&prefix)
            .with_owner_id("sched-node-b"),
    );

    let executions = Arc::new(AtomicUsize::new(0));
    let exec_a = executions.clone();
    let exec_b = executions.clone();

    let sched_a = Schedule::new().with_lock_driver(lock_a).task(
        Task::every_minute(
            "billing:reconcile",
            Arc::new(move || {
                let c = exec_a.clone();
                Box::pin(async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    Ok(())
                })
            }),
        )
        .on_one_server(),
    );

    let sched_b = Schedule::new().with_lock_driver(lock_b).task(
        Task::every_minute(
            "billing:reconcile",
            Arc::new(move || {
                let c = exec_b.clone();
                Box::pin(async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    Ok(())
                })
            }),
        )
        .on_one_server(),
    );

    // Both nodes tick concurrently at the exact same instant -> Redis distributed lock ensures 1 execution!
    let (ra, rb) = tokio::join!(sched_a.run_all(), sched_b.run_all());
    let _ = (ra, rb);
    assert_eq!(
        executions.load(Ordering::SeqCst),
        1,
        "on_one_server() with RedisScheduleLockDriver must execute strictly once across 2 nodes"
    );
}

#[cfg(all(
    feature = "orm",
    feature = "postgres",
    feature = "database-queue",
    feature = "telemetry",
    feature = "http-client"
))]
#[tokio::test]
async fn suite_a_w3c_traceparent_propagation_and_prometheus_metrics() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    use axum::{http::HeaderMap, routing::{get, post}, Json, Router};
    use serde_json::json;
    use std::sync::Arc;
    use syathir::core::W3cTraceContext;
    use syathir::http::{
        telemetry::{metrics_middleware, MetricsRegistry},
        HttpClient,
    };
    use syathir::orm::{ConnectionTrait, Db, Statement};
    use syathir::queue::DatabaseQueue;

    let db = Db::connect(&pg_url).await.expect("connect postgres");
    let backend = db.conn.get_database_backend();
    let suffix = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let q_table = format!("suite_a_trace_{suffix}");
    let dq = Arc::new(
        DatabaseQueue::new(db.conn.clone())
            .with_table(&q_table)
            .with_queue("trace_q"),
    );
    dq.ensure_table().await.expect("ensure trace queue");

    let metrics = Arc::new(MetricsRegistry::new());
    let metrics_route = metrics.clone();
    let dq_route = dq.clone();

    let app = Router::new()
        .route(
            "/dispatch",
            post(move |headers: HeaderMap| {
                let dq = dq_route.clone();
                async move {
                    let tp = headers
                        .get("traceparent")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let ctx = W3cTraceContext::parse(tp, None)
                        .expect("valid incoming W3C traceparent");
                    let job_id = dq
                        .push_payload(
                            "audit.trace",
                            &json!({ "trace_id": ctx.trace_id }).to_string(),
                            1,
                        )
                        .await
                        .expect("push traced job");
                    Json(json!({ "job_id": job_id, "trace_id": ctx.trace_id }))
                }
            }),
        )
        .route(
            "/metrics",
            get(move || {
                let m = metrics_route.clone();
                async move { m.render_prometheus().await }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(metrics, metrics_middleware));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = HttpClient::new().allow_private_ips(true);
    let trace_id = "4bf92f3577b34da6a3ce929d0e0e4736";
    let traceparent = format!("00-{trace_id}-00f067aa0ba902b7-01");

    let res = client
        .post(format!("http://{addr}/dispatch"))
        .with_header("traceparent", &traceparent)
        .send()
        .await
        .expect("POST /dispatch");
    assert_eq!(res.status(), 200);
    let body: serde_json::Value = res.json_body().unwrap();
    assert_eq!(body["trace_id"], trace_id);

    // Pop from PostgreSQL queue and verify trace_id propagated to background job!
    let job = dq.pop_payload().await.unwrap().expect("traced job popped");
    let job_json: serde_json::Value = serde_json::from_str(&job.payload).unwrap();
    assert_eq!(job_json["trace_id"], trace_id);
    dq.ack(&job.id).await.unwrap();

    // Hit /metrics and verify real Prometheus counters & histograms
    let m_res = client
        .get(format!("http://{addr}/metrics"))
        .send()
        .await
        .expect("GET /metrics");
    assert_eq!(m_res.status(), 200);
    let prom = m_res.text_body();
    assert!(
        prom.contains("http_requests_total") && prom.contains("http_request_duration_seconds"),
        "expected Prometheus metrics in /metrics, got:\n{prom}"
    );

    srv.abort();
    let _ = db
        .conn
        .execute(Statement::from_string(backend, format!("DROP TABLE IF EXISTS {q_table}")))
        .await;
}
