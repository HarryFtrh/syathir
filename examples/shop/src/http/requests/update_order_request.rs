//! `UpdateOrderRequest` partial update validation DTO generated from `schema.syathir`.
//! All fields are optional to support HTTP PATCH / partial updates.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateOrderRequest {
    pub user_id: Option<i64>,
    #[validate(length(max = 50))]
    pub sku: Option<String>,
    #[validate(range(min = 1))]
    pub quantity: Option<i64>,
    #[validate(range(min = 0))]
    pub amount_cents: Option<i64>,
    pub status: Option<String>,
}

#[async_trait]
impl FormRequest for UpdateOrderRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
