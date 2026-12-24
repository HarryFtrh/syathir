use std::collections::BTreeSet;

use crate::commands::runtime::to_pascal;

use super::contract::{resolve_rpc_message_names, ExtractedContract};

fn render_http_rpc_stubs(slug: &str, contract: &ExtractedContract) -> (String, String) {
    if contract.methods.is_empty() {
        return (String::new(), String::new());
    }
    let env_token_key = format!("{}_SERVICE_AUTH_TOKEN", slug.to_ascii_uppercase());
    let mut handlers = format!(
        r#"
/// Validates service-to-service bearer auth in constant time for HTTP RPC routes.
/// Configure `{env_token_key}` (or `SERVICE_AUTH_TOKEN`) with a high-entropy secret.
fn verify_http_rpc_bearer(
    headers: &syathir::http::HeaderMap,
) -> std::result::Result<(), syathir::http::StatusCode> {{
    let expected_token = std::env::var("{env_token_key}")
        .or_else(|_| std::env::var("SERVICE_AUTH_TOKEN"))
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or(syathir::http::StatusCode::UNAUTHORIZED)?;
    let provided_token = headers
        .get(syathir::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(syathir::core::proxy::extract_bearer_token)
        .ok_or(syathir::http::StatusCode::UNAUTHORIZED)?;
    if !syathir::core::proxy::constant_time_eq_bytes(
        provided_token.as_bytes(),
        expected_token.trim().as_bytes(),
    ) {{
        return Err(syathir::http::StatusCode::UNAUTHORIZED);
    }}
    Ok(())
}}
"#
    );
    let mut routes = String::new();
    for m in &contract.methods {
        let mname = &m.name;
        handlers.push_str(&format!(
            r#"
async fn rpc_{mname}(
    headers: syathir::http::HeaderMap,
    syathir::http::Json(_payload): syathir::http::Json<serde_json::Value>,
) -> (syathir::http::StatusCode, syathir::http::Json<serde_json::Value>) {{
    if let Err(status) = verify_http_rpc_bearer(&headers) {{
        return (
            status,
            syathir::http::Json(serde_json::json!({{ "error": "unauthorized" }})),
        );
    }}
    (
        syathir::http::StatusCode::NOT_IMPLEMENTED,
        syathir::http::Json(serde_json::json!({{
            "error": "Wire `crate::module::api::{mname}` handler here"
        }})),
    )
}}
"#
        ));
        routes.push_str(&format!(
            "\n        .post(\"/{slug}/rpc/{mname}\", rpc_{mname})"
        ));
    }
    (handlers, routes)
}

pub(super) fn render_http_main_rs(
    slug: &str,
    type_name: &str,
    contract: &ExtractedContract,
) -> String {
    let (http_rpc_handlers, http_rpc_routes) = render_http_rpc_stubs(slug, contract);
    format!(
        r#"//! `{slug}` as a standalone HTTP microservice (extracted from the modular monolith).

mod module;

use syathir::prelude::*;
{http_rpc_handlers}
/// Graceful shutdown signal for `SIGINT` (`Ctrl+C`) and `SIGTERM`.
#[allow(dead_code)]
async fn shutdown_signal() {{
    let ctrl_c = async {{
        let _ = tokio::signal::ctrl_c().await;
    }};
    #[cfg(unix)]
    let terminate = async {{
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {{
            sig.recv().await;
        }}
    }};
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {{
        _ = ctrl_c => {{}}
        _ = terminate => {{}}
    }}
}}

#[tokio::main]
async fn main() -> Result<()> {{
    App::boot()
        .await?
        .module(&module::{type_name}){http_rpc_routes}
        .serve()
        .await
}}
"#
    )
}

pub(super) fn render_grpc_main_rs(
    slug: &str,
    pascal: &str,
    type_name: &str,
    contract: &ExtractedContract,
) -> String {
    let env_grpc_token_key = format!("{}_GRPC_AUTH_TOKEN", slug.to_ascii_uppercase());
    let (http_rpc_handlers, http_rpc_routes) = render_http_rpc_stubs(slug, contract);
    let mut defined_structs: BTreeSet<String> = BTreeSet::new();
    for s in &contract.structs {
        defined_structs.insert(s.name.clone());
    }

    let extra_rpc_impls: String = contract
        .methods
        .iter()
        .map(|m| {
            let (req_name, rep_name, _, _) = resolve_rpc_message_names(m, &defined_structs);
            let mname = &m.name;
            format!(
                r#"
    async fn {mname}(
        &self,
        request: GrpcRequest<pb::{req_name}>,
    ) -> std::result::Result<GrpcResponse<pb::{rep_name}>, Status> {{
        let ctx = extract_context(request.metadata());
        let _span = tracing::info_span!(
            "grpc.{slug}.{mname}",
            tenant_id = ctx.tenant_id.as_deref().unwrap_or(""),
            request_id = ctx.request_id.as_deref().unwrap_or(""),
            traceparent = ctx.traceparent.as_deref().unwrap_or(""),
            has_auth = ctx.authorization.is_some(),
        )
        .entered();
        let _payload = request.into_inner();
        Err(Status::unimplemented(
            "Wire `crate::module::api::{mname}` handler here",
        ))
    }}
"#
            )
        })
        .collect();

    format!(
        r#"//! `{slug}` as a standalone HTTP + gRPC microservice (extracted from the modular monolith).

mod module;

use std::net::SocketAddr;
use syathir::prelude::*;
use tonic::metadata::MetadataMap;
use tonic::{{transport::Server, Request as GrpcRequest, Response as GrpcResponse, Status}};

pub mod pb {{
    tonic::include_proto!("syathir.{slug}.v1");
}}

use pb::{{
    {slug}_service_server::{{{pascal}Service, {pascal}ServiceServer}},
    HealthReply, HealthRequest,
}};

/// Propagated cross-service request metadata extracted from incoming gRPC headers.
#[derive(Clone, Debug, Default)]
pub struct PropagatedContext {{
    pub authorization: Option<String>,
    pub tenant_id: Option<String>,
    pub request_id: Option<String>,
    pub traceparent: Option<String>,
}}

pub fn extract_context(metadata: &MetadataMap) -> PropagatedContext {{
    let header = |key: &str| -> Option<String> {{
        metadata
            .get(key)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
    }};
    PropagatedContext {{
        authorization: header("authorization"),
        tenant_id: header("x-tenant-id"),
        request_id: header("x-request-id"),
        traceparent: header("traceparent"),
    }}
}}

/// Validates service-to-service bearer authentication in constant time and propagates
/// cross-service request metadata.
///
/// Configure `{env_grpc_token_key}` (or `GRPC_AUTH_TOKEN`) with a high-entropy shared secret.
/// Requests without a matching `authorization: Bearer <token>` header are rejected (fail-closed).
///
/// For production deployments beyond localhost, enable TLS / mTLS on `tonic::transport::Server`
/// via `Server::builder().tls_config(ServerTlsConfig::new().identity(...).client_ca_root(...))`
/// so peer certificates are verified in addition to bearer tokens.
#[allow(clippy::result_large_err)]
fn context_propagation_interceptor(
    mut req: GrpcRequest<()>,
) -> std::result::Result<GrpcRequest<()>, Status> {{
    let ctx = extract_context(req.metadata());
    let expected_token = std::env::var("{env_grpc_token_key}")
        .or_else(|_| std::env::var("GRPC_AUTH_TOKEN"))
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| Status::unauthenticated("gRPC auth token is not configured"))?;
    let provided_token = ctx
        .authorization
        .as_deref()
        .and_then(syathir::core::proxy::extract_bearer_token)
        .ok_or_else(|| Status::unauthenticated("missing or invalid bearer token"))?;
    if !syathir::core::proxy::constant_time_eq_bytes(
        provided_token.as_bytes(),
        expected_token.trim().as_bytes(),
    ) {{
        return Err(Status::unauthenticated("invalid bearer token"));
    }}
    tracing::debug!(
        service = "{slug}",
        tenant_id = ctx.tenant_id.as_deref().unwrap_or(""),
        request_id = ctx.request_id.as_deref().unwrap_or(""),
        traceparent = ctx.traceparent.as_deref().unwrap_or(""),
        has_auth = ctx.authorization.is_some(),
        "Propagated incoming gRPC metadata"
    );
    req.extensions_mut().insert(ctx);
    Ok(req)
}}
{http_rpc_handlers}

#[derive(Default)]
pub struct {pascal}GrpcServer;

#[tonic::async_trait]
impl {pascal}Service for {pascal}GrpcServer {{
    async fn health_check(
        &self,
        request: GrpcRequest<HealthRequest>,
    ) -> std::result::Result<GrpcResponse<HealthReply>, Status> {{
        let ctx = extract_context(request.metadata());
        let _span = tracing::info_span!(
            "grpc.{slug}.health_check",
            tenant_id = ctx.tenant_id.as_deref().unwrap_or(""),
            request_id = ctx.request_id.as_deref().unwrap_or(""),
            traceparent = ctx.traceparent.as_deref().unwrap_or(""),
        )
        .entered();
        Ok(GrpcResponse::new(HealthReply {{
            service: "{slug}".to_string(),
            ok: true,
        }}))
    }}{extra_rpc_impls}
}}

async fn shutdown_signal() {{
    let ctrl_c = async {{
        let _ = tokio::signal::ctrl_c().await;
    }};
    #[cfg(unix)]
    let terminate = async {{
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {{
            sig.recv().await;
        }}
    }};
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {{
        _ = ctrl_c => {{}}
        _ = terminate => {{}}
    }}
}}

#[tokio::main]
async fn main() -> Result<()> {{
    let grpc_host = std::env::var("GRPC_HOST")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let grpc_port: u16 = std::env::var("GRPC_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50051);
    let grpc_addr: SocketAddr = format!("{{grpc_host}}:{{grpc_port}}")
        .parse()
        .or_else(|_| format!("[{{grpc_host}}]:{{grpc_port}}").parse())
        .map_err(|e| SyathirError::Config(format!("invalid GRPC_HOST/GRPC_PORT: {{e}}")))?;

    let grpc_fut = async move {{
        tracing::info!(%grpc_addr, service = "{slug}", "Starting gRPC server");
        let service =
            {pascal}ServiceServer::with_interceptor({pascal}GrpcServer, context_propagation_interceptor);
        // For deployments beyond localhost, configure mTLS via:
        //   .tls_config(tonic::transport::ServerTlsConfig::new().identity(...).client_ca_root(...))
        Server::builder()
            .add_service(service)
            .serve_with_shutdown(grpc_addr, shutdown_signal())
            .await
            .map_err(|e| SyathirError::Internal(format!("gRPC server error: {{e}}")))
    }};

    let http_fut = async move {{
        App::boot()
            .await?
            .module(&module::{type_name}){http_rpc_routes}
            .serve()
            .await
    }};

    tokio::try_join!(http_fut, grpc_fut)?;
    Ok(())
}}
"#
    )
}

pub(super) fn render_http_client_rs(
    slug: &str,
    pascal: &str,
    contract: &ExtractedContract,
) -> String {
    let env_url_key = format!("{}_SERVICE_URL", slug.to_ascii_uppercase());

    let rpc_methods: String = contract
        .methods
        .iter()
        .map(|m| {
            let mname = &m.name;
            format!(
                r#"
    /// Remote HTTP RPC proxy for `{slug}::api::{mname}`.
    pub async fn {mname}(
        &self,
        payload: &serde_json::Value,
        ctx: &CallContext,
    ) -> Result<serde_json::Value> {{
        let url = format!("{{}}/{slug}/rpc/{mname}", self.base_url);
        let req = self.apply_context(self.http.post(&url).json(payload), ctx);
        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} HTTP `{mname}` failed: {{e}}")))?;
        if !resp.is_success() {{
            return Err(SyathirError::Internal(format!(
                "{slug} HTTP `{mname}` returned status {{}}",
                resp.status()
            )));
        }}
        resp.json_body()
            .map_err(|e| SyathirError::Internal(format!("{slug} HTTP `{mname}` decode failed: {{e}}")))
    }}
"#
            )
        })
        .collect();

    format!(
        r#"//! Remote HTTP client facade for the extracted `{slug}` microservice.
//! Configure `{env_url_key}` (e.g. `http://127.0.0.1:8100`).

use std::time::Duration;
use syathir::core::{{current_trace_headers, env_or, Result, SyathirError}};
use syathir::http::{{client::RequestBuilder, HttpClient}};

/// Cross-service call context propagated via standard HTTP headers.
#[derive(Clone, Debug, Default)]
pub struct CallContext {{
    pub authorization: Option<String>,
    pub tenant_id: Option<String>,
    pub request_id: Option<String>,
    pub traceparent: Option<String>,
}}

impl CallContext {{
    pub fn from_current_trace() -> Self {{
        let mut ctx = Self::default();
        for (k, v) in current_trace_headers() {{
            if k.eq_ignore_ascii_case("traceparent") {{
                ctx.traceparent = Some(v);
            }} else if k.eq_ignore_ascii_case("x-request-id") {{
                ctx.request_id = Some(v);
            }}
        }}
        ctx
    }}

    pub fn with_authorization(mut self, value: impl Into<String>) -> Self {{
        self.authorization = Some(value.into());
        self
    }}

    pub fn with_tenant_id(mut self, value: impl Into<String>) -> Self {{
        self.tenant_id = Some(value.into());
        self
    }}

    pub fn with_request_id(mut self, value: impl Into<String>) -> Self {{
        self.request_id = Some(value.into());
        self
    }}

    pub fn with_traceparent(mut self, value: impl Into<String>) -> Self {{
        self.traceparent = Some(value.into());
        self
    }}
}}

#[derive(Clone)]
pub struct {pascal}Client {{
    base_url: String,
    http: HttpClient,
    timeout: Duration,
}}

impl {pascal}Client {{
    pub fn from_env() -> Self {{
        Self::new(env_or("{env_url_key}", "http://127.0.0.1:8100"))
    }}

    pub fn new(base_url: impl Into<String>) -> Self {{
        Self {{
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http: HttpClient::new().allow_private_ips(true),
            timeout: Duration::from_secs(10),
        }}
    }}

    pub fn with_timeout(mut self, timeout: Duration) -> Self {{
        self.timeout = timeout;
        self
    }}

    pub fn base_url(&self) -> &str {{
        &self.base_url
    }}

    pub fn healthz_url(&self) -> Result<String> {{
        if self.base_url.is_empty() {{
            return Err(SyathirError::Config("{env_url_key} cannot be empty".into()));
        }}
        Ok(format!("{{}}/healthz", self.base_url))
    }}

    fn apply_context(&self, mut req: RequestBuilder, ctx: &CallContext) -> RequestBuilder {{
        req = req.timeout(self.timeout);
        if let Some(ref auth) = ctx.authorization {{
            req = req.with_header("Authorization", auth.clone());
        }}
        if let Some(ref tenant) = ctx.tenant_id {{
            req = req.with_header("X-Tenant-Id", tenant.clone());
        }}
        if let Some(ref req_id) = ctx.request_id {{
            req = req.with_header("X-Request-Id", req_id.clone());
        }}
        if let Some(ref tp) = ctx.traceparent {{
            req = req.with_header("traceparent", tp.clone());
        }} else {{
            for (k, v) in current_trace_headers() {{
                req = req.with_header(k, v);
            }}
        }}
        req
    }}

    /// Calls `GET /healthz` on the extracted `{slug}` service.
    pub async fn healthz(&self) -> Result<bool> {{
        let url = self.healthz_url()?;
        let resp = self
            .http
            .get(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} healthz failed: {{e}}")))?;
        Ok(resp.is_success())
    }}{rpc_methods}
}}
"#
    )
}

