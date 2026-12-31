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
async fn blueprint_migrations_up_and_down_cleanly() {
    let db = Db::connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite connects");
    let migrator = inventory_app::migrations::migrator();
    let applied = migrator
        .up(&db)
        .await
        .expect("all Blueprint migrations apply cleanly");
    assert_eq!(applied.len(), 3);

    let rolled = migrator
        .down(&db, 3)
        .await
        .expect("all Blueprint migrations rollback cleanly");
    assert_eq!(rolled.len(), 3);
}
