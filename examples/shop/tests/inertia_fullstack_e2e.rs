//! Full-stack End-to-End integration test suite for Syathir:
//! 1. Multi-tenant database runtime & Axum application bootstrapping.
//! 2. Inertia.js protocol lifecycle:
//!    - Initial cold browser request (HTML bootstrap `<div id="app" data-page="...">`).
//!    - Subsequent SPA visit (JSON payload with `X-Inertia: true` and `X-Inertia-Version`).
//!    - Stale client asset version mismatch (HTTP 409 Conflict + `X-Inertia-Location`).
//!    - Mutating request redirect (HTTP 303 See Other ensuring client switches to GET).
//!    - Hard location redirect (`Inertia::location` returning HTTP 409).
//! 3. Zero persistent test data cleanup (Rule 5).

use std::path::PathBuf;

use axum::http::StatusCode;

use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Extension, Router};
use serde_json::json;
use syathir::inertia::{Inertia, InertiaConfig};
use syathir_shop::build_app_with_url;
use syathir_test::TestClient;


const TEST_ASSET_VERSION: &str = "v2.0.0-hash-abc123";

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

fn cleanup_test_db(db_path: &std::path::Path) {
    let _ = std::fs::remove_file(db_path);
    let shm = db_path.with_extension("sqlite-shm");
    let wal = db_path.with_extension("sqlite-wal");
    let _ = std::fs::remove_file(shm);
    let _ = std::fs::remove_file(wal);
}

// Controller handlers showcasing production Inertia protocol in Syathir
async fn list_orders_page(inertia: Inertia) -> impl IntoResponse {
    let orders = vec![
        json!({ "id": 1, "sku": "SKU-T", "quantity": 2, "amount_cents": 3000 }),
        json!({ "id": 2, "sku": "SKU-MUG", "quantity": 1, "amount_cents": 1200 }),
    ];

    inertia.render("Orders/Index", json!({ "orders": orders }))
}

async fn store_order_page(inertia: Inertia) -> impl IntoResponse {
    // Mutation: redirect to newly created order view
    inertia.redirect("/web/orders/1")
}

async fn auth_boundary_page(inertia: Inertia) -> impl IntoResponse {
    // External/Auth boundary: hard reload location response
    inertia.location("/auth/login")
}

#[tokio::test]
async fn test_inertia_fullstack_protocol_e2e() {
    let (root, db_path, url) = setup_test_db("inertia-fullstack");

    // 1. Boot the full shop modular monolith
    let (shop_router, _state) = build_app_with_url(&root, &url).await.expect("boot shop");

    // 2. Configure server asset version for Inertia
    let inertia_config = InertiaConfig::new(TEST_ASSET_VERSION)
        .with_root_template(
            r#"<!DOCTYPE html>
<html>
<head><title>Syathir Enterprise Shop</title></head>
<body>@inertia</body>
</html>"#,
        )
        .into_arc();

    // 3. Mount Inertia web routes alongside API
    let web_router = Router::new()
        .route("/web/orders", get(list_orders_page).post(store_order_page))
        .route("/web/logout", get(auth_boundary_page))
        .layer(Extension(inertia_config));

    let app = shop_router.merge(web_router);
    let client = TestClient::new(app);

    // =========================================================================
    // Test Step A: Initial Cold Browser Reload (HTML Bootstrap)
    // =========================================================================
    let cold_res = client.get("/web/orders").await;
    assert_eq!(cold_res.status(), StatusCode::OK);
    assert_eq!(
        cold_res.header("content-type").unwrap(),
        "text/html; charset=utf-8"
    );

    let html = cold_res.text();
    assert!(html.contains("<title>Syathir Enterprise Shop</title>"));
    assert!(html.contains(r#"<div id="app" data-page='"#));
    assert!(html.contains("Orders/Index"));
    assert!(html.contains(TEST_ASSET_VERSION));

    // =========================================================================
    // Test Step B: Inertia SPA Visit with Version Match
    // =========================================================================
    let spa_client = client
        .clone()
        .with_header("X-Inertia", "true")
        .with_header("X-Inertia-Version", TEST_ASSET_VERSION);

    let spa_res = spa_client.get("/web/orders").await;
    assert_eq!(spa_res.status(), StatusCode::OK);
    assert_eq!(spa_res.header("x-inertia").unwrap(), "true");
    assert_eq!(spa_res.header("x-inertia-version").unwrap(), TEST_ASSET_VERSION);
    assert_eq!(
        spa_res.header("content-type").unwrap(),
        "application/json"
    );

    let page_json = spa_res.json();
    assert_eq!(page_json["component"], "Orders/Index");
    assert_eq!(page_json["version"], TEST_ASSET_VERSION);
    assert_eq!(page_json["url"], "/web/orders");
    let orders = page_json["props"]["orders"].as_array().unwrap();
    assert_eq!(orders.len(), 2);

    // =========================================================================
    // Test Step C: Asset Version Mismatch (HTTP 409 Conflict + Hard Reload)
    // =========================================================================
    let stale_client = client
        .clone()
        .with_header("X-Inertia", "true")
        .with_header("X-Inertia-Version", "v1.0.0-stale-hash");

    let conflict_res = stale_client.get("/web/orders").await;
    assert_eq!(conflict_res.status(), StatusCode::CONFLICT);
    assert_eq!(conflict_res.header("x-inertia").unwrap(), "true");
    assert_eq!(
        conflict_res.header("x-inertia-location").unwrap(),
        "/web/orders"
    );

    // =========================================================================
    // Test Step D: Mutating Operation Redirect (HTTP 303 See Other)
    // =========================================================================
    let mutation_client = client
        .clone()
        .with_header("X-Inertia", "true")
        .with_header("X-Inertia-Version", TEST_ASSET_VERSION);

    let redirect_res = mutation_client
        .post_json("/web/orders", &json!({ "sku": "SKU-T", "quantity": 1 }))
        .await;

    // Per Inertia spec: mutating requests MUST return 303 See Other so client follows with GET
    assert_eq!(redirect_res.status(), StatusCode::SEE_OTHER);
    assert_eq!(redirect_res.header("location").unwrap(), "/web/orders/1");
    assert_eq!(redirect_res.header("x-inertia").unwrap(), "true");

    // =========================================================================
    // Test Step E: Hard Location Abstraction (HTTP 409 Conflict)
    // =========================================================================
    let location_client = client.clone().with_header("X-Inertia", "true");
    let loc_res = location_client.get("/web/logout").await;

    assert_eq!(loc_res.status(), StatusCode::CONFLICT);
    assert_eq!(loc_res.header("x-inertia").unwrap(), "true");
    assert_eq!(loc_res.header("x-inertia-location").unwrap(), "/auth/login");

    // Rule 5: Zero Persistent Test Data cleanup
    cleanup_test_db(&db_path);
}
