use axum::Extension;
use syathir_http::App;

#[cfg(feature = "auth")]
use syathir_auth::{auth_router, bearer_auth, Auth};

#[cfg(feature = "orm")]
use syathir_orm::{Db, ReplicatedDb};

#[cfg(feature = "inertia")]
use syathir_http::inertia::InertiaConfig;

#[cfg(feature = "view")]
use syathir_http::view::ViewEngine;

#[cfg(feature = "mail")]
use syathir_services::mail::Mail;

#[cfg(feature = "storage")]
use syathir_services::storage::Storage;

#[cfg(feature = "queue")]
use syathir_services::queue::MemoryQueue;

#[cfg(all(feature = "queue", feature = "redis-queue"))]
use syathir_services::queue::RedisQueue;

#[cfg(all(feature = "queue", feature = "database-queue"))]
use syathir_services::queue::DatabaseQueue;

#[cfg(feature = "notify")]
use syathir_services::notify::Notifier;

#[cfg(feature = "cache")]
use syathir_services::cache::Cache;

#[cfg(feature = "limiter")]
use syathir_services::limiter::{Limiter, TieredLimiter};

#[cfg(feature = "event")]
use syathir_services::event::EventBus;

#[cfg(feature = "i18n")]
use syathir_http::i18n::Translator;

#[cfg(feature = "telemetry")]
use syathir_http::telemetry::{metrics_handler, metrics_middleware, MetricsRegistry};

#[cfg(feature = "search")]
use syathir_services::search::Search;

#[cfg(feature = "schedule")]
use syathir_services::schedule::Schedule;

mod ext;
pub use ext::*;

#[cfg(feature = "auth")]
mod auth_boot;
mod cli_cmds;
mod infra_boot;
mod services_boot;

#[allow(unused_imports)]
use cli_cmds::*;

#[derive(Clone, Debug)]
pub struct BootOptions {
    pub mount_auth_routes: bool,
    pub auto_migrate: bool,
    pub skip_auto_migrate_for_cli_subcommand: bool,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self {
            mount_auth_routes: true,
            auto_migrate: true,
            skip_auto_migrate_for_cli_subcommand: true,
        }
    }
}

impl BootOptions {
    pub fn without_auth_routes(mut self) -> Self {
        self.mount_auth_routes = false;
        self
    }

    pub fn with_auto_migrate(mut self, enabled: bool) -> Self {
        self.auto_migrate = enabled;
        self
    }

    pub fn skip_auto_migrate_for_cli_subcommand(mut self, skip: bool) -> Self {
        self.skip_auto_migrate_for_cli_subcommand = skip;
        self
    }
}

#[allow(dead_code)]
pub(super) struct BootCtx<'a> {
    pub(super) config: &'a syathir_core::config::AppConfig,
    pub(super) is_prod: bool,
    pub(super) auto_ensure_tables: bool,
    #[cfg(feature = "orm")]
    pub(super) maybe_db: Option<syathir_orm::Db>,
    #[cfg(feature = "queue")]
    pub(super) job_registry: syathir_services::queue::JobRegistry,
}

