use crate::*;

use std::convert::Infallible;
use std::sync::Arc;
use syathir_core::config::AppConfig;
use syathir_core::{AppState, Result, ServiceContainer};
use tower::Layer;
use tower::Service;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

type ShutdownHook =
    Box<dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send>;

pub type CliCommandFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send>>;

type CliCommand = Arc<dyn Fn(Arc<AppState>, Vec<String>) -> CliCommandFuture + Send + Sync>;

fn boot_logging_for_state(state: &AppState) {
    #[cfg(feature = "telemetry")]
    {
        // Defer subscriber initialization when an OTLP endpoint is configured so
        // `syathir_http::telemetry::init_subscriber` can attach `OtlpLayer`.
        let otlp_configured = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        if otlp_configured {
            return;
        }
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            tracing_subscriber::EnvFilter::new(&state.app_config.server.log_level)
        });
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    }
    #[cfg(not(feature = "telemetry"))]
    {
        let _ = state;
    }
}

/// `App` type for app.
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
        boot_logging_for_state(&state);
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
        self.openapi_entries
            .extend(group.openapi_entries().iter().cloned());
        self.public_routes
            .extend(group.public_routes().iter().cloned());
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
        self.public_routes
            .push((method.to_ascii_lowercase(), path.to_string()));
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
        self.openapi_entries
            .extend(group.openapi_entries().iter().cloned());
        self.public_routes
            .extend(group.public_routes().iter().cloned());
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
            let is_public = self
                .public_routes
                .iter()
                .any(|(pm, pp)| pm.eq_ignore_ascii_case(&entry.method) && pp == &entry.path);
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
            if let Some((_, _, req_s, resp_s)) = self
                .openapi_route_schemas
                .iter()
                .find(|(m, p, _, _)| m.eq_ignore_ascii_case(&entry.method) && p == &entry.path)
            {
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
        <L::Service as tower::Service<axum::extract::Request>>::Error:
            Into<std::convert::Infallible> + 'static,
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

    /// Apply a middleware layer only to matched routes (runs after route matching, so
    /// [`axum::extract::MatchedPath`] is available inside the middleware).
    pub fn route_layer<L>(mut self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.middleware_stack
            .push(Box::new(move |r| r.route_layer(layer)));
        self
    }

    pub fn with_request_log(self) -> Self {
        self.layer(from_fn(log_request))
    }

    pub fn with_request_id(self) -> Self {
        self.layer(from_fn(request_id_middleware))
    }

    pub fn with_compression(self) -> Self {
        use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
        let predicate = SizeAbove::new(512)
            .and(NotForContentType::GRPC)
            .and(NotForContentType::IMAGES)
            .and(NotForContentType::const_new("text/event-stream"));
        self.layer(tower_http::compression::CompressionLayer::new().compress_when(predicate))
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
        let key_by = self.state.app_config.limiter.key_by.trim();
        let strategy = if key_by.is_empty() {
            std::env::var("LIMITER_KEY")
                .or_else(|_| std::env::var("RATE_LIMIT_KEY"))
                .unwrap_or_else(|_| syathir_core::config::DEFAULT_RATE_LIMIT_KEY_BY.to_string())
        } else {
            key_by.to_string()
        };
        let limiter = crate::limiter::Limiter::from_env_limits_for_strategy(
            max as u64,
            std::time::Duration::from_secs(window_secs),
            &strategy,
            self.state.app_config.server.trusted_proxies.clone(),
        );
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
                crate::cache_control::swr_cache_control_middleware(
                    req,
                    next,
                    fresh_seconds,
                    stale_seconds,
                )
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
                    let csp_header =
                        axum::http::header::HeaderName::from_static("content-security-policy");
                    if !resp.headers().contains_key(&csp_header) {
                        if let Ok(val) = axum::http::HeaderValue::from_str(&csp) {
                            resp.headers_mut().insert(csp_header, val);
                        }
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

mod routing;

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

mod server;
use server::serve_spa_fallback;
pub use server::{
    origin_matches_pattern, serve_router, serve_router_on, serve_router_on_with_drain,
    serve_router_with_drain, static_mime_for_ext,
};
