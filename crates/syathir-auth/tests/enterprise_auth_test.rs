use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use syathir_auth::{
    auth_router, bearer_auth, hash_password, verify_password, Auth, LoginThrottler,
    MemoryTokenStore, MemoryUserProvider, ThrottleConfig, User,
};
use tower::ServiceExt;

fn setup_test_app() -> (Router, Auth, MemoryUserProvider) {
    let password_hash = hash_password("secret123").expect("hash password");
    let user = User::new(1, "alice@example.com", "Alice").with_role("admin");

    let inactive_user = User::new(2, "bob@example.com", "Bob")
        .with_role("user")
        .with_active(false);

    let provider = MemoryUserProvider::from_users([
        (user, password_hash.clone()),
        (inactive_user, password_hash),
    ]);

    let auth = Auth::memory(provider.clone());

    let router = Router::new()
        .nest("/auth", auth_router())
        .layer(axum::middleware::from_fn(bearer_auth))
        .layer(axum::Extension(auth.clone()));

    (router, auth, provider)
}

#[tokio::test]
async fn test_argon2id_hashing_and_verification() {
    let raw = "SuperSecurePassword987!";
    let hashed = hash_password(raw).expect("hash success");

    assert!(hashed.starts_with("$argon2id$"));
    assert!(verify_password(&hashed, raw));
    assert!(!verify_password(&hashed, "WrongPassword"));
}

#[tokio::test]
async fn test_login_success_with_bearer_and_cookie() {
    let (app, _, _) = setup_test_app();

    let req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "alice@example.com",
                "password": "secret123",
                "remember_me": true
            }))
            .unwrap(),
        ))
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Verify Set-Cookie header contains _syathir_session and 30-day Max-Age
    let cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .expect("cookie set")
        .to_str()
        .unwrap();
    assert!(cookie.contains("_syathir_session="));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("Max-Age=2592000")); // 30 days = 30 * 86400

    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let token = body["token"].as_str().expect("token string");
    assert_eq!(body["user"]["email"], "alice@example.com");
    assert_eq!(body["user"]["role"], "admin");

    // Verify /auth/me via Cookie
    let cookie_val = format!("_syathir_session={token}");
    let me_req = Request::builder()
        .method("GET")
        .uri("/auth/me")
        .header(header::COOKIE, cookie_val)
        .body(Body::empty())
        .unwrap();

    let me_res = app.clone().oneshot(me_req).await.unwrap();
    assert_eq!(me_res.status(), StatusCode::OK);
    let me_bytes = to_bytes(me_res.into_body(), usize::MAX).await.unwrap();
    let me_body: Value = serde_json::from_slice(&me_bytes).unwrap();
    assert_eq!(me_body["name"], "Alice");

    // Verify /auth/me via Bearer
    let bearer_req = Request::builder()
        .method("GET")
        .uri("/auth/me")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();

    let bearer_res = app.clone().oneshot(bearer_req).await.unwrap();
    assert_eq!(bearer_res.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_inactive_account_login_rejected() {
    let (app, _, _) = setup_test_app();

    let req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "bob@example.com",
                "password": "secret123"
            }))
            .unwrap(),
        ))
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_brute_force_throttling_and_lockout() {
    let password_hash = hash_password("valid_password").unwrap();
    let user = User::new(1, "throttle@example.com", "Throttled");
    let provider = MemoryUserProvider::from_users([(user, password_hash)]);

    let throttler = Arc::new(LoginThrottler::new(ThrottleConfig {
        max_attempts: 3,
        window: Duration::from_secs(60),
        lockout: Duration::from_secs(900),
    }));

    let auth = Auth::with_all(
        Arc::new(provider),
        Arc::new(MemoryTokenStore::new()),
        throttler,
        "test-secret",
    );

    let app = Router::new()
        .nest("/auth", auth_router())
        .layer(axum::middleware::from_fn(bearer_auth))
        .layer(axum::Extension(auth));

    // Send 2 failed attempts
    for _ in 0..2 {
        let req = Request::builder()
            .method("POST")
            .uri("/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "email": "throttle@example.com",
                    "password": "wrong_password"
                }))
                .unwrap(),
            ))
            .unwrap();

        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    // 3rd failed attempt triggers lockout
    let req3 = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "throttle@example.com",
                "password": "wrong_password"
            }))
            .unwrap(),
        ))
        .unwrap();
    let res3 = app.clone().oneshot(req3).await.unwrap();
    assert_eq!(res3.status(), StatusCode::UNAUTHORIZED);

    // Next attempt is locked out (429 Too Many Requests)
    let req4 = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "throttle@example.com",
                "password": "valid_password"
            }))
            .unwrap(),
        ))
        .unwrap();
    let res4 = app.clone().oneshot(req4).await.unwrap();
    assert_eq!(res4.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(res4.headers().contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn test_logout_and_logout_all() {
    let (app, auth, _) = setup_test_app();

    // Login from device 1
    let (token1, user) = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@example.com".into(),
            password: "secret123".into(),
        })
        .await
        .unwrap();

    // Login from device 2
    let (token2, _) = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@example.com".into(),
            password: "secret123".into(),
        })
        .await
        .unwrap();

    assert!(auth.user_from_token(&token1).await.unwrap().is_some());
    assert!(auth.user_from_token(&token2).await.unwrap().is_some());

    // Single logout for token1
    let logout_req = Request::builder()
        .method("POST")
        .uri("/auth/logout")
        .header(header::AUTHORIZATION, format!("Bearer {token1}"))
        .body(Body::empty())
        .unwrap();
    let logout_res = app.clone().oneshot(logout_req).await.unwrap();
    assert_eq!(logout_res.status(), StatusCode::OK);
    assert_eq!(
        logout_res.headers().get("clear-site-data").unwrap().to_str().unwrap(),
        "\"cache\", \"cookies\", \"storage\""
    );
    assert!(auth.user_from_token(&token1).await.unwrap().is_none());
    assert!(auth.user_from_token(&token2).await.unwrap().is_some());

    // Issue another token for device 3
    let (token3, _) = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@example.com".into(),
            password: "secret123".into(),
        })
        .await
        .unwrap();

    // Logout all devices
    let logout_all_req = Request::builder()
        .method("POST")
        .uri("/auth/logout-all")
        .header(header::AUTHORIZATION, format!("Bearer {token2}"))
        .body(Body::empty())
        .unwrap();
    let logout_all_res = app.clone().oneshot(logout_all_req).await.unwrap();
    assert_eq!(logout_all_res.status(), StatusCode::OK);
    assert_eq!(
        logout_all_res.headers().get("clear-site-data").unwrap().to_str().unwrap(),
        "\"cache\", \"cookies\", \"storage\""
    );

    assert!(auth.user_from_token(&token2).await.unwrap().is_none());
    assert!(auth.user_from_token(&token3).await.unwrap().is_none());
    assert_eq!(auth.logout_all(&user).await.unwrap(), 0);
}

