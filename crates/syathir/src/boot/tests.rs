#![allow(clippy::module_inception)]
use super::*;

mod tests {
    use super::*;
    use axum::{http::StatusCode, routing::get, Extension};

    #[derive(Clone)]
    struct CustomService(&'static str);

    #[tokio::test]
    async fn test_deferred_extensions_and_auth_apply_to_routes_added_later() {
        let mut app = App::with_config(syathir_core::Config::default())
            .with_extension(CustomService("from_with_extension"));

        #[cfg(feature = "auth")]
        {
            let auth = syathir_auth::Auth::memory_user("dev@example.com", "Admin", "secret123");
            app = app.with_auth(auth);
        }

        app = app.route(
            "/after-boot",
            get(|Extension(svc): Extension<CustomService>, syathir_auth::MaybeUser(user): syathir_auth::MaybeUser| async move {
                format!("{}:{}", svc.0, user.is_some())
            }),
        );

        let client = crate::testing::TestClient::new(app.into_router());
        let res = client.get("/after-boot").await;

        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.text(), "from_with_extension:false");
    }
}


