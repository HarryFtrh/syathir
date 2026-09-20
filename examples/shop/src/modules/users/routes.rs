//! HTTP routes for `users`.

use axum::Extension;
use syathir::prelude::*;

use crate::modules::users::api;
use crate::state::ShopState;

pub(crate) fn router() -> Router {
    Router::new().route("/me", get(profile))
}

async fn profile(
    Extension(state): Extension<ShopState>,
    AuthUser(user): AuthUser,
) -> HttpResult<Json<serde_json::Value>> {
    let full = api::get(&state, user.id).await?;
    Ok(Json(serde_json::json!({
        "id": full.id,
        "email": full.email,
        "name": full.name
    })))
}
