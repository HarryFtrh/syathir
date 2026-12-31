//! `CreateUserRequest` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{FormRequest, Validate};

#[derive(Debug, Deserialize, Validate)]
pub struct CreateUserRequest {
    pub id: i64,
    #[validate(length(min = 1), email)]
    pub email: String,
    #[validate(length(max = 100))]
    pub name: String,
    pub is_active: bool,
}

#[async_trait]
impl FormRequest for CreateUserRequest {
    async fn authorize(&self) -> bool {
        true
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateUserRequest {
    #[validate(email)]
    pub email: Option<String>,
    #[validate(length(max = 100))]
    pub name: Option<String>,
    pub is_active: Option<bool>,
}

#[async_trait]
impl FormRequest for UpdateUserRequest {
    async fn authorize(&self) -> bool {
        true
    }
}
