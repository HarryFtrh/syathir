//! `users` module — identity lookups for other domains.

mod domain;
mod routes;

pub mod api;

use syathir::prelude::*;

pub struct UsersModule;

impl Module for UsersModule {
    fn name(&self) -> &'static str {
        "users"
    }

    fn prefix(&self) -> &'static str {
        "/users"
    }

    fn routes(&self) -> Router {
        routes::router()
    }
}
