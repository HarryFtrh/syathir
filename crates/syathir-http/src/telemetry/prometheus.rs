//! Cloud-native Prometheus and OpenMetrics exporter middleware.
//!
//! Provides lock-free, atomic metrics collection for HTTP throughput, request latency histograms,
//! in-flight request gauges, and application uptime without external runtime overhead.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use axum::extract::Request;
use axum::http::{header, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::RwLock;

/// Standard histogram latency buckets in seconds (5ms to 10s).
pub const DEFAULT_LATENCY_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// Lock-free metric counter and histogram accumulator.
#[derive(Debug)]
pub struct PrometheusMetrics {
    start_time: Instant,
    in_flight: AtomicU64,
    // (method, status) -> request count
    request_counts: Arc<RwLock<HashMap<(String, u16), AtomicU64>>>,
    // Latency bucket upper bounds (seconds) and their hit counts
    buckets: Vec<f64>,
    bucket_counts: Vec<AtomicU64>,
    // Duration sum stored as microseconds for atomic updates
    duration_micros_sum: AtomicU64,
    total_samples: AtomicU64,
}

impl Default for PrometheusMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl PrometheusMetrics {
    /// Create a new Prometheus metrics collector with standard latency buckets.
    pub fn new() -> Self {
        let buckets = DEFAULT_LATENCY_BUCKETS.to_vec();
        let bucket_counts = (0..buckets.len()).map(|_| AtomicU64::new(0)).collect();

        Self {
            start_time: Instant::now(),
            in_flight: AtomicU64::new(0),
            request_counts: Arc::new(RwLock::new(HashMap::new())),
            buckets,
            bucket_counts,
            duration_micros_sum: AtomicU64::new(0),
            total_samples: AtomicU64::new(0),
        }
    }

    /// Record a completed HTTP request with its method, HTTP status code, and elapsed duration.
    pub async fn record(&self, method: &str, status: u16, duration_seconds: f64) {
        // Cap label cardinality to known HTTP verbs to prevent OOM DoS via arbitrary methods.
        let safe_method = match method {
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" => method,
            _ => "OTHER",
        };
        // 1. Record status counter
        {
            let counts = self.request_counts.read().await;
            if let Some(counter) = counts.get(&(safe_method.to_string(), status)) {
                counter.fetch_add(1, Ordering::Relaxed);
            } else {
                drop(counts);
                let mut counts = self.request_counts.write().await;
                counts
                    .entry((safe_method.to_string(), status))
                    .or_insert_with(|| AtomicU64::new(0))
                    .fetch_add(1, Ordering::Relaxed);
            }
        }

        // 2. Record histogram buckets
        for (i, &bound) in self.buckets.iter().enumerate() {
            if duration_seconds <= bound {
                self.bucket_counts[i].fetch_add(1, Ordering::Relaxed);
            }
        }

        // 3. Record sum and total count
        let micros = (duration_seconds * 1_000_000.0) as u64;
        self.duration_micros_sum.fetch_add(micros, Ordering::Relaxed);
        self.total_samples.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of requests currently in flight.
    pub fn in_flight(&self) -> u64 {
        self.in_flight.load(Ordering::Relaxed)
    }

    /// Total application uptime in seconds.
    pub fn uptime_seconds(&self) -> f64 {
        self.start_time.elapsed().as_secs_f64()
    }

    /// Render metrics in standard Prometheus / OpenMetrics text exposition format.
    pub async fn render(&self) -> String {
        let mut out = String::with_capacity(2048);

        // Header comments and process uptime
        out.push_str("# HELP process_uptime_seconds Total application process uptime in seconds.\n");
        out.push_str("# TYPE process_uptime_seconds gauge\n");
        out.push_str(&format!("process_uptime_seconds {:.3}\n\n", self.uptime_seconds()));

        // In-flight requests gauge
        out.push_str("# HELP http_requests_in_flight Current number of HTTP requests being processed.\n");
        out.push_str("# TYPE http_requests_in_flight gauge\n");
        out.push_str(&format!("http_requests_in_flight {}\n\n", self.in_flight.load(Ordering::Relaxed)));

        // Request counts counter
        out.push_str("# HELP http_requests_total Total number of HTTP requests processed.\n");
        out.push_str("# TYPE http_requests_total counter\n");
        {
            let counts = self.request_counts.read().await;
            let mut entries: Vec<_> = counts.iter().collect();
            entries.sort_by_key(|((m, s), _)| (m.clone(), *s));
            for ((method, status), counter) in entries {
                let val = counter.load(Ordering::Relaxed);
                out.push_str(&format!(
                    "http_requests_total{{method=\"{method}\",status=\"{status}\"}} {val}\n"
                ));
            }
        }
        out.push('\n');

        // Latency histogram
        out.push_str("# HELP http_request_duration_seconds HTTP request execution latency in seconds.\n");
        out.push_str("# TYPE http_request_duration_seconds histogram\n");

        let total = self.total_samples.load(Ordering::Relaxed);
        let sum_seconds = (self.duration_micros_sum.load(Ordering::Relaxed) as f64) / 1_000_000.0;

        for (i, &bound) in self.buckets.iter().enumerate() {
            let count = self.bucket_counts[i].load(Ordering::Relaxed);
            out.push_str(&format!(
                "http_request_duration_seconds_bucket{{le=\"{bound}\"}} {count}\n"
            ));
        }
        out.push_str(&format!(
            "http_request_duration_seconds_bucket{{le=\"+Inf\"}} {total}\n"
        ));
        out.push_str(&format!("http_request_duration_seconds_sum {:.6}\n", sum_seconds));
        out.push_str(&format!("http_request_duration_seconds_count {total}\n"));

        out
    }
}

struct InFlightGuard<'a>(&'a PrometheusMetrics);

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Axum middleware measuring latency and request counts for Prometheus scraping.
pub async fn prometheus_metrics_middleware(
    metrics: Arc<PrometheusMetrics>,
    req: Request,
    next: Next,
) -> Response {
    metrics.in_flight.fetch_add(1, Ordering::Relaxed);
    let _in_flight_guard = InFlightGuard(&metrics);
    let start = Instant::now();
    let method = req.method().as_str().to_string();

    let response = next.run(req).await;

    let duration = start.elapsed().as_secs_f64();
    drop(_in_flight_guard);
    let status = response.status().as_u16();

    metrics.record(&method, status, duration).await;

    response
}

/// Handler serving metrics endpoint `GET /metrics`.
pub async fn prometheus_metrics_handler(
    metrics: Arc<PrometheusMetrics>,
) -> impl IntoResponse {
    let body = metrics.render().await;
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache, no-store, must-revalidate"),
            ),
        ],
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_prometheus_metrics_collection_and_render() {
        let metrics = PrometheusMetrics::new();

        assert_eq!(metrics.in_flight(), 0);

        metrics.record("GET", 200, 0.003).await;
        metrics.record("GET", 200, 0.012).await;
        metrics.record("POST", 201, 0.045).await;
        metrics.record("GET", 404, 0.002).await;

        let output = metrics.render().await;

        assert!(output.contains("http_requests_total{method=\"GET\",status=\"200\"} 2"));
        assert!(output.contains("http_requests_total{method=\"POST\",status=\"201\"} 1"));
        assert!(output.contains("http_requests_total{method=\"GET\",status=\"404\"} 1"));
        assert!(output.contains("http_request_duration_seconds_count 4"));
        assert!(output.contains("http_requests_in_flight 0"));
        assert!(output.contains("process_uptime_seconds"));
    }
}
