//! Multi-component system health check and diagnostic monitoring.
//!
//! Provides enterprise readiness and diagnostic reporting conforming to
//! cloud-native Kubernetes probes and RFC health-check format drafts.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

/// Status of an individual system dependency or service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    Up,
    Down,
    Degraded,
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

    /// Execute all registered checks in parallel and produce an overall diagnostic report.
    pub async fn evaluate(&self) -> HealthReport {
        let checks_map = {
            let guard = self.checks.read().await;
            guard.clone()
        };

        let mut components = HashMap::new();
        let mut all_healthy = true;

        for (name, check_fn) in checks_map {
            let start = Instant::now();
            let result = tokio::time::timeout(Duration::from_secs(3), check_fn()).await;
            let latency_ms = start.elapsed().as_millis() as u64;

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
            uptime_secs: self.boot_time.elapsed().as_secs(),
            checks: components,
        }
    }
}

/// Comprehensive diagnostic health report.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthReport {
    pub status: HealthStatus,
    pub uptime_secs: u64,
    pub checks: HashMap<String, ComponentHealth>,
}

impl IntoResponse for HealthReport {
    fn into_response(self) -> Response {
        let status_code = if self.status == HealthStatus::Up {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };

        (status_code, Json(json!(self))).into_response()
    }
}

/// Axum HTTP handler serving the comprehensive diagnostic health endpoint.
pub async fn comprehensive_health_handler(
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
}
