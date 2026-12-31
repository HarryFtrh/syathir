//! Auto-generated Rust Blueprint migrations registry.

#[path = "2026_12_31_234515_create_users_table.rs"]
mod m_2026_12_31_234515_create_users_table;
#[path = "2026_12_31_234517_create_inventory_items_table.rs"]
mod m_2026_12_31_234517_create_inventory_items_table;
#[path = "2026_12_31_234518_create_orders_table.rs"]
mod m_2026_12_31_234518_create_orders_table;

use syathir::prelude::*;

pub fn migrator() -> RustMigrator {
    RustMigrator::new()
        .add(m_2026_12_31_234515_create_users_table::CreateUsersTable)
        .add(m_2026_12_31_234517_create_inventory_items_table::CreateInventoryItemsTable)
        .add(m_2026_12_31_234518_create_orders_table::CreateOrdersTable)
}

pub fn all() -> Vec<Box<dyn Migration>> {
    vec![
        Box::new(m_2026_12_31_234515_create_users_table::CreateUsersTable),
        Box::new(m_2026_12_31_234517_create_inventory_items_table::CreateInventoryItemsTable),
        Box::new(m_2026_12_31_234518_create_orders_table::CreateOrdersTable),
    ]
}
