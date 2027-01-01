pub mod contracts;

mod controllers;
mod models;
mod repositories;
mod requests;
mod resources;

// `InventoryItem` domain bounded context module.

use syathir::http::{App, Router};
use syathir::module::Module;

pub struct InventoryItemModule;

impl Module for InventoryItemModule {
    fn name(&self) -> &'static str {
        "inventory_items"
    }

    fn prefix(&self) -> &'static str {
        "/inventory_items"
    }

    fn routes(&self) -> Router {
        controllers::InventoryItemController::router()
    }

    fn register(&self, _app: &mut App) {
        // Register domain contracts, service container dependencies, or sub-routers
    }

    fn boot(&self, _app: &App) {
        // Post-boot listeners or workers
    }
}
