//! HTTP layer built on Axum — ergonomic application entrypoint.

#![forbid(unsafe_code)]

pub mod acme;
pub mod cache_control;
pub mod cache_status;
pub mod client;
pub mod client_cert;
pub mod client_hints;
pub mod csrf;
pub mod drain;
pub mod early_data;
pub mod etag;
pub mod export;
pub mod health;
pub mod http_signatures;
#[cfg(feature = "i18n")]
pub mod i18n;
pub mod idempotency;
pub mod limiter;
pub mod maintenance;
pub mod middleware;
pub mod openapi_ui;
pub mod pagination;
pub mod problem;
pub mod proxy_status;
pub mod range;
pub mod realtime;
pub mod reporting;
pub mod resource;
pub mod response;
pub mod robots;
pub mod routing;
pub mod scope;
pub mod security;
pub mod security_txt;
pub mod server_timing;
pub mod sign;
pub mod structured_fields;
pub mod telemetry;
pub mod versioning;

// Backward-compatible module path aliases after folder consolidation:
pub use export::{csv, ndjson};
pub use limiter::bucket as rate_limit;
pub use realtime::{broadcast, sse, ws};
pub use telemetry::prometheus as metrics;

#[cfg(feature = "module")]
pub mod module;
#[cfg(feature = "inertia")]
pub mod inertia;
#[cfg(feature = "view")]
pub use inertia::view;

pub use acme::{acme_challenge_router, AcmeChallengeStore, AcmeConfig};
#[cfg(feature = "redis")]
pub use realtime::broadcast::RedisBroadcastClusterDriver;
pub use realtime::broadcast::{
    BroadcastClusterDriver, BroadcastHub, BroadcastMessage, ClusterEnvelope,
};
pub use realtime::protocol::{
    serve_realtime_ws_stream, RealtimeCommand, RealtimeServerFrame, RealtimeSession,
};
pub use cache_control::{CacheControl, WithCacheControl};
pub use cache_status::{CacheStatus, WithCacheStatus, HEADER_CACHE_STATUS};
pub use client::{Http, HttpClient, HttpClientError, HttpFake, HttpResponse, RecordedRequest};
pub use client_cert::{
    ClientCert, MaybeClientCert, RequireClientCert, HEADER_CLIENT_CERT, HEADER_CLIENT_CERT_CHAIN,
};
pub use client_hints::{
    client_hints_middleware, ClientHints, HEADER_ACCEPT_CH, HEADER_SEC_CH_DPR,
    HEADER_SEC_CH_UA, HEADER_SEC_CH_UA_MOBILE, HEADER_SEC_CH_UA_PLATFORM,
    HEADER_SEC_CH_VIEWPORT_WIDTH,
};
pub use export::csv::{csv_response, CsvBuilder};
pub use export::document::{xlsx_response, PageSize, PrintDocument, XlsxBuilder, XlsxCell};
pub use drain::{connection_drain_middleware, ConnectionDrainState};
pub use early_data::{early_data_middleware, EarlyData, HEADER_EARLY_DATA};
pub use http_signatures::{
    HttpMessageSigner, DEFAULT_SIGNATURE_TOLERANCE_SECS, HEADER_SIGNATURE, HEADER_SIGNATURE_INPUT,
};
pub use export::ndjson::{JSONLINES_MIME, NDJSON_MIME, Ndjson, NdjsonStream};
pub use proxy_status::{ProxyStatus, ProxyStatusError, WithProxyStatus, HEADER_PROXY_STATUS};
pub use range::{
    ByteRange, ContentDisposition, DispositionType, FileResponse, ACCEPT_RANGES_BYTES, HEADER_RANGE,
};
pub use reporting::{
    browser_reports_handler, BrowserReport, HEADER_REPORTING_ENDPOINTS, REPORTS_JSON_MIME,
};
pub use robots::{
    render_sitemap_xml, robots_txt_router, sitemap_xml_router, RobotsConfig, RobotsGroup,
    SitemapUrl,
};
pub use security::{
    escape_html, safe_upload_headers, validate_upload_bytes, LoginThrottle, ValidatedUpload,
};
pub use security_txt::{security_txt_router, SecurityTxtConfig};
pub use realtime::sse::{LastEventId, SseEvent, SseStream, HEADER_LAST_EVENT_ID};
pub use structured_fields::{
    SfDictionary, SfItem, SfList, SfParser, SfValue,
};
pub use versioning::{
    api_version_middleware, ApiVersion, ApiVersionConfig, ApiVersionStrategy,
};
pub use realtime::ws::{
    compute_accept_key, decode_client_frame, decode_frame, encode_frame, read_frame, validate_handshake,
    validate_handshake_with_origins, write_frame, Message as WsMessage, MessageAssembler,
    WebSocketHub, WsError,
};
pub use health::{
    comprehensive_health_handler, liveness_probe_handler, readiness_probe_handler,
    ComponentHealth, HealthCheckRegistry, HealthReport, HealthStatus, HEALTH_JSON_MIME,
};
pub use maintenance::{maintenance_middleware, MaintenanceConfig, MaintenancePayload};
pub use telemetry::prometheus::{
    prometheus_metrics_handler, prometheus_metrics_middleware, PrometheusMetrics,
    DEFAULT_LATENCY_BUCKETS,
};
pub use openapi_ui::{
    render_scalar_html, render_swagger_html, OpenApiBuilder, OpenApiOperation, OpenApiParam,
    OpenApiParamIn, OpenApiResponse,
};
pub use pagination::{PaginatedResponse, PaginationMeta, PaginationParams, SortDirection};
pub use resource::{Resource, ResourceObject};
pub use sign::{
    signed_middleware, UrlSigner, ValidSignature, WebhookVerifier, HEADER_WEBHOOK_ID,
    HEADER_WEBHOOK_SIGNATURE, HEADER_WEBHOOK_TIMESTAMP, SIGNED_URL_EXPIRES_PARAM,
    SIGNED_URL_SIGNATURE_PARAM,
};
pub use etag::{compute_etag, etag_middleware, matches_if_none_match};
pub use problem::{InvalidParam, ProblemDetails, PROBLEM_JSON_MIME};
pub use server_timing::{
    server_timing_middleware, ServerTiming, ServerTimingMetric, HEADER_SERVER_TIMING,
};
pub use limiter::{Limiter, LimiterDriver, MemoryLimiter, TieredLimiter};
pub use middleware::{
    log_request, request_id_middleware, security_headers_middleware, w3c_trace_context_middleware,
    RequestId, W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};

