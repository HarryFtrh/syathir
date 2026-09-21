//! Syathir — opinionated app kit for Rust on Axum.
//!
//! See docs/GUIDE.md in the repo for the happy path.

#![forbid(unsafe_code)]

#[cfg(feature = "http")]
mod boot;
#[cfg(all(feature = "queue", feature = "schedule"))]
mod jobs;

#[cfg(feature = "auth")]
pub use syathir_auth as auth;
pub use syathir_core as core;
#[cfg(feature = "http")]
pub use syathir_http as http;
#[cfg(feature = "mail")]
pub use syathir_mail as mail;
#[cfg(feature = "module")]
pub use syathir_module as module;
#[cfg(feature = "notify")]
pub use syathir_notify as notify;
#[cfg(feature = "orm")]
pub use syathir_orm as orm;
#[cfg(feature = "pipeline")]
pub use syathir_pipeline as pipeline;
#[cfg(feature = "queue")]
pub use syathir_queue as queue;
#[cfg(feature = "resource")]
pub use syathir_resource as resource;
#[cfg(feature = "schedule")]
pub use syathir_schedule as schedule;
#[cfg(feature = "sign")]
pub use syathir_sign as sign;
#[cfg(feature = "storage")]
pub use syathir_storage as storage;
#[cfg(feature = "validation")]
pub use syathir_validation as validation;
#[cfg(feature = "view")]
pub use syathir_view as view;
#[cfg(feature = "inertia")]
pub use syathir_inertia as inertia;


#[cfg(feature = "http")]
pub use syathir_http::axum;
#[cfg(feature = "http")]
pub use boot::{AppAuth, AppFramework};
#[cfg(all(feature = "queue", feature = "schedule"))]
pub use jobs::enqueue;
pub use syathir_core::{
    env_bool, env_or, env_parse, env_required, AppConfig, AppState, AuthConfig, Config,
    DatabaseConfig, EventBus, MailConfig, QueueConfig, Result, ServerConfig,
    ServiceContainer, StorageConfig, SyathirError,
};
#[cfg(feature = "http")]
pub use syathir_http::{
    any, delete, get, head, options, patch, post, put, serve_router, serve_router_on, trace,
    App, Body, Bytes, ConnectInfo, Extension, Form, FromRequest, FromRequestParts, HeaderMap,
    HeaderName, HeaderValue, Html, HttpResult, IntoResponse, Json, MatchedPath, Method,
    MethodFilter, MethodRouter, Next, OriginalUri, Path, Query, RawQuery, Redirect, Request,
    Response, Route, Router, State, StatusCode, Uri,
};
#[cfg(feature = "module")]
pub use syathir_module::{AppContracts, AppModules, Contract, ContractRejection, Module};

/// Prelude for application crates — import everything common in one go.
pub mod prelude {
    pub use crate::{
        env_bool, env_or, env_parse, env_required, AppConfig, AuthConfig, Config, DatabaseConfig,
        EventBus, MailConfig, QueueConfig, Result, ServerConfig, ServiceContainer,
        StorageConfig, SyathirError,
    };
    #[cfg(feature = "http")]
    pub use crate::{AppAuth, AppFramework};
    #[cfg(feature = "module")]
    pub use crate::{AppContracts, AppModules, Contract, ContractRejection, Module};
    #[cfg(all(feature = "queue", feature = "schedule"))]
    pub use crate::enqueue;

