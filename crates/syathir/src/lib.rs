#![forbid(unsafe_code)]

#[cfg(feature = "http")]
mod boot;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(all(feature = "queue", feature = "schedule"))]
mod jobs;

pub use tracing;

#[cfg(feature = "macros")]
pub use syathir_macros as macros;
#[cfg(feature = "macros")]
pub use syathir_macros::{controller, job, main, ApiResource, FromQueryResult, FromRow, Record};

#[cfg(feature = "auth")]
pub use syathir_auth as auth;
#[cfg(feature = "auth")]
pub use syathir_auth::{
    define_policy, AccessPolicy, Authorized, Authorizer, Gate, Policy, PolicyRule, RbacPolicy,
};
pub use syathir_core as core;
pub use syathir_core::VERSION;
#[cfg(feature = "feature")]
pub use syathir_services::feature as feature;
#[cfg(feature = "feature")]
pub use syathir_services::feature::{Feature, FeatureDriver, FeatureFake, FeatureManager, MemoryFeatureDriver};
#[cfg(all(feature = "feature", feature = "database-feature"))]
pub use syathir_services::feature::{DatabaseFeatureDriver, DEFAULT_FEATURE_TABLE};
#[cfg(all(feature = "feature", feature = "redis-feature"))]
pub use syathir_services::feature::{RedisFeatureDriver, DEFAULT_REDIS_FEATURE_PREFIX};
#[cfg(feature = "http")]
pub use syathir_http as http;
#[cfg(feature = "http")]
pub use syathir_http::security;
#[cfg(feature = "http")]
pub use syathir_http::define_routes;
#[cfg(feature = "http")]
pub use syathir_http::{
    csv_response, xlsx_response, CsvBuilder, OpenApiBuilder, OpenApiOperation, OpenApiParam,
    OpenApiParamIn, OpenApiResponse, PageSize, PrintDocument, XlsxBuilder, XlsxCell,
};
#[cfg(all(feature = "http", feature = "http-client"))]
pub use syathir_http::{CircuitBreaker, CircuitState, Http, HttpClient, HttpFake};
#[cfg(feature = "inertia")]
pub use syathir_http::inertia as inertia;
#[cfg(feature = "mail")]
pub use syathir_services::mail as mail;
#[cfg(feature = "module")]
pub use syathir_http::module as module;
#[cfg(feature = "notify")]
pub use syathir_services::notify as notify;
#[cfg(feature = "orm")]
pub use syathir_orm as orm;
#[cfg(feature = "orm")]
pub use syathir_orm::{
    blind_index, decrypt_field, encrypt_field, fields, is_encrypted_field, params,
    preload_belongs_to, preload_has_many, preload_many_to_many, Blueprint, ColumnDef, CursorPage,
    CursorPoint, CursorQuery, DbExec, DirtyTracker, FieldChange, FromRow as FromRowTrait,
    FromRowValue, GlobalScope, IntoParam, IntoParams, KeysetPage, Migration, ModelQuery,
    NPlusOneAlert, Page, ProfilerReport, QueryBuilder, QueryProfiler, QueryRecord,
    Record as RecordTrait, Row, RowExt, RustMigrator, Schema, SchemaStatement, SimplePage, SqlExt,
    TableBuilder, Tx, WhereGroup, MAX_PER_PAGE,
};
#[cfg(all(feature = "orm", feature = "postgres"))]
pub use syathir_orm::{
    build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
};
#[cfg(feature = "pipeline")]
pub use syathir_core::pipeline;
#[cfg(feature = "queue")]
pub use syathir_services::queue as queue;
#[cfg(feature = "queue")]
pub use syathir_services::workflow as workflow;
#[cfg(feature = "resource")]
pub use syathir_http::resource;
#[cfg(feature = "schedule")]
pub use syathir_services::schedule as schedule;
#[cfg(feature = "sign")]
pub use syathir_http::sign;
#[cfg(feature = "storage")]
pub use syathir_services::storage as storage;
#[cfg(feature = "validation")]
pub use syathir_core::validation as validation;
#[cfg(feature = "validation")]
pub use syathir_core::validation::{
    validator, FormReq, FormRequest, FormRequestRejection, RequestGuard, Validate, Validated,
    ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery, ValidationError, ValidationErrors,
    ValidationRejection,
};
#[cfg(feature = "view")]
pub use syathir_http::view as view;

