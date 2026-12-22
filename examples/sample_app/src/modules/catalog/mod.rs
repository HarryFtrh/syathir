pub mod contract;
pub mod entity;
pub mod seeder;

use std::sync::Arc;

use syathir::module::Module;
use syathir::prelude::*;

use contract::{CatalogContract, ProductSummary};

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
        Self {
            db,
            cache,
            event_bus,
        }
    }

    pub async fn create_product(
        &self,
        req: CreateProductRequest,
    ) -> syathir::core::Result<ProductRecord> {
        let model = entity::Model {
            id: 0,
            name: req.name.clone(),
            price: req.price,
            stock: req.stock,
        };
        let id = model.insert(&self.db).await?;

        let product = ProductRecord {
            id,
            name: req.name.clone(),
            price: req.price,
            stock: req.stock,
        };

        let _ = self.cache.forget("catalog:all_products").await;

        let _ = self
            .event_bus
            .dispatch(ProductCreatedEvent {
                product_id: product.id,
                name: req.name,
            })
            .await;

        Ok(product)
    }

    pub async fn list_products(&self) -> syathir::core::Result<Vec<ProductRecord>> {
        self.cache
            .remember(
                "catalog:all_products",
                std::time::Duration::from_secs(30),
                {
                    let db = self.db.clone();
                    move || async move {
                        let rows = entity::Model::query(&db).order_asc("id").get().await?;

                        Ok(rows
                            .into_iter()
                            .map(|m| ProductRecord {
                                id: m.id,
                                name: m.name,
                                price: m.price,
                                stock: m.stock,
                            })
                            .collect())
                    }
                },
            )
            .await
    }
}

#[async_trait::async_trait]
impl CatalogContract for CatalogService {
    async fn get_product(&self, id: i64) -> Option<ProductSummary> {
        entity::Model::find(&self.db, id)
            .await
            .ok()
            .flatten()
            .map(|m| ProductSummary {
                id: m.id,
                name: m.name,
                price: m.price,
                in_stock: m.stock > 0,
            })
    }

    async fn check_stock(&self, product_id: i64) -> i64 {
        entity::Model::find(&self.db, product_id)
            .await
            .ok()
            .flatten()
            .map(|m| m.stock)
            .unwrap_or(0)
    }
}

async fn handle_create_product(
    Extension(service): Extension<Arc<CatalogService>>,
    Validated(payload): Validated<CreateProductRequest>,
) -> HttpResult<(StatusCode, Json<serde_json::Value>)> {
    let product = service
        .create_product(payload)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "status": "success", "data": product })),
    ))
}

async fn handle_list_products(
    Extension(service): Extension<Arc<CatalogService>>,
) -> HttpResult<Json<serde_json::Value>> {
    let items = service
        .list_products()
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;

    Ok(Json(
        serde_json::json!({ "status": "success", "data": items }),
    ))
}

#[derive(Default)]
pub struct CatalogModule {
    service: std::sync::OnceLock<Arc<CatalogService>>,
}

impl CatalogModule {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Module for CatalogModule {
    fn name(&self) -> &'static str {
        "catalog"
    }

    fn prefix(&self) -> &'static str {
        "/catalog"
    }

    fn register(&self, app: &mut App) {
        let db: Db = app.require::<Db>().as_ref().clone();
        let cache: Cache = app.require::<Cache>().as_ref().clone();
        let event_bus: EventBus = app.require::<EventBus>().as_ref().clone();

        let service = Arc::new(CatalogService::new(db, cache, event_bus));
        let _ = self.service.set(service.clone());

        app.provide(service.clone());
        app.provide_contract::<dyn CatalogContract>(service);
    }

    fn routes(&self) -> Router {
        let mut r = Router::new().route(
            "/products",
            get(handle_list_products).post(handle_create_product),
        );
        if let Some(service) = self.service.get() {
            r = r.layer(Extension(service.clone()));
        }
        r
    }
}