// Full Axum and HTTP crate re-exports for batteries-included developer experience
pub use axum;
pub use futures_util;
pub use axum::body::{Body, Bytes};
pub use axum::extract::{
    ConnectInfo, Extension, Form, FromRequest, FromRequestParts, MatchedPath, OriginalUri, Path,
    Query, RawQuery, Request, State,
};
pub use axum::http;
pub use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
pub use axum::middleware::{from_fn, from_fn_with_state, Next};
pub use axum::response::{AppendHeaders, Html, IntoResponse, Redirect, Response};
pub use axum::{Json, Router};

pub use csrf::{csrf_middleware, CsrfConfig, CsrfProtection, CsrfToken};
pub use idempotency::{
    idempotency_middleware, IdempotencyRecord, IdempotencyStore, DEFAULT_IDEMPOTENCY_TTL_SECS,
};
pub use limiter::bucket::{rate_limit_middleware, RateLimitDecision, RateLimiter, RateLimiterConfig};
pub use response::{
    bad_request, conflict, created, forbidden, internal_error, no_content, not_found, ok,
    unauthorized, unprocessable, ApiError, ApiResponse, ApiResult, CreatedResult, HttpResult,
};
pub use routing::{
    any, delete, get, head, options, patch, post, put, trace, MethodFilter, MethodRouter, Route,
    RouteGroup,
};
pub use scope::{
    query_scope_middleware, subdomain_scope_middleware, trusted_headers_scope_middleware,
    BranchScope, IsolationScopes, LocationContext, LocationScope, OptionalLocationContext,
    OptionalScopeContext, OptionalTenantContext, OrganizationScope, QueryScope, ScopeContext,
    ScopeMarker, ServiceMeshScope, SubdomainScope, SubdomainTenancyConfig, TenantContext,
    TenantScope, TrustedScopeHeaders, WorkspaceScope,
};

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use syathir_core::{AppState, Config, Result, ServiceContainer};
use tower::Layer;
use tower::Service;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use tracing::info;

/// Fluent application builder — bootstrap config and register routes.
///
/// Module mount lifecycle: `register` → mount routes → `boot`.
pub struct App {
    state: Arc<AppState>,
    router: Router,
    middleware_stack: Vec<Box<dyn FnOnce(Router) -> Router + Send>>,
    defaults_applied: bool,
}

