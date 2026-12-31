#![forbid(unsafe_code)]

mod boot;
#[cfg(feature = "services")]
mod jobs;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use tracing;

#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "services")]
    pub use async_trait;
    pub use serde_json;
    pub use tokio;
}

#[cfg(feature = "macros")]
pub use syathir_macros as macros;
#[cfg(feature = "macros")]
pub use syathir_macros::{
    controller, job, main, ApiResource, FromQueryResult, FromRow, OpenApiSchema, Record,
};

#[cfg(feature = "auth")]
pub use syathir_auth as auth;
#[cfg(feature = "auth")]
pub use syathir_auth::{
    define_policy, try_generate_secure_token, Authorized, Gate, MemoryTotpStore, OAuthStateStore,
    Policy, PolicyRule, RbacPolicy, TotpStore, UserTotpState,
};
#[cfg(feature = "passkey")]
pub use syathir_auth::{MemoryPasskeyStore, PasskeyRecord, PasskeyStore};
#[cfg(feature = "auth")]
pub use syathir_auth::{RbacSeedReport, RbacSeeder};
pub use syathir_core as core;
pub use syathir_core::{
    derive_domain_key, derive_domain_key_hex, DomainKeyRing, KeyDomain, VERSION,
};
#[cfg(any(feature = "services", feature = "orm"))]
pub mod audit {
    #[cfg(feature = "orm")]
    pub use syathir_orm::{AuditLog, AuditLogger, Auditable};
    #[cfg(feature = "services")]
    pub use syathir_services::audit_sink::AuditFileSink;
}
pub use syathir_http as http;
pub use syathir_http::define_routes;
#[cfg(feature = "inertia")]
pub use syathir_http::inertia;
pub use syathir_http::module;
pub use syathir_http::resource;
pub use syathir_http::security;
pub use syathir_http::sign;
#[cfg(feature = "validation")]
pub use syathir_http::validation;
#[cfg(feature = "validation")]
pub use syathir_http::validation::{
    validate_finite_f64, validate_non_negative_f64, validate_positive_f64, validate_positive_id,
    validate_regex_once, validator, FormReq, FormRequest, FormRequestRejection, PathId, Regex,
    Validate, Validated, ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery,
    ValidationBag, ValidationError, ValidationErrors, ValidationRejection,
};
#[cfg(feature = "view")]
pub use syathir_http::view;
#[cfg(all(feature = "documents", feature = "http-client"))]
pub use syathir_http::GotenbergPdfRenderer;
pub use syathir_http::{
    csv_response, csv_stream, xlsx_response, CsvBuilder, CsvStream, OpenApiBuilder,
    OpenApiOperation, OpenApiParam, OpenApiParamIn, OpenApiResponse, OpenApiSchema, PageSize,
    PrintDocument, XlsxBuilder, XlsxCell,
};
#[cfg(feature = "documents")]
pub use syathir_http::{
    parse_csv, parse_csv_bytes, parse_xlsx, pdf_response, png_response, svg_response, Barcode,
    BarcodeKind, CsvImportOptions, CsvSheet, EcLevel, PdfDocument, PdfPageSize, QrCode,
    XlsxImportOptions, XlsxSheet, XlsxWorkbook,
};
#[cfg(feature = "http-client")]
pub use syathir_http::{CircuitBreaker, CircuitState, Http, HttpClient, HttpFake};
#[cfg(feature = "orm")]
pub use syathir_orm as orm;
#[cfg(feature = "orm")]
pub use syathir_orm::{
    blind_index, decrypt_field, decrypt_field_with_aad, decrypt_field_with_aad_or_legacy,
    decrypt_field_with_aad_strict, encrypt_field, encrypt_field_with_aad, is_encrypted_field,
    EncryptionKeyring,
};
#[cfg(all(feature = "orm", feature = "postgres"))]
pub use syathir_orm::{
    build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
};
#[cfg(feature = "orm")]
pub use syathir_orm::{
    create_materialized_view_sql, create_range_partition, create_range_partition_sql,
    create_range_partition_table_sql, drop_materialized_view_sql, drop_partition,
    drop_partition_sql, fields, lint_migration_sql, migration, params, preload_belongs_to,
    preload_has_many, preload_many_to_many, refresh_materialized_view,
    refresh_materialized_view_sql, Blueprint, Column, ColumnDef, CompatibleParam, CursorPage,
    CursorPoint, CursorQuery, DbExec, FromRow as FromRowTrait, FromRowValue, GlobalScope,
    IntoParam, IntoParams, KeysetPage, Migration, MigrationWarning, ModelQuery, NPlusOneAlert,
    Page, ProfilerReport, QueryBuilder, QueryProfiler, QueryRecord, Record as RecordTrait, Row,
    RowExt, RustMigrator, Schema, SchemaStatement, ScopedDb, ScopedTx, SimplePage, SqlExt, Tx,
    WhereGroup, MAX_PER_PAGE,
};
#[cfg(all(feature = "services", feature = "redis"))]
pub use syathir_services::feature::{RedisFeatureDriver, DEFAULT_REDIS_FEATURE_PREFIX};
#[cfg(feature = "services")]
pub use syathir_services::{
    feature,
    feature::{
        DatabaseFeatureDriver, Feature, FeatureDriver, FeatureFake, FeatureManager,
        MemoryFeatureDriver, DEFAULT_FEATURE_TABLE,
    },
    mail, notify, queue, schedule, storage, workflow,
};

