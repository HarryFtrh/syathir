pub use crate::contract::{self, Contract, ContractRejection, DomainEvent, ServiceContract};

use crate::App;
use axum::{Extension, Router};
use std::sync::Arc;
use syathir_core::{Result, SyathirError};

/// Trait defining `AppContracts` behavior for module.
pub trait AppContracts {
    fn bind_contract<T: ?Sized + Send + Sync + 'static>(self, contract: Arc<T>) -> Self;

    fn provide_contract<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        contract: Arc<T>,
    ) -> &mut Self;

    fn get_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Option<Arc<T>>;

    fn require_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>>;
}

impl AppContracts for App {
    fn bind_contract<T: ?Sized + Send + Sync + 'static>(self, contract: Arc<T>) -> Self {
        self.set_service(contract.clone())
            .layer(Extension(contract))
    }

    fn provide_contract<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        contract: Arc<T>,
    ) -> &mut Self {
        self.provide(contract)
    }

    fn get_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.services().get::<Arc<T>>().map(|a| (*a).clone())
    }

    fn require_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.get_contract::<T>().ok_or_else(|| {
            SyathirError::Config(format!(
                "Contract '{}' not registered in service container",
                std::any::type_name::<T>()
            ))
        })
    }
}

#[macro_export]
macro_rules! define_module {
    ($name:ident, $slug:literal, $prefix:literal, $routes:expr) => {
        pub struct $name;
        impl $crate::module::Module for $name {
            fn name(&self) -> &'static str {
                $slug
            }
            fn prefix(&self) -> &'static str {
                $prefix
            }
            fn routes(&self) -> $crate::Router {
                $routes
            }
        }
    };
}

/// Trait defining `Module` behavior for module.
pub trait Module: Send + Sync {
    fn name(&self) -> &'static str;

    fn prefix(&self) -> &'static str {
        ""
    }

    fn routes(&self) -> Router {
        Router::new()
    }

    /// Build the module's router with read access to the [`App`] service container.
    ///
    /// Override this instead of [`Self::routes`] to resolve services registered in
    /// [`Self::register`] (via `app.require::<MyService>()`) without storing a
    /// `OnceLock` on the module struct. Defaults to delegating to [`Self::routes`].
    fn routes_with_app(&self, _app: &App) -> Router {
        self.routes()
    }

    fn register(&self, _app: &mut App) {}

    fn try_register(&self, app: &mut App) -> syathir_core::Result<()> {
        self.register(app);
        Ok(())
    }

    fn boot(&self, _app: &App) {}

    fn try_boot(&self, app: &App) -> syathir_core::Result<()> {
        self.boot(app);
        Ok(())
    }

    fn migrations(&self) -> Option<std::path::PathBuf> {
        None
    }

    fn dependencies(&self) -> Vec<&'static str> {
        Vec::new()
    }
}

pub fn validate_dependencies(modules: &[&dyn Module]) -> syathir_core::Result<()> {
    let names: std::collections::HashSet<&'static str> = modules.iter().map(|m| m.name()).collect();
    for module in modules {
        for dep in module.dependencies() {
            if !names.contains(dep) {
                return Err(syathir_core::SyathirError::Config(format!(
                    "Module '{}' requires missing dependency module '{}'",
                    module.name(),
                    dep
                )));
            }
        }
    }
    Ok(())
}

pub fn order_modules_by_dependencies<'a>(
    modules: &[&'a dyn Module],
) -> syathir_core::Result<Vec<&'a dyn Module>> {
    use std::collections::{HashMap, VecDeque};

    let mut in_degree: HashMap<&'static str, usize> = HashMap::new();
    let mut adj: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
    let mut module_map: HashMap<&'static str, &'a dyn Module> = HashMap::new();

    for m in modules {
        let name = m.name();
        if module_map.insert(name, *m).is_some() {
            return Err(syathir_core::SyathirError::Config(format!(
                "Duplicate module name registered: '{name}'"
            )));
        }
        in_degree.entry(name).or_insert(0);
        adj.entry(name).or_default();
    }

    for m in modules {
        let name = m.name();
        for dep in m.dependencies() {
            adj.entry(dep).or_default().push(name);
            *in_degree.entry(name).or_default() += 1;
        }
    }

    let mut queue: VecDeque<&'static str> = VecDeque::new();
    for m in modules {
        let name = m.name();
        if in_degree.get(name).copied().unwrap_or(0) == 0 {
            queue.push_back(name);
        }
    }

    let mut ordered = Vec::new();
    while let Some(u) = queue.pop_front() {
        if let Some(m) = module_map.get(u) {
            ordered.push(*m);
        }
        if let Some(neighbors) = adj.get(u) {
            for v in neighbors {
                if let Some(deg) = in_degree.get_mut(v) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(*v);
                    }
                }
            }
        }
    }

    if ordered.len() != modules.len() {
        return Err(syathir_core::SyathirError::Config(
            "Cyclic module dependency detected among registered modules".to_string(),
        ));
    }

    Ok(ordered)
}

