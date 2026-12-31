//! `InventoryItem` domain model generated from `schema.syathir`.

use serde::{Deserialize, Serialize};
use syathir::orm::Model;
use syathir::Record;

#[derive(Clone, Debug, Serialize, Deserialize, Record)]
#[table("inventory_items")]
#[timestamps]
pub struct InventoryItem {
    #[pk(manual)]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub sku: String,
    pub name: String,
    pub on_hand: i64,
    #[skip_insert]
    #[skip_update]
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[skip_insert]
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl Model for InventoryItem {
    type Key = i64;

    fn key(&self) -> Self::Key {
        self.id
    }
}
