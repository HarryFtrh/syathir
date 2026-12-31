//! `OrderController` RESTful CRUD endpoints generated from `schema.syathir`.
//!
//! Backed by `OrderRepository`, `PathId`, and `FormReq` with zero manual raw SQL.

use super::repositories::OrderRepository;
use super::requests::CreateOrderRequest;
use super::requests::UpdateOrderRequest;
use super::resources::OrderResource;
use syathir::prelude::*;

pub struct OrderController;

impl OrderController {
    /// `GET /` — Paginated list via typed repository (`?page=&per_page=`).
    pub async fn index(
        auth: AuthUser,
        db: ScopedDb,
        Query(pagination): Query<PaginationParams>,
    ) -> ApiResult {
        auth.ensure_active()?;
        auth.ensure_permission("orders:read")?;
        let page = OrderRepository::paginate(&db, pagination.page, pagination.per_page).await?;
        ok(json!({
            "data": OrderResource::collection(&page.items),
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
        auth.ensure_permission("orders:read")?;
        let item = OrderRepository::find(&db, id).await?;
        ok(OrderResource::one(&item))
    }

    /// `POST /` — Create a new record with validated input.
    pub async fn store(
        auth: AuthUser,
        db: ScopedDb,
        FormReq(payload): FormReq<CreateOrderRequest>,
    ) -> CreatedResult {
        auth.ensure_active()?;
        auth.ensure_permission("orders:create")?;
        let item = OrderRepository::create(&db, payload).await?;
        created(OrderResource::one(&item))
    }

    /// `PUT /{id}` / `PATCH /{id}` — Update an existing record.
    pub async fn update(
        auth: AuthUser,
        db: ScopedDb,
        PathId(id): PathId,
        FormReq(payload): FormReq<UpdateOrderRequest>,
    ) -> ApiResult {
        auth.ensure_active()?;
        auth.ensure_permission("orders:update")?;
        let item = OrderRepository::update(&db, id, payload).await?;
        ok(OrderResource::one(&item))
    }

    /// `DELETE /{id}` — Remove (or soft-delete) a record by primary key.
    pub async fn destroy(
        auth: AuthUser,
        db: ScopedDb,
        PathId(id): PathId,
    ) -> HttpResult<StatusCode> {
        auth.ensure_active()?;
        auth.ensure_permission("orders:delete")?;
        if OrderRepository::delete(&db, id).await? == 0 {
            return Err(ApiError::not_found("Order not found"));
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
