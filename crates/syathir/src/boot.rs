//! Framework-facing extension traits on [`App`] — unifying database, auth, inertia, view, and services.
//!
//! Rather than a single monolithic "god trait", Syathir provides modular, feature-gated
//! extension traits for each application capability while unifying them under [`AppFramework`].

use std::sync::Arc;
use axum::Extension;
use syathir_http::App;

#[cfg(feature = "auth")]
use syathir_auth::{auth_router, bearer_auth, Auth};

#[cfg(feature = "orm")]
use syathir_orm::Db;

#[cfg(feature = "inertia")]
use syathir_inertia::InertiaConfig;

#[cfg(feature = "view")]
use syathir_view::ViewEngine;

#[cfg(feature = "mail")]
use syathir_mail::Mail;

#[cfg(feature = "storage")]
use syathir_storage::Storage;

#[cfg(feature = "queue")]
use syathir_queue::MemoryQueue;

#[cfg(all(feature = "queue", feature = "redis-queue"))]
use syathir_queue::RedisQueue;

#[cfg(all(feature = "queue", feature = "database-queue"))]
use syathir_queue::DatabaseQueue;

#[cfg(feature = "notify")]
use syathir_notify::Notifier;

#[cfg(feature = "cache")]
use syathir_cache::Cache;

#[cfg(feature = "limiter")]
use syathir_limiter::Limiter;

#[cfg(feature = "event")]
use syathir_event::EventBus;

#[cfg(feature = "i18n")]
use syathir_i18n::Translator;

#[cfg(feature = "telemetry")]
use syathir_telemetry::{metrics_handler, metrics_middleware, MetricsRegistry};

#[cfg(feature = "scout")]
use syathir_scout::Scout;

#[cfg(feature = "schedule")]
use syathir_schedule::Schedule;

/// Core application extension trait for general typed state wiring.
pub trait AppCoreExt {
    /// Attach any `Clone + Send + Sync` value as an Axum extension and service container entry.
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static;
}

impl AppCoreExt for App {
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.map_router(|r| r.layer(Extension(value)))
    }
}

#[cfg(feature = "auth")]
/// Authentication extension methods on [`App`].
pub trait AppAuthExt {
    /// Mount `/auth/login` + `/auth/me` + `/auth/logout`, inject [`Auth`], and run [`bearer_auth`].
    fn with_auth(self, auth: Auth) -> Self;
}

#[cfg(feature = "auth")]
impl AppAuthExt for App {
    fn with_auth(self, auth: Auth) -> Self {
        self.nest("/auth", auth_router()).map_router(|r| {
            r.layer(axum::middleware::from_fn(bearer_auth))
                .layer(Extension(auth))
        })
    }
}

#[cfg(feature = "orm")]
/// Database and persistence extension methods on [`App`].
pub trait AppDatabaseExt {
    /// Wire database connection: registers `Db` in container & extensions,
    /// and automatically attaches a `/readyz` readiness probe checking `db.ping()`.
    fn with_database(self, db: Db) -> Self;
}

#[cfg(feature = "orm")]
impl AppDatabaseExt for App {
    fn with_database(self, db: Db) -> Self {
        let db_for_probe = db.clone();
        self.set_service(db.clone())
            .with_extension(db)
            .with_readiness_probe(move || {
                let db = db_for_probe.clone();
                async move { db.ping().await.map_err(|e| e.to_string()) }
            })
    }
}

#[cfg(feature = "inertia")]
/// Inertia.js protocol extension methods on [`App`].
pub trait AppInertiaExt {
    /// Configure Inertia.js server protocol with custom [`InertiaConfig`].
    fn with_inertia(self, config: InertiaConfig) -> Self;

    /// Configure Inertia.js server protocol with a specific asset version string.
    fn with_inertia_version(self, version: impl Into<String>) -> Self;
}