#[cfg(all(feature = "http", feature = "auth"))]
pub use boot::AppAuthExt;
#[cfg(all(feature = "http", feature = "orm"))]
pub use boot::{AppDatabaseExt, RouteGroupAutoCrudExt};
#[cfg(all(feature = "http", feature = "inertia"))]
pub use boot::AppInertiaExt;
#[cfg(all(feature = "http", feature = "mail"))]
pub use boot::AppMailExt;
#[cfg(all(feature = "http", feature = "notify"))]
pub use boot::AppNotifyExt;
#[cfg(all(feature = "http", feature = "queue"))]
pub use boot::AppQueueExt;
#[cfg(all(feature = "http", feature = "storage"))]
pub use boot::AppStorageExt;
#[cfg(all(feature = "http", feature = "view"))]
pub use boot::AppViewExt;
#[cfg(all(feature = "http", feature = "cache"))]
pub use boot::AppCacheExt;
#[cfg(all(feature = "http", feature = "limiter"))]
pub use boot::AppLimiterExt;
#[cfg(all(feature = "http", feature = "event"))]
pub use boot::AppEventExt;
#[cfg(all(feature = "http", feature = "i18n"))]
pub use boot::AppI18nExt;
#[cfg(all(feature = "http", feature = "telemetry"))]
pub use boot::AppTelemetryExt;
#[cfg(all(feature = "http", feature = "search"))]
pub use boot::AppSearchExt;
#[cfg(all(feature = "http", feature = "schedule"))]
pub use boot::AppScheduleExt;
#[cfg(all(feature = "http", feature = "feature"))]
pub use boot::AppFeatureExt;
#[cfg(feature = "http")]
pub use boot::{AppBootExt, AppCoreExt, AppFramework, BootOptions};

#[cfg(feature = "http")]
pub async fn boot() -> core::Result<syathir_http::App> {
    <syathir_http::App as AppBootExt>::boot().await
}

#[cfg(feature = "http")]
pub async fn boot_with_config(config: core::AppConfig) -> core::Result<syathir_http::App> {
    <syathir_http::App as AppBootExt>::boot_with_config(config).await
}

#[cfg(feature = "http")]
pub async fn boot_with_options(
    config: core::AppConfig,
    options: BootOptions,
) -> core::Result<syathir_http::App> {
    <syathir_http::App as AppBootExt>::boot_with_options(config, options).await
}

#[cfg(feature = "http")]
pub async fn run(routes: impl Into<syathir_http::Router>) -> core::Result<()> {
    boot().await?.merge(routes.into()).serve().await
}

#[cfg(all(feature = "queue", feature = "schedule"))]
pub use jobs::enqueue;
#[cfg(feature = "cache")]
pub use syathir_services::cache as cache;
#[cfg(all(feature = "cache", feature = "http"))]
pub use syathir_services::cache::swr_cache_control_middleware;
#[cfg(all(feature = "cache", feature = "redis-cache"))]
pub use syathir_services::cache::RedisDriver;
#[cfg(all(feature = "cache", feature = "database-cache"))]
pub use syathir_services::cache::DatabaseDriver as DatabaseCacheDriver;
#[cfg(all(feature = "cache", feature = "database-cache"))]
pub use syathir_services::cache::DatabaseDriver;
#[cfg(feature = "cache")]
pub use syathir_services::cache::{
    Cache, CacheDriver, CacheEntry, CacheFake, MemoryDriver, SingleFlight, TaggedCache,
};

