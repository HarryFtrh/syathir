use std::sync::Arc;
use syathir::module::Module;
use syathir::orm::sea_orm::{DatabaseBackend, Statement};
use syathir::prelude::*;

#[derive(Clone, serde::Serialize, serde::Deserialize, validator::Validate)]
pub struct CreateProductRequest {
    #[validate(length(min = 3, message = "Product name must be at least 3 characters"))]
    pub name: String,
    #[validate(range(min = 100, message = "Price must be at least 100"))]
    pub price: i64,
    #[validate(range(min = 0, message = "Stock cannot be negative"))]
    pub stock: i64,
}

#[derive(Clone, serde::Serialize, serde::Deserialize, Debug)]
pub struct ProductRecord {
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub stock: i64,
}

#[derive(Clone, Debug)]
pub struct ProductCreatedEvent {
    pub product_id: i64,
    pub name: String,
}

impl syathir::event::Event for ProductCreatedEvent {
    fn event_name() -> &'static str {
        "catalog.product_created"
    }
}

#[derive(Clone)]
pub struct CatalogService {
    db: Db,
    cache: Cache,
    event_bus: EventBus,
}

impl CatalogService {
    pub fn new(db: Db, cache: Cache, event_bus: EventBus) -> Self {
        Self { db, cache, event_bus }
    }

    pub async fn create_product(&self, req: CreateProductRequest) -> syathir::core::Result<ProductRecord> {
        // 1. Insert into database
        let sql = format!(
            "INSERT INTO products (name, price, stock) VALUES ('{}', {}, {}) RETURNING id;",
            req.name.replace('\'', "''"),
            req.price,
            req.stock
        );
        let res = self.db.conn.query_one(Statement::from_string(
            DatabaseBackend::Sqlite,
            sql,
        )).await.map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?;

        let id: i64 = match res {
            Some(row) => row.try_get_by_index(0).unwrap_or(1),
            None => 1,
        };

        let product = ProductRecord {
            id,
            name: req.name.clone(),
            price: req.price,
            stock: req.stock,
        };

        // 2. Invalidate catalog cache
        let _ = self.cache.set("catalog:featured", &vec![product.clone()], std::time::Duration::from_secs(60)).await;

        // 3. Dispatch domain event
        let _ = self.event_bus.dispatch(ProductCreatedEvent {
            product_id: id,
            name: req.name,
        }).await;

        Ok(product)
    }

    pub async fn list_products(&self) -> syathir::core::Result<Vec<ProductRecord>> {
        // Cache-aside pattern via Cache::remember
        self.cache.remember(
            "catalog:all_products",
            std::time::Duration::from_secs(30),
            {
                let db = self.db.clone();
                move || async move {
                    let rows = db.conn.query_all(Statement::from_string(
                        DatabaseBackend::Sqlite,
                        "SELECT id, name, price, stock FROM products ORDER BY id ASC;",
                    )).await.map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?;

                    let mut items = Vec::new();
                    for row in rows {
                        let id: i64 = row.try_get_by_index(0).unwrap_or(0);
                        let name: String = row.try_get_by_index(1).unwrap_or_default();
                        let price: i64 = row.try_get_by_index(2).unwrap_or(0);
                        let stock: i64 = row.try_get_by_index(3).unwrap_or(0);
                        items.push(ProductRecord { id, name, price, stock });
                    }
                    Ok(items)
                }
            }
        ).await
    }
}

// HTTP Route Handlers
async fn handle_create_product(
    Extension(service): Extension<Arc<CatalogService>>,
    Validated(payload): Validated<CreateProductRequest>,
) -> std::result::Result<(StatusCode, Json<serde_json::Value>), (StatusCode, Json<serde_json::Value>)> {
    match service.create_product(payload).await {
        Ok(prod) => Ok((
            StatusCode::CREATED,
            Json(serde_json::json!({
                "status": "success",
                "data": prod
            })),
        )),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": e.to_string()
            })),
        )),
    }
}

async fn handle_list_products(
    Extension(service): Extension<Arc<CatalogService>>,
) -> std::result::Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    match service.list_products().await {
        Ok(items) => Ok(Json(serde_json::json!({
            "status": "success",
            "data": items
        }))),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": e.to_string()
            })),
        )),
    }
}

pub struct CatalogModule {
    pub db: Db,
    pub cache: Cache,
    pub event_bus: EventBus,
}

impl Module for CatalogModule {
    fn name(&self) -> &'static str {
        "catalog"
    }

    fn prefix(&self) -> &'static str {
        "/catalog"
    }

    fn register(&self, app: &mut App) {
        let service = Arc::new(CatalogService::new(
            self.db.clone(),
            self.cache.clone(),
            self.event_bus.clone(),
        ));
        app.provide(service);
    }

    fn routes(&self) -> Router {
        let service = Arc::new(CatalogService::new(
            self.db.clone(),
            self.cache.clone(),
            self.event_bus.clone(),
        ));
        Router::new()
            .route("/products", get(handle_list_products).post(handle_create_product))
            .layer(Extension(service))
    }
}
