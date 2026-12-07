//! Syathir Queue Monitor: Queue Monitoring Dashboard and Dead-Letter Queue Inspector.
//!
//! Provides a real-time web dashboard for inspecting queue throughput,
//! in-flight jobs, and managing/retrying failed jobs from the Dead-Letter Queue.

use std::sync::Arc;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;
use crate::queue::{FailedJob, PoolSnapshot, Queue, QueueStats, SupervisorRegistry};

/// Single time-bucket throughput sample for the Queue Monitor sparkline chart.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThroughputPoint {
    pub label: String,
    pub processed: u64,
    pub failed: u64,
}

/// Shared state for the queue dashboard routes.
#[derive(Clone)]
pub struct QueueDashboardState {
    pub queue: Arc<dyn Queue>,
    pub app_name: String,
    pub supervisor: Option<SupervisorRegistry>,
    pub history: Arc<std::sync::RwLock<Vec<ThroughputPoint>>>,
}

impl QueueDashboardState {
    pub fn new(queue: Arc<dyn Queue>, app_name: impl Into<String>) -> Self {
        Self {
            queue,
            app_name: app_name.into(),
            supervisor: None,
            history: Arc::new(std::sync::RwLock::new(Vec::new())),
        }
    }

    /// Attach a [`SupervisorRegistry`] so the dashboard & `/api/stats` display per-pool status.
    pub fn with_supervisor(mut self, registry: SupervisorRegistry) -> Self {
        self.supervisor = Some(registry);
        self
    }

    /// Seed initial historical throughput points for the inline SVG sparkline.
    pub fn with_history(self, points: Vec<ThroughputPoint>) -> Self {
        *self.history.write().unwrap_or_else(|e| e.into_inner()) = points;
        self
    }

    /// Append a new throughput sample (retaining the latest 48 buckets).
    pub fn record_throughput(&self, point: ThroughputPoint) {
        let mut h = self.history.write().unwrap_or_else(|e| e.into_inner());
        if h.len() >= 48 {
            h.remove(0);
        }
        h.push(point);
    }
}

/// Create an Axum router mounted with the complete Queue Monitor Queue Dashboard and APIs.
pub fn queue_dashboard_routes(state: QueueDashboardState) -> Router {
    Router::new()
        .route("/dashboard", get(dashboard_html_handler))
        .route("/api/stats", get(api_stats_handler))
        .route("/api/pools", get(api_pools_handler))
        .route("/api/failed", get(api_failed_list_handler).delete(api_failed_flush_handler))
        .route("/api/retry/{id}", post(api_retry_handler))
        .with_state(state)
}

fn queue_ui_prod_guard(headers: &axum::http::HeaderMap) -> Option<Response> {
    if !syathir_core::is_production() {
        return None;
    }
    // In production, require explicit `QUEUE_DASHBOARD_TOKEN` bearer auth (fail-closed 404 if unset).
    let expected = std::env::var("QUEUE_DASHBOARD_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(expected_token) = expected else {
        return Some((StatusCode::NOT_FOUND, Json(json!({ "error": "Not Found" }))).into_response());
    };
    let provided = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .map(str::trim)
        .unwrap_or("");
    let ok = provided.len() == expected_token.len()
        && provided
            .as_bytes()
            .iter()
            .zip(expected_token.as_bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if ok {
        None
    } else {
        Some(
            (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Unauthorized" }))).into_response(),
        )
    }
}

fn safe_queue_err(e: impl std::fmt::Display) -> String {
    if syathir_core::is_production() {
        tracing::error!(error = %e, "Queue dashboard internal error");
        "Internal server error".to_string()
    } else {
        e.to_string()
    }
}

async fn api_pools_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    let pools = state
        .supervisor
        .as_ref()
        .map(SupervisorRegistry::snapshot)
        .unwrap_or_default();
    Json(json!({ "status": "ok", "pools": pools })).into_response()
}

async fn dashboard_html_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    let stats = state.queue.stats().await.unwrap_or_default();
    let failed = state.queue.list_failed().await.unwrap_or_default();
    let pools = state
        .supervisor
        .as_ref()
        .map(SupervisorRegistry::snapshot)
        .unwrap_or_default();
    let history = state
        .history
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let html = render_queue_dashboard_html_full(&state.app_name, &stats, &failed, &pools, &history);
    Html(html).into_response()
}

