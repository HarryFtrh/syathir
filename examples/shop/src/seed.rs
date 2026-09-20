//! Boot helpers: DB migrate + seed catalog, inventory, and demo buyer.

use std::path::Path;
use std::sync::Arc;

use syathir::auth::UserProvider;
use syathir::prelude::*;

use crate::modules::catalog;
use crate::modules::inventory;
use crate::state::ShopState;

pub const DEMO_EMAIL: &str = "buyer@syathir.test";
pub const DEMO_PASSWORD: &str = "password";
pub const BUYER2_EMAIL: &str = "buyer2@syathir.test";
pub const BUYER2_PASSWORD: &str = "password";

pub async fn boot(app_root: &Path) -> Result<ShopState> {
    let url = if let Ok(u) = std::env::var("DATABASE_URL") {
        u
    } else {
        let db_file = app_root.join("database").join("shop.sqlite");
        if let Some(parent) = db_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path = db_file.to_string_lossy().replace('\\', "/");
        format!("sqlite:{path}?mode=rwc")
    };
    boot_with_url(app_root, &url).await
}

pub async fn boot_with_url(app_root: &Path, db_url: &str) -> Result<ShopState> {
    let db = boot_database_url(app_root, db_url).await?;
    let users = Arc::new(MemoryUserProvider::new());
    seed_users(&users).await?;
    let auth = Auth::new(users.clone() as Arc<dyn UserProvider>);

    let events = Arc::new(EventBus::new());
    let queue = Arc::new(MemoryQueue::new());
    let notify = Arc::new(Notifier::new());

    let state = ShopState::new(db, users, auth, events, queue, notify);

    // Seed catalog and warehouse inventory
    seed_catalog_and_inventory(&state).await?;

    Ok(state)
}

pub async fn seed_users(users: &MemoryUserProvider) -> Result<()> {
    if users.find_by_email(DEMO_EMAIL).await?.is_some() {
        return Ok(());
    }
    let hashed_password = hash_password(DEMO_PASSWORD)?;
    users
        .insert(
            User {
                id: 1,
                email: DEMO_EMAIL.into(),
                name: "Demo Buyer".into(),
            },
            hashed_password.clone(),
        )
        .await;

    users
        .insert(
            User {
                id: 2,
                email: BUYER2_EMAIL.into(),
                name: "Second Buyer".into(),
            },
            hashed_password,
        )
        .await;

    tracing::info!("seeded users: {DEMO_EMAIL} and {BUYER2_EMAIL}");
    Ok(())
}

pub async fn seed_catalog_and_inventory(state: &ShopState) -> Result<()> {
    // 1. Seed Catalog Products
    catalog::api::seed_product(
        state,
        "SKU-T",
        "Syathir Organic T-Shirt",
        1500,
        "Premium combed cotton tee with Syathir logo",
    )
    .await?;

    catalog::api::seed_product(
        state,
        "SKU-HOODIE",
        "Syathir Developer Hoodie",
        4500,
        "Warm heavy-blend fleece hoodie for late night hacking",
    )
    .await?;

    catalog::api::seed_product(
        state,
        "SKU-LIMITED",
        "Limited Flash Drop",
        500,
        "Super rare collectible item with only 2 units available",
    )
    .await?;

    // 2. Seed Warehouse Stock
    inventory::api::set_stock(state, "SKU-T", 100).await?;
    inventory::api::set_stock(state, "SKU-HOODIE", 50).await?;
    inventory::api::set_stock(state, "SKU-LIMITED", 2).await?;

    tracing::info!("seeded catalog products & warehouse inventory");
    Ok(())
}
