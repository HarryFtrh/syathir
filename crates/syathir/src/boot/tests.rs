use super::*;
use axum::{http::StatusCode, routing::get, Extension};

#[derive(Clone)]
struct CustomService(&'static str);

#[cfg(all(feature = "auth", feature = "testing"))]
#[tokio::test]
async fn test_deferred_extensions_and_auth_apply_to_routes_added_later() {
    let mut app = App::with_app_config(syathir_core::AppConfig::default())
        .with_extension(CustomService("from_with_extension"));

    #[cfg(feature = "auth")]
    {
        let auth = syathir_auth::Auth::memory_user("dev@example.com", "Admin", "secret123");
        app = app.with_auth(auth);
    }

    app = app.route(
        "/after-boot",
        get(
            |Extension(svc): Extension<CustomService>,
             syathir_auth::MaybeUser(user): syathir_auth::MaybeUser| async move {
                format!("{}:{}", svc.0, user.is_some())
            },
        ),
    );

    let client = crate::testing::TestClient::new(app.into_router());
    let res = client.get("/after-boot").await;

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text(), "from_with_extension:false");
}

#[cfg(feature = "auth")]
#[tokio::test]
async fn test_boot_auth_driver_custom_none_and_invalid_rejected() {
    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    struct EnvRestore(&'static str, Option<String>);
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.1 {
                Some(v) => std::env::set_var(self.0, v),
                None => std::env::remove_var(self.0),
            }
        }
    }

    let _lock = ENV_LOCK.lock().await;
    let _restore = EnvRestore("AUTH_DRIVER", std::env::var("AUTH_DRIVER").ok());

    let config = syathir_core::AppConfig::default();
    let ctx = BootCtx {
        config: &config,
        is_prod: false,
        auto_ensure_tables: false,
        #[cfg(feature = "orm")]
        maybe_db: None,
        #[cfg(feature = "services")]
        job_registry: syathir_services::queue::JobRegistry::new(),
    };

    for driver in ["custom", "none"] {
        std::env::set_var("AUTH_DRIVER", driver);
        let app = App::with_app_config(config.clone());
        let booted = auth_boot::boot_auth(app, &ctx, true).await;
        assert!(
            booted.is_ok(),
            "AUTH_DRIVER={driver} must succeed without error"
        );
    }

    std::env::set_var("AUTH_DRIVER", "invalid_driver_xyz");
    let app = App::with_app_config(config.clone());
    let Err(err) = auth_boot::boot_auth(app, &ctx, true).await else {
        panic!("unknown AUTH_DRIVER must fail with Config error");
    };
    assert!(matches!(err, syathir_core::SyathirError::Config(_)));
}
