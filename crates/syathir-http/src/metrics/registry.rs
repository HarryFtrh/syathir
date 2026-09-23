//! High-performance, lock-free Prometheus metrics collector.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Standard Prometheus latency buckets in milliseconds.
pub const LATENCY_BUCKETS_MS: [f64; 10] = [
    5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0,
];

struct RouteMetrics {
    count: AtomicU64,
    sum_ms: AtomicU64,
    buckets: Vec<AtomicU64>,
}

impl Default for RouteMetrics {
    fn default() -> Self {
        let mut buckets = Vec::with_capacity(LATENCY_BUCKETS_MS.len());
        for _ in 0..LATENCY_BUCKETS_MS.len() {
            buckets.push(AtomicU64::new(0));
        }
        Self {
            count: AtomicU64::new(0),
            sum_ms: AtomicU64::new(0),
            buckets,
        }
    }
}

impl RouteMetrics {
    fn record(&self, duration_ms: f64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_ms
            .fetch_add(duration_ms.round() as u64, Ordering::Relaxed);

        for (i, &limit) in LATENCY_BUCKETS_MS.iter().enumerate() {
            if duration_ms <= limit {
                self.buckets[i].fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Thread-safe in-memory Prometheus metrics registry.
#[deprecated(since = "0.2.0", note = "Use syathir_telemetry::MetricsRegistry instead")]
#[derive(Clone, Default)]
pub struct MetricsRegistry {
    inner: Arc<MetricsInner>,
}

#[derive(Default)]
struct MetricsInner {
    active_requests: AtomicI64,
    request_counts: RwLock<HashMap<(String, u16), RouteMetrics>>,
}

#[allow(deprecated)]
impl MetricsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Increment currently in-flight requests.
    pub fn inc_active(&self) {
        self.inner.active_requests.fetch_add(1, Ordering::Relaxed);
    }

    /// Decrement currently in-flight requests.
    pub fn dec_active(&self) {
        self.inner.active_requests.fetch_sub(1, Ordering::Relaxed);
    }

    /// Record completed request with method, status code, and latency in milliseconds.
    pub fn record_request(&self, method: &str, status: u16, duration_ms: f64) {
        let key = (method.to_string(), status);

        // Fast path: read lock
        {
            let map = self
                .inner
                .request_counts
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(metrics) = map.get(&key) {
                metrics.record(duration_ms);
                return;
            }
        }

        // Slow path: write lock to insert entry
        let mut map = self
            .inner
            .request_counts
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let metrics = map.entry(key).or_default();
        metrics.record(duration_ms);
    }

    /// Render standard Prometheus text exposition format.
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(2048);

        // 1. In-flight requests gauge
        out.push_str("# HELP http_requests_in_flight Current in-flight HTTP requests.\n");
        out.push_str("# TYPE http_requests_in_flight gauge\n");
        let active = self.inner.active_requests.load(Ordering::Relaxed);
        out.push_str(&format!("http_requests_in_flight {active}\n\n"));

        // 2. Request count counter & latency histogram
        out.push_str("# HELP http_requests_total Total number of HTTP requests.\n");
        out.push_str("# TYPE http_requests_total counter\n");
        out.push_str(
            "# HELP http_request_duration_ms HTTP request latency histogram in milliseconds.\n",
        );
        out.push_str("# TYPE http_request_duration_ms histogram\n");

        let map = self
            .inner
            .request_counts
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for ((method, status), metrics) in map.iter() {
            let total = metrics.count.load(Ordering::Relaxed);
            let sum = metrics.sum_ms.load(Ordering::Relaxed);

            out.push_str(&format!(
                "http_requests_total{{method=\"{method}\",status=\"{status}\"}} {total}\n"
            ));

            let mut cumulative = 0u64;
            for (i, &limit) in LATENCY_BUCKETS_MS.iter().enumerate() {
                let bucket_count = metrics.buckets[i].load(Ordering::Relaxed);
                cumulative += bucket_count;
                out.push_str(&format!(
                    "http_request_duration_ms_bucket{{method=\"{method}\",status=\"{status}\",le=\"{limit}\"}} {cumulative}\n"
                ));
            }
            out.push_str(&format!(
                "http_request_duration_ms_bucket{{method=\"{method}\",status=\"{status}\",le=\"+Inf\"}} {total}\n"
            ));
            out.push_str(&format!(
                "http_request_duration_ms_sum{{method=\"{method}\",status=\"{status}\"}} {sum}\n"
            ));
            out.push_str(&format!(
                "http_request_duration_ms_count{{method=\"{method}\",status=\"{status}\"}} {total}\n"
            ));
        }

        out
    }
}