#[tokio::test]
async fn test_forgot_and_reset_password_flow() {
    let (app, auth, _) = setup_test_app();

    // 1. Request password reset
    let forgot_req = Request::builder()
        .method("POST")
        .uri("/auth/forgot-password")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({ "email": "alice@example.com" })).unwrap(),
        ))
        .unwrap();

    let forgot_res = app.clone().oneshot(forgot_req).await.unwrap();
    assert_eq!(forgot_res.status(), StatusCode::OK);
    let bytes = to_bytes(forgot_res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let reset_token = body["reset_token"].as_str().expect("reset_token present");

    // 2. Perform password reset
    let reset_req = Request::builder()
        .method("POST")
        .uri("/auth/reset-password")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "token": reset_token,
                "password": "BrandNewPassword2026!"
            }))
            .unwrap(),
        ))
        .unwrap();

    let reset_res = app.clone().oneshot(reset_req).await.unwrap();
    assert_eq!(reset_res.status(), StatusCode::OK);

    // 3. Old password fails
    let old_login = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@example.com".into(),
            password: "secret123".into(),
        })
        .await;
    assert!(old_login.is_err());

    // 4. New password succeeds
    let new_login = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@example.com".into(),
            password: "BrandNewPassword2026!".into(),
        })
        .await;
    assert!(new_login.is_ok());
}

