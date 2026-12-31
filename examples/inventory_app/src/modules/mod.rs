//! Auto-generated domain modules.

// Bounded contexts — `syathir schema generate` or `syathir add module <name>`
// Cross-module imports: only `crate::modules::<name>::api`.
pub mod enums;
pub mod user;
pub use user::UserModule;
pub mod inventory_item;
pub use inventory_item::InventoryItemModule;
pub mod order;
pub use order::OrderModule;
