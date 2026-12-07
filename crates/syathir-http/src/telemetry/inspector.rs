//! Syathir Inspector — Developer Insight, Profiling, and Real-Time Introspection Dashboard.
//!
//! Provides a zero-overhead, in-memory ring-buffer logger and an interactive dark-mode
//! dashboard mounted at `/__syathir/inspector` for inspecting HTTP traffic, latencies,
//! memory RSS, status codes, and request headers.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{delete, get};
use axum::Router;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

/// A recorded HTTP request entry in Inspector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectorEntry {
    /// Unique identifier for this request trace.
    pub id: String,
    /// ISO 8601 / RFC 3339 timestamp.
    pub timestamp: String,
    /// HTTP Method (GET, POST, etc.).
    pub method: String,
    /// Requested URI path and query.
    pub uri: String,
    /// HTTP Status Code.
    pub status: u16,
    /// Total duration in milliseconds.
    pub duration_ms: f64,
    /// Client IP if resolved from headers.
    pub ip: Option<String>,
    /// Resident Set Size memory (in bytes) if available.
    pub memory_bytes: Option<u64>,
    /// Request headers (sanitized, sensitive tokens redacted).
    pub headers: HashMap<String, String>,
}

/// Inspector aggregated statistics summary.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InspectorSummary {
    pub total_requests: usize,
    pub avg_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub error_count: usize,
    pub error_rate_percent: f64,
    pub memory_rss_bytes: Option<u64>,
}

/// Configuration settings for Inspector.
#[derive(Debug, Clone)]
pub struct InspectorConfig {
    /// Maximum number of requests kept in the ring buffer.
    pub capacity: usize,
    /// Ignored path prefixes that should not be recorded.
    pub ignore_paths: Vec<String>,
}

impl Default for InspectorConfig {
    fn default() -> Self {
        Self {
            capacity: 250,
            ignore_paths: vec![
                "/__syathir/inspector".to_string(),
                "/metrics".to_string(),
                "/healthz".to_string(),
                "/readyz".to_string(),
                "/favicon.ico".to_string(),
            ],
        }
    }
}

/// Syathir Inspector in-memory recorder and inspector.
pub struct Inspector {
    config: InspectorConfig,
    entries: RwLock<VecDeque<InspectorEntry>>,
}

impl Default for Inspector {
    fn default() -> Self {
        Self::new(InspectorConfig::default())
    }
}

impl Inspector {
    /// Create a new Inspector instance with custom configuration.
    pub fn new(config: InspectorConfig) -> Self {
        Self {
            config,
            entries: RwLock::new(VecDeque::new()),
        }
    }

    /// Record a new request entry into the ring buffer.
    pub async fn record(&self, entry: InspectorEntry) {
        if self.config.capacity == 0 {
            return;
        }
        let mut lock = self.entries.write().await;
        while lock.len() >= self.config.capacity {
            lock.pop_front();
        }
        lock.push_back(entry);
    }

    /// Fetch all recorded entries in reverse chronological order (newest first).
    pub async fn entries(&self) -> Vec<InspectorEntry> {
        let lock = self.entries.read().await;
        lock.iter().rev().cloned().collect()
    }

    /// Clear all recorded entries.
    pub async fn clear(&self) {
        let mut lock = self.entries.write().await;
        lock.clear();
    }

    /// Number of entries currently stored.
    pub async fn len(&self) -> usize {
        self.entries.read().await.len()
    }

    /// Check if the buffer is empty.
    pub async fn is_empty(&self) -> bool {
        self.entries.read().await.is_empty()
    }

    /// Compute summary statistics across all recorded entries.
    pub async fn summary(&self) -> InspectorSummary {
        let lock = self.entries.read().await;
        let total = lock.len();
        if total == 0 {
            return InspectorSummary {
                memory_rss_bytes: current_memory_rss(),
                ..Default::default()
            };
        }

        let mut durations: Vec<f64> = lock.iter().map(|e| e.duration_ms).collect();
        durations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

        let sum: f64 = durations.iter().sum();
        let avg = sum / (total as f64);

        let p95_idx = ((total as f64) * 0.95).floor() as usize;
        let p95 = durations[p95_idx.min(total.saturating_sub(1))];

        let error_count = lock.iter().filter(|e| e.status >= 400).count();
        let error_rate = ((error_count as f64) / (total as f64)) * 100.0;

        InspectorSummary {
            total_requests: total,
            avg_duration_ms: (avg * 100.0).round() / 100.0,
            p95_duration_ms: (p95 * 100.0).round() / 100.0,
            error_count,
            error_rate_percent: (error_rate * 10.0).round() / 10.0,
            memory_rss_bytes: current_memory_rss(),
        }
    }
}

