use std::collections::BTreeMap;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use axum::Extension;
use axum::Router;
use serde::Serialize;
use serde_json::Value;
use syathir_auth::{CurrentUser, User};
use tower::ServiceExt;

/// `TestClient` type for testing.
#[derive(Clone)]
pub struct TestClient {
    router: Router,
    acting_as: Option<User>,
    bearer: Option<String>,
    headers: Vec<(String, String)>,
    cookies: BTreeMap<String, String>,
}

impl TestClient {
    pub fn new(router: Router) -> Self {
        Self {
            router,
            acting_as: None,
            bearer: None,
            headers: Vec::new(),
            cookies: BTreeMap::new(),
        }
    }

    pub fn acting_as(mut self, user: User) -> Self {
        self.acting_as = Some(user);
        self
    }

    pub fn guest(mut self) -> Self {
        self.acting_as = None;
        self.bearer = None;
        self.headers.clear();
        self.cookies.clear();
        self
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.bearer = Some(token.into());
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let key = name.into();
        let val = value.into();
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(&key));
        self.headers.push((key, val));
        self
    }

    pub fn with_cookie(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.cookies.insert(name.into(), value.into());
        self
    }

    /// Captures all `Set-Cookie` values from a prior [`TestResponse`] into this client's cookie jar.
    pub fn with_cookies_from(mut self, resp: &TestResponse) -> Self {
        for (k, v) in resp.cookies() {
            self.cookies.insert(k, v);
        }
        self
    }

    /// Attaches matching default CSRF double-submit cookie and header.
    pub fn with_csrf(self, token: impl Into<String>) -> Self {
        self.with_csrf_named(
            syathir_core::config::DEFAULT_CSRF_COOKIE_NAME,
            syathir_core::config::DEFAULT_CSRF_HEADER_NAME,
            token,
        )
    }

    /// Attaches matching custom-named CSRF double-submit cookie and header.
    pub fn with_csrf_named(
        self,
        cookie_name: impl Into<String>,
        header_name: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        let t = token.into();
        self.with_cookie(cookie_name, t.clone())
            .with_header(header_name, t)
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

    /// Reads streaming SSE frames up to `max_bytes` or `timeout` without hanging on infinite streams.
    pub async fn get_sse(&self, path: &str, max_bytes: usize, timeout: Duration) -> TestResponse {
        let req = self.build_request(Method::GET, path, None);
        let response = self
            .router_with_auth()
            .oneshot(req)
            .await
            .expect("router oneshot");
        let status = response.status();
        let headers = response.headers().clone();
        let body = syathir_http::realtime::sse::collect_sse_bytes(
            response.into_body(),
            max_bytes,
            timeout,
        )
        .await;
        TestResponse {
            status,
            headers,
            body,
        }
    }

    fn build_request(&self, method: Method, path: &str, body: Option<Vec<u8>>) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(path);
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        if let Some(token) = &self.bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if !self.cookies.is_empty() {
            let cookie_header = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            builder = builder.header(header::COOKIE, cookie_header);
        }
        for (name, val) in &self.headers {
            builder = builder.header(name.as_str(), val.as_str());
        }
        builder
            .body(Body::from(body.unwrap_or_default()))
            .expect("build request")
    }

    async fn request(&self, method: Method, path: &str, body: Option<Vec<u8>>) -> TestResponse {
        let req = self.build_request(method, path, body);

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

/// Response or result type `TestResponse` for testing.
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

    /// Extracts all `Set-Cookie` name/value pairs returned in this response.
    pub fn cookies(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for val in self.headers.get_all(header::SET_COOKIE) {
            if let Ok(raw) = val.to_str() {
                let first_pair = raw.split(';').next().unwrap_or("").trim();
                if let Some((k, v)) = first_pair.split_once('=') {
                    map.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        map
    }

    pub fn cookie(&self, name: &str) -> Option<String> {
        self.cookies().remove(name)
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

    pub fn assert_created(&self) -> &Self {
        self.assert_status(StatusCode::CREATED)
    }

    pub fn assert_no_content(&self) -> &Self {
        self.assert_status(StatusCode::NO_CONTENT)
    }

    pub fn assert_bad_request(&self) -> &Self {
        self.assert_status(StatusCode::BAD_REQUEST)
    }

    pub fn assert_unauthorized(&self) -> &Self {
        self.assert_status(StatusCode::UNAUTHORIZED)
    }

    pub fn assert_forbidden(&self) -> &Self {
        self.assert_status(StatusCode::FORBIDDEN)
    }

    pub fn assert_not_found(&self) -> &Self {
        self.assert_status(StatusCode::NOT_FOUND)
    }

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
            cur = next.unwrap_or_else(|| panic!("missing json path `{path}` at `{part}` in {got}"));
        }
        assert_eq!(cur, expected, "path `{path}`");
        self
    }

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

    pub fn assert_redirect(&self, expected_location: &str) -> &Self {
        assert!(
            self.status.is_redirection(),
            "expected redirection status, got {}",
            self.status
        );
        self.assert_header("location", expected_location)
    }

    pub fn assert_see(&self, needle: &str) -> &Self {
        let text = self.text();
        assert!(
            text.contains(needle),
            "expected response to contain `{needle}`, but body was:\n{text}"
        );
        self
    }

    pub fn assert_dont_see(&self, needle: &str) -> &Self {
        let text = self.text();
        assert!(
            !text.contains(needle),
            "expected response NOT to contain `{needle}`, but it was found in:\n{text}"
        );
        self
    }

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

/// Create a fresh in-memory SQLite database and apply all SQL migrations in `migrations_dir`.
#[cfg(all(feature = "orm", feature = "sqlite"))]
pub async fn refresh_database(
    migrations_dir: impl AsRef<std::path::Path>,
) -> syathir_core::Result<syathir_orm::Db> {
    let db = syathir_orm::Db::memory().await?;
    syathir_orm::Migrator::new(migrations_dir.as_ref())
        .up(&db)
        .await?;
    Ok(db)
}

/// Create a fresh in-memory SQLite database and apply compile-time embedded SQL migrations.
#[cfg(all(feature = "orm", feature = "sqlite"))]
pub async fn refresh_database_embedded(
    entries: &[(&str, &str)],
) -> syathir_core::Result<syathir_orm::Db> {
    let db = syathir_orm::Db::memory().await?;
    syathir_orm::Migrator::from_embedded(entries)
        .up(&db)
        .await?;
    Ok(db)
}

/// Connect to a test database URL (PostgreSQL, SQLite, or MySQL) and apply SQL migrations in `migrations_dir`.
#[cfg(feature = "orm")]
pub async fn refresh_database_url(
    url: &str,
    migrations_dir: impl AsRef<std::path::Path>,
) -> syathir_core::Result<syathir_orm::Db> {
    let db = syathir_orm::Db::connect(url).await?;
    syathir_orm::Migrator::new(migrations_dir.as_ref())
        .up(&db)
        .await?;
    Ok(db)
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
            .post_json(
                "/echo",
                &json!({ "items": [{ "name": "first" }, { "name": "second" }] }),
            )
            .await
            .assert_ok()
            .assert_json_path("items.1.name", &json!("second"));
    }

    #[tokio::test]
    async fn test_fluent_assertions_and_dump() {
        let router = Router::new()
            .route(
                "/redirect",
                get(|| async { axum::response::Redirect::to("/dashboard") }),
            )
            .route(
                "/html",
                get(|| async {
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<h1>Welcome to Syathir</h1>",
                    )
                }),
            );

        let client = TestClient::new(router);

        client
            .get("/redirect")
            .await
            .dump()
            .assert_redirect("/dashboard");

        client
            .get("/html")
            .await
            .assert_ok()
            .assert_header("content-type", "text/html; charset=utf-8")
            .assert_see("Welcome to Syathir")
            .assert_dont_see("Error");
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
            .route(
                "/unproc",
                get(|| async { StatusCode::UNPROCESSABLE_ENTITY }),
            )
            .route(
                "/cookie-check",
                get(|headers: axum::http::HeaderMap| async move {
                    let cookie = headers
                        .get("cookie")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    Json(json!({ "cookie": cookie }))
                }),
            );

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
            .with_cookie("pref", "dark")
            .get("/cookie-check")
            .await
            .assert_ok()
            .assert_json_path("cookie", &json!("pref=dark; session_id=xyz123"));
    }

    #[tokio::test]
    async fn test_cookie_jar_csrf_and_sse_stream_helpers() {
        let router = Router::new()
            .route(
                "/set-cookies",
                get(|| async {
                    let mut resp = axum::response::Response::new(Body::from("ok"));
                    resp.headers_mut().append(
                        header::SET_COOKIE,
                        "session=tok_abc; HttpOnly; Path=/".parse().unwrap(),
                    );
                    resp.headers_mut().append(
                        header::SET_COOKIE,
                        "_syathir_csrf=csrf_999; Path=/".parse().unwrap(),
                    );
                    resp
                }),
            )
            .route(
                "/check-csrf",
                post(|headers: axum::http::HeaderMap| async move {
                    let cookie = headers
                        .get(header::COOKIE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let csrf = headers
                        .get("csrf-token")
                        .or_else(|| headers.get("x-csrf-token"))
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    Json(json!({ "cookie": cookie, "csrf": csrf }))
                }),
            )
            .route(
                "/events",
                get(|| async {
                    let (tx, rx) = tokio::sync::mpsc::channel(4);
                    tokio::spawn(async move {
                        let _ = tx
                            .send(syathir_http::realtime::SseEvent::new("hello").event("ping"))
                            .await;
                        // Keep sender alive beyond collect timeout to ensure get_sse never hangs.
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    });
                    syathir_http::realtime::sse::mpsc_sse_response(rx, Some(Duration::from_secs(5)))
                }),
            );

        let base = TestClient::new(router);
        let init_resp = base.get("/set-cookies").await;
        assert_eq!(init_resp.cookie("session").as_deref(), Some("tok_abc"));
        assert_eq!(
            init_resp.cookie("_syathir_csrf").as_deref(),
            Some("csrf_999")
        );

        let authed = base
            .clone()
            .with_cookies_from(&init_resp)
            .with_csrf("csrf_999");
        authed
            .post("/check-csrf")
            .await
            .assert_ok()
            .assert_json_path("csrf", &json!("csrf_999"));

        let sse_resp = base
            .get_sse("/events", 1024, Duration::from_millis(80))
            .await;
        sse_resp
            .assert_ok()
            .assert_see("event: ping")
            .assert_see("data: hello");
    }
}
