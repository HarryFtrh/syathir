use crate::*;

use std::convert::Infallible;
use std::sync::Arc;
use syathir_core::config::AppConfig;
use syathir_core::{AppState, Result, ServiceContainer};
use tower::Layer;
use tower::Service;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

type ShutdownHook = Box<
    dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send,
>;

pub type CliCommandFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>;

type CliCommand = Arc<dyn Fn(Arc<AppState>, Vec<String>) -> CliCommandFuture + Send + Sync>;

pub struct App {
    state: Arc<AppState>,
    router: Router,
    middleware_stack: Vec<Box<dyn FnOnce(Router) -> Router + Send>>,
    shutdown_hooks: Vec<ShutdownHook>,
    cli_commands: Vec<(String, String, CliCommand)>,
    openapi_entries: Vec<crate::routing::RouteEntry>,
    public_routes: Vec<(String, String)>,
    openapi_schemas: Vec<(String, serde_json::Value)>,
    openapi_route_schemas: Vec<(String, String, Option<String>, Option<String>)>,
    deferred_openapi: Option<(String, String)>,
    readiness_probes: Vec<(String, Arc<ReadinessFn>)>,
    drain_state: crate::drain::ConnectionDrainState,
    defaults_applied: bool,
    body_limit_bytes: Option<usize>,
    cors_layer: Option<CorsLayer>,
}

