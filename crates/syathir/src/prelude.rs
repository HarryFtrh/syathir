/// Lean prelude with only core, low-collision symbols (`App`, `AppConfig`, `AppState`,
/// `Result`, `SyathirError`, Axum HTTP primitives, and core ORM types).
pub mod minimal {
    pub use axum::{
        extract::{Extension, Path, Query, State},
        http::{HeaderMap, StatusCode},
        response::{IntoResponse, Response},
        routing::{delete, get, patch, post, put},
        Json, Router,
    };
    pub use syathir_core::{AppConfig, AppState, Env, Result, SyathirError};
    pub use syathir_http::App;
    #[cfg(feature = "orm")]
    pub use syathir_orm::{Db, DbExec, GlobalScope, QueryBuilder, Record, ScopedDb, ScopedTx, Tx};
}

#[cfg(all(feature = "queue", feature = "schedule"))]
pub use crate::enqueue;
#[cfg(feature = "auth")]
pub use crate::AppAuthExt;
#[cfg(feature = "cache")]
pub use crate::AppCacheExt;
pub use crate::AppCoreExt;
#[cfg(feature = "event")]
pub use crate::AppEventExt;
#[cfg(feature = "feature")]
pub use crate::AppFeatureExt;
#[cfg(feature = "i18n")]
pub use crate::AppI18nExt;
#[cfg(feature = "inertia")]
pub use crate::AppInertiaExt;
#[cfg(feature = "limiter")]
pub use crate::AppLimiterExt;
#[cfg(feature = "mail")]
pub use crate::AppMailExt;
#[cfg(feature = "notify")]
pub use crate::AppNotifyExt;
#[cfg(feature = "queue")]
pub use crate::AppQueueExt;
#[cfg(feature = "schedule")]
pub use crate::AppScheduleExt;
#[cfg(feature = "search")]
pub use crate::AppSearchExt;
#[cfg(feature = "storage")]
pub use crate::AppStorageExt;
#[cfg(feature = "telemetry")]
pub use crate::AppTelemetryExt;
#[cfg(feature = "view")]
pub use crate::AppViewExt;
pub use crate::{
    current_trace_context, current_trace_headers, env_bool, env_or, env_parse, env_required,
    with_trace_context, ActiveTrace, AppConfig, AuthConfig, CacheConfig, CorsConfig,
    DatabaseConfig, I18nConfig, LimiterConfig, MailConfig, QueueConfig, Result, SearchConfig,
    ServerConfig, ServiceContainer, StorageConfig, SyathirError, UuidV7, W3cBaggage,
    W3cTraceContext,
};
#[cfg(feature = "orm")]
pub use crate::{AppDatabaseExt, RouteGroupAutoCrudExt};

#[cfg(feature = "rfc-extras")]
pub use syathir_http::{
    browser_reports_handler, client_hints_middleware, early_data_middleware, BrowserReport,
    CacheStatus, ClientHints, EarlyData, HttpMessageSigner, ProxyStatus, ProxyStatusError,
    SfDictionary, SfItem, SfList, SfParser, SfValue, WithCacheStatus, WithProxyStatus,
    HEADER_ACCEPT_CH, HEADER_CACHE_STATUS, HEADER_EARLY_DATA, HEADER_PROXY_STATUS,
    HEADER_REPORTING_ENDPOINTS, HEADER_SIGNATURE, HEADER_SIGNATURE_INPUT, REPORTS_JSON_MIME,
};

#[cfg(feature = "module")]
pub use crate::{
    define_module, AppContracts, AppModules, Contract, ContractRejection, DomainEvent, Module,
    ServiceContract,
};

