use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::scope::IsolationScopes;

use super::{fallback_store, AppBodyLimit, IdempotencyLookup, IdempotencyRecord, IdempotencyStore};

fn default_body_limit_bytes() -> usize {
    syathir_core::env_parse(
        "APP_BODY_LIMIT_BYTES",
        syathir_core::DEFAULT_BODY_LIMIT_BYTES,
    )
    .unwrap_or(syathir_core::DEFAULT_BODY_LIMIT_BYTES)
}

pub async fn idempotency_middleware(req: Request, next: Next) -> Response {
    if matches!(
        *req.method(),
        axum::http::Method::GET
            | axum::http::Method::HEAD
            | axum::http::Method::OPTIONS
            | axum::http::Method::TRACE
    ) {
        return next.run(req).await;
    }

    let store = resolve_store(&req);
    let Some(idempotency_key) = extract_idempotency_key(&req) else {
        return next.run(req).await;
    };

    let isolation_prefix = req.extensions().get::<IsolationScopes>().map_or_else(
        || "global".to_string(),
        syathir_core::IsolationScopes::as_key,
    );
    let hashed_auth_scope = extract_hashed_auth_scope(&req);

    let (req, scoped_key, body_hash) = match build_scoped_key_and_hash(
        req,
        &idempotency_key,
        &isolation_prefix,
        &hashed_auth_scope,
    )
    .await
    {
        Ok(parts) => parts,
        Err(resp) => return resp,
    };

    let owner_token = uuid::Uuid::new_v4().to_string();
    let lookup = store
        .get_or_acquire_with_hash_and_owner(&scoped_key, Some(&body_hash), &owner_token)
        .await;
    if let Some(early_resp) = lookup_to_early_response(lookup) {
        return early_resp;
    }

    let mut lock_guard = IdempotencyProcessingGuard {
        store: store.clone(),
        key: scoped_key.clone(),
        owner: owner_token.clone(),
        completed: false,
    };

    let response = next.run(req).await;
    store_and_finalize_response(
        &store,
        &mut lock_guard,
        &scoped_key,
        &owner_token,
        body_hash,
        response,
    )
    .await
}

fn resolve_store(req: &Request) -> IdempotencyStore {
    match req.extensions().get::<IdempotencyStore>().cloned() {
        Some(s) => s,
        None => {
            tracing::warn!(
                "IdempotencyStore extension not mounted; falling back to shared process-wide store. Mount Extension(IdempotencyStore::new()) explicitly."
            );
            fallback_store()
        }
    }
}

