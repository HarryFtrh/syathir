//! `orders` module — create & list buyer orders (SQLite).

mod domain;
mod routes;

pub mod api;

use syathir::prelude::*;

pub struct OrdersModule;

impl Module for OrdersModule {
    fn name(&self) -> &'static str {
        "orders"
    }

    fn prefix(&self) -> &'static str {
        "/orders"
    }

    fn routes(&self) -> Router {
        routes::router()
    }
}
