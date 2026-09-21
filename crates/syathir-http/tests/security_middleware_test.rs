use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use syathir_core::Config;
use syathir_http::{delete, get, post, ApiResponse, App, CsrfConfig, RateLimiterConfig};
use tower::ServiceExt;

#[tokio::test]
async fn test_rate_limiter_e2e_via_app() {
    let app = App::with_config(Config::default())
        .route("/ping", get(|| async { ApiResponse::ok("pong") }))
        .with_rate_limit_config(RateLimiterConfig {
            max_requests: 3,
            window: Duration::from_millis(200),
            trust_forwarded_headers: true,
        });

    let router = app.into_router();

    // 1st request - allowed (remaining: 2)
    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.168.1.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get("x-ratelimit-remaining").unwrap().to_str().unwrap(),
        "2"
    );

    // 2nd request - allowed (remaining: 1)
    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.168.1.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get("x-ratelimit-remaining").unwrap().to_str().unwrap(),
        "1"
    );

    // 3rd request - allowed (remaining: 0)
    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.168.1.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get("x-ratelimit-remaining").unwrap().to_str().unwrap(),
        "0"
    );

    // 4th request - throttled (HTTP 429)
    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.168.1.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(resp.headers().contains_key("retry-after"));

    // Distinct client IP is NOT blocked
    let req_other = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.168.1.101")
        .body(Body::empty())
        .unwrap();
    let resp_other = router.clone().oneshot(req_other).await.unwrap();
    assert_eq!(resp_other.status(), StatusCode::OK);

    // After window expiration, client is allowed again
    tokio::time::sleep(Duration::from_millis(250)).await;
    let req_reset = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.168.1.100")
        .body(Body::empty())
        .unwrap();
    let resp_reset = router.oneshot(req_reset).await.unwrap();
    assert_eq!(resp_reset.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_rate_limiter_rejects_spoofed_proxy_header_by_default() {
    // Default with_rate_limit sets trust_forwarded_headers: false
    let app = App::with_config(Config::default())
        .route("/ping", get(|| async { ApiResponse::ok("pong") }))
        .with_rate_limit(2, Duration::from_millis(200));

    let router = app.into_router();

    // 1st request
    let req1 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.clone().oneshot(req1).await.unwrap().status(), StatusCode::OK);

    // 2nd request
    let req2 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-forwarded-for", "2.2.2.2") // Attacker spoofing a different IP
        .body(Body::empty())
        .unwrap();
    assert_eq!(router.clone().oneshot(req2).await.unwrap().status(), StatusCode::OK);

    // 3rd request with spoofed IP is BLOCKED because proxy headers are untrusted by default
    let req3 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-forwarded-for", "3.3.3.3") // Attacker spoofing yet another IP
        .body(Body::empty())
        .unwrap();
    let resp3 = router.oneshot(req3).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn test_csrf_protection_e2e_via_app() {
    let app = App::with_config(Config::default())
        .route("/form", get(|| async { ApiResponse::ok("view form") }))
        .route("/submit", post(|| async { ApiResponse::ok("submitted") }))
        .route("/delete", delete(|| async { ApiResponse::ok("deleted") }))
        .with_csrf(CsrfConfig::default());

    let router = app.into_router();

    // 1. GET request receives CSRF token in Set-Cookie
    let req_get = Request::builder()
        .uri("/form")
        .method("GET")
        .body(Body::empty())
        .unwrap();
    let resp_get = router.clone().oneshot(req_get).await.unwrap();
    assert_eq!(resp_get.status(), StatusCode::OK);

    let cookie_header = resp_get
        .headers()
        .get("set-cookie")
        .expect("CSRF cookie must be set on safe GET")
        .to_str()
        .unwrap();
    assert!(cookie_header.contains("_syathir_csrf="));

    // Extract cookie value
    let token = cookie_header
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("_syathir_csrf=");

    // 2. POST without cookie or token header -> 403 Forbidden
    let req_no_csrf = Request::builder()
        .uri("/submit")
        .method("POST")
        .body(Body::empty())
        .unwrap();
    let resp_no_csrf = router.clone().oneshot(req_no_csrf).await.unwrap();
    assert_eq!(resp_no_csrf.status(), StatusCode::FORBIDDEN);

    // 3. POST with cookie but mismatched token header -> 403 Forbidden
    let req_bad_token = Request::builder()
        .uri("/submit")
        .method("POST")
        .header("cookie", format!("_syathir_csrf={token}"))
        .header("x-csrf-token", "wrong_token_attacker")
        .body(Body::empty())
        .unwrap();
    let resp_bad_token = router.clone().oneshot(req_bad_token).await.unwrap();
    assert_eq!(resp_bad_token.status(), StatusCode::FORBIDDEN);

    // 4. POST with matching cookie and X-CSRF-Token -> 200 OK
    let req_valid = Request::builder()
        .uri("/submit")
        .method("POST")
        .header("cookie", format!("_syathir_csrf={token}"))
        .header("x-csrf-token", token)
        .body(Body::empty())
        .unwrap();
    let resp_valid = router.clone().oneshot(req_valid).await.unwrap();
    assert_eq!(resp_valid.status(), StatusCode::OK);

    // 5. DELETE with matching token also succeeds
    let req_delete = Request::builder()
        .uri("/delete")
        .method("DELETE")
        .header("cookie", format!("_syathir_csrf={token}"))
        .header("x-csrf-token", token)
        .body(Body::empty())
        .unwrap();
    let resp_delete = router.oneshot(req_delete).await.unwrap();
    assert_eq!(resp_delete.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_generic_scope_context_extractor() {
    use syathir_http::{BranchScope, OrganizationScope, ScopeContext};

    async fn handler(
        org: ScopeContext<OrganizationScope>,
        branch: ScopeContext<BranchScope>,
    ) -> ApiResponse<serde_json::Value> {
        ApiResponse::ok(serde_json::json!({
            "org": org.id(),
            "branch": branch.id(),
        }))
    }

    let app = App::with_config(Config::default())
        .route("/workspace-info", get(handler));
    let router = app.into_router();

    // 1. Missing scope headers -> 401 Unauthorized (Fail-Closed)
    let req_unscoped = Request::builder()
        .uri("/workspace-info")
        .body(Body::empty())
        .unwrap();
    let resp_unscoped = router.clone().oneshot(req_unscoped).await.unwrap();
    assert_eq!(resp_unscoped.status(), StatusCode::UNAUTHORIZED);

    // 2. Only organization header provided -> 401 Unauthorized (branch still missing)
    let req_half_scoped = Request::builder()
        .uri("/workspace-info")
        .header("x-organization-id", "org-acme-corp")
        .body(Body::empty())
        .unwrap();
    let resp_half_scoped = router.clone().oneshot(req_half_scoped).await.unwrap();
    assert_eq!(resp_half_scoped.status(), StatusCode::UNAUTHORIZED);

    // 3. Both headers provided -> 200 OK
    let req_scoped = Request::builder()
        .uri("/workspace-info")
        .header("x-organization-id", "org-acme-corp")
        .header("x-branch-id", "branch-jakarta-selatan")
        .body(Body::empty())
        .unwrap();
    let resp_scoped = router.oneshot(req_scoped).await.unwrap();
    assert_eq!(resp_scoped.status(), StatusCode::OK);
}
