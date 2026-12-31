//! `OrderRepository` — migration-aware repository backed by `Record`, `ModelQuery`, and `DbExec`.

use super::models::Order;
use super::requests::CreateOrderRequest;
use super::requests::UpdateOrderRequest;
use syathir::orm::{DbExec, IntoParam, Record, Value};
use syathir::prelude::*;

pub struct OrderRepository;

impl OrderRepository {
    /// Paginate records (clamped per_page, fail-closed on active scope).
    pub async fn paginate<E: DbExec>(exec: &E, page: u64, per_page: u64) -> Result<Page<Order>> {
        Order::query(exec)
            .order_col_desc(Order::C_ID)
            .paginate(page.max(1), per_page.clamp(1, 100))
            .await
    }

    /// Fetch a single record by primary key (respecting soft deletes & active scope).
    pub async fn find<E: DbExec>(exec: &E, id: i64) -> Result<Order> {
        Order::find_or_fail(exec, id).await
    }

    /// Insert a validated record (automatically enforces active scopes & timestamps).
    pub async fn create<E: DbExec>(exec: &E, payload: CreateOrderRequest) -> Result<Order> {
        let mut fields: Vec<(&'static str, Value)> = Vec::new();
        fields.push((Order::COL_ID, payload.id.into_param()));
        fields.push((Order::COL_SKU, payload.sku.into_param()));
        fields.push((Order::COL_QTY, payload.qty.into_param()));
        fields.push((Order::COL_STATUS, payload.status.into_param()));
        Order::create(exec, &fields).await
    }

    /// Partially update a record by primary key (fail-closed on active scope).
    pub async fn update<E: DbExec>(
        exec: &E,
        id: i64,
        payload: UpdateOrderRequest,
    ) -> Result<Order> {
        let mut fields: Vec<(&'static str, Value)> = Vec::new();
        if let Some(v) = payload.sku {
            fields.push((Order::COL_SKU, v.into_param()));
        }
        if let Some(v) = payload.qty {
            fields.push((Order::COL_QTY, v.into_param()));
        }
        if let Some(v) = payload.status {
            fields.push((Order::COL_STATUS, v.into_param()));
        }
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "No fields provided for update".into(),
            ));
        }
        let mut updated = Order::query(exec)
            .where_col_eq(Order::C_ID, id)
            .update_returning(&fields)
            .await?;
        updated
            .pop()
            .ok_or_else(|| SyathirError::NotFound(format!("{} not found", Order::TABLE)))
    }

    /// Soft-delete (if `@soft_deletes`) or delete a record by primary key.
    pub async fn delete<E: DbExec>(exec: &E, id: i64) -> Result<u64> {
        Order::delete_by_id(exec, id).await
    }
}
