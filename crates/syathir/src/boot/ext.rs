use super::*;

pub trait AppCoreExt {

    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static;
}

impl AppCoreExt for App {
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.set_service(value.clone()).layer(Extension(value))
    }
}

#[cfg(feature = "auth")]
pub trait AppAuthExt {

    fn with_auth(self, auth: Auth) -> Self;
}

#[cfg(feature = "auth")]
impl AppAuthExt for App {
    fn with_auth(self, auth: Auth) -> Self {
        self.set_service(auth.clone())
            .nest("/auth", auth_router())
            .route(
                "/.well-known/oauth-authorization-server",
                axum::routing::get(syathir_auth::oauth_metadata),
            )
            .route(
                "/.well-known/openid-configuration",
                axum::routing::get(syathir_auth::oauth_metadata),
            )
            .route(
                "/.well-known/jwks.json",
                axum::routing::get(syathir_auth::jwks_handler),
            )
            .layer(axum::middleware::from_fn(bearer_auth))
            .layer(Extension(auth))
    }
}

#[cfg(feature = "orm")]
pub trait AppDatabaseExt {

    fn with_database(self, db: Db) -> Self;

    fn with_replicated_database(self, db: ReplicatedDb) -> Self;

    fn with_clickhouse(self, ch: syathir_orm::ClickHouseClient) -> Self;
}

#[cfg(feature = "orm")]
impl AppDatabaseExt for App {
    fn with_database(self, db: Db) -> Self {
        self.with_replicated_database(ReplicatedDb::new(db, None))
    }

    fn with_replicated_database(self, db: ReplicatedDb) -> Self {
        let primary = db.write().clone();
        let db_for_probe = db.clone();
        let config_is_prod = self.app_config().server.env.is_production();
        self.set_service(primary.clone())
            .with_extension(primary)
            .with_extension(db)
            .with_readiness_probe(move || {
                let db = db_for_probe.clone();
                async move {
                    db.ping().await.map_err(|e| {
                        if config_is_prod || syathir_core::is_production() {
                            tracing::error!(error = %e, "Database readiness probe failed");
                            "database unavailable".to_string()
                        } else {
                            e.to_string()
                        }
                    })
                }
            })
    }

    fn with_clickhouse(self, ch: syathir_orm::ClickHouseClient) -> Self {
        let ch_for_probe = ch.clone();
        let ch_for_shutdown = ch.clone();
        let config_is_prod = self.app_config().server.env.is_production();
        self.set_service(ch.clone())
            .with_extension(ch)
            .on_shutdown(move || async move {
                if ch_for_shutdown.pending_count().await > 0 {
                    if let Err(err) = ch_for_shutdown.flush().await {
                        tracing::error!(error = %err, "ClickHouse graceful shutdown flush failed");
                    } else {
                        tracing::info!("ClickHouse buffer flushed on shutdown");
                    }
                }
            })
            .with_readiness_probe(move || {
                let ch = ch_for_probe.clone();
                async move {
                    ch.ping().await.map_err(|e| {
                        if config_is_prod || syathir_core::is_production() {
                            tracing::error!(error = %e, "ClickHouse readiness probe failed");
                            "clickhouse unavailable".to_string()
                        } else {
                            e.to_string()
                        }
                    })
                }
            })
    }
}

#[cfg(feature = "inertia")]
pub trait AppInertiaExt {

    fn with_inertia(self, config: InertiaConfig) -> Self;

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

macro_rules! impl_simple_service_ext {
    ($feat:literal, $trait_name:ident, $method:ident, $ty:ty, $doc:literal) => {
        #[cfg(feature = $feat)]
        #[doc = $doc]
        pub trait $trait_name {
            #[doc = $doc]
            fn $method(self, service: $ty) -> Self;
        }

        #[cfg(feature = $feat)]
        impl $trait_name for App {
            fn $method(self, service: $ty) -> Self {
                self.with_extension(service)
            }
        }
    };
}

impl_simple_service_ext!("view", AppViewExt, with_view_engine, ViewEngine, "Register custom [`ViewEngine`] for template rendering.");
impl_simple_service_ext!("mail", AppMailExt, with_mail, Mail, "Wire mail service: registers [`Mail`] in container & extensions.");
impl_simple_service_ext!("storage", AppStorageExt, with_storage, Storage, "Wire storage service: registers [`Storage`] disk manager in container & extensions.");
impl_simple_service_ext!("cache", AppCacheExt, with_cache, Cache, "Wire cache manager: registers [`Cache`] in container & extensions.");
impl_simple_service_ext!("event", AppEventExt, with_event_bus, EventBus, "Wire event bus: registers [`EventBus`] in container & extensions.");
impl_simple_service_ext!("search", AppSearchExt, with_search, Search, "Wire Search engine: registers [`Search`] in container & extensions.");
impl_simple_service_ext!("schedule", AppScheduleExt, with_scheduler, Schedule, "Wire task scheduler: registers [`Schedule`] in container & extensions.");
impl_simple_service_ext!("feature", AppFeatureExt, with_feature_flags, syathir_services::feature::FeatureManager, "Wire feature flags manager: registers [`syathir_services::feature::FeatureManager`] in container & extensions.");

#[cfg(feature = "queue")]
fn wire_queue_driver<Q>(app: App, queue: Q) -> App
where
    Q: syathir_services::queue::Queue + Clone + Send + Sync + 'static,
{
    let dyn_queue: Arc<dyn syathir_services::queue::Queue> = Arc::new(queue.clone());
    app.with_extension(queue).with_extension(dyn_queue)
}

#[cfg(feature = "queue")]
pub trait AppQueueExt {

