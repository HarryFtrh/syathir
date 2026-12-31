use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

use super::context::ScopeContext;
use super::marker::ScopeMarker;
use syathir_core::scope::IsolationScopes;

fn find_query_param(query: &str, target_key: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut parts = pair.splitn(2, '=');
        let (Some(raw_k), raw_v) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(decoded_k) = urlencoding::decode(raw_k) else {
            continue;
        };
        if decoded_k == target_key {
            // Fail closed on HTTP Parameter Pollution (duplicate occurrences of the target key).
            if found.is_some() {
                return None;
            }
            let raw_v = raw_v?;
            let decoded_v = urlencoding::decode(raw_v).ok()?;
            let trimmed = decoded_v.trim();
            if trimmed.is_empty() {
                return None;
            }
            found = Some(trimmed.to_string());
        }
    }
    found
}

/// `QueryScope` type for query.
pub struct QueryScope;

impl QueryScope {
    pub async fn inject<M: ScopeMarker>(
        mut req: Request,
        next: Next,
        param_name: &'static str,
    ) -> Response {
        let val = req
            .uri()
            .query()
            .and_then(|q| find_query_param(q, param_name));

        if let Some(scope_val) = val {
            let already_scoped = req.extensions().get::<ScopeContext<M>>().is_some()
                || req
                    .extensions()
                    .get::<IsolationScopes>()
                    .is_some_and(|iso| iso.get(M::SCOPE_NAME).is_some());
            if !already_scoped {
                req.extensions_mut()
                    .insert(ScopeContext::<M>::new(&scope_val));

                let mut iso = req
                    .extensions()
                    .get::<IsolationScopes>()
                    .cloned()
                    .unwrap_or_default();
                iso.push(M::SCOPE_NAME, &scope_val);
                req.extensions_mut().insert(iso);
            }
        }

        next.run(req).await
    }
}

pub async fn query_scope_middleware(
    mut req: Request,
    next: Next,
    param_name: String,
    scope_name: String,
) -> Response {
    let val = req
        .uri()
        .query()
        .and_then(|q| find_query_param(q, &param_name));

    if let Some(scope_val) = val {
        let already_typed = super::has_typed_scope_context(&req, &scope_name);
        let mut iso = req
            .extensions()
            .get::<IsolationScopes>()
            .cloned()
            .unwrap_or_default();
        // Never allow untrusted query parameters to overwrite an already-established
        // scope (e.g. from subdomain, JWT/auth, or trusted header middleware).
        if !already_typed && iso.get(&scope_name).is_none() {
            iso.push(&scope_name, &scope_val);
            super::insert_typed_scope_context(&mut req, scope_name.as_str(), &scope_val);
            req.extensions_mut().insert(iso);
        }
    }

    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::marker::TenantScope;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn query_scope_cannot_overwrite_authenticated_isolation_scope() {
        let app = Router::new()
            .route(
                "/items",
                get(|req: Request| async move {
                    req.extensions()
                        .get::<IsolationScopes>()
                        .and_then(|iso| iso.get("tenant"))
                        .unwrap_or("none")
                        .to_string()
                }),
            )
            .layer(axum::middleware::from_fn(|req, next| {
                QueryScope::inject::<TenantScope>(req, next, "tenant_id")
            }));

        let mut req = axum::http::Request::builder()
            .uri("/items?tenant_id=victim")
            .body(axum::body::Body::empty())
            .unwrap();
        let mut auth_scopes = IsolationScopes::new();
        auth_scopes.push("tenant", "attacker");
        req.extensions_mut().insert(auth_scopes);

        let res = app.oneshot(req).await.unwrap();
        let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        assert_eq!(body.as_ref(), b"attacker");
    }

    #[tokio::test]
    async fn query_scope_rejects_duplicate_hpp_and_preserves_existing_typed_scope() {
        assert_eq!(
            find_query_param("tenant_id=a&tenant_id=b", "tenant_id"),
            None
        );
        assert_eq!(
            find_query_param("tenant%5Fid=a&tenant_id=b", "tenant_id"),
            None
        );
        assert_eq!(
            find_query_param("tenant_id=org%2D42", "tenant_id"),
            Some("org-42".to_string())
        );

        let app = Router::new()
            .route(
                "/items",
                get(|req: Request| async move {
                    req.extensions()
                        .get::<ScopeContext<TenantScope>>()
                        .map_or_else(|| "none".to_string(), |s| s.id().to_string())
                }),
            )
            .layer(axum::middleware::from_fn(|req, next| {
                query_scope_middleware(req, next, "tenant_id".into(), "tenant".into())
            }));

        // Duplicate query params must fail closed (no scope inserted).
        let req_hpp = axum::http::Request::builder()
            .uri("/items?tenant_id=a&tenant_id=b")
            .body(axum::body::Body::empty())
            .unwrap();
        let res_hpp = app.clone().oneshot(req_hpp).await.unwrap();
        let body_hpp = axum::body::to_bytes(res_hpp.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body_hpp.as_ref(), b"none");

        // Pre-existing typed ScopeContext<TenantScope> must not be overwritten.
        let mut req_existing = axum::http::Request::builder()
            .uri("/items?tenant_id=victim")
            .body(axum::body::Body::empty())
            .unwrap();
        req_existing
            .extensions_mut()
            .insert(ScopeContext::<TenantScope>::new("trusted-tenant"));
        let res_existing = app.oneshot(req_existing).await.unwrap();
        let body_existing = axum::body::to_bytes(res_existing.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body_existing.as_ref(), b"trusted-tenant");
    }
}