#[cfg(all(feature = "auth", feature = "redis-auth"))]
pub use syathir_auth::RedisTokenStore;
#[cfg(feature = "auth")]
pub use syathir_auth::{
    auth_router, bearer_auth, build_clear_session_cookie, build_session_cookie, define_policy,
    extract_session_token, generate_email_verification_token, generate_magic_link_token,
    generate_reset_token, hash_password, require_active_user, require_auth, require_verified_email,
    verify_email_verification_token, verify_magic_link_token, verify_password, verify_reset_token,
    Argon2Hasher, Auth, AuthUser, Authorizable, Authorized, Credentials, CurrentUser,
    DeviceSession, Gate, Hasher, ImpersonationAuditEvent, ImpersonationContext, JwksKey, JwksSet,
    LoginThrottler, MaybeUser, MemoryTokenStore, MemoryUserProvider, PermissionSpec, Policy,
    PolicyRule, RbacPolicy, RequirePermission, RequireRole, RoleSpec, SessionRegistry,
    ThrottleConfig, TokenStore, Totp, User, UserProvider, UserRecord, SESSION_COOKIE_NAME,
};
#[cfg(feature = "auth")]
pub use syathir_auth::{
    require_permission, AbacContext, AbacRule, RecoveryCodeSet, RefreshTokenStore, TokenPair,
};
#[cfg(feature = "passkey")]
pub use syathir_auth::{
    verify_webauthn_assertion, MemoryPasskeyStore, PasskeyRecord, PasskeyStore,
};
#[cfg(all(feature = "auth", feature = "database-auth"))]
pub use syathir_auth::{
    DatabaseRbacStore, DatabaseTokenStore, DatabaseUserProvider, EffectivePermissions,
    DEFAULT_USER_TABLE,
};
#[cfg(all(feature = "auth", feature = "oauth"))]
pub use syathir_auth::{OAuth, SocialProvider, SocialUser};
pub use syathir_http::cache_control::swr_cache_control_middleware;
#[cfg(feature = "audit-sink")]
pub use syathir_services::audit_sink::AuditFileSink;
#[cfg(all(feature = "cache", feature = "database-cache"))]
pub use syathir_services::cache::DatabaseDriver as DatabaseCacheDriver;
#[cfg(all(feature = "cache", feature = "redis-cache"))]
pub use syathir_services::cache::RedisDriver;
#[cfg(feature = "cache")]
pub use syathir_services::cache::{
    Cache, CacheDriver, CacheEntry, CacheFake, MemoryDriver, SingleFlight, TaggedCache,
};
#[cfg(all(feature = "feature", feature = "database-feature"))]
pub use syathir_services::feature::{DatabaseFeatureDriver, DEFAULT_FEATURE_TABLE};
#[cfg(all(feature = "feature", feature = "redis-feature"))]
pub use syathir_services::feature::{RedisFeatureDriver, DEFAULT_REDIS_FEATURE_PREFIX};

