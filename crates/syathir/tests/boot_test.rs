use syathir::AppBootExt;
use syathir::prelude::*;
use syathir::testing::TestClient;

#[tokio::test]
async fn test_boot_with_config_happy_path() {
    let mut config = AppConfig::default();
    config.database.url = Some("sqlite::memory:".to_string());
    config.storage.default_disk = "local".to_string();
    config.cache.driver = "memory".to_string();
    config.queue.driver = "memory".to_string();
    config.mail.driver = "memory".to_string();

    let app = App::boot_with_config(config)
        .await
        .expect("App::boot_with_config should boot successfully on valid config");

    let client = TestClient::new(app.into_router());

    // Verify health checks are wired and responsive
    let resp = client.get("/healthz").await;
    resp.assert_status(axum::http::StatusCode::OK);
}

#[tokio::test]
async fn test_boot_with_config_invalid_db_url_fail_fast() {
    let mut config = AppConfig::default();
    config.database.url = Some("unsupported_protocol://localhost/invalid_db".to_string());

    let res = App::boot_with_config(config).await;
    assert!(
        res.is_err(),
        "App::boot_with_config must fail-fast when database URL is unsupported"
    );
}

#[tokio::test]
async fn test_boot_with_config_invalid_mail_driver_fail_fast() {
    let mut config = AppConfig::default();
    config.database.url = Some("sqlite::memory:".to_string());
    config.mail.driver = "unknown_nonexistent_mailer".to_string();

    let res = App::boot_with_config(config).await;
    assert!(
        res.is_err(),
        "App::boot_with_config must fail-fast when mail driver is invalid"
    );
}
