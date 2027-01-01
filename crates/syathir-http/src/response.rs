use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use syathir_core::SyathirError;

pub type HttpResult<T> = std::result::Result<T, ApiError>;

pub type ApiResult<T = serde_json::Value> = HttpResult<ApiResponse<T>>;

pub type CreatedResult<T = serde_json::Value> = HttpResult<(StatusCode, ApiResponse<T>)>;

pub fn ok<T: Serialize>(data: T) -> ApiResult<T> {
    Ok(ApiResponse::ok(data))
}

pub fn created<T: Serialize>(data: T) -> CreatedResult<T> {
    Ok(ApiResponse::created(data))
}

pub fn no_content() -> HttpResult<StatusCode> {
    Ok(StatusCode::NO_CONTENT)
}

pub fn bad_request<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::bad_request(message))
}

pub fn unauthorized<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::unauthorized_with(message))
}

pub fn forbidden<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::forbidden_with(message))
}

pub fn not_found<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::not_found(message))
}

pub fn conflict<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::conflict(message))
}

pub fn unprocessable<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::validation(message))
}

pub fn internal_error<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::internal(message))
}

/// Response or result type `ApiResponse` for response.
#[derive(Serialize)]
pub struct ApiResponse<T: Serialize> {
    pub success: bool,
    pub data: T,
}

impl<T: Serialize> ApiResponse<T> {
    pub fn ok(data: T) -> Self {
        Self {
            success: true,
            data,
        }
    }

    pub fn created(data: T) -> (StatusCode, Self) {
        (StatusCode::CREATED, Self::ok(data))
    }

    pub fn status(status: StatusCode, data: T) -> (StatusCode, Self) {
        (status, Self::ok(data))
    }
}

