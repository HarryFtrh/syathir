use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use syathir_core::AppConfig;
use syathir_http::{delete, get, post, ApiResponse, App, CsrfConfig, Limiter};
use tower::ServiceExt;

#[tokio::test]
async fn test_rate_limiter_e2e_via_app() {
    let app = App::with_config(AppConfig::default())
        .route("/ping", get(|| async { ApiResponse::ok("pong") }))
        .with_rate_limiter(
            Limiter::new(3, Duration::from_millis(200)).with_forwarded_headers(true),
        );

    let router = app.into_router();

    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.0.2.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "2"
    );

    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.0.2.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "1"
    );

    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.0.2.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "0"
    );

    let req = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.0.2.100")
        .body(Body::empty())
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(resp.headers().contains_key("retry-after"));

    let req_other = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.0.2.101")
        .body(Body::empty())
        .unwrap();
    let resp_other = router.clone().oneshot(req_other).await.unwrap();
    assert_eq!(resp_other.status(), StatusCode::OK);

    tokio::time::sleep(Duration::from_millis(250)).await;
    let req_reset = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "192.0.2.100")
        .body(Body::empty())
        .unwrap();
    let resp_reset = router.oneshot(req_reset).await.unwrap();
    assert_eq!(resp_reset.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_rate_limiter_rejects_spoofed_proxy_header_by_default() {
    let app = App::with_config(AppConfig::default())
        .route("/ping", get(|| async { ApiResponse::ok("pong") }))
        .with_rate_limit(2, Duration::from_millis(200));

    let router = app.into_router();

    let req1 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-forwarded-for", "198.51.100.1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(req1).await.unwrap().status(),
        StatusCode::OK
    );

    let req2 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-forwarded-for", "198.51.100.2")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(req2).await.unwrap().status(),
        StatusCode::OK
    );

    let req3 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-forwarded-for", "198.51.100.3")
        .body(Body::empty())
        .unwrap();
    let resp3 = router.oneshot(req3).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn test_rate_limiter_keys_authenticated_users_independently_on_same_ip() {
    let app = App::with_config(AppConfig::default())
        .route("/ping", get(|| async { ApiResponse::ok("pong") }))
        .with_rate_limit(2, Duration::from_secs(60));

    let router = app.into_router();

    // Verified User A makes 3 requests from same IP -> hits 429 on 3rd
    for expected in [
        StatusCode::OK,
        StatusCode::OK,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        let mut req = Request::builder()
            .uri("/ping")
            .method("GET")
            .header("x-real-ip", "203.0.113.5")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut()
            .insert(syathir_core::VerifiedIdentity("alice".to_string()));
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            expected
        );
    }

    // Verified User B on the EXACT same IP gets a fresh bucket
    let mut req_b = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "203.0.113.5")
        .body(Body::empty())
        .unwrap();
    req_b
        .extensions_mut()
        .insert(syathir_core::VerifiedIdentity("bob".to_string()));
    assert_eq!(
        router.clone().oneshot(req_b).await.unwrap().status(),
        StatusCode::OK
    );

    // Verified User C on the EXACT same IP gets a fresh bucket
    let mut req_c = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "203.0.113.5")
        .body(Body::empty())
        .unwrap();
    req_c
        .extensions_mut()
        .insert(syathir_core::VerifiedIdentity("charlie".to_string()));
    assert_eq!(
        router.oneshot(req_c).await.unwrap().status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn test_rate_limiter_by_identity_ignores_ip_completely() {
    let app = App::with_config(AppConfig::default())
        .route("/ping", get(|| async { ApiResponse::ok("pong") }))
        .with_rate_limit(2, Duration::from_secs(60));

    let router = app.into_router();

    // Unverified/anonymous requests (even with spoofed headers or different IPs)
    // all map to the anonymous bucket and cannot bypass limits by rotating headers.
    for (ip, spoof_hdr) in [("203.0.113.1", "fake-1"), ("203.0.113.2", "fake-2")] {
        let req = Request::builder()
            .uri("/ping")
            .method("GET")
            .header("x-real-ip", ip)
            .header("x-api-key", spoof_hdr)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
    }
    let req_anon_3 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "203.0.113.3")
        .header("authorization", "Bearer spoofed-unverified-token")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(req_anon_3).await.unwrap().status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // Same server-verified user keeps the same bucket even if their IP changes dynamically
    for ip in ["203.0.113.10", "203.0.113.99"] {
        let mut req = Request::builder()
            .uri("/ping")
            .method("GET")
            .header("x-real-ip", ip)
            .body(Body::empty())
            .unwrap();
        req.extensions_mut()
            .insert(syathir_core::VerifiedIdentity("k-123".to_string()));
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
    }
    let mut req_key_3 = Request::builder()
        .uri("/ping")
        .method("GET")
        .header("x-real-ip", "198.51.100.42")
        .body(Body::empty())
        .unwrap();
    req_key_3
        .extensions_mut()
        .insert(syathir_core::VerifiedIdentity("k-123".to_string()));
    assert_eq!(
        router.oneshot(req_key_3).await.unwrap().status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn test_csrf_protection_e2e_via_app() {
    let app = App::with_config(AppConfig::default())
        .route("/form", get(|| async { ApiResponse::ok("view form") }))
        .route("/submit", post(|| async { ApiResponse::ok("submitted") }))
        .route("/delete", delete(|| async { ApiResponse::ok("deleted") }))
        .with_csrf(CsrfConfig::default());

    let router = app.into_router();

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

    let token = cookie_header
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("_syathir_csrf=");

    let req_no_csrf = Request::builder()
        .uri("/submit")
        .method("POST")
        .body(Body::empty())
        .unwrap();
    let resp_no_csrf = router.clone().oneshot(req_no_csrf).await.unwrap();
    assert_eq!(resp_no_csrf.status(), StatusCode::FORBIDDEN);

    let req_bad_token = Request::builder()
        .uri("/submit")
        .method("POST")
        .header("cookie", format!("_syathir_csrf={token}"))
        .header("x-csrf-token", "wrong_token_attacker")
        .body(Body::empty())
        .unwrap();
    let resp_bad_token = router.clone().oneshot(req_bad_token).await.unwrap();
    assert_eq!(resp_bad_token.status(), StatusCode::FORBIDDEN);

    let req_valid = Request::builder()
        .uri("/submit")
        .method("POST")
        .header("cookie", format!("_syathir_csrf={token}"))
        .header("x-csrf-token", token)
        .body(Body::empty())
        .unwrap();
    let resp_valid = router.clone().oneshot(req_valid).await.unwrap();
    assert_eq!(resp_valid.status(), StatusCode::OK);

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

    let app_unscoped =
        App::with_config(AppConfig::default()).route("/workspace-info", get(handler));
    let router_unscoped = app_unscoped.into_router();

    let req_unscoped = Request::builder()
        .uri("/workspace-info")
        .body(Body::empty())
        .unwrap();
    let resp_unscoped = router_unscoped.clone().oneshot(req_unscoped).await.unwrap();
    assert_eq!(resp_unscoped.status(), StatusCode::UNAUTHORIZED);

    let app_half = App::with_config(AppConfig::default())
        .route("/workspace-info", get(handler))
        .layer(axum::Extension(ScopeContext::<OrganizationScope>::new(
            "org-acme-corp",
        )));
    let router_half = app_half.into_router();
    let req_half = Request::builder()
        .uri("/workspace-info")
        .body(Body::empty())
        .unwrap();
    let resp_half = router_half.oneshot(req_half).await.unwrap();
    assert_eq!(resp_half.status(), StatusCode::UNAUTHORIZED);

    let app_scoped = App::with_config(AppConfig::default())
        .route("/workspace-info", get(handler))
        .layer(axum::Extension(ScopeContext::<OrganizationScope>::new(
            "org-acme-corp",
        )))
        .layer(axum::Extension(ScopeContext::<BranchScope>::new(
            "branch-jakarta-selatan",
        )));
    let router_scoped = app_scoped.into_router();
    let req_scoped = Request::builder()
        .uri("/workspace-info")
        .body(Body::empty())
        .unwrap();
    let resp_scoped = router_scoped.oneshot(req_scoped).await.unwrap();
    assert_eq!(resp_scoped.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_claims_multi_scope_isolation_extraction() {
    use syathir_http::{
        IsolationScopes, LocationScope, OptionalScopeContext, ScopeContext, ScopeMarker,
        TenantScope,
    };

    async fn tenant_only(tenant: ScopeContext<TenantScope>) -> ApiResponse<String> {
        ApiResponse::ok(tenant.id().to_string())
    }

    async fn tenant_and_location(
        tenant: ScopeContext<TenantScope>,
        loc: ScopeContext<LocationScope>,
    ) -> ApiResponse<serde_json::Value> {
        ApiResponse::ok(serde_json::json!({
            "tenant": tenant.id(),
            "location": loc.id(),
        }))
    }

    async fn optional_location(
        tenant: ScopeContext<TenantScope>,
        loc: OptionalScopeContext<LocationScope>,
    ) -> ApiResponse<serde_json::Value> {
        ApiResponse::ok(serde_json::json!({
            "tenant": tenant.id(),
            "location": loc.id(),
        }))
    }

    async fn fake_auth_middleware(
        mut req: axum::http::Request<axum::body::Body>,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        let tenant_id = "acme";
        let location_id = "branch-5";

        req.extensions_mut()
            .insert(ScopeContext::<TenantScope>::new(tenant_id));
        req.extensions_mut()
            .insert(ScopeContext::<LocationScope>::new(location_id));

        let mut iso = IsolationScopes::default();
        iso.push(TenantScope::SCOPE_NAME, tenant_id);
        iso.push(LocationScope::SCOPE_NAME, location_id);
        req.extensions_mut().insert(iso);

        next.run(req).await
    }

    let app = App::with_config(AppConfig::default())
        .route("/tenant-only", get(tenant_only))
        .route("/tenant-and-loc", get(tenant_and_location))
        .route("/optional-loc", get(optional_location))
        .layer(axum::middleware::from_fn(fake_auth_middleware));

    let router = app.into_router();

    let req1 = Request::builder()
        .uri("/tenant-only")
        .body(Body::empty())
        .unwrap();
    let resp1 = router.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);

    let req2 = Request::builder()
        .uri("/tenant-and-loc")
        .body(Body::empty())
        .unwrap();
    let resp2 = router.clone().oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);

    let req3 = Request::builder()
        .uri("/optional-loc")
        .body(Body::empty())
        .unwrap();
    let resp3 = router.oneshot(req3).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_scope_context_rejects_untrusted_header_spoofing() {
    use syathir_http::{ScopeContext, TenantScope};

    async fn handler(tenant: ScopeContext<TenantScope>) -> ApiResponse<String> {
        ApiResponse::ok(tenant.id().to_string())
    }

    let app = App::with_config(AppConfig::default()).route("/protected", get(handler));
    let router = app.into_router();

    let req = Request::builder()
        .uri("/protected")
        .header("X-Tenant-ID", "attacker-tenant")
        .header("X-Scope-tenant", "attacker-tenant")
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_service_mesh_scope_explicit_injection() {
    use syathir_http::{ScopeContext, ServiceMeshScope, TenantScope};

    async fn handler(tenant: ScopeContext<TenantScope>) -> ApiResponse<String> {
        ApiResponse::ok(tenant.id().to_string())
    }

    let app = App::with_config(AppConfig::default())
        .route("/internal/action", get(handler))
        .layer(axum::middleware::from_fn(|req, next| {
            ServiceMeshScope::inject::<TenantScope>(req, next, "X-Tenant-ID")
        }));
    let router = app.into_router();

    let req = Request::builder()
        .uri("/internal/action")
        .header("X-Tenant-ID", "trusted-mesh-tenant")
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_subdomain_tenancy_without_jwt() {
    use syathir_http::{ApiResponse, ScopeContext, TenantScope};

    async fn tenant_handler(tenant: ScopeContext<TenantScope>) -> ApiResponse<String> {
        ApiResponse::ok(tenant.id().to_string())
    }

    let app = App::with_config(AppConfig::default())
        .with_subdomain_tenancy("example.com")
        .route("/tenant-info", get(tenant_handler));
    let router = app.into_router();

    let req1 = Request::builder()
        .uri("/tenant-info")
        .header("Host", "acme.example.com")
        .body(Body::empty())
        .unwrap();
    let resp1 = router.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);

    let req2 = Request::builder()
        .uri("/tenant-info")
        .header("X-Forwarded-Host", "acme-branch.example.com:443")
        .body(Body::empty())
        .unwrap();
    let resp2 = router.clone().oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);

    let req3 = Request::builder()
        .uri("/tenant-info")
        .header("Host", "www.example.com")
        .body(Body::empty())
        .unwrap();
    let resp3 = router.oneshot(req3).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_trusted_gateway_headers_without_jwt() {
    use syathir_http::{ApiResponse, LocationScope, ScopeContext, TenantScope};

    async fn multi_scope_handler(
        tenant: ScopeContext<TenantScope>,
        location: ScopeContext<LocationScope>,
    ) -> ApiResponse<serde_json::Value> {
        ApiResponse::ok(serde_json::json!({
            "tenant": tenant.id(),
            "location": location.id(),
        }))
    }

    let app = App::with_config(AppConfig::default())
        .with_trusted_scope_headers(&[("X-Tenant-ID", "tenant"), ("X-Location-ID", "location")])
        .route("/gateway-action", get(multi_scope_handler));
    let router = app.into_router();

    let req = Request::builder()
        .uri("/gateway-action")
        .header("X-Tenant-ID", "tenant-hospital-xyz")
        .header("X-Location-ID", "warehouse-surabaya")
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_query_parameter_scope_without_jwt() {
    use syathir_http::{ApiResponse, ScopeContext, TenantScope};

    async fn webhook_handler(tenant: ScopeContext<TenantScope>) -> ApiResponse<String> {
        ApiResponse::ok(tenant.id().to_string())
    }

    let app = App::with_config(AppConfig::default())
        .with_query_param_scope("tenant", "tenant")
        .route("/webhooks/callback", get(webhook_handler));
    let router = app.into_router();

    let req = Request::builder()
        .uri("/webhooks/callback?tenant=webhook-tenant-123&signature=abc")
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_http_swr_cache_control_headers() {
    let app = App::with_config(AppConfig::default())
        .with_swr(60, 300)
        .route("/cached-page", get(|| async { "Hello Cached World" }));
    let router = app.into_router();

    let req = Request::builder()
        .uri("/cached-page")
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let cache_control = resp
        .headers()
        .get("cache-control")
        .expect("cache-control header present")
        .to_str()
        .unwrap();

    assert_eq!(
        cache_control,
        "public, max-age=60, stale-while-revalidate=300"
    );
}

#[tokio::test]
async fn test_security_headers_dynamic_config() {
    use syathir_core::{AppConfig, SecurityConfig};

    let app_config = AppConfig {
        security: SecurityConfig {
            body_limit_bytes: 1024,
            hsts_max_age_secs: 63072000,
            hsts_include_subdomains: false,
            frame_options: "DENY".to_string(),
            referrer_policy: "no-referrer".to_string(),
            permissions_policy: "geolocation=()".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };

    let app = App::with_app_config(app_config)
        .with_defaults()
        .route("/test-sec", get(|| async { "ok" }));
    let router = app.into_router();

    let req = Request::builder()
        .uri("https://localhost/test-sec")
        .body(Body::empty())
        .unwrap();

    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let headers = resp.headers();
    assert_eq!(
        headers.get("x-frame-options").unwrap().to_str().unwrap(),
        "DENY"
    );
    assert_eq!(
        headers.get("referrer-policy").unwrap().to_str().unwrap(),
        "no-referrer"
    );
    assert_eq!(
        headers.get("permissions-policy").unwrap().to_str().unwrap(),
        "geolocation=()"
    );
    assert_eq!(
        headers
            .get("strict-transport-security")
            .unwrap()
            .to_str()
            .unwrap(),
        "max-age=63072000"
    );
}

#[tokio::test]
async fn test_body_limit_enforcement() {
    use syathir_core::AppConfig;

    let mut app_config = AppConfig::default();
    app_config.security.body_limit_bytes = 64;

    let app = App::with_app_config(app_config)
        .with_defaults()
        .route("/upload", post(|_body: String| async { StatusCode::OK }));
    let router = app.into_router();

    let payload_ok = "a".repeat(32);
    let req_ok = Request::builder()
        .uri("/upload")
        .method("POST")
        .header("content-type", "text/plain")
        .body(Body::from(payload_ok))
        .unwrap();
    let resp_ok = router.clone().oneshot(req_ok).await.unwrap();
    assert_eq!(resp_ok.status(), StatusCode::OK);

    let payload_oversized = "a".repeat(128);
    let req_oversized = Request::builder()
        .uri("/upload")
        .method("POST")
        .header("content-type", "text/plain")
        .body(Body::from(payload_oversized))
        .unwrap();
    let resp_oversized = router.oneshot(req_oversized).await.unwrap();
    assert_eq!(resp_oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
}
