use super::*;

const REDACTED_READINESS_ERROR: &str = "Readiness check failed";
const DEFAULT_HEALTH_CHECK_TIMEOUT_SECS: u64 = 5;

async fn evaluate_readiness_probes(
    list: Vec<(String, Arc<ReadinessFn>)>,
    redact_errors: bool,
) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    if list.is_empty() {
        return (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ready",
                "ready": true
            })),
        );
    }

    let timeout_secs = syathir_core::env_parse(
        "HEALTH_CHECK_TIMEOUT_SECS",
        DEFAULT_HEALTH_CHECK_TIMEOUT_SECS,
    )
    .unwrap_or(DEFAULT_HEALTH_CHECK_TIMEOUT_SECS)
    .max(1);
    let per_probe_timeout = std::time::Duration::from_secs(timeout_secs);

    let futures = list.into_iter().map(|(name, probe_fn)| async move {
        let outcome = match tokio::time::timeout(per_probe_timeout, probe_fn()).await {
            Ok(res) => res,
            Err(_) => Err(format!("Readiness probe timed out after {timeout_secs}s")),
        };
        (name, outcome)
    });
    let results = futures_util::future::join_all(futures).await;

    let mut checks = serde_json::Map::new();
    let mut failed: Vec<String> = Vec::new();
    for (name, outcome) in results {
        match outcome {
            Ok(()) => {
                checks.insert(name, serde_json::json!({ "status": "up" }));
            }
            Err(err) => {
                if redact_errors {
                    tracing::warn!(probe = %name, error = %err, "Readiness probe failed");
                    failed.push(format!("{name}: {REDACTED_READINESS_ERROR}"));
                    checks.insert(
                        name,
                        serde_json::json!({ "status": "down", "error": REDACTED_READINESS_ERROR }),
                    );
                } else {
                    failed.push(format!("{name}: {err}"));
                    checks.insert(name, serde_json::json!({ "status": "down", "error": err }));
                }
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
        let top_error = if redact_errors {
            REDACTED_READINESS_ERROR.to_string()
        } else {
            failed.join("; ")
        };
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "status": "unhealthy",
                "ready": false,
                "error": top_error,
                "checks": checks
            })),
        )
    }
}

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

    evaluate_readiness_probes(list, syathir_core::is_production_like()).await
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
            self = self.route(
                p,
                crate::routing::get(crate::health::liveness_probe_handler),
            );
        }
        for p in ["/ready", "/readyz", "/health/ready"] {
            self = self.route(p, crate::routing::get(readiness_handler.clone()));
        }
        self
    }

    pub fn with_health_checks(self) -> Self {
        let mut app = self;
        for p in ["/health", "/healthz", "/live", "/health/live"] {
            app = app.route(
                p,
                crate::routing::get(crate::health::liveness_probe_handler),
            );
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

    /// Mount a static file directory at `prefix`.
    ///
    /// **Security:** For trusted build/static assets only (JS/CSS/images bundled with your app).
    /// Do NOT use this for untrusted user-uploaded files — use [`Self::with_upload_dir`] instead.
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

    /// Mount a hardened directory for serving user-uploaded files at `url_prefix`.
    ///
    /// Enforces canonical root confinement, rejects `..`, null bytes, backslashes,
    /// percent-encoded traversal, and symlinks (per-component `lstat` check + `O_NOFOLLOW`
    /// on Unix), and attaches [`crate::security::safe_upload_headers`] (`X-Content-Type-Options: nosniff`,
    /// `Content-Security-Policy: sandbox`, plus `Content-Disposition: attachment` for active
    /// web types such as HTML/SVG/JS).
    pub fn with_upload_dir(mut self, url_prefix: &str, dir: impl Into<std::path::PathBuf>) -> Self {
        let trimmed = url_prefix.trim().trim_end_matches('/');
        let clean_prefix = if trimmed.is_empty() || trimmed == "/" {
            "/uploads".to_string()
        } else if trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            format!("/{trimmed}")
        };
        let route_pattern = format!("{clean_prefix}/{{*path}}");
        let root = std::sync::Arc::new(dir.into());
        self.router = self.router.route(
            &route_pattern,
            crate::routing::get(
                move |axum::extract::Path(rel_path): axum::extract::Path<String>| {
                    let root = root.clone();
                    async move { serve_upload_file(&root, &rel_path).await }
                },
            ),
        );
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
        self.route(
            route_path,
            crate::routing::get(move || {
                let h = html.clone();
                async move { axum::response::Html(h) }
            }),
        )
    }

    pub fn with_swagger_ui(self, route_path: &str, spec_url_or_json: impl Into<String>) -> Self {
        let spec = spec_url_or_json.into();
        let title = self.state.app_config.server.name.clone();
        let html = openapi_ui::render_swagger_html(&spec, &title);
        self.route(
            route_path,
            crate::routing::get(move || {
                let h = html.clone();
                async move { axum::response::Html(h) }
            }),
        )
    }

    pub fn with_openapi_spec(self, route_path: &str, spec: serde_json::Value) -> Self {
        let bytes =
            axum::body::Bytes::from(serde_json::to_vec(&spec).unwrap_or_else(|_| b"{}".to_vec()));
        self.route(
            route_path,
            crate::routing::get(move || {
                let body = bytes.clone();
                async move {
                    (
                        [(
                            axum::http::header::CONTENT_TYPE,
                            axum::http::HeaderValue::from_static("application/json"),
                        )],
                        body,
                    )
                }
            }),
        )
    }

    pub fn with_broadcast(
        mut self,
        hub: std::sync::Arc<broadcast::BroadcastHub>,
        route_path: &str,
    ) -> Self {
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
    _app_state: Option<axum::Extension<Arc<AppState>>>,
    _headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    crate::problem::ProblemDetails::not_found(format!("Route '{}' not found", uri.path()))
        .with_api_envelope()
        .into_response()
}

async fn serve_upload_file(root: &std::path::Path, raw_rel_path: &str) -> axum::response::Response {
    use axum::http::{header, HeaderValue, StatusCode};
    use axum::response::IntoResponse;

    let rel = raw_rel_path.trim_start_matches('/');
    let lower = rel.to_ascii_lowercase();
    if rel.is_empty()
        || rel.contains("..")
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.bytes().any(|b| b < 0x20 || b == 0x7f)
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%00")
    {
        return (StatusCode::BAD_REQUEST, "Invalid upload path").into_response();
    }

    let mut segments = Vec::new();
    for comp in std::path::Path::new(rel).components() {
        match comp {
            std::path::Component::Normal(seg) => segments.push(seg.to_os_string()),
            _ => return (StatusCode::BAD_REQUEST, "Invalid upload path").into_response(),
        }
    }
    if segments.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid upload path").into_response();
    }

    let Ok(canon_root) = tokio::fs::canonicalize(root).await else {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    };

    // Walk every path component with symlink_metadata to reject symlinks at any depth.
    let mut current = canon_root.clone();
    for seg in &segments {
        current.push(seg);
        let Ok(meta) = tokio::fs::symlink_metadata(&current).await else {
            return (StatusCode::NOT_FOUND, "Not Found").into_response();
        };
        if meta.file_type().is_symlink() {
            return (
                StatusCode::FORBIDDEN,
                "Symlinks are not permitted in upload directory",
            )
                .into_response();
        }
    }

    let Ok(final_meta) = tokio::fs::symlink_metadata(&current).await else {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    };
    if !final_meta.is_file() {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    }

    let Ok(canon_file) = tokio::fs::canonicalize(&current).await else {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    };
    if !canon_file.starts_with(&canon_root) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }

    let max_bytes: u64 = syathir_core::env_parse("UPLOAD_SERVE_MAX_BYTES", 32 * 1024 * 1024u64)
        .unwrap_or(32 * 1024 * 1024);
    if final_meta.len() > max_bytes {
        return (StatusCode::PAYLOAD_TOO_LARGE, "File exceeds size limit").into_response();
    }

    let path_for_open = canon_file.clone();
    let open_res = tokio::task::spawn_blocking(move || {
        let file = syathir_core::open_file_nofollow(&path_for_open)?;
        let meta = file.metadata()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "not a regular file",
            ));
        }
        let len = meta.len();
        if len > max_bytes {
            return Err(std::io::Error::other("size_exceeded"));
        }
        Ok((file, len))
    })
    .await;

    let (std_file, file_len) = match open_res {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return (StatusCode::FORBIDDEN, "Forbidden").into_response();
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return (StatusCode::NOT_FOUND, "Not Found").into_response();
        }
        Ok(Err(e)) if e.to_string() == "size_exceeded" => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "File exceeds size limit").into_response();
        }
        _ => return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to read file").into_response(),
    };

    let async_file = tokio::fs::File::from_std(std_file);
    let stream = futures_util::stream::try_unfold(
        (async_file, 0u64, max_bytes),
        |(mut file, mut sent, limit)| async move {
            use tokio::io::AsyncReadExt;
            let remaining = limit.saturating_sub(sent);
            if remaining == 0 {
                return Ok::<_, std::io::Error>(None);
            }
            let chunk_cap = remaining.min(64 * 1024) as usize;
            let mut buf = vec![0u8; chunk_cap];
            let n = file.read(&mut buf).await?;
            if n == 0 {
                return Ok(None);
            }
            buf.truncate(n);
            sent = sent.saturating_add(n as u64);
            Ok(Some((axum::body::Bytes::from(buf), (file, sent, limit))))
        },
    );

    let ext = canon_file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let safe_hdrs = crate::security::safe_upload_headers(ext);
    let mut resp = (StatusCode::OK, axum::body::Body::from_stream(stream)).into_response();
    if let Ok(len_val) = HeaderValue::from_str(&file_len.to_string()) {
        resp.headers_mut()
            .insert(axum::http::header::CONTENT_LENGTH, len_val);
    }
    for (name, val) in safe_hdrs {
        resp.headers_mut()
            .insert(name, HeaderValue::from_static(val));
    }

    let ext_lower = ext.to_ascii_lowercase();
    if matches!(
        ext_lower.as_str(),
        "html" | "htm" | "xhtml" | "svg" | "svgz" | "js" | "mjs" | "cjs" | "xml"
    ) {
        resp.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment"),
        );
    }

    resp
}

