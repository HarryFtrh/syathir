use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub const DEFAULT_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

pub const DEFAULT_MAX_METRICS_CARDINALITY: usize = 5000;

#[derive(Default)]
struct HistogramData {
    buckets: Vec<f64>,
    counts: Vec<AtomicU64>,
    sum: AtomicU64,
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

/// Configuration options for `MetricsConfig` in metrics.
#[derive(Clone, Debug)]
pub struct MetricsConfig {
    pub sql_prefix: String,
    pub buckets: Vec<f64>,
    pub max_cardinality: usize,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            sql_prefix: syathir_core::env_or("METRICS_SQL_PREFIX", "syathir"),
            buckets: DEFAULT_BUCKETS.to_vec(),
            max_cardinality: syathir_core::env_parse(
                "METRICS_MAX_CARDINALITY",
                DEFAULT_MAX_METRICS_CARDINALITY,
            )
            .unwrap_or(DEFAULT_MAX_METRICS_CARDINALITY)
            .max(64),
        }
    }
}

impl MetricsConfig {
    pub fn from_env() -> Self {
        Self::default()
    }
}

/// `MetricsRegistry` type for metrics.
#[derive(Clone)]
pub struct MetricsRegistry {
    config: MetricsConfig,
    start_time: std::time::Instant,
    requests_in_flight: Arc<AtomicI64>,
    request_counters: Arc<RwLock<HashMap<String, Arc<AtomicU64>>>>,
    histograms: Arc<RwLock<HashMap<String, Arc<HistogramData>>>>,
    custom_counters: Arc<RwLock<HashMap<String, Arc<AtomicU64>>>>,
    custom_gauges: Arc<RwLock<HashMap<String, Arc<AtomicI64>>>>,
    custom_histograms: Arc<RwLock<HashMap<String, Arc<HistogramData>>>>,
}

impl Default for MetricsRegistry {
    fn default() -> Self {
        Self::with_config(MetricsConfig::default())
    }
}

