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
) -> Json<EntriesResponse> {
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
}

/// Clears all entries from the Inspector recorder.
pub async fn inspector_api_clear(State(inspector): State<Arc<Inspector>>) -> impl IntoResponse {
    inspector.clear().await;
    (StatusCode::OK, Json(serde_json::json!({ "cleared": true })))
}

/// Serves the standalone, zero-dependency dark-mode Inspector HTML dashboard.
pub async fn inspector_dashboard() -> impl IntoResponse {
    let html = r##"<!DOCTYPE html>
<html lang="en" class="dark">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>Syathir Inspector — Profiler & DevTools</title>
  <style>
    :root {
      --bg: #090d16;
      --card: #111827;
      --border: #1f2937;
      --text: #f3f4f6;
      --text-muted: #9ca3af;
      --accent: #f43f5e;
      --accent-hover: #e11d48;
      --badge-get: #0284c7;
      --badge-post: #059669;
      --badge-put: #d97706;
      --badge-delete: #dc2626;
      --badge-patch: #7c3aed;
    }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    body {
      background-color: var(--bg);
      color: var(--text);
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
      font-size: 14px;
      line-height: 1.5;
    }
    header {
      background: var(--card);
      border-bottom: 1px solid var(--border);
      padding: 1rem 1.5rem;
      display: flex;
      justify-content: space-between;
      align-items: center;
    }
    .brand {
      display: flex;
      align-items: center;
      gap: 0.75rem;
    }
    .logo {
      width: 32px;
      height: 32px;
      background: linear-gradient(135deg, #f43f5e, #fb923c);
      border-radius: 8px;
      display: flex;
      align-items: center;
      justify-content: center;
      font-weight: 900;
      font-size: 16px;
      color: white;
    }
    .title {
      font-weight: 700;
      font-size: 1.1rem;
      letter-spacing: -0.02em;
    }
    .badge {
      font-size: 10px;
      font-weight: 700;
      text-transform: uppercase;
      padding: 2px 8px;
      border-radius: 9999px;
      letter-spacing: 0.05em;
    }
    .badge-dev {
      background: rgba(244, 63, 94, 0.15);
      color: #fda4af;
      border: 1px solid rgba(244, 63, 94, 0.3);
    }
    .actions {
      display: flex;
      gap: 0.75rem;
      align-items: center;
    }
    button {
      cursor: pointer;
      font-weight: 500;
      border-radius: 6px;
      padding: 0.45rem 0.85rem;
      font-size: 13px;
      transition: all 0.15s ease;
      border: 1px solid var(--border);
      background: #1f2937;
      color: var(--text);
    }
    button:hover { background: #374151; }
    button.btn-accent {
      background: var(--accent);
      border-color: var(--accent);
      color: white;
    }
    button.btn-accent:hover { background: var(--accent-hover); }
    main {
      max-width: 1380px;
      margin: 0 auto;
      padding: 1.5rem;
      display: flex;
      flex-direction: column;
      gap: 1.5rem;
    }
    .stats-grid {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
      gap: 1rem;
    }
    .stat-card {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 1.1rem 1.25rem;
    }
    .stat-label {
      font-size: 12px;
      color: var(--text-muted);
      text-transform: uppercase;
      letter-spacing: 0.05em;
      font-weight: 600;
    }
    .stat-value {
      font-size: 24px;
      font-weight: 800;
      margin-top: 0.35rem;
    }
    .controls {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 1rem 1.25rem;
      display: flex;
      flex-wrap: wrap;
      gap: 1rem;
      align-items: center;
      justify-content: space-between;
    }
    .filters {
      display: flex;
      flex-wrap: wrap;
      gap: 0.75rem;
      align-items: center;
    }
    input[type="text"], select {
      background: #0d131f;
      border: 1px solid var(--border);
      color: var(--text);
      padding: 0.45rem 0.75rem;
      border-radius: 6px;
      font-size: 13px;
      outline: none;
    }
    input[type="text"]:focus, select:focus {
      border-color: var(--accent);
    }
    table {
      width: 100%;
      border-collapse: separate;
      border-spacing: 0;
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 12px;
      overflow: hidden;
    }
    th {
      background: #141c2e;
      color: var(--text-muted);
      font-weight: 600;
      font-size: 12px;
      text-transform: uppercase;
      letter-spacing: 0.05em;
      text-align: left;
      padding: 0.75rem 1rem;
      border-bottom: 1px solid var(--border);
    }
    td {
      padding: 0.75rem 1rem;
      border-bottom: 1px solid #1a2333;
      font-size: 13px;
    }
    tr:last-child td { border-bottom: none; }
    tr:hover td { background: rgba(255, 255, 255, 0.02); }
    .method {
      display: inline-block;
      padding: 2px 7px;
      border-radius: 4px;
      font-weight: 700;
      font-size: 11px;
      font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    }
    .method-get { background: rgba(2, 132, 199, 0.2); color: #38bdf8; }
    .method-post { background: rgba(5, 150, 105, 0.2); color: #34d399; }
    .method-put { background: rgba(217, 119, 6, 0.2); color: #fbbf24; }
    .method-delete { background: rgba(220, 38, 38, 0.2); color: #f87171; }
    .method-patch { background: rgba(124, 58, 237, 0.2); color: #c084fc; }
    .status-badge {
      display: inline-block;
      padding: 2px 7px;
      border-radius: 4px;
      font-weight: 700;
      font-size: 11px;
      font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    }
    .status-2xx { background: rgba(16, 185, 129, 0.15); color: #10b981; }
    .status-3xx { background: rgba(59, 130, 246, 0.15); color: #60a5fa; }
    .status-4xx { background: rgba(245, 158, 11, 0.15); color: #f59e0b; }
    .status-5xx { background: rgba(239, 68, 68, 0.15); color: #ef4444; }
    .duration-fast { color: #34d399; }
    .duration-medium { color: #fbbf24; }
    .duration-slow { color: #f87171; font-weight: 700; }
    .uri-cell {
      font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      color: #e2e8f0;
      word-break: break-all;
    }
    /* Detail modal */
    .modal-overlay {
      position: fixed;
      inset: 0;
      background: rgba(0, 0, 0, 0.7);
      backdrop-filter: blur(4px);
      display: none;
      align-items: center;
      justify-content: center;
      padding: 1rem;
      z-index: 50;
    }
    .modal {
      background: #111827;
      border: 1px solid var(--border);
      border-radius: 14px;
      max-width: 750px;
      width: 100%;
      max-height: 85vh;
      overflow-y: auto;
      padding: 1.5rem;
      box-shadow: 0 25px 50px -12px rgba(0, 0, 0, 0.5);
    }
    pre {
      background: #090d16;
      border: 1px solid #1f2937;
      padding: 0.75rem;
      border-radius: 8px;
      font-size: 12px;
      overflow-x: auto;
      color: #cbd5e1;
      margin-top: 0.5rem;
    }
  </style>
</head>
<body>
  <header>
    <div class="brand">
      <div class="logo">S</div>
      <div>
        <div style="display:flex; align-items:center; gap:0.5rem;">
          <span class="title">Syathir Inspector</span>
          <span class="badge badge-dev">v1.0 Profiler</span>
        </div>
        <p style="font-size: 11px; color: var(--text-muted);">Real-Time Monolith Introspection Engine</p>
      </div>
    </div>
    <div class="actions">
      <button id="refresh-btn" onclick="fetchEntries()">Refresh</button>
      <button id="live-btn" class="btn-accent" onclick="toggleLive()">Live: ON (2s)</button>
      <button onclick="clearEntries()">Clear All</button>
    </div>
  </header>

  <main>
    <div class="stats-grid">
      <div class="stat-card">
        <div class="stat-label">Total Requests</div>
        <div class="stat-value" id="kpi-total">0</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">Avg Latency</div>
        <div class="stat-value" id="kpi-avg">0 ms</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">P95 Latency</div>
        <div class="stat-value" id="kpi-p95">0 ms</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">Error Rate</div>
        <div class="stat-value" id="kpi-errors">0%</div>
      </div>
      <div class="stat-card">
        <div class="stat-label">Memory RSS</div>
        <div class="stat-value" id="kpi-memory">-</div>
      </div>
    </div>

    <div class="controls">
      <div class="filters">
        <input type="text" id="search-input" placeholder="Search URI / method..." oninput="fetchEntries()">
        <select id="method-select" onchange="fetchEntries()">
          <option value="">All Methods</option>
          <option value="GET">GET</option>
          <option value="POST">POST</option>
          <option value="PUT">PUT</option>
          <option value="DELETE">DELETE</option>
          <option value="PATCH">PATCH</option>
        </select>
        <select id="status-select" onchange="fetchEntries()">
          <option value="">All Statuses</option>
          <option value="200">200 OK</option>
          <option value="400">400 Bad Request</option>
          <option value="401">401 Unauthorized</option>
          <option value="404">404 Not Found</option>
          <option value="500">500 Server Error</option>
        </select>
      </div>
      <div style="font-size:12px; color:var(--text-muted);" id="count-label">
        Showing 0 requests
      </div>
    </div>

    <table>
      <thead>
        <tr>
          <th>Method</th>
          <th>Status</th>
          <th>URI</th>
          <th>Duration</th>
          <th>Time</th>
          <th>Action</th>
        </tr>
      </thead>
      <tbody id="entries-body">
        <tr>
          <td colspan="6" style="text-align:center; color:var(--text-muted); padding: 2rem;">
            No requests recorded yet. Hit your application endpoints to see live traces.
          </td>
        </tr>
      </tbody>
    </table>
  </main>

  <div class="modal-overlay" id="modal-overlay" onclick="closeModal(event)">
    <div class="modal" id="modal-content">
      <div style="display:flex; justify-content:space-between; align-items:center; margin-bottom:1rem;">
        <h3 id="modal-title" style="font-size:1.1rem; font-weight:700;">Request Details</h3>
        <button onclick="document.getElementById('modal-overlay').style.display='none'">Close</button>
      </div>
      <div id="modal-body"></div>
    </div>
  </div>

  <script>
    let liveInterval = null;
    let entriesData = [];

    function formatBytes(bytes) {
      if (!bytes || bytes === 0) return '-';
      const mb = (bytes / (1024 * 1024)).toFixed(1);
      return mb + ' MB';
    }

    async function fetchEntries() {
      const search = document.getElementById('search-input').value;
      const method = document.getElementById('method-select').value;
      const status = document.getElementById('status-select').value;

      let url = '/__syathir/inspector/api/entries?';
      if (search) url += `search=${encodeURIComponent(search)}&`;
      if (method) url += `method=${encodeURIComponent(method)}&`;
      if (status) url += `status=${encodeURIComponent(status)}&`;

      try {
        const res = await fetch(url);
        if (!res.ok) return;
        const data = await res.json();
        entriesData = data.entries;

        // Update KPIs
        document.getElementById('kpi-total').textContent = data.summary.total_requests;
        document.getElementById('kpi-avg').textContent = data.summary.avg_duration_ms + ' ms';
        document.getElementById('kpi-p95').textContent = data.summary.p95_duration_ms + ' ms';
        document.getElementById('kpi-errors').textContent = data.summary.error_rate_percent + '%';
        document.getElementById('kpi-memory').textContent = formatBytes(data.summary.memory_rss_bytes);
        document.getElementById('count-label').textContent = `Showing ${data.entries.length} of ${data.summary.total_requests} requests`;

        renderTable(data.entries);
      } catch (e) {
        console.error("Failed to load inspector entries:", e);
      }
    }

    function renderTable(entries) {
      const tbody = document.getElementById('entries-body');
      if (!entries || entries.length === 0) {
        tbody.innerHTML = `<tr><td colspan="6" style="text-align:center; color:var(--text-muted); padding:2rem;">No matching requests found.</td></tr>`;
        return;
      }

      tbody.innerHTML = entries.map((e, idx) => {
        const methodClass = 'method-' + String(e.method || '').toLowerCase().replace(/[^a-z]/g, '');
        let statusClass = 'status-2xx';
        if (e.status >= 300 && e.status < 400) statusClass = 'status-3xx';
        else if (e.status >= 400 && e.status < 500) statusClass = 'status-4xx';
        else if (e.status >= 500) statusClass = 'status-5xx';

        let durationClass = 'duration-fast';
        if (e.duration_ms > 200) durationClass = 'duration-slow';
        else if (e.duration_ms > 50) durationClass = 'duration-medium';

        const timeStr = new Date(e.timestamp).toLocaleTimeString();

        return `<tr>
          <td><span class="method ${methodClass}">${escapeHtml(e.method)}</span></td>
          <td><span class="status-badge ${statusClass}">${escapeHtml(String(e.status))}</span></td>
          <td class="uri-cell">${escapeHtml(e.uri)}</td>
          <td><span class="${durationClass}">${escapeHtml(String(e.duration_ms))} ms</span></td>
          <td style="color:var(--text-muted);">${escapeHtml(timeStr)}</td>
          <td><button onclick="showDetails(${idx})">Inspect</button></td>
        </tr>`;
      }).join('');
    }

    function escapeHtml(str) {
      return String(str || '').replace(/[&<>"']/g, m => ({
        '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#039;'
      }[m]));
    }

    function showDetails(idx) {
      const e = entriesData[idx];
      if (!e) return;
      document.getElementById('modal-title').textContent = `${e.method} ${e.uri} (${e.status})`;
      document.getElementById('modal-body').innerHTML = `
        <div style="display:grid; grid-template-columns: 1fr 1fr; gap:0.5rem; margin-bottom:1rem; font-size:12px;">
          <div><strong style="color:var(--text-muted)">Request ID:</strong> <span style="font-family:monospace">${escapeHtml(e.id)}</span></div>
          <div><strong style="color:var(--text-muted)">Timestamp:</strong> ${escapeHtml(e.timestamp)}</div>
          <div><strong style="color:var(--text-muted)">Client IP:</strong> ${escapeHtml(e.ip || 'Unknown')}</div>
          <div><strong style="color:var(--text-muted)">Duration:</strong> ${escapeHtml(String(e.duration_ms))} ms</div>
        </div>
        <h4 style="font-size:12px; text-transform:uppercase; color:var(--text-muted); margin-top:1rem;">Request Headers</h4>
        <pre>${escapeHtml(JSON.stringify(e.headers, null, 2))}</pre>
      `;
      document.getElementById('modal-overlay').style.display = 'flex';
    }

    function closeModal(evt) {
      if (evt.target.id === 'modal-overlay') {
        document.getElementById('modal-overlay').style.display = 'none';
      }
    }

    async function clearEntries() {
      if (!confirm("Clear all recorded request logs?")) return;
      await fetch('/__syathir/inspector/api/clear', { method: 'DELETE' });
      fetchEntries();
    }

    function toggleLive() {
      const btn = document.getElementById('live-btn');
      if (liveInterval) {
        clearInterval(liveInterval);
        liveInterval = null;
        btn.textContent = 'Live: OFF';
        btn.classList.remove('btn-accent');
      } else {
        liveInterval = setInterval(fetchEntries, 2000);
        btn.textContent = 'Live: ON (2s)';
        btn.classList.add('btn-accent');
      }
    }

    // Auto-start live polling
    toggleLive();
    fetchEntries();
  </script>
</body>
</html>"##;

    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], Html(html))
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
