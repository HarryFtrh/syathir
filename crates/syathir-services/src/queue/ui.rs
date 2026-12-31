use crate::queue::{FailedJob, PoolSnapshot, Queue, QueueStats, SupervisorRegistry};
#[cfg(feature = "schedule")]
use crate::schedule::ScheduleStore;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::json;
use std::sync::Arc;

/// `ThroughputPoint` type for ui.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThroughputPoint {
    pub label: String,
    pub processed: u64,
    pub failed: u64,
}

/// `QueueDashboardState` type for ui.
#[derive(Clone)]
pub struct QueueDashboardState {
    pub queue: Arc<dyn Queue>,
    pub app_name: String,
    pub supervisor: Option<SupervisorRegistry>,
    pub history: Arc<std::sync::RwLock<Vec<ThroughputPoint>>>,
    #[cfg(feature = "schedule")]
    pub schedule_store: Option<Arc<dyn ScheduleStore>>,
    pub runs_limit: u64,
    pub dead_letters_limit: u64,
}

impl QueueDashboardState {
    pub fn new(queue: Arc<dyn Queue>, app_name: impl Into<String>) -> Self {
        Self {
            queue,
            app_name: app_name.into(),
            supervisor: None,
            history: Arc::new(std::sync::RwLock::new(Vec::new())),
            #[cfg(feature = "schedule")]
            schedule_store: None,
            runs_limit: 100,
            dead_letters_limit: 100,
        }
    }

    pub fn with_limits(mut self, runs_limit: u64, dead_letters_limit: u64) -> Self {
        self.runs_limit = runs_limit.max(1);
        self.dead_letters_limit = dead_letters_limit.max(1);
        self
    }

    #[cfg(feature = "schedule")]
    pub fn with_schedule_store(mut self, store: Arc<dyn ScheduleStore>) -> Self {
        self.schedule_store = Some(store);
        self
    }

    pub fn with_supervisor(mut self, registry: SupervisorRegistry) -> Self {
        self.supervisor = Some(registry);
        self
    }

    pub fn with_history(self, points: Vec<ThroughputPoint>) -> Self {
        *self
            .history
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = points;
        self
    }

    pub fn record_throughput(&self, point: ThroughputPoint) {
        let mut h = self
            .history
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if h.len() >= 48 {
            h.remove(0);
        }
        h.push(point);
    }
}

pub fn queue_dashboard_routes(state: QueueDashboardState) -> Router {
    let router = Router::new()
        .route("/dashboard", get(dashboard_html_handler))
        .route("/api/stats", get(api_stats_handler))
        .route("/api/pools", get(api_pools_handler))
        .route(
            "/api/failed",
            get(api_failed_list_handler).delete(api_failed_flush_handler),
        )
        .route("/api/retry/{id}", post(api_retry_handler));

    #[cfg(feature = "schedule")]
    let router = router
        .route("/api/schedule/runs", get(api_schedule_runs_handler))
        .route(
            "/api/schedule/failed",
            get(api_schedule_failed_list_handler).delete(api_schedule_failed_purge_handler),
        );

    router.with_state(state)
}

fn queue_ui_prod_guard(headers: &axum::http::HeaderMap) -> Option<Response> {
    let expected = std::env::var("QUEUE_DASHBOARD_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(expected_token) = expected else {
        if syathir_core::is_production_like() {
            return Some(
                (StatusCode::NOT_FOUND, Json(json!({ "error": "Not Found" }))).into_response(),
            );
        }
        return None;
    };

    let provided = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(syathir_core::proxy::extract_bearer_token)
        .unwrap_or("");
    if syathir_core::proxy::constant_time_eq_bytes(provided.as_bytes(), expected_token.as_bytes()) {
        None
    } else {
        Some(
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Unauthorized" })),
            )
                .into_response(),
        )
    }
}

