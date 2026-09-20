//! `payments` module — charge an order (calls `orders` + `users` via api only).

mod domain;
mod routes;

pub mod api;

use syathir::prelude::*;

pub struct PaymentsModule;

impl Module for PaymentsModule {
    fn name(&self) -> &'static str {
        "payments"
    }

    fn prefix(&self) -> &'static str {
        "/payments"
    }

    fn routes(&self) -> Router {
        routes::router()
    }
}
