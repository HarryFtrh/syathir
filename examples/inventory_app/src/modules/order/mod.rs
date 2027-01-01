pub mod contracts;

mod controllers;
mod models;
mod repositories;
mod requests;
mod resources;

// `Order` domain bounded context module.

use syathir::http::{App, Router};
use syathir::module::Module;

pub struct OrderModule;

impl Module for OrderModule {
    fn name(&self) -> &'static str {
        "orders"
    }

    fn prefix(&self) -> &'static str {
        "/orders"
    }

    fn routes(&self) -> Router {
        controllers::OrderController::router()
    }

    fn register(&self, _app: &mut App) {
        // Register domain contracts, service container dependencies, or sub-routers
    }

    fn boot(&self, _app: &App) {
        // Post-boot listeners or workers
    }
}