pub(super) fn render_grpc_client_rs(
    slug: &str,
    pascal: &str,
    contract: &ExtractedContract,
) -> String {
    let env_url_key = format!("{}_SERVICE_URL", slug.to_ascii_uppercase());
    let env_grpc_url_key = format!("{}_GRPC_URL", slug.to_ascii_uppercase());

    let mut defined_structs: BTreeSet<String> = BTreeSet::new();
    for s in &contract.structs {
        defined_structs.insert(s.name.clone());
    }

    let grpc_methods: String = contract
        .methods
        .iter()
        .map(|m| {
            let mname = &m.name;
            let (req_name, rep_name, _, _) = resolve_rpc_message_names(m, &defined_structs);
            format!(
                r#"
    /// Remote gRPC call for `syathir.{slug}.v1.{pascal}Service/{mp}` (`{req_name}` -> `{rep_name}`).
    pub async fn {mname}(
        &self,
        payload: &serde_json::Value,
        ctx: &CallContext,
    ) -> Result<serde_json::Value> {{
        let _grpc_endpoint = self.grpc_endpoint()?;
        let _metadata = build_grpc_metadata(ctx)?;
        let url = format!("{{}}/{slug}/rpc/{mname}", self.base_url);
        let req = self.apply_http_context(self.http.post(&url).json(payload), ctx);
        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} RPC `{mname}` failed: {{e}}")))?;
        if !resp.is_success() {{
            return Err(SyathirError::Internal(format!(
                "{slug} RPC `{mname}` returned status {{}}",
                resp.status()
            )));
        }}
        resp.json_body()
            .map_err(|e| SyathirError::Internal(format!("{slug} RPC `{mname}` decode failed: {{e}}")))
    }}
"#,
                mp = to_pascal(mname),
            )
        })
        .collect();

    format!(
        r#"//! Remote HTTP/gRPC client facade for the extracted `{slug}` microservice.
//! Configure `{env_url_key}` (e.g. `http://127.0.0.1:8100`) and `{env_grpc_url_key}` (e.g. `http://127.0.0.1:50051`).
//!
//! To use generated Tonic protobuf stubs directly from the monolith, add `tonic` & `prost`
//! to `Cargo.toml` and include `services/{slug}/proto/{slug}.proto` via `tonic_build`.

use std::collections::BTreeMap;
use std::time::Duration;
use syathir::core::{{current_trace_headers, env_or, Result, SyathirError}};
use syathir::http::{{client::RequestBuilder, HttpClient}};

/// Cross-service call context propagated via gRPC metadata (`tonic::metadata`) and HTTP headers.
#[derive(Clone, Debug, Default)]
pub struct CallContext {{
    pub authorization: Option<String>,
    pub tenant_id: Option<String>,
    pub request_id: Option<String>,
    pub traceparent: Option<String>,
}}

impl CallContext {{
    pub fn from_current_trace() -> Self {{
        let mut ctx = Self::default();
        for (k, v) in current_trace_headers() {{
            if k.eq_ignore_ascii_case("traceparent") {{
                ctx.traceparent = Some(v);
            }} else if k.eq_ignore_ascii_case("x-request-id") {{
                ctx.request_id = Some(v);
            }}
        }}
        ctx
    }}

    pub fn with_authorization(mut self, value: impl Into<String>) -> Self {{
        self.authorization = Some(value.into());
        self
    }}

    pub fn with_tenant_id(mut self, value: impl Into<String>) -> Self {{
        self.tenant_id = Some(value.into());
        self
    }}

    pub fn with_request_id(mut self, value: impl Into<String>) -> Self {{
        self.request_id = Some(value.into());
        self
    }}

    pub fn with_traceparent(mut self, value: impl Into<String>) -> Self {{
        self.traceparent = Some(value.into());
        self
    }}
}}

/// Builds normalized lowercase gRPC metadata pairs (`authorization`, `x-tenant-id`, `x-request-id`, `traceparent`)
/// ready for injection into `tonic::metadata::MetadataMap`.
pub fn build_grpc_metadata(ctx: &CallContext) -> Result<BTreeMap<&'static str, String>> {{
    let mut meta = BTreeMap::new();
    if let Some(ref auth) = ctx.authorization {{
        meta.insert("authorization", auth.clone());
    }}
    if let Some(ref tenant) = ctx.tenant_id {{
        meta.insert("x-tenant-id", tenant.clone());
    }}
    if let Some(ref req_id) = ctx.request_id {{
        meta.insert("x-request-id", req_id.clone());
    }}
    if let Some(ref tp) = ctx.traceparent {{
        meta.insert("traceparent", tp.clone());
    }} else {{
        for (k, v) in current_trace_headers() {{
            if k.eq_ignore_ascii_case("traceparent") {{
                meta.insert("traceparent", v);
            }}
        }}
    }}
    Ok(meta)
}}

