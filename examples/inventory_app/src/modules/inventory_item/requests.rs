//! `CreateInventoryItemRequest` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct CreateInventoryItemRequest {
    #[validate(length(max = 64))]
    pub sku: String,
    #[validate(length(max = 160))]
    pub name: String,
    #[validate(range(min = 0))]
    pub on_hand: i64,
}

#[async_trait]
impl FormRequest for CreateInventoryItemRequest {
    async fn authorize(&self) -> bool {
        true
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateInventoryItemRequest {
    #[validate(length(max = 64))]
    pub sku: Option<String>,
    #[validate(length(max = 160))]
    pub name: Option<String>,
    #[validate(range(min = 0))]
    pub on_hand: Option<i64>,
}

#[async_trait]
impl FormRequest for UpdateInventoryItemRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
