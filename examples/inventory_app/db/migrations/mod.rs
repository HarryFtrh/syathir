#[path = "2027_01_01_051201_create_inventory_items_table.rs"]
mod create_inventory_items_table;
#[path = "2027_01_01_051202_create_orders_table.rs"]
mod create_orders_table;
#[path = "2027_01_01_051200_create_users_table.rs"]
mod create_users_table;

use syathir::prelude::*;

pub fn migrator() -> RustMigrator {
    RustMigrator::new()
        .add(create_users_table::CreateUsersTable)
        .add(create_inventory_items_table::CreateInventoryItemsTable)
        .add(create_orders_table::CreateOrdersTable)
}
