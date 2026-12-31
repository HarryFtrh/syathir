use async_graphql::{ObjectType, Schema, SchemaBuilder, SubscriptionType};
use async_graphql_axum::{GraphQLRequest, GraphQLResponse};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use axum::{Extension, Router};
use syathir_core::scope::IsolationScopes;

pub use async_graphql;
pub use async_graphql_axum;

/// Production-hardened configuration for Syathir's opt-in GraphQL transport.
///
/// Defaults are fail-closed for production:
/// - `max_depth = 10` (prevents deeply nested query DoS)
/// - `max_complexity = 200` (prevents query amplification DoS)
/// - `max_body_bytes = 1 MiB` (prevents oversized GraphQL payload OOM)
/// - `playground_enabled = false` (returns `404` on `GET` unless explicitly enabled)
/// - `introspection_enabled = false` (schema introspection disabled unless explicitly enabled)
#[derive(Debug, Clone)]
pub struct GraphQlConfig {
    pub max_depth: usize,
    pub max_complexity: usize,
    pub max_body_bytes: usize,
    pub playground_enabled: bool,
    pub introspection_enabled: bool,
    pub endpoint_path: String,
}

impl Default for GraphQlConfig {
    fn default() -> Self {
        Self {
            max_depth: 10,
            max_complexity: 200,
            max_body_bytes: 1024 * 1024,
            playground_enabled: false,
            introspection_enabled: false,
            endpoint_path: "/graphql".to_string(),
        }
    }
}

impl GraphQlConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth.clamp(1, 64);
        self
    }

    pub fn max_complexity(mut self, complexity: usize) -> Self {
        self.max_complexity = complexity.clamp(1, 10_000);
        self
    }

    pub fn max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes.clamp(1024, 16 * 1024 * 1024);
        self
    }

    pub fn playground(mut self, enabled: bool) -> Self {
        self.playground_enabled = enabled;
        self
    }

    pub fn introspection(mut self, enabled: bool) -> Self {
        self.introspection_enabled = enabled;
        self
    }

    pub fn endpoint_path(mut self, path: impl Into<String>) -> Self {
        self.endpoint_path = path.into();
        self
    }
}

/// Applies Syathir's fail-closed security & DoS limits (`max_depth`, `max_complexity`,
/// and `introspection_enabled`) to an [`async_graphql::SchemaBuilder`].
pub fn apply_graphql_limits<Q, M, S>(
    builder: SchemaBuilder<Q, M, S>,
    config: &GraphQlConfig,
) -> SchemaBuilder<Q, M, S>
where
    Q: ObjectType + 'static,
    M: ObjectType + 'static,
    S: SubscriptionType + 'static,
{
    let builder = builder
        .limit_depth(config.max_depth.clamp(1, 64))
        .limit_complexity(config.max_complexity.clamp(1, 10_000));
    if config.introspection_enabled {
        builder
    } else {
        builder.disable_introspection()
    }
}

struct GraphQlState<Q, M, S> {
    schema: Schema<Q, M, S>,
    config: GraphQlConfig,
}

impl<Q, M, S> Clone for GraphQlState<Q, M, S> {
    fn clone(&self) -> Self {
        Self {
            schema: self.schema.clone(),
            config: self.config.clone(),
        }
    }
}

async fn graphql_execute<Q, M, S>(
    State(st): State<GraphQlState<Q, M, S>>,
    scopes: Option<Extension<IsolationScopes>>,
    req: GraphQLRequest,
) -> impl IntoResponse
where
    Q: ObjectType + 'static,
    M: ObjectType + 'static,
    S: SubscriptionType + 'static,
{
    let mut inner = req.into_inner();
    if let Some(Extension(isolation_scopes)) = scopes {
        inner = inner.data(isolation_scopes);
    }
    let resp: GraphQLResponse = st.schema.execute(inner).await.into();
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        resp,
    )
}

async fn graphql_playground<Q, M, S>(State(st): State<GraphQlState<Q, M, S>>) -> impl IntoResponse {
    if !st.config.playground_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let html = async_graphql::http::GraphiQLSource::build()
        .endpoint(&st.config.endpoint_path)
        .finish();
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Html(html),
    )
        .into_response()
}

