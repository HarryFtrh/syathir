//! High-performance Prometheus metrics registry and collector.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::RwLock;

/// Standard latency buckets for HTTP request duration (in seconds).
pub const DEFAULT_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// Maximum number of distinct metric label sets to prevent unbounded memory growth / DoS.
pub const DEFAULT_MAX_METRICS_CARDINALITY: usize = 5000;

#[derive(Default)]
struct HistogramData {
    buckets: Vec<f64>,
    counts: Vec<AtomicU64>,
    sum: AtomicU64, // Stored as scaled microsecond integer to allow atomic addition
    total_count: AtomicU64,
}

impl HistogramData {
    fn new(buckets: &[f64]) -> Self {
        let mut b = buckets.to_vec();
        b.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let counts = (0..b.len()).map(|_| AtomicU64::new(0)).collect();
        Self {
            buckets: b,
            counts,
            sum: AtomicU64::new(0),
            total_count: AtomicU64::new(0),
        }
    }

    fn observe(&self, value_secs: f64) {
        if !value_secs.is_finite() || value_secs < 0.0 {
            return;
        }
        for (i, upper_bound) in self.buckets.iter().enumerate() {
            if value_secs <= *upper_bound {
                self.counts[i].fetch_add(1, Ordering::Relaxed);
            }
        }
        let micros = (value_secs * 1_000_000.0) as u64;
        self.sum.fetch_add(micros, Ordering::Relaxed);
        self.total_count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Thread-safe registry that stores application & HTTP metrics.
#[derive(Clone, Default)]
pub struct MetricsRegistry {
    requests_in_flight: Arc<AtomicI64>,
    request_counters: Arc<RwLock<HashMap<String, Arc<AtomicU64>>>>,
    histograms: Arc<RwLock<HashMap<String, Arc<HistogramData>>>>,
}

impl MetricsRegistry {
    /// Create a new empty metrics registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Increment in-flight requests gauge.
    pub fn inc_in_flight(&self) {
        self.requests_in_flight.fetch_add(1, Ordering::Relaxed);
    }

    /// Decrement in-flight requests gauge.
    pub fn dec_in_flight(&self) {
        self.requests_in_flight.fetch_sub(1, Ordering::Relaxed);
    }

    /// Get current in-flight requests.
    pub fn in_flight(&self) -> i64 {
        self.requests_in_flight.load(Ordering::Relaxed)
    }

    fn escape_prometheus_label(val: &str) -> String {
        val.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "")
    }

    /// Increment HTTP request counter.
    pub async fn inc_request(&self, method: &str, path: &str, status: u16) {
        let clean_method = Self::escape_prometheus_label(method);
        let clean_path = Self::escape_prometheus_label(path);
        let label = format!(
            "http_requests_total{{method=\"{}\",path=\"{}\",status=\"{}\"}}",
            clean_method, clean_path, status
        );
        let counter = self.request_counters.read().await.get(&label).cloned();

        if let Some(c) = counter {
            c.fetch_add(1, Ordering::Relaxed);
        } else {
            let mut write = self.request_counters.write().await;
            if !write.contains_key(&label) && write.len() >= DEFAULT_MAX_METRICS_CARDINALITY {
                let overflow_label =
                    "http_requests_total{method=\"overflow\",path=\"overflow\",status=\"0\"}"
                        .to_string();
                let entry = write
                    .entry(overflow_label)
                    .or_insert_with(|| Arc::new(AtomicU64::new(0)));
                entry.fetch_add(1, Ordering::Relaxed);
                return;
            }
            let entry = write
                .entry(label)
                .or_insert_with(|| Arc::new(AtomicU64::new(0)));
            entry.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Record HTTP request duration in seconds.
    pub async fn observe_request_duration(&self, method: &str, path: &str, duration_secs: f64) {
        if !duration_secs.is_finite() || duration_secs < 0.0 {
            return;
        }
        let clean_method = Self::escape_prometheus_label(method);
        let clean_path = Self::escape_prometheus_label(path);
        let label = format!("method=\"{}\",path=\"{}\"", clean_method, clean_path);
        let hist = self.histograms.read().await.get(&label).cloned();

        if let Some(h) = hist {
            h.observe(duration_secs);
        } else {
            let mut write = self.histograms.write().await;
            if !write.contains_key(&label) && write.len() >= DEFAULT_MAX_METRICS_CARDINALITY {
                let overflow_label = "method=\"overflow\",path=\"overflow\"".to_string();
                let entry = write
                    .entry(overflow_label)
                    .or_insert_with(|| Arc::new(HistogramData::new(DEFAULT_BUCKETS)));
                entry.observe(duration_secs);
                return;
            }
            let entry = write
                .entry(label)
                .or_insert_with(|| Arc::new(HistogramData::new(DEFAULT_BUCKETS)));
            entry.observe(duration_secs);
        }
    }

    /// Render metrics in standard Prometheus exposition format v0.0.4.
    pub async fn render_prometheus(&self) -> String {
        let mut out = String::with_capacity(4096);

        // In-flight gauge
        out.push_str("# HELP http_requests_in_flight Number of currently active HTTP requests.\n");
        out.push_str("# TYPE http_requests_in_flight gauge\n");
        out.push_str(&format!(
            "http_requests_in_flight {}\n\n",
            self.requests_in_flight.load(Ordering::Relaxed)
        ));

        // Total requests counters
        out.push_str("# HELP http_requests_total Total number of HTTP requests processed.\n");
        out.push_str("# TYPE http_requests_total counter\n");
        {
            let counters = self.request_counters.read().await;
            for (key, count) in counters.iter() {
                out.push_str(&format!("{} {}\n", key, count.load(Ordering::Relaxed)));
            }
        }
        out.push('\n');

        // Latency histogram
        out.push_str("# HELP http_request_duration_seconds HTTP request latencies in seconds.\n");
        out.push_str("# TYPE http_request_duration_seconds histogram\n");
        {
            let hists = self.histograms.read().await;
            for (label, hist) in hists.iter() {
                for (i, bucket) in hist.buckets.iter().enumerate() {
                    let count = hist.counts[i].load(Ordering::Relaxed);
                    out.push_str(&format!(
                        "http_request_duration_seconds_bucket{{{label},le=\"{bucket}\"}} {count}\n"
                    ));
                }
                let total = hist.total_count.load(Ordering::Relaxed);
                out.push_str(&format!(
                    "http_request_duration_seconds_bucket{{{label},le=\"+Inf\"}} {total}\n"
                ));
                let sum_secs = hist.sum.load(Ordering::Relaxed) as f64 / 1_000_000.0;
                out.push_str(&format!(
                    "http_request_duration_seconds_sum{{{label}}} {sum_secs:.6}\n"
                ));
                out.push_str(&format!(
                    "http_request_duration_seconds_count{{{label}}} {total}\n"
                ));
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_metrics_ignores_nan_and_negative_durations() {
        let reg = MetricsRegistry::new();
        reg.observe_request_duration("GET", "/test", f64::NAN).await;
        reg.observe_request_duration("GET", "/test", f64::INFINITY).await;
        reg.observe_request_duration("GET", "/test", -1.0).await;
        reg.observe_request_duration("GET", "/test", 0.05).await;

        let prom = reg.render_prometheus().await;
        assert!(prom.contains("http_request_duration_seconds_count{method=\"GET\",path=\"/test\"} 1"));
    }
}
