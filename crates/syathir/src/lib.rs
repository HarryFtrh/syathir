#![forbid(unsafe_code)]

mod boot;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(all(feature = "queue", feature = "schedule"))]
mod jobs;

pub use tracing;

#[doc(hidden)]
pub mod __private {
    pub use serde_json;
    pub use tokio;
    #[cfg(feature = "queue")]
    pub use async_trait;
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
#[cfg(feature = "database-auth")]
pub use syathir_auth::{RbacSeedReport, RbacSeeder};
pub use syathir_core as core;
pub use syathir_core::{derive_domain_key, derive_domain_key_hex, DomainKeyRing, KeyDomain, VERSION};
#[cfg(any(feature = "audit-sink", feature = "orm"))]
pub mod audit {
    #[cfg(feature = "audit-sink")]
    pub use syathir_services::audit_sink::AuditFileSink;
    #[cfg(feature = "orm")]
    pub use syathir_orm::{AuditLog, AuditLogger, Auditable};
}
#[cfg(feature = "feature")]
pub use syathir_services::feature as feature;
#[cfg(feature = "feature")]
pub use syathir_services::feature::{Feature, FeatureDriver, FeatureFake, FeatureManager, MemoryFeatureDriver};
#[cfg(all(feature = "feature", feature = "database-feature"))]
pub use syathir_services::feature::{DatabaseFeatureDriver, DEFAULT_FEATURE_TABLE};
#[cfg(all(feature = "feature", feature = "redis-feature"))]
pub use syathir_services::feature::{RedisFeatureDriver, DEFAULT_REDIS_FEATURE_PREFIX};
pub use syathir_http as http;
pub use syathir_http::security;
pub use syathir_http::define_routes;
pub use syathir_http::{
    csv_response, xlsx_response, CsvBuilder, OpenApiBuilder, OpenApiOperation, OpenApiParam,
    OpenApiParamIn, OpenApiResponse, OpenApiSchema, PageSize, PrintDocument, XlsxBuilder, XlsxCell,
};
#[cfg(feature = "http-client")]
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
#[allow(deprecated)]
pub use syathir_orm::{Outbox, OutboxRelayReport};
#[cfg(feature = "orm")]
pub use syathir_orm::{
    create_materialized_view_sql, create_range_partition, create_range_partition_sql,
    create_range_partition_table_sql, drop_materialized_view_sql, drop_partition,
    drop_partition_sql, fields, lint_migration_sql, params,
    preload_belongs_to, preload_has_many, preload_many_to_many, refresh_materialized_view,
    refresh_materialized_view_sql, Blueprint, Column, ColumnDef, MigrationWarning,
    CompatibleParam, CursorPage, CursorPoint, CursorQuery, DbExec,
    FromRow as FromRowTrait, FromRowValue, GlobalScope, IntoParam, IntoParams, KeysetPage,
    Migration, ModelQuery, NPlusOneAlert, Page, ProfilerReport, QueryBuilder, QueryProfiler,
    QueryRecord, Record as RecordTrait, Row, RowExt, RustMigrator, Schema, SchemaStatement,
    ScopedDb, ScopedTx, SimplePage, SqlExt, Tx, WhereGroup, MAX_PER_PAGE,
};
#[cfg(all(feature = "orm", feature = "column-encryption"))]
pub use syathir_orm::{
    blind_index, decrypt_field, decrypt_field_with_aad, encrypt_field, encrypt_field_with_aad,
    is_encrypted_field, EncryptionKeyring,
};
#[cfg(all(feature = "orm", feature = "postgres"))]
pub use syathir_orm::{
    build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
};
#[cfg(feature = "queue")]
pub use syathir_services::queue as queue;
#[cfg(feature = "queue")]
pub use syathir_services::workflow as workflow;
pub use syathir_http::resource;
#[cfg(feature = "schedule")]
pub use syathir_services::schedule as schedule;
pub use syathir_http::sign;
#[cfg(feature = "storage")]
pub use syathir_services::storage as storage;
#[cfg(feature = "validation")]
pub use syathir_core::validation as validation;
#[cfg(feature = "validation")]
pub use syathir_core::validation::{
    validate_finite_f64, validate_non_negative_f64, validate_positive_f64, validate_positive_id,
    validate_regex_once, validator, FormReq, FormRequest, FormRequestRejection, PathId, Regex,
    Validate, Validated, ValidatedForm, ValidatedJson, ValidatedPath, ValidatedQuery,
    ValidationBag, ValidationError, ValidationErrors, ValidationRejection,
};
#[cfg(feature = "view")]
pub use syathir_http::view as view;

#[cfg(feature = "auth")]
pub use boot::AppAuthExt;
#[cfg(feature = "orm")]
pub use boot::{AppDatabaseExt, RouteGroupAutoCrudExt};
#[cfg(feature = "inertia")]
pub use boot::AppInertiaExt;
#[cfg(feature = "mail")]
pub use boot::AppMailExt;
#[cfg(feature = "notify")]
pub use boot::AppNotifyExt;
#[cfg(feature = "queue")]
pub use boot::AppQueueExt;
#[cfg(feature = "storage")]
pub use boot::AppStorageExt;
#[cfg(feature = "view")]
pub use boot::AppViewExt;
#[cfg(feature = "cache")]
pub use boot::AppCacheExt;
#[cfg(feature = "limiter")]
pub use boot::AppLimiterExt;
#[cfg(feature = "event")]
pub use boot::AppEventExt;
#[cfg(feature = "i18n")]
pub use boot::AppI18nExt;
#[cfg(feature = "telemetry")]
pub use boot::AppTelemetryExt;
#[cfg(feature = "search")]
pub use boot::AppSearchExt;
#[cfg(feature = "schedule")]
pub use boot::AppScheduleExt;
#[cfg(feature = "feature")]
pub use boot::AppFeatureExt;
pub use boot::{AppBootExt, AppCoreExt, BootOptions};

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

#[cfg(all(feature = "queue", feature = "schedule"))]
pub use jobs::enqueue;
#[cfg(feature = "cache")]
pub use syathir_services::cache as cache;
pub use syathir_http::cache_control::swr_cache_control_middleware;
#[cfg(all(feature = "cache", feature = "redis-cache"))]
pub use syathir_services::cache::RedisDriver;
#[cfg(all(feature = "cache", feature = "database-cache"))]
pub use syathir_services::cache::DatabaseDriver as DatabaseCacheDriver;
#[cfg(feature = "cache")]
pub use syathir_services::cache::{
    Cache, CacheDriver, CacheEntry, CacheFake, MemoryDriver, SingleFlight, TaggedCache,
};

pub use syathir_core::contract::{Contract, DomainEvent, ServiceContract};
pub use syathir_core::{
    current_timestamp_ms, current_trace_context, current_trace_headers, env_bool, env_or,
    env_parse, env_required, load_layered_config_files, parse_layered_toml, with_trace_context,
    ActiveTrace, AppConfig, AppState, AuthConfig,
    CacheConfig, CorsConfig, DatabaseConfig, I18nConfig, IsolationScopes, LimiterConfig,
    MailConfig, QueueConfig, Result, SearchConfig, ServerConfig, ServiceContainer, StorageConfig,
    SyathirError, UuidV7, W3cBaggage, W3cTraceContext,
};
pub use syathir_http::axum;
pub use syathir_http::{
    any, delete, get, head, options, patch, post, put, serve_router, serve_router_on,
    static_mime_for_ext, trace, AcmeChallengeStore, AcmeConfig, App, Body, Bytes, ClientCert,
    ConnectInfo, EmbeddedAssets, Extension, Form, FromRequest, FromRequestParts, HeaderMap, HeaderName,
    HeaderValue, Html, HttpResult, Inject, IntoResponse, Json, MatchedPath, MaybeClientCert, Method, MethodFilter,
    MethodRouter, Next, OptionApiExt, OriginalUri, PaginationParams, Path, Query,
    RawQuery, Redirect, Request, RequestParts, RequireClientCert, Response,
    ResultApiExt, Route, RouteGroup, Router,
    SecurityTxtConfig, SortDirection, State,
    StatusCode, Uri, HEADER_CLIENT_CERT, HEADER_CLIENT_CERT_CHAIN,
    JSONLINES_MIME, NDJSON_MIME, ndjson, Ndjson,
    NdjsonStream, serve_file_with_range, ByteRange, ContentDisposition, DispositionType, FileResponse, ACCEPT_RANGES_BYTES,
    HEADER_RANGE, render_sitemap_xml, robots_txt_router, sitemap_xml_router, RobotsConfig,
    RobotsGroup, SitemapUrl, Resource, ResourceObject, signed_middleware,
    verify_standard_webhook_middleware, is_sensitive_env_key, ops_router, OpsConfig, StandardWebhookConfig, UrlSigner, ValidSignature,
    WebhookReplayGuard, WebhookVerifier,
};
#[cfg(feature = "rfc-extras")]
pub use syathir_http::{
    HttpMessageSigner, SfDictionary, SfItem, SfList, SfParser, SfValue, HEADER_SIGNATURE,
    HEADER_SIGNATURE_INPUT,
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
#[cfg(all(feature = "search", feature = "opensearch"))]
pub use syathir_services::search::{OpenSearchAuth, OpenSearchEngine};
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
    RequestId, Inspector, InspectorConfig, InspectorEntry, InspectorSummary, TelemetryConfig,
    REQUEST_ID_HEADER,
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
    set_queued_event_dispatcher, Event, EventBus, EventFake, Listener, QueuedEventDispatcher,
    QueuedEventJob, ShouldQueue,
};

#[cfg(feature = "seeder")]
pub use syathir_orm::seeder;
#[cfg(feature = "seeder")]
pub use syathir_orm::seeder::{DatabaseSeeder, Factory, FactoryInsert, Faker, Seeder};

#[cfg(feature = "i18n")]
pub use syathir_core::i18n as i18n;
#[cfg(feature = "i18n")]
pub use syathir_core::i18n::{
    format_currency, format_int, format_number, parse_accept_language, Locale, Translator,
};
#[cfg(feature = "i18n")]
pub use syathir_http::i18n::locale_middleware;

pub mod prelude {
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
    #[cfg(feature = "orm")]
    pub use crate::{AppDatabaseExt, RouteGroupAutoCrudExt};
    #[cfg(feature = "inertia")]
    pub use crate::AppInertiaExt;
    #[cfg(feature = "mail")]
    pub use crate::AppMailExt;
    #[cfg(feature = "notify")]
    pub use crate::AppNotifyExt;
    #[cfg(feature = "queue")]
    pub use crate::AppQueueExt;
    #[cfg(feature = "storage")]
    pub use crate::AppStorageExt;
    #[cfg(feature = "view")]
    pub use crate::AppViewExt;
    #[cfg(feature = "cache")]
    pub use crate::AppCacheExt;
    #[cfg(feature = "limiter")]
    pub use crate::AppLimiterExt;
    #[cfg(feature = "event")]
    pub use crate::AppEventExt;
    #[cfg(feature = "i18n")]
    pub use crate::AppI18nExt;
    #[cfg(feature = "telemetry")]
    pub use crate::AppTelemetryExt;
    #[cfg(feature = "search")]
    pub use crate::AppSearchExt;
    #[cfg(feature = "schedule")]
    pub use crate::AppScheduleExt;
    #[cfg(feature = "feature")]
    pub use crate::AppFeatureExt;
    pub use crate::{
        current_trace_context, current_trace_headers, env_bool, env_or, env_parse, env_required,
        with_trace_context, ActiveTrace, AppConfig, AuthConfig, CacheConfig, CorsConfig,
        DatabaseConfig, I18nConfig, LimiterConfig, MailConfig, QueueConfig, Result, SearchConfig,
        ServerConfig, ServiceContainer, StorageConfig, SyathirError, UuidV7, W3cBaggage,
        W3cTraceContext,
    };
    pub use crate::AppCoreExt;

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

