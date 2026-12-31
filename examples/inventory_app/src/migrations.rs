//! Type-safe Rust migrations using `Schema::create` + `Blueprint` + `RustMigrator`.
//!
//! Zero raw SQL — runs identically on PostgreSQL, SQLite, and MySQL.

use async_trait::async_trait;
use syathir::orm::{Migration, RustMigrator, Schema};
use syathir::prelude::*;

pub struct CreateInventoryItemsTable;

#[async_trait]
impl Migration for CreateInventoryItemsTable {
    fn name(&self) -> &'static str {
        "20270101_01_create_inventory_items_table"
    }

    async fn up(&self, db: &Db) -> Result<()> {
        Schema::create("inventory_items", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.string_len("sku", 64);
            t.string_len("name", 160);
            t.big_integer("on_hand");
        })
        .run(db)
        .await
    }

    async fn down(&self, db: &Db) -> Result<()> {
        Schema::drop_if_exists("inventory_items").run(db).await
    }
}

pub struct CreateOrdersTable;

#[async_trait]
impl Migration for CreateOrdersTable {
    fn name(&self) -> &'static str {
        "20270101_02_create_orders_table"
    }

    async fn up(&self, db: &Db) -> Result<()> {
        Schema::create("orders", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.string_len("sku", 64);
            t.big_integer("qty");
            t.string_len("status", 32);
        })
        .run(db)
        .await
    }

    async fn down(&self, db: &Db) -> Result<()> {
        Schema::drop_if_exists("orders").run(db).await
    }
}

pub fn migrator() -> RustMigrator {
    RustMigrator::new()
        .add(CreateInventoryItemsTable)
        .add(CreateOrdersTable)
}