/// Injects `authorization`, `x-tenant-id`, `x-request-id`, and `traceparent` into a `tonic::Request`.
#[cfg(feature = "grpc")]
pub fn inject_grpc_metadata<T>(
    req: &mut tonic::Request<T>,
    ctx: &CallContext,
) -> Result<()> {{
    let pairs = build_grpc_metadata(ctx)?;
    let md = req.metadata_mut();
    for (key, value) in pairs {{
        let parsed = tonic::metadata::MetadataValue::try_from(value.as_str()).map_err(|e| {{
            SyathirError::Config(format!("invalid gRPC metadata header `{{key}}`: {{e}}"))
        }})?;
        md.insert(key, parsed);
    }}
    Ok(())
}}

#[derive(Clone)]
pub struct {pascal}Client {{
    base_url: String,
    grpc_url: String,
    http: HttpClient,
    timeout: Duration,
}}

impl {pascal}Client {{
    pub fn from_env() -> Self {{
        Self::with_grpc(
            env_or("{env_url_key}", "http://127.0.0.1:8100"),
            env_or("{env_grpc_url_key}", "http://127.0.0.1:50051"),
        )
    }}

    pub fn new(base_url: impl Into<String>) -> Self {{
        Self::with_grpc(
            base_url,
            env_or("{env_grpc_url_key}", "http://127.0.0.1:50051"),
        )
    }}