fn extract_idempotency_key(req: &Request) -> Option<String> {
    req.headers()
        .get("Idempotency-Key")
        .or_else(|| req.headers().get("X-Idempotency-Key"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_hashed_auth_scope(req: &Request) -> String {
    let cookie_name = req
        .extensions()
        .get::<syathir_core::config::AuthConfig>()
        .map(|c| c.cookie_name.clone())
        .or_else(|| {
            req.extensions()
                .get::<std::sync::Arc<syathir_core::AppState>>()
                .map(|s| s.app_config.auth.cookie_name.clone())
        })
        .unwrap_or_else(|| {
            syathir_core::env_or(
                "AUTH_COOKIE_NAME",
                syathir_core::config::DEFAULT_SESSION_COOKIE_NAME,
            )
        });

    let auth_scope = req
        .extensions()
        .get::<syathir_core::VerifiedIdentity>()
        .map(|v| v.0.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            req.headers()
                .get("Authorization")
                .and_then(|v| v.to_str().ok())
                .map(|s| {
                    let trimmed = s.trim();
                    if let Some(rest) = trimmed
                        .strip_prefix("Bearer ")
                        .or_else(|| trimmed.strip_prefix("bearer "))
                    {
                        format!("bearer:{}", rest.trim())
                    } else {
                        trimmed.to_string()
                    }
                })
        })
        .or_else(|| {
            req.headers()
                .get("x-api-key")
                .or_else(|| req.headers().get("api-key"))
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|k| format!("apikey:{k}"))
        })
        .or_else(|| {
            crate::security::extract_cookie_value(req.headers(), &cookie_name)
                .map(|val| format!("session:{val}"))
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "anon".to_string());

    if auth_scope == "anon" {
        "anon".to_string()
    } else {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(auth_scope.as_bytes());
        format!("sha256:{}", hex::encode(digest))
    }
}

async fn build_scoped_key_and_hash(
    req: Request,
    idempotency_key: &str,
    isolation_prefix: &str,
    hashed_auth_scope: &str,
) -> Result<(Request, String, String), Response> {
    let (req_parts, req_body) = req.into_parts();
    let default_limit = default_body_limit_bytes();
    let env_max_req_bytes = syathir_core::env_parse("IDEMPOTENCY_MAX_REQUEST_BYTES", default_limit)
        .unwrap_or(default_limit);
    let max_req_bytes = match req_parts.extensions.get::<AppBodyLimit>() {
        Some(app_limit) => env_max_req_bytes.min(app_limit.0),
        None => env_max_req_bytes,
    };
    let Ok(req_body_bytes) = axum::body::to_bytes(req_body, max_req_bytes).await else {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "Request body exceeds maximum allowed size for idempotency caching",
        )
            .into_response());
    };

    use sha2::{Digest, Sha256};
    let body_hash = hex::encode(Sha256::digest(&req_body_bytes));

    let method = req_parts.method.as_str();
    let path = req_parts.uri.path();
    let query = req_parts.uri.query().unwrap_or("");

    let scoped_key = format!(
        "{}:{isolation_prefix}|{}:{hashed_auth_scope}|{}:{method}|{}:{path}|{}:{query}|{}:{idempotency_key}",
        isolation_prefix.len(),
        hashed_auth_scope.len(),
        method.len(),
        path.len(),
        query.len(),
        idempotency_key.len(),
    );

    let req = Request::from_parts(req_parts, axum::body::Body::from(req_body_bytes));
    Ok((req, scoped_key, body_hash))
}

fn lookup_to_early_response(lookup: IdempotencyLookup) -> Option<Response> {
    match lookup {
        IdempotencyLookup::Acquired => None,
        IdempotencyLookup::PayloadMismatch => {
            let mut resp = crate::problem::ProblemDetails::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Unprocessable Entity",
            )
            .detail("Idempotency-Key was already used with a different request payload.")
            .with_api_envelope()
            .into_response();
            resp.headers_mut()
                .insert("idempotency-status", HeaderValue::from_static("mismatch"));
            Some(resp)
        }
        IdempotencyLookup::Processing
        | IdempotencyLookup::Completed(IdempotencyRecord::Processing) => {
            let mut resp = crate::problem::ProblemDetails::new(StatusCode::CONFLICT, "Conflict")
                .detail("A request with this Idempotency-Key is currently being processed.")
                .with_api_envelope()
                .into_response();
            resp.headers_mut()
                .insert("idempotency-status", HeaderValue::from_static("processing"));
            Some(resp)
        }
        IdempotencyLookup::CapacityFull | IdempotencyLookup::Unavailable => {
            let mut resp = crate::problem::ProblemDetails::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Service Unavailable",
            )
            .detail("Idempotency store is temporarily unavailable or at capacity. Please retry.")
            .with_api_envelope()
            .into_response();
            resp.headers_mut().insert(
                "idempotency-status",
                HeaderValue::from_static("unavailable"),
            );
            resp.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                HeaderValue::from_static("1"),
            );
            Some(resp)
        }
        IdempotencyLookup::Completed(IdempotencyRecord::Completed {
            status_code,
            headers,
            body,
        }) => Some(replay_cached_response(status_code, headers, body)),
    }
}

