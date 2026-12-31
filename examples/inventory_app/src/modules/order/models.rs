//! `Order` domain model generated from `schema.syathir`.

use serde::{Deserialize, Serialize};
use syathir::orm::Model;
use syathir::Record;

#[derive(Clone, Debug, Serialize, Deserialize, Record)]
#[table("orders")]
#[timestamps]
pub struct Order {
    #[pk]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub item_id: i64,
    pub quantity: i64,
    #[skip_insert]
    #[skip_update]
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[skip_insert]
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl Model for Order {
    type Key = i64;

    fn key(&self) -> Self::Key {
        self.id
    }
}

impl Order {
    /// Belongs-to relation to [`InventoryItem`] via `item_id` foreign key.
    pub fn inventory_item_id(&self) -> i64 {
        self.item_id
    }
}
