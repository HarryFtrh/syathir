use syathir::prelude::*;
use syathir::testing::TestClient;
use syathir::AppBootExt;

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

#[tokio::test]
async fn test_boot_registers_database_cli_commands_and_env_rate_limit() {
    let mut config = AppConfig::default();
    config.database.url = Some("sqlite::memory:".to_string());
    config.limiter.max = 2;
    config.limiter.window_secs = 60;

    let app = App::boot_with_config(config).await.expect("boot succeeds");

    for cmd in [
        "migrate",
        "migrate-status",
        "migrate-rollback",
        "seed",
        "work",
    ] {
        assert!(
            app.has_command(cmd),
            "missing built-in runtime CLI command `{cmd}`"
        );
    }

    let app = app
        .get("/ping", || async { "pong" })
        .with_rate_limit_from_env();
    let client = TestClient::new(app.into_router());

    client
        .get("/ping")
        .await
        .assert_status(axum::http::StatusCode::OK);
    client
        .get("/ping")
        .await
        .assert_status(axum::http::StatusCode::OK);
    client
        .get("/ping")
        .await
        .assert_status(axum::http::StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn test_boot_auto_migrate_and_auto_seed_on_startup() {
    let dir = std::env::temp_dir().join(format!("syathir_boot_auto_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("db/migrations")).unwrap();
    std::fs::create_dir_all(dir.join("db/seeders")).unwrap();
    std::fs::create_dir_all(dir.join("database")).unwrap();

    std::fs::write(
        dir.join("db/migrations/20261214000001_create_boot_items.sql"),
        "-- migrate:up\nCREATE TABLE boot_items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n-- migrate:down\nDROP TABLE boot_items;\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("db/seeders/001_boot_items.sql"),
        "INSERT INTO boot_items (id, name) VALUES (1, 'Seeded On Boot');\n",
    )
    .unwrap();

    let db_path = dir.join("database/test.sqlite");
    std::env::set_var("APP_ROOT", &dir);
    std::env::set_var("DB_AUTO_MIGRATE", "true");
    std::env::set_var("DB_AUTO_SEED", "true");

    let mut config = AppConfig::default();
    config.database.url = Some(format!("sqlite:{}?mode=rwc", db_path.display()));
    let app = App::boot_with_config(config)
        .await
        .expect("auto migrate + seed boot");

    std::env::remove_var("DB_AUTO_MIGRATE");
    std::env::remove_var("DB_AUTO_SEED");
    std::env::remove_var("APP_ROOT");

    let db = app.services().get::<Db>().expect("Db registered");
    let row = db
        .query_one("SELECT name FROM boot_items WHERE id = 1", params![])
        .await
        .unwrap()
        .expect("seeded row must exist");
    assert_eq!(row.s("name"), "Seeded On Boot");

    let _ = std::fs::remove_dir_all(&dir);
}
