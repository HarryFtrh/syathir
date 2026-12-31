#[cfg(any(feature = "inertia", feature = "services", feature = "telemetry"))]
use std::sync::Arc;

use super::*;

/// Trait defining `AppCoreExt` behavior for ext.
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

/// Trait defining `AppAuthExt` behavior for ext.
#[cfg(feature = "auth")]
pub trait AppAuthExt {
    fn with_auth(self, auth: Auth) -> Self;

    fn with_auth_without_routes(self, auth: Auth) -> Self;
}

#[cfg(feature = "auth")]
impl AppAuthExt for App {
    fn with_auth(self, auth: Auth) -> Self {
        use syathir_http::routing::RouteEntry;
        let trimmed = auth.config().mount_prefix.trim().trim_end_matches('/');
        let prefix = if trimmed.is_empty() || trimmed == "/" {
            syathir_core::config::DEFAULT_AUTH_MOUNT_PREFIX.to_string()
        } else if trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            format!("/{trimmed}")
        };
        let auth_routes = vec![
            RouteEntry {
                method: "post".into(),
                path: format!("{prefix}/login"),
                summary: Some("Authenticate user and issue bearer token + session cookie".into()),
                tags: vec!["Auth".into()],
            },
            RouteEntry {
                method: "get".into(),
                path: format!("{prefix}/me"),
                summary: Some("Get currently authenticated user profile".into()),
                tags: vec!["Auth".into()],
            },
            RouteEntry {
                method: "get".into(),
                path: format!("{prefix}/sessions"),
                summary: Some("List active persistent device sessions".into()),
                tags: vec!["Auth".into()],
            },
            RouteEntry {
                method: "delete".into(),
                path: format!("{prefix}/sessions/{{session_id}}"),
                summary: Some("Revoke a specific device session".into()),
                tags: vec!["Auth".into()],
            },
            RouteEntry {
                method: "post".into(),
                path: format!("{prefix}/sessions/revoke-others"),
                summary: Some("Revoke all other device sessions".into()),
                tags: vec!["Auth".into()],
            },
            RouteEntry {
                method: "post".into(),
                path: format!("{prefix}/logout"),
                summary: Some("Revoke current session/token".into()),
                tags: vec!["Auth".into()],
            },
            RouteEntry {
                method: "post".into(),
                path: format!("{prefix}/logout-all"),
                summary: Some("Revoke all sessions for authenticated user".into()),
                tags: vec!["Auth".into()],
            },
        ];

        self.set_service(auth.clone())
            .nest(&prefix, auth_router())
            .public_route("post", &format!("{prefix}/login"))
            .with_openapi_entries(auth_routes)
            .with_openapi_schema(
                "LoginRequest",
                serde_json::json!({
                    "type": "object",
                    "required": ["email", "password"],
                    "properties": {
                        "email": { "type": "string", "format": "email" },
                        "password": { "type": "string" },
                        "remember_me": { "type": "boolean" }
                    }
                }),
            )
            .with_openapi_schema(
                "AuthUserResponse",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "email": { "type": "string", "format": "email" },
                        "name": { "type": "string" },
                        "role": { "type": "string" },
                        "roles": { "type": "array", "items": { "type": "string" } },
                        "permissions": { "type": "array", "items": { "type": "string" } },
                        "is_active": { "type": "boolean" }
                    }
                }),
            )
            .with_route_schemas(
                "post",
                &format!("{prefix}/login"),
                Some("LoginRequest"),
                None,
            )
            .with_route_schemas(
                "get",
                &format!("{prefix}/me"),
                None,
                Some("AuthUserResponse"),
            )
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

    fn with_auth_without_routes(self, auth: Auth) -> Self {
        let fallback_auth = auth.clone();
        self.set_service(auth)
            .layer(axum::middleware::from_fn(bearer_auth))
            .layer(axum::middleware::from_fn(
                move |mut req: axum::http::Request<axum::body::Body>,
                      next: axum::middleware::Next| {
                    let fallback = fallback_auth.clone();
                    async move {
                        if req.extensions().get::<Auth>().is_none() {
                            req.extensions_mut().insert(fallback);
                        }
                        next.run(req).await
                    }
                },
            ))
    }
}