pub use syathir_core::contract::{Contract, DomainEvent, ServiceContract};
pub use syathir_core::{
    current_timestamp_ms, env_bool, env_or, env_parse, env_required, AppConfig, AppState,
    AuthConfig, CacheConfig, Config, CorsConfig, DatabaseConfig, I18nConfig, IsolationScopes,
    LimiterConfig, MailConfig, QueueConfig, Result, SearchConfig, ServerConfig, ServiceContainer,
    StorageConfig, SyathirError, UuidV7,
};
#[cfg(feature = "http")]
pub use syathir_http::axum;
#[cfg(feature = "http")]
pub use syathir_http::{
    any, delete, get, head, options, patch, post, put, serve_router, serve_router_on,
    static_mime_for_ext, trace, AcmeChallengeStore, AcmeConfig, App, Body, Bytes, ClientCert,
    ConnectInfo, Extension, Form, FromRequest, FromRequestParts, HeaderMap, HeaderName,
    HeaderValue, Html, HttpMessageSigner, HttpResult, Inject, IntoResponse, Json, MatchedPath, MaybeClientCert, Method, MethodFilter,
    MethodRouter, Next, OptionApiExt, OriginalUri, PaginationParams, Path, Query, RateLimiter,
    RateLimiterConfig, RawQuery, Redirect, Request, RequestParts, RequireClientCert, Response,
    ResultApiExt, Route, RouteGroup, Router,
    SecurityTxtConfig, SfDictionary, SfItem, SfList, SfParser, SfValue, SortDirection, State,
    StatusCode, Uri, HEADER_CLIENT_CERT, HEADER_CLIENT_CERT_CHAIN,
    HEADER_SIGNATURE, HEADER_SIGNATURE_INPUT, JSONLINES_MIME, NDJSON_MIME, ndjson, Ndjson,
    NdjsonStream, ByteRange, ContentDisposition, DispositionType, FileResponse, ACCEPT_RANGES_BYTES,
    HEADER_RANGE, render_sitemap_xml, robots_txt_router, sitemap_xml_router, RobotsConfig,
    RobotsGroup, SitemapUrl, Resource, ResourceObject, signed_middleware, UrlSigner,
    ValidSignature, WebhookVerifier,
};
#[cfg(feature = "module")]
pub use syathir_http::define_module;
#[cfg(feature = "module")]
pub use syathir_http::module::{AppContracts, AppModules, ContractRejection, Module};
#[cfg(feature = "search")]
pub use syathir_services::search as search;
#[cfg(all(feature = "search", feature = "meilisearch"))]
pub use syathir_services::search::MeilisearchEngine;
#[cfg(all(feature = "search", feature = "elasticsearch"))]
pub use syathir_services::search::{ElasticsearchAuth, ElasticsearchEngine};
#[cfg(feature = "search")]
pub use syathir_services::search::{
    DatabaseEngine, DeleteDocumentsJob, FlushIndexJob, IndexDocumentsJob,
    MemoryEngine, RawSearchResult, Search, SearchFake, SearchDocument, SearchEngine, SearchHit, SearchQuery,
    SearchResult, Searchable,
};

#[cfg(feature = "telemetry")]
pub use syathir_http::telemetry as telemetry;
#[cfg(feature = "telemetry")]
pub use syathir_http::telemetry::{
    init_subscriber, metrics_handler, metrics_middleware, request_id_middleware,
    inspector_dashboard, inspector_middleware, inspector_routes, LogFormat, MetricsRegistry,
    MetricsRegistry as TelemetryRegistry, RequestId, Inspector, InspectorConfig, InspectorEntry,
    InspectorSummary, TelemetryConfig, REQUEST_ID_HEADER,
};

#[cfg(feature = "limiter")]
pub use syathir_services::limiter as limiter;
#[cfg(all(feature = "limiter", feature = "redis-limiter"))]
pub use syathir_services::limiter::RedisLimiter;
#[cfg(all(feature = "limiter", feature = "database-limiter"))]
pub use syathir_services::limiter::DatabaseLimiter;
#[cfg(feature = "limiter")]
pub use syathir_services::limiter::{
    rate_limit_middleware, KeyExtractor, Limiter, LimiterDriver, MemoryLimiter, RateLimitStatus,
};