pub use syathir_core::config::Env;
#[cfg(feature = "i18n")]
pub use syathir_http::i18n::{
    format_currency, format_int, format_number, locale_middleware, parse_accept_language, Locale,
    Translator,
};
#[cfg(feature = "inertia")]
pub use syathir_http::inertia::{
    Inertia, InertiaConfig, InertiaError, InertiaPage, InertiaResponse, InertiaSharedProps,
};
pub use syathir_http::{
    any, api_version_middleware, bad_request, conflict, connection_drain_middleware, created,
    csv_response, define_routes, delete, forbidden, from_fn, from_fn_with_state, get, head, header,
    internal_error, ndjson, no_content, not_found, ok, options, patch, post, put,
    render_scalar_html, render_sitemap_xml, render_swagger_html, robots_txt_router,
    serve_realtime_ws_stream, serve_router, serve_router_on, signed_middleware, sitemap_xml_router,
    static_mime_for_ext, trace, unauthorized, unprocessable, xlsx_response, AcmeChallengeStore,
    AcmeConfig, ApiError, ApiResponse, ApiResult, ApiVersion, ApiVersionConfig, ApiVersionStrategy,
    App, AppendHeaders, Body, BranchScope, BroadcastHub, BroadcastMessage, ByteRange, Bytes,
    CacheControl, ClientCert, ClientIp, ComponentHealth, ConnectInfo, ConnectionDrainState,
    ContentDisposition, CreatedResult, CsrfConfig, CsrfProtection, CsrfToken, CsvBuilder,
    DispositionType, Extension, FileResponse, Form, FromRequest, FromRequestParts,
    GrantedPermissions, HeaderMap, HeaderName, HeaderValue, HealthCheckRegistry, HealthReport,
    HealthStatus, Html, HttpResult, IdempotencyStore, Inject, IntoResponse, IsolationScopes, Json,
    LastEventId, LocationContext, LocationScope, MatchedPath, MaybeClientCert, Method,
    MethodFilter, MethodRouter, Multipart, Ndjson, NdjsonStream, Next, OpenApiSchema, OptionApiExt,
    OptionalLocationContext, OptionalScopeContext, OptionalTenantContext, OrganizationScope,
    OriginalUri, PageSize, PaginationParams, Path, PresenceDiff, PresenceMember, PresenceTracker,
    PrintDocument, Query, QueryScope, RawQuery, RealtimeCommand, RealtimeServerFrame,
    RealtimeSession, Redirect, Request, RequestParts, RequireClientCert, Response, ResultApiExt,
    RobotsConfig, RobotsGroup, Route, RouteGroup, Router, ScopeContext, ScopeMarker,
    SecurityTxtConfig, ServiceMeshScope, SitemapUrl, SortDirection, State, StatusCode,
    SubdomainScope, SubdomainTenancyConfig, TenantContext, TenantScope, TrustedScopeHeaders, Uri,
    ValidSignature, WebSocketHub, WithCacheControl, WorkspaceScope, WsMessage, XlsxBuilder,
    XlsxCell, ACCEPT_RANGES_BYTES, HEADER_CLIENT_CERT, HEADER_CLIENT_CERT_CHAIN,
    HEADER_LAST_EVENT_ID, HEADER_WEBHOOK_ID, HEADER_WEBHOOK_SIGNATURE, HEADER_WEBHOOK_TIMESTAMP,
    HEALTH_JSON_MIME, JSONLINES_MIME, NDJSON_MIME,
};
#[cfg(feature = "orm")]
pub use syathir_orm::{
    boot_database, boot_database_url, boot_sqlite, chrono, create_range_partition,
    default_migrator, default_seeder, drop_partition, fields, lint_migration_sql, migration_status,
    params, preload_belongs_to, preload_has_many, preload_many_to_many, preload_morph_many,
    refresh_materialized_view, rollback, AuditLog, AuditLogger, Auditable, Backend, Blueprint,
    Column, ColumnDef, CompatibleParam, ConnectionTrait, CursorPage, CursorPoint, CursorQuery,
    DatabaseBackend, DatabaseConnection, DatabaseTransaction, Db, DbErr, DbExec, DbManager,
    DbOptions, DbRule, Decimal, EagerSchema, ExecResult, FromQueryResult, FromRow, FromRowValue,
    GlobalScope, IntoParam, IntoParams, IsolationLevel, KeysetPage, MemoryStore, Migration,
    MigrationWarning, Migrator, Model, ModelQuery, NPlusOneAlert, Page, ProfilerReport,
    QueryBuilder, QueryProfiler, QueryRecord, QueryResult, Record, RelationKind, RelationSpec,
    ReplicatedDb, Row, RowExt, RustMigrator, Schema, SchemaStatement, ScopedDb, ScopedTx,
    SimplePage, SoftDeletable, SoftDeleteQuery, SqlBuilder, SqlExt, SqlSeeder, Statement,
    TransactionTrait, TryGetable, Tx, TxOptions, Uuid, Value, WhereGroup, MAX_PER_PAGE,
};
#[cfg(all(feature = "orm", feature = "clickhouse"))]
pub use syathir_orm::{
    ClickHouseClient, ClickHouseConfig, ClickHouseDdl, ClickHouseEngine, ClickHouseMigration,
    ClickHouseMigrator, ClickHouseQuery, ClickHouseTableBuilder,
};
#[cfg(feature = "orm")]
#[allow(deprecated)]
pub use syathir_orm::{Outbox, OutboxRelayReport};
#[cfg(all(feature = "event", feature = "database-queue"))]
pub use syathir_services::event::{DatabaseOutbox, DEFAULT_OUTBOX_TABLE};
#[cfg(feature = "event")]
pub use syathir_services::event::{
    Event, EventBus, EventFake, Listener, OutboxDispatchReport, OutboxMessage, QueuedEventJob,
    ShouldQueue,
};
#[cfg(all(feature = "limiter", feature = "database-limiter"))]
pub use syathir_services::limiter::DatabaseLimiter;
#[cfg(all(feature = "limiter", feature = "redis-limiter"))]
pub use syathir_services::limiter::RedisLimiter;
#[cfg(feature = "limiter")]
pub use syathir_services::limiter::{
    rate_limit_middleware, tiered_rate_limit_middleware, KeyExtractor, Limiter, LimiterDriver,
    MemoryLimiter, RateLimitStatus, RateLimitTier, TierResolver, TieredLimiter,
};
#[cfg(all(feature = "mail", feature = "smtp"))]
pub use syathir_services::mail::SmtpMailer;
#[cfg(all(feature = "mail", feature = "queue"))]
pub use syathir_services::mail::{register_mail_jobs, SendQueuedMailJob};
#[cfg(all(feature = "mail", feature = "http-client"))]
pub use syathir_services::mail::{HttpMailProvider, HttpMailer};
#[cfg(feature = "mail")]
pub use syathir_services::mail::{Mail, Mailable, Message, PendingMail, SmtpConfig};
#[cfg(all(feature = "notify", feature = "http-client"))]
pub use syathir_services::notify::channels::{
    HttpWebhookChannel, SlackChannel, TelegramChannel, WebhookDeliveryResult, WhatsAppChannel,
};
#[cfg(all(feature = "notify", feature = "database-notification"))]
pub use syathir_services::notify::SqlDatabaseChannel;
#[cfg(feature = "notify")]
pub use syathir_services::notify::{
    Channel, CustomChannel, DatabaseChannel, DatabaseNotification, LogDatabase, LogWebhookChannel,
    MemoryDatabase, MemoryWebhookChannel, Notifiable, Notification, Notifier, WebhookChannel,
};