/// Trait defining `AppDatabaseExt` behavior for ext.
#[cfg(feature = "orm")]
pub trait AppDatabaseExt {
    fn with_database(self, db: Db) -> Self;

    fn with_replicated_database(self, db: ReplicatedDb) -> Self;

    /// Run pending SQL migrations registered by modules via `with_module(...)`.
    ///
    /// Useful after `App::boot()` when modules are registered after initial boot and
    /// `DB_AUTO_MIGRATE` is enabled (or whenever module migrations should be applied
    /// programmatically before serving).
    fn run_module_migrations(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = syathir_core::Result<Vec<String>>> + Send>,
    >;

    #[cfg(feature = "clickhouse")]
    fn with_clickhouse(self, ch: syathir_orm::ClickHouseClient) -> Self;
}

#[cfg(feature = "orm")]
impl AppDatabaseExt for App {
    fn with_database(self, db: Db) -> Self {
        self.with_replicated_database(ReplicatedDb::new(db, None))
    }

    fn with_replicated_database(self, db: ReplicatedDb) -> Self {
        let primary = db.primary().clone();
        let db_for_close = db.clone();
        let db_for_probe = db.clone();
        let config_is_prod = self.app_config().server.env.is_production_like();
        self.set_service(primary.clone())
            .with_extension(primary)
            .with_extension(db)
            .on_shutdown(move || async move {
                db_for_close.close_all().await;
            })
            .with_named_readiness_probe("database", move || {
                let db = db_for_probe.clone();
                async move {
                    db.ping().await.map_err(|e| {
                        if config_is_prod || syathir_core::is_production_like() {
                            tracing::error!(error = %e, "Database readiness probe failed");
                            "database unavailable".to_string()
                        } else {
                            e.to_string()
                        }
                    })
                }
            })
    }