#[cfg(feature = "event")]
pub use syathir_services::event as event;
#[cfg(feature = "event")]
pub use syathir_services::event::{
    set_queued_event_dispatcher, Event, Event as DomainEventContract, EventBus,
    EventBus as DomainEventBus, EventFake, Listener, QueuedEventDispatcher, QueuedEventJob,
    ShouldQueue,
};

#[cfg(feature = "seeder")]
pub use syathir_orm::seeder;
#[cfg(feature = "seeder")]
pub use syathir_orm::seeder::{
    DatabaseSeeder, Factory as ModelFactory, FactoryInsert, Faker, Seeder as DatabaseSeederContract,
};

#[cfg(feature = "i18n")]
pub use syathir_core::i18n as i18n;
#[cfg(feature = "i18n")]
pub use syathir_core::i18n::{
    format_currency, format_int, format_number, parse_accept_language, Locale, Translator,
};
#[cfg(all(feature = "i18n", feature = "http"))]
pub use syathir_http::i18n::locale_middleware;

pub mod prelude {
    #[cfg(all(feature = "queue", feature = "schedule"))]
    pub use crate::enqueue;
    #[cfg(all(feature = "http", feature = "auth"))]
    pub use crate::AppAuthExt;
    #[cfg(all(feature = "http", feature = "orm"))]
    pub use crate::{AppDatabaseExt, RouteGroupAutoCrudExt};
    #[cfg(all(feature = "http", feature = "inertia"))]
    pub use crate::AppInertiaExt;
    #[cfg(all(feature = "http", feature = "mail"))]
    pub use crate::AppMailExt;
    #[cfg(all(feature = "http", feature = "notify"))]
    pub use crate::AppNotifyExt;
    #[cfg(all(feature = "http", feature = "queue"))]
    pub use crate::AppQueueExt;
    #[cfg(all(feature = "http", feature = "storage"))]
    pub use crate::AppStorageExt;
    #[cfg(all(feature = "http", feature = "view"))]
    pub use crate::AppViewExt;
    #[cfg(all(feature = "http", feature = "cache"))]
    pub use crate::AppCacheExt;
    #[cfg(all(feature = "http", feature = "limiter"))]
    pub use crate::AppLimiterExt;
    #[cfg(all(feature = "http", feature = "event"))]
    pub use crate::AppEventExt;
    #[cfg(all(feature = "http", feature = "i18n"))]
    pub use crate::AppI18nExt;
    #[cfg(all(feature = "http", feature = "telemetry"))]
    pub use crate::AppTelemetryExt;
    #[cfg(all(feature = "http", feature = "search"))]
    pub use crate::AppSearchExt;
    #[cfg(all(feature = "http", feature = "schedule"))]
    pub use crate::AppScheduleExt;
    #[cfg(all(feature = "http", feature = "feature"))]
    pub use crate::AppFeatureExt;
    pub use crate::{
        env_bool, env_or, env_parse, env_required, AppConfig, AuthConfig, CacheConfig, Config,
        CorsConfig, DatabaseConfig, I18nConfig, LimiterConfig, MailConfig, QueueConfig, Result,
        SearchConfig, ServerConfig, ServiceContainer, StorageConfig, SyathirError, UuidV7,
    };
    #[cfg(feature = "http")]
    pub use crate::{AppCoreExt, AppFramework};

    #[cfg(feature = "module")]
    pub use crate::{
        define_module, AppContracts, AppModules, Contract, ContractRejection, DomainEvent, Module,
        ServiceContract,
    };

