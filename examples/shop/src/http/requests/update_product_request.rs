//! `UpdateProductRequest` partial update validation DTO generated from `schema.syathir`.
//! All fields are optional to support HTTP PATCH / partial updates.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateProductRequest {
    #[validate(length(max = 50))]
    pub sku: Option<String>,
    #[validate(length(max = 150))]
    pub name: Option<String>,
    #[validate(range(min = 0))]
    pub price_cents: Option<i64>,
    pub description: Option<String>,
    #[validate(range(min = 0))]
    pub stock: Option<i64>,
}

#[async_trait]
impl FormRequest for UpdateProductRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
