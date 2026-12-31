//! Zero-dependency repeatable micro-benchmark suite for Syathir v3.2.0 core hot paths.
//!
//! Run with:
//! `cargo bench -p syathir --features "full,testing" --bench hot_paths`

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::Request;
use syathir::cache::driver::CacheDriver;
use syathir::cache::MemoryDriver;
use syathir::event::{Event, EventBus};
use syathir::http::limiter::driver::LimiterDriver;
use syathir::http::limiter::MemoryLimiter;
use syathir::http::realtime::ws::WebSocketHub;
use syathir::http::App;
use syathir::orm::profiler::QueryProfiler;
use syathir::queue::{Job, MemoryQueue, Queue};
use tower::ServiceExt;

#[derive(Clone)]
struct BenchEvent {
    id: u64,
}
impl Event for BenchEvent {
    fn event_name() -> &'static str {
        "bench.event"
    }
}

struct BenchListener(Arc<std::sync::atomic::AtomicU64>);

#[async_trait::async_trait]
impl syathir::event::Listener<BenchEvent> for BenchListener {
    async fn handle(&self, ev: &BenchEvent) -> syathir::Result<()> {
        self.0
            .fetch_add(ev.id, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}

struct BenchJob {
    uid: Option<String>,
}

#[async_trait::async_trait]
impl Job for BenchJob {
    async fn handle(&self) -> syathir::Result<()> {
        Ok(())
    }
    fn job_name(&self) -> &'static str {
        "BenchJob"
    }
    fn unique_id(&self) -> Option<String> {
        self.uid.clone()
    }
    fn unique_for_secs(&self) -> u64 {
        60
    }
}

fn report(name: &str, iters: usize, total: Duration, mut samples_ns: Vec<u128>) {
    samples_ns.sort_unstable();
    let ops_sec = (iters as f64) / total.as_secs_f64().max(1e-9);
    let pct = |p: f64| -> f64 {
        if samples_ns.is_empty() {
            return 0.0;
        }
        let idx = (((samples_ns.len() - 1) as f64) * p).round() as usize;
        samples_ns[idx.min(samples_ns.len() - 1)] as f64 / 1000.0
    };
    println!(
        "{name:<36} | {iters:>7} ops | {ops_sec:>11.0} ops/s | p50={:>7.2}us | p95={:>7.2}us | p99={:>7.2}us",
        pct(0.50),
        pct(0.95),
        pct(0.99),
    );
}

#[tokio::main]
async fn main() {
    println!("Syathir v3.2.0 Hot-Path Benchmarks");
    println!("{}", "-".repeat(104));

    // 1. MemoryLimiter 64-shard hits
    {
        let limiter = MemoryLimiter::new();
        let iters = 20_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for i in 0..iters {
            let key = format!("ip:10.0.{}.{}", (i / 256) % 256, i % 256);
            let t0 = Instant::now();
            let _ = limiter.hit(&key, 1000, Duration::from_secs(60)).await;
            samples.push(t0.elapsed().as_nanos());
        }
        report(
            "MemoryLimiter (64-shard hit)",
            iters,
            start.elapsed(),
            samples,
        );
    }

    // 2. MemoryDriver min-heap cache writes under byte cap
    {
        let cache = MemoryDriver::new().with_max_bytes(256 * 1024);
        let payload = "x".repeat(512);
        let iters = 10_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for i in 0..iters {
            let key = format!("k:{i}");
            let t0 = Instant::now();
            let _ = cache.set(&key, &payload, Duration::from_secs(60)).await;
            samples.push(t0.elapsed().as_nanos());
        }
        report(
            "MemoryDriver (min-heap byte-cap)",
            iters,
            start.elapsed(),
            samples,
        );
    }

    // 3. WebSocketHub reverse-index room join + disconnect
    {
        let hub = WebSocketHub::new();
        let iters = 5_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for i in 0..iters {
            let cid = format!("client-{i}");
            let room = format!("room-{}", i % 256);
            let (tx, _rx) = tokio::sync::mpsc::channel(8);
            let t0 = Instant::now();
            hub.connect(&cid, tx).await;
            hub.join(&room, &cid).await;
            hub.disconnect(&cid).await;
            samples.push(t0.elapsed().as_nanos());
        }
        report(
            "WebSocketHub (join+disconnect)",
            iters,
            start.elapsed(),
            samples,
        );
    }

    // 4. MemoryQueue unique push + atomic-expiry pop + ack
    {
        let q = MemoryQueue::new();
        let iters = 5_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for i in 0..iters {
            let t0 = Instant::now();
            let _ = q
                .push(Box::new(BenchJob {
                    uid: Some(format!("u:{i}")),
                }))
                .await;
            if let Ok(Some(job)) = q.pop().await {
                if let Some(id) = job.job_id() {
                    let _ = q.ack(id).await;
                }
            }
            samples.push(t0.elapsed().as_nanos());
        }
        report(
            "MemoryQueue (unique push+pop+ack)",
            iters,
            start.elapsed(),
            samples,
        );
    }

    // 5. EventBus dispatch
    {
        let bus = EventBus::new();
        let counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
        bus.listen::<BenchEvent, _>(BenchListener(counter));
        let iters = 20_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for i in 0..iters {
            let t0 = Instant::now();
            let _ = bus.dispatch(BenchEvent { id: i as u64 }).await;
            samples.push(t0.elapsed().as_nanos());
        }
        report("EventBus (dispatch)", iters, start.elapsed(), samples);
    }

    // 6. QueryProfiler VecDeque ring buffer
    {
        let profiler = QueryProfiler::new(100.0, 5).with_max_entries(1000);
        let iters = 20_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for i in 0..iters {
            let t0 = Instant::now();
            let _ = profiler.record(
                &format!("SELECT * FROM orders WHERE id = {i}"),
                Duration::from_micros(250),
            );
            samples.push(t0.elapsed().as_nanos());
        }
        report(
            "QueryProfiler (VecDeque record)",
            iters,
            start.elapsed(),
            samples,
        );
    }

    // 7. Axum App router oneshot round-trip
    {
        let router = App::new().get("/ping", || async { "pong" }).into_router();
        let iters = 5_000;
        let mut samples = Vec::with_capacity(iters);
        let start = Instant::now();
        for _ in 0..iters {
            let req = Request::builder().uri("/ping").body(Body::empty()).unwrap();
            let t0 = Instant::now();
            let _ = router.clone().oneshot(req).await;
            samples.push(t0.elapsed().as_nanos());
        }
        report(
            "App HTTP Router (oneshot /ping)",
            iters,
            start.elapsed(),
            samples,
        );
    }
}
