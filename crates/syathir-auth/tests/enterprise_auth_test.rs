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
    let user = User::new(1, "alice@velora.co.id", "Alice")
        .with_role("admin")
        .with_tenant(Some(100));

    let inactive_user = User::new(2, "bob@velora.co.id", "Bob")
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
                "email": "alice@velora.co.id",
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
    assert_eq!(body["user"]["email"], "alice@velora.co.id");
    assert_eq!(body["user"]["role"], "admin");
    assert_eq!(body["user"]["tenant_id"], 100);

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
                "email": "bob@velora.co.id",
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
    let user = User::new(1, "throttle@velora.co.id", "Throttled");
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
                    "email": "throttle@velora.co.id",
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
                "email": "throttle@velora.co.id",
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
                "email": "throttle@velora.co.id",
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
            email: "alice@velora.co.id".into(),
            password: "secret123".into(),
        })
        .await
        .unwrap();

    // Login from device 2
    let (token2, _) = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@velora.co.id".into(),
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
    assert!(auth.user_from_token(&token1).await.unwrap().is_none());
    assert!(auth.user_from_token(&token2).await.unwrap().is_some());

    // Issue another token for device 3
    let (token3, _) = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@velora.co.id".into(),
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
            serde_json::to_vec(&json!({ "email": "alice@velora.co.id" })).unwrap(),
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
            email: "alice@velora.co.id".into(),
            password: "secret123".into(),
        })
        .await;
    assert!(old_login.is_err());

    // 4. New password succeeds
    let new_login = auth
        .attempt(&syathir_auth::Credentials {
            email: "alice@velora.co.id".into(),
            password: "BrandNewPassword2026!".into(),
        })
        .await;
    assert!(new_login.is_ok());
}