async fn api_stats_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    let pools = state
        .supervisor
        .as_ref()
        .map(SupervisorRegistry::snapshot)
        .unwrap_or_default();
    let history = state
        .history
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match state.queue.stats().await {
        Ok(stats) => Json(json!({
            "status": "ok",
            "pending": stats.pending,
            "in_flight": stats.in_flight,
            "failed": stats.failed,
            "pools": pools,
            "history": history,
        }))
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": safe_queue_err(e) })),
        )
            .into_response(),
    }
}

async fn api_failed_list_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    match state.queue.list_failed().await {
        Ok(failed) => Json(json!({ "status": "ok", "failed_jobs": failed })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": safe_queue_err(e) })),
        )
            .into_response(),
    }
}

async fn api_failed_flush_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    match state.queue.clear_failed().await {
        Ok(_) => Json(json!({ "status": "ok", "message": "Dead-letter queue flushed successfully" }))
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": safe_queue_err(e) })),
        )
            .into_response(),
    }
}

async fn api_retry_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
    Path(job_id): Path<String>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    match state.queue.retry_failed(&job_id).await {
        Ok(true) => Json(json!({
            "status": "ok",
            "job_id": job_id,
            "message": "Job re-enqueued successfully"
        }))
        .into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Job not found in dead-letter queue" })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": safe_queue_err(e) })),
        )
            .into_response(),
    }
}

/// Render modern self-contained HTML for Syathir QueueMonitor Queue Dashboard.
pub fn render_queue_dashboard_html(
    app_name: &str,
    stats: &QueueStats,
    failed_jobs: &[FailedJob],
) -> String {
    render_queue_dashboard_html_with_pools(app_name, stats, failed_jobs, &[])
}

/// Render a zero-dependency inline SVG sparkline of processed vs failed job throughput.
pub fn render_throughput_sparkline_svg(points: &[ThroughputPoint]) -> String {
    if points.is_empty() {
        return String::new();
    }
    let width = 600.0_f64;
    let height = 96.0_f64;
    let max_val = points
        .iter()
        .map(|p| p.processed.max(p.failed))
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    let step = if points.len() > 1 {
        width / (points.len() - 1) as f64
    } else {
        width
    };
    let mut proc_pts = Vec::with_capacity(points.len());
    let mut fail_pts = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        let x = i as f64 * step;
        let y_proc = height - ((p.processed as f64 / max_val) * (height - 12.0)) - 6.0;
        let y_fail = height - ((p.failed as f64 / max_val) * (height - 12.0)) - 6.0;
        proc_pts.push(format!("{x:.1},{y_proc:.1}"));
        fail_pts.push(format!("{x:.1},{y_fail:.1}"));
    }
    format!(
        "<div class=\"bg-slate-900 border border-slate-800 rounded-xl p-6 mb-8\">\
         <div class=\"flex items-center justify-between mb-3\">\
         <h2 class=\"text-sm font-semibold text-white\">Throughput History</h2>\
         <span class=\"text-xs text-slate-400\">Processed (indigo) · Failed (rose)</span>\
         </div>\
         <svg viewBox=\"0 0 600 96\" class=\"w-full h-24\" preserveAspectRatio=\"none\">\
         <polyline fill=\"none\" stroke=\"#818cf8\" stroke-width=\"2.5\" points=\"{}\"/>\
         <polyline fill=\"none\" stroke=\"#fb7185\" stroke-width=\"2\" points=\"{}\"/>\
         </svg></div>",
        proc_pts.join(" "),
        fail_pts.join(" ")
    )
}

/// Render Queue Monitor HTML including live per-pool [`WorkerSupervisor`] statuses.
pub fn render_queue_dashboard_html_with_pools(
    app_name: &str,
    stats: &QueueStats,
    failed_jobs: &[FailedJob],
    pools: &[PoolSnapshot],
) -> String {
    render_queue_dashboard_html_full(app_name, stats, failed_jobs, pools, &[])
}

