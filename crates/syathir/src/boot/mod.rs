use axum::Extension;
use syathir_http::App;

#[cfg(feature = "auth")]
use syathir_auth::{auth_router, bearer_auth, Auth};

#[cfg(feature = "orm")]
use syathir_orm::{Db, ReplicatedDb};

#[cfg(feature = "inertia")]
use syathir_http::inertia::InertiaConfig;

#[cfg(feature = "inertia")]
use syathir_http::view::ViewEngine;

#[cfg(all(feature = "services", feature = "redis"))]
use syathir_services::queue::RedisQueue;
#[cfg(feature = "services")]
use syathir_services::{
    cache::Cache,
    event::EventBus,
    limiter::{Limiter, TieredLimiter},
    mail::Mail,
    notify::Notifier,
    queue::{DatabaseQueue, MemoryQueue},
    schedule::Schedule,
    search::Search,
    storage::Storage,
};

use syathir_http::i18n::Translator;
#[cfg(feature = "telemetry")]
use syathir_http::telemetry::{metrics_handler, metrics_middleware, MetricsRegistry};

mod ext;
pub use ext::*;

#[cfg(feature = "auth")]
mod auth_boot;
mod cli_cmds;
mod infra_boot;
mod services_boot;

#[allow(unused_imports)]
use cli_cmds::*;

/// Configuration options for `BootOptions` in boot.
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
    #[cfg(feature = "services")]
    pub(super) job_registry: syathir_services::queue::JobRegistry,
}

/// Trait defining `AppBootExt` behavior for boot.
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
            let _ = syathir_core::config::load_dotenv_into_process();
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
            let mut app = Self::with_app_config(config.clone()).with_health_checks();

            let is_prod =
                config.server.env.is_production_like() || syathir_core::is_production_like();

            #[allow(unused_variables)]
            let auto_ensure_tables = syathir_core::env_bool("DB_AUTO_ENSURE_TABLES", !is_prod);

            #[cfg(feature = "services")]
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
                #[cfg(feature = "services")]
                job_registry: syathir_services::queue::JobRegistry::new(),
            };

            #[cfg(feature = "services")]
            {
                app = infra_boot::boot_cache(app, &ctx).await?;
                app = infra_boot::boot_queue(app, &ctx).await?;
                app = infra_boot::boot_event(app);
            }

            #[cfg(feature = "inertia")]
            {
                app = app.with_inertia(syathir_http::inertia::InertiaConfig::default());
                app = infra_boot::boot_view(app, &config);
            }

            {
                let translator = syathir_http::i18n::Translator::from_config(&config.i18n);
                app = app.with_i18n(translator);
            }

            #[cfg(feature = "services")]
            {
                // Wired BEFORE `with_auth` so `bearer_auth` (outer layer) verifies tokens/sessions
                // first and sets `VerifiedIdentity` before `rate_limit_middleware` runs.
                app = infra_boot::boot_limiter(app, &ctx).await?;
            }

            #[cfg(feature = "auth")]
            {
                app = auth_boot::boot_auth(app, &ctx, _mount_auth_routes).await?;
            }

            #[cfg(feature = "services")]
            {
                app = services_boot::boot_mail(app, &ctx)?;
                app = services_boot::boot_notify(app, &ctx).await?;
                app = services_boot::boot_feature_flags(app, &ctx).await?;
            }

            #[cfg(feature = "telemetry")]
            {
                let registry = std::sync::Arc::new(syathir_http::telemetry::MetricsRegistry::new());
                registry.install_sql_metrics_observer();
                app = app.with_telemetry(registry);

                #[cfg(feature = "otlp")]
                {
                    app = app.on_shutdown(|| async {
                        let flushed = syathir_http::telemetry::flush_otlp().await;
                        if flushed > 0 {
                            tracing::debug!(flushed, "OTLP trace exporter flushed on shutdown");
                        }
                    });
                }

                if !is_prod || syathir_core::env_bool("INSPECTOR_ENABLED", false) {
                    let inspector =
                        std::sync::Arc::new(syathir_http::telemetry::Inspector::default());
                    app = app.with_inspector(inspector);
                }
            }

            #[cfg(feature = "services")]
            {
                app = services_boot::boot_schedule(app, &ctx).await?;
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

#[cfg(feature = "services")]
#[cfg(test)]
mod tests;