fn mount_module_router(app: &mut App, module: &dyn Module) {
    let name = module.name();
    let raw_prefix = module.prefix().trim();
    let routes = module.routes_with_app(app);

    let trimmed_prefix = raw_prefix.trim_matches('/');
    if trimmed_prefix.is_empty() {
        tracing::info!(module = name, prefix = "/", "mounting root module routes");
        app.merge_router(routes);
    } else {
        let clean_prefix = format!("/{trimmed_prefix}");
        tracing::info!(module = name, prefix = %clean_prefix, "mounting nested module routes");
        app.nest_router(&clean_prefix, routes);
    }
}

/// Collected migration directories declared by mounted [`Module`]s.
#[derive(Clone, Debug, Default)]
pub struct ModuleMigrations(pub Vec<std::path::PathBuf>);

fn record_module_migrations(app: &mut App, module: &dyn Module) {
    if let Some(dir) = module.migrations() {
        let mut dirs = app
            .services()
            .get::<ModuleMigrations>()
            .map(|m| m.0.clone())
            .unwrap_or_default();
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
        app.services().set(ModuleMigrations(dirs));
    }
}

pub fn try_mount(mut app: App, module: &dyn Module) -> syathir_core::Result<App> {
    module.try_register(&mut app)?;
    record_module_migrations(&mut app, module);
    mount_module_router(&mut app, module);
    module.try_boot(&app)?;
    Ok(app)
}

pub fn try_mount_all(mut app: App, modules: &[&dyn Module]) -> syathir_core::Result<App> {
    validate_dependencies(modules)?;
    let ordered = order_modules_by_dependencies(modules)?;

    for m in &ordered {
        m.try_register(&mut app)?;
        record_module_migrations(&mut app, *m);
        mount_module_router(&mut app, *m);
    }

    for m in &ordered {
        m.try_boot(&app)?;
    }

    Ok(app)
}

pub fn mount(app: App, module: &dyn Module) -> App {
    try_mount(app, module)
        .unwrap_or_else(|e| panic!("Failed to mount module '{}': {e}", module.name()))
}

pub fn mount_all(app: App, modules: &[&dyn Module]) -> App {
    try_mount_all(app, modules).unwrap_or_else(|e| panic!("Failed to mount modules: {e}"))
}

/// Trait defining `AppModules` behavior for module.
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
    use crate::{Json, Router};
    use axum::response::IntoResponse;
    use axum::routing::get;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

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
        let _app = App::with_config(Default::default())
            .modules(&[&BootConsumerModule, &InventoryModule { stock: 77 }]);
    }

    struct DepA;
    impl Module for DepA {
        fn name(&self) -> &'static str {
            "dep_a"
        }
    }

    struct DepB;
    impl Module for DepB {
        fn name(&self) -> &'static str {
            "dep_b"
        }
        fn dependencies(&self) -> Vec<&'static str> {
            vec!["dep_a"]
        }
    }

    struct DepC;
    impl Module for DepC {
        fn name(&self) -> &'static str {
            "dep_c"
        }
        fn dependencies(&self) -> Vec<&'static str> {
            vec!["dep_b"]
        }
    }

    #[test]
    fn test_module_dependency_validation_and_ordering() {
        let modules: Vec<&dyn Module> = vec![&DepC, &DepA, &DepB];
        let ordered = order_modules_by_dependencies(&modules).expect("Topological sort succeeds");
        let names: Vec<&'static str> = ordered.iter().map(|m| m.name()).collect();
        assert_eq!(names, vec!["dep_a", "dep_b", "dep_c"]);

        let missing_dep_modules: Vec<&dyn Module> = vec![&DepB];
        let err = validate_dependencies(&missing_dep_modules).unwrap_err();
        assert!(err
            .to_string()
            .contains("requires missing dependency module 'dep_a'"));
    }

    #[derive(Clone)]
    struct StatelessService {
        label: &'static str,
    }

    struct StatelessRoutesModule;

    impl Module for StatelessRoutesModule {
        fn name(&self) -> &'static str {
            "stateless"
        }

        fn prefix(&self) -> &'static str {
            "/stateless"
        }

        fn register(&self, app: &mut App) {
            app.provide(StatelessService {
                label: "no-oncelock",
            });
        }

        fn routes_with_app(&self, app: &App) -> Router {
            let svc = app.require::<StatelessService>();
            Router::new().route(
                "/ping",
                axum::routing::get({
                    let label = svc.label;
                    move || async move { label }
                }),
            )
        }
    }

    #[tokio::test]
    async fn test_routes_with_app_resolves_registered_services_without_oncelock() {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        let router = App::with_config(Default::default())
            .module(&StatelessRoutesModule)
            .into_router();

        let resp = router
            .oneshot(
                Request::builder()
                    .uri("/stateless/ping")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(body.as_ref(), b"no-oncelock");
    }
}