impl<T: Serialize> IntoResponse for ApiResponse<T> {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

/// `ApiError` type for response.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub retry_after: Option<u64>,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            retry_after: None,
        }
    }

    pub fn status(status: StatusCode, message: impl Into<String>) -> Self {
        Self::new(status, message)
    }

    pub fn status_code(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> StatusCode {
        self.status
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized")
    }

    pub fn unauthorized_with(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden")
    }

    pub fn forbidden_with(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    /// Map a raw database error (PostgreSQL `23505`/`23503`/`23514`/`23502`) to a clean HTTP status & message.
    pub fn from_db_error(context: &str, err: impl std::fmt::Display) -> Self {
        let raw = err.to_string();
        let problem = crate::problem::ProblemDetails::from_db_error(context, &raw);
        let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::BAD_REQUEST);
        let msg = problem
            .detail
            .unwrap_or_else(|| format!("{context}: {raw}"));
        Self::new(status, msg)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl From<SyathirError> for ApiError {
    fn from(err: SyathirError) -> Self {
        match err {
            SyathirError::NotFound(m) => Self::not_found(m),
            SyathirError::Validation(m) => Self::validation(m),
            SyathirError::Conflict(m) => Self::conflict(m),
            SyathirError::Unauthorized => Self::unauthorized(),
            SyathirError::Forbidden => Self::forbidden(),
            SyathirError::Timeout(m) => Self::new(StatusCode::GATEWAY_TIMEOUT, m),
            SyathirError::TooManyRequests(secs) => {
                let mut err = Self::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    format!("Too many requests. Retry after {secs} seconds."),
                );
                err.retry_after = Some(secs);
                err
            }
            SyathirError::Config(m) | SyathirError::Database(m) => {
                tracing::error!(error = %m, "Internal server error");
                let msg = if syathir_core::is_production_like() {
                    "Internal server error".to_string()
                } else {
                    m
                };
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
            other => {
                let err_str = other.to_string();
                tracing::error!(error = %err_str, "Internal server error");
                let msg = if syathir_core::is_production_like() {
                    "Internal server error".to_string()
                } else {
                    err_str
                };
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let title = self.status.canonical_reason().unwrap_or("Error");
        let problem = crate::problem::ProblemDetails::new(self.status, title)
            .detail(self.message.clone())
            .extension("success", false)
            .extension("message", self.message);
        let mut res = problem.into_response();
        if let Some(secs) = self.retry_after {
            if let Ok(hv) = axum::http::HeaderValue::from_str(&secs.to_string()) {
                res.headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, hv);
            }
        }
        res
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.message)
    }
}

impl std::error::Error for ApiError {}

/// Trait defining `ResultApiExt` behavior for response.
pub trait ResultApiExt<T, E> {
    fn or_bad_request(self, ctx: &str) -> HttpResult<T>;
    fn or_db_error(self, ctx: &str) -> HttpResult<T>;
    fn or_internal(self, ctx: &str) -> HttpResult<T>;
    fn or_conflict(self, ctx: &str) -> HttpResult<T>;
    fn or_not_found(self, ctx: &str) -> HttpResult<T>;
}

fn format_client_error(ctx: &str, err: &dyn std::fmt::Display, is_prod: bool) -> String {
    if is_prod {
        ctx.to_string()
    } else {
        format!("{ctx}: {err}")
    }
}

impl<T, E: std::fmt::Display> ResultApiExt<T, E> for std::result::Result<T, E> {
    fn or_bad_request(self, ctx: &str) -> HttpResult<T> {
        self.map_err(|e| {
            let is_prod = syathir_core::is_production_like();
            if is_prod {
                tracing::warn!(context = %ctx, error = %e, "Bad request error");
            } else {
                tracing::debug!(context = %ctx, error = %e, "Bad request error");
            }
            ApiError::bad_request(format_client_error(ctx, &e, is_prod))
        })
    }

    fn or_db_error(self, ctx: &str) -> HttpResult<T> {
        self.map_err(|e| ApiError::from_db_error(ctx, e))
    }

    fn or_internal(self, ctx: &str) -> HttpResult<T> {
        self.map_err(|e| {
            if syathir_core::is_production_like() {
                tracing::error!(context = %ctx, error = %e, "Internal server error");
                ApiError::internal("Internal server error")
            } else {
                ApiError::internal(format!("{ctx}: {e}"))
            }
        })
    }

    fn or_conflict(self, ctx: &str) -> HttpResult<T> {
        self.map_err(|e| {
            let is_prod = syathir_core::is_production_like();
            if is_prod {
                tracing::warn!(context = %ctx, error = %e, "Conflict error");
            } else {
                tracing::debug!(context = %ctx, error = %e, "Conflict error");
            }
            ApiError::conflict(format_client_error(ctx, &e, is_prod))
        })
    }

    fn or_not_found(self, ctx: &str) -> HttpResult<T> {
        self.map_err(|e| {
            let is_prod = syathir_core::is_production_like();
            if is_prod {
                tracing::warn!(context = %ctx, error = %e, "Not found error");
            } else {
                tracing::debug!(context = %ctx, error = %e, "Not found error");
            }
            ApiError::not_found(format_client_error(ctx, &e, is_prod))
        })
    }
}

/// Trait defining `OptionApiExt` behavior for response.
pub trait OptionApiExt<T> {
    fn or_not_found(self, msg: &str) -> HttpResult<T>;
    fn or_bad_request(self, msg: &str) -> HttpResult<T>;
    fn or_internal(self, msg: &str) -> HttpResult<T>;
    fn or_unauthorized(self) -> HttpResult<T>;
}

impl<T> OptionApiExt<T> for Option<T> {
    fn or_not_found(self, msg: &str) -> HttpResult<T> {
        self.ok_or_else(|| ApiError::not_found(msg))
    }

    fn or_bad_request(self, msg: &str) -> HttpResult<T> {
        self.ok_or_else(|| ApiError::bad_request(msg))
    }

    fn or_internal(self, msg: &str) -> HttpResult<T> {
        self.ok_or_else(|| ApiError::internal(msg))
    }

    fn or_unauthorized(self) -> HttpResult<T> {
        self.ok_or_else(ApiError::unauthorized)
    }
}

/// `Inject` type for response.
#[derive(Debug, Clone)]
pub struct Inject<T>(pub T);

impl<T> std::ops::Deref for Inject<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for Inject<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T, S> axum::extract::FromRequestParts<S> for Inject<T>
where
    T: Clone + Send + Sync + 'static,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<T>()
            .cloned()
            .map(Inject)
            .ok_or_else(|| {
                let type_name = std::any::type_name::<T>();
                if syathir_core::is_production_like() {
                    tracing::error!(
                        service_type = %type_name,
                        "Missing injected service — register it via `.with_extension(...)`"
                    );
                    ApiError::internal("Internal server error")
                } else {
                    ApiError::internal(format!(
                        "Missing injected service `{type_name}` — register it via `.with_extension(...)`"
                    ))
                }
            })
    }
}

