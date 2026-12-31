use std::net::SocketAddr;
use std::time::Duration;

use syathir_core::scope::IsolationScopes;
use syathir_core::{BackgroundTasks, Result, SyathirError};
use tonic::metadata::MetadataMap;
use tonic::transport::Server;

pub use tonic;

/// Production-hardened configuration for Syathir's opt-in gRPC transport (`tonic`).
#[derive(Debug, Clone)]
pub struct GrpcServerConfig {
    pub concurrency_limit_per_connection: usize,
    pub timeout: Duration,
    pub tcp_nodelay: bool,
    pub tcp_keepalive: Option<Duration>,
    pub http2_keepalive_interval: Option<Duration>,
    pub http2_keepalive_timeout: Option<Duration>,
    pub drain_timeout: Duration,
}

impl Default for GrpcServerConfig {
    fn default() -> Self {
        Self {
            concurrency_limit_per_connection: 256,
            timeout: Duration::from_secs(30),
            tcp_nodelay: true,
            tcp_keepalive: Some(Duration::from_secs(60)),
            http2_keepalive_interval: Some(Duration::from_secs(30)),
            http2_keepalive_timeout: Some(Duration::from_secs(10)),
            drain_timeout: Duration::from_secs(15),
        }
    }
}

impl GrpcServerConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn concurrency_limit_per_connection(mut self, limit: usize) -> Self {
        self.concurrency_limit_per_connection = limit.clamp(1, 4_096);
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.clamp(Duration::from_secs(1), Duration::from_secs(600));
        self
    }

    pub fn drain_timeout(mut self, timeout: Duration) -> Self {
        self.drain_timeout = timeout.clamp(Duration::from_secs(1), Duration::from_secs(300));
        self
    }

    /// Creates a pre-hardened [`tonic::transport::Server`] with bounded concurrency per
    /// connection, request timeout, `TCP_NODELAY`, and HTTP/2 keepalive probes.
    pub fn server_builder(&self) -> Server {
        let mut srv = Server::builder()
            .concurrency_limit_per_connection(self.concurrency_limit_per_connection.clamp(1, 4_096))
            .timeout(
                self.timeout
                    .clamp(Duration::from_secs(1), Duration::from_secs(600)),
            )
            .tcp_nodelay(self.tcp_nodelay)
            .tcp_keepalive(self.tcp_keepalive);
        if let Some(iv) = self.http2_keepalive_interval {
            srv = srv.http2_keepalive_interval(Some(iv));
        }
        if let Some(to) = self.http2_keepalive_timeout {
            srv = srv.http2_keepalive_timeout(Some(to));
        }
        srv
    }
}

/// Extracts and validates a W3C `traceparent` header from incoming gRPC metadata.
/// Rejects oversized (> 256 bytes) or control-character values.
pub fn extract_grpc_traceparent(meta: &MetadataMap) -> Option<String> {
    let raw = meta.get("traceparent")?.to_str().ok()?.trim();
    if raw.is_empty() || raw.len() > 256 || raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    Some(raw.to_string())
}

/// Extracts validated tenant/branch [`IsolationScopes`] from gRPC metadata headers
/// (e.g. `&[("x-tenant-id", "tenant"), ("x-branch-id", "branch")]`).
/// Rejects empty, whitespace-only, oversized (> 128 bytes), or control-character values.
pub fn extract_grpc_scopes(
    meta: &MetadataMap,
    header_to_scope: &[(&str, &str)],
) -> IsolationScopes {
    let mut scopes = IsolationScopes::new();
    for &(header_name, scope_name) in header_to_scope {
        let Some(val) = meta
            .get(header_name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        else {
            continue;
        };
        if val.is_empty() || val.len() > 128 || val.bytes().any(|b| b < 0x20 || b == 0x7f) {
            continue;
        }
        scopes.0.push((scope_name.to_string(), val.to_string()));
    }
    scopes
}

/// Runs a [`tonic::transport::server::Router`] on `addr` with graceful `SIGINT`/`SIGTERM`
/// shutdown and automatically drains Syathir [`BackgroundTasks`] before returning.
pub async fn serve_grpc_with_tasks(
    router: tonic::transport::server::Router,
    addr: SocketAddr,
    tasks: BackgroundTasks,
    drain_timeout: Duration,
) -> Result<()> {
    let shutdown = async {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let terminate = async {
            if let Ok(mut stream) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                stream.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();
        tokio::select! {
            _ = ctrl_c => {},
            _ = terminate => {},
        }
    };

    tracing::info!("Syathir gRPC server listening on http://{addr}");
    let serve_res = router
        .serve_with_shutdown(addr, shutdown)
        .await
        .map_err(|e| SyathirError::Internal(format!("gRPC server error: {e}")));

    if !tasks.cancel_and_drain(drain_timeout).await {
        tracing::warn!(
            "Syathir gRPC background tasks drain timed out after {:?}",
            drain_timeout
        );
    }
    serve_res
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::metadata::MetadataValue;

    #[test]
    fn grpc_config_clamps_unsafe_bounds_and_builds_server() {
        let cfg = GrpcServerConfig::new()
            .concurrency_limit_per_connection(0)
            .timeout(Duration::from_millis(1))
            .drain_timeout(Duration::from_secs(9999));
        assert_eq!(cfg.concurrency_limit_per_connection, 1);
        assert_eq!(cfg.timeout, Duration::from_secs(1));
        assert_eq!(cfg.drain_timeout, Duration::from_secs(300));
        let _srv = cfg.server_builder();
    }

    #[test]
    fn grpc_metadata_extractors_validate_traceparent_and_scopes() {
        let mut meta = MetadataMap::new();
        meta.insert(
            "traceparent",
            MetadataValue::from_static("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
        );
        meta.insert("x-tenant-id", MetadataValue::from_static("tenant-42"));
        meta.insert("x-branch-id", MetadataValue::from_static("   "));

        let tp = extract_grpc_traceparent(&meta).unwrap();
        assert!(tp.starts_with("00-4bf92f3577b34da6"));

        let scopes = extract_grpc_scopes(
            &meta,
            &[("x-tenant-id", "tenant"), ("x-branch-id", "branch")],
        );
        assert_eq!(scopes.get("tenant"), Some("tenant-42"));
        assert_eq!(scopes.get("branch"), None);
    }
}
