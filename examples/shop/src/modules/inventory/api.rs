//! Public contract of `inventory` — only surface other modules may call.

use syathir::core::Result;

pub use super::domain::StockItem;
use super::domain;
use crate::state::ShopState;

pub async fn check_stock(state: &ShopState, sku: &str) -> Result<Option<StockItem>> {
    domain::get_stock(&state.db, sku).await
}

pub async fn set_stock(state: &ShopState, sku: &str, quantity: i64) -> Result<()> {
    domain::set_stock(&state.db, sku, quantity).await
}

pub async fn reserve_stock(state: &ShopState, sku: &str, qty: i64) -> Result<()> {
    domain::reserve(&state.db, sku, qty).await
}

pub async fn release_stock(state: &ShopState, sku: &str, qty: i64) -> Result<()> {
    domain::release(&state.db, sku, qty).await
}

