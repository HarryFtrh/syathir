use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use syathir_core::RequestCorrelation;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryRecord {
    pub sql: String,
    pub normalized_sql: String,
    pub duration_ms: f64,
    pub is_slow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NPlusOneAlert {
    pub normalized_sql: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfilerReport {
    pub total_queries: usize,
    pub total_duration_ms: f64,
    pub slow_queries: Vec<QueryRecord>,
    pub n_plus_one_alerts: Vec<NPlusOneAlert>,
}

#[derive(Clone)]
pub struct QueryProfiler {
    slow_threshold_ms: f64,
    n_plus_one_threshold: usize,
    max_entries: usize,
    sample_rate: f64,
    sample_counter: Arc<AtomicU64>,
    records: Arc<RwLock<Vec<QueryRecord>>>,
}

static GLOBAL_PROFILER: OnceLock<RwLock<Option<QueryProfiler>>> = OnceLock::new();

pub fn global_query_profiler() -> Option<QueryProfiler> {
    GLOBAL_PROFILER
        .get()
        .and_then(|lock| lock.read().unwrap_or_else(|e| e.into_inner()).clone())
}

pub fn set_global_query_profiler(profiler: QueryProfiler) {
    let lock = GLOBAL_PROFILER.get_or_init(|| RwLock::new(None));
    *lock.write().unwrap_or_else(|e| e.into_inner()) = Some(profiler);
}

impl Default for QueryProfiler {
    fn default() -> Self {
        Self::new(100.0, 5)
    }
}

impl QueryProfiler {
    pub fn new(slow_threshold_ms: f64, n_plus_one_threshold: usize) -> Self {
        Self {
            slow_threshold_ms,
            n_plus_one_threshold: n_plus_one_threshold.max(2),
            max_entries: 1000,
            sample_rate: 1.0,
            sample_counter: Arc::new(AtomicU64::new(0)),
            records: Arc::new(RwLock::new(Vec::new())),
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }

    pub fn with_sample_rate(mut self, sample_rate: f64) -> Self {
        self.sample_rate = if sample_rate.is_finite() {
            sample_rate.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self
    }

    fn should_sample(&self, is_slow: bool) -> bool {
        if is_slow || self.sample_rate >= 1.0 {
            return true;
        }
        if self.sample_rate <= 0.0 {
            return false;
        }
        let n = self.sample_counter.fetch_add(1, Ordering::Relaxed);
        let period = (1.0 / self.sample_rate).round().max(1.0) as u64;
        n % period == 0
    }

    pub fn record(&self, sql: &str, duration: Duration) -> bool {
        self.record_with_correlation(sql, duration, syathir_core::current_request_correlation())
    }

    pub fn record_with_correlation(
        &self,
        sql: &str,
        duration: Duration,
        correlation: RequestCorrelation,
    ) -> bool {
        let duration_ms = duration.as_secs_f64() * 1000.0;
        let is_slow = duration_ms >= self.slow_threshold_ms;
        let normalized_sql = normalize_sql_shape(sql);
        if is_slow {
            tracing::warn!(
                duration_ms = duration_ms,
                sql = %normalized_sql,
                trace_id = ?correlation.trace_id,
                request_id = ?correlation.request_id,
                user_id = ?correlation.user_id,
                tenant_scope = ?correlation.tenant_scope,
                "Slow SQL query detected"
            );
        }
        if !self.should_sample(is_slow) {
            return is_slow;
        }
        let mut guard = self.records.write().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= self.max_entries {
            guard.remove(0);
        }
        guard.push(QueryRecord {
            sql: sql.to_string(),
            normalized_sql,
            duration_ms,
            is_slow,
            trace_id: correlation.trace_id,
            request_id: correlation.request_id,
            user_id: correlation.user_id,
            tenant_scope: correlation.tenant_scope,
        });
        is_slow
    }

    pub fn to_prometheus_lines(&self) -> String {
        let report = self.report();
        let mut out = String::new();
        out.push_str("# HELP syathir_profiler_queries_buffered Number of buffered SQL queries\n");
        out.push_str("# TYPE syathir_profiler_queries_buffered gauge\n");
        out.push_str(&format!("syathir_profiler_queries_buffered {}\n", report.total_queries));
        out.push_str("# HELP syathir_profiler_slow_queries_buffered Buffered slow SQL queries\n");
        out.push_str("# TYPE syathir_profiler_slow_queries_buffered gauge\n");
        out.push_str(&format!("syathir_profiler_slow_queries_buffered {}\n", report.slow_queries.len()));
        out.push_str("# HELP syathir_profiler_duration_ms_sum Sum of buffered SQL durations in ms\n");
        out.push_str("# TYPE syathir_profiler_duration_ms_sum gauge\n");
        out.push_str(&format!("syathir_profiler_duration_ms_sum {:.3}\n", report.total_duration_ms));
        out
    }

    pub fn report(&self) -> ProfilerReport {
        let guard = self.records.read().unwrap_or_else(|e| e.into_inner());
        let total_queries = guard.len();
        let total_duration_ms: f64 = guard.iter().map(|r| r.duration_ms).sum();
        let slow_queries: Vec<QueryRecord> =
            guard.iter().filter(|r| r.is_slow).cloned().collect();

        let mut counts: HashMap<&str, usize> = HashMap::new();
        for rec in guard.iter() {
            *counts.entry(rec.normalized_sql.as_str()).or_insert(0) += 1;
        }
        let mut n_plus_one_alerts: Vec<NPlusOneAlert> = counts
            .into_iter()
            .filter(|(_, c)| *c >= self.n_plus_one_threshold)
            .map(|(sql, count)| NPlusOneAlert {
                normalized_sql: sql.to_string(),
                count,
            })
            .collect();
        n_plus_one_alerts.sort_by_key(|a| std::cmp::Reverse(a.count));

        ProfilerReport {
            total_queries,
            total_duration_ms,
            slow_queries,
            n_plus_one_alerts,
        }
    }

    pub fn clear(&self) {
        self.records
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

pub fn normalize_sql_shape(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut prev_space = false;

    while let Some(c) = chars.next() {
        if c == '\'' {
            out.push('?');
            while let Some(next) = chars.next() {
                if next == '\'' {
                    if chars.peek() == Some(&'\'') {
                        let _ = chars.next();
                    } else {
                        break;
                    }
                }
            }
            prev_space = false;
        } else if c.is_ascii_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }

    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiler_detects_slow_queries_and_n_plus_one() {
        let profiler = QueryProfiler::new(50.0, 3);
        profiler.record("SELECT * FROM orders", Duration::from_millis(12));
        for i in 1..=4 {
            profiler.record(
                &format!("SELECT * FROM order_items WHERE order_id = '{i}'"),
                Duration::from_millis(if i == 4 { 85 } else { 5 }),
            );
        }

        let report = profiler.report();
        assert_eq!(report.total_queries, 5);
        assert_eq!(report.slow_queries.len(), 1);
        assert_eq!(report.n_plus_one_alerts.len(), 1);
        assert_eq!(report.n_plus_one_alerts[0].count, 4);
        assert_eq!(
            report.n_plus_one_alerts[0].normalized_sql,
            "SELECT * FROM order_items WHERE order_id = ?"
        );
    }
}
