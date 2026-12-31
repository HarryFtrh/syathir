//! `CreateOrderRequest` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct CreateOrderRequest {
    pub id: i64,
    #[validate(length(max = 64))]
    pub sku: String,
    pub qty: i64,
    #[validate(length(max = 32))]
    pub status: String,
}

#[async_trait]
impl FormRequest for CreateOrderRequest {
    async fn authorize(&self) -> bool {
        true
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateOrderRequest {
    #[validate(length(max = 64))]
    pub sku: Option<String>,
    pub qty: Option<i64>,
    #[validate(length(max = 32))]
    pub status: Option<String>,
}

#[async_trait]
impl FormRequest for UpdateOrderRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