impl App {
    pub fn new() -> Self {
        let config = AppConfig::from_env().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "Failed to load AppConfig from environment; falling back to default configuration");
            AppConfig::default()
        });
        Self::with_app_config(config)
    }

    pub fn try_new() -> Result<Self> {
        Self::try_from_env()
    }

    pub fn try_from_env() -> Result<Self> {
        let app_config = AppConfig::from_env()?;
        Ok(Self::with_app_config(app_config))
    }

    pub fn with_config(config: AppConfig) -> Self {
        Self::with_app_config(config)
    }

    pub fn with_app_config(config: AppConfig) -> Self {
        let state = Arc::new(AppState::with_app_config(config));
        state.boot_logging();
        Self {
            state,
            router: Router::new(),
            middleware_stack: Vec::new(),
            shutdown_hooks: Vec::new(),
            cli_commands: Vec::new(),
            openapi_entries: Vec::new(),
            public_routes: Vec::new(),
            openapi_schemas: Vec::new(),
            openapi_route_schemas: Vec::new(),
            deferred_openapi: None,
            readiness_probes: Vec::new(),
            drain_state: crate::drain::ConnectionDrainState::new(),
            defaults_applied: false,
            body_limit_bytes: None,
            cors_layer: None,
        }
    }

    pub fn app_config(&self) -> &syathir_core::config::AppConfig {
        &self.state.app_config
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn services(&self) -> &ServiceContainer {
        &self.state.services
    }

    pub fn set_service<T>(self, value: T) -> Self
    where
        T: Send + Sync + 'static,
    {
        self.state.services.set(value);
        self
    }

    pub fn resolve<T>(&self) -> Option<std::sync::Arc<T>>
    where
        T: Send + Sync + 'static,
    {
        self.state.services.get::<T>()
    }

    pub fn require<T>(&self) -> std::sync::Arc<T>
    where
        T: Send + Sync + 'static,
    {
        self.state.services.get::<T>().unwrap_or_else(|| {
            panic!(
                "[Syathir] Module tried to `require::<{}>()` but it was not found \
                 in the ServiceContainer. Did you call the corresponding `.with_*()` \
                 boot method before mounting this module?\n\
                 Example: App::boot().with_database(...).with_cache(...).module(&MyModule)",
                std::any::type_name::<T>()
            )
        })
    }

    pub fn try_require<T>(&self) -> Result<std::sync::Arc<T>>
    where
        T: Send + Sync + 'static,
    {
        self.state.services.get::<T>().ok_or_else(|| {
            syathir_core::SyathirError::Config(format!(
                "Required service `{}` was not registered in App. Ensure it is registered in Module::register() or during App boot.",
                std::any::type_name::<T>()
            ))
        })
    }

    pub fn route(mut self, path: &str, method_router: MethodRouter) -> Self {
        self.router = self.router.route(path, method_router);
        self
    }

    pub fn get<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.openapi_entries.push(crate::routing::RouteEntry {
            method: "get".to_string(),
            path: path.to_string(),
            summary: None,
            tags: Vec::new(),
        });
        self.route(path, get(handler))
    }

    pub fn post<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.openapi_entries.push(crate::routing::RouteEntry {
            method: "post".to_string(),
            path: path.to_string(),
            summary: None,
            tags: Vec::new(),
        });
        self.route(path, post(handler))
    }

    pub fn put<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.openapi_entries.push(crate::routing::RouteEntry {
            method: "put".to_string(),
            path: path.to_string(),
            summary: None,
            tags: Vec::new(),
        });
        self.route(path, put(handler))
    }

    pub fn patch<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.openapi_entries.push(crate::routing::RouteEntry {
            method: "patch".to_string(),
            path: path.to_string(),
            summary: None,
            tags: Vec::new(),
        });
        self.route(path, patch(handler))
    }

    pub fn delete<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: axum::handler::Handler<T, ()>,
        T: 'static,
    {
        self.openapi_entries.push(crate::routing::RouteEntry {
            method: "delete".to_string(),
            path: path.to_string(),
            summary: None,
            tags: Vec::new(),
        });
        self.route(path, delete(handler))
    }

    pub fn routes(mut self, group: RouteGroup) -> Self {
        self.openapi_entries.extend(group.openapi_entries().iter().cloned());
        self.public_routes.extend(group.public_routes().iter().cloned());
        for (name, schema) in group.openapi_schemas() {
            if !self.openapi_schemas.iter().any(|(n, _)| n == name) {
                self.openapi_schemas.push((name.clone(), schema.clone()));
            }
        }
        self.openapi_route_schemas
            .extend(group.openapi_route_schemas().iter().cloned());
        self.router = self.router.merge(group.into_router());
        self
    }

    pub fn public_route(mut self, method: &str, path: &str) -> Self {
        self.public_routes.push((method.to_ascii_lowercase(), path.to_string()));
        self
    }

    pub fn prefix<F>(self, prefix: &str, configure: F) -> Self
    where
        F: FnOnce(RouteGroup) -> RouteGroup,
    {
        self.routes(configure(RouteGroup::prefix(prefix)))
    }

    pub fn group<F>(self, prefix: &str, configure: F) -> Self
    where
        F: FnOnce(RouteGroup) -> RouteGroup,
    {
        self.prefix(prefix, configure)
    }

    pub fn merge(mut self, router: Router) -> Self {
        self.router = self.router.merge(router);
        self
    }

    pub fn nest(mut self, path: &str, router: Router) -> Self {
        self.router = self.router.nest(path, router);
        self
    }

    pub fn provide<T>(&mut self, value: T) -> &mut Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.state.services.set(value.clone());
        self.middleware_stack
            .push(Box::new(move |r| r.layer(Extension(value))));
        self
    }

    pub fn merge_router(&mut self, other: Router) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.merge(other);
        self
    }

    pub fn nest_router(&mut self, path: &str, other: Router) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.nest(path, other);
        self
    }

    pub fn route_mut(&mut self, path: &str, method_router: MethodRouter) -> &mut Self {
        let router = std::mem::take(&mut self.router);
        self.router = router.route(path, method_router);
        self
    }

    pub fn routes_mut(&mut self, group: RouteGroup) -> &mut Self {
        self.openapi_entries.extend(group.openapi_entries().iter().cloned());
        self.public_routes.extend(group.public_routes().iter().cloned());
        for (name, schema) in group.openapi_schemas() {
            if !self.openapi_schemas.iter().any(|(n, _)| n == name) {
                self.openapi_schemas.push((name.clone(), schema.clone()));
            }
        }
        self.openapi_route_schemas
            .extend(group.openapi_route_schemas().iter().cloned());
        let router = std::mem::take(&mut self.router);
        self.router = router.merge(group.into_router());
        self
    }

    pub fn with_openapi_entries(mut self, entries: Vec<crate::routing::RouteEntry>) -> Self {
        self.openapi_entries.extend(entries);
        self
    }

    pub fn with_openapi_schema(
        mut self,
        name: impl Into<String>,
        schema: serde_json::Value,
    ) -> Self {
        self.openapi_schemas.push((name.into(), schema));
        self
    }

    pub fn with_typed_schema<T: crate::openapi_ui::OpenApiSchema>(self) -> Self {
        self.with_openapi_schema(T::schema_name(), T::json_schema())
    }

    pub fn with_route_schemas(
        mut self,
        method: &str,
        path: &str,
        request_schema: Option<&str>,
        response_schema: Option<&str>,
    ) -> Self {
        self.openapi_route_schemas.push((
            method.to_ascii_lowercase(),
            path.to_string(),
            request_schema.map(ToString::to_string),
            response_schema.map(ToString::to_string),
        ));
        self
    }

    pub fn with_deferred_openapi(mut self, docs_path: &str, spec_path: &str) -> Self {
        self.deferred_openapi = Some((docs_path.to_string(), spec_path.to_string()));
        self
    }

    pub fn drain_state(&self) -> &crate::drain::ConnectionDrainState {
        &self.drain_state
    }

    pub fn openapi_builder(&self) -> crate::openapi_ui::OpenApiBuilder {
        let mut builder = crate::openapi_ui::OpenApiBuilder::new(
            &self.state.app_config.server.name,
            syathir_core::VERSION,
        )
        .bearer_auth();
        for (name, schema) in &self.openapi_schemas {
            builder = builder.schema(name, schema.clone());
        }
        for entry in &self.openapi_entries {
            let summary = entry
                .summary
                .clone()
                .unwrap_or_else(|| format!("{} {}", entry.method.to_ascii_uppercase(), entry.path));
            let is_public = self.public_routes.iter().any(|(pm, pp)| {
                pm.eq_ignore_ascii_case(&entry.method) && pp == &entry.path
            });
            let mut op = crate::openapi_ui::OpenApiOperation::new(summary);
            if !is_public {
                op = op.bearer_secured();
            }
            for tag in &entry.tags {
                op = op.tag(tag.clone());
            }
            for seg in entry.path.split('/') {
                if let Some(param) = seg
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                    .or_else(|| seg.strip_prefix(':'))
                {
                    op = op.path_param(param, "string", format!("Path parameter {param}"));
                }
            }
            if let Some((_, _, req_s, resp_s)) = self.openapi_route_schemas.iter().find(|(m, p, _, _)| {
                m.eq_ignore_ascii_case(&entry.method) && p == &entry.path
            }) {
                if let Some(ref rs) = req_s {
                    op = op.json_body_ref(rs);
                }
                if let Some(ref resps) = resp_s {
                    op = op.response_ref(200, "Successful response", resps);
                }
            }
            builder = builder.route(&entry.method, &entry.path, op);
        }
        builder
    }

    pub fn with_auto_openapi(self, docs_path: &str, spec_path: &str) -> Self {
        let docs = self.openapi_builder().into_router(docs_path, spec_path);
        self.merge(docs)
    }

    pub fn layer_mut<L>(&mut self, layer: L) -> &mut Self
    where
        L: tower::Layer<axum::routing::Route> + Clone + Send + Sync + 'static,
        L::Service: tower::Service<axum::extract::Request> + Clone + Send + Sync + 'static,
        <L::Service as tower::Service<axum::extract::Request>>::Response: IntoResponse + 'static,
        <L::Service as tower::Service<axum::extract::Request>>::Error: Into<std::convert::Infallible> + 'static,
        <L::Service as tower::Service<axum::extract::Request>>::Future: Send + 'static,
    {
        self.middleware_stack
            .push(Box::new(move |r| r.layer(layer)));
        self
    }

    pub fn map_router(mut self, f: impl FnOnce(Router) -> Router) -> Self {
        self.router = f(self.router);
        self
    }

    pub fn layer<L>(mut self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.middleware_stack
            .push(Box::new(move |r| r.layer(layer)));
        self
    }

    pub fn with_request_log(self) -> Self {
        self.layer(from_fn(log_request))
    }

    pub fn with_request_id(self) -> Self {
        self.layer(from_fn(request_id_middleware))
    }

    pub fn with_compression(self) -> Self {
        self.layer(tower_http::compression::CompressionLayer::new())
    }

    pub fn with_w3c_trace(self) -> Self {
        self.layer(from_fn(w3c_trace_context_middleware))
    }

    pub fn with_etag(self) -> Self {
        self.layer(from_fn(etag_middleware))
    }

    pub fn with_server_timing(self) -> Self {
        self.layer(from_fn(server_timing_middleware))
    }

    /// Attach rate limiting backed by [`crate::limiter::Limiter`] (keys by request identity/session/API key/scope by default, without IP).
    pub fn with_rate_limit(self, max_requests: u32, window: std::time::Duration) -> Self {
        let limiter = crate::limiter::Limiter::from_env_limits(max_requests as u64, window);
        self.with_rate_limiter(limiter)
    }

    pub fn with_rate_limit_from_env(self) -> Self {
        let max = self.state.app_config.limiter.max.max(1);
        let window_secs = self.state.app_config.limiter.window_secs.max(1);
        let mut limiter = crate::limiter::Limiter::from_env_limits(
            max as u64,
            std::time::Duration::from_secs(window_secs),
        );
        let key_by = self.state.app_config.limiter.key_by.trim();
        if !key_by.is_empty() && !key_by.eq_ignore_ascii_case("ip") {
            limiter = limiter.with_key_strategy(key_by);
        }
        self.with_rate_limiter(limiter)
    }

    pub fn with_rate_limiter(self, limiter: crate::limiter::Limiter) -> Self {
        self.layer(axum::middleware::from_fn_with_state(
            limiter.clone(),
            crate::limiter::rate_limit_middleware,
        ))
        .layer(axum::Extension(limiter))
    }

    pub fn with_csrf(self, config: CsrfConfig) -> Self {
        let csrf = CsrfProtection::with_config(config);
        self.layer(axum::middleware::from_fn(csrf_middleware))
            .layer(axum::Extension(csrf))
    }

    pub fn with_acme(self, config: AcmeConfig) -> Self {
        self.layer(axum::Extension(config))
    }

    pub fn with_acme_challenge(self, store: AcmeChallengeStore) -> Self {
        self.merge(acme_challenge_router(store))
    }

    pub fn with_security_txt(self, config: SecurityTxtConfig) -> Self {
        self.merge(security_txt_router(config))
    }

    pub fn with_robots_txt(self, config: RobotsConfig) -> Self {
        self.merge(robots_txt_router(config))
    }

    pub fn with_sitemap(self, urls: Vec<SitemapUrl>) -> Self {
        self.merge(sitemap_xml_router(urls))
    }

    pub fn with_subdomain_tenancy(self, base_domain: impl Into<String>) -> Self {
        let config = crate::scope::SubdomainTenancyConfig::new(base_domain);
        self.with_subdomain_tenancy_config(config)
    }

    pub fn with_subdomain_tenancy_config(
        self,
        config: crate::scope::SubdomainTenancyConfig,
    ) -> Self {
        self.layer(axum::middleware::from_fn(move |req, next| {
            let config = config.clone();
            async move { crate::scope::subdomain_scope_middleware(req, next, config).await }
        }))
    }

    pub fn with_trusted_scope_headers(self, headers: &[(&'static str, &'static str)]) -> Self {
        let trusted = crate::scope::TrustedScopeHeaders::from_pairs(headers);
        self.layer(axum::middleware::from_fn(move |req, next| {
            let trusted = trusted.clone();
            async move { crate::scope::trusted_headers_scope_middleware(req, next, trusted).await }
        }))
    }

    pub fn with_query_param_scope(
        self,
        param_name: impl Into<String>,
        scope_name: impl Into<String>,
    ) -> Self {
        let param = param_name.into();
        let scope = scope_name.into();
        self.layer(axum::middleware::from_fn(move |req, next| {
            let param = param.clone();
            let scope = scope.clone();
            async move { crate::scope::query_scope_middleware(req, next, param, scope).await }
        }))
    }

    pub fn with_swr(self, fresh_seconds: u32, stale_seconds: u32) -> Self {
        self.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                crate::cache_control::swr_cache_control_middleware(req, next, fresh_seconds, stale_seconds)
            },
        ))
    }

    pub fn with_csp(self, csp: impl Into<String>) -> Self {
        let csp_val = csp.into();
        self.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let csp = csp_val.clone();
                async move {
                    let mut resp = next.run(req).await;
                    if let Ok(val) = axum::http::HeaderValue::from_str(&csp) {
                        resp.headers_mut().insert(
                            axum::http::header::HeaderName::from_static("content-security-policy"),
                            val,
                        );
                    }
                    resp
                }
            },
        ))
    }
}

type ReadinessFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = std::result::Result<(), String>> + Send>>;
type ReadinessFn = dyn Fn() -> ReadinessFuture + Send + Sync;

#[derive(Clone)]
struct ReadinessProbes(Vec<(String, Arc<ReadinessFn>)>);

async fn readyz_handler(
    drain: Option<axum::extract::Extension<crate::drain::ConnectionDrainState>>,
    probes: Option<axum::extract::Extension<ReadinessProbes>>,
) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    if let Some(axum::extract::Extension(ds)) = drain {
        if ds.is_draining() {
            return (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "status": "draining",
                    "ready": false
                })),
            );
        }
    }

    let Some(axum::extract::Extension(ReadinessProbes(list))) = probes else {
        return (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "ready": true
            })),
        );
    };

    if list.is_empty() {
        return (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "ready": true
            })),
        );
    }

    let mut checks = serde_json::Map::new();
    let mut failed: Vec<String> = Vec::new();
    for (name, probe_fn) in list {
        match probe_fn().await {
            Ok(()) => {
                checks.insert(name, serde_json::json!({ "status": "up" }));
            }
            Err(err) => {
                failed.push(format!("{name}: {err}"));
                checks.insert(name, serde_json::json!({ "status": "down", "error": err }));
            }
        }
    }

    if failed.is_empty() {
        (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "ready": true,
                "checks": checks
            })),
        )
    } else {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "status": "unhealthy",
                "ready": false,
                "error": failed.join("; "),
                "checks": checks
            })),
        )
    }
}

