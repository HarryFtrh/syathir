//! HTTP test helpers — `acting_as`, `post_json`, `assert_json`.

#![forbid(unsafe_code)]

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use axum::Extension;
use axum::Router;
use serde::Serialize;
use serde_json::Value;
use syathir_auth::{CurrentUser, User};
use tower::ServiceExt;

/// In-process HTTP client over an Axum [`Router`] (no TCP).
#[derive(Clone)]
pub struct TestClient {
    router: Router,
    acting_as: Option<User>,
    bearer: Option<String>,
    headers: Vec<(String, String)>,
}

impl TestClient {
    pub fn new(router: Router) -> Self {
        Self {
            router,
            acting_as: None,
            bearer: None,
            headers: Vec::new(),
        }
    }

    /// Act as this user — injects [`CurrentUser`].
    pub fn acting_as(mut self, user: User) -> Self {
        self.acting_as = Some(user);
        self
    }

    pub fn guest(mut self) -> Self {
        self.acting_as = None;
        self.bearer = None;
        self.headers.clear();
        self
    }

    /// Send `Authorization: Bearer …`.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.bearer = Some(token.into());
        self
    }

    /// Attach arbitrary HTTP header to subsequent requests.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Attach a Cookie header to subsequent requests.
    pub fn with_cookie(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let cookie_val = format!("{}={}", name.into(), value.into());
        self.with_header("cookie", cookie_val)
    }

    fn router_with_auth(&self) -> Router {
        let current = CurrentUser(self.acting_as.clone());
        let mut r = self.router.clone().layer(Extension(current));
        if let Some(ref user) = self.acting_as {
            if !user.scopes.is_empty() {
                let mut iso = syathir_auth::IsolationScopes::new();
                for (k, v) in &user.scopes {
                    iso.push(k, v);
                }
                r = r.layer(Extension(iso));
            }
        }
        r
    }

    pub async fn get(&self, path: &str) -> TestResponse {
        self.request(Method::GET, path, None).await
    }

    /// Perform a bare HTTP POST request without a request body.
    pub async fn post(&self, path: &str) -> TestResponse {
        self.request(Method::POST, path, None).await
    }

    pub async fn post_json(&self, path: &str, body: &impl Serialize) -> TestResponse {
        let bytes = serde_json::to_vec(body).expect("serialize body");
        self.request(Method::POST, path, Some(bytes)).await
    }

    pub async fn put_json(&self, path: &str, body: &impl Serialize) -> TestResponse {
        let bytes = serde_json::to_vec(body).expect("serialize body");
        self.request(Method::PUT, path, Some(bytes)).await
    }

    pub async fn patch_json(&self, path: &str, body: &impl Serialize) -> TestResponse {
        let bytes = serde_json::to_vec(body).expect("serialize body");
        self.request(Method::PATCH, path, Some(bytes)).await
    }

    pub async fn delete(&self, path: &str) -> TestResponse {
        self.request(Method::DELETE, path, None).await
    }

    async fn request(&self, method: Method, path: &str, body: Option<Vec<u8>>) -> TestResponse {
        let mut builder = Request::builder().method(method).uri(path);
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        if let Some(token) = &self.bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        for (name, val) in &self.headers {
            builder = builder.header(name.as_str(), val.as_str());
        }
        let req = builder
            .body(Body::from(body.unwrap_or_default()))
            .expect("build request");

        let response = self
            .router_with_auth()
            .oneshot(req)
            .await
            .expect("router oneshot");

        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap_or_else(|_| Bytes::new());

        TestResponse {
            status,
            headers,
            body,
        }
    }
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Bytes,
}

impl TestResponse {
    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    pub fn assert_ok(&self) -> &Self {
        assert!(
            self.status.is_success(),
            "expected 2xx, got {} body={}",
            self.status,
            String::from_utf8_lossy(&self.body)
        );
        self
    }

    pub fn assert_status(&self, expected: StatusCode) -> &Self {
        assert_eq!(
            self.status,
            expected,
            "body={}",
            String::from_utf8_lossy(&self.body)
        );
        self
    }

    /// Assert that status is 201 Created.
    pub fn assert_created(&self) -> &Self {
        self.assert_status(StatusCode::CREATED)
    }

    /// Assert that status is 204 No Content.
    pub fn assert_no_content(&self) -> &Self {
        self.assert_status(StatusCode::NO_CONTENT)
    }

    /// Assert that status is 400 Bad Request.
    pub fn assert_bad_request(&self) -> &Self {
        self.assert_status(StatusCode::BAD_REQUEST)
    }

    /// Assert that status is 401 Unauthorized.
    pub fn assert_unauthorized(&self) -> &Self {
        self.assert_status(StatusCode::UNAUTHORIZED)
    }

    /// Assert that status is 403 Forbidden.
    pub fn assert_forbidden(&self) -> &Self {
        self.assert_status(StatusCode::FORBIDDEN)
    }

    /// Assert that status is 404 Not Found.
    pub fn assert_not_found(&self) -> &Self {
        self.assert_status(StatusCode::NOT_FOUND)
    }