#[cfg(all(feature = "orm", feature = "column-encryption"))]
pub use syathir_orm::{
    blind_index, decrypt_field, encrypt_field, is_encrypted_field, EncryptionKeyring,
};

pub use serde::{Deserialize, Serialize};
pub use serde_json::json;
#[cfg(all(feature = "orm", feature = "postgres"))]
pub use syathir_orm::{
    build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
};
pub use tracing;

#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "queue")]
    pub use async_trait;
    pub use serde_json;
    pub use tokio;
}
#[cfg(all(any(feature = "queue", feature = "schedule"), feature = "notify"))]
pub use syathir_services::alerts::NotifierAlertSink;
#[cfg(all(any(feature = "queue", feature = "schedule"), feature = "http-client"))]
pub use syathir_services::alerts::WebhookAlertSink;
#[cfg(any(feature = "queue", feature = "schedule"))]
pub use syathir_services::alerts::{
    AlertEvent, AlertKind, AlertSeverity, AlertSource, CallbackAlertSink, InMemoryAlertSink,
    ScheduleAlertSink, TracingAlertSink,
};
#[cfg(all(feature = "queue", feature = "database-queue"))]
pub use syathir_services::queue::DatabaseQueue;
#[cfg(all(feature = "queue", feature = "redis-queue"))]
pub use syathir_services::queue::RedisQueue;
#[cfg(feature = "queue")]
pub use syathir_services::queue::{
    decrypt_payload_or_plain, encrypt_payload, is_encrypted_payload, FailedJob, Job, JobBatch,
    JobChain, JobDispatchExt, JobMetadata, JobPayload, JobRegistry, MemoryQueue, PoolSnapshot,
    Queue, QueueStats, SupervisorRegistry, ThrottlesExceptions, WithoutOverlapping, Worker,
    WorkerPoolConfig, WorkerSupervisor,
};
#[cfg(any(feature = "queue", feature = "schedule"))]
pub use syathir_services::retry::{BackoffStrategy, RetryCondition, RetryPolicy};
#[cfg(all(feature = "queue", feature = "database-queue"))]
pub use syathir_services::workflow::{DatabaseWorkflowStore, DEFAULT_WORKFLOW_TABLE};
#[cfg(feature = "queue")]
pub use syathir_services::workflow::{
    MemoryWorkflowStore, SignalWaitResult, WorkflowContext, WorkflowOutcome, WorkflowRunner,
    WorkflowState, WorkflowStatus, WorkflowStore,
};