impl App {

    pub fn with_idempotency(self, store: IdempotencyStore) -> Self {
        self.layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store))
    }

    pub fn with_default_maintenance(self) -> Self {
        self.with_maintenance(MaintenanceConfig::default())
    }

    pub fn with_maintenance(self, config: MaintenanceConfig) -> Self {
        self.layer(axum::middleware::from_fn(move |req, next| {
            let cfg = config.clone();
            async move { maintenance_middleware(cfg, req, next).await }
        }))
    }

    fn register_health_routes<H>(mut self, readiness_handler: H) -> Self
    where
        H: axum::handler::Handler<((),), ()> + Clone + Send + Sync + 'static,
    {
        for p in ["/health", "/healthz"] {
            self = self.route(p, crate::routing::get(readiness_handler.clone()));
        }
        for p in ["/live", "/health/live"] {
            self = self.route(p, crate::routing::get(crate::health::liveness_probe_handler));
        }
        for p in ["/ready", "/readyz", "/health/ready"] {
            self = self.route(p, crate::routing::get(readiness_handler.clone()));
        }
        self
    }

    pub fn with_health_checks(self) -> Self {
        let mut app = self;
        for p in ["/health", "/healthz", "/live", "/health/live"] {
            app = app.route(p, crate::routing::get(crate::health::liveness_probe_handler));
        }
        for p in ["/ready", "/readyz", "/health/ready"] {
            app = app.route(p, crate::routing::get(readyz_handler));
        }
        app
    }

    pub fn with_health_registry(self, registry: Arc<HealthCheckRegistry>) -> Self {
        let eval_fn = {
            let reg = registry.clone();
            let ds = self.drain_state.clone();
            move || {
                let reg = reg.clone();
                let ds = ds.clone();
                async move {
                    if ds.is_draining() {
                        return (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            axum::Json(serde_json::json!({
                                "status": "down",
                                "ietf_status": "fail",
                                "draining": true
                            })),
                        )
                            .into_response();
                    }
                    reg.evaluate().await.into_response()
                }
            }
        };
        self.register_health_routes(eval_fn)
    }

    pub fn with_readiness_probe<F, Fut>(self, probe: F) -> Self
    where
        F: Fn() -> Fut + Clone + Send + Sync + 'static,
        Fut: std::future::Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        self.with_named_readiness_probe("readiness", probe)
    }

    pub fn with_named_readiness_probe<F, Fut>(mut self, name: impl Into<String>, probe: F) -> Self
    where
        F: Fn() -> Fut + Clone + Send + Sync + 'static,
        Fut: std::future::Future<Output = std::result::Result<(), String>> + Send + 'static,
    {
        let probe_fn = Arc::new(move || {
            let fut = probe();
            Box::pin(fut)
                as std::pin::Pin<
                    Box<dyn std::future::Future<Output = std::result::Result<(), String>> + Send>,
                >
        });
        let name = name.into();
        self.readiness_probes.retain(|(n, _)| n != &name);
        self.readiness_probes.push((name, probe_fn));
        self
    }

    pub fn with_security_headers(self) -> Self {
        self.layer(from_fn(crate::middleware::security_headers_middleware))
    }

    pub fn with_static_dir(mut self, prefix: &str, dir: impl AsRef<std::path::Path>) -> Self {
        use tower_http::services::ServeDir;
        let prefix = if prefix.starts_with('/') {
            prefix.to_string()
        } else {
            format!("/{prefix}")
        };
        self.router = self.router.nest_service(&prefix, ServeDir::new(dir));
        self
    }

    pub fn with_spa_fallback(mut self, public_dir: impl Into<std::path::PathBuf>) -> Self {
        let dir = std::sync::Arc::new(public_dir.into());
        let dir_for_fallback = dir.clone();
        self.router = self.router.fallback(move |uri: axum::http::Uri| {
            let root = dir_for_fallback.clone();
            async move { serve_spa_fallback(&root, uri).await }
        });
        self
    }

    pub fn with_openapi_ui(self, route_path: &str, spec_url_or_json: impl Into<String>) -> Self {
        let spec = spec_url_or_json.into();
        let title = self.state.app_config.server.name.clone();
        let html = openapi_ui::render_scalar_html(&spec, &title);
        self.route(route_path, crate::routing::get(move || {
            let h = html.clone();
            async move { axum::response::Html(h) }
        }))
    }

    pub fn with_swagger_ui(self, route_path: &str, spec_url_or_json: impl Into<String>) -> Self {
        let spec = spec_url_or_json.into();
        let title = self.state.app_config.server.name.clone();
        let html = openapi_ui::render_swagger_html(&spec, &title);
        self.route(route_path, crate::routing::get(move || {
            let h = html.clone();
            async move { axum::response::Html(h) }
        }))
    }

    pub fn with_openapi_spec(self, route_path: &str, spec: serde_json::Value) -> Self {
        self.route(route_path, crate::routing::get(move || {
            let s = spec.clone();
            async move { axum::Json(s) }
        }))
    }

    pub fn with_broadcast(mut self, hub: std::sync::Arc<broadcast::BroadcastHub>, route_path: &str) -> Self {
        let normalized = if route_path.contains('{') {
            route_path.to_string()
        } else {
            format!("{}/{{channel}}", route_path.trim_end_matches('/'))
        };
        self.router = self.router.route(
            &normalized,
            crate::routing::get(broadcast::authorized_sse_channel_handler).with_state(hub),
        );
        self
    }
}

