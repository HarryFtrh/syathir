//! HTTP routes for `inventory`.

use axum::Extension;
use syathir::prelude::*;

use super::api;
use crate::state::ShopState;

pub(crate) fn router() -> Router {
    Router::new().route("/{sku}", get(show))
}

async fn show(
    Extension(state): Extension<ShopState>,
    axum::extract::Path(sku): axum::extract::Path<String>,
) -> HttpResult<Json<serde_json::Value>> {
    let stock = api::check_stock(&state, &sku).await?;
    let qty = stock.map(|s| s.quantity).unwrap_or(0);
    Ok(Json(serde_json::json!({ "sku": sku, "quantity": qty })))
}