    #[cfg(feature = "auth")]
    pub use syathir_auth::{
        define_policy, auth_router, bearer_auth, build_clear_session_cookie, build_session_cookie,
        extract_session_token, generate_email_verification_token, generate_magic_link_token,
        generate_reset_token, hash_password, require_active_user, require_auth,
        require_verified_email, verify_email_verification_token, verify_magic_link_token,
        verify_password, verify_reset_token, Argon2Hasher, Auth, AuthUser, Authorizable,
        Authorized, Credentials, CurrentUser, DeviceSession, Gate, Hasher,
        ImpersonationAuditEvent, ImpersonationContext, JwksKey, JwksSet, LoginThrottler, MaybeUser,
        MemoryTokenStore, MemoryUserProvider, PermissionSpec, Policy, PolicyRule,
        RbacPolicy, RequirePermission, RequireRole, RoleSpec, SessionRegistry,
        ThrottleConfig, TokenStore, Totp, User, UserProvider, UserRecord,
        SESSION_COOKIE_NAME,
    };
    #[cfg(all(feature = "auth", feature = "oauth"))]
    pub use syathir_auth::{OAuth, SocialProvider, SocialUser};
    #[cfg(feature = "auth")]
    pub use syathir_auth::{
        require_permission, AbacContext, AbacRule, RecoveryCodeSet, RefreshTokenStore, TokenPair,
    };
    #[cfg(feature = "passkey")]
    pub use syathir_auth::{
        verify_webauthn_assertion, MemoryPasskeyStore, PasskeyRecord, PasskeyStore,
    };
    #[cfg(all(feature = "auth", feature = "redis"))]
    pub use syathir_auth::RedisTokenStore;
    #[cfg(all(feature = "auth", feature = "database-auth"))]
    pub use syathir_auth::{DatabaseRbacStore, DatabaseTokenStore, DatabaseUserProvider, EffectivePermissions, DEFAULT_USER_TABLE};
    #[cfg(all(feature = "feature", feature = "database-feature"))]
    pub use syathir_services::feature::{DatabaseFeatureDriver, DEFAULT_FEATURE_TABLE};
    #[cfg(all(feature = "feature", feature = "redis-feature"))]
    pub use syathir_services::feature::{RedisFeatureDriver, DEFAULT_REDIS_FEATURE_PREFIX};
    #[cfg(feature = "audit-sink")]
    pub use syathir_services::audit_sink::AuditFileSink;
    pub use syathir_http::cache_control::swr_cache_control_middleware;
    #[cfg(all(feature = "cache", feature = "redis-cache"))]
    pub use syathir_services::cache::RedisDriver;
    #[cfg(all(feature = "cache", feature = "database-cache"))]
    pub use syathir_services::cache::DatabaseDriver as DatabaseCacheDriver;
    #[cfg(feature = "cache")]
    pub use syathir_services::cache::{
        Cache, CacheDriver, CacheEntry, CacheFake, MemoryDriver, SingleFlight, TaggedCache,
    };

