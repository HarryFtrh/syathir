//! Compile-and-run verification of the exact code snippets shown in
//! `README.md` and `docs/MIGRATION_GUIDE.md`.

#![cfg(all(feature = "sqlite", feature = "services"))]

use std::time::Duration;
use syathir::prelude::*;
use syathir::{ApprovalChain, ApprovalDecision, ApprovalStatus, ApprovalStep, DistributedLock};

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("orders")]
pub struct Order {
    #[pk]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub status: String,
}

async fn create_adjustment() -> ApiResult<serde_json::Value> {
    ok(serde_json::json!({ "created": true }))
}

async fn approve_adjustment() -> ApiResult<serde_json::Value> {
    ok(serde_json::json!({ "approved": true }))
}

pub struct InventoryModule;

impl Module for InventoryModule {
    fn name(&self) -> &'static str {
        "inventory"
    }

    fn routes(&self) -> Router {
        RouteGroup::prefix("/api/v1/inventory")
            .post("/adjustments", create_adjustment)
            .post("/adjustments/{id}/approve", approve_adjustment)
            .into_router()
    }
}

async fn post_stock_movement(
    db: &Db,
    lock: &DistributedLock,
    outbox: &DatabaseOutbox,
    tenant_id: i64,
    sku: &str,
    delta: i64,
) -> syathir::Result<String> {
    let lock_key = format!("stock:{tenant_id}:{sku}");
    lock.with_lease(
        &lock_key,
        Duration::from_secs(10),
        |_fencing_token| async move {
            let tx = db.begin().await?;
            tx.exec(
                "INSERT INTO stock_ledger (tenant_id, sku, delta) VALUES (?, ?, ?)",
                params![tenant_id, sku.to_string(), delta],
            )
            .await?;
            let event_id = outbox
                .record_in_tx(
                    &tx,
                    "stock.movement.posted",
                    &serde_json::json!({ "tenant_id": tenant_id, "sku": sku, "delta": delta }),
                )
                .await?;
            tx.commit().await?;
            Ok(event_id)
        },
    )
    .await
}

#[tokio::test]
async fn readme_quickstart_snippet_compiles_and_runs() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    db.exec(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, status TEXT NOT NULL)",
        params![],
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO orders (id, tenant_id, status) VALUES (1, 10, 'paid'), (2, 10, 'pending')",
        params![],
    )
    .await
    .unwrap();

    Order::verify_schema(&db).await.unwrap();

    let orders = db
        .table(Order::TABLE)
        .where_col_eq(Order::C_STATUS, "paid")
        .order_col_desc(Order::C_ID)
        .get_as::<Order>()
        .await
        .unwrap();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].status, "paid");

    // Also verify the exact route handler shape from README.md compiles cleanly.
    let _router: Router = Router::new().route(
        "/api/orders",
        get(|Extension(db): Extension<Db>| async move {
            let orders: Vec<Order> = db
                .table(Order::TABLE)
                .where_col_eq(Order::C_STATUS, "paid")
                .order_col_desc(Order::C_ID)
                .get_as::<Order>()
                .await?;
            ok(orders)
        }),
    );
}

#[tokio::test]
async fn migration_guide_inventory_snippet_compiles_and_runs() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    db.exec(
        "CREATE TABLE stock_ledger (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id INTEGER NOT NULL, sku TEXT NOT NULL, delta INTEGER NOT NULL)",
        params![],
    )
    .await
    .unwrap();

    let outbox = DatabaseOutbox::from_db(&db);
    outbox.ensure_table().await.unwrap();
    let lock = DistributedLock::memory();

    let event_id = post_stock_movement(&db, &lock, &outbox, 7, "SKU-100", 25)
        .await
        .unwrap();
    assert!(!event_id.is_empty());

    // Verify ScopedDb tenant isolation on the written ledger row
    let scoped = db.for_tenant("7").unwrap();
    let count = scoped
        .transaction(|tx| Box::pin(async move { tx.table("stock_ledger").count().await }))
        .await
        .unwrap();
    assert_eq!(count, 1);

    // Verify ApprovalChain quorum behavior
    let mut chain =
        ApprovalChain::new(vec![
            ApprovalStep::new("stock_adjustment", "warehouse_mgr").min_approvals(2)
        ])
        .unwrap();
    assert_eq!(
        chain
            .decide(
                "mgr-1",
                "warehouse_mgr",
                ApprovalDecision::Approve,
                Some("ok".into())
            )
            .unwrap(),
        ApprovalStatus::Pending
    );
    assert_eq!(
        chain
            .decide("mgr-2", "warehouse_mgr", ApprovalDecision::Approve, None)
            .unwrap(),
        ApprovalStatus::Approved
    );

    // Verify InventoryModule builds a valid Router
    let module = InventoryModule;
    assert_eq!(module.name(), "inventory");
    let _router = module.routes();
}
