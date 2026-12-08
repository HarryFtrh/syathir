use axum::handler::Handler;
use axum::middleware::{self, Next};
use axum::{extract::Request, Router};
use tower::{Layer, Service};

pub use axum::routing::{
    any, delete, get, head, options, patch, post, put, trace, MethodFilter, MethodRouter, Route,
};

pub fn encode_path_segment(value: &str) -> String {
    urlencoding::encode(value).into_owned()
}

#[macro_export]
macro_rules! define_routes {
    (
        $vis:vis mod $mod_name:ident {
            $(
                $const_name:ident / $fn_name:ident => $pattern:literal $( ( $($param:ident : $ty:ty),* $(,)? ) )?;
            )*
        }
    ) => {
        $vis mod $mod_name {
            $(
                pub const $const_name: &str = $pattern;
                #[allow(dead_code)]
                pub fn $fn_name($($($param: $ty),*)?) -> String {
                    let _url = $pattern.to_string();
                    $(
                        $(
                            let _encoded = $crate::routing::encode_path_segment(&$param.to_string());
                            let _url = _url.replace(
                                concat!("{", stringify!($param), "}"),
                                &_encoded,
                            );
                        )*
                    )?
                    _url
                }
            )*
        }
    };
}

pub struct RouteGroup {
    prefix: String,
    router: Router,
    deferred_layers: Vec<Box<dyn FnOnce(Router) -> Router + Send>>,
}

impl Default for RouteGroup {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_prefix(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("/{trimmed}")
    }
}

impl RouteGroup {

    pub fn new() -> Self {
        Self {
            prefix: String::new(),
            router: Router::new(),
            deferred_layers: Vec::new(),
        }
    }

    pub fn prefix(prefix: &str) -> Self {
        Self {
            prefix: normalize_prefix(prefix),
            router: Router::new(),
            deferred_layers: Vec::new(),
        }
    }

