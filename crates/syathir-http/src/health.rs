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

pub const HEALTH_JSON_MIME: &str = "application/health+json";

/// Variants representing `HealthStatus` in health.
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
    pub fn as_ietf_status(&self) -> &'static str {
        match self {
            Self::Up => "pass",
            Self::Down => "fail",
            Self::Degraded => "warn",
        }
    }
}

/// `ComponentHealth` type for health.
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

/// `HealthCheckRegistry` type for health.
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
    pub fn new() -> Self {
        Self {
            checks: Arc::new(RwLock::new(HashMap::new())),
            boot_time: Instant::now(),
        }
    }

    pub async fn register<F, Fut>(&self, name: impl Into<String>, check: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::result::Result<Option<Value>, String>> + Send + 'static,
    {
        let check_fn: CheckFn = Box::new(move || Box::pin(check()));
        let mut guard = self.checks.write().await;
        guard.insert(name.into(), Arc::new(check_fn));
    }

    pub async fn check_database(
        &self,
        name: impl Into<String>,
        db_ping: impl Fn() -> Pin<Box<dyn Future<Output = std::result::Result<(), String>> + Send>>
            + Send
            + Sync
            + 'static,
    ) {
        self.register(name, move || {
            let fut = db_ping();
            async move { fut.await.map(|_| None) }
        })
        .await;
    }

    pub async fn check_storage_directory(
        &self,
        name: impl Into<String>,
        dir_path: impl Into<std::path::PathBuf>,
    ) {
        let path = dir_path.into();
        self.register(name, move || {
            let p = path.clone();
            async move {
                if !tokio::fs::try_exists(&p).await.unwrap_or(false) {
                    return Err(format!(
                        "Storage directory '{}' does not exist",
                        p.display()
                    ));
                }
                match tokio::fs::metadata(&p).await {
                    Ok(m) if m.is_dir() => Ok(Some(serde_json::json!({
                        "path": p.display().to_string(),
                        "is_dir": true
                    }))),
                    Ok(_) => Err(format!("Storage path '{}' is not a directory", p.display())),
                    Err(e) => Err(format!(
                        "Storage directory '{}' inaccessible: {e}",
                        p.display()
                    )),
                }
            }
        })
        .await;
    }

    pub async fn check_redis_ping<F, Fut>(&self, name: impl Into<String>, ping_fn: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        self.register(name, move || {
            let fut = ping_fn();
            async move { fut.await.map(|_| None) }
        })
        .await;
    }

    pub async fn evaluate(&self) -> HealthReport {
        let checks_map = {
            let guard = self.checks.read().await;
            guard.clone()
        };

        let timeout_secs = syathir_core::env_parse("HEALTH_CHECK_TIMEOUT_SECS", 3u64)
            .unwrap_or(3)
            .max(1);
        let mut set = tokio::task::JoinSet::new();
        for (name, check_fn) in checks_map {
            set.spawn(async move {
                let start = Instant::now();
                let result =
                    tokio::time::timeout(Duration::from_secs(timeout_secs), check_fn()).await;
                (name, start.elapsed().as_millis() as u64, result)
            });
        }

        let mut components = HashMap::new();
        let mut all_healthy = true;

        while let Some(joined) = set.join_next().await {
            let Ok((name, latency_ms, result)) = joined else {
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
                    tracing::warn!(check = %name, error = %err_msg, "Health check failed");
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
                            message: Some(format!("Health check timed out after {timeout_secs}s")),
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
        .redact_for_env(syathir_core::is_production_like())
    }
}

/// Response or result type `HealthReport` for health.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthReport {
    pub status: HealthStatus,

    #[serde(default = "default_pass_status")]
    pub ietf_status: String,
    pub uptime_secs: u64,
    pub checks: HashMap<String, ComponentHealth>,
}

impl HealthReport {
    fn redact_for_env(mut self, production_like: bool) -> Self {
        if !production_like {
            return self;
        }
        for component in self.checks.values_mut() {
            if component.status == HealthStatus::Up {
                component.message = None;
            } else if component.message.is_some() {
                component.message = Some("Health check failed".to_string());
            }
            component.details = None;
        }
        self
    }
}

fn default_pass_status() -> String {
    "pass".to_string()
}

impl IntoResponse for HealthReport {
    fn into_response(self) -> Response {
        let report = self.redact_for_env(syathir_core::is_production_like());
        let status_code = if report.status == HealthStatus::Up {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };

        let body = serde_json::to_vec(&report).unwrap_or_default();
        Response::builder()
            .status(status_code)
            .header(
                header::CONTENT_TYPE,
                format!("{HEALTH_JSON_MIME}; charset=utf-8"),
            )
            .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate")
            .body(axum::body::Body::from(body))
            .unwrap_or_else(|_| (status_code, Json(json!(report))).into_response())
    }
}

pub async fn comprehensive_health_handler(
    State(registry): State<Arc<HealthCheckRegistry>>,
) -> impl IntoResponse {
    registry.evaluate().await
}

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

        assert!(
            start.elapsed() < Duration::from_millis(1000),
            "checks ran sequentially"
        );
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

        registry
            .check_storage_directory("storage", temp.path())
            .await;
        registry
            .check_redis_ping("redis", || async { Ok(()) })
            .await;

        let report = registry.evaluate().await;
        assert_eq!(report.status, HealthStatus::Up);
        assert_eq!(report.checks["storage"].status, HealthStatus::Up);
        assert_eq!(report.checks["redis"].status, HealthStatus::Up);
    }

    #[tokio::test]
    async fn test_kubernetes_probes() {
        use axum::extract::State;
        use axum::response::IntoResponse;

        let live_res = liveness_probe_handler().await.into_response();
        assert_eq!(live_res.status(), StatusCode::OK);

        let registry = Arc::new(HealthCheckRegistry::new());
        registry.register("db", || async { Ok(None) }).await;
        let ready_res = readiness_probe_handler(State(registry.clone()))
            .await
            .into_response();
        assert_eq!(ready_res.status(), StatusCode::OK);

        registry
            .register("failing_service", || async { Err("fail".to_string()) })
            .await;
        let ready_fail_res = readiness_probe_handler(State(registry))
            .await
            .into_response();
        assert_eq!(ready_fail_res.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn test_health_report_redacts_errors_and_paths_in_production_like() {
        let mut checks = HashMap::new();
        checks.insert(
            "db".to_string(),
            ComponentHealth {
                status: HealthStatus::Down,
                latency_ms: 12,
                message: Some(
                    "Connection refused to postgres://admin:pw@192.0.2.9:5432/app".into(),
                ),
                details: Some(json!({ "host": "192.0.2.9" })),
            },
        );
        checks.insert(
            "storage".to_string(),
            ComponentHealth {
                status: HealthStatus::Up,
                latency_ms: 2,
                message: Some("/var/lib/secret-uploads".into()),
                details: Some(json!({ "path": "/var/lib/secret-uploads", "is_dir": true })),
            },
        );
        let report = HealthReport {
            status: HealthStatus::Down,
            ietf_status: "fail".to_string(),
            uptime_secs: 42,
            checks,
        };

        let dev = report.clone().redact_for_env(false);
        assert!(dev.checks["db"]
            .message
            .as_deref()
            .unwrap()
            .contains("192.0.2.9"));
        assert!(dev.checks["storage"].details.is_some());

        let prod = report.redact_for_env(true);
        assert_eq!(
            prod.checks["db"].message.as_deref(),
            Some("Health check failed")
        );
        assert!(prod.checks["db"].details.is_none());
        assert!(prod.checks["storage"].message.is_none());
        assert!(prod.checks["storage"].details.is_none());
        let serialized = serde_json::to_string(&prod).unwrap();
        assert!(!serialized.contains("192.0.2.9"));
        assert!(!serialized.contains("/var/lib/secret-uploads"));
    }
}
