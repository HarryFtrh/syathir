use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{delete, get};
use axum::Router;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectorEntry {
    pub id: String,

    pub timestamp: String,

    pub method: String,

    pub uri: String,

    pub status: u16,

    pub duration_ms: f64,

    pub ip: Option<String>,

    pub memory_bytes: Option<u64>,

    pub headers: HashMap<String, String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_scope: Option<String>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sql_queries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InspectorSummary {
    pub total_requests: usize,
    pub avg_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub error_count: usize,
    pub error_rate_percent: f64,
    pub memory_rss_bytes: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct InspectorConfig {
    pub capacity: usize,

    pub ignore_paths: Vec<String>,
}

impl Default for InspectorConfig {
    fn default() -> Self {
        let mount = syathir_core::env_or("INSPECTOR_PATH", "/__syathir/inspector");
        let capacity = syathir_core::env_parse("INSPECTOR_CAPACITY", 250usize).unwrap_or(250);
        let ignore_paths = if let Ok(raw) = std::env::var("INSPECTOR_IGNORE_PATHS") {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            vec![
                mount,
                "/metrics".to_string(),
                "/healthz".to_string(),
                "/readyz".to_string(),
                "/favicon.ico".to_string(),
            ]
        };
        Self {
            capacity,
            ignore_paths,
        }
    }
}

impl InspectorConfig {
    pub fn from_env() -> Self {
        Self::default()
    }
}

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
    pub fn new(config: InspectorConfig) -> Self {
        Self {
            config,
            entries: RwLock::new(VecDeque::new()),
        }
    }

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

    pub async fn entries(&self) -> Vec<InspectorEntry> {
        let lock = self.entries.read().await;
        lock.iter().rev().cloned().collect()
    }

    pub async fn clear(&self) {
        let mut lock = self.entries.write().await;
        lock.clear();
    }

    pub async fn len(&self) -> usize {
        self.entries.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.entries.read().await.is_empty()
    }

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
            | "webhook-signature"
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

pub async fn inspector_middleware(
    State(inspector): State<Arc<Inspector>>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let path = req.uri().path();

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

    let mut headers = HashMap::new();
    for (k, v) in req.headers() {
        let key = k.as_str().to_lowercase();
        if is_sensitive_header(&key) {
            headers.insert(k.to_string(), "[REDACTED]".to_string());
        } else if let Ok(val) = v.to_str() {
            headers.insert(k.to_string(), val.to_string());
        }
    }

    let peer_ip = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());
    let default_proxies = syathir_core::default_trusted_proxies();
    let app_proxies = req
        .extensions()
        .get::<Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.server.trusted_proxies.as_slice());
    let trusted_proxies = app_proxies.unwrap_or(&default_proxies);
    let forwarded_joined = req
        .headers()
        .get_all("forwarded")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let xff_joined = req
        .headers()
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let x_real = req.headers().get("x-real-ip").and_then(|v| v.to_str().ok());
    let resolved_ip = syathir_core::extract_client_ip_from_headers(
        peer_ip,
        (!forwarded_joined.is_empty()).then_some(forwarded_joined.as_str()),
        (!xff_joined.is_empty()).then_some(xff_joined.as_str()),
        x_real,
        trusted_proxies,
        "",
    );
    let ip = (!resolved_ip.is_empty()).then_some(resolved_ip);

    let start = std::time::Instant::now();
    let response = next.run(req).await;
    let duration_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let status = response.status().as_u16();

    let memory_bytes = current_memory_rss();
    let correlation = syathir_core::current_request_correlation();
    let sql_queries = syathir_core::take_request_sql_trace();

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
        trace_id: correlation.trace_id,
        user_id: correlation.user_id,
        tenant_scope: correlation.tenant_scope,
        sql_queries,
    };

    static INSPECTOR_RECORD_SEM: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    let sem = INSPECTOR_RECORD_SEM.get_or_init(|| {
        let permits = syathir_core::env_parse("INSPECTOR_RECORD_CONCURRENCY", 64usize)
            .unwrap_or(64)
            .max(1);
        Arc::new(tokio::sync::Semaphore::new(permits))
    });
    if let Ok(permit) = sem.clone().try_acquire_owned() {
        let recorder = inspector.clone();
        tokio::spawn(async move {
            let _permit = permit;
            recorder.record(entry).await;
        });
    }

    response
}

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

pub async fn inspector_api_entries(
    State(inspector): State<Arc<Inspector>>,
    Query(query): Query<EntriesQuery>,
) -> impl IntoResponse {
    if syathir_core::is_production_like() {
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

pub async fn inspector_api_clear(State(inspector): State<Arc<Inspector>>) -> impl IntoResponse {
    if syathir_core::is_production_like() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Not Found" })),
        );
    }
    inspector.clear().await;
    (StatusCode::OK, Json(serde_json::json!({ "cleared": true })))
}

pub async fn inspector_dashboard() -> impl IntoResponse {
    let base = syathir_core::env_or("INSPECTOR_PATH", "/__syathir/inspector");
    inspector_dashboard_at(&base).await
}

pub async fn inspector_dashboard_at(base_path: &str) -> impl IntoResponse {
    if syathir_core::is_production_like() {
        return (StatusCode::NOT_FOUND, Html("Not Found")).into_response();
    }
    let clean_base = base_path.trim().trim_end_matches('/');
    let mount = if clean_base.is_empty() {
        "/__syathir/inspector".to_string()
    } else if clean_base.starts_with('/') {
        clean_base.to_string()
    } else {
        format!("/{clean_base}")
    };
    let html = include_str!("assets/inspector.html").replace("{{BASE_PATH}}", &mount);

    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        Html(html),
    )
        .into_response()
}

pub fn inspector_routes(inspector: Arc<Inspector>) -> Router {
    let base = syathir_core::env_or("INSPECTOR_PATH", "/__syathir/inspector");
    inspector_routes_at(inspector, &base)
}

pub fn inspector_routes_at(inspector: Arc<Inspector>, base_path: &str) -> Router {
    let clean_base = base_path.trim().trim_end_matches('/');
    let mount = if clean_base.is_empty() {
        "/__syathir/inspector".to_string()
    } else if clean_base.starts_with('/') {
        clean_base.to_string()
    } else {
        format!("/{clean_base}")
    };
    let entries_path = format!("{mount}/api/entries");
    let clear_path = format!("{mount}/api/clear");
    let dash_base = mount.clone();

    Router::new()
        .route(
            &mount,
            get(move || {
                let b = dash_base.clone();
                async move { inspector_dashboard_at(&b).await }
            }),
        )
        .route(&entries_path, get(inspector_api_entries))
        .route(&clear_path, delete(inspector_api_clear))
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
                    trace_id: None,
                    user_id: None,
                    tenant_scope: None,
                    sql_queries: Vec::new(),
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
                trace_id: None,
                user_id: None,
                tenant_scope: None,
                sql_queries: Vec::new(),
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
