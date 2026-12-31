//! Compile-and-run verification of the exact code snippets shown in
//! `README.md` and `docs/MIGRATION_GUIDE.md`.

#![cfg(all(feature = "sqlite", feature = "services"))]

use std::time::Duration;
use syathir::prelude::*;
use syathir::{
    ApprovalChain, ApprovalDecision, ApprovalStatus, ApprovalStep, CircuitBreakerConfig,
    DistributedLock, EntitlementManager, Plan, RetentionRule, RetentionRunner,
    ServiceCircuitBreaker, StateMachine,
};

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
            tx.table("stock_ledger")
                .insert(&[
                    ("tenant_id", tenant_id.into_param()),
                    ("sku", sku.to_string().into_param()),
                    ("delta", delta.into_param()),
                ])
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

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("products")]
pub struct Product {
    #[pk]
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price: f64,
    pub active: bool,
}

#[tokio::test]
async fn database_doc_queries_pagination_and_transactions_run() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    db.exec(
        "CREATE TABLE products (id INTEGER PRIMARY KEY, sku TEXT NOT NULL, name TEXT NOT NULL, price REAL NOT NULL, active INTEGER NOT NULL)",
        params![],
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO products (id, sku, name, price, active) VALUES (1, 'P-1', 'Item A', 15000.0, 1), (2, 'P-2', 'Item B', 5000.0, 1), (3, 'P-3', 'Item C', 25000.0, 0)",
        params![],
    )
    .await
    .unwrap();

    Product::verify_schema(&db).await.unwrap();

    // Fluent ModelQuery + offset pagination (docs/DATABASE.md)
    let page = Product::query(&db)
        .where_eq("active", true)
        .where_gte("price", 10_000.0)
        .order_desc("id")
        .paginate(1, 20)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].sku, "P-1");

    // Cursor pagination (docs/DATABASE.md)
    let cursor = Product::query(&db)
        .cursor_paginate("id", None::<i64>, 50, |p| p.id)
        .await
        .unwrap();
    assert_eq!(cursor.items.len(), 3);

    // Transaction + savepoint + snapshot (docs/DATABASE.md)
    let tx = db.begin().await.unwrap();
    tx.with_savepoint("sp_item", async {
        Product::query(&tx)
            .where_eq("id", 1_i64)
            .update(&[("price", 19_000.0_f64.into_param())])
            .await?;
        Ok(())
    })
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let snap = db.begin_snapshot().await.unwrap();
    let updated = Product::query(&snap)
        .where_eq("id", 1_i64)
        .first_or_fail()
        .await
        .unwrap();
    assert_eq!(updated.price, 19_000.0);
    snap.commit().await.unwrap();
}

#[tokio::test]
async fn services_and_enterprise_doc_primitives_run() {
    // Cache::remember (docs/SERVICES.md)
    let cache = Cache::memory();
    let val: serde_json::Value = cache
        .remember("dashboard:stats", Duration::from_secs(60), || async {
            Ok(serde_json::json!({ "orders": 120 }))
        })
        .await
        .unwrap();
    assert_eq!(val["orders"], 120);

    // ServiceCircuitBreaker (docs/SERVICES.md)
    let cb = ServiceCircuitBreaker::new("payment_gw", CircuitBreakerConfig::default());
    let ok_val = cb
        .call(|| async { Ok::<_, SyathirError>(42_u32) })
        .await
        .unwrap();
    assert_eq!(ok_val, 42);

    // StateMachine (docs/SERVICES.md)
    let sm = StateMachine::<&str, ()>::new().allow("draft", "approved");
    let audit = sm
        .transition("draft", "approved", &(), "mgr-1", Some("verified".into()))
        .unwrap();
    assert_eq!(audit.to, "approved");

    // EntitlementManager (docs/SERVICES.md)
    let ent = EntitlementManager::memory();
    ent.register_plan(Plan::new("pro", "Pro").with_feature("export"));
    ent.assign_plan("tenant-1", "pro").await.unwrap();
    assert!(ent.has_feature("tenant-1", "export").await.unwrap());

    // RetentionRunner (docs/SERVICES.md)
    let db = Db::connect("sqlite::memory:").await.unwrap();
    db.exec(
        "CREATE TABLE audit_logs (id INTEGER PRIMARY KEY, created_at TEXT NOT NULL)",
        params![],
    )
    .await
    .unwrap();
    db.exec(
        "INSERT INTO audit_logs (id, created_at) VALUES (1, '2020-01-01 00:00:00'), (2, '2099-01-01 00:00:00')",
        params![],
    )
    .await
    .unwrap();
    let report = RetentionRunner::new(db.conn.clone())
        .add_rule(RetentionRule::new(
            "audit_logs",
            "created_at",
            Duration::from_secs(30 * 86_400),
        ))
        .run()
        .await
        .unwrap();
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].deleted_rows, 1);

    // Mail Message builder (docs/SERVICES.md)
    let msg = Message::to("user@example.com")
        .subject("Welcome to Syathir")
        .html("<h1>Hello!</h1>");
    assert_eq!(msg.to, vec!["user@example.com"]);
}