    pub use syathir_core::config::Env;
    #[cfg(feature = "event")]
    pub use syathir_services::event::{
        Event, EventBus, EventFake, Listener, OutboxDispatchReport, OutboxMessage, QueuedEventJob,
        ShouldQueue,
    };
    #[cfg(all(feature = "event", feature = "database-queue"))]
    pub use syathir_services::event::{DatabaseOutbox, DEFAULT_OUTBOX_TABLE};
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
        ClientCert,
        ConnectionDrainState,
        connection_drain_middleware,
        HEALTH_JSON_MIME,
        HEADER_CLIENT_CERT,
        HEADER_CLIENT_CERT_CHAIN,
        HEADER_LAST_EVENT_ID,
        HEADER_WEBHOOK_ID,
        HEADER_WEBHOOK_TIMESTAMP,
        HEADER_WEBHOOK_SIGNATURE,
        LastEventId,
        MaybeClientCert,
        RequireClientCert,
        SecurityTxtConfig,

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
    #[cfg(feature = "i18n")]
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
        Mail, Mailable, Message, PendingMail, SmtpConfig,
    };
    #[cfg(all(feature = "mail", feature = "queue"))]
    pub use syathir_services::mail::{register_mail_jobs, SendQueuedMailJob};
    #[cfg(all(feature = "notify", feature = "database-notification"))]
    pub use syathir_services::notify::SqlDatabaseChannel;
    #[cfg(all(feature = "notify", feature = "http-client"))]
    pub use syathir_services::notify::channels::{
        HttpWebhookChannel, SlackChannel, TelegramChannel, WebhookDeliveryResult, WhatsAppChannel,
    };
    #[cfg(feature = "notify")]
    pub use syathir_services::notify::{
        Channel, CustomChannel, DatabaseChannel, DatabaseNotification, LogDatabase,
        LogWebhookChannel, MemoryDatabase, MemoryWebhookChannel, Notifiable, Notification,
        Notifier, WebhookChannel,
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

        chrono,
        fields,
        params,
        preload_belongs_to,
        preload_has_many,
        preload_many_to_many,
        preload_morph_many,
        AuditLog,
        AuditLogger,
        Decimal,
        SqlBuilder,
        SqlSeeder,
        Auditable,
        Backend,
        Blueprint,
        Column,
        ColumnDef,
        CompatibleParam,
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
        DbManager,
        IsolationLevel,
        TxOptions,
        DbRule,
        EagerSchema,
        ExecResult,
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
        MigrationWarning,
        Migrator,
        Model,
        ModelQuery,
        NPlusOneAlert,
        Page,
        create_range_partition,
        drop_partition,
        lint_migration_sql,
        refresh_materialized_view,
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
        ScopedDb,
        ScopedTx,
        SimplePage,
        SoftDeletable,
        SoftDeleteQuery,
        SqlExt,
        Statement,
        TransactionTrait,
        TryGetable,
        Tx,
        Uuid,
        Value,
        WhereGroup,
    };
    #[cfg(all(feature = "orm", feature = "clickhouse"))]
    pub use syathir_orm::{
        ClickHouseClient, ClickHouseConfig, ClickHouseDdl, ClickHouseEngine, ClickHouseMigration,
        ClickHouseMigrator, ClickHouseQuery, ClickHouseTableBuilder,
    };
    #[cfg(feature = "orm")]
    #[allow(deprecated)]
    pub use syathir_orm::{Outbox, OutboxRelayReport};