pub use crate::boot::AppBootExt;
pub use crate::{boot, boot_with_config, run};
pub use syathir_http::pagination::{PaginatedResponse, PaginationMeta};
pub use syathir_http::resource::{Resource, ResourceObject};
pub use syathir_http::sign::{UrlSigner, WebhookVerifier};
#[cfg(all(feature = "telemetry", feature = "otlp"))]
pub use syathir_http::telemetry::OtlpExporterHandle;
#[cfg(feature = "telemetry")]
pub use syathir_http::telemetry::{
    build_otlp_json_payload, init_subscriber, inspector_dashboard, inspector_middleware,
    inspector_routes, metrics_handler, metrics_middleware, request_id_middleware, Inspector,
    InspectorConfig, InspectorEntry, InspectorSummary, LogFormat, MetricsRegistry, OtlpConfig,
    OtlpLayer, OtlpSpanBuffer, OtlpSpanData, RequestId, TelemetryConfig, REQUEST_ID_HEADER,
};
#[cfg(feature = "validation")]
pub use syathir_http::validation::{
    validate_finite_f64, validate_non_negative_f64, validate_positive_f64, validate_positive_id,
    validate_regex_once, validator, FormReq, FormRequest, FormRequestRejection, Password, PathId,
    Regex, Validate, Validated, ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery,
    ValidationBag, ValidationError, ValidationErrors, ValidationRejection,
};
#[cfg(feature = "view")]
pub use syathir_http::view::{render, render_template, view, View, ViewEngine};
#[cfg(all(feature = "macros", not(feature = "orm")))]
pub use syathir_macros::FromQueryResult;
#[cfg(feature = "macros")]
pub use syathir_macros::{controller, ApiResource, FromRow, OpenApiSchema, Record};
#[cfg(feature = "seeder")]
pub use syathir_orm::seeder::{DatabaseSeeder, Factory, FactoryInsert, Faker, Seeder};
#[cfg(all(feature = "schedule", feature = "redis-schedule"))]
pub use syathir_services::schedule::RedisScheduleLockDriver;
#[cfg(feature = "schedule")]
pub use syathir_services::schedule::{
    job, InMemoryScheduleLockDriver, InMemoryScheduleStore, Schedule, ScheduleDeadLetter,
    ScheduleLockDriver, ScheduleRunRecord, ScheduleRunStatus, ScheduleStore, Task, Trigger,
};
#[cfg(all(feature = "schedule", feature = "database-schedule"))]
pub use syathir_services::schedule::{
    DatabaseScheduleLockDriver, DatabaseScheduleStore, DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE,
    DEFAULT_SCHEDULE_LOCKS_TABLE, DEFAULT_SCHEDULE_RUNS_TABLE,
};
#[cfg(all(feature = "search", feature = "meilisearch"))]
pub use syathir_services::search::MeilisearchEngine;
#[cfg(feature = "search")]
pub use syathir_services::search::{
    DatabaseEngine, DeleteDocumentsJob, FlushIndexJob, IndexDocumentsJob, MemoryEngine,
    RawSearchResult, Search, SearchDocument, SearchEngine, SearchFake, SearchHit, SearchQuery,
    SearchResult, Searchable,
};
#[cfg(all(feature = "search", feature = "elasticsearch"))]
pub use syathir_services::search::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(all(feature = "search", feature = "opensearch"))]
pub use syathir_services::search::{OpenSearchAuth, OpenSearchEngine};
#[cfg(all(feature = "storage", feature = "s3"))]
pub use syathir_services::storage::S3Driver;
#[cfg(feature = "storage")]
pub use syathir_services::storage::{
    detect_magic_kind, DetectedKind, Disk, Driver, EncryptedDisk, ImageWebpMode, LocalDisk,
    MemoryDisk, MultipartForm, S3Config, SecureUpload, Storage, StoredObject, UploadConfig,
    UploadedFile,
};

#[cfg(test)]
mod tests {
    #[test]
    fn prelude_feature_gated_exports_compile() {
        #[cfg(all(feature = "auth", feature = "redis-auth"))]
        let _ = std::any::TypeId::of::<super::RedisTokenStore>();
        #[cfg(all(feature = "search", feature = "elasticsearch"))]
        let _ = (
            std::any::TypeId::of::<super::ElasticsearchAuth>(),
            std::any::TypeId::of::<super::ElasticsearchEngine>(),
        );
        #[cfg(all(feature = "search", feature = "opensearch"))]
        let _ = (
            std::any::TypeId::of::<super::OpenSearchAuth>(),
            std::any::TypeId::of::<super::OpenSearchEngine>(),
        );
    }
}