    /// Assert that status is 422 Unprocessable Entity.
    pub fn assert_unprocessable(&self) -> &Self {
        self.assert_status(StatusCode::UNPROCESSABLE_ENTITY)
    }

    pub fn assert_json(&self, expected: Value) -> &Self {
        let got = self.json();
        assert_eq!(got, expected, "json mismatch");
        self
    }

    pub fn assert_json_path(&self, path: &str, expected: &Value) -> &Self {
        let got = self.json();
        let mut cur = &got;
        for part in path.split('.').filter(|p| !p.is_empty()) {
            let next = match cur {
                Value::Array(arr) => part.parse::<usize>().ok().and_then(|i| arr.get(i)),
                _ => cur.get(part),
            };
            cur = next
                .unwrap_or_else(|| panic!("missing json path `{path}` at `{part}` in {got}"));
        }
        assert_eq!(cur, expected, "path `{path}`");
        self
    }

    /// Assert that the response JSON path does NOT exist.
    pub fn assert_json_missing(&self, path: &str) -> &Self {
        let got = self.json();
        let mut cur = Some(&got);
        for part in path.split('.').filter(|p| !p.is_empty()) {
            cur = cur.and_then(|c| match c {
                Value::Array(arr) => part.parse::<usize>().ok().and_then(|i| arr.get(i)),
                _ => c.get(part),
            });
        }
        assert!(
            cur.is_none(),
            "expected json path `{path}` to be missing, but found: {:?}",
            cur.unwrap()
        );
        self
    }

    /// Assert that response header matches expected string value.
    pub fn assert_header(&self, key: &str, expected: &str) -> &Self {
        let val = self
            .headers
            .get(key)
            .unwrap_or_else(|| panic!("missing header `{key}` in response"));
        assert_eq!(
            val.to_str().unwrap_or(""),
            expected,
            "header `{key}` mismatch"
        );
        self
    }

    /// Assert that response is a redirect (3xx) to the expected location.
    pub fn assert_redirect(&self, expected_location: &str) -> &Self {
        assert!(
            self.status.is_redirection(),
            "expected redirection status, got {}",
            self.status
        );
        self.assert_header("location", expected_location)
    }

    /// Assert that the response body text contains `needle`.
    pub fn assert_see(&self, needle: &str) -> &Self {
        let text = self.text();
        assert!(
            text.contains(needle),
            "expected response to contain `{needle}`, but body was:\n{text}"
        );
        self
    }

    /// Assert that the response body text does NOT contain `needle`.
    pub fn assert_dont_see(&self, needle: &str) -> &Self {
        let text = self.text();
        assert!(
            !text.contains(needle),
            "expected response NOT to contain `{needle}`, but it was found in:\n{text}"
        );
        self
    }

    /// Dump response status, headers, and body to stdout for debugging (matches Laravel `$response->dump()`).
    pub fn dump(&self) -> &Self {
        println!("=== Response Dump ===");
        println!("Status: {}", self.status);
        println!("Headers:");
        for (k, v) in &self.headers {
            println!("  {k}: {}", v.to_str().unwrap_or("<binary>"));
        }
        println!("Body:\n{}", self.text());
        println!("=====================");
        self
    }
}

/// Helper providing automatic transaction isolation and rollback per test case,
/// plus single-connection in-memory SQLite sandboxing for HTTP `TestClient` integration tests.
///
/// # Usage Patterns
/// - **Repository / Service unit tests (`DatabaseTransactions::run`)**: Wraps the closure in a
///   `sea_orm::DatabaseTransaction` that is automatically rolled back on drop (never committed).
///   Pass `&tx` to any SeaORM query or repository accepting `impl ConnectionTrait`.
/// - **Full HTTP `TestClient` integration tests (`DatabaseTransactions::in_memory_db`)**: Because
///   HTTP handlers extract `State<Db>` (`DatabaseConnection`) from the Axum router rather than a
///   borrowed transaction, use `DatabaseTransactions::in_memory_db().await` to create an isolated,
///   single-connection (`max_connections = 1`) in-memory SQLite pool dedicated to that test case.
#[cfg(feature = "database")]
pub struct DatabaseTransactions;

#[cfg(feature = "database")]
impl DatabaseTransactions {
    /// Execute a test closure inside an isolated database transaction that is automatically rolled back.
    ///
    /// Any inserts, updates, or deletes executed on `tx` within `test_fn` will be completely
    /// discarded upon closure return, ensuring tests never pollute the shared database.
    pub async fn run<F, Fut, T>(db: &sea_orm::DatabaseConnection, test_fn: F) -> T
    where
        F: FnOnce(sea_orm::DatabaseTransaction) -> Fut,
        Fut: std::future::Future<Output = T>,
    {
        use sea_orm::TransactionTrait;
        let tx = db
            .begin()
            .await
            .expect("Failed to begin isolated test database transaction");
        let result = test_fn(tx).await;
        // Dropping tx rolls back the transaction automatically without committing
        result
    }

