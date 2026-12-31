use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

pub const HEADER_SERVER_TIMING: &str = "server-timing";

/// `ServerTimingMetric` type for server timing.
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

    pub fn format_entry(&self) -> String {
        let mut out = self.name.clone();
        if let Some(dur) = self.dur_ms.filter(|d| d.is_finite() && *d >= 0.0) {
            out.push_str(&format!(";dur={dur:.2}"));
        }
        if let Some(ref desc) = self.desc {
            let clean = desc.replace('\\', "\\\\").replace('"', "\\\"");
            out.push_str(&format!(";desc=\"{clean}\""));
        }
        out
    }
}

/// `ServerTiming` type for server timing.
#[derive(Debug, Clone, Default)]
pub struct ServerTiming {
    entries: Arc<Mutex<Vec<ServerTimingMetric>>>,
}

impl ServerTiming {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, name: impl Into<String>, dur_ms: f64, desc: Option<&str>) {
        let mut metric = ServerTimingMetric::new(name).with_duration(dur_ms);
        if let Some(d) = desc {
            metric = metric.with_desc(d);
        }
        if let Ok(mut lock) = self.entries.lock() {
            lock.push(metric);
        }
    }

    pub fn time<T, F: FnOnce() -> T>(&self, name: &str, desc: Option<&str>, f: F) -> T {
        let start = Instant::now();
        let result = f();
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        self.record(name, elapsed, desc);
        result
    }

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

    pub fn to_header_value(&self) -> Option<String> {
        let lock = self.entries.lock().ok()?;
        if lock.is_empty() {
            None
        } else {
            Some(
                lock.iter()
                    .map(ServerTimingMetric::format_entry)
                    .collect::<Vec<String>>()
                    .join(", "),
            )
        }
    }
}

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

        let escaped = ServerTimingMetric::new("io")
            .with_duration(f64::NAN)
            .with_desc("path \"a\"\\");
        assert_eq!(escaped.format_entry(), "io;desc=\"path \\\"a\\\"\\\\\"");

        let neg = ServerTimingMetric::new("neg").with_duration(-1.0);
        assert_eq!(neg.format_entry(), "neg");
    }

    #[tokio::test]
    async fn test_server_timing_middleware_in_response() {
        async fn handler(
            axum::Extension(timing): axum::Extension<ServerTiming>,
        ) -> impl IntoResponse {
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
