use syathir::prelude::*;
use syathir::DistributedLock;

// Cross-module dependency goes strictly through `inventory::api` (verified by `syathir check`).
use crate::modules::inventory::api as inventory_api;

use super::models::{CreateOrderInput, Order, OrderPlacedResponse};

pub async fn list_orders(db: &Db, tenant_id: i64) -> syathir::Result<Vec<Order>> {
    db.table(Order::TABLE)
        .where_col_eq(Order::C_TENANT_ID, tenant_id)
        .order_col_desc(Order::C_ID)
        .get_as::<Order>()
        .await
}

pub async fn place_order(
    db: &Db,
    lock: &DistributedLock,
    outbox: &DatabaseOutbox,
    tenant_id: i64,
    input: &CreateOrderInput,
) -> syathir::Result<OrderPlacedResponse> {
    let sku = input.sku.trim();
    if sku.is_empty() || input.qty <= 0 {
        return Err(SyathirError::Validation(
            "sku must be non-empty and qty must be > 0".into(),
        ));
    }

    let reservation =
        inventory_api::reserve_stock(db, lock, outbox, tenant_id, sku, input.qty).await?;

    db.exec(
        "INSERT INTO orders (tenant_id, sku, qty, status) VALUES (?, ?, ?, ?)",
        params![
            tenant_id,
            reservation.sku.clone(),
            reservation.reserved_qty,
            "confirmed".to_string()
        ],
    )
    .await?;

    let mut rows = db
        .table(Order::TABLE)
        .where_col_eq(Order::C_TENANT_ID, tenant_id)
        .order_col_desc(Order::C_ID)
        .limit(1)
        .get_as::<Order>()
        .await?;
    let order = rows
        .pop()
        .ok_or_else(|| SyathirError::Internal("Order missing after insert".into()))?;

    Ok(OrderPlacedResponse {
        order,
        remaining_on_hand: reservation.remaining_on_hand,
        stock_event_id: reservation.outbox_event_id,
    })
}
