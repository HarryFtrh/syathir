use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

use super::context::ScopeContext;
use super::marker::ScopeMarker;
use syathir_core::scope::IsolationScopes;

fn find_query_param(query: &str, target_key: &str) -> Option<String> {
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            if k == target_key {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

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
        let mut iso = req
            .extensions()
            .get::<IsolationScopes>()
            .cloned()
            .unwrap_or_default();
        // Never allow untrusted query parameters to overwrite an already-established
        // scope (e.g. from subdomain, JWT/auth, or trusted header middleware).
        if iso.get(&scope_name).is_none() {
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
}