/// `ClientIp` type for response.
#[derive(Debug, Clone)]
pub struct ClientIp(pub Option<std::net::IpAddr>);

impl ClientIp {
    pub fn as_string(&self) -> Option<String> {
        self.0.map(|ip| ip.to_string())
    }
}

/// Resolve the client IP from Axum request headers (`CF-Connecting-IP`, `Forwarded`,
/// `X-Forwarded-For`, `X-Real-IP`) using the configured `trusted_proxies` allowlist.
pub fn resolve_request_client_ip(
    headers: &axum::http::HeaderMap,
    peer_ip: Option<std::net::IpAddr>,
    trusted_proxies: &[String],
    fallback: &str,
) -> String {
    let cf_ip = if syathir_core::env_bool("TRUST_CLOUDFLARE_HEADERS", false) {
        headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
    } else {
        None
    };
    let forwarded_vals: Vec<&str> = headers
        .get_all("forwarded")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let forwarded = (!forwarded_vals.is_empty()).then(|| forwarded_vals.join(", "));
    let xff_vals: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let xff = (!xff_vals.is_empty()).then(|| xff_vals.join(", "));
    let x_real = headers.get("x-real-ip").and_then(|v| v.to_str().ok());

    syathir_core::extract_client_ip_with_cf(
        peer_ip,
        cf_ip,
        forwarded.as_deref(),
        xff.as_deref(),
        x_real,
        trusted_proxies,
        fallback,
    )
}

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let peer_ip = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());
        let trusted = parts
            .extensions
            .get::<std::sync::Arc<syathir_core::AppState>>()
            .map(|s| s.app_config.server.trusted_proxies.clone())
            .or_else(|| {
                parts
                    .extensions
                    .get::<syathir_core::AppConfig>()
                    .map(|c| c.server.trusted_proxies.clone())
            })
            .unwrap_or_else(syathir_core::default_trusted_proxies);
        let raw = resolve_request_client_ip(&parts.headers, peer_ip, &trusted, "");
        Ok(Self(raw.parse().ok()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::FromRequestParts;
    use axum::http::{HeaderValue, Request};

    #[test]
    fn result_and_option_api_ext_map_status_codes() {
        let err: HttpResult<()> = Err::<(), _>("boom").or_bad_request("Create failed");
        assert_eq!(err.unwrap_err().status, StatusCode::BAD_REQUEST);

        let nf: HttpResult<i64> = None.or_not_found("Missing item");
        assert_eq!(nf.unwrap_err().status, StatusCode::NOT_FOUND);

        let unauth: HttpResult<i64> = None.or_unauthorized();
        assert_eq!(unauth.unwrap_err().status, StatusCode::UNAUTHORIZED);

        let uniq: HttpResult<()> = Err::<(), _>(
            "database error: duplicate key value violates unique constraint \"customers_code_key\"",
        )
        .or_db_error("Save customer");
        let uniq_err = uniq.unwrap_err();
        assert_eq!(uniq_err.status, StatusCode::CONFLICT);
        assert!(uniq_err.message.contains("duplicate record"));

        let chk: HttpResult<()> = Err::<(), _>(
            "database error: new row violates check constraint \"records_type_check\"",
        )
        .or_db_error("Save record");
        assert_eq!(chk.unwrap_err().status, StatusCode::UNPROCESSABLE_ENTITY);

        assert_eq!(
            format_client_error("Create failed", &"internal sql detail", true),
            "Create failed"
        );
        assert_eq!(
            format_client_error("Create failed", &"internal sql detail", false),
            "Create failed: internal sql detail"
        );
    }

    #[tokio::test]
    async fn client_ip_joins_multiple_x_forwarded_for_headers_and_uses_configured_trusted_proxies()
    {
        let mut req = Request::builder().uri("/").body(()).unwrap();
        req.headers_mut()
            .append("x-forwarded-for", HeaderValue::from_static("198.51.100.10"));
        req.headers_mut().append(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.5, 192.0.2.2"),
        );

        let mut app_config = syathir_core::AppConfig::default();
        app_config.server.trusted_proxies = vec!["127.0.0.1".to_string(), "192.0.2.2".to_string()];
        req.extensions_mut().insert(app_config);
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                12345,
            ))));

        let (mut parts, _body) = req.into_parts();
        let client_ip = ClientIp::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(client_ip.as_string().as_deref(), Some("203.0.113.5"));
    }
}
