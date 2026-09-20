//! HTTP routes for `orders`.

use async_trait::async_trait;
use axum::Extension;
use serde::Deserialize;
use syathir::prelude::*;

use crate::modules::orders::api;
use crate::state::ShopState;

pub(crate) fn router() -> Router {
    Router::new()
        .route("/", get(index).post(store))
        .route("/{id}", get(show))
}

#[derive(Debug, Deserialize, Validate)]
struct CreateOrder {
    #[validate(length(min = 1, max = 64))]
    sku: String,
    #[serde(default = "default_qty")]
    #[validate(range(min = 1))]
    quantity: i64,
}

fn default_qty() -> i64 {
    1
}

#[async_trait]
impl FormRequest for CreateOrder {
    async fn authorize(&self) -> bool {
        true
    }
}

async fn index(
    Extension(state): Extension<ShopState>,
    AuthUser(user): AuthUser,
) -> HttpResult<Json<serde_json::Value>> {
    let orders = api::list_mine(&state, user.id).await?;
    Ok(Json(serde_json::json!({ "data": orders })))
}

async fn store(
    Extension(state): Extension<ShopState>,
    AuthUser(user): AuthUser,
    FormReq(body): FormReq<CreateOrder>,
) -> HttpResult<Json<serde_json::Value>> {
    let order = api::create(&state, user.id, &body.sku, body.quantity).await?;
    Ok(Json(serde_json::json!({ "data": order })))
}

async fn show(
    Extension(state): Extension<ShopState>,
    AuthUser(user): AuthUser,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> HttpResult<Json<serde_json::Value>> {
    let order = api::get(&state, id).await?;
    if order.user_id != user.id {
        return Err(ApiError::forbidden());
    }
    Ok(Json(serde_json::json!({ "data": order })))
}