impl App {
    pub fn new() -> Self {
        let config = Config::from_env().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "Failed to load Config from environment; falling back to default configuration");
            Config::default()
        });
        Self::with_config(config)
    }

    /// Attempt to build an application from `.env` / environment, failing fast if configuration is invalid.
    pub fn try_new() -> Result<Self> {
        let config = Config::from_env()?;
        Ok(Self::with_config(config))
    }

    /// Attempt to build an application from unified [`syathir_core::config::AppConfig`], failing fast on validation error.
    pub fn try_from_env() -> Result<Self> {
        let app_config = syathir_core::config::AppConfig::from_env()?;
        Ok(Self::with_app_config(app_config))
    }

    pub fn with_config(config: Config) -> Self {
        let state = Arc::new(AppState::new(config));
        state.boot_logging();
        Self {
            state,
            router: Router::new(),
            middleware_stack: Vec::new(),
            defaults_applied: false,
        }
    }

    pub fn with_app_config(config: syathir_core::config::AppConfig) -> Self {
        let state = Arc::new(AppState::with_app_config(config));
        state.boot_logging();
        Self {
            state,
            router: Router::new(),
            middleware_stack: Vec::new(),
            defaults_applied: false,
        }
    }

    pub fn app_config(&self) -> &syathir_core::config::AppConfig {
        &self.state.app_config
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn config(&self) -> &Config {
        &self.state.config
    }

    /// Process-wide typed services (also on [`AppState::services`]).
    pub fn services(&self) -> &ServiceContainer {
        &self.state.services
    }

    /// Register a typed service for modules / boot code (`app.services().get::<T>()`).
    pub fn set_service<T>(self, value: T) -> Self
    where
        T: Send + Sync + 'static,
    {
        self.state.services.set(value);
        self
    }

    /// Resolve a service from the application [`ServiceContainer`], returning `None` if not registered.
    ///
    /// Use inside [`syathir_module::Module::register`] to pull dependencies that were
    /// wired by `.with_database()`, `.with_cache()`, etc., before the module was mounted.
    ///
    /// ```rust,ignore
    /// fn register(&self, app: &mut App) {
    ///     let db = app.resolve::<Db>(); // Option<Arc<Db>>
    /// }
    /// ```
    pub fn resolve<T>(&self) -> Option<std::sync::Arc<T>>
    where
        T: Send + Sync + 'static,
    {
        self.state.services.get::<T>()
    }

    /// Resolve a service from the application [`ServiceContainer`], **panicking** if not found.
    ///
    /// Designed for use inside [`syathir_module::Module::register`] where a missing
    /// dependency is always a programmer error caught at boot time, not request time.
    ///
    /// ```rust,ignore
    /// fn register(&self, app: &mut App) {
    ///     let db: Arc<Db> = app.require::<Db>(); // panics with helpful msg if not wired
    /// }
    /// ```
    ///
    /// # Panics
    /// Panics if the service was not registered before this module was mounted.
    pub fn require<T>(&self) -> std::sync::Arc<T>
    where
        T: Send + Sync + 'static,
    {
        self.state.services.get::<T>().unwrap_or_else(|| {
            panic!(
                "[Syathir] Module tried to `require::<{}>()` but it was not found \
                 in the ServiceContainer. Did you call the corresponding `.with_*()` \
                 boot method before mounting this module?\n\
                 Example: App::boot().with_database(...).with_cache(...).module(&MyModule)",
                std::any::type_name::<T>()
            )
        })
    }

    /// Attempt to resolve a required service from the [`ServiceContainer`], returning a [`syathir_core::SyathirError::Config`]
    /// error if not found instead of panicking.
    ///
    /// Ideal for modules and startup phases preferring `?` error propagation over panics.
    pub fn try_require<T>(&self) -> Result<std::sync::Arc<T>>
    where
        T: Send + Sync + 'static,
    {
        self.state.services.get::<T>().ok_or_else(|| {
            syathir_core::SyathirError::Config(format!(
                "Required service `{}` was not registered in App. Ensure it is registered in Module::register() or during App boot.",
                std::any::type_name::<T>()
            ))
        })
    }

    /// Register a route on the application router.
    pub fn route(mut self, path: &str, method_router: MethodRouter) -> Self {
        self.router = self.router.route(path, method_router);
        self
    }

    /// Shorthand for `GET` route directly on [`App`].
    pub fn get<H, T>(self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.route(path, get(handler))
    }

    /// Shorthand for `POST` route directly on [`App`].
    pub fn post<H, T>(self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.route(path, post(handler))
    }

    /// Shorthand for `PUT` route directly on [`App`].
    pub fn put<H, T>(self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.route(path, put(handler))
    }

    /// Shorthand for `PATCH` route directly on [`App`].
    pub fn patch<H, T>(self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.route(path, patch(handler))
    }

    /// Shorthand for `DELETE` route directly on [`App`].
    pub fn delete<H, T>(self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.route(path, delete(handler))
    }

    /// Mount a [`RouteGroup`] (with its prefix, nested groups, and middleware) onto [`App`].
    pub fn routes(mut self, group: RouteGroup) -> Self {
        self.router = self.router.merge(group.into_router());
        self
    }

    /// Define an inline prefixed route group directly on [`App`].
    pub fn prefix<F>(self, prefix: &str, configure: F) -> Self
    where
        F: FnOnce(RouteGroup) -> RouteGroup,
    {
        self.routes(configure(RouteGroup::prefix(prefix)))
    }

    /// Alias for [`App::prefix`] — define an inline route group directly on [`App`].
    pub fn group<F>(self, prefix: &str, configure: F) -> Self
    where
        F: FnOnce(RouteGroup) -> RouteGroup,
    {
        self.prefix(prefix, configure)
    }

    pub fn merge(mut self, router: Router) -> Self {
        self.router = self.router.merge(router);
        self
    }

    pub fn nest(mut self, path: &str, router: Router) -> Self {
        self.router = self.router.nest(path, router);
        self
    }

    /// Mutating helpers for [`syathir_module::Module::register`].
    pub fn provide<T>(&mut self, value: T) -> &mut Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.state.services.set(value.clone());
        self.middleware_stack
            .push(Box::new(move |r| r.layer(Extension(value))));
        self
    }

    pub fn merge_router(&mut self, other: Router) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.merge(other);
        self
    }

    pub fn nest_router(&mut self, path: &str, other: Router) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.nest(path, other);
        self
    }

    pub fn route_mut(&mut self, path: &str, method_router: MethodRouter) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.route(path, method_router);
        self
    }

    /// Mount a [`RouteGroup`] via mutable reference (ergonomic inside `Module::register(&mut App)`).
    pub fn routes_mut(&mut self, group: RouteGroup) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.merge(group.into_router());
        self
    }

    /// Push a deferred Tower layer via mutable reference (ergonomic inside `Module::register(&mut App)`).
    pub fn layer_mut<L>(&mut self, layer: L) -> &mut Self
    where
        L: tower::Layer<axum::routing::Route> + Clone + Send + Sync + 'static,
        L::Service: tower::Service<axum::extract::Request> + Clone + Send + Sync + 'static,
        <L::Service as tower::Service<axum::extract::Request>>::Response: IntoResponse + 'static,
        <L::Service as tower::Service<axum::extract::Request>>::Error: Into<std::convert::Infallible> + 'static,
        <L::Service as tower::Service<axum::extract::Request>>::Future: Send + 'static,
    {
        self.middleware_stack
            .push(Box::new(move |r| r.layer(layer)));
        self
    }

    /// Transform the inner router (auth layers, custom middleware, …).
    pub fn map_router(mut self, f: impl FnOnce(Router) -> Router) -> Self {
        self.router = f(self.router);
        self
    }

    /// Apply a Tower layer (`CorsLayer`, `TraceLayer`, compression, custom, …).
    pub fn layer<L>(mut self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.middleware_stack
            .push(Box::new(move |r| r.layer(layer)));
        self
    }

    /// Log each HTTP request (method, path, status).
    pub fn with_request_log(self) -> Self {
        self.layer(from_fn(log_request))
    }

    /// Enforce end-to-end `X-Request-ID` tracing across logs and response headers.
    pub fn with_request_id(self) -> Self {
        self.layer(from_fn(request_id_middleware))
    }

    /// Enforce W3C Trace Context (`traceparent` / `tracestate`) distributed tracing standard.
    pub fn with_w3c_trace(self) -> Self {
        self.layer(from_fn(w3c_trace_context_middleware))
    }

    /// Enforce RFC 9110 HTTP Caching (`ETag` & `If-None-Match` -> `304 Not Modified`).
    pub fn with_etag(self) -> Self {
        self.layer(from_fn(etag_middleware))
    }

    /// Enforce W3C Server-Timing header performance breakdown.
    pub fn with_server_timing(self) -> Self {
        self.layer(from_fn(server_timing_middleware))
    }

    /// Apply in-memory sliding-window rate limiting with standard defaults.
    pub fn with_rate_limit(self, max_requests: u32, window: std::time::Duration) -> Self {
        let limiter = RateLimiter::new(max_requests, window);
        self.layer(axum::middleware::from_fn(rate_limit_middleware))
            .layer(axum::Extension(limiter))
    }

    /// Apply in-memory sliding-window rate limiting with custom configuration.
    pub fn with_rate_limit_config(self, config: RateLimiterConfig) -> Self {
        let limiter = RateLimiter::with_config(config);
        self.layer(axum::middleware::from_fn(rate_limit_middleware))
            .layer(axum::Extension(limiter))
    }

    /// Apply Double-Submit Cookie CSRF protection.
    pub fn with_csrf(self, config: CsrfConfig) -> Self {
        let csrf = CsrfProtection::with_config(config);
        self.layer(axum::middleware::from_fn(csrf_middleware))
            .layer(axum::Extension(csrf))
    }

    /// Store ACME configuration descriptor in application extensions for companion webroot runners.
    pub fn with_acme(self, config: AcmeConfig) -> Self {
        self.layer(axum::Extension(config))
    }

    /// Mount RFC 8555 ACME HTTP-01 webroot challenge responder at `/.well-known/acme-challenge/{token}`.
    pub fn with_acme_challenge(self, store: AcmeChallengeStore) -> Self {
        self.merge(acme_challenge_router(store))
    }

    /// Mount RFC 9116 `security.txt` endpoint at `/.well-known/security.txt` and `/security.txt`.
    pub fn with_security_txt(self, config: SecurityTxtConfig) -> Self {
        self.merge(security_txt_router(config))
    }

    /// Mount RFC 9309 `robots.txt` endpoint at `/robots.txt`.
    pub fn with_robots_txt(self, config: RobotsConfig) -> Self {
        self.merge(robots_txt_router(config))
    }

    /// Mount sitemaps.org XML sitemap endpoint at `/sitemap.xml`.
    pub fn with_sitemap(self, urls: Vec<SitemapUrl>) -> Self {
        self.merge(sitemap_xml_router(urls))
    }

    /// Enable subdomain-based multi-tenancy isolation (e.g. `acme.example.com` -> tenant "acme").
    ///
    /// Resolves tenant context without JWT from `Host` or `X-Forwarded-Host`.
    pub fn with_subdomain_tenancy(self, base_domain: impl Into<String>) -> Self {
        let config = crate::scope::SubdomainTenancyConfig::new(base_domain);
        self.with_subdomain_tenancy_config(config)
    }

    /// Enable subdomain-based multi-tenancy with custom configuration (e.g. reserved subdomains).
    pub fn with_subdomain_tenancy_config(
        self,
        config: crate::scope::SubdomainTenancyConfig,
    ) -> Self {
        self.layer(axum::middleware::from_fn(move |req, next| {
            let config = config.clone();
            async move { crate::scope::subdomain_scope_middleware(req, next, config).await }
        }))
    }

    /// Enable trusted reverse proxy / API gateway scope headers (e.g. `X-Tenant-ID`, `X-Location-ID`).
    ///
    /// Injects validated gateway headers into `IsolationScopes` and typed `ScopeContext<M>` without requiring JWT.
    pub fn with_trusted_scope_headers(self, headers: &[(&'static str, &'static str)]) -> Self {
        let trusted = crate::scope::TrustedScopeHeaders::from_pairs(headers);
        self.layer(axum::middleware::from_fn(move |req, next| {
            let trusted = trusted.clone();
            async move { crate::scope::trusted_headers_scope_middleware(req, next, trusted).await }
        }))
    }

    /// Enable query parameter scope injection (e.g. for webhooks or dev environments).
    pub fn with_query_param_scope(
        self,
        param_name: impl Into<String>,
        scope_name: impl Into<String>,
    ) -> Self {
        let param = param_name.into();
        let scope = scope_name.into();
        self.layer(axum::middleware::from_fn(move |req, next| {
            let param = param.clone();
            let scope = scope.clone();
            async move { crate::scope::query_scope_middleware(req, next, param, scope).await }
        }))
    }

    /// Apply RFC 5861 HTTP Stale-While-Revalidate caching headers to responses.
    ///
    /// Sets `Cache-Control: public, max-age={fresh_seconds}, stale-while-revalidate={stale_seconds}`.
    pub fn with_swr(self, fresh_seconds: u32, stale_seconds: u32) -> Self {
        self.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| async move {
                let mut resp = next.run(req).await;
                let header_val = format!(
                    "public, max-age={}, stale-while-revalidate={}",
                    fresh_seconds, stale_seconds
                );
                if let Ok(val) = axum::http::HeaderValue::from_str(&header_val) {
                    resp.headers_mut()
                        .insert(axum::http::header::CACHE_CONTROL, val);
                }
                resp
            },
        ))
    }

    /// Set custom Content-Security-Policy header on all responses.
    pub fn with_csp(self, csp: impl Into<String>) -> Self {
        let csp_val = csp.into();
        self.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let csp = csp_val.clone();
                async move {
                    let mut resp = next.run(req).await;
                    if let Ok(val) = axum::http::HeaderValue::from_str(&csp) {
                        resp.headers_mut().insert(
                            axum::http::header::HeaderName::from_static("content-security-policy"),
                            val,
                        );
                    }
                    resp
                }
            },
        ))
    }
}

type ReadinessFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = std::result::Result<(), String>> + Send>>;
type ReadinessFn = dyn Fn() -> ReadinessFuture + Send + Sync;

#[derive(Clone)]
struct ReadinessProbe(Arc<ReadinessFn>);

async fn readyz_handler(
    probe: Option<axum::extract::Extension<ReadinessProbe>>,
) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    if let Some(axum::extract::Extension(ReadinessProbe(probe_fn))) = probe {
        match probe_fn().await {
            Ok(()) => (
                axum::http::StatusCode::OK,
                axum::Json(serde_json::json!({
                    "status": "ready",
                    "ready": true
                })),
            ),
            Err(err) => (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "status": "unhealthy",
                    "ready": false,
                    "error": err
                })),
            ),
        }
    } else {
        (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "ready": true
            })),
        )
    }
}

impl App {
    /// Enable request idempotency tracking for `Idempotency-Key` or `X-Idempotency-Key` headers.
    pub fn with_idempotency(self, store: IdempotencyStore) -> Self {
        self.layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store))
    }

    /// Enable application maintenance mode checking `storage/down.json`.
    pub fn with_default_maintenance(self) -> Self {
        self.with_maintenance(MaintenanceConfig::default())
    }

    /// Enable application maintenance mode with custom configuration.
    pub fn with_maintenance(self, config: MaintenanceConfig) -> Self {
        self.layer(axum::middleware::from_fn(move |req, next| {
            let cfg = config.clone();
            async move { maintenance_middleware(cfg, req, next).await }
        }))
    }

    /// Register Kubernetes liveness (`/healthz`, `/health/live`) and readiness (`/readyz`, `/health/ready`) probes.
    ///
    /// - `/healthz` & `/health/live`: Pure in-memory process check, always returns HTTP 200 OK.
    /// - `/readyz` & `/health/ready`: Default returns HTTP 200 OK, or executes dependency check configured by [`App::with_readiness_probe`].
    pub fn with_health_checks(self) -> Self {
        self.route("/healthz", crate::routing::get(crate::health::liveness_probe_handler))
            .route("/health/live", crate::routing::get(crate::health::liveness_probe_handler))
            .route("/readyz", crate::routing::get(readyz_handler))
            .route("/health/ready", crate::routing::get(readyz_handler))
    }

    /// Register a comprehensive multi-component health registry at `/healthz` and `/health/ready`.
    ///
    /// Evaluates all registered dependency checks and returns a detailed JSON diagnostic
    /// report with HTTP 200 OK or HTTP 503 Service Unavailable.
    pub fn with_health_registry(self, registry: Arc<HealthCheckRegistry>) -> Self {
        let eval_fn = {
            let reg = registry.clone();
            move || {
                let reg = reg.clone();
                async move {
                    reg.evaluate().await
                }
            }
        };
        self.route("/healthz", crate::routing::get(eval_fn.clone()))
            .route("/health/live", crate::routing::get(crate::health::liveness_probe_handler))
            .route("/readyz", crate::routing::get(eval_fn.clone()))
            .route("/health/ready", crate::routing::get(eval_fn))
    }

    /// Attach a custom dependency readiness probe (e.g. database ping) to `/readyz`.
    ///
    /// If probe returns `Ok(())` -> HTTP 200 OK `{"status":"ready","ready":true}`.
    /// If probe returns `Err(err)` -> HTTP 503 Service Unavailable `{"status":"unhealthy","ready":false,"error": err}`.
    pub fn with_readiness_probe<F, Fut>(self, probe: F) -> Self
    where
        F: Fn() -> Fut + Clone + Send + Sync + 'static,
        Fut: std::future::Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        let probe_fn = Arc::new(move || {
            let fut = probe();
            Box::pin(fut)
                as std::pin::Pin<
                    Box<dyn std::future::Future<Output = std::result::Result<(), String>> + Send>,
                >
        });
        self.layer(Extension(ReadinessProbe(probe_fn)))
    }

    /// Apply standard security headers (X-Content-Type-Options, X-Frame-Options, X-XSS-Protection, Referrer-Policy).
    pub fn with_security_headers(self) -> Self {
        self.layer(from_fn(crate::middleware::security_headers_middleware))
    }

    /// Serve static files from a directory at the given URL prefix (e.g. `"/public"`, `"/assets"`).
    pub fn with_static_dir(mut self, prefix: &str, dir: impl AsRef<std::path::Path>) -> Self {
        use tower_http::services::ServeDir;
        let prefix = if prefix.starts_with('/') {
            prefix.to_string()
        } else {
            format!("/{prefix}")
        };
        self.router = self.router.nest_service(&prefix, ServeDir::new(dir));
        self
    }

    /// Serve interactive OpenAPI documentation UI powered by Scalar at `route_path` (e.g. `"/docs"`).
    ///
    /// Accepts a URL path to the specification (e.g. `"/openapi.json"`) or an inline JSON spec string.
    pub fn with_openapi_ui(self, route_path: &str, spec_url_or_json: impl Into<String>) -> Self {
        let spec = spec_url_or_json.into();
        let title = self.state.config.app_name.clone();
        let html = openapi_ui::render_scalar_html(&spec, &title);
        self.route(route_path, crate::routing::get(move || {
            let h = html.clone();
            async move { axum::response::Html(h) }
        }))
    }

    /// Serve interactive Swagger UI documentation at `route_path` (e.g. `"/swagger"`).
    pub fn with_swagger_ui(self, route_path: &str, spec_url_or_json: impl Into<String>) -> Self {
        let spec = spec_url_or_json.into();
        let title = self.state.config.app_name.clone();
        let html = openapi_ui::render_swagger_html(&spec, &title);
        self.route(route_path, crate::routing::get(move || {
            let h = html.clone();
            async move { axum::response::Html(h) }
        }))
    }

    /// Serve an OpenAPI specification directly as JSON at `route_path` (e.g. `"/openapi.json"`).
    pub fn with_openapi_spec(self, route_path: &str, spec: serde_json::Value) -> Self {
        self.route(route_path, crate::routing::get(move || {
            let s = spec.clone();
            async move { axum::Json(s) }
        }))
    }

    /// Attach a multi-channel real-time broadcast engine (`BroadcastHub`) and mount SSE route.
    ///
    /// Exposes a stream endpoint at `route_path` (e.g. `"/events/{channel}"`).
    /// Channel authorizations (public vs private/presence channels) are verified automatically.
    pub fn with_broadcast(mut self, hub: std::sync::Arc<broadcast::BroadcastHub>, route_path: &str) -> Self {
        let normalized = if route_path.contains('{') {
            route_path.to_string()
        } else {
            format!("{}/{{channel}}", route_path.trim_end_matches('/'))
        };
        self.router = self.router.route(
            &normalized,
            crate::routing::get(broadcast::authorized_sse_channel_handler).with_state(hub),
        );
        self
    }
}

