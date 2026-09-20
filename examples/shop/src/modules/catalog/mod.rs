//! Catalog module — bounded context for product items and pricing.

pub mod api;
pub(crate) mod domain;
pub(crate) mod routes;

use syathir::prelude::*;

pub struct CatalogModule;

impl Module for CatalogModule {
    fn name(&self) -> &'static str {
        "catalog"
    }

    fn prefix(&self) -> &'static str {
        "/catalog"
    }

    fn routes(&self) -> Router {
        routes::router()
    }
}