/// Safely inspect the current resident memory size without unsafe code.
/// Caches the value for up to 1 second to avoid synchronous `/proc` reads on every request.
pub fn current_memory_rss() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LAST_READ_SECS: AtomicU64 = AtomicU64::new(0);
        static CACHED_RSS_BYTES: AtomicU64 = AtomicU64::new(0);

        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let last = LAST_READ_SECS.load(Ordering::Relaxed);
        let cached = CACHED_RSS_BYTES.load(Ordering::Relaxed);
        if last > 0 && now_secs.saturating_sub(last) < 1 && cached > 0 {
            return Some(cached);
        }

        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    let mut parts = rest.split_whitespace();
                    if let Some(kb_str) = parts.next() {
                        if let Ok(kb) = kb_str.parse::<u64>() {
                            let rss = kb * 1024;
                            CACHED_RSS_BYTES.store(rss, Ordering::Relaxed);
                            LAST_READ_SECS.store(now_secs, Ordering::Relaxed);
                            return Some(rss);
                        }
                    }
                }
            }
        }

        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            let mut parts = statm.split_whitespace();
            let _total_pages = parts.next();
            if let Some(rss_str) = parts.next() {
                if let Ok(pages) = rss_str.parse::<u64>() {
                    let rss = pages * 4096;
                    CACHED_RSS_BYTES.store(rss, Ordering::Relaxed);
                    LAST_READ_SECS.store(now_secs, Ordering::Relaxed);
                    return Some(rss);
                }
            }
        }
    }
    None
}

fn is_sensitive_header(key_lower: &str) -> bool {
    matches!(
        key_lower,
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-key"
            | "x-signature"
    ) || key_lower.contains("secret")
        || key_lower.contains("token")
        || key_lower.contains("key")
        || key_lower.contains("password")
        || key_lower.contains("credential")
}

fn sanitize_uri(uri_str: &str) -> String {
    if let Some((path, query)) = uri_str.split_once('?') {
        let sanitized_query: Vec<String> = query
            .split('&')
            .map(|param| {
                if let Some((k, _)) = param.split_once('=') {
                    let k_lower = k.to_ascii_lowercase();
                    if k_lower.contains("token")
                        || k_lower.contains("secret")
                        || k_lower.contains("password")
                        || k_lower.contains("key")
                        || k_lower.contains("sig")
                    {
                        return format!("{k}=******");
                    }
                }
                param.to_string()
            })
            .collect();
        format!("{path}?{}", sanitized_query.join("&"))
    } else {
        uri_str.to_string()
    }
}

/// Inspector middleware that captures request & response execution metrics.
pub async fn inspector_middleware(
    State(inspector): State<Arc<Inspector>>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let path = req.uri().path();

    // Skip ignored paths
    if inspector
        .config
        .ignore_paths
        .iter()
        .any(|p| path.starts_with(p))
    {
        return next.run(req).await;
    }

    let raw_uri = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| path.to_string());
    let uri = sanitize_uri(&raw_uri);

    let method = req.method().to_string();
    let id = req
        .extensions()
        .get::<crate::RequestId>()
        .map(|r| r.0.clone())
        .or_else(|| {
            req.headers()
                .get(crate::telemetry::REQUEST_ID_HEADER)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim())
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')
                        })
                })
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let timestamp = chrono::Utc::now().to_rfc3339();

    // Sanitize headers
    let mut headers = HashMap::new();
    for (k, v) in req.headers() {
        let key = k.as_str().to_lowercase();
        if is_sensitive_header(&key) {
            headers.insert(k.to_string(), "[REDACTED]".to_string());
        } else if let Ok(val) = v.to_str() {
            headers.insert(k.to_string(), val.to_string());
        }
    }

    let ip = headers
        .get("forwarded")
        .and_then(|fwd| {
            syathir_core::parse_rfc7239_forwarded(fwd)
                .last()
                .map(|ip| ip.to_string())
        })
        .or_else(|| headers.get("x-forwarded-for").cloned())
        .or_else(|| headers.get("x-real-ip").cloned());

    let start = std::time::Instant::now();
    let response = next.run(req).await;
    let duration_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let status = response.status().as_u16();

    let memory_bytes = current_memory_rss();

    let entry = InspectorEntry {
        id,
        timestamp,
        method,
        uri,
        status,
        duration_ms,
        ip,
        memory_bytes,
        headers,
    };

    let recorder = inspector.clone();
    tokio::spawn(async move {
        recorder.record(entry).await;
    });

    response
}

/// Query parameters for filtering Inspector API entries.
#[derive(Debug, Deserialize)]
pub struct EntriesQuery {
    pub method: Option<String>,
    pub status: Option<u16>,
    pub search: Option<String>,
}

#[derive(Serialize)]
pub struct EntriesResponse {
    pub entries: Vec<InspectorEntry>,
    pub summary: InspectorSummary,
}