    #[cfg(feature = "auth")]
    pub use syathir_auth::{
        define_policy, auth_router, bearer_auth, build_clear_session_cookie, build_session_cookie,
        extract_session_token, generate_email_verification_token, generate_magic_link_token,
        generate_reset_token, hash_password, require_active_user, require_auth,
        require_verified_email, verify_email_verification_token, verify_magic_link_token,
        verify_password, verify_reset_token, AccessPolicy, Argon2Hasher, Auth, AuthUser,
        Authorized, Authorizer, Credentials, CurrentUser, DeviceSession, Gate, Hasher,
        ImpersonationAuditEvent, ImpersonationContext, JwksKey, JwksSet, LoginThrottler, MaybeUser,
        MemoryTokenStore, MemoryUserProvider, OAuth, PermissionSpec, Policy, PolicyRule,
        RbacPolicy, RequirePermission, RequireRole, RoleSpec, SessionRegistry, SocialProvider,
        SocialUser, ThrottleConfig, TokenStore, Totp, User, UserProvider, UserRecord,
        SESSION_COOKIE_NAME,
    };
    #[cfg(feature = "auth")]
    pub use syathir_auth::{
        require_permission, verify_webauthn_assertion, AbacContext, AbacRule,
        RecoveryCodeSet, RefreshTokenStore, TokenPair,
    };
    #[cfg(all(feature = "auth", feature = "redis"))]
    pub use syathir_auth::RedisTokenStore;
    #[cfg(all(feature = "auth", feature = "database-auth"))]
    pub use syathir_auth::{DatabaseRbacStore, DatabaseTokenStore, DatabaseUserProvider, EffectivePermissions, DEFAULT_USER_TABLE};
    #[cfg(all(feature = "feature", feature = "database-feature"))]
    pub use syathir_services::feature::{DatabaseFeatureDriver, DEFAULT_FEATURE_TABLE};
    #[cfg(all(feature = "feature", feature = "redis-feature"))]
    pub use syathir_services::feature::{RedisFeatureDriver, DEFAULT_REDIS_FEATURE_PREFIX};
    #[cfg(all(feature = "cache", feature = "http"))]
    pub use syathir_services::cache::swr_cache_control_middleware;
    #[cfg(all(feature = "cache", feature = "redis-cache"))]
    pub use syathir_services::cache::RedisDriver;
    #[cfg(all(feature = "cache", feature = "database-cache"))]
    pub use syathir_services::cache::{DatabaseDriver, DatabaseDriver as DatabaseCacheDriver};
    #[cfg(feature = "cache")]
    pub use syathir_services::cache::{
        Cache, CacheDriver, CacheEntry, CacheFake, MemoryDriver, SingleFlight, TaggedCache,
    };

