#![cfg(all(feature = "full", feature = "testing"))]

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use syathir::auth::rbac::DatabaseRbacStore;
use syathir::cache::{CacheDriver, DatabaseDriver as DatabaseCacheDriver, RedisDriver};
use syathir::http::axum::extract::State;
use syathir::http::axum::http::StatusCode;
use syathir::http::axum::routing::{get, post};
use syathir::http::axum::{Json, Router};
use syathir::http::HttpClient;
use syathir::orm::{ConnectionTrait, Db, DbOptions, Statement};
use syathir::queue::{DatabaseQueue, Job, MemoryQueue, Queue};
use syathir::search::DatabaseEngine;
use syathir::App;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn read_rss_kb() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            if let Some(num) = rest.split_whitespace().next() {
                if let Ok(kb) = num.parse::<u64>() {
                    return kb;
                }
            }
        }
    }
    0
}

fn count_open_fds() -> usize {
    std::fs::read_dir("/proc/self/fd").map_or(0, std::iter::Iterator::count)
}

fn plan_contains_seq_scan(node: &Value) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(node_type) = node.get("Node Type").and_then(Value::as_str) {
        if node_type == "Seq Scan" {
            let rel = node
                .get("Relation Name")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            found.push(format!("Seq Scan on {rel}"));
        }
    }
    if let Some(plans) = node.get("Plans").and_then(Value::as_array) {
        for child in plans {
            found.extend(plan_contains_seq_scan(child));
        }
    }
    found
}

fn percentile_ms(sorted_us: &[u64], pct: f64) -> f64 {
    if sorted_us.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_us.len() as f64 - 1.0) * pct).round() as usize;
    let idx = idx.min(sorted_us.len() - 1);
    sorted_us[idx] as f64 / 1000.0
}

