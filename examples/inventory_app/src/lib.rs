pub mod modules;

use syathir::prelude::*;
use syathir::DistributedLock;

use crate::modules::inventory::InventoryModule;
use crate::modules::orders::OrdersModule;

const INIT_SQL: &str = include_str!("../db/migrations/0001_init.sql");

pub async fn initialize_database(db: &Db) -> syathir::Result<DatabaseOutbox> {
    for stmt in INIT_SQL.split(';') {
        let trimmed = stmt.trim();
        if !trimmed.is_empty() {
            db.exec(trimmed, params![]).await?;
        }
    }
    let outbox = DatabaseOutbox::from_db(db);
    outbox.ensure_table().await?;
    InventoryModule::verify_schema(db).await?;
    OrdersModule::verify_schema(db).await?;
    Ok(outbox)
}

pub async fn build_router(db: Db) -> syathir::Result<Router> {
    let outbox = initialize_database(&db).await?;
    let lock = DistributedLock::memory();

    let app = App::new()
        .with_database(db)
        .with_extension(lock)
        .with_extension(outbox)
        .module(&InventoryModule)
        .module(&OrdersModule);

    Ok(app.into_router())
}