    #[cfg(all(feature = "orm", feature = "column-encryption"))]
    pub use syathir_orm::{
        blind_index, decrypt_field, encrypt_field, is_encrypted_field, EncryptionKeyring,
    };

    #[cfg(all(feature = "orm", feature = "postgres"))]
    pub use syathir_orm::{
        build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
    };
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::json;
    pub use tracing;

#[doc(hidden)]
pub mod __private {
    pub use serde_json;
    pub use tokio;
    #[cfg(feature = "queue")]
    pub use async_trait;
}
    #[cfg(all(feature = "queue", feature = "database-queue"))]
    pub use syathir_services::queue::DatabaseQueue;
    #[cfg(all(feature = "queue", feature = "redis-queue"))]
    pub use syathir_services::queue::RedisQueue;
    #[cfg(any(feature = "queue", feature = "schedule"))]
    pub use syathir_services::alerts::{
        AlertEvent, AlertKind, AlertSeverity, AlertSource, CallbackAlertSink,
        InMemoryAlertSink, ScheduleAlertSink, TracingAlertSink,
    };
    #[cfg(all(any(feature = "queue", feature = "schedule"), feature = "http-client"))]
    pub use syathir_services::alerts::WebhookAlertSink;
    #[cfg(all(any(feature = "queue", feature = "schedule"), feature = "notify"))]
    pub use syathir_services::alerts::NotifierAlertSink;
    #[cfg(any(feature = "queue", feature = "schedule"))]
    pub use syathir_services::retry::{BackoffStrategy, RetryCondition, RetryPolicy};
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