/// Returns Inspector API entries matching query parameters.
pub async fn inspector_api_entries(
    State(inspector): State<Arc<Inspector>>,
    Query(query): Query<EntriesQuery>,
) -> impl IntoResponse {
    if syathir_core::is_production() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Not Found" })),
        )
            .into_response();
    }
    let all = inspector.entries().await;
    let summary = inspector.summary().await;

    let filtered: Vec<InspectorEntry> = all
        .into_iter()
        .filter(|e| {
            if let Some(ref m) = query.method {
                if !m.is_empty() && !e.method.eq_ignore_ascii_case(m) {
                    return false;
                }
            }
            if let Some(st) = query.status {
                if st > 0 && e.status != st {
                    return false;
                }
            }
            if let Some(ref s) = query.search {
                if !s.is_empty() {
                    let needle = s.to_lowercase();
                    let match_uri = e.uri.to_lowercase().contains(&needle);
                    let match_method = e.method.to_lowercase().contains(&needle);
                    if !match_uri && !match_method {
                        return false;
                    }
                }
            }
            true
        })
        .collect();

    Json(EntriesResponse {
        entries: filtered,
        summary,
    })
    .into_response()
}

/// Clears all entries from the Inspector recorder.
pub async fn inspector_api_clear(State(inspector): State<Arc<Inspector>>) -> impl IntoResponse {
    if syathir_core::is_production() {
        return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "Not Found" })));
    }
    inspector.clear().await;
    (StatusCode::OK, Json(serde_json::json!({ "cleared": true })))
}

/// Serves the standalone, zero-dependency dark-mode Inspector HTML dashboard.
pub async fn inspector_dashboard() -> impl IntoResponse {
    if syathir_core::is_production() {
        return (StatusCode::NOT_FOUND, Html("Not Found")).into_response();
    }
    let html = include_str!("assets/inspector.html");

    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], Html(html)).into_response()
}

/// Mounts the Syathir Inspector dashboard and API endpoints into an Axum router.
pub fn inspector_routes(inspector: Arc<Inspector>) -> Router {
    Router::new()
        .route("/__syathir/inspector", get(inspector_dashboard))
        .route("/__syathir/inspector/api/entries", get(inspector_api_entries))
        .route("/__syathir/inspector/api/clear", delete(inspector_api_clear))
        .with_state(inspector)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_inspector_ring_buffer() {
        let inspector = Inspector::new(InspectorConfig {
            capacity: 3,
            ignore_paths: vec![],
        });

        assert_eq!(inspector.len().await, 0);
        assert!(inspector.is_empty().await);

        for i in 1..=5 {
            inspector
                .record(InspectorEntry {
                    id: format!("req-{}", i),
                    timestamp: "2026-10-26T00:00:00Z".to_string(),
                    method: "GET".to_string(),
                    uri: format!("/api/item/{}", i),
                    status: 200,
                    duration_ms: 10.0 * (i as f64),
                    ip: Some("127.0.0.1".to_string()),
                    memory_bytes: None,
                    headers: HashMap::new(),
                })
                .await;
        }

        assert_eq!(inspector.len().await, 3);
        let entries = inspector.entries().await;
        assert_eq!(entries[0].id, "req-5");
        assert_eq!(entries[1].id, "req-4");
        assert_eq!(entries[2].id, "req-3");

        let summary = inspector.summary().await;
        assert_eq!(summary.total_requests, 3);
        assert_eq!(summary.error_count, 0);

        inspector.clear().await;
        assert_eq!(inspector.len().await, 0);
    }

    #[tokio::test]
    async fn test_inspector_zero_capacity_is_noop() {
        let inspector = Inspector::new(InspectorConfig {
            capacity: 0,
            ignore_paths: vec![],
        });
        inspector
            .record(InspectorEntry {
                id: "req-1".to_string(),
                timestamp: "2026-10-26T00:00:00Z".to_string(),
                method: "GET".to_string(),
                uri: "/test".to_string(),
                status: 200,
                duration_ms: 1.0,
                ip: None,
                memory_bytes: None,
                headers: HashMap::new(),
            })
            .await;
        assert_eq!(inspector.len().await, 0);
    }

    #[test]
    fn test_sensitive_header_redaction() {
        assert!(is_sensitive_header("authorization"));
        assert!(is_sensitive_header("x-api-key"));
        assert!(is_sensitive_header("api-key"));
        assert!(is_sensitive_header("proxy-authorization"));
        assert!(is_sensitive_header("x-auth-key"));
        assert!(is_sensitive_header("x-signature"));
        assert!(is_sensitive_header("x-user-password"));
        assert!(is_sensitive_header("x-client-credential"));
        assert!(!is_sensitive_header("content-type"));
        assert!(!is_sensitive_header("accept"));
    }
}
