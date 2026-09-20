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
}

/// Backwards-compatible alias for [`AppFramework`].
pub use AppFramework as AppAuth;