    pub fn with_grpc(base_url: impl Into<String>, grpc_url: impl Into<String>) -> Self {{
        Self {{
            base_url: base_url.into().trim_end_matches('/').to_string(),
            grpc_url: grpc_url.into().trim_end_matches('/').to_string(),
            http: HttpClient::new().allow_private_ips(true),
            timeout: Duration::from_secs(10),
        }}
    }}

    pub fn with_timeout(mut self, timeout: Duration) -> Self {{
        self.timeout = timeout;
        self
    }}

    pub fn timeout(&self) -> Duration {{
        self.timeout
    }}

    pub fn base_url(&self) -> &str {{
        &self.base_url
    }}

    /// Endpoint URL for `{slug}` gRPC service (`syathir.{slug}.v1.{pascal}Service`).
    pub fn grpc_url(&self) -> Result<String> {{
        if self.grpc_url.is_empty() {{
            return Err(SyathirError::Config("{env_grpc_url_key} cannot be empty".into()));
        }}
        Ok(self.grpc_url.clone())
    }}

    /// Validated gRPC endpoint URI string for `tonic::transport::Endpoint::from_shared(...)`.
    pub fn grpc_endpoint(&self) -> Result<String> {{
        let url = self.grpc_url()?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {{
            return Err(SyathirError::Config(format!(
                "{env_grpc_url_key} must start with http:// or https://, got `{{url}}`"
            )));
        }}
        Ok(url)
    }}

