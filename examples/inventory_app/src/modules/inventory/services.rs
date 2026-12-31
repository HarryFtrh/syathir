use std::time::Duration;

use syathir::prelude::*;
use syathir::{ApprovalChain, ApprovalDecision, ApprovalStatus, ApprovalStep, DistributedLock};

use super::models::{CreateItemInput, InventoryItem, StockAdjustmentReceipt};

pub async fn list_items(db: &Db, tenant_id: i64) -> syathir::Result<Vec<InventoryItem>> {
    db.table(InventoryItem::TABLE)
        .where_col_eq(InventoryItem::C_TENANT_ID, tenant_id)
        .order_col_asc(InventoryItem::C_ID)
        .get_as::<InventoryItem>()
        .await
}

pub async fn create_item(
    db: &Db,
    tenant_id: i64,
    input: &CreateItemInput,
) -> syathir::Result<InventoryItem> {
    let sku = input.sku.trim();
    let name = input.name.trim();
    if sku.is_empty() || name.is_empty() {
        return Err(SyathirError::Validation(
            "sku and name must not be empty".into(),
        ));
    }
    if input.initial_stock < 0 {
        return Err(SyathirError::Validation(
            "initial_stock must be >= 0".into(),
        ));
    }

    db.exec(
        "INSERT INTO inventory_items (tenant_id, sku, name, on_hand) VALUES (?, ?, ?, ?)",
        params![
            tenant_id,
            sku.to_string(),
            name.to_string(),
            input.initial_stock
        ],
    )
    .await?;

    let mut rows = db
        .table(InventoryItem::TABLE)
        .where_col_eq(InventoryItem::C_TENANT_ID, tenant_id)
        .where_col_eq(InventoryItem::C_SKU, sku.to_string())
        .get_as::<InventoryItem>()
        .await?;
    rows.pop()
        .ok_or_else(|| SyathirError::NotFound(format!("SKU '{sku}' not found after insert")))
}

#[allow(clippy::too_many_arguments)]
pub async fn apply_stock_delta(
    db: &Db,
    lock: &DistributedLock,
    outbox: &DatabaseOutbox,
    tenant_id: i64,
    sku: &str,
    delta: i64,
    reason: &str,
    approvers: &[String],
) -> syathir::Result<StockAdjustmentReceipt> {
    let sku_clean = sku.trim().to_string();
    if sku_clean.is_empty() || delta == 0 {
        return Err(SyathirError::Validation(
            "sku must be non-empty and delta must be non-zero".into(),
        ));
    }

    // Large manual write-downs (>= 100 units) require 2 distinct warehouse_mgr approvals.
    let approval_status = if reason != "order_reservation" && delta <= -100 {
        let mut chain =
            ApprovalChain::new(vec![
                ApprovalStep::new("large_write_down", "warehouse_mgr").min_approvals(2)
            ])?;
        let mut status = ApprovalStatus::Pending;
        for actor in approvers {
            status = chain.decide(
                actor.clone(),
                "warehouse_mgr",
                ApprovalDecision::Approve,
                Some(reason.to_string()),
            )?;
        }
        if status != ApprovalStatus::Approved {
            return Err(SyathirError::Forbidden);
        }
        "approved".to_string()
    } else {
        "not_required".to_string()
    };

    let reason_owned = reason.to_string();
    let lock_key = format!("inventory:{tenant_id}:{sku_clean}");
    let (new_on_hand, outbox_event_id) = lock
        .with_lease(&lock_key, Duration::from_secs(10), |_fencing_token| {
            let sku_inner = sku_clean.clone();
            let reason_inner = reason_owned.clone();
            async move {
                let tx = db.begin().await?;
                let row = tx
                    .query_one(
                        "SELECT id, on_hand FROM inventory_items WHERE tenant_id = ? AND sku = ?",
                        params![tenant_id, sku_inner.clone()],
                    )
                    .await?
                    .ok_or_else(|| {
                        SyathirError::NotFound(format!("SKU '{sku_inner}' not found"))
                    })?;
                let item_id = row.i("id");
                let current_on_hand = row.i("on_hand");
                let next_on_hand = current_on_hand.checked_add(delta).ok_or_else(|| {
                    SyathirError::Validation("stock arithmetic overflow".into())
                })?;
                if next_on_hand < 0 {
                    return Err(SyathirError::Conflict(format!(
                        "Insufficient stock for SKU '{sku_inner}' (on_hand={current_on_hand}, delta={delta})"
                    )));
                }

                tx.exec(
                    "UPDATE inventory_items SET on_hand = ? WHERE id = ? AND tenant_id = ?",
                    params![next_on_hand, item_id, tenant_id],
                )
                .await?;
                tx.exec(
                    "INSERT INTO stock_movements (tenant_id, sku, delta, reason) VALUES (?, ?, ?, ?)",
                    params![tenant_id, sku_inner.clone(), delta, reason_inner.clone()],
                )
                .await?;
                let event_id = outbox
                    .record_in_tx(
                        &tx,
                        "stock.movement.posted",
                        &serde_json::json!({
                            "tenant_id": tenant_id,
                            "sku": sku_inner,
                            "delta": delta,
                            "on_hand": next_on_hand,
                            "reason": reason_inner,
                        }),
                    )
                    .await?;
                tx.commit().await?;
                Ok((next_on_hand, event_id))
            }
        })
        .await?;

    Ok(StockAdjustmentReceipt {
        sku: sku_clean,
        new_on_hand,
        outbox_event_id,
        approval_status,
    })
}
