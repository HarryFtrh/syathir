pub mod api;
mod controllers;
mod models;
mod services;

use syathir::prelude::*;

pub struct InventoryModule;

impl InventoryModule {
    pub async fn verify_schema(db: &Db) -> syathir::Result<()> {
        models::InventoryItem::verify_schema(db).await
    }
}

impl Module for InventoryModule {
    fn name(&self) -> &'static str {
        "inventory"
    }

    fn routes(&self) -> Router {
        RouteGroup::prefix("/api/v1/inventory")
            .get("/items", controllers::index)
            .post("/items", controllers::store)
            .post("/adjustments", controllers::adjust)
            .into_router()
    }
}
