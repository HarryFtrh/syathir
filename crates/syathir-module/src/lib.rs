//! Modular monolith — isolate domains in-process, split to services later.
//!
//! # Strategy
//!
//! 1. **One deployable** app, many **strict modules** (`users`, `orders`, `payments`).
//! 2. Cross-module calls go only through each module's **`api`** surface.
//! 3. Internals stay `pub(crate)` / private so modules cannot "nyelonong".
//! 4. When one domain needs its own scale story: extract that module into a
//!    standalone service (`syathir split module <name>`) and talk over HTTP/gRPC.
//!
//! # Lifecycle
//!
//! ```text
//! register(&mut App)  →  mount routes  →  boot(&App)
//! ```
//!
//! See `docs/ARCHITECTURE.md`.

#![forbid(unsafe_code)]

pub mod contract;

pub use contract::{AppContracts, Contract, ContractRejection};

use axum::Router;
use syathir_http::App;

/// A bounded context that can mount into the monolith — and later run alone.
pub trait Module: Send + Sync {
    /// Stable module id (`"payments"`).
    fn name(&self) -> &'static str;

    /// URL prefix when nested in the monolith (`"/payments"`). Empty = root.
    fn prefix(&self) -> &'static str {
        ""
    }

    /// HTTP routes owned by this module. Defaults to an empty router.
    fn routes(&self) -> Router {
        Router::new()
    }

    /// Phase 1 — before routes mount. Provide services, nest extra routers, etc.
    fn register(&self, _app: &mut App) {}

    /// Fallible Phase 1 — override when module registration can fail (e.g., validating config or wiring dependencies).
    fn try_register(&self, app: &mut App) -> syathir_core::Result<()> {
        self.register(app);
        Ok(())
    }

    /// Phase 2 — after this module's routes are mounted.
    fn boot(&self, _app: &App) {}

    /// Fallible Phase 2 — override when module boot can fail.
    fn try_boot(&self, app: &App) -> syathir_core::Result<()> {
        self.boot(app);
        Ok(())
    }

    /// Optional path to this module's SQL migrations directory (e.g. `src/modules/<name>/migrations`).
    fn migrations(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// Helper to mount a module's router with normalized prefix.
fn mount_module_router(app: &mut App, module: &dyn Module) {
    let name = module.name();
    let raw_prefix = module.prefix().trim();
    let routes = module.routes();

    if raw_prefix.is_empty() || raw_prefix == "/" {
        tracing::info!(module = name, prefix = "/", "mounting root module routes");
        app.merge_router(routes);
    } else {
        let clean_prefix = format!("/{}", raw_prefix.trim_matches('/'));
        tracing::info!(module = name, prefix = %clean_prefix, "mounting nested module routes");
        app.nest_router(&clean_prefix, routes);
    }
}

/// Mount a [`Module`] onto an [`App`] (try_register → nest/merge routes → try_boot), propagating any startup error.
pub fn try_mount(mut app: App, module: &dyn Module) -> syathir_core::Result<App> {
    module.try_register(&mut app)?;
    mount_module_router(&mut app, module);
    module.try_boot(&app)?;
    Ok(app)
}

/// Mount many modules using a robust two-phase lifecycle:
/// - Phase 1: Register all modules and mount their routes so all contracts and DI services are bound.
/// - Phase 2: Boot all modules, allowing cross-module dependency resolution without circular boot failures.
pub fn try_mount_all(mut app: App, modules: &[&dyn Module]) -> syathir_core::Result<App> {
    // Phase 1: Register and mount routes for all modules
    for m in modules {
        m.try_register(&mut app)?;
        mount_module_router(&mut app, *m);
    }

    // Phase 2: Boot all modules now that all services/contracts are registered
    for m in modules {
        m.try_boot(&app)?;
    }

    Ok(app)
}

/// Mount a [`Module`] onto an [`App`] (register → nest/merge routes → boot).
pub fn mount(app: App, module: &dyn Module) -> App {
    try_mount(app, module).unwrap_or_else(|e| {
        panic!("Failed to mount module '{}': {e}", module.name())
    })
}

/// Mount many modules using two-phase mounting.
pub fn mount_all(app: App, modules: &[&dyn Module]) -> App {
    try_mount_all(app, modules).unwrap_or_else(|e| {
        panic!("Failed to mount modules: {e}")
    })
}

/// Extension helpers on [`App`].
pub trait AppModules: Sized {
    fn module(self, module: &dyn Module) -> Self;
    fn modules(self, modules: &[&dyn Module]) -> Self;
    fn try_module(self, module: &dyn Module) -> syathir_core::Result<Self>;
    fn try_modules(self, modules: &[&dyn Module]) -> syathir_core::Result<Self>;
}

impl AppModules for App {
    fn module(self, module: &dyn Module) -> Self {
        mount(self, module)
    }

    fn modules(self, modules: &[&dyn Module]) -> Self {
        mount_all(self, modules)
    }

    fn try_module(self, module: &dyn Module) -> syathir_core::Result<Self> {
        try_mount(self, module)
    }

    fn try_modules(self, modules: &[&dyn Module]) -> syathir_core::Result<Self> {
        try_mount_all(self, modules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use syathir_http::{Json, Router};

    struct Demo;

    impl Module for Demo {
        fn name(&self) -> &'static str {
            "demo"
        }
        fn prefix(&self) -> &'static str {
            "/demo"
        }
        fn routes(&self) -> Router {
            Router::new().route(
                "/",
                get(|| async { Json(serde_json::json!({ "ok": true })) }),
            )
        }
    }

    #[test]
    fn mounts_without_panic() {
        let _app = App::with_config(Default::default()).module(&Demo);
    }

    static REGISTERED: AtomicBool = AtomicBool::new(false);
    static BOOTED: AtomicBool = AtomicBool::new(false);

    struct Lifecycle;

    impl Module for Lifecycle {
        fn name(&self) -> &'static str {
            "lifecycle"
        }
        fn routes(&self) -> Router {
            Router::new()
        }
        fn register(&self, app: &mut App) {
            REGISTERED.store(true, Ordering::SeqCst);
            app.services().set(String::from("from-register"));
        }
        fn boot(&self, app: &App) {
            BOOTED.store(true, Ordering::SeqCst);
            assert_eq!(
                app.services().get::<String>().unwrap().as_str(),
                "from-register"
            );
        }
    }

    #[test]
    fn register_then_boot_order() {
        REGISTERED.store(false, Ordering::SeqCst);
        BOOTED.store(false, Ordering::SeqCst);
        let _app = App::with_config(Default::default()).module(&Lifecycle);
        assert!(REGISTERED.load(Ordering::SeqCst));
        assert!(BOOTED.load(Ordering::SeqCst));
    }

    #[async_trait::async_trait]
    trait InventoryContract: Send + Sync {
        async fn check_stock(&self, sku: &str) -> i64;
    }

    struct MockInventory {
        stock: i64,
    }

    #[async_trait::async_trait]
    impl InventoryContract for MockInventory {
        async fn check_stock(&self, _sku: &str) -> i64 {
            self.stock
        }
    }

    #[tokio::test]
    async fn test_bind_and_resolve_contract() {
        let app = App::with_config(Default::default())
            .bind_contract::<dyn InventoryContract>(Arc::new(MockInventory { stock: 99 }));

        let contract = app.require_contract::<dyn InventoryContract>().unwrap();
        let qty = contract.check_stock("SKU-1").await;
        assert_eq!(qty, 99);
    }

    #[tokio::test]
    async fn test_contract_extractor_in_http_route() {
        use tower::ServiceExt;

        async fn handler(Contract(inv): Contract<dyn InventoryContract>) -> impl IntoResponse {
            let stock = inv.check_stock("widget").await;
            axum::Json(serde_json::json!({ "stock": stock }))
        }

        let app = App::with_config(Default::default())
            .bind_contract::<dyn InventoryContract>(Arc::new(MockInventory { stock: 42 }))
            .route("/stock", axum::routing::get(handler));

        let req = axum::http::Request::builder()
            .uri("/stock")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = app.into_router().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    struct InventoryModule {
        stock: i64,
    }

    impl Module for InventoryModule {
        fn name(&self) -> &'static str {
            "inventory"
        }
        fn routes(&self) -> Router {
            Router::new()
        }
        fn register(&self, app: &mut App) {
            app.provide_contract::<dyn InventoryContract>(Arc::new(MockInventory {
                stock: self.stock,
            }));
        }
    }

    struct OrderModule;

    impl Module for OrderModule {
        fn name(&self) -> &'static str {
            "order"
        }
        fn routes(&self) -> Router {
            async fn checkout(Contract(inv): Contract<dyn InventoryContract>) -> impl IntoResponse {
                let stock = inv.check_stock("laptop").await;
                axum::Json(serde_json::json!({ "available": stock > 0, "stock": stock }))
            }
            Router::new().route("/checkout", axum::routing::post(checkout))
        }
    }

    #[tokio::test]
    async fn test_cross_module_contract_communication() {
        use tower::ServiceExt;

        // InventoryModule provides dyn InventoryContract
        // OrderModule consumes dyn InventoryContract via Contract extractor
        // Neither module imports the other module's concrete struct!
        let app = App::with_config(Default::default())
            .module(&InventoryModule { stock: 15 })
            .module(&OrderModule);

        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/checkout")
            .body(axum::body::Body::empty())
            .unwrap();

        let resp = app.into_router().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    struct BootConsumerModule;

    impl Module for BootConsumerModule {
        fn name(&self) -> &'static str {
            "boot_consumer"
        }
        fn boot(&self, app: &App) {
            let _inv = app
                .require_contract::<dyn InventoryContract>()
                .expect("Two-phase mount must ensure contracts are bound before boot");
        }
    }

    #[tokio::test]
    async fn test_two_phase_mounting_allows_forward_contract_resolution_in_boot() {
        // BootConsumerModule is mounted BEFORE InventoryModule in the array.
        // In single-pass mount, BootConsumerModule's boot() would fail because InventoryModule hasn't registered yet.
        // In two-phase mount, all modules register first, then all boot.
        let _app = App::with_config(Default::default())
            .modules(&[&BootConsumerModule, &InventoryModule { stock: 77 }]);
    }
}
