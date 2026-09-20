//! Public contract of `catalog` — only surface other modules may call.

use syathir::core::{Result, SyathirError};

pub use super::domain::Product;
use super::domain;
use crate::state::ShopState;

pub async fn get_product(state: &ShopState, sku: &str) -> Result<Product> {
    domain::find_by_sku(&state.db, sku)
        .await?
        .ok_or_else(|| SyathirError::NotFound(format!("product sku `{sku}`")))
}

pub async fn list_products(state: &ShopState) -> Result<Vec<Product>> {
    domain::list_all(&state.db).await
}

pub async fn seed_product(state: &ShopState, sku: &str, name: &str, price_cents: i64, description: &str) -> Result<Product> {
    if let Some(existing) = domain::find_by_sku(&state.db, sku).await? {
        return Ok(existing);
    }
    domain::insert_product(&state.db, sku, name, price_cents, description).await
}
