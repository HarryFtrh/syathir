mod controllers;
mod models;
mod services;

use syathir::prelude::*;

pub struct OrdersModule;

impl OrdersModule {
    pub async fn verify_schema(db: &Db) -> syathir::Result<()> {
        models::Order::verify_schema(db).await
    }
}

impl Module for OrdersModule {
    fn name(&self) -> &'static str {
        "orders"
    }

    fn routes(&self) -> Router {
        RouteGroup::prefix("/api/v1/orders")
            .get("/", controllers::index)
            .post("/", controllers::store)
            .into_router()
    }
}