#[cfg(feature = "auth")]
pub use boot::AppAuthExt;
#[cfg(feature = "telemetry")]
pub use boot::AppTelemetryExt;
#[cfg(feature = "services")]
pub use boot::{
    AppAuditExt, AppCacheExt, AppEventExt, AppFeatureExt, AppLimiterExt, AppMailExt, AppNotifyExt,
    AppQueueExt, AppScheduleExt, AppSearchExt, AppStorageExt,
};
pub use boot::{AppBootExt, AppCoreExt, AppI18nExt, BootOptions};
#[cfg(feature = "orm")]
pub use boot::{AppDatabaseExt, RouteGroupAutoCrudExt};
#[cfg(feature = "inertia")]
pub use boot::{AppInertiaExt, AppViewExt};

pub async fn boot() -> core::Result<syathir_http::App> {
    <syathir_http::App as AppBootExt>::boot().await
}

pub async fn boot_with_config(config: core::AppConfig) -> core::Result<syathir_http::App> {
    <syathir_http::App as AppBootExt>::boot_with_config(config).await
}

pub async fn boot_with_options(
    config: core::AppConfig,
    options: BootOptions,
) -> core::Result<syathir_http::App> {
    <syathir_http::App as AppBootExt>::boot_with_options(config, options).await
}

pub async fn run(routes: impl Into<syathir_http::Router>) -> core::Result<()> {
    boot().await?.merge(routes.into()).serve().await
}

#[cfg(feature = "services")]
pub use jobs::enqueue;
pub use syathir_http::cache_control::swr_cache_control_middleware;
#[cfg(feature = "services")]
pub use syathir_services::cache;
#[cfg(feature = "services")]
pub use syathir_services::cache::DatabaseDriver as DatabaseCacheDriver;
#[cfg(all(feature = "services", feature = "redis"))]
pub use syathir_services::cache::RedisDriver;
#[cfg(feature = "services")]
pub use syathir_services::cache::{
    Cache, CacheDriver, CacheEntry, CacheFake, MemoryDriver, SingleFlight, TaggedCache,
};

pub use syathir_core::contract::DomainEvent;
pub use syathir_core::{
    current_timestamp_ms, current_trace_context, current_trace_headers, env_bool, env_or,
    env_parse, env_required, load_layered_config_files, parse_layered_toml, with_trace_context,
    ActiveTrace, AppConfig, AppState, AuthConfig, CacheConfig, CorsConfig, DatabaseConfig,
    I18nConfig, IsolationScopes, LimiterConfig, MailConfig, QueueConfig, Result, SearchConfig,
    ServerConfig, ServiceContainer, StorageConfig, SyathirError, UuidV7, W3cBaggage,
    W3cTraceContext,
};
pub use syathir_http::axum;
pub use syathir_http::contract::{Contract, ServiceContract};
pub use syathir_http::define_module;
pub use syathir_http::module::{AppContracts, AppModules, ContractRejection, Module};
pub use syathir_http::{
    any, delete, embed_assets, get, head, is_sensitive_env_key, ndjson, ops_router, options, patch,
    post, put, render_sitemap_xml, robots_txt_router, serve_file_with_range, serve_router,
    serve_router_on, signed_middleware, sitemap_xml_router, static_mime_for_ext, trace,
    verify_standard_webhook_middleware, AcmeChallengeStore, AcmeConfig, App, Body, ByteRange,
    Bytes, ClientCert, ConnectInfo, ContentDisposition, DispositionType, EmbeddedAssets, Extension,
    FileResponse, Form, FromRequest, FromRequestParts, HeaderMap, HeaderName, HeaderValue, Html,
    HttpResult, Inject, IntoResponse, Json, MatchedPath, MaybeClientCert, Method, MethodFilter,
    MethodRouter, Ndjson, NdjsonStream, Next, OpsConfig, OptionApiExt, OriginalUri,
    PaginationParams, Path, Query, RawQuery, Redirect, Request, RequestParts, RequireClientCert,
    Resource, ResourceObject, Response, ResultApiExt, RobotsConfig, RobotsGroup, Route, RouteGroup,
    Router, SecurityTxtConfig, SitemapUrl, SortDirection, StandardWebhookConfig, State, StatusCode,
    Uri, UrlSigner, ValidSignature, WebhookReplayGuard, WebhookVerifier, ACCEPT_RANGES_BYTES,
    HEADER_CLIENT_CERT, HEADER_CLIENT_CERT_CHAIN, HEADER_RANGE, JSONLINES_MIME, NDJSON_MIME,
};
pub use syathir_http::{
    HttpMessageSigner, SfDictionary, SfItem, SfList, SfParser, SfValue, HEADER_SIGNATURE,
    HEADER_SIGNATURE_INPUT,
};
#[cfg(feature = "services")]
pub use syathir_services::search;
#[cfg(feature = "meilisearch")]
pub use syathir_services::search::MeilisearchEngine;
#[cfg(feature = "services")]
pub use syathir_services::search::{
    DatabaseEngine, DeleteDocumentsJob, FlushIndexJob, IndexDocumentsJob, MemoryEngine,
    RawSearchResult, Search, SearchDocument, SearchEngine, SearchFake, SearchHit, SearchQuery,
    SearchResult, Searchable,
};
#[cfg(feature = "elasticsearch")]
pub use syathir_services::search::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(feature = "opensearch")]
pub use syathir_services::search::{OpenSearchAuth, OpenSearchEngine};

