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
//! See `docs/MODULAR_MONOLITH.md`.

#![forbid(unsafe_code)]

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

    /// HTTP routes owned by this module.
    fn routes(&self) -> Router;

    /// Phase 1 — before routes mount. Provide services, nest extra routers, etc.
    fn register(&self, _app: &mut App) {}

    /// Phase 2 — after this module's routes are mounted.
    fn boot(&self, _app: &App) {}
}

/// Mount a [`Module`] onto an [`App`] (register → nest/merge routes → boot).
pub fn mount(mut app: App, module: &dyn Module) -> App {
    module.register(&mut app);

    let name = module.name();
    let prefix = module.prefix();
    let routes = module.routes();
    tracing::info!(module = name, prefix, "mounting module");

    if prefix.is_empty() {
        app.merge_router(routes);
    } else {
        app.nest_router(prefix, routes);
    }

    module.boot(&app);
    app
}

/// Mount many modules in order.
pub fn mount_all(mut app: App, modules: &[&dyn Module]) -> App {
    for m in modules {
        app = mount(app, *m);
    }
    app
}

/// Extension helpers on [`App`].
pub trait AppModules {
    fn module(self, module: &dyn Module) -> Self;
    fn modules(self, modules: &[&dyn Module]) -> Self;
}

impl AppModules for App {
    fn module(self, module: &dyn Module) -> Self {
        mount(self, module)
    }

    fn modules(self, modules: &[&dyn Module]) -> Self {
        mount_all(self, modules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use syathir_http::{Json, Router};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Demo;

    impl Module for Demo {
        fn name(&self) -> &'static str {
            "demo"
        }
        fn prefix(&self) -> &'static str {
            "/demo"
        }
        fn routes(&self) -> Router {
            Router::new().route("/", get(|| async { Json(serde_json::json!({ "ok": true })) }))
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
}