    fn with_memory_queue(self, queue: MemoryQueue) -> Self;

    #[cfg(feature = "redis-queue")]
    fn with_redis_queue(self, queue: RedisQueue) -> Self;

    #[cfg(feature = "database-queue")]
    fn with_database_queue(self, queue: DatabaseQueue) -> Self;

    fn with_queue_dashboard(self, prefix: &str, queue: Arc<dyn syathir_services::queue::Queue>, app_name: &str) -> Self;
}

#[cfg(feature = "queue")]
impl AppQueueExt for App {
    fn with_memory_queue(self, queue: MemoryQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    #[cfg(feature = "redis-queue")]
    fn with_redis_queue(self, queue: RedisQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    #[cfg(feature = "database-queue")]
    fn with_database_queue(self, queue: DatabaseQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    fn with_queue_dashboard(self, prefix: &str, queue: Arc<dyn syathir_services::queue::Queue>, app_name: &str) -> Self {
        let state = syathir_services::queue::QueueDashboardState::new(queue, app_name);
        self.nest(prefix, syathir_services::queue::queue_dashboard_routes(state))
    }
}

#[cfg(feature = "notify")]
pub trait AppNotifyExt {

    fn with_notifier(self, notifier: Notifier) -> Self;

    #[cfg(feature = "database-notification")]
    fn with_database_notifications(self, db: &Db) -> Self;
}

#[cfg(feature = "notify")]
impl AppNotifyExt for App {
    fn with_notifier(self, notifier: Notifier) -> Self {
        self.with_extension(notifier)
    }

    #[cfg(feature = "database-notification")]
    fn with_database_notifications(self, db: &Db) -> Self {
        let channel = std::sync::Arc::new(syathir_services::notify::SqlDatabaseChannel::new(db.conn.clone()));
        let mut notifier = Notifier::new().with_database(channel.clone());
        #[cfg(feature = "mail")]
        if let Some(mail) = self.services().get::<syathir_services::mail::Mail>() {
            notifier = notifier.with_mail((*mail).clone());
        }
        self.with_extension(notifier).with_extension(channel)
    }
}

#[cfg(feature = "limiter")]
pub trait AppLimiterExt {

    fn with_limiter(self, limiter: Limiter) -> Self;

    fn with_tiered_limiter(self, limiter: TieredLimiter) -> Self;
}

#[cfg(feature = "limiter")]
impl AppLimiterExt for App {
    fn with_limiter(self, limiter: Limiter) -> Self {
        self.with_extension(limiter.clone())
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                syathir_services::limiter::rate_limit_middleware,
            ))
    }

    fn with_tiered_limiter(self, limiter: TieredLimiter) -> Self {
        self.with_extension(limiter)
    }
}

#[cfg(feature = "i18n")]
pub trait AppI18nExt {

    fn with_i18n(self, translator: Translator) -> Self;
}

#[cfg(feature = "i18n")]
impl AppI18nExt for App {
    fn with_i18n(self, translator: Translator) -> Self {
        self.with_extension(translator)
            .layer(axum::middleware::from_fn(syathir_http::i18n::locale_middleware))
    }
}

#[cfg(feature = "telemetry")]
pub trait AppTelemetryExt {

    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self;