/// Pillar 1: Real Hyper v3.2.0 Slowloris header_read_timeout, HTTP_MAX_CONNECTIONS cap,
/// and SIGTERM graceful drain of in-flight HTTP requests + BackgroundTasks.
#[tokio::test]
async fn prod_1_slowloris_max_connections_and_graceful_drain() {
    if std::env::var("SYATHIR_SOAK_SERVER_CHILD").ok().as_deref() == Some("1") {
        let app = App::new().route("/ping", get(|| async { "pong" })).route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(350)).await;
                "slow-ok"
            }),
        );
        let bg = app.state().tasks.clone();
        let cancel = bg.token();
        bg.spawn(async move {
            cancel.cancelled().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        });
        app.serve().await.unwrap();
        return;
    }

    if std::env::var("TEST_POSTGRES_URL").is_err() {
        return;
    }

    // Pick a free ephemeral port.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(exe)
        .arg("prod_1_slowloris_max_connections_and_graceful_drain")
        .arg("--exact")
        .arg("--nocapture")
        .env("SYATHIR_SOAK_SERVER_CHILD", "1")
        .env("APP_HOST", "127.0.0.1")
        .env("APP_PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("HTTP_HEADER_READ_TIMEOUT_SECS", "2")
        .env("HTTP_MAX_CONNECTIONS", "32")
        .env("HTTP_DRAIN_TIMEOUT_SECS", "5")
        .spawn()
        .expect("spawn child Syathir Hyper server");

    // Wait for server port to be ready.
    let addr = format!("127.0.0.1:{port}");
    let mut ready = false;
    for _ in 0..80 {
        if TcpStream::connect(&addr).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "child server did not start on {addr}");

    // 1. Open 24 hostile Slowloris TCP connections (partial HTTP header, then stall).
    let mut slow_sockets = Vec::with_capacity(24);
    for _ in 0..24 {
        let mut s = TcpStream::connect(&addr).await.unwrap();
        s.write_all(b"GET /ping HTTP/1.1\r\nHost: loc")
            .await
            .unwrap();
        slow_sockets.push(s);
    }

    // 2. While 24 Slowloris connections are stalled, normal traffic must still get 200 OK fast.
    let client = HttpClient::new().allow_private_ips(true);
    let url = format!("http://{addr}/ping");
    for _ in 0..10 {
        let resp = client
            .get(&url)
            .send()
            .await
            .expect("normal GET during Slowloris");
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.text_body(), "pong");
    }

    // 3. Flood 16 extra connections past HTTP_MAX_CONNECTIONS=32 — server must not hang.
    let mut overflow_sockets = Vec::new();
    for _ in 0..16 {
        if let Ok(s) = TcpStream::connect(&addr).await {
            overflow_sockets.push(s);
        }
    }
    drop(overflow_sockets);

    // 4. Wait past HTTP_HEADER_READ_TIMEOUT_SECS=2 and verify Slowloris sockets were closed.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let mut closed_count = 0usize;
    let mut buf = [0u8; 64];
    for mut s in slow_sockets {
        match tokio::time::timeout(Duration::from_millis(300), s.read(&mut buf)).await {
            Ok(Ok(0) | Err(_)) => closed_count += 1,
            Ok(Ok(n)) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                if text.contains("408") || text.contains("400") {
                    closed_count += 1;
                }
            }
            Err(_) => {}
        }
    }
    eprintln!("[PROD-1] Slowloris sockets terminated by server: {closed_count}/24");
    assert!(
        closed_count >= 22,
        "expected Slowloris connections to be closed by header_read_timeout, got {closed_count}/24"
    );

    // 5. Start an in-flight /slow request (350ms), send SIGTERM after 80ms, and assert clean 200 OK drain.
    let slow_url = format!("http://{addr}/slow");
    let c2 = client.clone();
    let inflight = tokio::spawn(async move { c2.get(&slow_url).send().await });
    tokio::time::sleep(Duration::from_millis(80)).await;

    let pid = child.id().to_string();
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status();

    let resp = inflight
        .await
        .unwrap()
        .expect("in-flight /slow request must finish cleanly during SIGTERM drain");
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.text_body(), "slow-ok");

    let status = child.wait().expect("wait child server");
    assert!(
        status.success(),
        "child server should exit cleanly on SIGTERM: {status}"
    );
    eprintln!(
        "[PROD-1] PASS: Slowloris defense + HTTP_MAX_CONNECTIONS + SIGTERM graceful drain verified."
    );
}