fn queue_ui_mutation_guard(headers: &axum::http::HeaderMap) -> Option<Response> {
    if let Some(resp) = queue_ui_prod_guard(headers) {
        return Some(resp);
    }
    // If authenticated via a configured & verified Bearer token, browser CSRF does not apply.
    let token_configured = std::env::var("QUEUE_DASHBOARD_TOKEN")
        .ok()
        .is_some_and(|t| !t.trim().is_empty());
    let has_bearer = token_configured
        && headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(syathir_core::proxy::extract_bearer_token)
            .is_some();
    if has_bearer {
        return None;
    }
    // Non-browser API clients authenticated by app-level Bearer middleware (no cookies)
    // are not exposed to CSRF; allow them through regardless of Origin/Fetch Metadata.
    let bearer_without_cookie = !headers.contains_key(axum::http::header::COOKIE)
        && headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(syathir_core::proxy::extract_bearer_token)
            .is_some();
    if bearer_without_cookie {
        return None;
    }
    // Reject explicit cross-site Fetch Metadata headers on mutations.
    if let Some(sfs) = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        if !sfs.eq_ignore_ascii_case("same-origin") && !sfs.eq_ignore_ascii_case("none") {
            return Some(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "error": "Cross-site mutation rejected" })),
                )
                    .into_response(),
            );
        }
    }
    // Enforce same-origin check when Origin or Referer is present on mutating requests.
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty());
    let origin_or_referer = headers
        .get(axum::http::header::ORIGIN)
        .or_else(|| headers.get(axum::http::header::REFERER))
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    if let Some(raw_src) = origin_or_referer {
        let src_host = raw_src
            .split("://")
            .nth(1)
            .unwrap_or(raw_src)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("");
        if let Some(expected_host) = host {
            if !src_host.eq_ignore_ascii_case(expected_host) {
                return Some(
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({ "error": "Cross-origin mutation rejected" })),
                    )
                        .into_response(),
                );
            }
        } else {
            return Some(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "error": "Missing Host header on cross-origin check" })),
                )
                    .into_response(),
            );
        }
    } else if headers.contains_key(axum::http::header::COOKIE) {
        return Some(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Missing Origin/Referer on cookie-authenticated mutation" })),
            )
                .into_response(),
        );
    }
    None
}

fn safe_queue_err(e: impl std::fmt::Display) -> String {
    if syathir_core::is_production_like() {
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
    let mut failed = state.queue.list_failed().await.unwrap_or_default();
    let limit = usize::try_from(state.dead_letters_limit.max(1)).unwrap_or(usize::MAX);
    failed.truncate(limit);
    let pools = state
        .supervisor
        .as_ref()
        .map(SupervisorRegistry::snapshot)
        .unwrap_or_default();
    let history = state
        .history
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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

#[cfg(feature = "schedule")]
async fn api_schedule_runs_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    let Some(ref store) = state.schedule_store else {
        return Json(json!({ "status": "ok", "runs": [] })).into_response();
    };
    match store.list_runs(None, state.runs_limit).await {
        Ok(runs) => Json(json!({ "status": "ok", "runs": runs })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": safe_queue_err(e) })),
        )
            .into_response(),
    }
}

#[cfg(feature = "schedule")]
async fn api_schedule_failed_list_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_prod_guard(&headers) {
        return resp;
    }
    let Some(ref store) = state.schedule_store else {
        return Json(json!({ "status": "ok", "failed_tasks": [] })).into_response();
    };
    match store.list_dead_letters(state.dead_letters_limit).await {
        Ok(failed) => Json(json!({ "status": "ok", "failed_tasks": failed })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": safe_queue_err(e) })),
        )
            .into_response(),
    }
}

