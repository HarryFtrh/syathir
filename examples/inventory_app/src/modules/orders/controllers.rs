use syathir::prelude::*;
use syathir::DistributedLock;

use super::models::{CreateOrderInput, Order, OrderPlacedResponse};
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

pub async fn index(headers: HeaderMap, Extension(db): Extension<Db>) -> ApiResult<Vec<Order>> {
    let tenant_id = extract_tenant_id(&headers)?;
    let orders = services::list_orders(&db, tenant_id).await?;
    ok(orders)
}

pub async fn store(
    headers: HeaderMap,
    Extension(db): Extension<Db>,
    Extension(lock): Extension<DistributedLock>,
    Extension(outbox): Extension<DatabaseOutbox>,
    ValidatedJson(input): ValidatedJson<CreateOrderInput>,
) -> CreatedResult<OrderPlacedResponse> {
    let tenant_id = extract_tenant_id(&headers)?;
    let placed = services::place_order(&db, &lock, &outbox, tenant_id, &input).await?;
    created(placed)
}