    fn run_module_migrations(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = syathir_core::Result<Vec<String>>> + Send>,
    > {
        let dirs = self
            .services()
            .get::<syathir_http::module::ModuleMigrations>()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        let db = self.services().get::<Db>().map(|d| (*d).clone());
        Box::pin(async move {
            if dirs.is_empty() {
                return Ok(Vec::new());
            }
            let Some(db) = db else {
                return Err(syathir_core::SyathirError::Config(
                    "Database is not configured; call App::boot() or with_database() before run_module_migrations()"
                        .into(),
                ));
            };
            let ran = syathir_orm::Migrator::with_dirs(dirs).up(&db).await?;
            tracing::info!(count = ran.len(), "Module migrations applied");
            Ok(ran)
        })
    }

    #[cfg(feature = "clickhouse")]
    fn with_clickhouse(self, ch: syathir_orm::ClickHouseClient) -> Self {
        let ch_for_probe = ch.clone();
        let ch_for_shutdown = ch.clone();
        let config_is_prod = self.app_config().server.env.is_production_like();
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
            .with_named_readiness_probe("clickhouse", move || {
                let ch = ch_for_probe.clone();
                async move {
                    ch.ping().await.map_err(|e| {
                        if config_is_prod || syathir_core::is_production_like() {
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

/// Trait defining `AppInertiaExt` behavior for ext.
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

impl_simple_service_ext!(
    "inertia",
    AppViewExt,
    with_view_engine,
    ViewEngine,
    "Register custom [`ViewEngine`] for template rendering."
);
impl_simple_service_ext!(
    "services",
    AppMailExt,
    with_mail,
    Mail,
    "Wire mail service: registers [`Mail`] in container & extensions."
);
impl_simple_service_ext!(
    "services",
    AppStorageExt,
    with_storage,
    Storage,
    "Wire storage service: registers [`Storage`] disk manager in container & extensions."
);
impl_simple_service_ext!(
    "services",
    AppCacheExt,
    with_cache,
    Cache,
    "Wire cache manager: registers [`Cache`] in container & extensions."
);
impl_simple_service_ext!(
    "services",
    AppEventExt,
    with_event_bus,
    EventBus,
    "Wire event bus: registers [`EventBus`] in container & extensions."
);
impl_simple_service_ext!(
    "services",
    AppSearchExt,
    with_search,
    Search,
    "Wire Search engine: registers [`Search`] in container & extensions."
);
impl_simple_service_ext!(
    "services",
    AppScheduleExt,
    with_scheduler,
    Schedule,
    "Wire task scheduler: registers [`Schedule`] in container & extensions."
);
impl_simple_service_ext!("services", AppFeatureExt, with_feature_flags, syathir_services::feature::FeatureManager, "Wire feature flags manager: registers [`syathir_services::feature::FeatureManager`] in container & extensions.");

#[cfg(feature = "services")]
fn wire_queue_driver<Q>(app: App, queue: Q) -> App
where
    Q: syathir_services::queue::Queue + Clone + Send + Sync + 'static,
{
    let dyn_queue: Arc<dyn syathir_services::queue::Queue> = Arc::new(queue.clone());
    app.with_extension(queue).with_extension(dyn_queue)
}

/// Trait defining `AppQueueExt` behavior for ext.
#[cfg(feature = "services")]
pub trait AppQueueExt {
    fn with_memory_queue(self, queue: MemoryQueue) -> Self;

    #[cfg(feature = "redis")]
    fn with_redis_queue(self, queue: RedisQueue) -> Self;

    fn with_database_queue(self, queue: DatabaseQueue) -> Self;

    fn with_queue_dashboard(
        self,
        prefix: &str,
        queue: Arc<dyn syathir_services::queue::Queue>,
        app_name: &str,
    ) -> Self;
}

#[cfg(feature = "services")]
impl AppQueueExt for App {
    fn with_memory_queue(self, queue: MemoryQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    #[cfg(feature = "redis")]
    fn with_redis_queue(self, queue: RedisQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    fn with_database_queue(self, queue: DatabaseQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    fn with_queue_dashboard(
        self,
        prefix: &str,
        queue: Arc<dyn syathir_services::queue::Queue>,
        app_name: &str,
    ) -> Self {
        let state = syathir_services::queue::QueueDashboardState::new(queue, app_name);
        self.nest(
            prefix,
            syathir_services::queue::queue_dashboard_routes(state),
        )
    }
}

/// Trait defining `AppNotifyExt` behavior for ext.
#[cfg(feature = "services")]
pub trait AppNotifyExt {
    fn with_notifier(self, notifier: Notifier) -> Self;

    fn with_database_notifications(self, db: &Db) -> Self;
}

#[cfg(feature = "services")]
impl AppNotifyExt for App {
    fn with_notifier(self, notifier: Notifier) -> Self {
        self.with_extension(notifier)
    }

    fn with_database_notifications(self, db: &Db) -> Self {
        let channel = std::sync::Arc::new(syathir_services::notify::SqlDatabaseChannel::new(
            db.conn.clone(),
        ));
        let mut notifier = Notifier::new().with_database(channel.clone());
        if let Some(mail) = self.services().get::<syathir_services::mail::Mail>() {
            notifier = notifier.with_mail((*mail).clone());
        }
        self.with_extension(notifier).with_extension(channel)
    }
}

/// Trait defining `AppLimiterExt` behavior for ext.
#[cfg(feature = "services")]
pub trait AppLimiterExt {
    fn with_limiter(self, limiter: Limiter) -> Self;

    fn with_tiered_limiter(self, limiter: TieredLimiter) -> Self;
}

#[cfg(feature = "services")]
impl AppLimiterExt for App {
    fn with_limiter(self, limiter: Limiter) -> Self {
        self.with_extension(limiter.clone())
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                syathir_services::limiter::rate_limit_middleware,
            ))
    }

    fn with_tiered_limiter(self, limiter: TieredLimiter) -> Self {
        self.with_extension(limiter.clone())
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                syathir_services::limiter::tiered_rate_limit_middleware,
            ))
    }
}

/// Trait defining `AppI18nExt` behavior for ext.
pub trait AppI18nExt {
    fn with_i18n(self, translator: Translator) -> Self;
}

impl AppI18nExt for App {
    fn with_i18n(self, translator: Translator) -> Self {
        self.with_extension(translator)
            .layer(axum::middleware::from_fn(
                syathir_http::i18n::locale_middleware,
            ))
    }
}

/// Trait defining `AppTelemetryExt` behavior for ext.
#[cfg(feature = "telemetry")]
pub trait AppTelemetryExt {
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self;

    fn with_inspector(self, inspector: Arc<syathir_http::telemetry::Inspector>) -> Self;
}

#[cfg(feature = "telemetry")]
impl AppTelemetryExt for App {
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self {
        let reg_for_handler = registry.clone();
        let config_is_prod = self.app_config().server.env.is_production_like();
        let metrics_raw = syathir_core::env_or("METRICS_PATH", "/metrics");
        let metrics_path = if metrics_raw.trim().starts_with('/') {
            metrics_raw.trim().to_string()
        } else {
            format!("/{}", metrics_raw.trim())
        };
        self.with_extension(registry.clone())
            .route(
                &metrics_path,
                axum::routing::get(move |headers: axum::http::HeaderMap| {
                    let r = reg_for_handler.clone();
                    async move {
                        use axum::response::IntoResponse;
                        if (config_is_prod || syathir_core::is_production_like())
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
            .route_layer(axum::middleware::from_fn_with_state(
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

#[cfg(feature = "orm")]
#[derive(serde::Deserialize)]
struct AutoCrudQuery {
    #[serde(default = "auto_crud_default_page")]
    page: u64,
    #[serde(default = "auto_crud_default_per_page")]
    per_page: u64,
    #[serde(default)]
    q: Option<String>,
}

#[cfg(feature = "orm")]
fn auto_crud_default_page() -> u64 {
    1
}

#[cfg(feature = "orm")]
fn auto_crud_default_per_page() -> u64 {
    20
}

/// Trait defining `RouteGroupAutoCrudExt` behavior for ext.
#[cfg(feature = "orm")]
pub trait RouteGroupAutoCrudExt {
    /// Registers CRUD endpoints (`GET`, `POST`, `GET /:id`, `PUT/PATCH /:id`, `DELETE /:id`)
    /// by deserializing HTTP payloads directly into ORM model `M`.
    ///
    /// # Security
    /// Prefer [`Self::auto_crud_dto`] for all user-facing or privileged resources.
    /// Direct model deserialization exposes every serde-deserializable column on `M`
    /// to potential mass assignment (beyond the automatically stripped `PK`,
    /// `CREATED_AT_COL`, `SOFT_DELETE_COL`, `VERSION_COL`, and `SCOPE_COLS`).
    fn auto_crud<M>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static;

    /// Registers searchable CRUD endpoints by deserializing HTTP payloads directly into `M`.
    ///
    /// # Security
    /// Prefer [`Self::auto_crud_dto`] with explicit `CreateDto` / `UpdateDto` allowlists
    /// to prevent mass assignment on models with privileged or internal fields.
    fn auto_crud_searchable<M>(self, prefix: &str, search_cols: &'static [&'static str]) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static;

    /// Mass-assignment-safe Auto-CRUD using explicit `CreateDto` and `UpdateDto` allowlists
    /// instead of deserializing directly onto the ORM model `M`.
    fn auto_crud_dto<M, CreateDto, UpdateDto>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + 'static,
        CreateDto: serde::de::DeserializeOwned + Into<M> + Send + Sync + 'static,
        UpdateDto: serde::de::DeserializeOwned
            + Into<Vec<(&'static str, syathir_orm::Value)>>
            + Send
            + Sync
            + 'static;
}

#[cfg(feature = "orm")]
mod auto_crud_handlers {
    use super::AutoCrudQuery;
    use syathir_core::IsolationScopes;
    use syathir_http::{
        created, ok, ApiError, ApiResult, CreatedResult, Extension, Json, Path, Query,
    };
    use syathir_orm::Db;

    fn auto_crud_pk_value(raw: &str) -> syathir_orm::Value {
        let is_canonical_int = raw == "0"
            || (!raw.starts_with('0') && !raw.starts_with("-0") && !raw.starts_with('+'));
        if is_canonical_int {
            if let Ok(n) = raw.parse::<i64>() {
                return n.into();
            }
        }
        raw.to_string().into()
    }

    pub(super) fn resolve_required_scopes<M: syathir_orm::Record>(
        scopes: Option<&IsolationScopes>,
    ) -> std::result::Result<Vec<(&'static str, syathir_orm::Value)>, ApiError> {
        if M::SCOPE_COLS.is_empty() {
            return Ok(Vec::new());
        }
        let iso = scopes.ok_or_else(ApiError::forbidden)?;
        let mut out = Vec::with_capacity(M::SCOPE_COLS.len());
        for &(scope_name, col_name) in M::SCOPE_COLS {
            let val = iso.get(scope_name).ok_or_else(ApiError::forbidden)?;
            out.push((col_name, auto_crud_pk_value(val)));
        }
        Ok(out)
    }

    pub(super) async fn index<M: syathir_orm::Record + serde::Serialize + 'static>(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Query(q): Query<AutoCrudQuery>,
    ) -> ApiResult {
        let required = resolve_required_scopes::<M>(scopes.as_ref().map(|e| &e.0))?;
        let per_page = q
            .per_page
            .clamp(1, syathir_orm::query_builder::max_per_page_limit());
        let mut mq = M::query(&db);
        for (col, val) in required {
            mq = mq.where_eq(col, val);
        }
        let page = mq
            .order_desc(M::PK)
            .paginate(q.page.max(1), per_page)
            .await?;
        ok(serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?)
    }

    pub(super) async fn show<M: syathir_orm::Record + serde::Serialize + 'static>(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Path(id): Path<String>,
    ) -> ApiResult {
        let required = resolve_required_scopes::<M>(scopes.as_ref().map(|e| &e.0))?;
        let pk = auto_crud_pk_value(&id);
        let mut q = M::query(&db).where_eq(M::PK, pk.clone());
        for (col, val) in required {
            q = q.where_eq(col, val);
        }
        let item = q
            .first()
            .await?
            .ok_or_else(|| ApiError::not_found(format!("{} not found", M::TABLE)))?;
        ok(serde_json::to_value(item).map_err(|e| ApiError::internal(e.to_string()))?)
    }

    pub(super) fn auto_crud_now_param(backend: syathir_orm::Backend) -> syathir_orm::Value {
        let now = syathir_orm::chrono::Utc::now();
        match backend {
            syathir_orm::Backend::Postgres => syathir_orm::Value::DateTime(Some(now)),
            syathir_orm::Backend::MySql => {
                syathir_orm::Value::from(now.format("%Y-%m-%d %H:%M:%S%.6f").to_string())
            }
            syathir_orm::Backend::Sqlite => syathir_orm::Value::from(now.to_rfc3339()),
        }
    }

    async fn insert_scoped<M: syathir_orm::Record>(
        db: &Db,
        model: &M,
        scopes: Option<&IsolationScopes>,
    ) -> CreatedResult {
        let required = resolve_required_scopes::<M>(scopes)?;
        let mut fields = model.insert_fields();
        fields.retain(|(c, _)| {
            !c.eq_ignore_ascii_case(M::PK)
                && M::VERSION_COL.is_none_or(|vc| !c.eq_ignore_ascii_case(vc))
                && M::CREATED_AT_COL.is_none_or(|ca| !c.eq_ignore_ascii_case(ca))
                && M::UPDATED_AT_COL.is_none_or(|ua| !c.eq_ignore_ascii_case(ua))
                && M::SOFT_DELETE_COL.is_none_or(|sd| !c.eq_ignore_ascii_case(sd))
                && !required.iter().any(|(sc, _)| c.eq_ignore_ascii_case(sc))
        });
        for (sc, sv) in required {
            fields.push((sc, sv));
        }
        if M::CREATED_AT_COL.is_some() || M::UPDATED_AT_COL.is_some() {
            let now = auto_crud_now_param(db.backend());
            if let Some(col) = M::CREATED_AT_COL {
                fields.push((col, now.clone()));
            }
            if let Some(col) = M::UPDATED_AT_COL {
                fields.push((col, now));
            }
        }
        let id = db
            .table(M::TABLE)
            .insert_returning_id(&fields, M::PK)
            .await?;
        let mut obj = serde_json::Map::new();
        obj.insert(M::PK.to_string(), serde_json::json!(id));
        if M::PK != "id" {
            obj.insert("id".to_string(), serde_json::json!(id));
        }
        created(serde_json::Value::Object(obj))
    }

    pub(super) async fn store<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Json(body): Json<M>,
    ) -> CreatedResult {
        insert_scoped(&db, &body, scopes.as_ref().map(|e| &e.0)).await
    }

    pub(super) async fn store_dto<
        M: syathir_orm::Record + 'static,
        CreateDto: serde::de::DeserializeOwned + Into<M> + Send + Sync + 'static,
    >(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Json(dto): Json<CreateDto>,
    ) -> CreatedResult {
        let model: M = dto.into();
        insert_scoped(&db, &model, scopes.as_ref().map(|e| &e.0)).await
    }

    async fn update_scoped<M: syathir_orm::Record>(
        db: &Db,
        scopes: Option<&IsolationScopes>,
        id: &str,
        raw_fields: Vec<(&'static str, syathir_orm::Value)>,
    ) -> ApiResult {
        let required = resolve_required_scopes::<M>(scopes)?;
        let pk = auto_crud_pk_value(id);
        let mut pairs: Vec<(&str, syathir_orm::Value)> = raw_fields
            .into_iter()
            .filter(|(c, _)| {
                !c.eq_ignore_ascii_case(M::PK)
                    && M::CREATED_AT_COL.is_none_or(|ca| !c.eq_ignore_ascii_case(ca))
                    && M::UPDATED_AT_COL.is_none_or(|ua| !c.eq_ignore_ascii_case(ua))
                    && M::SOFT_DELETE_COL.is_none_or(|sd| !c.eq_ignore_ascii_case(sd))
                    && M::VERSION_COL.is_none_or(|vc| !c.eq_ignore_ascii_case(vc))
                    && !M::SCOPE_COLS
                        .iter()
                        .any(|(_, sc)| c.eq_ignore_ascii_case(sc))
            })
            .collect();
        if pairs.is_empty() {
            return Err(ApiError::bad_request("No updatable fields provided"));
        }
        if let Some(col) = M::UPDATED_AT_COL {
            pairs.push((col, auto_crud_now_param(db.backend())));
        }
        let mut qb = db.table(M::TABLE).where_eq(M::PK, pk);
        for (col, val) in required {
            qb = qb.where_eq(col, val);
        }
        if let Some(del_col) = M::SOFT_DELETE_COL {
            qb = qb.where_null(del_col);
        }
        let updated = qb.update(&pairs).await?;
        if updated == 0 {
            return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
        }
        ok(serde_json::json!({ "updated": updated }))
    }

    pub(super) async fn update_dto<
        M: syathir_orm::Record + 'static,
        UpdateDto: serde::de::DeserializeOwned
            + Into<Vec<(&'static str, syathir_orm::Value)>>
            + Send
            + Sync
            + 'static,
    >(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Path(id): Path<String>,
        Json(dto): Json<UpdateDto>,
    ) -> ApiResult {
        update_scoped::<M>(&db, scopes.as_ref().map(|e| &e.0), &id, dto.into()).await
    }

    pub(super) async fn update<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Path(id): Path<String>,
        Json(body): Json<M>,
    ) -> ApiResult {
        update_scoped::<M>(
            &db,
            scopes.as_ref().map(|e| &e.0),
            &id,
            body.update_fields(),
        )
        .await
    }

    pub(super) async fn destroy<M: syathir_orm::Record + 'static>(
        db: Db,
        scopes: Option<Extension<IsolationScopes>>,
        Path(id): Path<String>,
    ) -> ApiResult {
        let required = resolve_required_scopes::<M>(scopes.as_ref().map(|e| &e.0))?;
        let pk = auto_crud_pk_value(&id);
        let mut q = M::query(&db).where_eq(M::PK, pk.clone());
        for (col, val) in &required {
            q = q.where_eq(col, val.clone());
        }
        let item = q
            .first()
            .await?
            .ok_or_else(|| ApiError::not_found(format!("{} not found", M::TABLE)))?;
        let deleted = if required.is_empty() {
            item.delete(&db).await?
        } else {
            let mut qb = db.table(M::TABLE).where_eq(M::PK, pk);
            for (col, val) in required {
                qb = qb.where_eq(col, val);
            }
            if let Some(del_col) = M::SOFT_DELETE_COL {
                qb.soft_delete(del_col).await?
            } else {
                qb.delete().await?
            }
        };
        if deleted == 0 {
            return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
        }
        ok(serde_json::json!({ "deleted": deleted }))
    }
}

#[cfg(feature = "orm")]
impl RouteGroupAutoCrudExt for syathir_http::RouteGroup {
    fn auto_crud<M>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static,
    {
        self.crud(
            prefix,
            auto_crud_handlers::index::<M>,
            auto_crud_handlers::store::<M>,
            auto_crud_handlers::show::<M>,
            auto_crud_handlers::update::<M>,
            auto_crud_handlers::destroy::<M>,
        )
    }

    fn auto_crud_searchable<M>(self, prefix: &str, search_cols: &'static [&'static str]) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static,
    {
        use syathir_core::IsolationScopes;
        use syathir_http::{ok, ApiError, Extension, Query};
        use syathir_orm::Db;

        let index = move |db: Db,
                          scopes: Option<Extension<IsolationScopes>>,
                          Query(q): Query<AutoCrudQuery>| async move {
            let required =
                auto_crud_handlers::resolve_required_scopes::<M>(scopes.as_ref().map(|e| &e.0))?;
            let per_page = q
                .per_page
                .clamp(1, syathir_orm::query_builder::max_per_page_limit());
            let mut mq = M::query(&db).search(search_cols, q.q.as_deref());
            for (col, val) in required {
                mq = mq.where_eq(col, val);
            }
            let page = mq
                .order_desc(M::PK)
                .paginate(q.page.max(1), per_page)
                .await?;
            ok(serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?)
        };

        self.crud(
            prefix,
            index,
            auto_crud_handlers::store::<M>,
            auto_crud_handlers::show::<M>,
            auto_crud_handlers::update::<M>,
            auto_crud_handlers::destroy::<M>,
        )
    }

    fn auto_crud_dto<M, CreateDto, UpdateDto>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + 'static,
        CreateDto: serde::de::DeserializeOwned + Into<M> + Send + Sync + 'static,
        UpdateDto: serde::de::DeserializeOwned
            + Into<Vec<(&'static str, syathir_orm::Value)>>
            + Send
            + Sync
            + 'static,
    {
        self.crud(
            prefix,
            auto_crud_handlers::index::<M>,
            auto_crud_handlers::store_dto::<M, CreateDto>,
            auto_crud_handlers::show::<M>,
            auto_crud_handlers::update_dto::<M, UpdateDto>,
            auto_crud_handlers::destroy::<M>,
        )
    }
}

/// Extension trait for mounting an [`AuditFileSink`](syathir_services::audit_sink::AuditFileSink)
/// on [`App`] with automatic graceful-shutdown flushing.
#[cfg(feature = "services")]
pub trait AppAuditExt {
    fn with_audit_sink(self, sink: syathir_services::audit_sink::AuditFileSink) -> Self;
}

#[cfg(feature = "services")]
impl AppAuditExt for App {
    fn with_audit_sink(self, sink: syathir_services::audit_sink::AuditFileSink) -> Self {
        let sink_for_shutdown = sink.clone();
        self.with_extension(sink).on_shutdown(move || async move {
            sink_for_shutdown.flush().await;
        })
    }
}

#[cfg(all(test, feature = "orm"))]
mod auto_crud_tests {
    use super::auto_crud_handlers;

    #[test]
    fn test_auto_crud_now_param_matches_backend_types() {
        let pg = auto_crud_handlers::auto_crud_now_param(syathir_orm::Backend::Postgres);
        assert!(
            matches!(pg, syathir_orm::Value::DateTime(Some(_))),
            "Postgres must receive typed Value::DateTime, got {pg:?}"
        );

        let mysql = auto_crud_handlers::auto_crud_now_param(syathir_orm::Backend::MySql);
        match mysql {
            syathir_orm::Value::String(Some(s)) => {
                assert!(
                    !s.contains('T') && !s.ends_with('Z') && s.len() == 26,
                    "MySQL timestamp must be YYYY-MM-DD HH:MM:SS.ffffff, got `{s}`"
                );
            }
            other => panic!("MySQL must receive formatted String timestamp, got {other:?}"),
        }

        let sqlite = auto_crud_handlers::auto_crud_now_param(syathir_orm::Backend::Sqlite);
        match sqlite {
            syathir_orm::Value::String(Some(s)) => {
                assert!(
                    syathir_orm::chrono::DateTime::parse_from_rfc3339(&s).is_ok(),
                    "SQLite timestamp must be valid RFC3339, got `{s}`"
                );
            }
            other => panic!("SQLite must receive RFC3339 String timestamp, got {other:?}"),
        }
    }
}
