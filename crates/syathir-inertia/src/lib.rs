//! Syathir Inertia — Inertia.js v2 protocol adapter for Rust on Axum.
//!
//! Conforms strictly to the modern Inertia.js protocol specification:
//! - Full initial browser requests return HTML bootstraps with `<div id="app" data-page="...">`.
//! - Subsequent navigation returns JSON with `X-Inertia: true`, `X-Inertia-Version`, and `Vary: X-Inertia`.
//! - Stale client asset versions on GET requests automatically trigger `409 Conflict` with `X-Inertia-Location`.
//! - Mutating operations (`POST`, `PUT`, `PATCH`, `DELETE`) redirect using `303 See Other`.
//! - Hard window reload and external boundaries handled via `Inertia::location(...)`.
//! - Serialization failures cleanly propagated without silent `null` coercions.

#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod extractor;
pub mod headers;
pub mod page;
pub mod redirect;
pub mod response;
pub mod view;

pub use config::InertiaConfig;
pub use error::InertiaError;
pub use extractor::{Inertia, InertiaSharedProps};
pub use headers::*;
pub use page::InertiaPage;
pub use response::InertiaResponse;
pub use view::{escape_html, render, render_template, view, ViewEngine};

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::FromRequestParts;
    use axum::http::{header, Method, Request, StatusCode};
    use axum::response::IntoResponse;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_cold_browser_html_bootstrap() {
        let inertia = Inertia {
            is_inertia: false,
            url: "/orders".into(),
            request_version: None,
            method: Method::GET,
            config: Arc::new(InertiaConfig::new("v2.1")),
            ..Default::default()
        };

        let resp = inertia
            .render("Order/Index", json!({ "total": 10 }))
            .unwrap()
            .into_response();

        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/html; charset=utf-8"
        );

        let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let body_str = String::from_utf8(body_bytes.to_vec()).unwrap();
        assert!(body_str.contains(r#"<div id="app" data-page='"#));
        assert!(body_str.contains("Order/Index"));
    }

    #[tokio::test]
    async fn test_spa_json_response_with_version_header() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("v2.1".into()),
            method: Method::GET,
            config: Arc::new(InertiaConfig::new("v2.1")),
            ..Default::default()
        };

        let resp = inertia
            .render("Order/Index", json!({ "total": 10 }))
            .unwrap()
            .into_response();

        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(&X_INERTIA).unwrap(), "true");
        assert_eq!(resp.headers().get(&X_INERTIA_VERSION).unwrap(), "v2.1");
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
    }

    #[tokio::test]
    async fn test_version_mismatch_409_conflict() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("v1.0".into()), // Stale version
            method: Method::GET,
            config: Arc::new(InertiaConfig::new("v2.0")), // Current server version
            ..Default::default()
        };

        assert!(inertia.is_version_mismatch());

        let resp = inertia
            .render("Order/Index", json!({ "orders": [] }))
            .unwrap()
            .into_response();

        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert_eq!(resp.headers().get(&X_INERTIA).unwrap(), "true");
        assert_eq!(resp.headers().get(&X_INERTIA_LOCATION).unwrap(), "/orders");
    }

    #[test]
    fn test_location_abstraction() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/profile".into(),
            request_version: Some("1.0".into()),
            method: Method::GET,
            config: Arc::new(InertiaConfig::default()),
            ..Default::default()
        };

        let resp = inertia.location("https://auth.syathir.test/login");
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        assert_eq!(resp.headers().get(&X_INERTIA).unwrap(), "true");
        assert_eq!(
            resp.headers().get(&X_INERTIA_LOCATION).unwrap(),
            "https://auth.syathir.test/login"
        );

        let non_inertia = Inertia::default();
        let resp_browser = non_inertia.location("/login");
        assert_eq!(resp_browser.status(), StatusCode::FOUND);
        assert_eq!(
            resp_browser.headers().get(header::LOCATION).unwrap(),
            "/login"
        );
    }

    #[test]
    fn test_smart_redirect_mutations_303() {
        let inertia_post = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("1.0".into()),
            method: Method::POST,
            config: Arc::new(InertiaConfig::default()),
            ..Default::default()
        };

        let resp = inertia_post.redirect("/orders/42");
        assert_eq!(resp.status(), StatusCode::SEE_OTHER); // 303 See Other required by Inertia
        assert_eq!(resp.headers().get(header::LOCATION).unwrap(), "/orders/42");
        assert_eq!(resp.headers().get(&X_INERTIA).unwrap(), "true");
    }

    #[tokio::test]
    async fn test_extractor_populates_context() {
        let req = Request::builder()
            .uri("/orders?sort=desc")
            .method(Method::GET)
            .header(&X_INERTIA, "true")
            .header(&X_INERTIA_VERSION, "hash-12345")
            .header(&X_INERTIA_PARTIAL_COMPONENT, "Order/Index")
            .header(&X_INERTIA_PARTIAL_DATA, "orders,filters")
            .body(())
            .unwrap();

        let (mut parts, _) = req.into_parts();
        let inertia = Inertia::from_request_parts(&mut parts, &()).await.unwrap();

        assert!(inertia.is_inertia);
        assert_eq!(inertia.url, "/orders?sort=desc");
        assert_eq!(inertia.request_version.as_deref(), Some("hash-12345"));
        assert_eq!(inertia.method, Method::GET);
        assert_eq!(inertia.partial_component.as_deref(), Some("Order/Index"));
        assert_eq!(inertia.partial_data, vec!["orders", "filters"]);
    }

    #[tokio::test]
    async fn test_partial_reloads_filter_props() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("v1.0".into()),
            method: Method::GET,
            partial_component: Some("Order/Index".into()),
            partial_data: vec!["orders".into()],
            config: Arc::new(InertiaConfig::new("v1.0")),
            ..Default::default()
        };

        let resp = inertia
            .render(
                "Order/Index",
                json!({
                    "orders": [1, 2, 3],
                    "heavy_stats": { "expensive": "data" },
                    "user": "Alice"
                }),
            )
            .unwrap();

        let props = &resp.page.props;
        // Only "orders" should be present; "heavy_stats" and "user" filtered out
        assert!(props.get("orders").is_some());
        assert!(props.get("heavy_stats").is_none());
        assert!(props.get("user").is_none());
    }

    #[tokio::test]
    async fn test_inertia_v2_partial_except_filter() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("v2.0".into()),
            method: Method::GET,
            partial_component: Some("Order/Index".into()),
            partial_except: vec!["heavy_stats".into()],
            config: Arc::new(InertiaConfig::new("v2.0")),
            ..Default::default()
        };

        let resp = inertia
            .render(
                "Order/Index",
                json!({
                    "orders": [1, 2, 3],
                    "heavy_stats": { "expensive": "data" },
                    "user": "Alice"
                }),
            )
            .unwrap();

        let props = &resp.page.props;
        // "heavy_stats" excluded, others preserved
        assert!(props.get("orders").is_some());
        assert!(props.get("user").is_some());
        assert!(props.get("heavy_stats").is_none());
    }

    #[tokio::test]
    async fn test_inertia_v2_deferred_and_merge_props() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("v2.0".into()),
            method: Method::GET,
            config: Arc::new(InertiaConfig::new("v2.0")),
            ..Default::default()
        };

        let resp = inertia
            .render(
                "Order/Index",
                json!({
                    "orders": [1, 2],
                    "analytics": { "revenue": 1000 },
                    "recent_activity": ["login"]
                }),
            )
            .unwrap()
            .with_defer("analytics")
            .with_merge("orders")
            .with_clear_history(true)
            .with_encrypt_history(true);

        // Page props: analytics is deferred so omitted from initial payload
        assert!(resp.page.props.get("orders").is_some());
        assert!(resp.page.props.get("recent_activity").is_some());
        assert!(resp.page.props.get("analytics").is_none());

        // Inertia v2 protocol fields
        assert_eq!(resp.page.clear_history, Some(true));
        assert_eq!(resp.page.encrypt_history, Some(true));
        assert_eq!(resp.page.merge_props, Some(vec!["orders".to_string()]));

        let deferred = resp.page.deferred_props.as_ref().expect("deferredProps");
        assert_eq!(
            deferred.get("default").unwrap(),
            &vec!["analytics".to_string()]
        );

        // Verify JSON serialization uses camelCase matching Inertia 2.0 protocol
        let json_str = serde_json::to_string(&resp.page).unwrap();
        assert!(json_str.contains(r#""clearHistory":true"#));
        assert!(json_str.contains(r#""encryptHistory":true"#));
        assert!(json_str.contains(r#""deferredProps":{"default":["analytics"]}"#));
        assert!(json_str.contains(r#""mergeProps":["orders"]"#));
    }

    #[tokio::test]
    async fn test_inertia_v2_deferred_prop_returned_on_partial_reload() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            request_version: Some("v2.0".into()),
            method: Method::GET,
            partial_component: Some("Order/Index".into()),
            partial_data: vec!["analytics".into()],
            config: Arc::new(InertiaConfig::new("v2.0")),
            ..Default::default()
        };

        let resp = inertia
            .render(
                "Order/Index",
                json!({
                    "orders": [1, 2],
                    "analytics": { "revenue": 1000 }
                }),
            )
            .unwrap()
            .with_defer("analytics");

        // When client performs partial reload for "analytics", it must NOT be stripped by with_defer!
        assert_eq!(resp.page.props.get("analytics"), Some(&json!({ "revenue": 1000 })));
        assert!(resp.page.props.get("orders").is_none());
        assert!(resp.page.deferred_props.is_none());
    }

    #[tokio::test]
    async fn test_inertia_ssr_template_builder_and_fallback() {
        let config = InertiaConfig::new("v1.0")
            .with_ssr(true)
            .with_root_template("<!DOCTYPE html><html><head>@inertiaHead</head><body>@inertia</body></html>");

        let inertia = Inertia {
            is_inertia: false,
            url: "/dashboard".into(),
            config: Arc::new(config),
            ..Default::default()
        };

        // 1. Test build_ssr_html interpolation
        let resp = inertia.render("Dashboard", json!({ "user": "Alice" })).unwrap();
        let head = vec!["<title>Dashboard</title>".to_string(), "<meta name=\"description\">".to_string()];
        let body = "<div id=\"app\" data-page=\"...\"><h1>Hello SSR</h1></div>";
        let ssr_html = resp.build_ssr_html(&head, body);
        assert!(ssr_html.contains("<title>Dashboard</title>"));
        assert!(ssr_html.contains("<meta name=\"description\">"));
        assert!(ssr_html.contains("<h1>Hello SSR</h1>"));

        // 2. Test render_ssr graceful fallback when SSR server is unreachable
        let ssr_resp = inertia.render_ssr("Dashboard", json!({ "user": "Alice" })).await.unwrap();
        let http_res = ssr_resp.into_response();
        assert_eq!(http_res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_shared_props_merge_into_rendered_page() {
        let mut inertia = Inertia {
            is_inertia: true,
            url: "/profile".into(),
            ..Default::default()
        };
        inertia.share("appName", "Syathir Enterprise");
        inertia.share("auth_user", json!({ "id": 1, "name": "Admin" }));

        let resp = inertia.render("Profile", json!({ "bio": "Rust Developer" })).unwrap();
        let props = resp.page.props;
        assert_eq!(props["appName"], "Syathir Enterprise");
        assert_eq!(props["auth_user"]["name"], "Admin");
        assert_eq!(props["bio"], "Rust Developer");
    }
}