    pub use syathir_http::pagination::{PaginatedResponse, PaginationMeta};
    pub use syathir_http::resource::{Resource, ResourceObject};
    #[cfg(feature = "macros")]
    pub use syathir_macros::{controller, ApiResource, FromRow, Record};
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
        DatabaseSeeder, Factory, FactoryInsert, Faker, Seeder,
    };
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
        LogFormat, MetricsRegistry, OtlpConfig, OtlpLayer, OtlpSpanBuffer, OtlpSpanData,
        RequestId, Inspector, InspectorConfig, InspectorEntry, InspectorSummary, TelemetryConfig,
        REQUEST_ID_HEADER,
    };
    #[cfg(all(feature = "telemetry", feature = "otlp"))]
    pub use syathir_http::telemetry::OtlpExporterHandle;
    #[cfg(feature = "validation")]
    pub use syathir_core::validation::{
        validate_finite_f64, validate_non_negative_f64, validate_positive_f64,
        validate_positive_id, validate_regex_once, validator, FormReq, FormRequest,
        FormRequestRejection, Password, PathId, Regex, Validate, Validated, ValidatedForm,
        ValidatedJson, ValidatedPath, ValidatedQuery, ValidationBag, ValidationError,
        ValidationErrors, ValidationRejection,
    };
    #[cfg(feature = "view")]
    pub use syathir_http::view::{render, render_template, view, View, ViewEngine};
    pub use crate::boot::AppBootExt;
    pub use crate::{boot, boot_with_config, run};
}
