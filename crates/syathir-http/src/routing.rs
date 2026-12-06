//! Ergonomic routing primitives: Axum method routers + [`RouteGroup`] with prefix, nesting, and middleware.

use axum::handler::Handler;
use axum::middleware::{self, Next};
use axum::{extract::Request, Router};
use tower::{Layer, Service};

pub use axum::routing::{
    any, delete, get, head, options, patch, post, put, trace, MethodFilter, MethodRouter, Route,
};

/// Ergonomic Laravel/Adonis-style route group builder with prefix, nested `.group()`,
/// `.resource()`, `.middleware()`, and shorthand `.get/.post/.put/.patch/.delete` methods.
///
/// # Example
/// ```rust,ignore
/// use syathir::prelude::*;
///
/// pub fn api_routes() -> RouteGroup {
///     RouteGroup::prefix("/api/v1")
///         .get("/health", health_handler)
///         .group("/users", |g| {
///             g.get("/", list_users)
///              .post("/", create_user)
///              .get("/{id}", get_user)
///              .put("/{id}", update_user)
///              .delete("/{id}", delete_user)
///         })
/// }
/// ```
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
    /// Create a root route group with no URL prefix.
    pub fn new() -> Self {
        Self {
            prefix: String::new(),
            router: Router::new(),
            deferred_layers: Vec::new(),
        }
    }

    /// Create a route group mounted under a URL prefix (e.g. `"/api/v1"`).
    pub fn prefix(prefix: &str) -> Self {
        Self {
            prefix: normalize_prefix(prefix),
            router: Router::new(),
            deferred_layers: Vec::new(),
        }
    }

    /// Register a `GET` handler on this group.
    pub fn get<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, get(handler));
        self
    }

    /// Register a `POST` handler on this group.
    pub fn post<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, post(handler));
        self
    }

    /// Register a `PUT` handler on this group.
    pub fn put<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, put(handler));
        self
    }

    /// Register a `PATCH` handler on this group.
    pub fn patch<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, patch(handler));
        self
    }

    /// Register a `DELETE` handler on this group.
    pub fn delete<H, T>(mut self, path: &str, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.route(path, delete(handler));
        self
    }

    /// Register a custom [`MethodRouter`] on this group.
    pub fn route(mut self, path: &str, method_router: MethodRouter) -> Self {
        self.router = self.router.route(path, method_router);
        self
    }

    /// Nest a sub-group under a relative prefix (e.g. `.group("/admin", |g| ...)`).
    pub fn group<F>(mut self, prefix: &str, configure: F) -> Self
    where
        F: FnOnce(RouteGroup) -> RouteGroup,
    {
        let sub = configure(RouteGroup::prefix(prefix));
        self.router = self.router.merge(sub.into_router());
        self
    }

    /// Mount an existing [`Router`] as a REST resource under `prefix` (e.g. `"/products"`).
    pub fn resource(mut self, prefix: &str, router: Router) -> Self {
        let clean = normalize_prefix(prefix);
        if clean.is_empty() {
            self.router = self.router.merge(router);
        } else {
            self.router = self.router.nest(&clean, router);
        }
        self
    }

    /// Nest a raw Axum [`Router`] under `prefix`.
    pub fn nest(self, prefix: &str, router: Router) -> Self {
        self.resource(prefix, router)
    }

    /// Merge another [`Router`] or [`RouteGroup`] directly into this group.
    pub fn merge(mut self, router: impl Into<Router>) -> Self {
        self.router = self.router.merge(router.into());
        self
    }

    /// Register a standard 5-endpoint RESTful CRUD controller under `prefix` in one line:
    /// - `GET    {prefix}`      → `index`
    /// - `POST   {prefix}`      → `store`
    /// - `GET    {prefix}/{id}` → `show`
    /// - `PUT    {prefix}/{id}` → `update`
    /// - `DELETE {prefix}/{id}` → `destroy`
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

    /// Attach an async middleware function (`async fn(Request, Next) -> Response`) to all routes in this group.
    /// Order-independent: applies to every route in this group regardless of whether called before or after `.get/.post/...`.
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

    /// Attach any Tower [`Layer`] to all routes in this group (order-independent).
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

    /// Finalize this group into an Axum [`Router`], applying all deferred middleware/layers and its prefix.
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
}