/// Pillar 2: Large-table Postgres 16 (100,000 rows per internal table) EXPLAIN (ANALYZE, FORMAT JSON)
/// audit verifying Index Scan (ZERO Seq Scan) and sub-25ms execution on hot-path queries.
#[tokio::test]
async fn prod_2_postgres_100k_rows_explain_analyze_no_seq_scan() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let db = Db::connect(&pg_url).await.expect("connect postgres");

    // 1. Ensure all 4 internal Syathir tables exist via their real DDL.
    let queue = DatabaseQueue::new(db.conn.clone()).with_table("soak_jobs_100k");
    queue.ensure_table().await.expect("queue ensure_table");

    let cache = DatabaseCacheDriver::new(db.conn.clone()).with_table("soak_cache_100k");
    cache.ensure_table().await.expect("cache ensure_table");

    let rbac = DatabaseRbacStore::from_db(&db);
    rbac.ensure_tables().await.expect("rbac ensure_tables");

    let search = DatabaseEngine::new(db.conn.clone()).with_table("soak_search_100k");
    search.ensure_table().await.expect("search ensure_table");

    // 2. Seed 100,000 rows into each table cleanly and run ANALYZE.
    let seed_sqls = [
        "TRUNCATE TABLE soak_jobs_100k",
        "INSERT INTO soak_jobs_100k (id, queue, name, payload, attempts, max_attempts, available_at, reserved_at) \
         SELECT 'job-' || g, CASE WHEN g % 5 = 0 THEN 'emails' ELSE 'default' END, 'SyncJob', '{}', 0, 3, g * 10, NULL \
         FROM generate_series(1, 100000) AS g",
        "ANALYZE soak_jobs_100k",
        "TRUNCATE TABLE soak_cache_100k",
        "INSERT INTO soak_cache_100k (key, value, expiration_ms) \
         SELECT 'tenant:' || (g % 500) || ':item:' || g, 'v', 9999999999999 \
         FROM generate_series(1, 100000) AS g",
        "ANALYZE soak_cache_100k",
        "DELETE FROM user_roles WHERE user_id >= 1000000",
        "INSERT INTO roles (code, name) VALUES ('soak_role', 'Soak Role') ON CONFLICT (code) DO NOTHING",
        "INSERT INTO user_roles (user_id, role_id, scope_type, scope_id) \
         SELECT 1000000 + g, (SELECT id FROM roles WHERE code = 'soak_role' LIMIT 1), 'tenant', 't' || (g % 200) \
         FROM generate_series(1, 100000) AS g ON CONFLICT DO NOTHING",
        "ANALYZE user_roles",
        "TRUNCATE TABLE soak_search_100k",
        "INSERT INTO soak_search_100k (index_name, document_id, tenant_id, location_id, scopes_json, fields_json, search_text) \
         SELECT 'products', 'doc-' || g, 't' || (g % 500), 'loc-' || (g % 20), '{}'::jsonb, '{}'::jsonb, 'enterprise widget' || g || ' rust framework' \
         FROM generate_series(1, 100000) AS g",
        "ANALYZE soak_search_100k",
    ];
    for sql in seed_sqls {
        db.conn
            .execute_unprepared(sql)
            .await
            .unwrap_or_else(|e| panic!("seed SQL failed ({sql}): {e}"));
    }

    // 3. Audit EXPLAIN (ANALYZE, FORMAT JSON) on every hot-path query.
    let queries = [
        (
            "DatabaseQueue::pop (100k rows)",
            "EXPLAIN (ANALYZE, FORMAT JSON) \
             SELECT id FROM soak_jobs_100k \
             WHERE queue = 'default' AND reserved_at IS NULL AND available_at <= 500000 \
             ORDER BY available_at ASC LIMIT 1 FOR UPDATE SKIP LOCKED",
        ),
        (
            "DatabaseCache::flush_prefix (100k rows, varchar_pattern_ops)",
            "EXPLAIN (ANALYZE, FORMAT JSON) \
             SELECT key FROM soak_cache_100k WHERE key LIKE 'tenant:42:%'",
        ),
        (
            "RbacStore::user_roles lookup (100k rows)",
            "EXPLAIN (ANALYZE, FORMAT JSON) \
             SELECT role_id FROM user_roles \
             WHERE user_id = 1042420 AND scope_type = 'tenant' AND scope_id = 't20'",
        ),
        (
            "DatabaseEngine::search FTS + tenant scope (100k rows)",
            "EXPLAIN (ANALYZE, FORMAT JSON) \
             SELECT document_id FROM soak_search_100k \
             WHERE index_name = 'products' AND tenant_id = 't42' \
             AND to_tsvector('english', search_text) @@ plainto_tsquery('english', 'widget42042') \
             LIMIT 20",
        ),
    ];

    for (label, sql) in queries {
        let row = db
            .conn
            .query_one(Statement::from_string(
                db.conn.get_database_backend(),
                sql.to_string(),
            ))
            .await
            .unwrap_or_else(|e| panic!("EXPLAIN failed for {label}: {e}"))
            .expect("EXPLAIN must return a row");

        let plan_json: Value = row
            .try_get_by_index::<Value>(0)
            .or_else(|_| {
                row.try_get_by_index::<String>(0)
                    .map(|s| serde_json::from_str(&s).unwrap())
            })
            .expect("parse EXPLAIN JSON");

        let root = &plan_json[0];
        let exec_ms = root
            .get("Execution Time")
            .and_then(Value::as_f64)
            .unwrap_or(9999.0);
        let plan_node = root.get("Plan").expect("Plan node");
        let seq_scans = plan_contains_seq_scan(plan_node);
        let top_node = plan_node
            .get("Node Type")
            .and_then(Value::as_str)
            .unwrap_or("?");

        eprintln!("[PROD-2] {label}: top={top_node}, exec={exec_ms:.2}ms, seq_scans={seq_scans:?}");
        assert!(
            seq_scans.is_empty(),
            "{label} fell back to Seq Scan on 100k rows: {seq_scans:?}\nFull plan: {plan_json}"
        );
        assert!(
            exec_ms < 25.0,
            "{label} took {exec_ms:.2}ms (> 25ms) on 100k rows"
        );
    }

    // Cleanup soak tables.
    for cleanup in [
        "DROP TABLE IF EXISTS soak_jobs_100k",
        "DROP TABLE IF EXISTS soak_cache_100k",
        "DROP TABLE IF EXISTS soak_search_100k",
        "DELETE FROM user_roles WHERE user_id >= 1000000",
    ] {
        let _ = db.conn.execute_unprepared(cleanup).await;
    }
}

