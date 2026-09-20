//! Public API of `orders` — only surface other modules may call.

use syathir::core::{Result, SyathirError};

use super::domain::{self, Order};
use crate::state::ShopState;

pub async fn create(state: &ShopState, user_id: i64, sku: &str, quantity: i64) -> Result<Order> {
    if quantity <= 0 {
        return Err(SyathirError::Validation(
            "quantity must be positive".into(),
        ));
    }
    // 1. Cross-module synchronous contract to Catalog: fetch official product & price
    let product = crate::modules::catalog::api::get_product(state, sku).await?;
    let total_cents = product.price_cents * quantity;

    // 2. Cross-module synchronous contract to Inventory: reserve available units
    crate::modules::inventory::api::reserve_stock(state, sku, quantity).await?;

    // 3. Persist order within orders bounded context
    domain::insert(&state.db, user_id, sku, total_cents).await
}

pub async fn get(state: &ShopState, order_id: i64) -> Result<Order> {
    domain::find(&state.db, order_id)
        .await?
        .ok_or_else(|| SyathirError::NotFound(format!("order {order_id}")))
}

pub async fn list_mine(state: &ShopState, user_id: i64) -> Result<Vec<Order>> {
    domain::list_for_user(&state.db, user_id).await
}

pub async fn mark_paid(state: &ShopState, order_id: i64) -> Result<()> {
    let order = get(state, order_id).await?;
    if order.status == "paid" {
        return Err(SyathirError::Validation("order already paid".into()));
    }
    domain::mark_paid(&state.db, order_id).await
}