/// Render Queue Monitor HTML with pools and historical throughput sparkline.
pub fn render_queue_dashboard_html_full(
    app_name: &str,
    stats: &QueueStats,
    failed_jobs: &[FailedJob],
    pools: &[PoolSnapshot],
    history: &[ThroughputPoint],
) -> String {
    let sparkline_section = render_throughput_sparkline_svg(history);
    let pool_section = if pools.is_empty() {
        String::new()
    } else {
        let mut rows = String::new();
        for p in pools {
            rows.push_str(&format!(
                "<tr class=\"border-b border-slate-800\"><td class=\"px-6 py-3 font-mono text-indigo-300\">{}</td><td class=\"px-6 py-3\">{}</td><td class=\"px-6 py-3\">{}</td><td class=\"px-6 py-3\">{}</td></tr>",
                html_escape(&p.name),
                p.concurrency,
                html_escape(&p.state),
                p.restarts
            ));
        }
        format!(
            "<div class=\"bg-slate-900 border border-slate-800 rounded-xl overflow-hidden mb-8\"><div class=\"px-6 py-4 border-b border-slate-800\"><h2 class=\"text-sm font-semibold text-white\">Worker Pools</h2></div><table class=\"w-full text-left text-xs text-slate-300\"><thead class=\"bg-slate-950/60 text-slate-400 uppercase\"><tr><th class=\"px-6 py-3\">Pool</th><th class=\"px-6 py-3\">Concurrency</th><th class=\"px-6 py-3\">State</th><th class=\"px-6 py-3\">Restarts</th></tr></thead><tbody>{}</tbody></table></div>",
            rows
        )
    };
    let mut table_rows = String::new();
    if failed_jobs.is_empty() {
        table_rows.push_str(
            r#"<tr>
                <td colspan="6" class="px-6 py-8 text-center text-sm text-slate-500">
                    No failed jobs in the Dead-Letter Queue. All systems running cleanly.
                </td>
            </tr>"#,
        );
    } else {
        for f in failed_jobs {
            let job_id = html_escape(&f.metadata.job_id);
            let job_name = html_escape(&f.job_name);
            let queue = html_escape(&f.metadata.queue);
            let attempts = f.attempts;
            let error = html_escape(&f.error);
            let failed_at = f
                .metadata
                .failed_at_ms
                .map(|ts| {
                    let secs = ts / 1000;
                    format!("{secs}s ago")
                })
                .unwrap_or_else(|| "N/A".to_string());

            table_rows.push_str(&format!(
                r#"<tr id="row-{job_id}" class="border-b border-slate-800 hover:bg-slate-900/40 transition-colors">
                    <td class="px-6 py-4 font-mono text-xs text-rose-400">{job_id}</td>
                    <td class="px-6 py-4 font-medium text-slate-200">{job_name}</td>
                    <td class="px-6 py-4 text-xs text-slate-400"><span class="px-2 py-0.5 rounded bg-slate-800">{queue}</span></td>
                    <td class="px-6 py-4 text-xs text-amber-400 font-semibold">{attempts} attempts</td>
                    <td class="px-6 py-4 text-xs text-rose-300 font-mono truncate max-w-xs" title="{error}">{error}</td>
                    <td class="px-6 py-4 text-xs text-slate-400">{failed_at}</td>
                    <td class="px-6 py-4 text-right space-x-2">
                        <button data-job-id="{job_id}" onclick="retryJob(this.dataset.jobId)" class="px-3 py-1 rounded-md bg-indigo-600 hover:bg-indigo-500 text-white text-xs font-medium shadow transition-colors">
                            Retry
                        </button>
                    </td>
                </tr>"#
            ));
        }
    }

    format!(
        r##"<!doctype html>
<html lang="en" class="h-full bg-slate-950 text-slate-100">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{app_name} — Syathir Queue Monitor</title>
  <script src="https://cdn.tailwindcss.com"></script>
</head>
<body class="min-h-full flex flex-col antialiased">
  <header class="border-b border-slate-800 bg-slate-900/60 backdrop-blur sticky top-0 z-10 px-6 py-4 flex items-center justify-between">
    <div class="flex items-center space-x-3">
      <div class="h-8 w-8 rounded-lg bg-gradient-to-tr from-rose-500 to-indigo-600 flex items-center justify-center font-black text-white text-sm shadow-lg shadow-rose-500/20">
        Q
      </div>
      <div>
        <h1 class="font-bold text-slate-100 tracking-tight text-lg">Syathir Queue Monitor</h1>
        <p class="text-xs text-slate-400">Background Worker &amp; DLQ Runtime</p>
      </div>
    </div>
    <div class="flex items-center space-x-4">
      <span class="inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium bg-emerald-950 text-emerald-400 border border-emerald-800">
        ● Active Daemon
      </span>
      <button onclick="flushAll()" class="px-3 py-1.5 rounded-lg border border-rose-800/80 bg-rose-950/40 text-rose-300 hover:bg-rose-900/50 text-xs font-semibold transition-colors">
        Flush DLQ
      </button>
    </div>
  </header>

  <main class="flex-1 max-w-7xl w-full mx-auto p-6 space-y-6">
    <!-- Stat Grid -->
    <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
      <div class="bg-slate-900/80 border border-slate-800 rounded-xl p-5 shadow-lg">
        <div class="text-xs font-semibold uppercase tracking-wider text-slate-400">Pending Jobs</div>
        <div class="mt-2 text-3xl font-black text-slate-100 tracking-tight" id="stat-pending">{pending}</div>
        <p class="mt-1 text-xs text-slate-500">Awaiting worker lease</p>
      </div>
      <div class="bg-slate-900/80 border border-slate-800 rounded-xl p-5 shadow-lg">
        <div class="text-xs font-semibold uppercase tracking-wider text-slate-400">Jobs In Flight</div>
        <div class="mt-2 text-3xl font-black text-indigo-400 tracking-tight" id="stat-inflight">{in_flight}</div>
        <p class="mt-1 text-xs text-slate-500">Currently executing across worker threads</p>
      </div>
      <div class="bg-slate-900/80 border border-slate-800 rounded-xl p-5 shadow-lg">
        <div class="text-xs font-semibold uppercase tracking-wider text-slate-400">Failed (DLQ)</div>
        <div class="mt-2 text-3xl font-black text-rose-400 tracking-tight" id="stat-failed">{failed}</div>
        <p class="mt-1 text-xs text-slate-500">Permanently failed after max retries</p>
      </div>
    </div>

    <!-- Failed Jobs Section -->
    <div class="bg-slate-900/80 border border-slate-800 rounded-xl shadow-lg overflow-hidden">
      <div class="px-6 py-4 border-b border-slate-800 flex items-center justify-between">
        <div>
          <h2 class="font-bold text-slate-100">Dead-Letter Queue (DLQ)</h2>
          <p class="text-xs text-slate-400">Inspect payload and replay failed background tasks</p>
        </div>
        <button onclick="location.reload()" class="text-xs text-slate-400 hover:text-slate-200">
          ↻ Refresh
        </button>
      </div>
      <div class="overflow-x-auto">
        <table class="min-w-full text-left text-sm text-slate-300">
          <thead class="bg-slate-950/50 text-xs uppercase text-slate-400 border-b border-slate-800">
            <tr>
              <th class="px-6 py-3">Job ID</th>
              <th class="px-6 py-3">Job Class</th>
              <th class="px-6 py-3">Queue</th>
              <th class="px-6 py-3">Attempts</th>
              <th class="px-6 py-3">Error</th>
              <th class="px-6 py-3">Failed At</th>
              <th class="px-6 py-3 text-right">Actions</th>
            </tr>
          </thead>
          <tbody id="failed-jobs-tbody">
            {table_rows}
          </tbody>
        </table>
      </div>
    </div>
    {pool_section}
    {sparkline_section}
  </main>

  <script>
    async function retryJob(id) {{
      try {{
        const res = await fetch('./api/retry/' + encodeURIComponent(id), {{ method: 'POST' }});
        if (res.ok) {{
          const row = document.getElementById('row-' + id);
          if (row) row.remove();
          alert('Job ' + id + ' re-enqueued successfully.');
        }} else {{
          alert('Failed to retry job.');
        }}
      }} catch (e) {{
        alert('Network error.');
      }}
    }}

    async function flushAll() {{
      if (!confirm('Are you sure you want to flush all failed jobs?')) return;
      try {{
        const res = await fetch('./api/failed', {{ method: 'DELETE' }});
        if (res.ok) {{
          location.reload();
        }}
      }} catch (e) {{
        alert('Network error.');
      }}
    }}
  </script>
</body>
</html>"##,
        app_name = html_escape(app_name),
        pending = stats.pending,
        in_flight = stats.in_flight,
        failed = stats.failed,
        table_rows = table_rows,
        pool_section = pool_section,
        sparkline_section = sparkline_section
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::Request;
    use crate::queue::MemoryQueue;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_queue_dashboard_html_rendering_and_routes() {
        let queue = Arc::new(MemoryQueue::new());
        let state = QueueDashboardState::new(queue.clone(), "TestApp");
        let app = queue_dashboard_routes(state);

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/dashboard")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(res.status(), StatusCode::OK);
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body_str = String::from_utf8(body.to_vec()).unwrap();
        assert!(body_str.contains("Syathir Queue Monitor"));
        assert!(body_str.contains("TestApp — Syathir Queue Monitor"));
        assert!(body_str.contains("Pending Jobs"));

        let stats_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/stats")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stats_res.status(), StatusCode::OK);
    }
}