/// Builds an Axum [`Router`] directly from an [`async_graphql::SchemaBuilder`],
/// automatically applying all fail-closed limits (`max_depth`, `max_complexity`,
/// `introspection_enabled`) from `config` so limits cannot be accidentally bypassed.
pub fn build_graphql_router<Q, M, S>(
    builder: SchemaBuilder<Q, M, S>,
    config: GraphQlConfig,
) -> Router
where
    Q: ObjectType + 'static,
    M: ObjectType + 'static,
    S: SubscriptionType + 'static,
{
    let schema = apply_graphql_limits(builder, &config).finish();
    graphql_router(schema, config)
}

/// Builds an Axum [`Router`] serving GraphQL on `/` (mount via `.nest("/graphql", ...)`).
///
/// Prefer [`build_graphql_router`] (or call [`apply_graphql_limits`] on your `SchemaBuilder`
/// before `.finish()`) so `max_depth`, `max_complexity`, and `introspection_enabled` are enforced.
///
/// Enforces `max_body_bytes`, sets `Cache-Control: no-store`, propagates Syathir
/// [`IsolationScopes`] into GraphQL resolver context (`ctx.data_opt::<IsolationScopes>()`),
/// and fails closed (`404`) on `GET` when `playground_enabled == false`.
pub fn graphql_router<Q, M, S>(schema: Schema<Q, M, S>, config: GraphQlConfig) -> Router
where
    Q: ObjectType + 'static,
    M: ObjectType + 'static,
    S: SubscriptionType + 'static,
{
    let max_body = config.max_body_bytes.clamp(1024, 16 * 1024 * 1024);
    let state = GraphQlState { schema, config };
    Router::new()
        .route(
            "/",
            get(graphql_playground::<Q, M, S>).post(graphql_execute::<Q, M, S>),
        )
        .layer(DefaultBodyLimit::max(max_body))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_graphql::{Context, EmptyMutation, EmptySubscription, Object};
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    struct Node;
    #[Object]
    impl Node {
        async fn label(&self) -> &str {
            "leaf"
        }
        async fn child(&self) -> Self {
            Self
        }
    }

    struct QueryRoot;
    #[Object]
    impl QueryRoot {
        async fn ping(&self) -> &str {
            "pong"
        }
        async fn tenant(&self, ctx: &Context<'_>) -> Option<String> {
            ctx.data_opt::<IsolationScopes>()
                .and_then(|s| s.get("tenant").map(ToString::to_string))
        }
        async fn node(&self) -> Node {
            Node
        }
    }

    #[tokio::test]
    async fn graphql_router_executes_propagates_scopes_and_enforces_limits() {
        let cfg = GraphQlConfig::new().max_depth(2);
        let schema = apply_graphql_limits(
            Schema::build(QueryRoot, EmptyMutation, EmptySubscription),
            &cfg,
        )
        .finish();
        let router = graphql_router(schema, cfg);

        // Playground is fail-closed (404) by default.
        let get_resp = router
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::NOT_FOUND);

        // Valid query with IsolationScopes extension propagated to resolver.
        let mut scopes = IsolationScopes::new();
        scopes.0.push(("tenant".into(), "t-99".into()));
        let mut req = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"query":"{ ping tenant }"}"#))
            .unwrap();
        req.extensions_mut().insert(scopes);
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 65_536)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["data"]["ping"], "pong");
        assert_eq!(json["data"]["tenant"], "t-99");

        // Deeply nested query exceeding max_depth=2 must return a GraphQL error.
        let deep_req = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"query":"{ node { child { child { label } } } }"}"#,
            ))
            .unwrap();
        let deep_resp = router.clone().oneshot(deep_req).await.unwrap();
        let deep_body = axum::body::to_bytes(deep_resp.into_body(), 65_536)
            .await
            .unwrap();
        let deep_json: serde_json::Value = serde_json::from_slice(&deep_body).unwrap();
        assert!(
            deep_json["errors"]
                .as_array()
                .is_some_and(|e| !e.is_empty()),
            "expected depth limit error, got: {deep_json}"
        );

        // Introspection is disabled by default.
        let intro_req = Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"query":"{ __schema { types { name } } }"}"#))
            .unwrap();
        let intro_resp = router.oneshot(intro_req).await.unwrap();
        let intro_body = axum::body::to_bytes(intro_resp.into_body(), 65_536)
            .await
            .unwrap();
        let intro_json: serde_json::Value = serde_json::from_slice(&intro_body).unwrap();
        assert!(
            intro_json["errors"]
                .as_array()
                .is_some_and(|e| !e.is_empty()),
            "expected introspection disabled error, got: {intro_json}"
        );
    }
}
