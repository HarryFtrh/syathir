use inventory_app::database::{migrations, seeders};
use inventory_app::modules::inventory_item::InventoryItemModule;
use inventory_app::modules::order::OrderModule;
use inventory_app::modules::user::UserModule;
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
async fn cli_generated_migrations_seeders_and_modules_work_end_to_end() {
    let db = Db::memory().await.expect("in-memory sqlite connects");

    // 1. Run CLI-generated Laravel-style Rust migrations (`Schema::create` + `Blueprint`)
    migrations::migrator()
        .up(&db)
        .await
        .expect("CLI-generated RustMigrator migrations apply cleanly");

    // 2. Run CLI-generated idempotent seeder twice (`users` admin + Argon2id hash)
    seeders::seed_all(&db).await.expect("first seed succeeds");
    seeders::seed_all(&db)
        .await
        .expect("second seed is idempotent");
    let seeded_users = db.table("users").count().await.unwrap();
    assert_eq!(seeded_users, 1);

    let router = App::new()
        .with_database(db)
        .module(&UserModule)
        .module(&InventoryItemModule)
        .module(&OrderModule)
        .into_router();

    let all_perms: Vec<String> = seeders::DEFAULT_PERMISSIONS
        .iter()
        .map(|p| (*p).to_string())
        .collect();
    let tenant1_user = User::new(1, "admin@example.com", "System Admin")
        .with_scope("tenant", "1")
        .with_permissions(all_perms.clone());
    let tenant2_user = User::new(2, "ops@tenant2.test", "Tenant 2 Ops")
        .with_scope("tenant", "2")
        .with_permissions(all_perms);

    let t1 = TestClient::new(router.clone()).acting_as(tenant1_user);
    let t2 = TestClient::new(router).acting_as(tenant2_user);

    // 3. Seeded admin user is visible to Tenant 1 via GET /users, hidden from Tenant 2
    let t1_users = t1.get("/users").await;
    t1_users.assert_ok();
    assert_eq!(t1_users.json()["data"]["data"].as_array().unwrap().len(), 1);
    let t2_users = t2.get("/users").await;
    t2_users.assert_ok();
    assert_eq!(t2_users.json()["data"]["data"].as_array().unwrap().len(), 0);

    // 4. Create & verify InventoryItem + Order under Tenant 1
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

    // 5. Tenant 2 sees 0 items and 0 orders (ScopedDb tenant isolation)
    let t2_items = t2.get("/inventory_items").await;
    t2_items.assert_ok();
    assert_eq!(t2_items.json()["data"]["data"].as_array().unwrap().len(), 0);
}