#[cfg(feature = "schedule")]
async fn api_schedule_failed_purge_handler(
    headers: axum::http::HeaderMap,
    State(state): State<QueueDashboardState>,
) -> Response {
    if let Some(resp) = queue_ui_mutation_guard(&headers) {
        return resp;
    }
    let Some(ref store) = state.schedule_store else {
        return Json(json!({ "status": "ok", "purged": 0 })).into_response();
    };
    match store.purge_dead_letters(None).await {
        Ok(purged) => Json(json!({ "status": "ok", "purged": purged })).into_response(),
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
        Ok(mut failed) => {
            let total = failed.len();
            let limit = usize::try_from(state.dead_letters_limit.max(1)).unwrap_or(usize::MAX);
            failed.truncate(limit);
            Json(json!({
                "status": "ok",
                "failed_jobs": failed,
                "total": total,
                "limit": limit,
            }))
            .into_response()
        }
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
    if let Some(resp) = queue_ui_mutation_guard(&headers) {
        return resp;
    }
    match state.queue.clear_failed().await {
        Ok(_) => {
            Json(json!({ "status": "ok", "message": "Dead-letter queue flushed successfully" }))
                .into_response()
        }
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
    if let Some(resp) = queue_ui_mutation_guard(&headers) {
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
            "<div class=\"bg-slate-900 border border-slate-800 rounded-xl overflow-hidden mb-8\"><div class=\"px-6 py-4 border-b border-slate-800\"><h2 class=\"text-sm font-semibold text-white\">Worker Pools</h2></div><table class=\"w-full text-left text-xs text-slate-300\"><thead class=\"bg-slate-950/60 text-slate-400 uppercase\"><tr><th class=\"px-6 py-3\">Pool</th><th class=\"px-6 py-3\">Concurrency</th><th class=\"px-6 py-3\">State</th><th class=\"px-6 py-3\">Restarts</th></tr></thead><tbody>{rows}</tbody></table></div>"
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
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        for f in failed_jobs {
            let job_id = html_escape(&f.metadata.job_id);
            let job_name = html_escape(&f.job_name);
            let queue = html_escape(&f.metadata.queue);
            let attempts = f.attempts;
            let error = html_escape(&f.error);
            let failed_at = f.metadata.failed_at_ms.map_or_else(
                || "N/A".to_string(),
                |ts| {
                    let secs = now_ms.saturating_sub(ts) / 1000;
                    format!("{secs}s ago")
                },
            );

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
        r#"<!doctype html>
<html lang="en" class="h-full bg-slate-950 text-slate-100">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{app_name} — Queue Monitor</title>
  <style>
    *,*::before,*::after{{box-sizing:border-box}}
    html,body{{margin:0;min-height:100%;background:#020617;color:#f1f5f9;font-family:system-ui,-apple-system,sans-serif;-webkit-font-smoothing:antialiased}}
    header{{border-bottom:1px solid #1e293b;background:rgba(15,23,42,.8);backdrop-filter:blur(8px);position:sticky;top:0;z-index:10;padding:1rem 1.5rem;display:flex;align-items:center;justify-content:space-between}}
    main{{flex:1;max-width:80rem;width:100%;margin:0 auto;padding:1.5rem;display:flex;flex-direction:column;gap:1.5rem}}
    .flex{{display:flex}}.items-center{{align-items:center}}.justify-between{{justify-content:space-between}}.space-x-3>*+*{{margin-left:.75rem}}.space-x-4>*+*{{margin-left:1rem}}.space-x-2>*+*{{margin-left:.5rem}}
    .grid{{display:grid;gap:1.5rem}}.grid-cols-1{{grid-template-columns:1fr}}
    @media(min-width:768px){{.md\:grid-cols-3{{grid-template-columns:repeat(3,minmax(0,1fr))}}}}
    .bg-slate-900\/80,.bg-slate-900{{background:rgba(15,23,42,.85)}}.bg-slate-950\/50,.bg-slate-950\/60{{background:rgba(2,6,23,.55)}}
    .border{{border-width:1px;border-style:solid}}.border-b{{border-bottom:1px solid #1e293b}}.border-slate-800{{border-color:#1e293b}}
    .rounded-xl{{border-radius:.75rem}}.rounded-lg{{border-radius:.5rem}}.rounded-md{{border-radius:.375rem}}.rounded-full{{border-radius:9999px}}
    .p-5{{padding:1.25rem}}.p-6{{padding:1.5rem}}.px-6{{padding-left:1.5rem;padding-right:1.5rem}}.py-3{{padding-top:.75rem;padding-bottom:.75rem}}.py-4{{padding-top:1rem;padding-bottom:1rem}}.py-8{{padding-top:2rem;padding-bottom:2rem}}.px-3{{padding-left:.75rem;padding-right:.75rem}}.py-1{{padding-top:.25rem;padding-bottom:.25rem}}.py-1\.5{{padding-top:.375rem;padding-bottom:.375rem}}.px-2{{padding-left:.5rem;padding-right:.5rem}}.py-0\.5{{padding-top:.125rem;padding-bottom:.125rem}}.px-2\.5{{padding-left:.625rem;padding-right:.625rem}}
    .mt-1{{margin-top:.25rem}}.mt-2{{margin-top:.5rem}}.mb-8{{margin-bottom:2rem}}.h-8{{height:2rem}}.w-8{{width:2rem}}.w-full,.min-w-full{{width:100%}}.max-w-xs{{max-width:20rem}}
    .overflow-hidden{{overflow:hidden}}.overflow-x-auto{{overflow-x:auto}}.text-left{{text-align:left}}.text-right{{text-align:right}}.text-center{{text-align:center}}
    .font-bold{{font-weight:700}}.font-black{{font-weight:900}}.font-semibold{{font-weight:600}}.font-medium{{font-weight:500}}.font-mono{{font-family:ui-monospace,SFMono-Regular,monospace}}.uppercase{{text-transform:uppercase}}.truncate{{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}}
    .text-xs{{font-size:.75rem;line-height:1rem}}.text-sm{{font-size:.875rem;line-height:1.25rem}}.text-lg{{font-size:1.125rem;line-height:1.75rem}}.text-3xl{{font-size:1.875rem;line-height:2.25rem}}
    .text-slate-100,.text-white{{color:#f1f5f9}}.text-slate-200{{color:#e2e8f0}}.text-slate-300{{color:#cbd5e1}}.text-slate-400{{color:#94a3b8}}.text-slate-500{{color:#64748b}}
    .text-indigo-400,.text-indigo-300{{color:#818cf8}}.text-rose-400,.text-rose-300{{color:#fb7185}}.text-amber-400{{color:#fbbf24}}.text-emerald-400{{color:#34d399}}
    .bg-slate-800{{background:#1e293b}}.bg-emerald-950{{background:#022c22}}.border-emerald-800{{border-color:#065f46}}.bg-rose-950\/40{{background:rgba(76,5,25,.4)}}.border-rose-800\/80{{border-color:rgba(159,18,57,.8)}}.bg-indigo-600{{background:#4f46e5}}
    .bg-gradient-to-tr{{background:linear-gradient(to top right,#f43f5e,#4f46e5)}}
    button{{cursor:pointer;border:none;background:transparent}}table{{border-collapse:collapse}}
  </style>
</head>
<body class="min-h-full flex flex-col antialiased">
  <header class="border-b border-slate-800 bg-slate-900/60 backdrop-blur sticky top-0 z-10 px-6 py-4 flex items-center justify-between">
    <div class="flex items-center space-x-3">
      <div class="h-8 w-8 rounded-lg bg-gradient-to-tr from-rose-500 to-indigo-600 flex items-center justify-center font-black text-white text-sm shadow-lg shadow-rose-500/20">
        Q
      </div>
      <div>
        <h1 class="font-bold text-slate-100 tracking-tight text-lg">{app_name} Queue Monitor</h1>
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
</html>"#,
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
    syathir_core::escape_html(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::MemoryQueue;
    use axum::body::to_bytes;
    use axum::http::Request;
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
        assert!(!body_str.contains("https://cdn.tailwindcss.com"));
        assert!(body_str.contains("TestApp Queue Monitor"));
        assert!(body_str.contains("TestApp — Queue Monitor"));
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