impl MetricsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: MetricsConfig) -> Self {
        Self {
            config,
            start_time: std::time::Instant::now(),
            requests_in_flight: Arc::new(AtomicI64::new(0)),
            request_counters: Arc::new(RwLock::new(HashMap::new())),
            histograms: Arc::new(RwLock::new(HashMap::new())),
            custom_counters: Arc::new(RwLock::new(HashMap::new())),
            custom_gauges: Arc::new(RwLock::new(HashMap::new())),
            custom_histograms: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn uptime_seconds(&self) -> f64 {
        self.start_time.elapsed().as_secs_f64()
    }

    fn format_metric_key(name: &str, labels: &[(&str, &str)]) -> String {
        let clean_name = Self::escape_prometheus_label(name);
        if labels.is_empty() {
            clean_name
        } else {
            let parts: Vec<String> = labels
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}=\"{}\"",
                        Self::escape_prometheus_label(k),
                        Self::escape_prometheus_label(v)
                    )
                })
                .collect();
            format!("{}{{{}}}", clean_name, parts.join(","))
        }
    }

    pub fn inc_counter_sync(&self, name: &str, labels: &[(&str, &str)], amount: u64) {
        let key = Self::format_metric_key(name, labels);
        let counter = self
            .custom_counters
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(c) = counter {
            c.fetch_add(amount, Ordering::Relaxed);
        } else {
            let mut write = self
                .custom_counters
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&key) && write.len() >= self.config.max_cardinality {
                let overflow_key = "_overflow{overflow=\"true\"}".to_string();
                let entry = write.entry(overflow_key).or_default();
                entry.fetch_add(amount, Ordering::Relaxed);
                return;
            }
            let entry = write.entry(key).or_default();
            entry.fetch_add(amount, Ordering::Relaxed);
        }
    }

    pub async fn inc_counter(&self, name: &str, labels: &[(&str, &str)], amount: u64) {
        self.inc_counter_sync(name, labels, amount);
    }

    pub async fn set_gauge(&self, name: &str, labels: &[(&str, &str)], value: i64) {
        let key = Self::format_metric_key(name, labels);
        let gauge = self
            .custom_gauges
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(g) = gauge {
            g.store(value, Ordering::Relaxed);
        } else {
            let mut write = self
                .custom_gauges
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&key) && write.len() >= self.config.max_cardinality {
                return;
            }
            let entry = write.entry(key).or_default();
            entry.store(value, Ordering::Relaxed);
        }
    }

    pub async fn inc_gauge(&self, name: &str, labels: &[(&str, &str)], amount: i64) {
        let key = Self::format_metric_key(name, labels);
        let gauge = self
            .custom_gauges
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(g) = gauge {
            g.fetch_add(amount, Ordering::Relaxed);
        } else {
            let mut write = self
                .custom_gauges
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&key) && write.len() >= self.config.max_cardinality {
                return;
            }
            let entry = write.entry(key).or_default();
            entry.fetch_add(amount, Ordering::Relaxed);
        }
    }

    pub async fn dec_gauge(&self, name: &str, labels: &[(&str, &str)], amount: i64) {
        let key = Self::format_metric_key(name, labels);
        let gauge = self
            .custom_gauges
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(g) = gauge {
            g.fetch_sub(amount, Ordering::Relaxed);
        } else {
            let mut write = self
                .custom_gauges
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&key) && write.len() >= self.config.max_cardinality {
                return;
            }
            let entry = write.entry(key).or_default();
            entry.fetch_sub(amount, Ordering::Relaxed);
        }
    }

    pub fn observe_histogram_sync(&self, name: &str, labels: &[(&str, &str)], value_secs: f64) {
        if !value_secs.is_finite() || value_secs < 0.0 {
            return;
        }
        let key = Self::format_metric_key(name, labels);
        let hist = self
            .custom_histograms
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(h) = hist {
            h.observe(value_secs);
        } else {
            let mut write = self
                .custom_histograms
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&key) && write.len() >= self.config.max_cardinality {
                let overflow_key = "_overflow{overflow=\"true\"}".to_string();
                let entry = write
                    .entry(overflow_key)
                    .or_insert_with(|| Arc::new(HistogramData::new(&self.config.buckets)));
                entry.observe(value_secs);
                return;
            }
            let entry = write
                .entry(key)
                .or_insert_with(|| Arc::new(HistogramData::new(&self.config.buckets)));
            entry.observe(value_secs);
        }
    }

    pub async fn observe_histogram(&self, name: &str, labels: &[(&str, &str)], value_secs: f64) {
        self.observe_histogram_sync(name, labels, value_secs);
    }

    pub fn inc_in_flight(&self) {
        self.requests_in_flight.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_in_flight(&self) {
        self.requests_in_flight.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn in_flight(&self) -> i64 {
        self.requests_in_flight.load(Ordering::Relaxed)
    }

    fn escape_prometheus_label(val: &str) -> String {
        val.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "")
    }

    pub async fn inc_request(&self, method: &str, path: &str, status: u16) {
        let clean_method = Self::escape_prometheus_label(method);
        let clean_path = Self::escape_prometheus_label(path);
        let label = format!(
            "http_requests_total{{method=\"{clean_method}\",path=\"{clean_path}\",status=\"{status}\"}}"
        );
        let counter = self
            .request_counters
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&label)
            .cloned();

        if let Some(c) = counter {
            c.fetch_add(1, Ordering::Relaxed);
        } else {
            let mut write = self
                .request_counters
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&label) && write.len() >= self.config.max_cardinality {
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

    pub async fn observe_request_duration(&self, method: &str, path: &str, duration_secs: f64) {
        if !duration_secs.is_finite() || duration_secs < 0.0 {
            return;
        }
        let clean_method = Self::escape_prometheus_label(method);
        let clean_path = Self::escape_prometheus_label(path);
        let label = format!("method=\"{clean_method}\",path=\"{clean_path}\"");
        let hist = self
            .histograms
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&label)
            .cloned();

        if let Some(h) = hist {
            h.observe(duration_secs);
        } else {
            let mut write = self
                .histograms
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !write.contains_key(&label) && write.len() >= self.config.max_cardinality {
                let overflow_label = "method=\"overflow\",path=\"overflow\"".to_string();
                let entry = write
                    .entry(overflow_label)
                    .or_insert_with(|| Arc::new(HistogramData::new(&self.config.buckets)));
                entry.observe(duration_secs);
                return;
            }
            let entry = write
                .entry(label)
                .or_insert_with(|| Arc::new(HistogramData::new(&self.config.buckets)));
            entry.observe(duration_secs);
        }
    }

    pub fn install_sql_metrics_observer(self: &Arc<Self>) {
        let reg = Arc::clone(self);
        let prefix = self
            .config
            .sql_prefix
            .trim()
            .trim_end_matches('_')
            .to_string();
        let total_name = if prefix.is_empty() {
            "sql_queries_total".to_string()
        } else {
            format!("{prefix}_sql_queries_total")
        };
        let dur_name = if prefix.is_empty() {
            "sql_query_duration_seconds".to_string()
        } else {
            format!("{prefix}_sql_query_duration_seconds")
        };
        syathir_core::register_sql_observer(Arc::new(move |obs| {
            let ok_str = if obs.ok { "true" } else { "false" };
            let duration_secs = obs.duration_ms / 1000.0;
            reg.inc_counter_sync(&total_name, &[("backend", &obs.backend), ("ok", ok_str)], 1);
            reg.observe_histogram_sync(&dur_name, &[("backend", &obs.backend)], duration_secs);
        }));
    }

    pub async fn render_prometheus(&self) -> String {
        let mut out = String::with_capacity(4096);

        out.push_str("# HELP http_requests_in_flight Number of currently active HTTP requests.\n");
        out.push_str("# TYPE http_requests_in_flight gauge\n");
        out.push_str(&format!(
            "http_requests_in_flight {}\n\n",
            self.requests_in_flight.load(Ordering::Relaxed)
        ));

        out.push_str("# HELP http_requests_total Total number of HTTP requests processed.\n");
        out.push_str("# TYPE http_requests_total counter\n");
        {
            let counters = self
                .request_counters
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (key, count) in counters.iter() {
                out.push_str(&format!("{} {}\n", key, count.load(Ordering::Relaxed)));
            }
        }
        out.push('\n');

        out.push_str("# HELP http_request_duration_seconds HTTP request latencies in seconds.\n");
        out.push_str("# TYPE http_request_duration_seconds histogram\n");
        {
            let hists = self
                .histograms
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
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

        {
            let counters = self
                .custom_counters
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !counters.is_empty() {
                out.push('\n');
                for (key, count) in counters.iter() {
                    out.push_str(&format!("{} {}\n", key, count.load(Ordering::Relaxed)));
                }
            }
        }

        {
            let gauges = self
                .custom_gauges
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !gauges.is_empty() {
                out.push('\n');
                for (key, val) in gauges.iter() {
                    out.push_str(&format!("{} {}\n", key, val.load(Ordering::Relaxed)));
                }
            }
        }

        {
            let hists = self
                .custom_histograms
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !hists.is_empty() {
                out.push('\n');
                for (key, hist) in hists.iter() {
                    let (metric_base, label_suffix) = match key.find('{') {
                        Some(idx) => (&key[..idx], &key[idx..]),
                        None => (key.as_str(), ""),
                    };
                    let inner_labels = label_suffix
                        .strip_prefix('{')
                        .and_then(|s| s.strip_suffix('}'))
                        .unwrap_or("");
                    for (i, bucket) in hist.buckets.iter().enumerate() {
                        let count = hist.counts[i].load(Ordering::Relaxed);
                        if inner_labels.is_empty() {
                            out.push_str(&format!(
                                "{metric_base}_bucket{{le=\"{bucket}\"}} {count}\n"
                            ));
                        } else {
                            out.push_str(&format!(
                                "{metric_base}_bucket{{{inner_labels},le=\"{bucket}\"}} {count}\n"
                            ));
                        }
                    }
                    let total = hist.total_count.load(Ordering::Relaxed);
                    if inner_labels.is_empty() {
                        out.push_str(&format!("{metric_base}_bucket{{le=\"+Inf\"}} {total}\n"));
                    } else {
                        out.push_str(&format!(
                            "{metric_base}_bucket{{{inner_labels},le=\"+Inf\"}} {total}\n"
                        ));
                    }
                    let sum_secs = hist.sum.load(Ordering::Relaxed) as f64 / 1_000_000.0;
                    out.push_str(&format!("{metric_base}_sum{label_suffix} {sum_secs}\n"));
                    out.push_str(&format!("{metric_base}_count{label_suffix} {total}\n"));
                }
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
        reg.observe_request_duration("GET", "/test", f64::INFINITY)
            .await;
        reg.observe_request_duration("GET", "/test", -1.0).await;
        reg.observe_request_duration("GET", "/test", 0.05).await;

        let prom = reg.render_prometheus().await;
        assert!(
            prom.contains("http_request_duration_seconds_count{method=\"GET\",path=\"/test\"} 1")
        );
    }

    #[tokio::test]
    async fn test_custom_metrics_collection_and_prometheus_rendering() {
        let reg = MetricsRegistry::new();
        reg.inc_counter(
            "orders_created_total",
            &[("tier", "gold"), ("region", "ap-southeast")],
            5,
        )
        .await;
        reg.set_gauge("active_connections", &[("protocol", "ws")], 42)
            .await;
        reg.inc_gauge("active_connections", &[("protocol", "ws")], 3)
            .await;
        reg.dec_gauge("active_connections", &[("protocol", "ws")], 1)
            .await;
        reg.observe_histogram("payment_processing_seconds", &[("gateway", "stripe")], 0.25)
            .await;

        let prom = reg.render_prometheus().await;
        assert!(prom.contains("orders_created_total{tier=\"gold\",region=\"ap-southeast\"} 5"));
        assert!(prom.contains("active_connections{protocol=\"ws\"} 44"));
        assert!(prom.contains("payment_processing_seconds_count{gateway=\"stripe\"} 1"));
        assert!(
            prom.contains("payment_processing_seconds_bucket{gateway=\"stripe\",le=\"+Inf\"} 1")
        );
    }
}