#[tokio::test]
async fn test_cookie_session_scope_isolation_without_jwt() {
    let password_hash = hash_password("secret123").expect("hash password");
    let user_with_scope = User::new(10, "pharmacist@hospital.co.id", "Dr. Jane")
        .with_role("pharmacist")
        .with_scope("tenant", "hospital-surabaya")
        .with_scope("location", "pharmacy-floor-2");

    let provider = MemoryUserProvider::from_users([(user_with_scope, password_hash)]);
    let auth = Auth::memory(provider);

    async fn scope_inspector(
        axum::extract::Extension(iso): axum::extract::Extension<
            syathir_core::scope::IsolationScopes,
        >,
    ) -> (StatusCode, axum::Json<Value>) {
        (
            StatusCode::OK,
            axum::Json(json!({
                "tenant": iso.get("tenant"),
                "location": iso.get("location"),
            })),
        )
    }

    let router = Router::new()
        .nest("/auth", auth_router())
        .route("/my-scopes", axum::routing::get(scope_inspector))
        .layer(axum::middleware::from_fn(bearer_auth))
        .layer(axum::Extension(auth.clone()));

    // 1. Log in via cookie session
    let login_req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "pharmacist@hospital.co.id",
                "password": "secret123",
            }))
            .unwrap(),
        ))
        .unwrap();

    let login_res = router.clone().oneshot(login_req).await.unwrap();
    assert_eq!(login_res.status(), StatusCode::OK);

    let bytes = to_bytes(login_res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let token = body["token"].as_str().expect("token");

    // 2. Access scoped endpoint using ONLY the session cookie (no Authorization Bearer header, NO JWT)
    let cookie_val = format!("_syathir_session={token}");
    let scope_req = Request::builder()
        .method("GET")
        .uri("/my-scopes")
        .header(header::COOKIE, cookie_val)
        .body(Body::empty())
        .unwrap();

    let scope_res = router.oneshot(scope_req).await.unwrap();
    assert_eq!(scope_res.status(), StatusCode::OK);

    let scope_bytes = to_bytes(scope_res.into_body(), usize::MAX).await.unwrap();
    let scope_body: Value = serde_json::from_slice(&scope_bytes).unwrap();
    assert_eq!(scope_body["tenant"], "hospital-surabaya");
    assert_eq!(scope_body["location"], "pharmacy-floor-2");
}

#[tokio::test]
async fn test_machine_readable_auth_error_codes() {
    let (app, _, _) = setup_test_app();

    // 1. Invalid credentials -> AUTH_INVALID_CREDENTIALS
    let req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "alice@example.com",
                "password": "wrong_password"
            }))
            .unwrap(),
        ))
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["success"], false);
    assert_eq!(body["code"], syathir_auth::ERR_CODE_INVALID_CREDENTIALS);

    // 2. Suspended account -> AUTH_ACCOUNT_SUSPENDED
    let req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "bob@example.com",
                "password": "secret123"
            }))
            .unwrap(),
        ))
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["success"], false);
    assert_eq!(body["code"], syathir_auth::ERR_CODE_ACCOUNT_SUSPENDED);
}

#[tokio::test]
async fn test_custom_auth_config_propagation() {
    let password_hash = hash_password("secret123").expect("hash password");
    let user = User::new(1, "alice@example.com", "Alice");
    let provider = MemoryUserProvider::from_users([(user, password_hash)]);

    let auth_cfg = syathir_core::AuthConfig {
        cookie_name: "custom_enterprise_session".to_string(),
        cookie_path: "/app".to_string(),
        cookie_same_site: "Strict".to_string(),
        cookie_domain: Some("example.com".to_string()),
        session_max_age_secs: 7200, // 2 hours
        remember_me_max_age_secs: 864000, // 10 days
        ..Default::default()
    };

    let auth = Auth::memory(provider).with_config(auth_cfg);

    let router = Router::new()
        .nest("/auth", auth_router())
        .layer(axum::Extension(auth.clone()));

    // Test non-remember login: should use custom cookie name, domain, path, samesite, and 7200 Max-Age
    let req = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "alice@example.com",
                "password": "secret123",
                "remember_me": false
            }))
            .unwrap(),
        ))
        .unwrap();

    let res = router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie header present")
        .to_str()
        .unwrap();

    assert!(set_cookie.starts_with("custom_enterprise_session="));
    assert!(set_cookie.contains("Path=/app"));
    assert!(set_cookie.contains("SameSite=Strict"));
    assert!(set_cookie.contains("Domain=example.com"));
    assert!(set_cookie.contains("Max-Age=7200"));

    // Test remember login: should use 864000 Max-Age
    let req_rem = Request::builder()
        .method("POST")
        .uri("/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "email": "alice@example.com",
                "password": "secret123",
                "remember_me": true
            }))
            .unwrap(),
        ))
        .unwrap();

    let res_rem = router.oneshot(req_rem).await.unwrap();
    assert_eq!(res_rem.status(), StatusCode::OK);

    let set_cookie_rem = res_rem
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie header present")
        .to_str()
        .unwrap();

    assert!(set_cookie_rem.starts_with("custom_enterprise_session="));
    assert!(set_cookie_rem.contains("Path=/app"));
    assert!(set_cookie_rem.contains("SameSite=Strict"));
    assert!(set_cookie_rem.contains("Domain=example.com"));
    assert!(set_cookie_rem.contains("Max-Age=864000"));
}

