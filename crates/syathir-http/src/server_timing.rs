//! W3C Server-Timing header specification (`Server-Timing`).
//!
//! Complies with the W3C Recommendation: https://www.w3.org/TR/server-timing/
//! Enables browsers (Chrome DevTools, Firefox) and OpenTelemetry collectors to inspect
//! granular server-side execution performance breakdown visually in the Network tab.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

/// Standard W3C Server-Timing response header name.
pub const HEADER_SERVER_TIMING: &str = "server-timing";

/// Individual entry in the W3C Server-Timing header.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerTimingMetric {
    pub name: String,
    pub dur_ms: Option<f64>,
    pub desc: Option<String>,
}

impl ServerTimingMetric {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            dur_ms: None,
            desc: None,
        }
    }

    pub fn with_duration(mut self, dur_ms: f64) -> Self {
        self.dur_ms = Some(dur_ms);
        self
    }

    pub fn with_desc(mut self, desc: impl Into<String>) -> Self {
        self.desc = Some(desc.into());
        self
    }

    /// Render to W3C metric token string (e.g. `db;dur=12.4;desc="PostgreSQL Query"`).
    pub fn format_entry(&self) -> String {
        let mut out = self.name.clone();
        if let Some(dur) = self.dur_ms {
            out.push_str(&format!(";dur={:.2}", dur));
        }
        if let Some(ref desc) = self.desc {
            // Escape any quotes in description
            let clean = desc.replace('"', "\\\"");
            out.push_str(&format!(";desc=\"{}\"", clean));
        }
        out
    }
}

/// Request-scoped container collecting server timing metrics.
#[derive(Debug, Clone, Default)]
pub struct ServerTiming {
    entries: Arc<Mutex<Vec<ServerTimingMetric>>>,
}

impl ServerTiming {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a named duration metric in milliseconds with an optional description.
    pub fn record(&self, name: impl Into<String>, dur_ms: f64, desc: Option<&str>) {
        let mut metric = ServerTimingMetric::new(name).with_duration(dur_ms);
        if let Some(d) = desc {
            metric = metric.with_desc(d);
        }
        if let Ok(mut lock) = self.entries.lock() {
            lock.push(metric);
        }
    }

    /// Synchronously measure the duration of a closure and record it.
    pub fn time<T, F: FnOnce() -> T>(&self, name: &str, desc: Option<&str>, f: F) -> T {
        let start = Instant::now();
        let result = f();
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        self.record(name, elapsed, desc);
        result
    }

    /// Asynchronously measure the duration of a future and record it.
    pub async fn time_async<F, Fut, T>(&self, name: &str, desc: Option<&str>, f: F) -> T
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        let start = Instant::now();
        let result = f().await;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        self.record(name, elapsed, desc);
        result
    }

    /// Format all recorded metrics into a single comma-separated `Server-Timing` header value.
    pub fn to_header_value(&self) -> Option<String> {
        let lock = self.entries.lock().ok()?;
        if lock.is_empty() {
            None
        } else {
            Some(
                lock.iter()
                    .map(|m| m.format_entry())
                    .collect::<Vec<String>>()
                    .join(", "),
            )
        }
    }
}

/// Middleware that injects [`ServerTiming`] into request extensions, measures total
/// request time, and appends the standard W3C `Server-Timing` header to the response.
pub async fn server_timing_middleware(mut req: Request, next: Next) -> Response {
    let timing = ServerTiming::new();
    req.extensions_mut().insert(timing.clone());

    let start = Instant::now();
    let mut response = next.run(req).await;
    let total_ms = start.elapsed().as_secs_f64() * 1000.0;

    timing.record("total", total_ms, Some("Total Server Latency"));

    if let Some(header_str) = timing.to_header_value() {
        if let Ok(val) = axum::http::HeaderValue::from_str(&header_str) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static(HEADER_SERVER_TIMING),
                val,
            );
        }
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::middleware::from_fn;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[test]
    fn test_format_metric_entry() {
        let m = ServerTimingMetric::new("db")
            .with_duration(14.25)
            .with_desc("PostgreSQL Query");
        assert_eq!(m.format_entry(), "db;dur=14.25;desc=\"PostgreSQL Query\"");
    }

    #[tokio::test]
    async fn test_server_timing_middleware_in_response() {
        async fn handler(axum::Extension(timing): axum::Extension<ServerTiming>) -> impl IntoResponse {
            timing.record("db", 5.5, Some("SQL Fetch"));
            timing.record("auth", 1.2, None);
            "ok"
        }

        let app = Router::new()
            .route("/api/test", get(handler))
            .layer(from_fn(server_timing_middleware));

        let req = axum::http::Request::builder()
            .uri("/api/test")
            .body(Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), axum::http::StatusCode::OK);

        let timing_header = res
            .headers()
            .get(HEADER_SERVER_TIMING)
            .expect("Server-Timing header present")
            .to_str()
            .unwrap();

        assert!(timing_header.contains("db;dur=5.50;desc=\"SQL Fetch\""));
        assert!(timing_header.contains("auth;dur=1.20"));
        assert!(timing_header.contains("total;dur="));
    }
}
