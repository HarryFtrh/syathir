//! Multi-component system health check and diagnostic monitoring.
//!
//! Readiness and diagnostic reporting conforming to
//! cloud-native Kubernetes probes and RFC health-check format drafts.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

/// Standard MIME media type for IETF Health Check response format (draft-inadarei-api-health-check).
pub const HEALTH_JSON_MIME: &str = "application/health+json";

/// Status of an individual system dependency or service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    #[serde(alias = "pass")]
    Up,
    #[serde(alias = "fail")]
    Down,
    #[serde(alias = "warn")]
    Degraded,
}

impl HealthStatus {
    /// Return the standardized IETF RFC draft status name ("pass", "fail", "warn").
    pub fn as_ietf_status(&self) -> &'static str {
        match self {
            Self::Up => "pass",
            Self::Down => "fail",
            Self::Degraded => "warn",
        }
    }
}

/// Detailed health check diagnostic result for a single component.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentHealth {
    pub status: HealthStatus,
    pub latency_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

type CheckFuture = Pin<Box<dyn Future<Output = std::result::Result<Option<Value>, String>> + Send>>;
type CheckFn = Box<dyn Fn() -> CheckFuture + Send + Sync>;

/// Central health check coordinator.
///
/// ```
/// # use syathir_http::{HealthCheckRegistry, HealthStatus};
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// let registry = HealthCheckRegistry::new();
/// registry.register("database", || async { Ok(None) }).await;
/// registry
///     .register("redis", || async { Err("connection refused".to_string()) })
///     .await;
///
/// let report = registry.evaluate().await;          // HTTP 503 when any check is Down
/// assert_eq!(report.status, HealthStatus::Down);
/// assert_eq!(report.checks["database"].status, HealthStatus::Up);
/// # }
/// ```
#[derive(Clone)]
pub struct HealthCheckRegistry {
    checks: Arc<RwLock<HashMap<String, Arc<CheckFn>>>>,
    boot_time: Instant,
}

impl Default for HealthCheckRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl HealthCheckRegistry {
    /// Create a new health check registry recording the current boot timestamp.
    pub fn new() -> Self {
        Self {
            checks: Arc::new(RwLock::new(HashMap::new())),
            boot_time: Instant::now(),
        }
    }

