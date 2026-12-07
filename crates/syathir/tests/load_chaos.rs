//! Local Concurrent Load & Chaos Test Suite for Syathir Framework.
//!
//! Exercises real HTTP routing, SQLite pool concurrency, rate-limiter bursts,
//! idempotency lock storms, WebSocket slow-consumer head-of-line blocking, and
//! in-memory queue stress under concurrent Tokio tasks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::Router;
use syathir::http::idempotency::{idempotency_middleware, IdempotencyStore};
use syathir::http::limiter::{LimiterDriver, MemoryLimiter};
use syathir::http::realtime::ws::{Message, WebSocketHub};
use syathir::orm::{Db, SqlExt};
use syathir::queue::{Job, MemoryQueue, Queue};
use tower::ServiceExt;

#[tokio::test]
async fn load_http_router_and_sqlite_500_concurrent_requests() {
    let db = Arc::new(Db::memory().await.expect("in-memory sqlite"));
    db.exec(
        "CREATE TABLE hits (id INTEGER PRIMARY KEY AUTOINCREMENT, worker INTEGER NOT NULL)",
        (),
    )
    .await
    .unwrap();

    let db_clone = db.clone();
    let app = Router::new().route(
        "/hit",
        get(move || {
            let db = db_clone.clone();
            async move {
                match db.exec("INSERT INTO hits (worker) VALUES (?)", (1_i64,)).await {
                    Ok(_) => StatusCode::OK,
                    Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
                }
            }
        }),
    );

    let start = Instant::now();
    let mut handles = Vec::with_capacity(500);
    for _ in 0..500 {
        let router = app.clone();
        handles.push(tokio::spawn(async move {
            let req = Request::builder().uri("/hit").body(Body::empty()).unwrap();
            let resp = router.oneshot(req).await.unwrap();
            resp.status()
        }));
    }

    let mut ok = 0usize;
    let mut err = 0usize;
    for h in handles {
        if h.await.unwrap() == StatusCode::OK {
            ok += 1;
        } else {
            err += 1;
        }
    }
    let elapsed = start.elapsed();
    eprintln!("[LOAD] 500 concurrent HTTP+SQLite requests: ok={ok}, err={err}, elapsed={elapsed:?}");

    assert_eq!(err, 0, "Expected 0 failed requests under 500 concurrent hits");
    assert_eq!(ok, 500);
}

#[tokio::test]
async fn chaos_rate_limiter_concurrent_burst_and_6000_key_latency() {
    let limiter = Arc::new(MemoryLimiter::new());

    // 1. Burst race condition test: 100 concurrent tasks hitting same key with limit=10
    let mut handles = Vec::with_capacity(100);
    for _ in 0..100 {
        let lim = limiter.clone();
        handles.push(tokio::spawn(async move {
            lim.hit("burst-key", 10, Duration::from_secs(60))
                .await
                .unwrap()
                .allowed
        }));
    }
    let mut allowed_count = 0usize;
    for h in handles {
        if h.await.unwrap() {
            allowed_count += 1;
        }
    }
    assert_eq!(
        allowed_count, 10,
        "RATE LIMIT RACE CONDITION: expected exactly 10 allowed out of 100 concurrent hits, got {allowed_count}"
    );

    // 2. High-cardinality key flood (>5,000 keys) latency measurement
    let flood_start = Instant::now();
    for i in 0..6_000 {
        let _ = limiter
            .hit(&format!("flood-ip-{i}"), 100, Duration::from_secs(60))
            .await
            .unwrap();
    }
    let flood_elapsed = flood_start.elapsed();
    eprintln!("[CHAOS] MemoryLimiter 6,000 unique keys elapsed={flood_elapsed:?}");

    // Measure 200 more hits while map is > 5,000 entries
    let post_start = Instant::now();
    for i in 0..200 {
        let _ = limiter
            .hit(&format!("post-ip-{i}"), 100, Duration::from_secs(60))
            .await
            .unwrap();
    }
    let post_elapsed = post_start.elapsed();
    eprintln!("[CHAOS] MemoryLimiter 200 hits above 5k threshold elapsed={post_elapsed:?}");
}