    pub fn get<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, get(handler));
        self
    }

    pub fn post<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, post(handler));
        self
    }

    pub fn put<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, put(handler));
        self
    }

    pub fn patch<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, patch(handler));
        self
    }

    pub fn delete<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, delete(handler));
        self
    }

    pub fn route(mut self, path: &str, method_router: MethodRouter) -> Self {
        self.router = self.router.route(path, method_router);
        self
    }

    pub fn group<F>(mut self, prefix: &str, configure: F) -> Self
    where
        F: FnOnce(RouteGroup) -> RouteGroup,
    {
        let sub = configure(RouteGroup::prefix(prefix));
        self.router = self.router.merge(sub.into_router());
        self
    }

    pub fn resource(mut self, prefix: &str, router: Router) -> Self {
        let clean = normalize_prefix(prefix);
        if clean.is_empty() {
            self.router = self.router.merge(router);
        } else {
            self.router = self.router.nest(&clean, router);
        }
        self
    }

    pub fn nest(self, prefix: &str, router: Router) -> Self {
        self.resource(prefix, router)
    }

    pub fn merge(mut self, router: impl Into<Router>) -> Self {
        self.router = self.router.merge(router.into());
        self
    }

    pub fn crud<I, IT, S, ST, Sh, ShT, U, UT, D, DT>(
        self,
        prefix: &str,
        index: I,
        store: S,
        show: Sh,
        update: U,
        destroy: D,
    ) -> Self
    where
        I: axum::handler::Handler<IT, ()>,
        IT: 'static,
        S: axum::handler::Handler<ST, ()>,
        ST: 'static,
        Sh: axum::handler::Handler<ShT, ()>,
        ShT: 'static,
        U: axum::handler::Handler<UT, ()>,
        UT: 'static,
        D: axum::handler::Handler<DT, ()>,
        DT: 'static,
    {
        self.group(prefix, |g| {
            g.route("/", get(index).post(store))
                .route("/{id}", get(show).put(update).delete(destroy))
        })
    }

    pub fn middleware<F, Fut, Res>(mut self, f: F) -> Self
    where
        F: Fn(Request, Next) -> Fut + Clone + Send + Sync + 'static,
        Fut: std::future::Future<Output = Res> + Send + 'static,
        Res: axum::response::IntoResponse + 'static,
    {
        self.deferred_layers.push(Box::new(move |r: Router| {
            r.layer(middleware::from_fn(move |req: Request, next: Next| {
                let fut = f(req, next);
                async move { axum::response::IntoResponse::into_response(fut.await) }
            }))
        }));
        self
    }

    pub fn layer<L>(mut self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: axum::response::IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<std::convert::Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        self.deferred_layers.push(Box::new(move |r: Router| r.layer(layer)));
        self
    }

    pub fn require_permission(mut self, permission: &'static str) -> Self {
        self.deferred_layers.push(Box::new(move |r: Router| {
            r.layer(middleware::from_fn(move |req: Request, next: Next| async move {
                let allowed = req
                    .extensions()
                    .get::<GrantedPermissions>()
                    .is_some_and(|p| p.allows(permission));
                if !allowed {
                    return axum::response::IntoResponse::into_response(
                        crate::response::ApiError::forbidden(),
                    );
                }
                next.run(req).await
            }))
        }));
        self
    }

    pub fn require_any_permission(mut self, permissions: &'static [&'static str]) -> Self {
        self.deferred_layers.push(Box::new(move |r: Router| {
            r.layer(middleware::from_fn(move |req: Request, next: Next| async move {
                let allowed = req
                    .extensions()
                    .get::<GrantedPermissions>()
                    .is_some_and(|p| permissions.iter().any(|req_p| p.allows(req_p)));
                if !allowed {
                    return axum::response::IntoResponse::into_response(
                        crate::response::ApiError::forbidden(),
                    );
                }
                next.run(req).await
            }))
        }));
        self
    }

    pub fn into_router(mut self) -> Router {
        let mut r = self.router;
        for apply in self.deferred_layers.drain(..) {
            r = apply(r);
        }
        if self.prefix.is_empty() {
            r
        } else {
            Router::new().nest(&self.prefix, r)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GrantedPermissions(pub std::collections::HashSet<String>);

impl GrantedPermissions {
    pub fn all() -> Self {
        let mut set = std::collections::HashSet::new();
        set.insert("*".to_string());
        Self(set)
    }

    pub fn from_perms<I, S>(perms: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self(perms.into_iter().map(Into::into).collect())
    }

    pub fn allows(&self, required: &str) -> bool {
        self.0.contains("*") || self.0.contains(required)
    }
}

impl From<RouteGroup> for Router {
    fn from(group: RouteGroup) -> Self {
        group.into_router()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{Request, StatusCode};
    use axum::response::Response;
    use tower::ServiceExt;

    async fn ping() -> &'static str {
        "pong"
    }

    async fn add_header(req: Request<axum::body::Body>, next: Next) -> Response {
        let mut resp = next.run(req).await;
        resp.headers_mut()
            .insert("x-group-mw", axum::http::HeaderValue::from_static("ok"));
        resp
    }

    #[tokio::test]
    async fn route_group_prefix_nesting_and_middleware() {
        let router = RouteGroup::prefix("/api/v1")
            .get("/ping", ping)
            .group("/admin", |g| g.middleware(add_header).get("/check", ping))
            .into_router();

        let resp1 = router
            .clone()
            .oneshot(Request::builder().uri("/api/v1/ping").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        assert!(resp1.headers().get("x-group-mw").is_none());

        let resp2 = router
            .oneshot(Request::builder().uri("/api/v1/admin/check").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(resp2.headers().get("x-group-mw").unwrap(), "ok");
    }

    #[tokio::test]
    async fn route_group_require_permission_is_fail_closed() {
        let router = RouteGroup::prefix("/api/v1")
            .group("/hris", |g| g.require_permission("hris:read").get("/payslip", ping))
            .into_router();

        let unauth = router
            .clone()
            .oneshot(Request::builder().uri("/api/v1/hris/payslip").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::FORBIDDEN);

        let mut req_ok = Request::builder()
            .uri("/api/v1/hris/payslip")
            .body(axum::body::Body::empty())
            .unwrap();
        req_ok
            .extensions_mut()
            .insert(GrantedPermissions::from_perms(["hris:read"]));
        let ok_resp = router.oneshot(req_ok).await.unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
    }
}
