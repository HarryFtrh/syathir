//! Integration tests verifying:
//! 1. Full E2E modular monolith lifecycle across 5 bounded contexts.
//! 2. Concurrency safety & atomic stock reservation (HTTP 409 Conflict under race condition).
//! 3. Authorization boundary protection across buyers (HTTP 403 Forbidden).
//! 4. Validation failure envelope uniformity (HTTP 422 Unprocessable Entity).

use std::path::PathBuf;

use axum::http::StatusCode;
use serde_json::json;
use syathir::queue::Queue;
use syathir_shop::build_app_with_url;
use syathir_shop::seed::{BUYER2_EMAIL, BUYER2_PASSWORD, DEMO_EMAIL, DEMO_PASSWORD};
use syathir_test::TestClient;

fn setup_test_db(test_name: &str) -> (PathBuf, PathBuf, String) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let db = root
        .join("database")
        .join(format!("test-{}-{}.sqlite", test_name, std::process::id()));
    if let Some(parent) = db.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(&db);
    let path = db.to_string_lossy().replace('\\', "/");
    let url = format!("sqlite:{path}?mode=rwc");
    (root, db, url)
}

#[tokio::test]
async fn full_modular_monolith_e2e_flow() {
    let (root, db, url) = setup_test_db("e2e");
    let (router, state) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router.clone());

    // 1. Browse Catalog without authentication
    let catalog_res = client.get("/catalog").await.assert_ok().json();
    let products = catalog_res["data"].as_array().expect("products list");
    assert!(products.len() >= 3);

    // 2. Check initial Inventory
    let inv_res = client.get("/inventory/SKU-T").await.assert_ok().json();
    assert_eq!(inv_res["quantity"], 100);

    // 3. User Login
    let login = client
        .post_json(
            "/auth/login",
            &json!({ "email": DEMO_EMAIL, "password": DEMO_PASSWORD }),
        )
        .await
        .assert_ok()
        .json();
    let token = login["token"].as_str().expect("token").to_string();
    let authed = TestClient::new(router.clone()).with_token(&token);

    // 4. Place Order for 2 units of SKU-T (price 1500 each, expected total 3000)
    let order = authed
        .post_json("/orders", &json!({ "sku": "SKU-T", "quantity": 2 }))
        .await
        .assert_ok()
        .json();
    let order_id = order["data"]["id"].as_i64().expect("order id");
    assert_eq!(order["data"]["status"], "pending");
    assert_eq!(order["data"]["amount_cents"], 3000);

    // 5. Verify Inventory reserved 2 units (100 -> 98)
    let inv_after = client.get("/inventory/SKU-T").await.assert_ok().json();
    assert_eq!(inv_after["quantity"], 98);

    // 6. Pay Order (captures payment, dispatches event, pushes queue job, sends notification)
    let pay = authed
        .post_json(&format!("/payments/orders/{order_id}/pay"), &json!({}))
        .await
        .assert_ok()
        .json();
    assert!(pay["data"].is_object());
    assert_eq!(pay["data"]["order_id"], order_id);

    // 7. Verify Queue & Background Worker
    assert_eq!(state.queue.len().await, 1);
    let drained = state.queue.drain(1).await.expect("drain queue");
    assert_eq!(drained, 1);
    assert_eq!(state.queue.len().await, 0);

    // 8. Logout and assert token invalidation
    authed
        .post_json("/auth/logout", &json!({}))
        .await
        .assert_ok()
        .assert_json_path("ok", &json!(true));

    TestClient::new(router)
        .with_token(&token)
        .get("/auth/me")
        .await
        .assert_status(StatusCode::UNAUTHORIZED);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_concurrent_stock_reservation_race_condition() {
    let (root, db, url) = setup_test_db("concurrency");
    let (router, _) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router.clone());

    // Login Buyer
    let login = client
        .post_json(
            "/auth/login",
            &json!({ "email": DEMO_EMAIL, "password": DEMO_PASSWORD }),
        )
        .await
        .assert_ok()
        .json();
    let token = login["token"].as_str().expect("token").to_string();
    let authed = TestClient::new(router.clone()).with_token(&token);

    // Initial stock for SKU-LIMITED is exactly 2 units
    let initial_inv = client.get("/inventory/SKU-LIMITED").await.assert_ok().json();
    assert_eq!(initial_inv["quantity"], 2);

    // 5 concurrent buyers simultaneously compete for the 2 items
    let mut handles = Vec::new();
    for _ in 0..5 {
        let client_clone = authed.clone();
        handles.push(tokio::spawn(async move {
            client_clone
                .post_json("/orders", &json!({ "sku": "SKU-LIMITED", "quantity": 1 }))
                .await
        }));
    }

    let mut successes = 0;
    let mut conflicts = 0;
    for h in handles {
        let res = h.await.expect("task join");
        if res.status() == StatusCode::OK {
            successes += 1;
        } else if res.status() == StatusCode::CONFLICT {
            conflicts += 1;
        }
    }

    // Exactly 2 succeeded and 3 were denied with HTTP 409 Conflict
    assert_eq!(successes, 2, "exactly 2 orders must succeed");
    assert_eq!(conflicts, 3, "remaining 3 orders must conflict");

    // Stock must be 0 — strictly non-negative, proving no dirty writes / race conditions
    let final_inv = client.get("/inventory/SKU-LIMITED").await.assert_ok().json();
    assert_eq!(final_inv["quantity"], 0);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_authorization_boundary_between_users() {
    let (root, db, url) = setup_test_db("auth_boundary");
    let (router, _) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router.clone());

    // Login Buyer 1
    let login1 = client
        .post_json(
            "/auth/login",
            &json!({ "email": DEMO_EMAIL, "password": DEMO_PASSWORD }),
        )
        .await
        .assert_ok()
        .json();
    let token1 = login1["token"].as_str().expect("token1");
    let buyer1 = TestClient::new(router.clone()).with_token(token1);

    // Login Buyer 2
    let login2 = client
        .post_json(
            "/auth/login",
            &json!({ "email": BUYER2_EMAIL, "password": BUYER2_PASSWORD }),
        )
        .await
        .assert_ok()
        .json();
    let token2 = login2["token"].as_str().expect("token2");
    let buyer2 = TestClient::new(router.clone()).with_token(token2);

    // Buyer 1 creates order #1
    let order1 = buyer1
        .post_json("/orders", &json!({ "sku": "SKU-T", "quantity": 1 }))
        .await
        .assert_ok()
        .json();
    let order1_id = order1["data"]["id"].as_i64().expect("order id");

    // Buyer 2 attempts to inspect Buyer 1's order -> HTTP 403 Forbidden!
    buyer2
        .get(&format!("/orders/{order1_id}"))
        .await
        .assert_status(StatusCode::FORBIDDEN);

    // Buyer 2 attempts to pay Buyer 1's order -> HTTP 403 Forbidden!
    buyer2
        .post_json(&format!("/payments/orders/{order1_id}/pay"), &json!({}))
        .await
        .assert_status(StatusCode::FORBIDDEN);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_validation_error_uniform_response() {
    let (root, db, url) = setup_test_db("validation");
    let (router, _) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router.clone());

    let login = client
        .post_json(
            "/auth/login",
            &json!({ "email": DEMO_EMAIL, "password": DEMO_PASSWORD }),
        )
        .await
        .assert_ok()
        .json();
    let token = login["token"].as_str().expect("token");
    let authed = TestClient::new(router.clone()).with_token(token);

    // Empty SKU + zero quantity violates FormRequest validation
    let res = authed
        .post_json("/orders", &json!({ "sku": "", "quantity": 0 }))
        .await;

    res.assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let body = res.json();
    assert_eq!(body["success"], false);
    assert!(body["message"].is_string());

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_health_and_readiness_checks() {
    let (root, db, url) = setup_test_db("health");
    let (router, _) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router);

    let health = client.get("/healthz").await.assert_ok().json();
    assert_eq!(health["status"], "ok");
    assert_eq!(health["live"], true);

    let ready = client.get("/readyz").await.assert_ok().json();
    assert_eq!(ready["status"], "ready");
    assert_eq!(ready["ready"], true);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_pagination_and_metadata() {
    let (root, db, url) = setup_test_db("pagination");
    let (router, _) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router);

    // Page 1 with per_page = 2
    let res1 = client.get("/catalog?page=1&per_page=2").await.assert_ok().json();
    let data1 = res1["data"].as_array().expect("data array");
    assert_eq!(data1.len(), 2);
    assert_eq!(res1["meta"]["page"], 1);
    assert_eq!(res1["meta"]["per_page"], 2);
    assert_eq!(res1["meta"]["total"], 3);
    assert_eq!(res1["meta"]["total_pages"], 2);

    // Page 2 with per_page = 2 (remaining 1 item)
    let res2 = client.get("/catalog?page=2&per_page=2").await.assert_ok().json();
    let data2 = res2["data"].as_array().expect("data array");
    assert_eq!(data2.len(), 1);
    assert_eq!(res2["meta"]["page"], 2);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_atomic_database_transaction_rollback() {
    use sea_orm::{ConnectionTrait, Statement};
    use syathir::core::SyathirError;

    let (root, db, url) = setup_test_db("transaction_rollback");
    let (_, state) = build_app_with_url(&root, &url).await.expect("boot shop");

    // 1. Transaction that fails mid-flight -> MUST rollback
    let tx_fail = state
        .db
        .transaction(|tx| {
            Box::pin(async move {
                let stmt = Statement::from_sql_and_values(
                    tx.get_database_backend(),
                    "INSERT INTO products (sku, name, price_cents, description, created_at) VALUES ('SKU-GHOST', 'Ghost', 100, 'Rollback item', '2026-01-01')",
                    [],
                );
                tx.execute(stmt)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                // Simulate unexpected failure
                Err::<(), SyathirError>(SyathirError::Validation(
                    "simulated mid-flight crash".into(),
                ))
            })
        })
        .await;

    assert!(tx_fail.is_err());

    // Verify 'SKU-GHOST' does NOT exist in database!
    let ghost = syathir_shop::modules::catalog::api::get_product(&state, "SKU-GHOST").await;
    assert!(ghost.is_err(), "rolled back item must not exist");

    // 2. Transaction that succeeds -> MUST commit
    let tx_success = state
        .db
        .transaction(|tx| {
            Box::pin(async move {
                let stmt = Statement::from_sql_and_values(
                    tx.get_database_backend(),
                    "INSERT INTO products (sku, name, price_cents, description, created_at) VALUES ('SKU-COMMITTED', 'Committed', 999, 'Permanent item', '2026-01-01')",
                    [],
                );
                tx.execute(stmt)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                Ok::<(), SyathirError>(())
            })
        })
        .await;

    assert!(tx_success.is_ok());

    // Verify 'SKU-COMMITTED' DOES exist!
    let committed = syathir_shop::modules::catalog::api::get_product(&state, "SKU-COMMITTED").await;
    assert!(committed.is_ok(), "committed item must exist");
    assert_eq!(committed.unwrap().price_cents, 999);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_idempotent_payment_requests() {
    let (root, db, url) = setup_test_db("idempotent_pay");
    let (router, state) = build_app_with_url(&root, &url).await.expect("boot shop");
    let client = TestClient::new(router.clone());

    let login = client
        .post_json(
            "/auth/login",
            &json!({ "email": DEMO_EMAIL, "password": DEMO_PASSWORD }),
        )
        .await
        .assert_ok()
        .json();
    let token = login["token"].as_str().expect("token");

    // 1. Create order
    let authed = TestClient::new(router.clone()).with_token(token);
    let order_res = authed
        .post_json(
            "/orders",
            &json!({ "sku": "SKU-T", "quantity": 1 }),
        )
        .await
        .assert_ok()
        .json();
    let order_id = order_res["data"]["id"].as_i64().expect("order id");

    // 2. Pay order with Idempotency-Key
    let pay_client = TestClient::new(router.clone())
        .with_token(token)
        .with_header("Idempotency-Key", "idemp-key-abc-12345");

    let pay_res1 = pay_client
        .post_json(&format!("/payments/orders/{order_id}/pay"), &json!({}))
        .await;
    pay_res1.assert_ok();
    let body1 = pay_res1.json();
    assert_eq!(pay_res1.header("X-Idempotency-Status"), Some("saved"));
    assert_eq!(body1["data"]["order_id"], order_id);

    // Check queue has 1 job
    assert_eq!(state.queue.len().await, 1);

    // 3. Retry identical payment with the exact same Idempotency-Key
    let pay_res2 = pay_client
        .post_json(&format!("/payments/orders/{order_id}/pay"), &json!({}))
        .await;
    pay_res2.assert_ok();
    let body2 = pay_res2.json();
    assert_eq!(pay_res2.header("X-Idempotency-Status"), Some("cached"));
    assert_eq!(body1, body2);

    // Queue STILL only has 1 job (no double dispatch, no double charge)
    assert_eq!(state.queue.len().await, 1);

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_fail_closed_tenant_isolation() {
    use syathir::core::SyathirError;
    use syathir::http::{get, Router};

    let (root, db, url) = setup_test_db("tenant_fail_closed");
    let (_, state) = build_app_with_url(&root, &url).await.expect("boot shop");

    // 1. Calling with_tenant_transaction with empty or whitespace tenant ID must immediately fail-closed
    let empty_tenant_res = state
        .db
        .with_tenant_transaction("   ", |_tx| {
            Box::pin(async move {
                Ok::<(), SyathirError>(())
            })
        })
        .await;

    assert!(empty_tenant_res.is_err(), "empty tenant must fail closed");
    let err = empty_tenant_res.unwrap_err();
    assert!(err.to_string().contains("fail-closed"), "must specify fail-closed message");

    // 2. Extractor TenantContext without X-Tenant-ID must reject (fail-closed)
    let test_router = Router::new().route(
        "/tenant-guarded",
        get(|syathir::http::TenantContext(tenant_id): syathir::http::TenantContext| async move {
            format!("tenant:{tenant_id}")
        }),
    );
    let client = TestClient::new(test_router);

    // Request without tenant header -> blocked 401
    let unauthed = client.get("/tenant-guarded").await;
    unauthed.assert_status(StatusCode::UNAUTHORIZED);

    // Request with valid tenant header -> allowed
    let authed = client.with_header("X-Tenant-ID", "tenant-syathir-99").get("/tenant-guarded").await;
    authed.assert_ok();
    assert_eq!(String::from_utf8_lossy(&authed.body), "tenant:tenant-syathir-99");

    let _ = std::fs::remove_file(&db);
}

#[tokio::test]
async fn test_readiness_probe_custom_failure() {
    use syathir::http::App;

    // Test that when a dependency probe fails, /readyz returns 503 Service Unavailable,
    // while /healthz continues to return 200 OK (decoupled liveness).
    let app = App::new()
        .with_health_checks()
        .with_readiness_probe(|| async {
            Err::<(), String>("Connection to Redis replica timed out".into())
        });

    let client = TestClient::new(app.into_router());

    // Liveness is decoupled and MUST remain 200 OK
    let liveness = client.get("/healthz").await;
    liveness.assert_ok();
    assert_eq!(liveness.json()["status"], "ok");

    // Readiness executes probe and MUST return 503
    let readiness = client.get("/readyz").await;
    readiness.assert_status(StatusCode::SERVICE_UNAVAILABLE);
    let r_body = readiness.json();
    assert_eq!(r_body["status"], "unhealthy");
    assert_eq!(r_body["ready"], false);
    assert_eq!(r_body["error"], "Connection to Redis replica timed out");
}


