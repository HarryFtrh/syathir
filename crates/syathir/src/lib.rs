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
pub use boot::{AppAuth, AppFramework};
#[cfg(all(feature = "queue", feature = "schedule"))]
pub use jobs::enqueue;
pub use syathir_core::{
    env_bool, env_or, env_parse, env_required, AppConfig, AppState, AuthConfig, Config,
    DatabaseConfig, EventBus, LocationId, MailConfig, QueueConfig, Result, ServerConfig,
    ServiceContainer, StorageConfig, SyathirError, TenantId,
};
#[cfg(feature = "http")]
pub use syathir_http::{serve_router, serve_router_on, App, Extension, HttpResult, Json, Router, State};
#[cfg(feature = "module")]
pub use syathir_module::{AppModules, Module};

/// Prelude for application crates — import everything common in one go.
pub mod prelude {
    pub use crate::{
        env_bool, env_or, env_parse, env_required, AppConfig, AuthConfig, Config, DatabaseConfig,
        EventBus, LocationId, MailConfig, QueueConfig, Result, ServerConfig, ServiceContainer,
        StorageConfig, SyathirError, TenantId,
    };
    #[cfg(feature = "http")]
    pub use crate::{serve_router, serve_router_on, App, Extension, HttpResult, Json, Router, State};
    #[cfg(feature = "http")]
    pub use crate::{AppAuth, AppFramework};
    #[cfg(feature = "module")]
    pub use crate::{AppModules, Module};
    #[cfg(all(feature = "queue", feature = "schedule"))]
    pub use crate::enqueue;

    #[cfg(feature = "auth")]
    pub use syathir_auth::{
        bearer_auth, hash_password, verify_password, Argon2Hasher, Auth, AuthUser, Credentials,
        CurrentUser, Hasher, MaybeUser, MemoryTokenStore, MemoryUserProvider, TokenStore, User,
        UserRecord,
    };
    pub use syathir_core::config::Env;
    #[cfg(feature = "http")]
    pub use syathir_http::{
        ApiError, ApiResponse, CsrfConfig, CsrfProtection, CsrfToken, IdempotencyStore,
        LocationContext, OptionalLocationContext, OptionalTenantContext, RateLimiter,
        RateLimiterConfig, TenantContext,
    };
    #[cfg(feature = "http")]
    pub use syathir_http::routing::{delete, get, patch, post, put};
    #[cfg(feature = "mail")]
    pub use syathir_mail::{Mail, Mailable, Message};
    #[cfg(feature = "notify")]
    pub use syathir_notify::{Channel, Notifiable, Notification, Notifier};
    #[cfg(feature = "orm")]
    pub use syathir_orm::{boot_database, boot_database_url, boot_sqlite, DatabaseTransaction, Db, Factory, MemoryStore, Migrator, Model, Seeder};
    #[cfg(feature = "queue")]
    pub use syathir_queue::{FailedJob, Job, JobMetadata, MemoryQueue, Queue};
    #[cfg(feature = "resource")]
    pub use syathir_resource::{PaginatedResponse, PaginationMeta, PaginationQuery, Resource, ResourceObject};
    #[cfg(feature = "validation")]
    pub use syathir_validation::{FormReq, FormRequest, Validate, Validated};
    #[cfg(feature = "view")]
    pub use syathir_view::{render, render_template, ViewEngine};
    #[cfg(feature = "inertia")]
    pub use syathir_inertia::{Inertia, InertiaConfig, InertiaError, InertiaPage, InertiaResponse};
}