#[cfg(feature = "telemetry")]
pub use syathir_http::telemetry;
#[cfg(feature = "telemetry")]
pub use syathir_http::telemetry::{
    init_subscriber, inspector_dashboard, inspector_middleware, inspector_routes, metrics_handler,
    metrics_middleware, request_id_middleware, Inspector, InspectorConfig, InspectorEntry,
    InspectorSummary, LogFormat, MetricsRegistry, RequestId, TelemetryConfig, REQUEST_ID_HEADER,
};

#[cfg(feature = "services")]
pub use syathir_services::limiter;
#[cfg(feature = "services")]
pub use syathir_services::limiter::DatabaseLimiter;
#[cfg(all(feature = "services", feature = "redis"))]
pub use syathir_services::limiter::RedisLimiter;
#[cfg(feature = "services")]
pub use syathir_services::limiter::{
    rate_limit_middleware, KeyExtractor, Limiter, LimiterDriver, MemoryLimiter, RateLimitStatus,
};

#[cfg(feature = "services")]
pub use syathir_services::event;
#[cfg(feature = "services")]
pub use syathir_services::event::{
    set_queued_event_dispatcher, Event, EventBus, EventFake, Listener, QueuedEventDispatcher,
    QueuedEventJob, ShouldQueue,
};

#[cfg(feature = "orm")]
pub use syathir_orm::seeder;
#[cfg(feature = "orm")]
pub use syathir_orm::seeder::{DatabaseSeeder, Factory, FactoryInsert, Faker, Seeder};

pub use syathir_http::i18n;
pub use syathir_http::i18n::{
    format_currency, format_int, format_number, locale_middleware, parse_accept_language, Locale,
    Translator,
};

#[cfg(feature = "graphql")]
pub use syathir_http::graphql::{
    apply_graphql_limits, async_graphql, async_graphql_axum, build_graphql_router, graphql_router,
    GraphQlConfig,
};
#[cfg(feature = "grpc")]
pub use syathir_http::grpc::{
    extract_grpc_scopes, extract_grpc_traceparent, serve_grpc_with_tasks, tonic, GrpcServerConfig,
};
pub use syathir_http::{
    ops_dashboard_router, OpsCircuitItem, OpsDashboardConfig, OpsDashboardProvider,
    OpsDashboardSnapshot, OpsFlagItem,
};
#[cfg(feature = "services")]
pub use syathir_services::circuit_breaker::{
    CircuitBreakerConfig, CircuitBreakerRegistry, CircuitBreakerSnapshot, ServiceCircuitBreaker,
    ServiceCircuitState,
};
#[cfg(feature = "services")]
pub use syathir_services::entitlement::{
    EntitlementManager, EntitlementStore, MemoryEntitlementStore, PaymentEvent, PaymentEventKind,
    PaymentWebhookVerifier, Plan, QuotaLimit, UsageReport,
};
#[cfg(feature = "services")]
pub use syathir_services::lock::{
    DistributedLock, LockBackend, LockGuard, LockLease, MemoryLockBackend,
};
#[cfg(all(feature = "services", feature = "orm"))]
pub use syathir_services::retention::{RetentionReport, RetentionRule, RetentionRunner};
#[cfg(feature = "services")]
pub use syathir_services::state_machine::{
    ApprovalAuditEntry, ApprovalChain, ApprovalDecision, ApprovalStatus, ApprovalStep,
    StateMachine, TransitionAudit,
};

pub mod prelude;