    /// Create a completely isolated, single-connection (`max_connections = 1`) in-memory SQLite
    /// `DatabaseConnection` suitable for passing into `AppState` / `TestClient` HTTP router tests.
    pub async fn in_memory_db() -> sea_orm::DatabaseConnection {
        let mut opts = sea_orm::ConnectOptions::new("sqlite::memory:");
        opts.max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        sea_orm::Database::connect(opts)
            .await
            .expect("Failed to connect isolated in-memory SQLite test database")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::Json;
    use serde_json::json;
    use syathir_auth::{bearer_auth, AuthUser};

    async fn whoami(AuthUser(user): AuthUser) -> Json<serde_json::Value> {
        Json(json!({ "email": user.email }))
    }

    async fn echo(Json(v): Json<Value>) -> Json<Value> {
        Json(v)
    }

    async fn ping() -> Json<Value> {
        Json(json!({ "pong": true }))
    }

    #[tokio::test]
    async fn acting_as_injects_user() {
        let router = Router::new()
            .route("/me", get(whoami))
            .layer(axum::middleware::from_fn(bearer_auth));
        // Note: without Auth extension, bearer won't resolve; acting_as sets CurrentUser
        // before middleware — middleware preserves injected CurrentUser when no Bearer.
        let client = TestClient::new(router).acting_as(User::new(9, "t@x.com", "T"));
        client
            .get("/me")
            .await
            .assert_ok()
            .assert_json_path("email", &json!("t@x.com"));
    }

    #[tokio::test]
    async fn post_json_roundtrip() {
        let router = Router::new().route("/echo", post(echo));
        let client = TestClient::new(router);
        client
            .post_json("/echo", &json!({ "a": 1 }))
            .await
            .assert_ok()
            .assert_json(json!({ "a": 1 }));
    }

    #[tokio::test]
    async fn patch_json_roundtrip() {
        use axum::routing::patch;
        let router = Router::new().route("/echo", patch(echo));
        let client = TestClient::new(router);
        client
            .patch_json("/echo", &json!({ "patched": true }))
            .await
            .assert_ok()
            .assert_json(json!({ "patched": true }));
    }

    #[tokio::test]
    async fn get_and_assert_json() {
        let router = Router::new().route("/ping", get(ping));
        TestClient::new(router)
            .get("/ping")
            .await
            .assert_ok()
            .assert_json(json!({ "pong": true }));
    }

    #[tokio::test]
    async fn assert_json_path_supports_array_indices() {
        let router = Router::new().route("/echo", post(echo));
        TestClient::new(router)
            .post_json("/echo", &json!({ "items": [{ "name": "first" }, { "name": "second" }] }))
            .await
            .assert_ok()
            .assert_json_path("items.1.name", &json!("second"));
    }

    #[tokio::test]
    async fn test_laravel_style_assertions_and_dump() {
        let router = Router::new()
            .route("/redirect", get(|| async {
                axum::response::Redirect::to("/dashboard")
            }))
            .route("/html", get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<h1>Welcome to Syathir</h1>",
                )
            }));

        let client = TestClient::new(router);

        // Test redirect assertion
        client
            .get("/redirect")
            .await
            .dump()
            .assert_redirect("/dashboard");

        // Test see / dont_see assertions and headers
        client
            .get("/html")
            .await
            .assert_ok()
            .assert_header("content-type", "text/html; charset=utf-8")
            .assert_see("Welcome to Syathir")
            .assert_dont_see("Laravel");
    }

    #[tokio::test]
    async fn test_assert_json_missing() {
        let router = Router::new().route("/ping", get(ping));
        TestClient::new(router)
            .get("/ping")
            .await
            .assert_ok()
            .assert_json_missing("non_existent_field");
    }

    #[tokio::test]
    async fn test_status_convenience_assertions_and_cookies() {
        let router = Router::new()
            .route("/created", post(|| async { StatusCode::CREATED }))
            .route("/no-content", get(|| async { StatusCode::NO_CONTENT }))
            .route("/bad-req", get(|| async { StatusCode::BAD_REQUEST }))
            .route("/unauth", get(|| async { StatusCode::UNAUTHORIZED }))
            .route("/forbid", get(|| async { StatusCode::FORBIDDEN }))
            .route("/notfound", get(|| async { StatusCode::NOT_FOUND }))
            .route("/unproc", get(|| async { StatusCode::UNPROCESSABLE_ENTITY }))
            .route("/cookie-check", get(|headers: axum::http::HeaderMap| async move {
                let cookie = headers.get("cookie").and_then(|v| v.to_str().ok()).unwrap_or("");
                Json(json!({ "cookie": cookie }))
            }));

        let client = TestClient::new(router);
        client.post("/created").await.assert_created();
        client.get("/no-content").await.assert_no_content();
        client.get("/bad-req").await.assert_bad_request();
        client.get("/unauth").await.assert_unauthorized();
        client.get("/forbid").await.assert_forbidden();
        client.get("/notfound").await.assert_not_found();
        client.get("/unproc").await.assert_unprocessable();

        client
            .with_cookie("session_id", "xyz123")
            .get("/cookie-check")
            .await
            .assert_ok()
            .assert_json_path("cookie", &json!("session_id=xyz123"));
    }
}