fn replay_cached_response(
    status_code: u16,
    headers: Vec<(String, String)>,
    body: Bytes,
) -> Response {
    let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut resp = Response::builder()
        .status(status)
        .body(axum::body::Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    for (name, val) in headers {
        if name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if let (Ok(hname), Ok(hval)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&val),
        ) {
            resp.headers_mut().append(hname, hval);
        }
    }
    resp.headers_mut()
        .insert("idempotency-status", HeaderValue::from_static("cached"));
    resp
}

fn collect_cacheable_headers(headers: &axum::http::HeaderMap) -> Vec<(String, String)> {
    let mut cached_headers = Vec::new();
    for (k, v) in headers {
        let name_lower = k.as_str().to_ascii_lowercase();
        if name_lower == "set-cookie"
            || name_lower == "date"
            || name_lower == "request-id"
            || name_lower == "x-request-id"
            || name_lower == "connection"
            || name_lower == "transfer-encoding"
            || name_lower == "content-length"
        {
            continue;
        }
        if let Ok(val_str) = v.to_str() {
            cached_headers.push((k.as_str().to_string(), val_str.to_string()));
        }
    }
    cached_headers
}

async fn store_and_finalize_response(
    store: &IdempotencyStore,
    lock_guard: &mut IdempotencyProcessingGuard,
    scoped_key: &str,
    owner_token: &str,
    body_hash: String,
    response: Response,
) -> Response {
    let status_code = response.status().as_u16();
    let cached_headers = collect_cacheable_headers(response.headers());

    let (parts, body) = response.into_parts();
    let default_resp_limit = default_body_limit_bytes();
    let max_body_bytes = syathir_core::env_parse("IDEMPOTENCY_MAX_BODY_BYTES", default_resp_limit)
        .unwrap_or(default_resp_limit);
    let Ok(body_bytes) = axum::body::to_bytes(body, max_body_bytes).await else {
        lock_guard.completed = true;
        if (500..=599).contains(&status_code) {
            store.clear_if_owner(scoped_key, owner_token).await;
        } else {
            // Mutation already succeeded downstream: record completion with empty body
            // so retries never double-execute the side effect.
            let mut marker_headers = cached_headers;
            marker_headers.push(("idempotency-body-omitted".to_string(), "true".to_string()));
            store
                .complete_with_hash(
                    scoped_key,
                    Some(body_hash),
                    status_code,
                    marker_headers,
                    Bytes::new(),
                )
                .await;
        }
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to buffer response body for idempotency",
        )
            .into_response();
    };

    if (500..=599).contains(&status_code) || matches!(status_code, 401 | 403 | 408 | 429) {
        lock_guard.completed = true;
        store.clear_if_owner(scoped_key, owner_token).await;
        let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
        final_resp
            .headers_mut()
            .insert("idempotency-status", HeaderValue::from_static("bypassed"));
        return final_resp;
    }

    lock_guard.completed = true;
    store
        .complete_with_hash(
            scoped_key,
            Some(body_hash),
            status_code,
            cached_headers,
            body_bytes.clone(),
        )
        .await;

    let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
    final_resp
        .headers_mut()
        .insert("idempotency-status", HeaderValue::from_static("saved"));
    final_resp
}

struct IdempotencyProcessingGuard {
    store: IdempotencyStore,
    key: String,
    owner: String,
    completed: bool,
}

impl Drop for IdempotencyProcessingGuard {
    fn drop(&mut self) {
        // Only clear the processing lock when unwinding from a panic.
        // On normal future cancellation (e.g. client disconnect or timeout), the downstream
        // handler may have already committed its mutation; clearing the lock would let a
        // retry double-execute it, so rely on the bounded processing TTL instead.
        if !self.completed && std::thread::panicking() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let store = self.store.clone();
                let key = self.key.clone();
                let owner = self.owner.clone();
                handle.spawn(async move {
                    store.clear_if_owner(&key, &owner).await;
                });
            }
        }
    }
}