pub trait AppBootExt {
    fn boot(
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    fn boot_with_options(
        config: syathir_core::config::AppConfig,
        options: BootOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;
}

impl AppBootExt for App {
    fn boot(
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>
    {
        Box::pin(async {
            let config = syathir_core::config::AppConfig::from_env()?;
            Self::boot_with_config(config).await
        })
    }

    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>
    {
        Self::boot_with_options(config, BootOptions::default())
    }

    fn boot_with_options(
        config: syathir_core::config::AppConfig,
        options: BootOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>
    {
        Box::pin(async move {
            #[cfg(feature = "telemetry")]
            if !syathir_http::telemetry::init_subscriber(
                syathir_http::telemetry::TelemetryConfig::from_app_config(&config),
            ) {
                tracing::debug!(
                    "Tracing subscriber already initialized prior to boot_with_options"
                );
            }

            let _mount_auth_routes = options.mount_auth_routes;
            let _auto_migrate = options.auto_migrate;
            let _skip_auto_migrate_for_cli_subcommand =
                options.skip_auto_migrate_for_cli_subcommand;
            let mut app = App::with_app_config(config.clone()).with_health_checks();

            let is_prod =
                config.server.env.is_production_like() || syathir_core::is_production_like();

            #[allow(unused_variables)]
            let auto_ensure_tables = syathir_core::env_bool("DB_AUTO_ENSURE_TABLES", !is_prod);

            #[cfg(feature = "storage")]
            {
                app = infra_boot::boot_storage(app, &config)?;
            }

            #[cfg(feature = "orm")]
            let maybe_db = {
                let (next_app, db) = infra_boot::boot_database(app, &config, &options).await?;
                app = next_app;
                db
            };

            #[cfg(all(feature = "orm", feature = "clickhouse"))]
            if let Some(ch_cfg) = syathir_orm::ClickHouseConfig::optional_from_env() {
                let ch = syathir_orm::ClickHouseClient::new(ch_cfg);
                app = app.with_clickhouse(ch);
            }

            #[allow(unused_variables)]
            let ctx = BootCtx {
                config: &config,
                is_prod,
                auto_ensure_tables,
                #[cfg(feature = "orm")]
                maybe_db,
                #[cfg(feature = "queue")]
                job_registry: syathir_services::queue::JobRegistry::new(),
            };

            #[cfg(feature = "cache")]
            {
                app = infra_boot::boot_cache(app, &ctx).await?;
            }

            #[cfg(feature = "queue")]
            {
                app = infra_boot::boot_queue(app, &ctx).await?;
            }

            #[cfg(feature = "event")]
            {
                app = infra_boot::boot_event(app);
            }

            #[cfg(feature = "inertia")]
            {
                app = app.with_inertia(syathir_http::inertia::InertiaConfig::default());
            }

            #[cfg(feature = "view")]
            {
                app = infra_boot::boot_view(app, &config);
            }

            #[cfg(feature = "i18n")]
            {
                let translator = syathir_http::i18n::Translator::from_config(&config.i18n);
                app = app.with_i18n(translator);
            }

            #[cfg(feature = "limiter")]
            {
                // Wired BEFORE `with_auth` so `bearer_auth` (outer layer) verifies tokens/sessions
                // first and sets `VerifiedIdentity` before `rate_limit_middleware` runs.
                app = infra_boot::boot_limiter(app, &ctx).await?;
            }

            #[cfg(feature = "auth")]
            {
                app = auth_boot::boot_auth(app, &ctx, _mount_auth_routes).await?;
            }

            #[cfg(feature = "mail")]
            {
                app = services_boot::boot_mail(app, &ctx)?;
            }

            #[cfg(feature = "notify")]
            {
                app = services_boot::boot_notify(app, &ctx).await?;
            }

            #[cfg(feature = "feature")]
            {
                app = services_boot::boot_feature_flags(app, &ctx).await?;
            }

            #[cfg(feature = "telemetry")]
            {
                let registry = std::sync::Arc::new(syathir_http::telemetry::MetricsRegistry::new());
                registry.install_sql_metrics_observer();
                app = app.with_telemetry(registry);

                if !is_prod || syathir_core::env_bool("INSPECTOR_ENABLED", false) {
                    let inspector =
                        std::sync::Arc::new(syathir_http::telemetry::Inspector::default());
                    app = app.with_inspector(inspector);
                }
            }

            #[cfg(feature = "schedule")]
            {
                app = services_boot::boot_schedule(app, &ctx).await?;
            }

            #[cfg(feature = "search")]
            {
                app = services_boot::boot_search(app, &ctx).await?;
            }

            if syathir_core::env_bool("OPENAPI_ENABLED", !is_prod) {
                let docs_path = syathir_core::env_or("OPENAPI_DOCS_PATH", "/docs");
                let spec_path = syathir_core::env_or("OPENAPI_SPEC_PATH", "/openapi.json");
                app = app.with_deferred_openapi(&docs_path, &spec_path);
            }

            app = app.with_defaults().with_default_maintenance();

            app = app.with_public_dir();

            Ok(app)
        })
    }
}

#[cfg(any(feature = "queue", feature = "schedule"))]
#[cfg(test)]
mod tests;
