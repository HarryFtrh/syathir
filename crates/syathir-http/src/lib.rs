#![forbid(unsafe_code)]

pub mod acme;
pub mod app;
#[cfg(feature = "barcode")]
pub mod barcode;
pub mod cache_control;
#[cfg(feature = "rfc-extras")]
pub mod cache_status;
#[cfg(feature = "client")]
pub mod client;
pub mod client_cert;
#[cfg(feature = "rfc-extras")]
pub mod client_hints;
pub mod contract;
pub mod csrf;
pub mod drain;
#[cfg(feature = "rfc-extras")]
pub mod early_data;
pub mod embedded;
pub mod etag;
pub mod export;
#[cfg(feature = "graphql")]
pub mod graphql;
#[cfg(feature = "grpc")]
pub mod grpc;
pub mod health;
#[cfg(feature = "rfc-extras")]
pub mod http_signatures;
#[cfg(feature = "i18n")]
pub mod i18n;
pub mod idempotency;
#[cfg(feature = "import")]
pub mod import;
pub mod limiter;
pub mod maintenance;
pub mod middleware;
pub mod openapi_ui;
pub mod ops;
pub mod ops_ui;
pub mod pagination;
pub mod problem;
#[cfg(feature = "rfc-extras")]
pub mod proxy_status;
pub mod range;
pub mod realtime;
#[cfg(feature = "rfc-extras")]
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
#[cfg(feature = "rfc-extras")]
pub mod structured_fields;
pub mod telemetry;
#[cfg(feature = "validation")]
pub mod validation;
pub mod versioning;

pub use export::{csv, ndjson};
pub use realtime::{broadcast, sse, ws};

#[cfg(feature = "inertia")]
pub mod inertia;
#[cfg(feature = "module")]
pub mod module;
#[cfg(feature = "view")]
pub mod view;

pub use acme::{acme_challenge_router, AcmeChallengeStore, AcmeConfig};
pub use app::{serve_router, serve_router_on, static_mime_for_ext, App};
#[cfg(feature = "barcode")]
pub use barcode::{png_response, svg_response, Barcode, BarcodeKind, EcLevel, QrCode};
pub use cache_control::{CacheControl, WithCacheControl};
#[cfg(feature = "rfc-extras")]
pub use cache_status::{CacheStatus, WithCacheStatus, HEADER_CACHE_STATUS};
#[cfg(feature = "client")]
pub use client::{
    CircuitBreaker, CircuitState, Http, HttpClient, HttpClientError, HttpFake, HttpResponse,
    RecordedRequest,
};
pub use client_cert::{
    ClientCert, MaybeClientCert, RequireClientCert, HEADER_CLIENT_CERT, HEADER_CLIENT_CERT_CHAIN,
};
#[cfg(feature = "rfc-extras")]
pub use client_hints::{
    client_hints_middleware, ClientHints, HEADER_ACCEPT_CH, HEADER_SEC_CH_DPR, HEADER_SEC_CH_UA,
    HEADER_SEC_CH_UA_MOBILE, HEADER_SEC_CH_UA_PLATFORM, HEADER_SEC_CH_VIEWPORT_WIDTH,
};
pub use contract::{Contract, ContractRejection, DomainEvent, ServiceContract};
pub use drain::{connection_drain_middleware, ConnectionDrainState};
#[cfg(feature = "rfc-extras")]
pub use early_data::{early_data_middleware, EarlyData, HEADER_EARLY_DATA};
pub use embedded::EmbeddedAssets;
pub use etag::{compute_etag, etag_middleware, matches_if_none_match};
pub use export::csv::{csv_response, csv_stream, CsvBuilder, CsvStream};
pub use export::document::{xlsx_response, PageSize, PrintDocument, XlsxBuilder, XlsxCell};
pub use export::ndjson::{Ndjson, NdjsonStream, JSONLINES_MIME, NDJSON_MIME};
#[cfg(all(feature = "pdf", feature = "client"))]
pub use export::pdf::GotenbergPdfRenderer;
#[cfg(feature = "pdf")]
pub use export::pdf::{pdf_response, PdfDocument, PdfPageSize};
#[cfg(feature = "graphql")]
pub use graphql::{
    apply_graphql_limits, async_graphql, async_graphql_axum, build_graphql_router, graphql_router,
    GraphQlConfig,
};
#[cfg(feature = "grpc")]
pub use grpc::{
    extract_grpc_scopes, extract_grpc_traceparent, serve_grpc_with_tasks, tonic, GrpcServerConfig,
};
pub use health::{
    comprehensive_health_handler, liveness_probe_handler, readiness_probe_handler, ComponentHealth,
    HealthCheckRegistry, HealthReport, HealthStatus, HEALTH_JSON_MIME,
};
#[cfg(feature = "rfc-extras")]
pub use http_signatures::{
    HttpMessageSigner, SignatureReplayGuard, DEFAULT_SIGNATURE_TOLERANCE_SECS, HEADER_SIGNATURE,
    HEADER_SIGNATURE_INPUT,
};
#[cfg(feature = "import")]
pub use import::{
    parse_csv, parse_csv_bytes, parse_xlsx, CsvImportOptions, CsvSheet, XlsxImportOptions,
    XlsxSheet, XlsxWorkbook,
};
pub use limiter::{
    rate_limit_middleware, tiered_rate_limit_middleware, FailurePolicy, KeyExtractor, Limiter,
    LimiterDriver, MemoryLimiter, RateLimitStatus, RateLimitTier, TierResolver, TieredLimiter,
};
pub use maintenance::{maintenance_middleware, MaintenanceConfig, MaintenancePayload};
pub use middleware::{
    log_request, request_id_middleware, security_headers_middleware, w3c_trace_context_middleware,
    RequestId, W3cBaggage, W3cTraceContext, HEADER_BAGGAGE, HEADER_REQUEST_ID, HEADER_TRACEPARENT,
    HEADER_TRACESTATE,
};
pub use openapi_ui::{
    render_scalar_html, render_swagger_html, OpenApiBuilder, OpenApiOperation, OpenApiParam,
    OpenApiParamIn, OpenApiResponse, OpenApiSchema,
};
pub use ops::{is_sensitive_env_key, ops_router, OpsConfig};
pub use ops_ui::{
    ops_dashboard_router, OpsCircuitItem, OpsDashboardConfig, OpsDashboardProvider,
    OpsDashboardSnapshot, OpsFlagItem,
};
pub use pagination::{PaginatedResponse, PaginationMeta, PaginationParams, SortDirection};
pub use problem::{InvalidParam, ProblemDetails, PROBLEM_JSON_MIME};
#[cfg(feature = "rfc-extras")]
pub use proxy_status::{ProxyStatus, ProxyStatusError, WithProxyStatus, HEADER_PROXY_STATUS};
pub use range::{
    serve_file_with_range, ByteRange, ContentDisposition, DispositionType, FileResponse,
    ACCEPT_RANGES_BYTES, HEADER_RANGE,
};
#[cfg(feature = "redis")]
pub use realtime::broadcast::RedisBroadcastClusterDriver;
pub use realtime::broadcast::{
    BroadcastClusterDriver, BroadcastHub, BroadcastMessage, ClusterEnvelope,
};
pub use realtime::presence::{PresenceDiff, PresenceMember, PresenceTracker};
pub use realtime::protocol::{
    serve_realtime_ws_stream, RealtimeCommand, RealtimeServerFrame, RealtimeSession,
};
pub use realtime::sse::{
    sse_with_replay, LastEventId, SseEvent, SseReplayBuffer, SseStream, HEADER_LAST_EVENT_ID,
};
pub use realtime::ws::{
    compute_accept_key, decode_client_frame, decode_frame, encode_frame, read_frame,
    validate_handshake, validate_handshake_with_origins, write_frame, Message as WsMessage,
    MessageAssembler, WebSocketHub, WsError,
};
#[cfg(feature = "rfc-extras")]
pub use reporting::{
    browser_reports_handler, BrowserReport, BrowserReportSink, HEADER_REPORTING_ENDPOINTS,
    REPORTS_JSON_MIME,
};
pub use resource::{Resource, ResourceObject};
pub use robots::{
    render_sitemap_xml, robots_txt_router, sitemap_xml_router, RobotsConfig, RobotsGroup,
    SitemapUrl,
};
pub use security::{escape_html, safe_upload_headers, validate_upload_bytes, ValidatedUpload};
pub use security_txt::{security_txt_router, SecurityTxtConfig};
pub use server_timing::{
    server_timing_middleware, ServerTiming, ServerTimingMetric, HEADER_SERVER_TIMING,
};
pub use sign::{
    signed_middleware, verify_standard_webhook_middleware, StandardWebhookConfig, UrlSigner,
    ValidSignature, WebhookReplayGuard, WebhookVerifier, HEADER_WEBHOOK_ID,
    HEADER_WEBHOOK_SIGNATURE, HEADER_WEBHOOK_TIMESTAMP, SIGNED_URL_EXPIRES_PARAM,
    SIGNED_URL_SIGNATURE_PARAM,
};
#[cfg(feature = "rfc-extras")]
pub use structured_fields::{SfDictionary, SfItem, SfList, SfParser, SfValue};
pub use telemetry::{metrics_handler, metrics_middleware, MetricsRegistry, DEFAULT_BUCKETS};
pub use versioning::{api_version_middleware, ApiVersion, ApiVersionConfig, ApiVersionStrategy};