    pub use syathir_core::config::Env;
    #[cfg(feature = "event")]
    pub use syathir_services::event::{
        Event, Event as DomainEventContract, EventBus, EventBus as DomainEventBus, EventFake,
        Listener, OutboxDispatchReport, OutboxMessage, QueuedEventJob, ShouldQueue,
    };
    #[cfg(all(feature = "event", feature = "database-queue"))]
    pub use syathir_services::event::{DatabaseOutbox, DEFAULT_OUTBOX_TABLE};
    #[cfg(feature = "http")]
    pub use syathir_http::{

        any,
        define_routes,
        delete,
        from_fn,
        from_fn_with_state,
        get,
        head,

        header,
        options,
        patch,
        post,
        put,
        serve_router,
        serve_router_on,
        trace,

        bad_request,
        conflict,
        created,
        forbidden,
        internal_error,
        no_content,
        not_found,
        ok,
        unauthorized,
        unprocessable,
        AcmeChallengeStore,
        AcmeConfig,
        ApiError,
        ApiResponse,
        ApiResult,
        App,
        ClientIp,
        CreatedResult,
        GrantedPermissions,
        Inject,
        OptionApiExt,
        RequestParts,
        ResultApiExt,
        static_mime_for_ext,

        AppendHeaders,

        Body,
        BranchScope,
        BroadcastHub,
        BroadcastMessage,
        Bytes,
        CacheControl,
        WithCacheControl,
        CacheStatus,
        WithCacheStatus,
        ClientCert,
        ClientHints,
        client_hints_middleware,
        ConnectionDrainState,
        connection_drain_middleware,
        EarlyData,
        early_data_middleware,
        HEALTH_JSON_MIME,
        HEADER_ACCEPT_CH,
        HEADER_CACHE_STATUS,
        HEADER_CLIENT_CERT,
        HEADER_CLIENT_CERT_CHAIN,
        HEADER_EARLY_DATA,
        HEADER_LAST_EVENT_ID,
        HEADER_PROXY_STATUS,
        HEADER_REPORTING_ENDPOINTS,
        HEADER_SIGNATURE,
        HEADER_SIGNATURE_INPUT,
        HEADER_WEBHOOK_ID,
        HEADER_WEBHOOK_TIMESTAMP,
        HEADER_WEBHOOK_SIGNATURE,
        HttpMessageSigner,
        LastEventId,
        MaybeClientCert,
        ProxyStatus,
        ProxyStatusError,
        WithProxyStatus,
        BrowserReport,
        browser_reports_handler,
        REPORTS_JSON_MIME,
        RequireClientCert,
        SecurityTxtConfig,
        SfDictionary,
        SfItem,
        SfList,
        SfParser,
        SfValue,

        ComponentHealth,
        ConnectInfo,
        CsrfConfig,
        CsrfProtection,
        CsrfToken,
        CsvBuilder,
        PageSize,
        PrintDocument,
        XlsxBuilder,
        XlsxCell,
        csv_response,
        xlsx_response,
        ACCEPT_RANGES_BYTES,
        ByteRange,
        ContentDisposition,
        DispositionType,
        Extension,
        FileResponse,
        Form,
        FromRequest,
        FromRequestParts,
        HeaderMap,
        HeaderName,
        HeaderValue,
        HealthCheckRegistry,
        HealthReport,
        HealthStatus,
        Html,
        HttpResult,
        IdempotencyStore,
        IntoResponse,
        IsolationScopes,
        Json,
        LocationContext,
        LocationScope,
        MatchedPath,
        Method,
        MethodFilter,
        MethodRouter,
        Multipart,
        ndjson,
        Ndjson,
        NdjsonStream,
        NDJSON_MIME,
        JSONLINES_MIME,
        Next,
        OptionalLocationContext,
        OptionalScopeContext,
        OptionalTenantContext,
        OrganizationScope,
        OriginalUri,
        PaginationParams,
        Path,
        Query,
        QueryScope,
        RateLimiter,
        RateLimiterConfig,
        RawQuery,
        Redirect,
        render_scalar_html,
        render_sitemap_xml,
        render_swagger_html,
        robots_txt_router,
        sitemap_xml_router,
        RobotsConfig,
        RobotsGroup,
        SitemapUrl,
        signed_middleware,
        ValidSignature,
        Request,
        Response,
        Route,
        RouteGroup,
        Router,
        ScopeContext,
        ScopeMarker,
        ServiceMeshScope,
        SortDirection,
        State,
        StatusCode,
        SubdomainScope,
        SubdomainTenancyConfig,
        TenantContext,
        TenantScope,
        TrustedScopeHeaders,
        Uri,
        PresenceDiff,
        PresenceMember,
        PresenceTracker,
        RealtimeCommand,
        RealtimeServerFrame,
        RealtimeSession,
        serve_realtime_ws_stream,
        WebSocketHub,
        WorkspaceScope,
        WsMessage,
        api_version_middleware,
        ApiVersion,
        ApiVersionConfig,
        ApiVersionStrategy,
    };
    #[cfg(feature = "i18n")]
    pub use syathir_core::i18n::{
        format_currency, format_int, format_number, parse_accept_language, Locale, Translator,
    };
    #[cfg(all(feature = "i18n", feature = "http"))]
    pub use syathir_http::i18n::locale_middleware;
    #[cfg(feature = "inertia")]
    pub use syathir_http::inertia::{
        Inertia, InertiaConfig, InertiaError, InertiaPage, InertiaResponse, InertiaSharedProps,
    };
    #[cfg(all(feature = "limiter", feature = "redis-limiter"))]
    pub use syathir_services::limiter::RedisLimiter;
    #[cfg(all(feature = "limiter", feature = "database-limiter"))]
    pub use syathir_services::limiter::DatabaseLimiter;
    #[cfg(feature = "limiter")]
    pub use syathir_services::limiter::{
        rate_limit_middleware, tiered_rate_limit_middleware, KeyExtractor, Limiter, LimiterDriver,
        MemoryLimiter, RateLimitStatus, RateLimitTier, TierResolver, TieredLimiter,
    };
    #[cfg(all(feature = "mail", feature = "smtp"))]
    pub use syathir_services::mail::SmtpMailer;
    #[cfg(all(feature = "mail", feature = "http-client"))]
    pub use syathir_services::mail::{HttpMailProvider, HttpMailer};
    #[cfg(feature = "mail")]
    pub use syathir_services::mail::{
        Mail, MailDraft, MailTemplate, Mailable, Message, PendingMail, SmtpConfig,
    };
    #[cfg(all(feature = "mail", feature = "queue"))]
    pub use syathir_services::mail::{register_mail_jobs, SendQueuedMailJob};
    #[cfg(all(feature = "notify", feature = "database-notification"))]
    pub use syathir_services::notify::SqlDatabaseChannel;
    #[cfg(all(feature = "notify", feature = "http-client"))]
    pub use syathir_services::notify::channels::{
        HttpWebhookChannel, TelegramChannel, WhatsAppChannel,
    };
    #[cfg(feature = "notify")]
    pub use syathir_services::notify::{
        Channel, CustomChannel, DatabaseChannel, DatabaseNotification, LogDatabase,
        LogWebhookChannel, MemoryDatabase, MemoryWebhookChannel, Notifiable, Notification,
        Notifier, Recipient, WebhookChannel,
    };
    #[cfg(feature = "orm")]
    pub use syathir_orm::{
        boot_database,
        boot_database_url,
        boot_sqlite,
        default_migrator,
        default_seeder,
        migration_status,
        rollback,

        blind_index,
        chrono,
        decrypt_field,
        encrypt_field,
        fields,
        is_encrypted_field,
        params,
        preload_belongs_to,
        preload_has_many,
        preload_many_to_many,
        preload_morph_many,
        AuditLog,
        AuditLogger,
        DatabaseAuditStore,
        Decimal,
        SqlBuilder,
        SqlSeeder,
        Auditable,
        Backend,
        Blueprint,
        ClickHouseClient,
        ClickHouseConfig,
        ClickHouseDdl,
        ClickHouseEngine,
        ClickHouseMigration,
        ClickHouseMigrator,
        ClickHouseQuery,
        ClickHouseTableBuilder,
        ColumnDef,
        ConnectionTrait,
        CursorPage,
        CursorPoint,
        CursorQuery,
        DatabaseBackend,
        DatabaseConnection,
        DatabaseTransaction,
        Db,
        DbErr,
        DbExec,
        DbOptions,
        DbRule,
        DirtyTracker,
        EagerSchema,
        EncryptionKeyring,
        ExecResult,
        Factory,
        FieldChange,
        FromQueryResult,
        FromRow,
        FromRowValue,
        GlobalScope,
        IntoParam,
        IntoParams,
        KeysetPage,
        MAX_PER_PAGE,
        MemoryStore,
        Migration,
        Migrator,
        Model,
        ModelQuery,
        NPlusOneAlert,
        Page,
        ProfilerReport,
        QueryBuilder,
        QueryProfiler,
        QueryRecord,
        QueryResult,
        Record,
        RelationKind,
        RelationSpec,
        ReplicatedDb,
        Row,
        RowExt,
        RustMigrator,
        Schema,
        SchemaStatement,
        SimplePage,
        SoftDeletable,
        SoftDeleteQuery,
        SqlExt,
        Statement,
        TableBuilder,
        TransactionTrait,
        TryGetable,
        Tx,
        Uuid,
        Value,
        WhereGroup,
    };
    #[cfg(all(feature = "orm", feature = "postgres"))]
    pub use syathir_orm::{
        build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
    };
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::json;
    pub use tracing;
    #[cfg(feature = "pipeline")]
    pub use syathir_core::pipeline::{Pipe, Pipeline};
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
    #[cfg(all(feature = "queue", feature = "database-queue"))]
    pub use syathir_services::workflow::{DatabaseWorkflowStore, DEFAULT_WORKFLOW_TABLE};
    #[cfg(feature = "queue")]
    pub use syathir_services::workflow::{
        MemoryWorkflowStore, SignalWaitResult, WorkflowContext, WorkflowOutcome, WorkflowRunner,
        WorkflowState, WorkflowStatus, WorkflowStore,
    };

