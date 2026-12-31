//! `CreateOrderRequest` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct CreateOrderRequest {
    #[validate(range(min = 1))]
    pub item_id: i64,
    #[validate(range(min = 1))]
    pub quantity: i64,
}

#[async_trait]
impl FormRequest for CreateOrderRequest {
    async fn authorize(&self) -> bool {
        true
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateOrderRequest {
    #[validate(range(min = 1))]
    pub item_id: Option<i64>,
    #[validate(range(min = 1))]
    pub quantity: Option<i64>,
}

#[async_trait]
impl FormRequest for UpdateOrderRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