#[tokio::test]
async fn chaos_idempotency_50_concurrent_identical_posts() {
    let store = IdempotencyStore::new();
    let executions = Arc::new(AtomicUsize::new(0));
    let exec_clone = executions.clone();

    let app = Router::new()
        .route(
            "/orders",
            post(move || {
                let counter = exec_clone.clone();
                async move {
                    // Simulate small DB write latency so concurrent requests collide in-flight
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                    (StatusCode::CREATED, format!("{{\"order_id\":{n}}}"))
                }
            }),
        )
        .layer(axum::middleware::from_fn(idempotency_middleware))
        .layer(axum::Extension(store));

    let mut handles = Vec::with_capacity(50);
    for _ in 0..50 {
        let router = app.clone();
        handles.push(tokio::spawn(async move {
            let req = Request::builder()
                .method("POST")
                .uri("/orders")
                .header("Idempotency-Key", "idem-storm-001")
                .header("Content-Type", "application/json")
                .body(Body::from(r#"{"amount":50000}"#))
                .unwrap();
            let resp = router.oneshot(req).await.unwrap();
            resp.status()
        }));
    }

    let mut created = 0usize;
    let mut conflict = 0usize;
    for h in handles {
        match h.await.unwrap() {
            StatusCode::CREATED => created += 1,
            StatusCode::CONFLICT => conflict += 1,
            other => panic!("Unexpected status in idempotency storm: {other}"),
        }
    }
    let total_execs = executions.load(Ordering::SeqCst);
    eprintln!(
        "[CHAOS] Idempotency 50 concurrent POSTs: handler_execs={total_execs}, 201={created}, 409={conflict}"
    );
    assert_eq!(
        total_execs, 1,
        "IDEMPOTENCY DOUBLE-EXECUTION BUG: handler ran {total_execs} times for 1 Idempotency-Key!"
    );
}

#[tokio::test]
async fn chaos_websocket_hub_slow_consumer_must_not_stall_broadcast() {
    let hub = Arc::new(WebSocketHub::new());

    // Slow consumer with channel capacity 1 that NEVER reads
    let (slow_tx, _slow_rx) = tokio::sync::mpsc::channel(1);
    // Fill slow_tx buffer completely
    slow_tx.try_send(Message::Text("fill".into())).unwrap();

    // Fast consumer with plenty of capacity
    let (fast_tx, mut fast_rx) = tokio::sync::mpsc::channel(16);

    hub.connect("slow-client", slow_tx).await;
    hub.connect("fast-client", fast_tx).await;
    hub.join("room-1", "slow-client").await;
    hub.join("room-1", "fast-client").await;

    // Broadcast to room-1 MUST complete quickly without hanging forever on slow-client!
    let broadcast_res = tokio::time::timeout(
        Duration::from_millis(250),
        hub.broadcast("room-1", Message::Text("hello".into())),
    )
    .await;

    assert!(
        broadcast_res.is_ok(),
        "HIGH HEAD-OF-LINE BLOCKING DOS: One stalled WebSocket client blocked WebSocketHub::broadcast() indefinitely!"
    );
    assert!(
        fast_rx.try_recv().is_ok(),
        "Fast client did not receive broadcast message"
    );
}

struct ChaosJob(usize);

#[async_trait::async_trait]
impl Job for ChaosJob {
    async fn handle(&self) -> syathir::core::Result<()> {
        let _ = self.0;
        Ok(())
    }
}

#[tokio::test]
async fn chaos_memory_queue_500_concurrent_jobs_no_loss_or_deadlock() {
    let queue = Arc::new(MemoryQueue::new());

    // 500 concurrent pushes
    let mut push_handles = Vec::with_capacity(500);
    for i in 0..500 {
        let q = queue.clone();
        push_handles.push(tokio::spawn(async move {
            q.push(Box::new(ChaosJob(i))).await.unwrap();
        }));
    }
    for h in push_handles {
        h.await.unwrap();
    }

    // 10 concurrent workers draining all 500 jobs
    let processed = Arc::new(AtomicUsize::new(0));
    let mut workers = Vec::with_capacity(10);
    for _ in 0..10 {
        let q = queue.clone();
        let count = processed.clone();
        workers.push(tokio::spawn(async move {
            loop {
                match q.pop().await.unwrap() {
                    Some(job) => {
                        job.handle().await.unwrap();
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                    None => break,
                }
            }
        }));
    }
    for w in workers {
        w.await.unwrap();
    }

    assert_eq!(
        processed.load(Ordering::SeqCst),
        500,
        "Queue lost or duplicated jobs under 10 concurrent workers!"
    );
}