    #[cfg(feature = "auth")]
    pub use syathir_auth::{
        auth_router, bearer_auth, build_clear_session_cookie, build_session_cookie,
        extract_session_token, generate_reset_token, hash_password, verify_password,
        verify_reset_token, Argon2Hasher, Auth, AuthUser, Credentials, CurrentUser, Hasher,
        LoginThrottler, MaybeUser, MemoryTokenStore, MemoryUserProvider, ThrottleConfig,
        TokenStore, User, UserProvider, UserRecord, SESSION_COOKIE_NAME,
    };
    pub use syathir_core::config::Env;
    #[cfg(feature = "http")]
    pub use syathir_http::{
        // Axum routing
        any, delete, get, head, options, patch, post, put, trace, MethodFilter, MethodRouter,
        Route, Router,
        // Axum extractors
        ConnectInfo, Extension, Form, FromRequest, FromRequestParts, MatchedPath, OriginalUri,
        Path, Query, RawQuery, Request, State,
        // Axum responses
        AppendHeaders, Html, IntoResponse, Redirect, Response,
        // Axum HTTP primitives
        header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri,
        // Axum body & middleware
        Body, Bytes, Next, from_fn, from_fn_with_state,
        // Syathir HTTP framework helpers
        ApiError, ApiResponse, App, BranchScope, CsrfConfig, CsrfProtection, CsrfToken, HttpResult,
        IdempotencyStore, Json, LocationContext, LocationScope, MultipartForm, OptionalLocationContext,
        OptionalScopeContext, OptionalTenantContext, OrganizationScope, RateLimiter, RateLimiterConfig,
        ScopeContext, ScopeMarker, TenantContext, TenantScope, UploadedFile, WorkspaceScope,
        serve_router, serve_router_on,
    };
    #[cfg(feature = "mail")]
    pub use syathir_mail::{Mail, Mailable, Message, SmtpConfig};
    #[cfg(all(feature = "mail", feature = "smtp"))]
    pub use syathir_mail::SmtpMailer;
    #[cfg(feature = "notify")]
    pub use syathir_notify::{
        Channel, DatabaseChannel, DatabaseNotification, LogDatabase, MemoryDatabase, Notifiable,
        Notification, Notifier,
    };
    #[cfg(all(feature = "notify", feature = "orm"))]
    pub use syathir_notify::SqlDatabaseChannel;
    #[cfg(feature = "orm")]
    pub use syathir_orm::{
        boot_database, boot_database_url, boot_sqlite, migration_status, rollback, seed_all,
        Backend, DatabaseTransaction, Db, DbOptions, Factory, MemoryStore, Migrator, Model, Seeder,
        // SeaORM core re-exports
        sea_orm, sea_query, ActiveModelBehavior, ActiveModelTrait, ActiveValue, ColumnTrait,
        Condition, ConnectionTrait, EntityTrait, IntoActiveModel, JoinType, LoaderTrait,
        ModelTrait, NotSet, Order, PaginatorTrait, PrimaryKeyTrait, QueryFilter, QueryOrder,
        QuerySelect, RelationTrait, Related, Set, TransactionTrait,
    };
    #[cfg(feature = "queue")]
    pub use syathir_queue::{FailedJob, Job, JobMetadata, JobPayload, JobRegistry, MemoryQueue, Queue};
    #[cfg(all(feature = "queue", feature = "redis-queue"))]
    pub use syathir_queue::RedisQueue;
    #[cfg(all(feature = "queue", feature = "database-queue"))]
    pub use syathir_queue::DatabaseQueue;
    #[cfg(feature = "resource")]
    pub use syathir_resource::{PaginatedResponse, PaginationMeta, PaginationQuery, Resource, ResourceObject};
    #[cfg(feature = "validation")]
    pub use syathir_validation::{
        validator, FormReq, FormRequest, FormRequestRejection, Validate, Validated,
        ValidationError, ValidationErrors, ValidationRejection,
    };
    #[cfg(feature = "view")]
    pub use syathir_view::{render, render_template, ViewEngine};
    #[cfg(feature = "inertia")]
    pub use syathir_inertia::{Inertia, InertiaConfig, InertiaError, InertiaPage, InertiaResponse};
    #[cfg(feature = "pipeline")]
    pub use syathir_pipeline::{Pipe, Pipeline};
    #[cfg(feature = "schedule")]
    pub use syathir_schedule::{job, Schedule, Task, Trigger};
    #[cfg(feature = "sign")]
    pub use syathir_sign::UrlSigner;
    #[cfg(feature = "storage")]
    pub use syathir_storage::{Disk, Driver, LocalDisk, MemoryDisk, S3Config, Storage};
    #[cfg(all(feature = "storage", feature = "s3"))]
    pub use syathir_storage::S3Driver;
}


