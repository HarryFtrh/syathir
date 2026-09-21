//! Syathir Shop library — shared by the binary and tests.

pub mod modules;
pub mod seed;
pub mod state;

use std::path::Path;

use axum::Router;
use syathir::prelude::*;

use modules::catalog::CatalogModule;
use modules::inventory::InventoryModule;
use modules::orders::OrdersModule;
use modules::payments::PaymentsModule;
use modules::users::UsersModule;
use seed::DEMO_EMAIL;
use seed::DEMO_PASSWORD;
use state::ShopState;

/// Build the HTTP router (no bind) — for `serve` and tests.
pub async fn build_app(root: &Path) -> Result<(Router, ShopState)> {
    let shop = seed::boot(root).await?;
    build_from_state(shop)
}

/// Build the HTTP router with a specific database URL.
pub async fn build_app_with_url(root: &Path, db_url: &str) -> Result<(Router, ShopState)> {
    let shop = seed::boot_with_url(root, db_url).await?;
    build_from_state(shop)
}

fn build_from_state(shop: ShopState) -> Result<(Router, ShopState)> {
    let auth = shop.auth.clone();
    let state = shop.clone();
    let app = App::new()
        .with_health_checks()
        .with_database(shop.db.clone())
        .route("/", get(home))
        .module(&UsersModule)
        .module(&CatalogModule)
        .module(&InventoryModule)
        .module(&OrdersModule)
        .module(&PaymentsModule)
        .with_idempotency(IdempotencyStore::new())
        .with_extension(shop)
        .with_auth(auth)
        .with_defaults();

    Ok((app.into_router(), state))
}

async fn home() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "app": "syathir-shop",
        "architecture": "modular-monolith",
        "modules": ["users", "catalog", "inventory", "orders", "payments"],
        "demo": { "email": DEMO_EMAIL, "password": DEMO_PASSWORD },
        "flow": [
            "POST /auth/login",
            "GET  /catalog",
            "GET  /inventory/{sku}",
            "POST /orders  { sku, quantity }",
            "POST /payments/orders/{id}/pay",
            "POST /auth/logout"
        ]
    }))
}