//! `InventoryItemController` RESTful CRUD endpoints generated from `schema.syathir`.
//!
//! Backed by `InventoryItemRepository`, `PathId`, and `FormReq` with zero manual raw SQL.

use super::repositories::InventoryItemRepository;
use super::requests::CreateInventoryItemRequest;
use super::requests::UpdateInventoryItemRequest;
use super::resources::InventoryItemResource;
use syathir::prelude::*;

pub struct InventoryItemController;

impl InventoryItemController {
    /// `GET /` — Paginated list via typed repository (`?page=&per_page=`).
    pub async fn index(
        auth: AuthUser,
        db: ScopedDb,
        Query(pagination): Query<PaginationParams>,
    ) -> ApiResult {
        auth.ensure_active()?;
        auth.ensure_permission("inventory_items:read")?;
        let page =
            InventoryItemRepository::paginate(&db, pagination.page, pagination.per_page).await?;
        ok(json!({
            "data": InventoryItemResource::collection(&page.items),
            "meta": {
                "page": page.page,
                "per_page": page.per_page,
                "total": page.total,
                "last_page": page.last_page,
            }
        }))
    }

    /// `GET /{id}` — Show a single record by primary key.
    pub async fn show(auth: AuthUser, db: ScopedDb, PathId(id): PathId) -> ApiResult {
        auth.ensure_active()?;
        auth.ensure_permission("inventory_items:read")?;
        let item = InventoryItemRepository::find(&db, id).await?;
        ok(InventoryItemResource::one(&item))
    }

    /// `POST /` — Create a new record with validated input.
    pub async fn store(
        auth: AuthUser,
        db: ScopedDb,
        FormReq(payload): FormReq<CreateInventoryItemRequest>,
    ) -> CreatedResult {
        auth.ensure_active()?;
        auth.ensure_permission("inventory_items:create")?;
        let item = InventoryItemRepository::create(&db, payload).await?;
        created(InventoryItemResource::one(&item))
    }

    /// `PUT /{id}` / `PATCH /{id}` — Update an existing record.
    pub async fn update(
        auth: AuthUser,
        db: ScopedDb,
        PathId(id): PathId,
        FormReq(payload): FormReq<UpdateInventoryItemRequest>,
    ) -> ApiResult {
        auth.ensure_active()?;
        auth.ensure_permission("inventory_items:update")?;
        let item = InventoryItemRepository::update(&db, id, payload).await?;
        ok(InventoryItemResource::one(&item))
    }

    /// `DELETE /{id}` — Remove (or soft-delete) a record by primary key.
    pub async fn destroy(
        auth: AuthUser,
        db: ScopedDb,
        PathId(id): PathId,
    ) -> HttpResult<StatusCode> {
        auth.ensure_active()?;
        auth.ensure_permission("inventory_items:delete")?;
        if InventoryItemRepository::delete(&db, id).await? == 0 {
            return Err(ApiError::not_found("InventoryItem not found"));
        }
        no_content()
    }

    /// Pre-wired Axum Router for this model's RESTful resource.
    pub fn router<S>() -> Router<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        Router::new()
            .route("/", get(Self::index).post(Self::store))
            .route(
                "/{id}",
                get(Self::show)
                    .put(Self::update)
                    .patch(Self::update)
                    .delete(Self::destroy),
            )
    }
}
