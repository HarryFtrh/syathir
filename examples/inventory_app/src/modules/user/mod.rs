pub mod contracts;

mod controllers;
mod models;
mod repositories;
mod requests;
mod resources;

// `User` domain bounded context module.

use syathir::http::{App, Router};
use syathir::module::Module;

pub struct UserModule;

impl Module for UserModule {
    fn name(&self) -> &'static str {
        "users"
    }

    fn prefix(&self) -> &'static str {
        "/users"
    }

    fn routes(&self) -> Router {
        controllers::UserController::router()
    }

    fn register(&self, _app: &mut App) {
        // Register domain contracts, service container dependencies, or sub-routers
    }

    fn boot(&self, _app: &App) {
        // Post-boot listeners or workers
    }
}