    #[cfg(feature = "resource")]
    pub use syathir_http::resource::{
        PaginatedResponse, PaginationMeta, PaginationQuery, Resource, ResourceObject,
    };
    #[cfg(feature = "macros")]
    pub use syathir_macros::{controller, ApiResource, FromRow, Record};
    #[cfg(feature = "schedule")]
    pub use syathir_services::schedule::{
        job, InMemoryScheduleLockDriver, Schedule, ScheduleLockDriver, Task, Trigger,
    };
    #[cfg(all(feature = "schedule", feature = "database-schedule"))]
    pub use syathir_services::schedule::{DatabaseScheduleLockDriver, DEFAULT_SCHEDULE_LOCKS_TABLE};
    #[cfg(all(feature = "schedule", feature = "redis-schedule"))]
    pub use syathir_services::schedule::RedisScheduleLockDriver;
    #[cfg(all(feature = "search", feature = "meilisearch"))]
    pub use syathir_services::search::MeilisearchEngine;
    #[cfg(feature = "search")]
    pub use syathir_services::search::{
        DatabaseEngine, DeleteDocumentsJob, FlushIndexJob, IndexDocumentsJob,
        MemoryEngine, RawSearchResult, Search, SearchFake, SearchDocument, SearchEngine, SearchHit, SearchQuery,
        SearchResult, Searchable,
    };
    #[cfg(feature = "seeder")]
    pub use syathir_orm::seeder::{
        DatabaseSeeder, Factory as ModelFactory, FactoryInsert, Faker, Seeder as DatabaseSeederContract,
    };
    #[cfg(feature = "sign")]
    pub use syathir_http::sign::{UrlSigner, WebhookVerifier};
    #[cfg(all(feature = "storage", feature = "s3"))]
    pub use syathir_services::storage::S3Driver;
    #[cfg(feature = "storage")]
    pub use syathir_services::storage::{
        detect_magic_kind, DetectedKind, Disk, Driver, EncryptedDisk, ImageWebpMode, LocalDisk,
        MemoryDisk, MultipartForm, S3Config, SecureUpload, Storage, StoredObject, UploadConfig,
        UploadedFile,
    };
    #[cfg(feature = "telemetry")]
    pub use syathir_http::telemetry::{
        build_otlp_json_payload, init_subscriber, metrics_handler, metrics_middleware,
        request_id_middleware, inspector_dashboard, inspector_middleware, inspector_routes,
        LogFormat, MetricsRegistry, MetricsRegistry as TelemetryRegistry, OtlpConfig,
        OtlpExporterHandle, OtlpLayer, OtlpSpanBuffer, OtlpSpanData, RequestId, Inspector,
        InspectorConfig, InspectorEntry, InspectorSummary, TelemetryConfig, REQUEST_ID_HEADER,
    };
    #[cfg(feature = "validation")]
    pub use syathir_core::validation::{
        validator, FormReq, FormRequest, FormRequestRejection, Password, RequestGuard, Validate,
        Validated, ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery, ValidationBag,
        ValidationError, ValidationErrors, ValidationRejection,
    };
    #[cfg(feature = "view")]
    pub use syathir_http::view::{render, render_template, view, View, ViewEngine};
    #[cfg(feature = "http")]
    pub use crate::boot::AppBootExt;
    #[cfg(feature = "http")]
    pub use crate::{boot, boot_with_config, run};
}