async fn default_fallback_handler(
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let accepts_json = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("application/json") && !s.contains("text/html"))
        .unwrap_or(false);

    if accepts_json {
        return (
            axum::http::StatusCode::NOT_FOUND,
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            serde_json::json!({
                "success": false,
                "error": "NotFound",
                "message": format!("Route '{}' not found", uri.path()),
                "status": 404
            })
            .to_string(),
        )
            .into_response();
    }

    let escaped_path = uri
        .path()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>404 — Page Not Found | Syathir</title>
  <link rel="icon" type="image/svg+xml" href="/favicon.svg">
  <link rel="stylesheet" href="/css/app.css">
  <style>
    body {{ background: #090d16; color: #f1f5f9; font-family: system-ui, -apple-system, sans-serif; display: flex; align-items: center; justify-content: center; min-height: 100vh; margin: 0; }}
    .card {{ text-align: center; max-width: 520px; padding: 48px 36px; border-radius: 20px; background: rgba(17, 24, 39, 0.7); backdrop-filter: blur(16px); border: 1px solid rgba(255,255,255,0.08); box-shadow: 0 25px 50px -12px rgba(0,0,0,0.5); }}
    .code {{ font-size: 80px; font-weight: 800; line-height: 1; background: linear-gradient(135deg, #38bdf8, #818cf8); -webkit-background-clip: text; -webkit-text-fill-color: transparent; margin-bottom: 12px; }}
    .title {{ font-size: 22px; font-weight: 700; margin-bottom: 12px; color: #f8fafc; }}
    .desc {{ font-size: 15px; color: #94a3b8; line-height: 1.6; margin-bottom: 32px; }}
    .btn {{ display: inline-block; background: #38bdf8; color: #090d16; font-weight: 700; font-size: 14px; text-decoration: none; padding: 12px 28px; border-radius: 10px; transition: all 0.2s; }}
    .btn:hover {{ background: #7dd3fc; transform: translateY(-2px); }}
  </style>
</head>
<body>
  <div class="card">
    <div class="code">404</div>
    <div class="title">Page Not Found</div>
    <div class="desc">The route <code>{}</code> does not exist on this server.</div>
    <a href="/" class="btn">Return to Home</a>
  </div>
</body>
</html>"#,
        escaped_path
    );

    (axum::http::StatusCode::NOT_FOUND, axum::response::Html(html)).into_response()
}

impl App {

    /// Automatically serve static files from the `public/` directory (or path from `PUBLIC_DIR` env var) if it exists:
    /// - Mounted under `/public`
    /// - Attached as fallback service for root static assets (e.g. `/favicon.ico`, `/favicon.svg`, `/robots.txt`)
    /// - Unmatched non-static requests invoke a styled 404 page or JSON error envelope.
    pub fn with_public_dir(mut self) -> Self {
        use axum::handler::HandlerWithoutStateExt;
        use tower_http::services::ServeDir;
        let env_dir = std::env::var("PUBLIC_DIR").unwrap_or_else(|_| "public".to_string());
        let public_path = std::path::Path::new(&env_dir);
        if public_path.is_dir() {
            self.router = self
                .router
                .nest_service("/public", ServeDir::new(public_path))
                .fallback_service(
                    ServeDir::new(public_path)
                        .fallback(default_fallback_handler.into_service()),
                );
        } else {
            self.router = self.router.fallback(default_fallback_handler);
        }
        self
    }

    /// Attach default middleware stack (Security Headers + CORS + HTTP tracing + Body Limit).
    ///
    /// Idempotent: subsequent calls (including inside `serve()` / `serve_on()`) are a no-op so
    /// user overrides like `.with_body_limit(...)` or `.with_cors_permissive()` are never overwritten.
    pub fn with_defaults(mut self) -> Self {
        if self.defaults_applied {
            return self;
        }
        self.defaults_applied = true;
        let methods: Vec<axum::http::Method> = self
            .state
            .app_config
            .cors
            .allowed_methods
            .iter()
            .filter_map(|m| axum::http::Method::from_bytes(m.as_bytes()).ok())
            .collect();

        let is_prod = self.state.config.env.is_production() || syathir_core::is_production();
        let allow_credentials = self.state.app_config.cors.allow_credentials;

        let cors = if is_prod {
            let allowed = &self.state.app_config.cors.allowed_origins;
            if allowed.is_empty() {
                tracing::warn!(
                    "CORS: production mode with empty allowed_origins — failing closed (cross-origin requests denied)"
                );
                CorsLayer::new()
            } else {
                let patterns: Arc<Vec<String>> = Arc::new(
                    allowed
                        .iter()
                        .filter(|p| {
                            if allow_credentials && p.trim() == "*" {
                                tracing::error!(
                                    "SECURITY: ignoring wildcard `*` CORS origin in production because allow_credentials=true"
                                );
                                false
                            } else {
                                true
                            }
                        })
                        .cloned()
                        .collect(),
                );
                if patterns.is_empty() {
                    CorsLayer::new()
                } else {
                    let mut layer = CorsLayer::new()
                        .allow_origin(tower_http::cors::AllowOrigin::predicate(
                            move |origin: &HeaderValue, _req_parts| {
                                origin
                                    .to_str()
                                    .map(|o| patterns.iter().any(|pat| origin_matches_pattern(o, pat)))
                                    .unwrap_or(false)
                            },
                        ))
                        .allow_methods(methods);
                    if self.state.app_config.cors.allowed_headers.is_empty() {
                        layer = layer.allow_headers(tower_http::cors::AllowHeaders::mirror_request());
                    } else {
                        let hdrs: Vec<HeaderName> = self
                            .state
                            .app_config
                            .cors
                            .allowed_headers
                            .iter()
                            .filter_map(|h| HeaderName::from_bytes(h.as_bytes()).ok())
                            .collect();
                        layer = layer.allow_headers(hdrs);
                    }
                    if allow_credentials {
                        layer = layer.allow_credentials(true);
                    }
                    layer
                }
            }
        } else {
            let mut layer = CorsLayer::new()
                .allow_origin(tower_http::cors::AllowOrigin::mirror_request())
                .allow_methods(methods);
            if self.state.app_config.cors.allowed_headers.is_empty() {
                layer = layer.allow_headers(tower_http::cors::AllowHeaders::mirror_request());
            } else {
                let hdrs: Vec<HeaderName> = self
                    .state
                    .app_config
                    .cors
                    .allowed_headers
                    .iter()
                    .filter_map(|h| HeaderName::from_bytes(h.as_bytes()).ok())
                    .collect();
                layer = layer.allow_headers(hdrs);
            }
            if allow_credentials {
                layer = layer.allow_credentials(true);
            }
            layer
        };

        let body_limit = self.state.app_config.security.body_limit_bytes;

        self.with_security_headers()
            .layer(axum::extract::DefaultBodyLimit::max(body_limit))
            .layer(TraceLayer::new_for_http())
            .layer(cors)
    }

    /// Configure maximum allowed request body size in bytes to prevent DoS via unbounded payloads.
    pub fn with_body_limit(self, max_bytes: usize) -> Self {
        self.layer(axum::extract::DefaultBodyLimit::max(max_bytes))
    }

    /// Explicitly override CORS with a permissive policy allowing all origins, headers, and methods.
    ///
    /// Emits a loud security error log if used when `APP_ENV=production`.
    pub fn with_cors_permissive(self) -> Self {
        if syathir_core::is_production() {
            tracing::error!(
                "SECURITY WARNING: with_cors_permissive() is enabled in production! Use with_cors_origins(...) instead."
            );
        }
        self.layer(tower_http::cors::CorsLayer::permissive())
    }

    /// Explicitly configure CORS with allowed origins (supports exact origins and `https://*.kiri.local` subdomain wildcards).
    pub fn with_cors_origins(self, origins: &[&str]) -> Self {
        use tower_http::cors::CorsLayer;

        let patterns: Arc<Vec<String>> =
            Arc::new(origins.iter().map(|s| (*s).to_string()).collect());

        let layer = CorsLayer::new()
            .allow_origin(tower_http::cors::AllowOrigin::predicate(
                move |origin: &HeaderValue, _req_parts| {
                    origin
                        .to_str()
                        .map(|o| patterns.iter().any(|pat| origin_matches_pattern(o, pat)))
                        .unwrap_or(false)
                },
            ))
            .allow_methods(tower_http::cors::AllowMethods::mirror_request())
            .allow_headers(tower_http::cors::AllowHeaders::mirror_request())
            .allow_credentials(true);

        self.layer(layer)
    }

    /// Generic local development CORS preset allowing standard `localhost` and `127.0.0.1` ports.
    pub fn with_cors_local_dev(self) -> Self {
        self.with_cors_origins(&[
            "http://localhost:3000",
            "http://localhost:5173",
            "http://localhost:5174",
            "http://localhost:4173",
            "http://localhost:4174",
            "http://localhost:8000",
            "http://127.0.0.1:5173",
            "http://127.0.0.1:5174",
        ])
    }

    /// Opt-in convenience CORS preset for local Kiri container domains (`*.kiri.local`)
    /// alongside standard `localhost` development ports.
    pub fn with_cors_kiri_local(self) -> Self {
        self.with_cors_origins(&[
            "https://*.kiri.local",
            "http://*.kiri.local",
            "http://localhost:3000",
            "http://localhost:5173",
            "http://localhost:5174",
            "http://localhost:4173",
            "http://localhost:4174",
            "http://localhost:8000",
            "http://127.0.0.1:5173",
            "http://127.0.0.1:5174",
        ])
    }

    /// Finalize router and inject shared `AppState` (extract with `Extension<Arc<AppState>>`).
    pub fn into_router(self) -> Router {
        let mut router = self.router;
        for layer_fn in self.middleware_stack {
            router = layer_fn(router);
        }
        router
            .layer(Extension(self.state.app_config.security.clone()))
            .layer(Extension(self.state))
    }

    /// Bind and serve HTTP.
    pub async fn serve(self) -> Result<()> {
        let addr = self.state.config.try_listen_addr()?;
        let name = self.state.config.app_name.clone();
        let router = self.with_defaults().into_router();
        serve_router(name, addr, router).await
    }

    /// Run built-in runtime CLI subcommands directly from the compiled application binary.
    ///
    /// Supports:
    /// - `<app>` / `<app> serve` — Start the HTTP server (default)
    /// - `<app> work` — Run background worker (when registered via [`App::run_cli_with_worker`])
    /// - `<app> down` — Enable maintenance mode (`storage/down.json`, HTTP 503)
    /// - `<app> up` — Disable maintenance mode
    /// - `<app> version` / `--version` / `-V` — Print Syathir framework & app version
    /// - `<app> help` — Show runtime commands
    pub async fn run_cli(self) -> Result<()> {
        self.run_cli_dispatch::<fn(Arc<AppState>) -> std::future::Ready<Result<()>>, _>(None)
            .await
    }

    /// Same as [`App::run_cli`], with a registered background worker loop invoked by `<app> work`.
    pub async fn run_cli_with_worker<F, Fut>(self, worker: F) -> Result<()>
    where
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.run_cli_dispatch(Some(worker)).await
    }

    async fn run_cli_dispatch<F, Fut>(self, worker: Option<F>) -> Result<()>
    where
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        match std::env::args().nth(1).as_deref() {
            None | Some("serve") => self.serve().await,
            Some("work") => match worker {
                Some(w) => w(self.state).await,
                None => Err(syathir_core::SyathirError::Config(
                    "No background worker registered. Use `app.run_cli_with_worker(|state| ...)` to enable the `work` command.".into(),
                )),
            },
            Some("down") => {
                let dir = std::path::Path::new("storage");
                tokio::fs::create_dir_all(dir).await?;
                let payload = serde_json::json!({
                    "time": std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                    "message": "Application is under maintenance. Please check back shortly.",
                    "retry": 60,
                    "secret": serde_json::Value::Null,
                });
                let serialized = serde_json::to_string_pretty(&payload)
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                tokio::fs::write(dir.join("down.json"), serialized).await?;
                println!("Application is now in maintenance mode (HTTP 503).");
                Ok(())
            }
            Some("up") => {
                let path = std::path::Path::new("storage/down.json");
                if tokio::fs::try_exists(path).await.unwrap_or(false) {
                    tokio::fs::remove_file(path).await?;
                    println!("Application is now live.");
                } else {
                    println!("Application was not in maintenance mode.");
                }
                Ok(())
            }
            Some("version" | "--version" | "-V") => {
                println!(
                    "{} (Syathir v{})",
                    self.state.config.app_name,
                    syathir_core::VERSION
                );
                Ok(())
            }
            Some("help" | "--help" | "-h") => {
                println!(
                    "Syathir v{} Runtime CLI ({})",
                    syathir_core::VERSION,
                    self.state.config.app_name
                );
                println!("  serve     Start the HTTP server (default)");
                println!("  work      Run the background job & scheduler worker");
                println!("  down      Put the application into maintenance mode (HTTP 503)");
                println!("  up        Bring the application out of maintenance mode");
                println!("  version   Show application and Syathir framework version");
                Ok(())
            }
            Some(other) => Err(syathir_core::SyathirError::Config(format!(
                "Unknown runtime command '{other}'. Valid commands: serve, work, down, up, version, help."
            ))),
        }
    }

    /// Bind and serve HTTP on custom address (e.g. `"127.0.0.1:3000"` or `SocketAddr`).
    pub async fn serve_on<A>(self, addr: A) -> Result<()>
    where
        A: tokio::net::ToSocketAddrs + std::fmt::Display,
    {
        let name = self.state.config.app_name.clone();
        let router = self.with_defaults().into_router();
        serve_router_on(name, addr, router).await
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

pub async fn serve_router(app_name: String, addr: SocketAddr, router: Router) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!("{app_name} listening on http://{addr}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    info!("{app_name} stopped");
    Ok(())
}

pub async fn serve_router_on<A>(app_name: String, addr: A, router: Router) -> Result<()>
where
    A: tokio::net::ToSocketAddrs + std::fmt::Display,
{
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    if let Ok(la) = listener.local_addr() {
        info!("{app_name} listening on http://{la}");
    } else {
        info!("{app_name} listening on http://{addr}");
    }
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    info!("{app_name} stopped");
    Ok(())
}

async fn shutdown_signal() {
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
}

/// Match an HTTP `Origin` header value against an exact origin or a subdomain wildcard pattern
/// such as `"https://*.kiri.local"` or `"*.kiri.local"`.
///
/// Enforces strict dot-boundary checks so `"https://evil-kiri.local"` never matches `"https://*.kiri.local"`.
pub fn origin_matches_pattern(origin: &str, pattern: &str) -> bool {
    let origin = origin.trim();
    let pattern = pattern.trim();
    if origin.is_empty() || pattern.is_empty() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    if origin.eq_ignore_ascii_case(pattern) {
        return true;
    }

    let Some((orig_scheme, orig_rest)) = origin.split_once("://") else {
        return false;
    };
    let orig_host = orig_rest.split(':').next().unwrap_or(orig_rest);

    if let Some((pat_scheme, pat_rest)) = pattern.split_once("://") {
        if !orig_scheme.eq_ignore_ascii_case(pat_scheme) {
            return false;
        }
        if let Some(suffix) = pat_rest.strip_prefix("*.") {
            // Require at least one non-empty subdomain label before `.{suffix}`
            return orig_host.len() > suffix.len() + 1
                && orig_host
                    .to_ascii_lowercase()
                    .ends_with(&format!(".{}", suffix.to_ascii_lowercase()));
        }
        return false;
    }

    if let Some(suffix) = pattern.strip_prefix("*.") {
        return orig_host.len() > suffix.len() + 1
            && orig_host
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", suffix.to_ascii_lowercase()));
    }

    false
}

#[cfg(test)]
mod kiri_cors_tests {
    use super::*;

    #[test]
    fn test_kiri_local_wildcard_origin_matching_enforces_dot_boundary() {
        assert!(origin_matches_pattern(
            "https://myapp_web.kiri.local",
            "https://*.kiri.local"
        ));
        assert!(origin_matches_pattern(
            "https://api.myapp.kiri.local:8443",
            "https://*.kiri.local"
        ));
        assert!(!origin_matches_pattern(
            "http://myapp.kiri.local",
            "https://*.kiri.local"
        ));
        // Must reject spoofed suffix without dot boundary!
        assert!(!origin_matches_pattern(
            "https://evil-kiri.local",
            "https://*.kiri.local"
        ));
        assert!(!origin_matches_pattern(
            "https://kiri.local",
            "https://*.kiri.local"
        ));
    }
}
