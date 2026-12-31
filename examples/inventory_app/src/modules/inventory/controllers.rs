use syathir::prelude::*;
use syathir::DistributedLock;

use super::models::{AdjustStockInput, CreateItemInput, InventoryItem, StockAdjustmentReceipt};
use super::services;

fn extract_tenant_id(headers: &HeaderMap) -> syathir::Result<i64> {
    let raw = headers
        .get("x-tenant-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SyathirError::Validation("Missing X-Tenant-Id header".into()))?;
    raw.parse::<i64>()
        .map_err(|_| SyathirError::Validation("X-Tenant-Id must be a valid integer".into()))
}

pub async fn index(
    headers: HeaderMap,
    Extension(db): Extension<Db>,
) -> ApiResult<Vec<InventoryItem>> {
    let tenant_id = extract_tenant_id(&headers)?;
    let items = services::list_items(&db, tenant_id).await?;
    ok(items)
}

pub async fn store(
    headers: HeaderMap,
    Extension(db): Extension<Db>,
    ValidatedJson(input): ValidatedJson<CreateItemInput>,
) -> std::result::Result<impl IntoResponse, ApiError> {
    let tenant_id = extract_tenant_id(&headers)?;
    let item = services::create_item(&db, tenant_id, &input).await?;
    created(item)
}

pub async fn adjust(
    headers: HeaderMap,
    Extension(db): Extension<Db>,
    Extension(lock): Extension<DistributedLock>,
    Extension(outbox): Extension<DatabaseOutbox>,
    ValidatedJson(input): ValidatedJson<AdjustStockInput>,
) -> ApiResult<StockAdjustmentReceipt> {
    let tenant_id = extract_tenant_id(&headers)?;
    let receipt = services::apply_stock_delta(
        &db,
        &lock,
        &outbox,
        tenant_id,
        &input.sku,
        input.delta,
        &input.reason,
        &input.approvers,
    )
    .await?;
    ok(receipt)
}
