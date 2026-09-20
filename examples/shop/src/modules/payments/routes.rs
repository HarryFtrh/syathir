//! HTTP routes for `payments`.

use axum::Extension;
use syathir::prelude::*;

use crate::modules::payments::api;
use crate::state::ShopState;

pub(crate) fn router() -> Router {
    Router::new().route("/orders/{order_id}/pay", post(pay))
}

async fn pay(
    Extension(state): Extension<ShopState>,
    AuthUser(user): AuthUser,
    axum::extract::Path(order_id): axum::extract::Path<i64>,
) -> HttpResult<Json<serde_json::Value>> {
    let receipt = api::pay_order(&state, user.id, order_id).await?;
    Ok(Json(serde_json::json!({ "data": receipt })))
}