    fn with_inspector(self, inspector: Arc<syathir_http::telemetry::Inspector>) -> Self;
}

#[cfg(feature = "telemetry")]
impl AppTelemetryExt for App {
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self {
        let reg_for_handler = registry.clone();
        let config_is_prod = self.app_config().server.env.is_production();
        self.with_extension(registry.clone())
            .route(
                "/metrics",
                axum::routing::get(move |headers: axum::http::HeaderMap| {
                    let r = reg_for_handler.clone();
                    async move {
                        use axum::response::IntoResponse;
                        if (config_is_prod || syathir_core::is_production())
                            && !syathir_core::env_bool("METRICS_PUBLIC", false)
                        {
                            let expected = std::env::var("METRICS_TOKEN")
                                .ok()
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let Some(expected_token) = expected else {
                                return (axum::http::StatusCode::NOT_FOUND, "Not Found")
                                    .into_response();
                            };
                            let provided = headers
                                .get(axum::http::header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                .and_then(syathir_core::proxy::extract_bearer_token)
                                .unwrap_or("");
                            if !syathir_core::proxy::constant_time_eq_bytes(
                                provided.as_bytes(),
                                expected_token.as_bytes(),
                            ) {
                                return (axum::http::StatusCode::UNAUTHORIZED, "Unauthorized")
                                    .into_response();
                            }
                        }
                        metrics_handler(axum::extract::State(r))
                            .await
                            .into_response()
                    }
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                registry,
                metrics_middleware,
            ))
            .layer(axum::middleware::from_fn(
                syathir_http::telemetry::request_id_middleware,
            ))
    }

    fn with_inspector(self, inspector: Arc<syathir_http::telemetry::Inspector>) -> Self {
        self.with_extension(inspector.clone())
            .merge(syathir_http::telemetry::inspector_routes(inspector.clone()))
            .layer(axum::middleware::from_fn_with_state(
                inspector,
                syathir_http::telemetry::inspector_middleware,
            ))
    }
}

pub trait AppFramework: AppCoreExt + Sized {}

impl AppFramework for App {}


#[cfg(all(feature = "http", feature = "orm"))]
#[derive(serde::Deserialize)]
struct AutoCrudQuery {
    #[serde(default = "auto_crud_default_page")]
    page: u64,
    #[serde(default = "auto_crud_default_per_page")]
    per_page: u64,
    #[serde(default)]
    q: Option<String>,
}

#[cfg(all(feature = "http", feature = "orm"))]
fn auto_crud_default_page() -> u64 {
    1
}

#[cfg(all(feature = "http", feature = "orm"))]
fn auto_crud_default_per_page() -> u64 {
    20
}

#[cfg(all(feature = "http", feature = "orm"))]
pub trait RouteGroupAutoCrudExt {
    fn auto_crud<M>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static;

    fn auto_crud_searchable<M>(self, prefix: &str, search_cols: &'static [&'static str]) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static;
}

#[cfg(all(feature = "http", feature = "orm"))]
impl RouteGroupAutoCrudExt for syathir_http::RouteGroup {
    fn auto_crud<M>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static,
    {
        use syathir_http::{created, ok, ApiError, ApiResult, CreatedResult, Json, Path, Query};
        use syathir_orm::Db;

        async fn index<M: syathir_orm::Record + serde::Serialize + 'static>(
            db: Db,
            Query(q): Query<AutoCrudQuery>,
        ) -> ApiResult {
            let page = M::query(&db)
                .order_desc(M::PK)
                .paginate(q.page, q.per_page)
                .await?;
            ok(serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?)
        }

        async fn show<M: syathir_orm::Record + serde::Serialize + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let item = M::find_or_fail(&db, id).await?;
            ok(serde_json::to_value(item).map_err(|e| ApiError::internal(e.to_string()))?)
        }

        async fn store<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Json(body): Json<M>,
        ) -> CreatedResult {
            let id = body.insert(&db).await?;
            created(serde_json::json!({ "id": id }))
        }

        async fn update<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Path(id): Path<i64>,
            Json(body): Json<M>,
        ) -> ApiResult {
            let fields = body.update_fields();
            let pairs: Vec<(&str, syathir_orm::Value)> = fields.into_iter().collect();
            let updated = db
                .table(M::TABLE)
                .where_eq(M::PK, id)
                .update(&pairs)
                .await?;
            if updated == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "updated": updated }))
        }

        async fn destroy<M: syathir_orm::Record + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let deleted = M::delete_by_id(&db, id).await?;
            if deleted == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "deleted": deleted }))
        }

        self.crud(prefix, index::<M>, store::<M>, show::<M>, update::<M>, destroy::<M>)
    }

    fn auto_crud_searchable<M>(self, prefix: &str, search_cols: &'static [&'static str]) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static,
    {
        use syathir_http::{created, ok, ApiError, ApiResult, CreatedResult, Json, Path, Query};
        use syathir_orm::Db;

        let index = move |db: Db, Query(q): Query<AutoCrudQuery>| async move {
            let page = M::query(&db)
                .search(search_cols, q.q.as_deref())
                .order_desc(M::PK)
                .paginate(q.page, q.per_page)
                .await?;
            ok(serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?)
        };

        async fn show<M: syathir_orm::Record + serde::Serialize + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let item = M::find_or_fail(&db, id).await?;
            ok(serde_json::to_value(item).map_err(|e| ApiError::internal(e.to_string()))?)
        }

        async fn store<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Json(body): Json<M>,
        ) -> CreatedResult {
            let id = body.insert(&db).await?;
            created(serde_json::json!({ "id": id }))
        }

        async fn update<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Path(id): Path<i64>,
            Json(body): Json<M>,
        ) -> ApiResult {
            let fields = body.update_fields();
            let pairs: Vec<(&str, syathir_orm::Value)> = fields.into_iter().collect();
            let updated = db
                .table(M::TABLE)
                .where_eq(M::PK, id)
                .update(&pairs)
                .await?;
            if updated == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "updated": updated }))
        }

        async fn destroy<M: syathir_orm::Record + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let deleted = M::delete_by_id(&db, id).await?;
            if deleted == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "deleted": deleted }))
        }

        self.crud(prefix, index, store::<M>, show::<M>, update::<M>, destroy::<M>)
    }
}
