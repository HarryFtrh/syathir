//! Auto-generated Laravel-style Rust migration for `inventory_items`.

use async_trait::async_trait;
use syathir::orm::{Migration, Schema};
use syathir::prelude::*;

pub struct CreateInventoryItemsTable;

#[async_trait]
impl Migration for CreateInventoryItemsTable {
    fn name(&self) -> &'static str {
        "002_create_inventory_items_table"
    }

    async fn up(&self, db: &Db) -> Result<()> {
        Schema::create("inventory_items", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.string_len("sku", 64);
            t.string_len("name", 160);
            t.big_integer("on_hand");
            t.timestamps();
        })
        .run(db)
        .await
    }

    async fn down(&self, db: &Db) -> Result<()> {
        Schema::drop_if_exists("inventory_items").run(db).await
    }
}