fn default_dev_cors_origins() -> Vec<String> {
    if let Ok(raw) = std::env::var("CORS_DEV_ORIGINS") {
        let parsed: Vec<String> = raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !parsed.is_empty() {
            return parsed;
        }
    }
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
}

impl App {
    /// Mount the `PUBLIC_DIR` directory (default `public`) as a static file service and fallback.
    ///
    /// **Security:** For trusted build/static assets only (compiled frontend bundles, favicons, etc.).
    /// Do NOT store or serve untrusted user uploads here — use [`Self::with_upload_dir`] instead.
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
                    ServeDir::new(public_path).fallback(default_fallback_handler.into_service()),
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

        let env_str = syathir_core::env_or("APP_ENV", "local").to_ascii_lowercase();
        let is_prod = self.state.app_config.server.env.is_production_like()
            || syathir_core::is_production_like()
            || matches!(env_str.as_str(), "staging" | "stage");
        let allow_credentials = self.state.app_config.cors.allow_credentials;

        let cors = if is_prod || !self.state.app_config.cors.allowed_origins.is_empty() {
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
                                origin.to_str().is_ok_and(|o| {
                                    patterns.iter().any(|pat| origin_matches_pattern(o, pat))
                                })
                            },
                        ))
                        .allow_methods(methods);
                    if self.state.app_config.cors.allowed_headers.is_empty() {
                        layer =
                            layer.allow_headers(tower_http::cors::AllowHeaders::mirror_request());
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
            let patterns: Arc<Vec<String>> = Arc::new(
                default_dev_cors_origins()
                    .into_iter()
                    .filter(|p| !(allow_credentials && p.trim() == "*"))
                    .collect(),
            );
            let mut layer = CorsLayer::new()
                .allow_origin(tower_http::cors::AllowOrigin::predicate(
                    move |origin: &HeaderValue, _req_parts| {
                        origin.to_str().is_ok_and(|o| {
                            patterns.iter().any(|pat| origin_matches_pattern(o, pat))
                        })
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
        if syathir_core::is_production_like() {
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
        if has_wildcard && syathir_core::is_production_like() {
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
                        .is_ok_and(|o| patterns.iter().any(|pat| origin_matches_pattern(o, pat)))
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
        let mut origins = default_dev_cors_origins();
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

        let effective_body_limit = self
            .body_limit_bytes
            .unwrap_or(self.state.app_config.security.body_limit_bytes);
        router =
            router
                .layer(axum::extract::DefaultBodyLimit::max(effective_body_limit))
                .layer(axum::middleware::from_fn(
                    move |req: axum::http::Request<axum::body::Body>,
                          next: axum::middleware::Next| async move {
                        if let Some(cl) = req
                            .headers()
                            .get(axum::http::header::CONTENT_LENGTH)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.trim().parse::<usize>().ok())
                        {
                            if cl > effective_body_limit {
                                return axum::response::IntoResponse::into_response((
                                    axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                                    "Request payload exceeds maximum allowed size",
                                ));
                            }
                        }
                        next.run(req).await
                    },
                ));
        for layer_fn in self.middleware_stack {
            router = layer_fn(router);
        }

        if let Some(cors) = self.cors_layer {
            router = router.layer(cors);
        }
        let probes = ReadinessProbes(self.readiness_probes);
        let drain_state = self.drain_state.clone();
        let mut router = router
            .layer(axum::middleware::from_fn_with_state(
                drain_state.clone(),
                crate::drain::connection_drain_middleware,
            ))
            .layer(Extension(drain_state))
            .layer(Extension(probes))
            .layer(Extension(self.state.app_config.security.clone()))
            .layer(Extension(self.state));
        router = router.layer(Extension(crate::idempotency::AppBodyLimit(
            effective_body_limit,
        )));
        router
    }

    pub fn command<F, Fut>(
        mut self,
        name: impl Into<String>,
        about: impl Into<String>,
        handler: F,
    ) -> Self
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
        let tasks = self.state.tasks.clone();
        let router = self.with_defaults().into_router();
        let res = serve_router_with_drain(name, addr, router, Some(drain_state)).await;
        for hook in hooks {
            hook().await;
        }
        let drain_secs = syathir_core::env_parse("HTTP_DRAIN_TIMEOUT_SECS", 15u64).unwrap_or(15);
        if !tasks
            .cancel_and_drain(std::time::Duration::from_secs(drain_secs.max(1)))
            .await
        {
            tracing::warn!(
                remaining = tasks.len(),
                "Background tasks did not finish within graceful drain timeout"
            );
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

    async fn run_cli_dispatch<F, Fut>(mut self, worker: Option<F>) -> Result<()>
    where
        F: FnOnce(Arc<AppState>) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let cmd = std::env::args().nth(1);
        if cmd.as_deref() == Some("work") {
            if let Some(w) = worker {
                let hooks = std::mem::take(&mut self.shutdown_hooks);
                let res = w(self.state).await;
                for hook in hooks {
                    hook().await;
                }
                return res;
            }
        }
        if let Some(name) = cmd.as_deref() {
            if let Some((_, _, handler)) = self.cli_commands.iter().find(|(n, _, _)| n == name) {
                let handler = handler.clone();
                let args: Vec<String> = std::env::args().skip(2).collect();
                let hooks = std::mem::take(&mut self.shutdown_hooks);
                let res = handler(self.state.clone(), args).await;
                for hook in hooks {
                    hook().await;
                }
                return res;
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
                        .map_or(0, |d| d.as_secs()),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn failing_probe(msg: &'static str) -> Arc<ReadinessFn> {
        Arc::new(move || Box::pin(async move { Err(msg.to_string()) }))
    }

    #[tokio::test]
    async fn readyz_redacts_probe_errors_in_production_like_mode() {
        let probes = vec![(
            "postgres".to_string(),
            failing_probe("password authentication failed for user \"admin\" at 192.0.2.5:5432"),
        )];

        let (status, axum::Json(body)) = evaluate_readiness_probes(probes.clone(), true).await;
        assert_eq!(status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["status"], "unhealthy");
        assert_eq!(body["ready"], false);
        assert_eq!(body["error"], REDACTED_READINESS_ERROR);
        assert_eq!(body["checks"]["postgres"]["status"], "down");
        assert_eq!(
            body["checks"]["postgres"]["error"],
            REDACTED_READINESS_ERROR
        );
        let serialized = body.to_string();
        assert!(!serialized.contains("192.0.2.5"));
        assert!(!serialized.contains("password"));

        let (dev_status, axum::Json(dev_body)) = evaluate_readiness_probes(probes, false).await;
        assert_eq!(dev_status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert!(dev_body["error"]
            .as_str()
            .unwrap()
            .contains("192.0.2.5:5432"));
        assert!(dev_body["checks"]["postgres"]["error"]
            .as_str()
            .unwrap()
            .contains("password authentication failed"));
    }

    #[tokio::test]
    async fn with_defaults_does_not_reflect_arbitrary_origin_with_credentials() {
        use tower::ServiceExt;

        let mut cfg = syathir_core::AppConfig::default();
        cfg.cors.allowed_origins.clear();
        cfg.cors.allow_credentials = true;

        let router = App::with_app_config(cfg)
            .with_defaults()
            .route("/api/ping", crate::routing::get(|| async { "pong" }))
            .into_router();

        // Arbitrary untrusted origin must NOT be reflected with credentials
        let evil_req = axum::http::Request::builder()
            .uri("/api/ping")
            .header("origin", "https://evil.example")
            .body(axum::body::Body::empty())
            .unwrap();
        let evil_res = router.clone().oneshot(evil_req).await.unwrap();
        assert!(evil_res
            .headers()
            .get("access-control-allow-origin")
            .is_none());

        // Local dev origin IS allowed
        let dev_req = axum::http::Request::builder()
            .uri("/api/ping")
            .header("origin", "http://localhost:5173")
            .body(axum::body::Body::empty())
            .unwrap();
        let dev_res = router.oneshot(dev_req).await.unwrap();
        assert_eq!(
            dev_res
                .headers()
                .get("access-control-allow-origin")
                .unwrap(),
            "http://localhost:5173"
        );
        assert_eq!(
            dev_res
                .headers()
                .get("access-control-allow-credentials")
                .unwrap(),
            "true"
        );
    }

    #[tokio::test]
    async fn with_upload_dir_sets_hardened_headers_and_rejects_symlinks() {
        use tower::ServiceExt;

        let tmp = tempfile::tempdir().unwrap();
        let uploads_dir = tmp.path().join("uploads");
        std::fs::create_dir_all(&uploads_dir).unwrap();
        std::fs::write(uploads_dir.join("note.txt"), b"hello").unwrap();
        std::fs::write(uploads_dir.join("xss.html"), b"<script>alert(1)</script>").unwrap();
        std::fs::write(uploads_dir.join("icon.svg"), b"<svg onload=alert(1)/>").unwrap();

        let outside_secret = tmp.path().join("secret.txt");
        std::fs::write(&outside_secret, b"top-secret").unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_secret, uploads_dir.join("leak.txt")).unwrap();

        let router = App::new()
            .with_upload_dir("/uploads", &uploads_dir)
            .into_router();

        // Normal file: sandboxed + nosniff
        let ok_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/uploads/note.txt")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_res.status(), axum::http::StatusCode::OK);
        assert_eq!(
            ok_res.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        assert_eq!(
            ok_res.headers().get("content-security-policy").unwrap(),
            "sandbox"
        );

        // Active HTML/SVG files get Content-Disposition: attachment + octet-stream
        for name in ["xss.html", "icon.svg"] {
            let res = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(format!("/uploads/{name}"))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), axum::http::StatusCode::OK);
            assert_eq!(
                res.headers().get("content-type").unwrap(),
                "application/octet-stream"
            );
            assert_eq!(
                res.headers().get("x-content-type-options").unwrap(),
                "nosniff"
            );
            assert_eq!(
                res.headers().get("content-security-policy").unwrap(),
                "sandbox"
            );
            assert_eq!(
                res.headers().get("content-disposition").unwrap(),
                "attachment"
            );
        }

        // Symlink inside uploads dir is rejected with 403 Forbidden
        #[cfg(unix)]
        {
            let sym_res = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri("/uploads/leak.txt")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(sym_res.status(), axum::http::StatusCode::FORBIDDEN);
        }

        // Path traversal is rejected
        let trav_res = router
            .oneshot(
                axum::http::Request::builder()
                    .uri("/uploads/%2e%2e/secret.txt")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(trav_res.status(), axum::http::StatusCode::BAD_REQUEST);
    }
}
