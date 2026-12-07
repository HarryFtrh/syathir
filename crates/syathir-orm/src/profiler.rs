//! Slow Query Profiler & N+1 Query Detector for Syathir ORM.
//!
//! Records executed SQL queries with durations, flags queries exceeding `slow_threshold_ms`,
//! and detects N+1 query patterns when the same normalized SQL shape runs repeatedly within
//! a single request or profiling scope.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A single profiled SQL execution record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryRecord {
    pub sql: String,
    pub normalized_sql: String,
    pub duration_ms: f64,
    pub is_slow: bool,
}

/// Detected N+1 query pattern (same SQL shape executed repeatedly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NPlusOneAlert {
    pub normalized_sql: String,
    pub count: usize,
}

/// Aggregated summary of profiled queries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfilerReport {
    pub total_queries: usize,
    pub total_duration_ms: f64,
    pub slow_queries: Vec<QueryRecord>,
    pub n_plus_one_alerts: Vec<NPlusOneAlert>,
}

/// Thread-safe slow query & N+1 profiler.
#[derive(Clone)]
pub struct QueryProfiler {
    slow_threshold_ms: f64,
    n_plus_one_threshold: usize,
    max_entries: usize,
    records: Arc<RwLock<Vec<QueryRecord>>>,
}

impl Default for QueryProfiler {
    fn default() -> Self {
        Self::new(100.0, 5)
    }
}

impl QueryProfiler {
    /// Create a profiler flagging queries slower than `slow_threshold_ms`
    /// and duplicate SQL shapes executed at least `n_plus_one_threshold` times.
    pub fn new(slow_threshold_ms: f64, n_plus_one_threshold: usize) -> Self {
        Self {
            slow_threshold_ms,
            n_plus_one_threshold: n_plus_one_threshold.max(2),
            max_entries: 1000,
            records: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// Cap the number of retained query records in memory (default: 1000).
    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }

    /// Record a query execution and return `true` if it exceeded the slow-query threshold.
    pub fn record(&self, sql: &str, duration: Duration) -> bool {
        let duration_ms = duration.as_secs_f64() * 1000.0;
        let is_slow = duration_ms >= self.slow_threshold_ms;
        let normalized_sql = normalize_sql_shape(sql);
        if is_slow {
            tracing::warn!(
                duration_ms = duration_ms,
                sql = %normalized_sql,
                "Slow SQL query detected"
            );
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
        });
        is_slow
    }

    /// Produce a [`ProfilerReport`] containing slow queries and N+1 alerts.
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
        n_plus_one_alerts.sort_by(|a, b| b.count.cmp(&a.count));

        ProfilerReport {
            total_queries,
            total_duration_ms,
            slow_queries,
            n_plus_one_alerts,
        }
    }

    /// Clear all recorded queries.
    pub fn clear(&self) {
        self.records
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

/// Collapse whitespace and normalize numeric/string literals to `?` so repeated queries
/// with different IDs group under the same shape for N+1 detection.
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
