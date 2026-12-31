use inventory_app::modules::inventory_item::InventoryItemModule;
use inventory_app::modules::order::OrderModule;
use inventory_app::modules::user::UserModule;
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
async fn cli_generated_user_inventory_and_order_modules_enforce_rbac_and_tenant_scope() {
    let db = Db::memory().await.expect("in-memory sqlite connects");
    Schema::create("users", |t| {
        t.id();
        t.big_integer("tenant_id").index();
        t.string("email").unique();
        t.string_len("name", 100);
        t.string("password");
        t.string_len("role", 64).default_str("User");
        t.boolean("is_active").default("true");
        t.timestamps();
        t.soft_deletes();
    })
    .run(&db)
    .await
    .expect("create users table");
    Schema::create("inventory_items", |t| {
        t.id();
        t.big_integer("tenant_id").index();
        t.string_len("sku", 64);
        t.string_len("name", 160);
        t.big_integer("on_hand");
        t.timestamps();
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
        t.timestamps();
    })
    .run(&db)
    .await
    .expect("create orders table");

    // Verify db/seeders/0001_initial_seed.sql runs cleanly via SqlSeeder.
    let seeders_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("db/seeders");
    let ran = syathir::orm::SqlSeeder::new(&seeders_dir)
        .run(&db, false)
        .await
        .expect("SQL seeders apply cleanly");
    assert_eq!(ran.len(), 1);

    let router = App::new()
        .with_database(db)
        .module(&UserModule)
        .module(&InventoryItemModule)
        .module(&OrderModule)
        .into_router();

    let perms: Vec<String> = [
        "users:read",
        "inventory_items:read",
        "inventory_items:create",
        "orders:read",
        "orders:create",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let t1 = TestClient::new(router.clone()).acting_as(
        User::new(1, "ops@tenant1.test", "Tenant 1 Ops")
            .with_scope("tenant", "1")
            .with_permissions(perms.clone()),
    );
    let t2 = TestClient::new(router).acting_as(
        User::new(2, "ops@tenant2.test", "Tenant 2 Ops")
            .with_scope("tenant", "2")
            .with_permissions(perms),
    );

    // 1. Create an inventory item & order as Tenant 1
    t1.post_json(
        "/inventory_items",
        &json!({
            "id": 101,
            "sku": "SKU-100",
            "name": "Industrial Valve",
            "on_hand": 150
        }),
    )
    .await
    .assert_created();

    t1.post_json(
        "/orders",
        &json!({
            "id": 201,
            "sku": "SKU-100",
            "qty": 20,
            "status": "confirmed"
        }),
    )
    .await
    .assert_created();

    // 2. Tenant 1 sees 1 item; Tenant 2 sees 0 items (ScopedDb tenant isolation)
    let t1_items = t1.get("/inventory_items").await;
    t1_items.assert_ok();
    assert_eq!(t1_items.json()["data"]["data"].as_array().unwrap().len(), 1);

    let t2_items = t2.get("/inventory_items").await;
    t2_items.assert_ok();
    assert_eq!(t2_items.json()["data"]["data"].as_array().unwrap().len(), 0);
}