#[cfg(feature = "inertia")]
impl AppInertiaExt for App {
    fn with_inertia(self, config: InertiaConfig) -> Self {
        let config_arc = Arc::new(config);
        self.with_extension(config_arc)
    }

    fn with_inertia_version(self, version: impl Into<String>) -> Self {
        self.with_inertia(InertiaConfig::new(version))
    }
}

#[cfg(feature = "view")]
/// Template rendering extension methods on [`App`].
pub trait AppViewExt {
    /// Register custom [`ViewEngine`] for template rendering.
    fn with_view_engine(self, engine: ViewEngine) -> Self;
}

#[cfg(feature = "view")]
impl AppViewExt for App {
    fn with_view_engine(self, engine: ViewEngine) -> Self {
        self.set_service(engine.clone()).with_extension(engine)
    }
}

#[cfg(feature = "mail")]
/// Mail service extension methods on [`App`].
pub trait AppMailExt {
    /// Wire mail service: registers [`Mail`] in container & extensions.
    fn with_mail(self, mail: Mail) -> Self;
}

#[cfg(feature = "mail")]
impl AppMailExt for App {
    fn with_mail(self, mail: Mail) -> Self {
        self.set_service(mail.clone()).with_extension(mail)
    }
}

#[cfg(feature = "storage")]
/// Cloud and local disk storage extension methods on [`App`].
pub trait AppStorageExt {
    /// Wire storage service: registers [`Storage`] disk manager in container & extensions.
    fn with_storage(self, storage: Storage) -> Self;
}

#[cfg(feature = "storage")]
impl AppStorageExt for App {
    fn with_storage(self, storage: Storage) -> Self {
        self.set_service(storage.clone()).with_extension(storage)
    }
}

#[cfg(feature = "queue")]
/// Asynchronous job queue extension methods on [`App`].
pub trait AppQueueExt {
    /// Wire in-memory queue: registers [`MemoryQueue`] in container & extensions.
    fn with_memory_queue(self, queue: MemoryQueue) -> Self;

    #[cfg(feature = "redis-queue")]
    /// Wire Redis distributed queue: registers [`RedisQueue`] in container & extensions.
    fn with_redis_queue(self, queue: RedisQueue) -> Self;

    #[cfg(feature = "database-queue")]
    /// Wire database queue: registers [`DatabaseQueue`] in container & extensions.
    fn with_database_queue(self, queue: DatabaseQueue) -> Self;
}

#[cfg(feature = "queue")]
impl AppQueueExt for App {
    fn with_memory_queue(self, queue: MemoryQueue) -> Self {
        self.set_service(queue.clone()).with_extension(queue)
    }

    #[cfg(feature = "redis-queue")]
    fn with_redis_queue(self, queue: RedisQueue) -> Self {
        self.set_service(queue.clone()).with_extension(queue)
    }

    #[cfg(feature = "database-queue")]
    fn with_database_queue(self, queue: DatabaseQueue) -> Self {
        self.set_service(queue.clone()).with_extension(queue)
    }
}

#[cfg(feature = "notify")]
/// Real-time and persistent notification extension methods on [`App`].
pub trait AppNotifyExt {
    /// Wire notification dispatcher: registers [`Notifier`] in container & extensions.
    fn with_notifier(self, notifier: Notifier) -> Self;

    #[cfg(feature = "orm")]
    /// Wire persistent database notifications using the active [`Db`] connection.
    fn with_database_notifications(self, db: &Db) -> Self;
}

#[cfg(feature = "notify")]
impl AppNotifyExt for App {
    fn with_notifier(self, notifier: Notifier) -> Self {
        self.set_service(notifier.clone()).with_extension(notifier)
    }

    #[cfg(feature = "orm")]
    fn with_database_notifications(self, db: &Db) -> Self {
        let channel = std::sync::Arc::new(syathir_notify::SqlDatabaseChannel::new(db.conn.clone()));
        let notifier = Notifier::new().with_database(channel.clone());
        self.set_service(notifier.clone())
            .with_extension(notifier)
            .set_service(channel.clone())
            .with_extension(channel)
    }
}

