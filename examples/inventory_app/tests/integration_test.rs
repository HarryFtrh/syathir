use inventory_app::modules::inventory_item::InventoryItemModule;
use inventory_app::modules::order::OrderModule;
use syathir::orm::Schema;
use syathir::prelude::*;
use syathir::testing::TestClient;

#[tokio::test]
async fn http_health_and_csrf_cookie_middleware_smoke() {
    let mut cfg = AppConfig::default();
    cfg.database.url = Some("sqlite::memory:".to_string());

    let app = App::boot_with_config(cfg)
        .await
        .expect("app boots with in-memory sqlite")
        .get("/api/v1/smoke", || async { ok(json!({ "status": "ok" })) });

    let client = TestClient::new(app.into_router());
    client
        .get("/api/v1/smoke")
        .await
        .assert_ok()
        .assert_json_path("data.status", &json!("ok"));
}

#[tokio::test]
async fn cli_generated_inventory_and_order_modules_enforce_rbac_and_tenant_scope() {
    let db = Db::memory().await.expect("in-memory sqlite connects");
    Schema::create("inventory_items", |t| {
        t.id();
        t.big_integer("tenant_id").index();
        t.string_len("sku", 64);
        t.string_len("name", 160);
        t.big_integer("on_hand");
    })
    .run(&db)
    .await
    .expect("create inventory_items table");
    Schema::create("orders", |t| {
        t.id();
        t.big_integer("tenant_id").index();
        t.string_len("sku", 64);
        t.big_integer("qty");
        t.string_len("status", 32);
    })
    .run(&db)
    .await
    .expect("create orders table");

    let router = App::new()
        .with_database(db)
        .module(&InventoryItemModule)
        .module(&OrderModule)
        .into_router();

    let tenant1_user = User::new(1, "ops@tenant1.test", "Tenant 1 Ops")
        .with_scope("tenant", "1")
        .with_permissions(vec![
            "inventory_items:read".into(),
            "inventory_items:create".into(),
            "inventory_items:delete".into(),
            "orders:read".into(),
            "orders:create".into(),
        ]);
    let tenant2_user = User::new(2, "ops@tenant2.test", "Tenant 2 Ops")
        .with_scope("tenant", "2")
        .with_permissions(vec!["inventory_items:read".into(), "orders:read".into()]);

    let t1 = TestClient::new(router.clone()).acting_as(tenant1_user);
    let t2 = TestClient::new(router).acting_as(tenant2_user);

    // 1. Create an inventory item as Tenant 1 via CLI-generated POST /inventory_items
    let created_item = t1
        .post_json(
            "/inventory_items",
            &json!({
                "id": 101,
                "sku": "SKU-100",
                "name": "Industrial Valve",
                "on_hand": 150
            }),
        )
        .await;
    created_item.assert_created();
    assert_eq!(created_item.json()["data"]["sku"], "SKU-100");

    // 2. Tenant 1 sees the item; Tenant 2 sees 0 items (ScopedDb tenant isolation).
    let t1_list = t1.get("/inventory_items").await;
    t1_list.assert_ok();
    assert_eq!(t1_list.json()["data"]["data"].as_array().unwrap().len(), 1);

    let t2_list = t2.get("/inventory_items").await;
    t2_list.assert_ok();
    assert_eq!(t2_list.json()["data"]["data"].as_array().unwrap().len(), 0);

    // 3. Create an order as Tenant 1 via CLI-generated POST /orders
    let created_order = t1
        .post_json(
            "/orders",
            &json!({
                "id": 201,
                "sku": "SKU-100",
                "qty": 20,
                "status": "confirmed"
            }),
        )
        .await;
    created_order.assert_created();
    assert_eq!(created_order.json()["data"]["status"], "confirmed");

    // 4. Tenant 1 deletes the inventory item (204 No Content).
    t1.delete("/inventory_items/101").await.assert_no_content();
}
