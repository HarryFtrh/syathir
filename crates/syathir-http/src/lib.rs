//! HTTP layer built on Axum — ergonomic application entrypoint.

#![forbid(unsafe_code)]

pub mod acme;
pub mod app;
pub mod cache_control;
pub mod cache_status;
#[cfg(feature = "client")]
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
pub use app::{serve_router, serve_router_on, App};
#[cfg(feature = "redis")]
pub use realtime::broadcast::RedisBroadcastClusterDriver;
pub use realtime::broadcast::{
    BroadcastClusterDriver, BroadcastHub, BroadcastMessage, ClusterEnvelope,
};
pub use realtime::presence::{PresenceDiff, PresenceMember, PresenceTracker};
pub use realtime::protocol::{
    serve_realtime_ws_stream, RealtimeCommand, RealtimeServerFrame, RealtimeSession,
};
pub use cache_control::{CacheControl, WithCacheControl};
pub use cache_status::{CacheStatus, WithCacheStatus, HEADER_CACHE_STATUS};
#[cfg(feature = "client")]
pub use client::{
    CircuitBreaker, CircuitState, Http, HttpClient, HttpClientError, HttpFake, HttpResponse,
    RecordedRequest,
};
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