async fn default_fallback_handler(
    app_state: Option<axum::Extension<Arc<AppState>>>,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let accepts_json = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.contains("application/json") && !s.contains("text/html"))
        .unwrap_or(false);

    if accepts_json {
        return (
            axum::http::StatusCode::NOT_FOUND,
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            serde_json::json!({
                "success": false,
                "error": "NotFound",
                "message": format!("Route '{}' not found", uri.path()),
                "status": 404
            })
            .to_string(),
        )
            .into_response();
    }

    let escaped_path = crate::security::escape_html(uri.path());
    let escaped_app = crate::security::escape_html(
        app_state
            .as_ref()
            .map(|axum::Extension(s)| s.app_config.server.name.as_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("Application"),
    );

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>404 — Page Not Found | {escaped_app}</title>
  <link rel="icon" type="image/svg+xml" href="/favicon.svg">
  <link rel="stylesheet" href="/css/app.css">
  <style>
    body {{ background: #090d16; color: #f1f5f9; font-family: system-ui, -apple-system, sans-serif; display: flex; align-items: center; justify-content: center; min-height: 100vh; margin: 0; }}
    .card {{ text-align: center; max-width: 520px; padding: 48px 36px; border-radius: 20px; background: rgba(17, 24, 39, 0.7); backdrop-filter: blur(16px); border: 1px solid rgba(255,255,255,0.08); box-shadow: 0 25px 50px -12px rgba(0,0,0,0.5); }}
    .code {{ font-size: 80px; font-weight: 800; line-height: 1; background: linear-gradient(135deg, #38bdf8, #818cf8); -webkit-background-clip: text; -webkit-text-fill-color: transparent; margin-bottom: 12px; }}
    .title {{ font-size: 22px; font-weight: 700; margin-bottom: 12px; color: #f8fafc; }}
    .desc {{ font-size: 15px; color: #94a3b8; line-height: 1.6; margin-bottom: 32px; }}
    .btn {{ display: inline-block; background: #38bdf8; color: #090d16; font-weight: 700; font-size: 14px; text-decoration: none; padding: 12px 28px; border-radius: 10px; transition: all 0.2s; }}
    .btn:hover {{ background: #7dd3fc; transform: translateY(-2px); }}
  </style>
</head>
<body>
  <div class="card">
    <div class="code">404</div>
    <div class="title">Page Not Found</div>
    <div class="desc">The route <code>{escaped_path}</code> does not exist on this server.</div>
    <a href="/" class="btn">Return to Home</a>
  </div>
</body>
</html>"#
    );

    (axum::http::StatusCode::NOT_FOUND, axum::response::Html(html)).into_response()
}

impl App {

    pub fn with_public_dir(mut self) -> Self {
        use axum::handler::HandlerWithoutStateExt;
        use tower_http::services::ServeDir;
        let env_dir = std::env::var("PUBLIC_DIR").unwrap_or_else(|_| "public".to_string());
        let url_prefix = syathir_core::env_or("PUBLIC_URL_PREFIX", "/public");
        let clean_prefix = if url_prefix.starts_with('/') {
            url_prefix
        } else {
            format!("/{url_prefix}")
        };
        let public_path = std::path::Path::new(&env_dir);
        if public_path.is_dir() {
            self.router = self
                .router
                .nest_service(&clean_prefix, ServeDir::new(public_path))
                .fallback_service(
                    ServeDir::new(public_path)
                        .fallback(default_fallback_handler.into_service()),
                );
        } else {
            self.router = self.router.fallback(default_fallback_handler);
        }
        self
    }

    pub fn with_defaults(mut self) -> Self {
        if self.defaults_applied {
            return self;
        }
        self.defaults_applied = true;
        let methods: Vec<axum::http::Method> = self
            .state
            .app_config
            .cors
            .allowed_methods
            .iter()
            .filter_map(|m| axum::http::Method::from_bytes(m.as_bytes()).ok())
            .collect();

        let is_prod = self.state.app_config.server.env.is_production() || syathir_core::is_production();
        let allow_credentials = self.state.app_config.cors.allow_credentials;

        let cors = if is_prod {
            let allowed = &self.state.app_config.cors.allowed_origins;
            if allowed.is_empty() {
                tracing::warn!(
                    "CORS: production mode with empty allowed_origins — failing closed (cross-origin requests denied)"
                );
                CorsLayer::new()
            } else {
                let patterns: Arc<Vec<String>> = Arc::new(
                    allowed
                        .iter()
                        .filter(|p| {
                            if allow_credentials && p.trim() == "*" {
                                tracing::error!(
                                    "SECURITY: ignoring wildcard `*` CORS origin in production because allow_credentials=true"
                                );
                                false
                            } else {
                                true
                            }
                        })
                        .cloned()
                        .collect(),
                );
                if patterns.is_empty() {
                    CorsLayer::new()
                } else {
                    let mut layer = CorsLayer::new()
                        .allow_origin(tower_http::cors::AllowOrigin::predicate(
                            move |origin: &HeaderValue, _req_parts| {
                                origin
                                    .to_str()
                                    .map(|o| patterns.iter().any(|pat| origin_matches_pattern(o, pat)))
                                    .unwrap_or(false)
                            },
                        ))
                        .allow_methods(methods);
                    if self.state.app_config.cors.allowed_headers.is_empty() {
                        layer = layer.allow_headers(tower_http::cors::AllowHeaders::mirror_request());
                    } else {
                        let hdrs: Vec<HeaderName> = self
                            .state
                            .app_config
                            .cors
                            .allowed_headers
                            .iter()
                            .filter_map(|h| HeaderName::from_bytes(h.as_bytes()).ok())
                            .collect();
                        layer = layer.allow_headers(hdrs);
                    }
                    if allow_credentials {
                        layer = layer.allow_credentials(true);
                    }
                    layer
                }
            }
        } else {
            let mut layer = CorsLayer::new()
                .allow_origin(tower_http::cors::AllowOrigin::mirror_request())
                .allow_methods(methods);
            if self.state.app_config.cors.allowed_headers.is_empty() {
                layer = layer.allow_headers(tower_http::cors::AllowHeaders::mirror_request());
            } else {
                let hdrs: Vec<HeaderName> = self
                    .state
                    .app_config
                    .cors
                    .allowed_headers
                    .iter()
                    .filter_map(|h| HeaderName::from_bytes(h.as_bytes()).ok())
                    .collect();
                layer = layer.allow_headers(hdrs);
            }
            if allow_credentials {
                layer = layer.allow_credentials(true);
            }
            layer
        };

        let body_limit = self.state.app_config.security.body_limit_bytes;
        if self.body_limit_bytes.is_none() {
            self.body_limit_bytes = Some(body_limit);
        }
        if self.cors_layer.is_none() {
            self.cors_layer = Some(cors);
        }

        self.with_security_headers()
            .with_compression()
            .layer(TraceLayer::new_for_http())
    }

    pub fn with_body_limit(mut self, max_bytes: usize) -> Self {
        self.body_limit_bytes = Some(max_bytes);
        self
    }

    pub fn with_cors_permissive(mut self) -> Self {
        if syathir_core::is_production() {
            tracing::error!(
                "SECURITY WARNING: with_cors_permissive() is enabled in production! Use with_cors_origins(...) instead."
            );
        }
        self.cors_layer = Some(tower_http::cors::CorsLayer::permissive());
        self
    }

    pub fn with_cors_origins(mut self, origins: &[&str]) -> Self {
        use tower_http::cors::CorsLayer;

        let has_wildcard = origins.iter().any(|o| o.trim() == "*");
        if has_wildcard && syathir_core::is_production() {
            tracing::error!(
                "SECURITY WARNING: with_cors_origins(&[\"*\"]) in production disables credentials; specify explicit origins instead."
            );
        }

        let patterns: Arc<Vec<String>> =
            Arc::new(origins.iter().map(|s| (*s).to_string()).collect());

        let mut layer = CorsLayer::new()
            .allow_origin(tower_http::cors::AllowOrigin::predicate(
                move |origin: &HeaderValue, _req_parts| {
                    origin
                        .to_str()
                        .map(|o| patterns.iter().any(|pat| origin_matches_pattern(o, pat)))
                        .unwrap_or(false)
                },
            ))
            .allow_methods(tower_http::cors::AllowMethods::mirror_request())
            .allow_headers(tower_http::cors::AllowHeaders::mirror_request());

        if !has_wildcard {
            layer = layer.allow_credentials(true);
        }

        self.cors_layer = Some(layer);
        self
    }

    pub fn with_cors_dev_origins(self, extra_origins: &[&str]) -> Self {
        let mut origins: Vec<String> = if let Ok(raw) = std::env::var("CORS_DEV_ORIGINS") {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            vec![
                "http://localhost:3000".into(),
                "http://localhost:5173".into(),
                "http://localhost:5174".into(),
                "http://localhost:4173".into(),
                "http://localhost:4174".into(),
                "http://localhost:8000".into(),
                "http://127.0.0.1:3000".into(),
                "http://127.0.0.1:5173".into(),
                "http://127.0.0.1:5174".into(),
                "http://127.0.0.1:8000".into(),
            ]
        };
        origins.extend(extra_origins.iter().map(|s| (*s).to_string()));
        let refs: Vec<&str> = origins.iter().map(String::as_str).collect();
        self.with_cors_origins(&refs)
    }

    pub fn into_router(mut self) -> Router {
        if let Some((docs_path, spec_path)) = self.deferred_openapi.take() {
            let docs = self.openapi_builder().into_router(&docs_path, &spec_path);
            self.router = self.router.merge(docs);
        }

        let mut router = self.router;

        if let Some(limit) = self.body_limit_bytes {
            router = router.layer(axum::extract::DefaultBodyLimit::max(limit));
        }
        for layer_fn in self.middleware_stack {
            router = layer_fn(router);
        }

        if let Some(cors) = self.cors_layer {
            router = router.layer(cors);
        }
        let probes = ReadinessProbes(self.readiness_probes);
        let drain_state = self.drain_state.clone();
        router
            .layer(axum::middleware::from_fn_with_state(
                drain_state.clone(),
                crate::drain::connection_drain_middleware,
            ))
            .layer(Extension(drain_state))
            .layer(Extension(probes))
            .layer(Extension(self.state.app_config.security.clone()))
            .layer(Extension(self.state))
    }

    pub fn command<F, Fut>(mut self, name: impl Into<String>, about: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Arc<AppState>, Vec<String>) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        let name = name.into();
        self.cli_commands.retain(|(n, _, _)| n != &name);
        let handler: CliCommand = Arc::new(move |state, args| Box::pin(handler(state, args)));
        self.cli_commands.push((name, about.into(), handler));
        self
    }

    pub fn has_command(&self, name: &str) -> bool {
        self.cli_commands.iter().any(|(n, _, _)| n == name)
    }

    pub fn on_shutdown<F, Fut>(mut self, hook: F) -> Self
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        self.shutdown_hooks.push(Box::new(move || Box::pin(hook())));
        self
    }

    pub async fn serve(mut self) -> Result<()> {
        let addr = self.state.app_config.try_listen_addr()?;
        let name = self.state.app_config.server.name.clone();
        let hooks = std::mem::take(&mut self.shutdown_hooks);
        let drain_state = self.drain_state.clone();
        let router = self.with_defaults().into_router();
        let res = serve_router_with_drain(name, addr, router, Some(drain_state)).await;
        for hook in hooks {
            hook().await;
        }
        res
    }

    pub async fn run_cli(self) -> Result<()> {
        self.run_cli_dispatch::<fn(Arc<AppState>) -> std::future::Ready<Result<()>>, _>(None)
            .await
    }

    pub async fn run_cli_with_worker<F, Fut>(self, worker: F) -> Result<()>
    where
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.run_cli_dispatch(Some(worker)).await
    }

    async fn run_cli_dispatch<F, Fut>(self, worker: Option<F>) -> Result<()>
    where
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let cmd = std::env::args().nth(1);
        if cmd.as_deref() == Some("work") {
            if let Some(w) = worker {
                return w(self.state).await;
            }
        }
        if let Some(name) = cmd.as_deref() {
            if let Some((_, _, handler)) = self.cli_commands.iter().find(|(n, _, _)| n == name) {
                let handler = handler.clone();
                let args: Vec<String> = std::env::args().skip(2).collect();
                return handler(self.state.clone(), args).await;
            }
        }
        match cmd.as_deref() {
            None | Some("serve") => self.serve().await,
            Some("work") => Err(syathir_core::SyathirError::Config(
                "No background worker registered. Enable the `queue` feature or use `app.run_cli_with_worker(|state| ...)`.".into(),
            )),
            Some("down") => {
                let down_path = crate::maintenance::MaintenanceConfig::from_env().down_file;
                if let Some(parent) = down_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    tokio::fs::create_dir_all(parent).await?;
                }
                let payload = serde_json::json!({
                    "time": std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                    "message": "Application is under maintenance. Please check back shortly.",
                    "retry": 60,
                    "secret": serde_json::Value::Null,
                });
                let serialized = serde_json::to_string_pretty(&payload)
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                tokio::fs::write(&down_path, serialized).await?;
                println!("Application is now in maintenance mode (HTTP 503).");
                Ok(())
            }
            Some("up") => {
                let path = crate::maintenance::MaintenanceConfig::from_env().down_file;
                if tokio::fs::try_exists(&path).await.unwrap_or(false) {
                    tokio::fs::remove_file(&path).await?;
                    println!("Application is now live.");
                } else {
                    println!("Application was not in maintenance mode.");
                }
                Ok(())
            }
            Some("version" | "--version" | "-V") => {
                println!(
                    "{} (Syathir v{})",
                    self.state.app_config.server.name,
                    syathir_core::VERSION
                );
                Ok(())
            }
            Some("help" | "--help" | "-h") => {
                println!(
                    "Syathir v{} Runtime CLI ({})",
                    syathir_core::VERSION,
                    self.state.app_config.server.name
                );
                println!("  serve     Start the HTTP server (default)");
                println!("  work      Run the background job & scheduler worker");
                println!("  down      Put the application into maintenance mode (HTTP 503)");
                println!("  up        Bring the application out of maintenance mode");
                println!("  version   Show application and Syathir framework version");
                for (name, about, _) in &self.cli_commands {
                    println!("  {name:<9} {about}");
                }
                Ok(())
            }
            Some(other) => Err(syathir_core::SyathirError::Config(format!(
                "Unknown runtime command '{other}'. Valid commands: serve, work, down, up, version, help{}.",
                self.cli_commands
                    .iter()
                    .map(|(n, _, _)| format!(", {n}"))
                    .collect::<String>()
            ))),
        }
    }

    pub async fn serve_on<A>(mut self, addr: A) -> Result<()>
    where
        A: tokio::net::ToSocketAddrs + std::fmt::Display,
    {
        let name = self.state.app_config.server.name.clone();
        let hooks = std::mem::take(&mut self.shutdown_hooks);
        let drain_state = self.drain_state.clone();
        let router = self.with_defaults().into_router();
        let res = serve_router_on_with_drain(name, addr, router, Some(drain_state)).await;
        for hook in hooks {
            hook().await;
        }
        res
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}


mod server;
pub use server::{
    origin_matches_pattern, serve_router, serve_router_on, serve_router_on_with_drain,
    serve_router_with_drain, static_mime_for_ext,
};
use server::serve_spa_fallback;