/// Pillar 3: Postgres connection pool saturation (40 concurrent callers on max_connections=4),
/// structured backpressure without deadlocks/panics, and immediate post-burst recovery.
#[tokio::test]
async fn prod_3_pool_saturation_backpressure_and_recovery() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };

    let opts = DbOptions::default()
        .max_connections(4)
        .min_connections(2)
        .connect_timeout(Duration::from_millis(600));
    let db = Db::connect_with(&pg_url, opts)
        .await
        .expect("connect constrained pool");

    let ok_count = Arc::new(AtomicUsize::new(0));
    let err_count = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::with_capacity(40);
    for _ in 0..40 {
        let conn = db.conn.clone();
        let ok = ok_count.clone();
        let err = err_count.clone();
        handles.push(tokio::spawn(async move {
            let res = conn.execute_unprepared("SELECT pg_sleep(0.15)").await;
            match res {
                Ok(_) => {
                    ok.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    err.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }
    for h in handles {
        h.await.expect("caller task must not panic");
    }

    let ok_n = ok_count.load(Ordering::Relaxed);
    let err_n = err_count.load(Ordering::Relaxed);
    eprintln!(
        "[PROD-3] Pool saturation (40 callers / 4 conns): ok={ok_n}, backpressure_timeout={err_n}"
    );
    assert!(
        ok_n >= 8,
        "at least 2 waves must complete on 4 conns, got {ok_n}"
    );
    assert!(
        err_n >= 1,
        "expected acquire_timeout backpressure under 10x saturation"
    );

    // Immediate recovery: 20 sequential fast queries must all succeed quickly.
    let t0 = Instant::now();
    for _ in 0..20 {
        db.conn
            .execute_unprepared("SELECT 1")
            .await
            .expect("pool must recover immediately after saturation");
    }
    eprintln!(
        "[PROD-3] Post-saturation recovery: 20/20 queries OK in {:.1}ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
}

struct NoopSoakJob;
#[async_trait::async_trait]
impl Job for NoopSoakJob {
    async fn handle(&self) -> syathir::Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
struct SoakState {
    db: Db,
    redis: RedisDriver,
    queue: Arc<MemoryQueue>,
}

/// Pillar 4: Sustained 25-second mixed-workload soak test (HTTP + Postgres write/read +
/// Redis cache + MemoryQueue workers) measuring RPS, p50/p95/p99 latency, 5xx=0, RSS drift, and FD drift.
#[tokio::test]
async fn prod_4_mixed_workload_sustained_soak_rss_fd_latency() {
    let Ok(pg_url) = std::env::var("TEST_POSTGRES_URL") else {
        return;
    };
    let Ok(redis_url) = std::env::var("TEST_REDIS_URL") else {
        return;
    };

    let duration_secs: u64 = std::env::var("SOAK_DURATION_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(25);

    let db = Db::connect(&pg_url).await.expect("connect pg");
    db.conn
        .execute_unprepared(
            "CREATE TABLE IF NOT EXISTS soak_orders (id BIGSERIAL PRIMARY KEY, sku TEXT NOT NULL, qty INT NOT NULL)",
        )
        .await
        .expect("create soak_orders");
    db.conn
        .execute_unprepared("TRUNCATE TABLE soak_orders")
        .await
        .unwrap();

    let redis = RedisDriver::connect(&redis_url).expect("connect redis");
    let queue = Arc::new(MemoryQueue::new());
    let jobs_processed = Arc::new(AtomicU64::new(0));

    let state = SoakState {
        db: db.clone(),
        redis,
        queue: queue.clone(),
    };

    // Start 4 background queue worker loops.
    let stop = Arc::new(AtomicBool::new(false));
    let mut worker_handles = Vec::new();
    for _ in 0..4 {
        let q = queue.clone();
        let done = jobs_processed.clone();
        let st = stop.clone();
        worker_handles.push(tokio::spawn(async move {
            while !st.load(Ordering::Relaxed) {
                if let Ok(Some(job)) = q.pop().await {
                    let _ = job.handle().await;
                    if let Some(id) = job.job_id() {
                        let _ = q.ack(id).await;
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                } else {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            }
        }));
    }

    let api = Router::new()
        .route("/ping", get(|| async { "ok" }))
        .route(
            "/orders",
            post(|State(st): State<SoakState>| async move {
                let res = st
                    .db
                    .conn
                    .execute(Statement::from_sql_and_values(
                        st.db.conn.get_database_backend(),
                        "INSERT INTO soak_orders (sku, qty) VALUES ($1, $2)",
                        ["SKU-SOAK".into(), 1i32.into()],
                    ))
                    .await;
                if res.is_err() {
                    return StatusCode::INTERNAL_SERVER_ERROR;
                }
                let _ = st
                    .redis
                    .set("soak:last_order", "SKU-SOAK", Duration::from_secs(60))
                    .await;
                let _ = st.queue.push(Box::new(NoopSoakJob)).await;
                StatusCode::CREATED
            }),
        )
        .route(
            "/orders/latest",
            get(|State(st): State<SoakState>| async move {
                let cached = st.redis.get("soak:last_order").await.ok().flatten();
                let count = st
                    .db
                    .conn
                    .query_one(Statement::from_string(
                        st.db.conn.get_database_backend(),
                        "SELECT COUNT(*) AS cnt FROM soak_orders".to_string(),
                    ))
                    .await
                    .ok()
                    .flatten()
                    .and_then(|r| r.try_get::<i64>("", "cnt").ok())
                    .unwrap_or(0);
                Json(serde_json::json!({ "cached": cached, "count": count }))
            }),
        )
        .with_state(state);

    let router = App::new().merge(api).into_router();

    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);
    let server_handle = tokio::spawn(async move {
        let _ = syathir::http::serve_router("soak".to_string(), addr, router).await;
    });
    for _ in 0..80 {
        if TcpStream::connect(addr).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let fd_before = count_open_fds();
    let base_url = format!("http://{addr}");
    let total_reqs = Arc::new(AtomicU64::new(0));
    let err_5xx = Arc::new(AtomicU64::new(0));
    let latencies_us = Arc::new(tokio::sync::Mutex::new(Vec::<u64>::with_capacity(65_536)));

    // Launch 24 concurrent HTTP clients hammering mixed endpoints nonstop.
    let mut client_handles = Vec::new();
    for worker_id in 0..24usize {
        let url = base_url.clone();
        let st = stop.clone();
        let reqs = total_reqs.clone();
        let errs = err_5xx.clone();
        let lats = latencies_us.clone();
        client_handles.push(tokio::spawn(async move {
            let client = HttpClient::new().allow_private_ips(true);
            let mut local_lats = Vec::with_capacity(1024);
            let mut i = worker_id;
            while !st.load(Ordering::Relaxed) {
                let t0 = Instant::now();
                let resp = match i % 5 {
                    0 => {
                        client
                            .post(format!("{url}/orders"))
                            .json(&serde_json::json!({}))
                            .send()
                            .await
                    }
                    1 | 2 => client.get(format!("{url}/orders/latest")).send().await,
                    _ => client.get(format!("{url}/ping")).send().await,
                };
                let us = t0.elapsed().as_micros() as u64;
                local_lats.push(us);
                reqs.fetch_add(1, Ordering::Relaxed);
                match resp {
                    Ok(r) if r.status() >= 500 => {
                        errs.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => {
                        errs.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {}
                }
                i = i.wrapping_add(1);
                if local_lats.len() >= 512 {
                    let mut guard = lats.lock().await;
                    guard.extend_from_slice(&local_lats);
                    local_lats.clear();
                }
            }
            if !local_lats.is_empty() {
                lats.lock().await.extend_from_slice(&local_lats);
            }
        }));
    }

    // Monitor RSS, FDs, and RPS every 5 seconds.
    let start = Instant::now();
    let mut rss_warm_kb: Option<u64> = None;
    let mut rss_end_kb: u64 = 0;
    let mut prev_reqs = 0u64;
    for tick in 1..=(duration_secs / 5).max(1) {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let cur_reqs = total_reqs.load(Ordering::Relaxed);
        let delta = cur_reqs.saturating_sub(prev_reqs);
        prev_reqs = cur_reqs;
        let rss_kb = read_rss_kb();
        let fds = count_open_fds();
        let errs = err_5xx.load(Ordering::Relaxed);
        let jobs = jobs_processed.load(Ordering::Relaxed);
        if tick == 2 {
            rss_warm_kb = Some(rss_kb);
        }
        rss_end_kb = rss_kb;
        eprintln!(
            "[PROD-4] t={}s | total_reqs={} | rps={}/s | jobs={} | 5xx={} | RSS={:.1}MB | FDs={}",
            tick * 5,
            cur_reqs,
            delta / 5,
            jobs,
            errs,
            rss_kb as f64 / 1024.0,
            fds
        );
    }

    stop.store(true, Ordering::Relaxed);
    for h in client_handles {
        let _ = h.await;
    }
    for h in worker_handles {
        let _ = h.await;
    }
    server_handle.abort();
    let _ = server_handle.await;

    // Allow OS socket teardown before FD leak check.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let fd_after = count_open_fds();

    let mut lats = latencies_us.lock().await;
    lats.sort_unstable();
    let p50 = percentile_ms(&lats, 0.50);
    let p95 = percentile_ms(&lats, 0.95);
    let p99 = percentile_ms(&lats, 0.99);
    let final_reqs = total_reqs.load(Ordering::Relaxed);
    let final_errs = err_5xx.load(Ordering::Relaxed);
    let elapsed = start.elapsed().as_secs_f64();
    let rss_drift_mb = rss_warm_kb.map_or(0.0, |w| rss_end_kb.saturating_sub(w) as f64 / 1024.0);

    eprintln!(
        "[PROD-4 SUMMARY] {} reqs in {:.1}s ({:.0} req/s) | p50={:.2}ms p95={:.2}ms p99={:.2}ms | 5xx={} | RSS_drift={:.2}MB | FD_before={} FD_after={}",
        final_reqs,
        elapsed,
        final_reqs as f64 / elapsed,
        p50,
        p95,
        p99,
        final_errs,
        rss_drift_mb,
        fd_before,
        fd_after
    );

    let _ = db
        .conn
        .execute_unprepared("DROP TABLE IF EXISTS soak_orders")
        .await;

    assert!(
        final_reqs >= 2000,
        "expected sustained throughput >= 2000 reqs, got {final_reqs}"
    );
    assert_eq!(
        final_errs, 0,
        "expected 0 server/transport errors during soak"
    );
    assert!(p99 < 250.0, "expected p99 latency < 250ms, got {p99:.2}ms");
    assert!(
        rss_drift_mb < 32.0,
        "RSS grew by {rss_drift_mb:.2}MB after warmup — possible memory leak"
    );
    assert!(
        fd_after <= fd_before + 24,
        "FD leak detected: before={fd_before}, after={fd_after}"
    );
}
