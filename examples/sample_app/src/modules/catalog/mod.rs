//! Catalog bounded context — modular monolith example.
//!
//! Demonstrates:
//! - SeaORM ActiveModel insert (parameterized, no SQL injection)
//! - `app.require::<T>()` — zero-field Module, deps resolved from App
//! - Single `CatalogService` instance registered once in `register()`,
//!   shared to HTTP handlers via Axum `Extension`
//! - `CatalogContract` — public surface for cross-module calls
//! - Cache-aside with `Cache::remember`
//! - Domain event dispatch via `EventBus`

pub mod contract;
pub mod entity;
pub mod seeder;

use std::sync::Arc;

use sea_orm::ActiveValue::Set;
use sea_orm::{EntityTrait, QueryOrder};
use syathir::module::Module;
use syathir::prelude::*;

use contract::{CatalogContract, ProductSummary};

// ─── Request / Response DTOs ──────────────────────────────────────────────────

#[derive(Clone, serde::Serialize, serde::Deserialize, validator::Validate)]
pub struct CreateProductRequest {
    #[validate(length(min = 3, message = "Product name must be at least 3 characters"))]
    pub name: String,
    #[validate(range(min = 100, message = "Price must be at least 100"))]
    pub price: i64,
    #[validate(range(min = 0, message = "Stock cannot be negative"))]
    pub stock: i64,
}

/// Full product record returned to API clients.
#[derive(Clone, serde::Serialize, serde::Deserialize, Debug)]
pub struct ProductRecord {
    pub id: i64,
    pub name: String,
    pub price: i64,
    pub stock: i64,
}

// ─── Domain Events ────────────────────────────────────────────────────────────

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

// ─── Service ──────────────────────────────────────────────────────────────────

/// Domain service for the Catalog bounded context.
/// Holds all cross-cutting infrastructure deps as `Arc<T>` — cheap to clone.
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

    /// Insert a product using SeaORM ActiveModel — fully parameterized, zero SQL injection risk.
    pub async fn create_product(
        &self,
        req: CreateProductRequest,
    ) -> syathir::core::Result<ProductRecord> {
        // SeaORM ActiveModel insert — driver generates parameterized SQL automatically
        let active = entity::ActiveModel {
            id: sea_orm::ActiveValue::NotSet, // AUTOINCREMENT
            name: Set(req.name.clone()),
            price: Set(req.price),
            stock: Set(req.stock),
        };

        let inserted = entity::Entity::insert(active)
            .exec(&self.db.conn)
            .await
            .map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?;

        let product = ProductRecord {
            id: inserted.last_insert_id,
            name: req.name.clone(),
            price: req.price,
            stock: req.stock,
        };

        // Invalidate list cache after insert so next list read fetches fresh data
        let _ = self
            .cache
            .forget("catalog:all_products")
            .await;

        // Dispatch domain event — other modules can listen without direct coupling
        let _ = self
            .event_bus
            .dispatch(ProductCreatedEvent {
                product_id: product.id,
                name: req.name,
            })
            .await;

        Ok(product)
    }

    /// List all products with cache-aside (30 s TTL).
    pub async fn list_products(&self) -> syathir::core::Result<Vec<ProductRecord>> {
        self.cache
            .remember("catalog:all_products", std::time::Duration::from_secs(30), {
                let db = self.db.clone();
                move || async move {
                    // SeaORM typed query — no raw SQL, no injection
                    let rows = entity::Entity::find()
                        .order_by_asc(entity::Column::Id)
                        .all(&db.conn)
                        .await
                        .map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?;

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
            })
            .await
    }
}

// ─── CatalogContract impl ─────────────────────────────────────────────────────

#[async_trait::async_trait]
impl CatalogContract for CatalogService {
    async fn get_product(&self, id: i64) -> Option<ProductSummary> {
        entity::Entity::find_by_id(id)
            .one(&self.db.conn)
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
        entity::Entity::find_by_id(product_id)
            .one(&self.db.conn)
            .await
            .ok()
            .flatten()
            .map(|m| m.stock)
            .unwrap_or(0)
    }
}

// ─── HTTP Handlers ────────────────────────────────────────────────────────────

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

    Ok(Json(serde_json::json!({ "status": "success", "data": items })))
}

// ─── Module ───────────────────────────────────────────────────────────────────

/// Catalog bounded context.
///
/// Dependencies (`Db`, `Cache`, `EventBus`) are resolved from the App
/// ServiceContainer via `app.require::<T>()` — no manual wiring needed.
///
/// The `CatalogService` is instantiated exactly once during `register()`,
/// cached in `service: OnceCell<Arc<CatalogService>>`, and layered onto `routes()`.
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

    /// Phase 1 — instantiate CatalogService ONCE and register it into the
    /// ServiceContainer AND cache it for the routes layer.
    ///
    /// Also exposes `CatalogContract` so other modules can depend on the
    /// Catalog domain without importing its internals.
    fn register(&self, app: &mut App) {
        // Resolve pre-wired framework services — panics at boot if not wired (fail-fast)
        let db: Db = app.require::<Db>().as_ref().clone();
        let cache: Cache = app.require::<Cache>().as_ref().clone();
        let event_bus: EventBus = app.require::<EventBus>().as_ref().clone();

        let service = Arc::new(CatalogService::new(db, cache, event_bus));
        let _ = self.service.set(service.clone());

        // Single registration — ServiceContainer and contract share this exact instance
        app.provide(service.clone());
        app.provide_contract::<dyn CatalogContract>(service);
    }

    /// Phase 2 — routes reference the same service instance via Axum Extension.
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
