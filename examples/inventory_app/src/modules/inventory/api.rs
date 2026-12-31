//! Public cross-module contract for `inventory`.
//!
//! Other modules (such as `orders`) may only import from `crate::modules::inventory::api::*`,
//! enforced statically by `syathir check`.

use syathir::prelude::*;
use syathir::DistributedLock;

use super::services;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockReservation {
    pub sku: String,
    pub reserved_qty: i64,
    pub remaining_on_hand: i64,
    pub outbox_event_id: String,
}

pub async fn reserve_stock(
    db: &Db,
    lock: &DistributedLock,
    outbox: &DatabaseOutbox,
    tenant_id: i64,
    sku: &str,
    qty: i64,
) -> syathir::Result<StockReservation> {
    if qty <= 0 {
        return Err(SyathirError::Validation(
            "qty must be greater than zero".into(),
        ));
    }
    let receipt = services::apply_stock_delta(
        db,
        lock,
        outbox,
        tenant_id,
        sku,
        -qty,
        "order_reservation",
        &[],
    )
    .await?;
    Ok(StockReservation {
        sku: receipt.sku,
        reserved_qty: qty,
        remaining_on_hand: receipt.new_on_hand,
        outbox_event_id: receipt.outbox_event_id,
    })
}