pub use axum;
pub use axum::body::{Body, Bytes};
pub use axum::extract::{
    ConnectInfo, Extension, Form, FromRequest, FromRequestParts, MatchedPath, Multipart,
    OriginalUri, Path, Query, RawQuery, Request, State,
};
pub use axum::http;
pub use axum::http::request::Parts as RequestParts;
pub use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
pub use axum::middleware::{from_fn, from_fn_with_state, Next};
pub use axum::response::{AppendHeaders, Html, IntoResponse, Redirect, Response};
pub use axum::{Json, Router};
pub use futures_util;

pub use csrf::{csrf_middleware, CsrfConfig, CsrfProtection, CsrfToken};
pub use idempotency::{
    idempotency_middleware, AppBodyLimit, IdempotencyRecord, IdempotencyStore,
    DEFAULT_IDEMPOTENCY_TTL_SECS,
};
pub use response::{
    bad_request, conflict, created, forbidden, internal_error, no_content, not_found, ok,
    resolve_request_client_ip, unauthorized, unprocessable, ApiError, ApiResponse, ApiResult,
    ClientIp, CreatedResult, HttpResult, Inject, OptionApiExt, ResultApiExt,
};
pub use routing::{
    any, delete, get, head, options, patch, post, put, trace, GrantedPermissions, MethodFilter,
    MethodRouter, Route, RouteEntry, RouteGroup,
};
pub use scope::{
    query_scope_middleware, subdomain_scope_middleware, trusted_headers_scope_middleware,
    BranchScope, IsolationScopes, LocationContext, LocationScope, OptionalLocationContext,
    OptionalScopeContext, OptionalTenantContext, OrganizationScope, QueryScope, ScopeContext,
    ScopeMarker, ServiceMeshScope, SubdomainScope, SubdomainTenancyConfig, TenantContext,
    TenantScope, TrustedScopeHeaders, WorkspaceScope,
};
