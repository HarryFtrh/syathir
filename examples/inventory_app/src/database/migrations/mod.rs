//! Auto-generated `RustMigrator` registry (`Schema::create` + `Blueprint`).
//!
//! Runs identically on PostgreSQL, SQLite, and MySQL with zero raw SQL.

mod m001_create_users_table;
mod m002_create_inventory_items_table;
mod m003_create_orders_table;

use syathir::orm::RustMigrator;

pub fn migrator() -> RustMigrator {
    RustMigrator::new()
        .add(m001_create_users_table::CreateUsersTable)
        .add(m002_create_inventory_items_table::CreateInventoryItemsTable)
        .add(m003_create_orders_table::CreateOrdersTable)
}
