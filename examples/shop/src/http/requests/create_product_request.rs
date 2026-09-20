//! `CreateProductRequest` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct CreateProductRequest {
    #[validate(length(max = 50))]
    pub sku: String,
    #[validate(length(max = 150))]
    pub name: String,
    #[validate(range(min = 0))]
    pub price_cents: i64,
    pub description: Option<String>,
    #[validate(range(min = 0))]
    pub stock: i64,
}

#[async_trait]
impl FormRequest for CreateProductRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
