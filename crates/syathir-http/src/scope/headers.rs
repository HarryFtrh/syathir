use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

use super::context::ScopeContext;
use super::marker::ScopeMarker;
use syathir_core::scope::IsolationScopes;

/// `ServiceMeshScope` type for headers.
pub struct ServiceMeshScope;

impl ServiceMeshScope {
    pub async fn inject<M: ScopeMarker>(
        mut req: Request,
        next: Next,
        header_name: &'static str,
    ) -> Response {
        if !super::is_trusted_scope_peer(&req, None) {
            return next.run(req).await;
        }
        // Never let transport headers overwrite scopes already established by bearer_auth.
        if req
            .extensions()
            .get::<syathir_core::AuthEvaluated>()
            .is_some()
        {
            return next.run(req).await;
        }

        let mut hdr_iter = req.headers().get_all(header_name).iter();
        let id = match (hdr_iter.next(), hdr_iter.next()) {
            // Reject ambiguous duplicate scope headers.
            (Some(v), None) => v
                .to_str()
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        };

        if let Some(scope_id) = id {
            req.extensions_mut()
                .insert(ScopeContext::<M>::new(&scope_id));

            let mut iso = req
                .extensions()
                .get::<IsolationScopes>()
                .cloned()
                .unwrap_or_default();
            iso.push(M::SCOPE_NAME, &scope_id);
            req.extensions_mut().insert(iso);
        }

        next.run(req).await
    }
}

/// `TrustedScopeHeaders` type for headers.
#[derive(Clone, Debug, Default)]
pub struct TrustedScopeHeaders {
    pub mappings: Vec<(String, String)>,

    pub trusted_proxies: Option<Vec<String>>,
}

impl TrustedScopeHeaders {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(mut self, header_name: impl Into<String>, scope_name: impl Into<String>) -> Self {
        self.mappings.push((header_name.into(), scope_name.into()));
        self
    }

    pub fn with_trusted_proxies(mut self, proxies: Vec<String>) -> Self {
        self.trusted_proxies = Some(proxies);
        self
    }

    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        let mappings = pairs
            .iter()
            .map(|(h, s)| (h.to_string(), s.to_string()))
            .collect();
        Self {
            mappings,
            trusted_proxies: None,
        }
    }
}

pub async fn trusted_headers_scope_middleware(
    mut req: Request,
    next: Next,
    config: TrustedScopeHeaders,
) -> Response {
    if !super::is_trusted_scope_peer(&req, config.trusted_proxies.as_deref()) {
        return next.run(req).await;
    }
    // Never let transport headers overwrite scopes already established by bearer_auth.
    if req
        .extensions()
        .get::<syathir_core::AuthEvaluated>()
        .is_some()
    {
        return next.run(req).await;
    }

    let mut iso = req
        .extensions()
        .get::<IsolationScopes>()
        .cloned()
        .unwrap_or_default();

    let matched: Vec<(String, String)> = config
        .mappings
        .iter()
        .filter_map(|(header_name, scope_name)| {
            let mut hdr_iter = req.headers().get_all(header_name.as_str()).iter();
            match (hdr_iter.next(), hdr_iter.next()) {
                // Reject ambiguous duplicate scope headers.
                (Some(v), None) => v
                    .to_str()
                    .ok()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|val| (scope_name.clone(), val.to_string())),
                _ => None,
            }
        })
        .collect();

    for (scope_name, val) in &matched {
        iso.push(scope_name, val);
        super::insert_typed_scope_context(&mut req, scope_name.as_str(), val);
    }

    req.extensions_mut().insert(iso);
    next.run(req).await
}