#[cfg(feature = "cache")]
/// Cache service extension methods on [`App`].
pub trait AppCacheExt {
    /// Wire cache manager: registers [`Cache`] in container & extensions.
    fn with_cache(self, cache: Cache) -> Self;
}

#[cfg(feature = "cache")]
impl AppCacheExt for App {
    fn with_cache(self, cache: Cache) -> Self {
        self.set_service(cache.clone()).with_extension(cache)
    }
}

#[cfg(feature = "limiter")]
/// Rate limiter extension methods on [`App`].
pub trait AppLimiterExt {
    /// Wire rate limiter: registers [`Limiter`] in container & extensions.
    fn with_limiter(self, limiter: Limiter) -> Self;
}

#[cfg(feature = "limiter")]
impl AppLimiterExt for App {
    fn with_limiter(self, limiter: Limiter) -> Self {
        self.set_service(limiter.clone()).with_extension(limiter)
    }
}

#[cfg(feature = "event")]
/// Domain event bus extension methods on [`App`].
pub trait AppEventExt {
    /// Wire event bus: registers [`EventBus`] in container & extensions.
    fn with_event_bus(self, bus: EventBus) -> Self;
}

#[cfg(feature = "event")]
impl AppEventExt for App {
    fn with_event_bus(self, bus: EventBus) -> Self {
        self.set_service(bus.clone()).with_extension(bus)
    }
}

#[cfg(feature = "i18n")]
/// Internationalization extension methods on [`App`].
pub trait AppI18nExt {
    /// Wire translator: registers [`Translator`] in container & extensions.
    fn with_i18n(self, translator: Translator) -> Self;
}

#[cfg(feature = "i18n")]
impl AppI18nExt for App {
    fn with_i18n(self, translator: Translator) -> Self {
        self.set_service(translator.clone()).with_extension(translator)
    }
}

#[cfg(feature = "telemetry")]
/// Observability and Prometheus telemetry extension methods on [`App`].
pub trait AppTelemetryExt {
    /// Wire telemetry: registers [`MetricsRegistry`] in container & extensions,
    /// mounts `GET /metrics` Prometheus exposition endpoint, and attaches metrics recording middleware.
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self;
}

#[cfg(feature = "telemetry")]
impl AppTelemetryExt for App {
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self {
        let reg_for_handler = registry.clone();
        self.set_service(registry.clone())
            .with_extension(registry.clone())
            .route(
                "/metrics",
                axum::routing::get(move || {
                    let r = reg_for_handler.clone();
                    async move { metrics_handler(axum::extract::State(r)).await }
                }),
            )
            .map_router(|r| {
                r.layer(axum::middleware::from_fn_with_state(
                    registry,
                    metrics_middleware,
                ))
            })
    }
}

#[cfg(feature = "scout")]
/// Full-text search engine extension methods on [`App`].
pub trait AppScoutExt {
    /// Wire Scout search engine: registers [`Scout`] in container & extensions.
    fn with_scout(self, scout: Scout) -> Self;
}

#[cfg(feature = "scout")]
impl AppScoutExt for App {
    fn with_scout(self, scout: Scout) -> Self {
        self.set_service(scout.clone()).with_extension(scout)
    }
}

#[cfg(feature = "schedule")]
/// Task scheduler extension methods on [`App`].
pub trait AppScheduleExt {
    /// Wire task scheduler: registers [`Schedule`] in container & extensions.
    fn with_scheduler(self, schedule: Schedule) -> Self;
}

#[cfg(feature = "schedule")]
impl AppScheduleExt for App {
    fn with_scheduler(self, schedule: Schedule) -> Self {
        self.set_service(schedule.clone()).with_extension(schedule)
    }
}

/// Unified umbrella integration trait for [`App`].
pub trait AppFramework: AppCoreExt + Sized {}

impl AppFramework for App {}
