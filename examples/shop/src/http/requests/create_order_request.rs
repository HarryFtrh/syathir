//! `CreateOrderRequest` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct CreateOrderRequest {
    pub user_id: i64,
    #[validate(length(max = 50))]
    pub sku: String,
    #[validate(range(min = 1))]
    pub quantity: i64,
    #[validate(range(min = 0))]
    pub amount_cents: i64,
    #[validate(length(min = 1))]
    pub status: String,
}

#[async_trait]
impl FormRequest for CreateOrderRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