    /// Connects a configured `tonic::transport::Channel` using `self.grpc_url` and `self.timeout`.
    #[cfg(feature = "grpc")]
    pub async fn grpc_channel(&self) -> Result<tonic::transport::Channel> {{
        let endpoint = tonic::transport::Endpoint::from_shared(self.grpc_endpoint()?)
            .map_err(|e| SyathirError::Config(format!("invalid gRPC endpoint: {{e}}")))?
            .timeout(self.timeout);
        endpoint
            .connect()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} gRPC connect failed: {{e}}")))
    }}

    /// Endpoint URL for `{slug}` health check (HTTP `/healthz` or gRPC `syathir.{slug}.v1.{pascal}Service/HealthCheck`).
    pub fn healthz_url(&self) -> Result<String> {{
        if self.base_url.is_empty() {{
            return Err(SyathirError::Config("{env_url_key} cannot be empty".into()));
        }}
        Ok(format!("{{}}/healthz", self.base_url))
    }}

    fn apply_http_context(&self, mut req: RequestBuilder, ctx: &CallContext) -> RequestBuilder {{
        req = req.timeout(self.timeout);
        if let Some(ref auth) = ctx.authorization {{
            req = req.with_header("Authorization", auth.clone());
        }}
        if let Some(ref tenant) = ctx.tenant_id {{
            req = req.with_header("X-Tenant-Id", tenant.clone());
        }}
        if let Some(ref req_id) = ctx.request_id {{
            req = req.with_header("X-Request-Id", req_id.clone());
        }}
        if let Some(ref tp) = ctx.traceparent {{
            req = req.with_header("traceparent", tp.clone());
        }} else {{
            for (k, v) in current_trace_headers() {{
                req = req.with_header(k, v);
            }}
        }}
        req
    }}

