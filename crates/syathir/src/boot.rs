//! Framework-facing extension methods on [`App`] — unifying database, auth, inertia, view, and services.

use axum::Extension;
use syathir_http::App;

#[cfg(feature = "auth")]
use syathir_auth::{auth_router, bearer_auth, Auth};

#[cfg(feature = "orm")]
use syathir_orm::Db;

#[cfg(feature = "inertia")]
use std::sync::Arc;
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

/// Unified framework integration trait for [`App`].
pub trait AppFramework {
    /// Attach any `Clone + Send + Sync` value as an Axum extension and service container entry.
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static;

    #[cfg(feature = "auth")]
    /// Mount `/auth/login` + `/auth/me` + `/auth/logout`, inject [`Auth`], and run [`bearer_auth`].
    fn with_auth(self, auth: Auth) -> Self;

    #[cfg(feature = "orm")]
    /// Wire database connection: registers `Db` in container & extensions,
    /// and automatically attaches a `/readyz` readiness probe checking `db.ping()`.
    fn with_database(self, db: Db) -> Self;

    #[cfg(feature = "inertia")]
    /// Configure Inertia.js server protocol with custom [`InertiaConfig`].
    fn with_inertia(self, config: InertiaConfig) -> Self;

    #[cfg(feature = "inertia")]
    /// Configure Inertia.js server protocol with a specific asset version string.
    fn with_inertia_version(self, version: impl Into<String>) -> Self;

    #[cfg(feature = "view")]
    /// Register custom [`ViewEngine`] for template rendering.
    fn with_view_engine(self, engine: ViewEngine) -> Self;

    #[cfg(feature = "mail")]
    /// Wire mail service: registers [`Mail`] in container & extensions.
    fn with_mail(self, mail: Mail) -> Self;

    #[cfg(feature = "storage")]
    /// Wire storage service: registers [`Storage`] disk manager in container & extensions.
    fn with_storage(self, storage: Storage) -> Self;

    #[cfg(feature = "queue")]
    /// Wire in-memory queue: registers [`MemoryQueue`] in container & extensions.
    fn with_memory_queue(self, queue: MemoryQueue) -> Self;

    #[cfg(all(feature = "queue", feature = "redis-queue"))]
    /// Wire Redis distributed queue: registers [`RedisQueue`] in container & extensions.
    fn with_redis_queue(self, queue: RedisQueue) -> Self;

    #[cfg(all(feature = "queue", feature = "database-queue"))]
    /// Wire database queue: registers [`DatabaseQueue`] in container & extensions.
    fn with_database_queue(self, queue: DatabaseQueue) -> Self;

    #[cfg(feature = "notify")]
    /// Wire notification dispatcher: registers [`Notifier`] in container & extensions.
    fn with_notifier(self, notifier: Notifier) -> Self;

    #[cfg(all(feature = "notify", feature = "orm"))]
    /// Wire persistent database notifications using the active [`Db`] connection.
    fn with_database_notifications(self, db: &Db) -> Self;
}

impl AppFramework for App {
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.map_router(|r| r.layer(Extension(value)))
    }

    #[cfg(feature = "auth")]
    fn with_auth(self, auth: Auth) -> Self {
        self.nest("/auth", auth_router()).map_router(|r| {
            r.layer(axum::middleware::from_fn(bearer_auth))
                .layer(Extension(auth))
        })
    }

    #[cfg(feature = "orm")]
    fn with_database(self, db: Db) -> Self {
        let db_for_probe = db.clone();
        self.set_service(db.clone())
            .with_extension(db)
            .with_readiness_probe(move || {
                let db = db_for_probe.clone();
                async move { db.ping().await.map_err(|e| e.to_string()) }
            })
    }

    #[cfg(feature = "inertia")]
    fn with_inertia(self, config: InertiaConfig) -> Self {
        let config_arc = Arc::new(config);
        self.with_extension(config_arc)
    }

    #[cfg(feature = "inertia")]
    fn with_inertia_version(self, version: impl Into<String>) -> Self {
        self.with_inertia(InertiaConfig::new(version))
    }

    #[cfg(feature = "view")]
    fn with_view_engine(self, engine: ViewEngine) -> Self {
        self.set_service(engine.clone()).with_extension(engine)
    }

    #[cfg(feature = "mail")]
    fn with_mail(self, mail: Mail) -> Self {
        self.set_service(mail.clone()).with_extension(mail)
    }

    #[cfg(feature = "storage")]
    fn with_storage(self, storage: Storage) -> Self {
        self.set_service(storage.clone()).with_extension(storage)
    }

    #[cfg(feature = "queue")]
    fn with_memory_queue(self, queue: MemoryQueue) -> Self {
        self.set_service(queue.clone()).with_extension(queue)
    }

    #[cfg(all(feature = "queue", feature = "redis-queue"))]
    fn with_redis_queue(self, queue: RedisQueue) -> Self {
        self.set_service(queue.clone()).with_extension(queue)
    }

    #[cfg(all(feature = "queue", feature = "database-queue"))]
    fn with_database_queue(self, queue: DatabaseQueue) -> Self {
        self.set_service(queue.clone()).with_extension(queue)
    }

    #[cfg(feature = "notify")]
    fn with_notifier(self, notifier: Notifier) -> Self {
        self.set_service(notifier.clone()).with_extension(notifier)
    }

    #[cfg(all(feature = "notify", feature = "orm"))]
    fn with_database_notifications(self, db: &Db) -> Self {
        let channel = std::sync::Arc::new(syathir_notify::SqlDatabaseChannel::new(db.conn.clone()));
        let notifier = Notifier::new().with_database(channel.clone());
        self.set_service(notifier.clone())
            .with_extension(notifier)
            .set_service(channel.clone())
            .with_extension(channel)
    }
}

/// Backwards-compatible alias for [`AppFramework`].
pub use AppFramework as AppAuth;
