//! Query parameter scope injection for webhooks and dev environments without JWT.
//!
//! # Security Warning
//! Query parameter scoping should only be enabled on dedicated webhook endpoints or in
//! non-production development environments.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

use super::context::ScopeContext;
use super::marker::{
    BranchScope, LocationScope, OrganizationScope, ScopeMarker, TenantScope, WorkspaceScope,
};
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

/// Query parameter scope injection helper.
pub struct QueryScope;

impl QueryScope {
    /// Inject a scope from a URI query parameter into extensions as `ScopeContext<M>`.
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
            // Never overwrite an already-established scope (e.g. from verified JWT/subdomain) via query params.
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

/// Middleware that injects scope from a query parameter.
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
        iso.push(&scope_name, &scope_val);

        match scope_name.as_str() {
            TenantScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<TenantScope>::new(&scope_val));
            }
            LocationScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<LocationScope>::new(&scope_val));
            }
            OrganizationScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<OrganizationScope>::new(&scope_val));
            }
            BranchScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<BranchScope>::new(&scope_val));
            }
            WorkspaceScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<WorkspaceScope>::new(&scope_val));
            }
            _ => {}
        }

        req.extensions_mut().insert(iso);
    }

    next.run(req).await
}
