//! `Order` domain model generated from `schema.syathir`.

use serde::{Deserialize, Serialize};
use syathir::orm::Model;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    pub id: i64,
    pub user_id: i64,
    pub sku: String,
    pub quantity: i64,
    pub amount_cents: i64,
    pub status: String,
    pub created_at: String,
}

impl Model for Order {
    type Key = i64;

    fn key(&self) -> Self::Key {
        self.id
    }
}
