//! Auto-generated Laravel-style Rust migration for `orders`.

use async_trait::async_trait;
use syathir::orm::{Migration, Schema};
use syathir::prelude::*;

pub struct CreateOrdersTable;

#[async_trait]
impl Migration for CreateOrdersTable {
    fn name(&self) -> &'static str {
        "003_create_orders_table"
    }

    async fn up(&self, db: &Db) -> Result<()> {
        Schema::create("orders", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.string_len("sku", 64);
            t.big_integer("qty");
            t.string_len("status", 32);
            t.timestamps();
        })
        .run(db)
        .await
    }

    async fn down(&self, db: &Db) -> Result<()> {
        Schema::drop_if_exists("orders").run(db).await
    }
}