    /// Register a custom asynchronous health check callback.
    ///
    /// Return `Ok(Some(details_json))` or `Ok(None)` if healthy.
    /// Return `Err(error_msg)` if unhealthy/down.
    pub async fn register<F, Fut>(&self, name: impl Into<String>, check: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::result::Result<Option<Value>, String>> + Send + 'static,
    {
        let check_fn: CheckFn = Box::new(move || Box::pin(check()));
        let mut guard = self.checks.write().await;
        guard.insert(name.into(), Arc::new(check_fn));
    }

    /// Register a database connectivity check.
    pub async fn check_database(&self, name: impl Into<String>, db_ping: impl Fn() -> Pin<Box<dyn Future<Output = std::result::Result<(), String>> + Send>> + Send + Sync + 'static) {
        self.register(name, move || {
            let fut = db_ping();
            async move {
                fut.await.map(|_| None)
            }
        }).await;
    }

    /// Register a storage directory availability check.
    pub async fn check_storage_directory(&self, name: impl Into<String>, dir_path: impl Into<std::path::PathBuf>) {
        let path = dir_path.into();
        self.register(name, move || {
            let p = path.clone();
            async move {
                if !p.exists() {
                    return Err(format!("Storage directory '{}' does not exist", p.display()));
                }
                match tokio::fs::metadata(&p).await {
                    Ok(m) if m.is_dir() => Ok(Some(serde_json::json!({
                        "path": p.display().to_string(),
                        "is_dir": true
                    }))),
                    Ok(_) => Err(format!("Storage path '{}' is not a directory", p.display())),
                    Err(e) => Err(format!("Storage directory '{}' inaccessible: {e}", p.display())),
                }
            }
        }).await;
    }

    /// Register a Redis or key-value store ping check.
    pub async fn check_redis_ping<F, Fut>(&self, name: impl Into<String>, ping_fn: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        self.register(name, move || {
            let fut = ping_fn();
            async move {
                fut.await.map(|_| None)
            }
        }).await;
    }

    /// Execute all registered checks concurrently and produce an overall diagnostic report.
    ///
    /// Each check is bounded by a 3s timeout, so total latency is ~max(check), not sum(checks).
    pub async fn evaluate(&self) -> HealthReport {
        let checks_map = {
            let guard = self.checks.read().await;
            guard.clone()
        };

        let mut set = tokio::task::JoinSet::new();
        for (name, check_fn) in checks_map {
            set.spawn(async move {
                let start = Instant::now();
                let result = tokio::time::timeout(Duration::from_secs(3), check_fn()).await;
                (name, start.elapsed().as_millis() as u64, result)
            });
        }

        let mut components = HashMap::new();
        let mut all_healthy = true;

        while let Some(joined) = set.join_next().await {
            let Ok((name, latency_ms, result)) = joined else {
                // A panicking check must not take the whole probe down; it simply cannot be reported by name.
                all_healthy = false;
                continue;
            };

            match result {
                Ok(Ok(details)) => {
                    components.insert(
                        name,
                        ComponentHealth {
                            status: HealthStatus::Up,
                            latency_ms,
                            message: None,
                            details,
                        },
                    );
                }
                Ok(Err(err_msg)) => {
                    all_healthy = false;
                    components.insert(
                        name,
                        ComponentHealth {
                            status: HealthStatus::Down,
                            latency_ms,
                            message: Some(err_msg),
                            details: None,
                        },
                    );
                }
                Err(_) => {
                    all_healthy = false;
                    components.insert(
                        name,
                        ComponentHealth {
                            status: HealthStatus::Down,
                            latency_ms,
                            message: Some("Health check timed out after 3s".to_string()),
                            details: None,
                        },
                    );
                }
            }
        }

        let overall_status = if all_healthy {
            HealthStatus::Up
        } else {
            HealthStatus::Down
        };

        HealthReport {
            status: overall_status,
            ietf_status: overall_status.as_ietf_status().to_string(),
            uptime_secs: self.boot_time.elapsed().as_secs(),
            checks: components,
        }
    }
}

/// Comprehensive diagnostic health report.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthReport {
    pub status: HealthStatus,
    /// IETF draft RFC health check status string ("pass", "fail", "warn").
    #[serde(default = "default_pass_status")]
    pub ietf_status: String,
    pub uptime_secs: u64,
    pub checks: HashMap<String, ComponentHealth>,
}

fn default_pass_status() -> String {
    "pass".to_string()
}

impl IntoResponse for HealthReport {
    fn into_response(self) -> Response {
        let status_code = if self.status == HealthStatus::Up {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };

        let body = serde_json::to_vec(&self).unwrap_or_default();
        Response::builder()
            .status(status_code)
            .header(
                header::CONTENT_TYPE,
                format!("{HEALTH_JSON_MIME}; charset=utf-8"),
            )
            .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
            .body(axum::body::Body::from(body))
            .unwrap_or_else(|_| (status_code, Json(json!(self))).into_response())
    }
}

/// Axum HTTP handler serving the comprehensive diagnostic health endpoint.
pub async fn comprehensive_health_handler(
    State(registry): State<Arc<HealthCheckRegistry>>,
) -> impl IntoResponse {
    registry.evaluate().await
}

/// Kubernetes Liveness Probe handler (`/health/live`).
///
/// Verifies that the application process is running and responsive.
/// Does not evaluate external dependencies to avoid pod restart loops.
pub async fn liveness_probe_handler() -> impl IntoResponse {
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            format!("{HEALTH_JSON_MIME}; charset=utf-8"),
        )
        .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
        .body(axum::body::Body::from(
            json!({
                "status": "pass",
                "legacy_status": "up",
                "alive": true,
            })
            .to_string(),
        ))
        .unwrap_or_else(|_| {
            (
                StatusCode::OK,
                Json(json!({
                    "status": "pass",
                    "alive": true
                })),
            )
                .into_response()
        })
}

