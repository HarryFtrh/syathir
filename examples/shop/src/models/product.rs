//! `Product` domain model generated from `schema.syathir`.

use serde::{Deserialize, Serialize};
use syathir::orm::Model;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price_cents: i64,
    pub description: Option<String>,
    pub stock: i64,
    pub created_at: String,
}

impl Model for Product {
    type Key = i64;

    fn key(&self) -> Self::Key {
        self.id
    }
}
