//! HTTP routes for `catalog`.

use axum::Extension;
use syathir::prelude::*;

use super::api;
use crate::state::ShopState;

pub(crate) fn router() -> Router {
    Router::new()
        .route("/", get(index))
        .route("/{sku}", get(show))
}

async fn index(
    Extension(state): Extension<ShopState>,
    axum::extract::Query(pagination): axum::extract::Query<PaginationQuery>,
) -> HttpResult<Json<serde_json::Value>> {
    let all = api::list_products(&state).await?;
    let total = all.len() as u64;
    let offset = pagination.offset() as usize;
    let limit = pagination.limit() as usize;

    let paged: Vec<_> = all.into_iter().skip(offset).take(limit).collect();
    let meta = PaginationMeta::new(pagination.page, pagination.per_page, total);
    Ok(Json(serde_json::json!({
        "data": paged,
        "meta": meta
    })))
}

async fn show(
    Extension(state): Extension<ShopState>,
    axum::extract::Path(sku): axum::extract::Path<String>,
) -> HttpResult<Json<serde_json::Value>> {
    let product = api::get_product(&state, &sku).await?;
    Ok(Json(serde_json::json!({ "data": product })))
}
