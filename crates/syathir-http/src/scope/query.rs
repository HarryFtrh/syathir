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

            if req.extensions().get::<ScopeContext<M>>().is_none() {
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