/// Kubernetes Readiness Probe handler (`/health/ready`).
///
/// Evaluates registered system dependencies via [`HealthCheckRegistry`].
/// Returns HTTP 200 OK if all dependencies are up, or HTTP 503 Service Unavailable if any fail.
pub async fn readiness_probe_handler(
    State(registry): State<Arc<HealthCheckRegistry>>,
) -> impl IntoResponse {
    registry.evaluate().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_health_registry_all_up() {
        let registry = HealthCheckRegistry::new();
        registry
            .register("cache", || async { Ok(Some(json!({ "items": 42 }))) })
            .await;
        registry.register("db", || async { Ok(None) }).await;

        let report = registry.evaluate().await;
        assert_eq!(report.status, HealthStatus::Up);
        assert_eq!(report.checks.len(), 2);
        assert_eq!(report.checks["cache"].status, HealthStatus::Up);
        assert_eq!(report.checks["db"].status, HealthStatus::Up);
    }

    #[tokio::test]
    async fn test_health_checks_run_concurrently() {
        let registry = HealthCheckRegistry::new();
        for name in ["a", "b", "c"] {
            registry
                .register(name, || async {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    Ok(None)
                })
                .await;
        }

        let start = Instant::now();
        let report = registry.evaluate().await;
        // Sequential execution would take >= 1200ms.
        assert!(start.elapsed() < Duration::from_millis(1000), "checks ran sequentially");
        assert_eq!(report.checks.len(), 3);
        assert_eq!(report.status, HealthStatus::Up);
    }

    #[tokio::test]
    async fn test_health_registry_with_failure() {
        let registry = HealthCheckRegistry::new();
        registry.register("db", || async { Ok(None) }).await;
        registry
            .register("redis", || async {
                Err("Connection refused to redis:6379".to_string())
            })
            .await;

        let report = registry.evaluate().await;
        assert_eq!(report.status, HealthStatus::Down);
        assert_eq!(report.checks["db"].status, HealthStatus::Up);
        assert_eq!(report.checks["redis"].status, HealthStatus::Down);
        assert_eq!(
            report.checks["redis"].message.as_deref(),
            Some("Connection refused to redis:6379")
        );
    }

    #[tokio::test]
    async fn test_health_storage_and_redis_helpers() {
        let registry = HealthCheckRegistry::new();
        let temp = tempfile::tempdir().unwrap();

        registry.check_storage_directory("storage", temp.path()).await;
        registry.check_redis_ping("redis", || async { Ok(()) }).await;

        let report = registry.evaluate().await;
        assert_eq!(report.status, HealthStatus::Up);
        assert_eq!(report.checks["storage"].status, HealthStatus::Up);
        assert_eq!(report.checks["redis"].status, HealthStatus::Up);
    }

    #[tokio::test]
    async fn test_kubernetes_probes() {
        use axum::extract::State;
        use axum::response::IntoResponse;

        // 1. Liveness returns 200 OK
        let live_res = liveness_probe_handler().await.into_response();
        assert_eq!(live_res.status(), StatusCode::OK);

        // 2. Readiness with registry
        let registry = Arc::new(HealthCheckRegistry::new());
        registry.register("db", || async { Ok(None) }).await;
        let ready_res = readiness_probe_handler(State(registry.clone())).await.into_response();
        assert_eq!(ready_res.status(), StatusCode::OK);

        // 3. Readiness failure returns 503
        registry.register("failing_service", || async { Err("fail".to_string()) }).await;
        let ready_fail_res = readiness_probe_handler(State(registry)).await.into_response();
        assert_eq!(ready_fail_res.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