    /// Calls `GET /healthz` on the extracted `{slug}` service.
    pub async fn healthz(&self) -> Result<bool> {{
        let url = self.healthz_url()?;
        let resp = self
            .http
            .get(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("{slug} healthz failed: {{e}}")))?;
        Ok(resp.is_success())
    }}{grpc_methods}
}}
"#
    )
}

pub(super) fn render_dockerfile(crate_name: &str, slug: &str, grpc: bool) -> String {
    let protoc_install = if grpc {
        "RUN apt-get update && apt-get install -y --no-install-recommends protobuf-compiler && rm -rf /var/lib/apt/lists/*\n"
    } else {
        ""
    };
    let grpc_expose = if grpc {
        "EXPOSE 8080 50051\n"
    } else {
        "EXPOSE 8080\n"
    };
    format!(
        r#"# Multi-stage production Dockerfile for the `{slug}` microservice.
FROM rust:1.94-slim-bookworm AS builder
WORKDIR /app
{protoc_install}COPY Cargo.toml Cargo.lock* ./
COPY src ./src
{proto_copy}RUN cargo build --release --locked 2>/dev/null || cargo build --release

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home appuser

WORKDIR /app
COPY --from=builder /app/target/release/{crate_name} /usr/local/bin/{crate_name}
USER appuser

ENV APP_HOST=0.0.0.0
ENV APP_PORT=8080
{grpc_env}{grpc_expose}HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/healthz || exit 1

CMD ["/usr/local/bin/{crate_name}"]
"#,
        proto_copy = if grpc {
            "COPY build.rs ./\nCOPY proto ./proto\n"
        } else {
            ""
        },
        grpc_env = if grpc { "ENV GRPC_PORT=50051\n" } else { "" },
    )
}
