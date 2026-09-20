//! Inventory module — bounded context for stock availability and reservations.

pub mod api;
pub(crate) mod domain;
pub(crate) mod routes;

use syathir::prelude::*;

pub struct InventoryModule;

impl Module for InventoryModule {
    fn name(&self) -> &'static str {
        "inventory"
    }

    fn prefix(&self) -> &'static str {
        "/inventory"
    }

    fn routes(&self) -> Router {
        routes::router()
    }
}
