//! Route scanner and table inspector (`syathir route:list`).
//!
//! Introspects application source files to extract registered HTTP endpoints,
//! controllers, methods, and security scopes.

use std::fs;
use std::path::Path;

use anyhow::Result;

#[derive(Debug, Clone)]
pub struct RouteEntry {
    pub method: String,
    pub path: String,
    pub handler: String,
    pub scope: String,
}

/// Scan application directory for registered routes and controller endpoints.
pub fn scan_routes(app_root: &Path) -> Result<Vec<RouteEntry>> {
    let mut routes = Vec::new();

    // Default system routes always present in Syathir App
    routes.push(RouteEntry {
        method: "GET".into(),
        path: "/healthz".into(),
        handler: "syathir::health_checks".into(),
        scope: "Public".into(),
    });
    routes.push(RouteEntry {
        method: "GET".into(),
        path: "/readyz".into(),
        handler: "syathir::readiness_probe".into(),
        scope: "Public".into(),
    });
    routes.push(RouteEntry {
        method: "GET".into(),
        path: "/metrics".into(),
        handler: "syathir::metrics".into(),
        scope: "Internal".into(),
    });

    // Scan src/main.rs for route registrations
    let main_rs = app_root.join("src/main.rs");
    if main_rs.exists() {
        if let Ok(content) = fs::read_to_string(&main_rs) {
            parse_route_calls(&content, "main", &mut routes);
        }
    }

    // Scan src/modules/
    let modules_dir = app_root.join("src/modules");
    if modules_dir.exists() {
        if let Ok(entries) = fs::read_dir(&modules_dir) {
            for entry in entries.flatten() {
                let mod_path = entry.path();
                if mod_path.is_dir() {
                    let mod_name = mod_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let controller_file = mod_path.join("controller.rs");
                    if controller_file.exists() {
                        if let Ok(content) = fs::read_to_string(&controller_file) {
                            parse_controller_routes(&content, &mod_name, &mut routes);
                        }
                    }
                }
            }
        }
    }

    // Scan src/http/controllers/ (if flat layout)
    let flat_controllers = app_root.join("src/http/controllers");
    if flat_controllers.exists() {
        if let Ok(entries) = fs::read_dir(&flat_controllers) {
            for entry in entries.flatten() {
                let file_path = entry.path();
                if file_path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    let file_stem = file_path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    if file_stem != "mod" {
                        if let Ok(content) = fs::read_to_string(&file_path) {
                            parse_controller_routes(&content, &file_stem, &mut routes);
                        }
                    }
                }
            }
        }
    }

    Ok(routes)
}

fn parse_route_calls(content: &str, source: &str, routes: &mut Vec<RouteEntry>) {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(".route(") {
            // e.g. .route("/", get(|| async ...))
            if let Some(path) = extract_first_quoted_string(trimmed) {
                let method = if trimmed.contains("get(") {
                    "GET"
                } else if trimmed.contains("post(") {
                    "POST"
                } else if trimmed.contains("put(") {
                    "PUT"
                } else if trimmed.contains("delete(") {
                    "DELETE"
                } else {
                    "ANY"
                };

                if !routes.iter().any(|r| r.path == path && r.method == method) {
                    routes.push(RouteEntry {
                        method: method.into(),
                        path,
                        handler: format!("{source}::inline"),
                        scope: "Public".into(),
                    });
                }
            }
        }
    }
}

fn parse_controller_routes(content: &str, module_name: &str, routes: &mut Vec<RouteEntry>) {
    let base_path = format!("/api/{}", module_name.replace('_', "-"));
    let is_tenant_scoped = content.contains("ScopeContext") || content.contains("TenantContext");
    let scope_label = if is_tenant_scoped {
        "Tenant Scoped"
    } else {
        "Public/Auth"
    };

    if content.contains("pub async fn index") || content.contains("async fn index") {
        routes.push(RouteEntry {
            method: "GET".into(),
            path: base_path.clone(),
            handler: format!("{module_name}::index"),
            scope: scope_label.into(),
        });
    }
    if content.contains("pub async fn store") || content.contains("async fn store") {
        routes.push(RouteEntry {
            method: "POST".into(),
            path: base_path.clone(),
            handler: format!("{module_name}::store"),
            scope: scope_label.into(),
        });
    }
    if content.contains("pub async fn show") || content.contains("async fn show") {
        routes.push(RouteEntry {
            method: "GET".into(),
            path: format!("{base_path}/:id"),
            handler: format!("{module_name}::show"),
            scope: scope_label.into(),
        });
    }
    if content.contains("pub async fn update") || content.contains("async fn update") {
        routes.push(RouteEntry {
            method: "PUT".into(),
            path: format!("{base_path}/:id"),
            handler: format!("{module_name}::update"),
            scope: scope_label.into(),
        });
    }
    if content.contains("pub async fn destroy") || content.contains("async fn destroy") {
        routes.push(RouteEntry {
            method: "DELETE".into(),
            path: format!("{base_path}/:id"),
            handler: format!("{module_name}::destroy"),
            scope: scope_label.into(),
        });
    }
}

fn extract_first_quoted_string(s: &str) -> Option<String> {
    let start = s.find('"')? + 1;
    let end = s[start..].find('"')? + start;
    Some(s[start..end].to_string())
}

/// Print formatted table of routes to terminal.
pub fn print_route_table(routes: &[RouteEntry]) {
    println!("\n+--------+------------------------------------+--------------------------------+-----------------+");
    println!("| METHOD | URI PATH                           | HANDLER                        | SCOPE           |");
    println!("+--------+------------------------------------+--------------------------------+-----------------+");
    for r in routes {
        println!(
            "| {:<6} | {:<34} | {:<30} | {:<15} |",
            r.method, r.path, r.handler, r.scope
        );
    }
    println!("+--------+------------------------------------+--------------------------------+-----------------+\n");
    println!("Total registered endpoints: {}\n", routes.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_route_calls() {
        let content = r#"
            App::new()
                .route("/api/v1/ping", get(|| async { "pong" }))
                .route("/api/v1/users", post(create_user))
        "#;
        let mut routes = Vec::new();
        parse_route_calls(content, "main", &mut routes);

        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0].path, "/api/v1/ping");
        assert_eq!(routes[0].method, "GET");
        assert_eq!(routes[1].path, "/api/v1/users");
        assert_eq!(routes[1].method, "POST");
    }

    #[test]
    fn test_parse_controller_routes() {
        let content = r#"
            use syathir::http::ScopeContext;
            pub async fn index() {}
            pub async fn store() {}
            pub async fn show() {}
            pub async fn update() {}
            pub async fn destroy() {}
        "#;
        let mut routes = Vec::new();
        parse_controller_routes(content, "orders", &mut routes);

        assert_eq!(routes.len(), 5);
        assert_eq!(routes[0].path, "/api/orders");
        assert_eq!(routes[0].method, "GET");
        assert_eq!(routes[0].scope, "Tenant Scoped");
        assert_eq!(routes[2].path, "/api/orders/:id");
    }
}
