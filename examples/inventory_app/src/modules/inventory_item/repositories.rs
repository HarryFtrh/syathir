//! `InventoryItemRepository` — migration-aware repository backed by `Record`, `ModelQuery`, and `DbExec`.

use super::models::InventoryItem;
use super::requests::CreateInventoryItemRequest;
use super::requests::UpdateInventoryItemRequest;
use syathir::orm::{DbExec, IntoParam, Record, Value};
use syathir::prelude::*;

pub struct InventoryItemRepository;

impl InventoryItemRepository {
    /// Paginate records (clamped per_page, fail-closed on active scope).
    pub async fn paginate<E: DbExec>(
        exec: &E,
        page: u64,
        per_page: u64,
    ) -> Result<Page<InventoryItem>> {
        InventoryItem::query(exec)
            .order_col_desc(InventoryItem::C_ID)
            .paginate(page.max(1), per_page.clamp(1, 100))
            .await
    }

    /// Fetch a single record by primary key (respecting soft deletes & active scope).
    pub async fn find<E: DbExec>(exec: &E, id: i64) -> Result<InventoryItem> {
        InventoryItem::find_or_fail(exec, id).await
    }

    /// Insert a validated record (automatically enforces active scopes & timestamps).
    pub async fn create<E: DbExec>(
        exec: &E,
        payload: CreateInventoryItemRequest,
    ) -> Result<InventoryItem> {
        let mut fields: Vec<(&'static str, Value)> = Vec::new();
        fields.push((InventoryItem::COL_ID, payload.id.into_param()));
        fields.push((InventoryItem::COL_SKU, payload.sku.into_param()));
        fields.push((InventoryItem::COL_NAME, payload.name.into_param()));
        fields.push((InventoryItem::COL_ON_HAND, payload.on_hand.into_param()));
        InventoryItem::create(exec, &fields).await
    }

    /// Partially update a record by primary key (fail-closed on active scope).
    pub async fn update<E: DbExec>(
        exec: &E,
        id: i64,
        payload: UpdateInventoryItemRequest,
    ) -> Result<InventoryItem> {
        let mut fields: Vec<(&'static str, Value)> = Vec::new();
        if let Some(v) = payload.sku {
            fields.push((InventoryItem::COL_SKU, v.into_param()));
        }
        if let Some(v) = payload.name {
            fields.push((InventoryItem::COL_NAME, v.into_param()));
        }
        if let Some(v) = payload.on_hand {
            fields.push((InventoryItem::COL_ON_HAND, v.into_param()));
        }
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "No fields provided for update".into(),
            ));
        }
        let mut updated = InventoryItem::query(exec)
            .where_col_eq(InventoryItem::C_ID, id)
            .update_returning(&fields)
            .await?;
        updated
            .pop()
            .ok_or_else(|| SyathirError::NotFound(format!("{} not found", InventoryItem::TABLE)))
    }

    /// Soft-delete (if `@soft_deletes`) or delete a record by primary key.
    pub async fn delete<E: DbExec>(exec: &E, id: i64) -> Result<u64> {
        InventoryItem::delete_by_id(exec, id).await
    }
}