#[tokio::test]
async fn test_forgot_password_custom_dispatcher() {
    let password_hash = hash_password("secret123").expect("hash password");
    let user = User::new(1, "alice@example.com", "Alice");
    let provider = MemoryUserProvider::from_users([(user, password_hash)]);

    let sent_email = Arc::new(tokio::sync::Mutex::new(None));
    let sent_token = Arc::new(tokio::sync::Mutex::new(None));
    let email_capture = sent_email.clone();
    let token_capture = sent_token.clone();

    let auth = Auth::memory(provider)
        .with_password_reset_sender(Arc::new(move |email: String, token: String| {
            let email_cap = email_capture.clone();
            let token_cap = token_capture.clone();
            async move {
                *email_cap.lock().await = Some(email);
                *token_cap.lock().await = Some(token);
                Ok(())
            }
        }));

    let app = Router::new()
        .nest("/auth", auth_router())
        .layer(axum::Extension(auth));

    let req = Request::builder()
        .method("POST")
        .uri("/auth/forgot-password")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&json!({ "email": "alice@example.com" })).unwrap()))
        .unwrap();

    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(sent_email.lock().await.as_deref(), Some("alice@example.com"));
    assert!(sent_token.lock().await.is_some());
}

#[tokio::test]
async fn test_rfc7662_token_introspection() {
    let (app, auth, _user) = setup_test_app();

    // 1. Issue valid token
    let (token, _) = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@example.com".into(),
            password: "secret123".into(),
        })
        .await
        .unwrap();

    // 1b. Unauthenticated introspect request must be rejected with 401
    let req_unauth = Request::builder()
        .method("POST")
        .uri("/auth/introspect")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&json!({ "token": token })).unwrap()))
        .unwrap();
    let res_unauth = app.clone().oneshot(req_unauth).await.unwrap();
    assert_eq!(res_unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Introspect valid token (authenticated) -> active: true
    let req = Request::builder()
        .method("POST")
        .uri("/auth/introspect")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&json!({ "token": token })).unwrap()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["active"], true);
    assert_eq!(body["sub"], 1);
    assert_eq!(body["username"], "alice@example.com");

    // 3. Introspect invalid token (authenticated) -> active: false
    let req_invalid = Request::builder()
        .method("POST")
        .uri("/auth/introspect")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&json!({ "token": "invalid_or_expired_token" })).unwrap()))
        .unwrap();
    let res_invalid = app.oneshot(req_invalid).await.unwrap();
    assert_eq!(res_invalid.status(), StatusCode::OK);
    let bytes_invalid = to_bytes(res_invalid.into_body(), usize::MAX).await.unwrap();
    let body_invalid: Value = serde_json::from_slice(&bytes_invalid).unwrap();
    assert_eq!(body_invalid["active"], false);
}

#[tokio::test]
async fn test_rfc8414_oauth_metadata_and_rfc7517_jwks() {
    let jwks = Arc::new(
        syathir_auth::JwksSet::new()
            .with_key(syathir_auth::JwksKey::rsa("key-1", "RS256", "modulus_sample", "AQAB")),
    );

    let app = Router::new()
        .nest("/auth", auth_router())
        .layer(axum::Extension(jwks.clone()));

    // 1. Discovery metadata
    let req = Request::builder()
        .uri("/auth/.well-known/oauth-authorization-server")
        .header("host", "api.example.com")
        .body(Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["issuer"], "https://api.example.com");
    assert_eq!(
        body["jwks_uri"],
        "https://api.example.com/.well-known/jwks.json"
    );

    // 2. JWKS endpoint
    let req_jwks = Request::builder()
        .uri("/auth/.well-known/jwks.json")
        .body(Body::empty())
        .unwrap();

    let res_jwks = app.oneshot(req_jwks).await.unwrap();
    assert_eq!(res_jwks.status(), StatusCode::OK);
    let jwks_bytes = to_bytes(res_jwks.into_body(), usize::MAX).await.unwrap();
    let jwks_body: Value = serde_json::from_slice(&jwks_bytes).unwrap();
    assert_eq!(jwks_body["keys"][0]["kid"], "key-1");
    assert_eq!(jwks_body["keys"][0]["kty"], "RSA");
    assert_eq!(jwks_body["keys"][0]["alg"], "RS256");
}
