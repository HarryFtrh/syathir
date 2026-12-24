use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

#[derive(Debug, Clone)]
pub struct RouteEntry {
    pub method: String,
    pub path: String,
    pub handler: String,
    pub scope: String,
}

const HTTP_METHODS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "trace", "any",
];

pub fn scan_routes(app_root: &Path) -> Result<Vec<RouteEntry>> {
    let mut routes = Vec::new();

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

    let main_src = fs::read_to_string(app_root.join("src/main.rs")).unwrap_or_default();
    if main_src.contains("syathir::boot") || main_src.contains("with_auth") {
        routes.push(RouteEntry {
            method: "POST".into(),
            path: "/auth/login".into(),
            handler: "syathir_auth::login".into(),
            scope: "Public".into(),
        });
        routes.push(RouteEntry {
            method: "GET".into(),
            path: "/auth/me".into(),
            handler: "syathir_auth::me".into(),
            scope: "Authenticated".into(),
        });
        routes.push(RouteEntry {
            method: "POST".into(),
            path: "/auth/logout".into(),
            handler: "syathir_auth::logout".into(),
            scope: "Authenticated".into(),
        });
    }

    let src = app_root.join("src");
    let modules_dir = src.join("modules");

    let mut files = Vec::new();
    crate::check::collect_rs_files_excluding(&src, Some(&modules_dir), &mut files);
    files.sort();
    for file in &files {
        if let Ok(content) = fs::read_to_string(file) {
            let source = file
                .strip_prefix(app_root)
                .unwrap_or(file)
                .to_string_lossy()
                .replace('\\', "/");
            parse_route_calls_with_prefix(&content, &source, "", &mut routes);
        }
    }

    if let Ok(entries) = fs::read_dir(&modules_dir) {
        let mut mod_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        mod_dirs.sort();
        for mod_path in mod_dirs {
            let mod_name = mod_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let mut mod_files = Vec::new();
            crate::check::collect_rs_files_excluding(&mod_path, None, &mut mod_files);
            mod_files.sort();

            let sources: Vec<String> = mod_files
                .iter()
                .filter_map(|f| fs::read_to_string(f).ok())
                .collect();
            let prefix = sources
                .iter()
                .find_map(|c| extract_module_prefix(c))
                .unwrap_or_default();

            let before = routes.len();
            let scoped = sources
                .iter()
                .any(|c| c.contains("ScopeContext") || c.contains("TenantContext"));
            for content in &sources {
                parse_route_calls_with_prefix(content, &mod_name, &prefix, &mut routes);
            }
            if scoped {
                for r in routes.iter_mut().skip(before) {
                    r.scope = "Tenant Scoped".into();
                }
            }

            if routes.len() == before {
                if let Some(controller) = mod_files.iter().find(|f| f.ends_with("controller.rs")) {
                    if let Ok(content) = fs::read_to_string(controller) {
                        parse_controller_routes(&content, &mod_name, &mut routes);
                    }
                }
            }
        }
    }

    Ok(routes)
}

fn extract_module_prefix(content: &str) -> Option<String> {
    let idx = content.find("fn prefix(")?;
    let body_start = idx + content[idx..].find('{')?;
    let body_end = body_start + content[body_start..].find('}')?;
    let literal = extract_first_quoted_string(&content[body_start..body_end])?;
    Some(literal.trim_end_matches('/').to_string())
}

#[cfg(test)]
fn parse_route_calls(content: &str, source: &str, routes: &mut Vec<RouteEntry>) {
    parse_route_calls_with_prefix(content, source, "", routes);
}

fn parse_route_calls_with_prefix(
    content: &str,
    source: &str,
    prefix: &str,
    routes: &mut Vec<RouteEntry>,
) {
    let code = mask_non_code(content);
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let (direct_method, is_route, kw_len) = if rest.starts_with(b".route(") {
            (None, true, ".route(".len())
        } else if rest.starts_with(b".nest(") {
            (None, false, ".nest(".len())
        } else if rest.starts_with(b".get(") {
            (Some("GET"), true, ".get(".len())
        } else if rest.starts_with(b".post(") {
            (Some("POST"), true, ".post(".len())
        } else if rest.starts_with(b".put(") {
            (Some("PUT"), true, ".put(".len())
        } else if rest.starts_with(b".patch(") {
            (Some("PATCH"), true, ".patch(".len())
        } else if rest.starts_with(b".delete(") {
            (Some("DELETE"), true, ".delete(".len())
        } else {
            i += 1;
            continue;
        };

        let open = i + kw_len - 1;
        let Some(close) = matching_paren(bytes, open) else {
            break;
        };

        let args_code = &code[open + 1..close];
        let args_src = &content[open + 1..close];
        let (first_arg_len, second_start) = split_first_arg(args_code);

        if let Some(path) = extract_first_quoted_string(&args_src[..first_arg_len]) {
            if direct_method.is_some() && !path.starts_with('/') {
                i = close + 1;
                continue;
            }
            let full = join_paths(prefix, &path);
            let second_code = second_start.map(|s| &args_code[s..]).unwrap_or("");
            let second_src = second_start.map(|s| &args_src[s..]).unwrap_or("");

            if let Some(method) = direct_method {
                let handler = second_src.split_whitespace().collect::<Vec<_>>().join(" ");
                if !handler.is_empty() {
                    push_unique(routes, method, &full, truncate(&handler, 30));
                }
            } else if is_route {
                let mut methods = top_level_methods(second_code);
                if methods.is_empty() {
                    methods.push("ANY".to_string());
                }
                for method in methods {
                    push_unique(routes, &method, &full, format!("{source}::inline"));
                }
            } else if second_code.contains(".route(") || second_code.contains(".nest(") {
                parse_route_calls_with_prefix(second_src, source, &full, routes);
            } else {
                let target = second_src.split_whitespace().collect::<Vec<_>>().join(" ");
                push_unique(routes, "NEST", &format!("{full}/*"), truncate(&target, 30));
            }
        }
        i = close + 1;
    }
}

fn push_unique(routes: &mut Vec<RouteEntry>, method: &str, path: &str, handler: String) {
    if !routes.iter().any(|r| r.path == path && r.method == method) {
        routes.push(RouteEntry {
            method: method.into(),
            path: path.into(),
            handler,
            scope: "Public".into(),
        });
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}

fn join_paths(prefix: &str, path: &str) -> String {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return if path.is_empty() {
            "/".into()
        } else {
            path.to_string()
        };
    }
    if path.is_empty() || path == "/" {
        prefix.to_string()
    } else if path.starts_with('/') {
        format!("{prefix}{path}")
    } else {
        format!("{prefix}/{path}")
    }
}

fn mask_non_code(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    out[i] = b' ';
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 0usize;
                while i < b.len() {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        out[i] = b' ';
                        out[i + 1] = b' ';
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        out[i] = b' ';
                        out[i + 1] = b' ';
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if b[i] != b'\n' {
                            out[i] = b' ';
                        }
                        i += 1;
                    }
                }
            }
            b'r' if matches!(b.get(i + 1), Some(b'"') | Some(b'#'))
                && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) =>
            {
                let mut j = i + 1;
                let mut hashes = 0;
                while b.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                j += 1;
                let start = j;
                loop {
                    if j >= b.len() {
                        break;
                    }
                    if b[j] == b'"'
                        && b[j + 1..]
                            .iter()
                            .take(hashes)
                            .filter(|&&c| c == b'#')
                            .count()
                            == hashes
                    {
                        break;
                    }
                    j += 1;
                }
                for k in start..j.min(b.len()) {
                    if b[k] != b'\n' {
                        out[k] = b' ';
                    }
                }
                i = (j + 1 + hashes).min(b.len());
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        out[i] = b' ';
                        i += 1;
                    }
                    if b[i] != b'\n' {
                        out[i] = b' ';
                    }
                    i += 1;
                }
                i += 1;
            }
            b'\'' => {
                if b.get(i + 1) == Some(&b'\\') {
                    if let Some(end) = b[i + 2..].iter().position(|&c| c == b'\'') {
                        out[i + 1..i + 2 + end].fill(b' ');
                        i += 3 + end;
                        continue;
                    }
                } else if b.get(i + 2) == Some(&b'\'') {
                    out[i + 1] = b' ';
                    i += 3;
                    continue;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| src.to_string())
}

fn matching_paren(b: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (k, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_first_arg(args: &str) -> (usize, Option<usize>) {
    let mut depth = 0i32;
    for (k, c) in args.bytes().enumerate() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => return (k, Some(k + 1)),
            _ => {}
        }
    }
    (args.len(), None)
}

fn top_level_methods(expr: &str) -> Vec<String> {
    let b = expr.as_bytes();
    let mut methods = Vec::new();
    let mut depth = 0i32;
    let mut k = 0;
    while k < b.len() {
        let c = b[k];
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ if depth == 0 && (c.is_ascii_alphabetic() || c == b'_') => {
                let start = k;
                while k < b.len() && (b[k].is_ascii_alphanumeric() || b[k] == b'_') {
                    k += 1;
                }
                let ident = &expr[start..k];
                if b.get(k) == Some(&b'(') && HTTP_METHODS.contains(&ident) {
                    let m = ident.to_ascii_uppercase();
                    if !methods.contains(&m) {
                        methods.push(m);
                    }
                }
                continue;
            }
            _ => {}
        }
        k += 1;
    }
    methods
}

fn parse_controller_routes(content: &str, module_name: &str, routes: &mut Vec<RouteEntry>) {
    let base_path = format!("/api/{}", module_name.replace('_', "-"));
    let is_tenant_scoped = content.contains("ScopeContext") || content.contains("TenantContext");
    let scope_label = if is_tenant_scoped {
        "Tenant Scoped"
    } else {
        "Public/Auth"
    };

    let actions = [
        ("index", "GET", false),
        ("store", "POST", false),
        ("show", "GET", true),
        ("update", "PUT", true),
        ("destroy", "DELETE", true),
    ];
    for (action, method, with_id) in actions {
        if content.contains(&format!("async fn {action}")) {
            let path = if with_id {
                format!("{base_path}/{{id}}")
            } else {
                base_path.clone()
            };
            routes.push(RouteEntry {
                method: method.into(),
                path,
                handler: format!("{module_name}::{action}"),
                scope: scope_label.into(),
            });
        }
    }
}

fn extract_first_quoted_string(s: &str) -> Option<String> {
    let start = s.find('"')? + 1;
    let end = s[start..].find('"')? + start;
    Some(s[start..end].to_string())
}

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

    fn pairs(routes: &[RouteEntry]) -> Vec<(String, String)> {
        routes
            .iter()
            .map(|r| (r.method.clone(), r.path.clone()))
            .collect()
    }

    fn has(routes: &[RouteEntry], method: &str, path: &str) -> bool {
        routes.iter().any(|r| r.method == method && r.path == path)
    }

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
    fn test_multiline_route_with_chained_methods_and_inner_get() {
        let content = r#"
            .route(
                "/storage/file",
                post({
                    move |headers: HeaderMap| async move { headers.get("x"); }
                })
                .get({ move || async move { "ok" } }),
            )
            .route(
                "/queue/dispatch",
                post({ move |h: HeaderMap| async move { h.get(ACCEPT); } }),
            )
        "#;
        let mut routes = Vec::new();
        parse_route_calls(content, "lib", &mut routes);
        assert_eq!(
            pairs(&routes),
            vec![
                ("POST".into(), "/storage/file".into()),
                ("GET".into(), "/storage/file".into()),
                ("POST".into(), "/queue/dispatch".into()),
            ]
        );
    }

    #[test]
    fn test_nest_prefix_and_unresolvable_nest() {
        let content = r#"
            .nest(
                "/payments",
                Router::new()
                    .route("/charge", post(|| async { "paid" }))
                    .layer(Extension(IdempotencyStore::new())),
            )
            .nest("/admin", admin::router())
            // .route("/commented", get(x))
            .route("/{id}", get(Self::show).patch(Self::update).delete(Self::destroy))
        "#;
        let mut routes = Vec::new();
        parse_route_calls(content, "lib", &mut routes);
        assert!(has(&routes, "POST", "/payments/charge"));
        assert!(has(&routes, "NEST", "/admin/*"));
        assert!(has(&routes, "GET", "/{id}"));
        assert!(has(&routes, "PATCH", "/{id}"));
        assert!(has(&routes, "DELETE", "/{id}"));
        assert!(!routes.iter().any(|r| r.path == "/commented"));
    }

    #[test]
    fn test_module_prefix_extraction() {
        let content = r#"fn prefix(&self) -> &'static str { "/catalog" }"#;
        assert_eq!(extract_module_prefix(content).as_deref(), Some("/catalog"));
        assert_eq!(join_paths("/catalog", "/products"), "/catalog/products");
        assert_eq!(join_paths("/catalog", "/"), "/catalog");
    }

    #[test]
    fn test_scan_project_finds_lib_and_module_routes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/modules/catalog")).unwrap();
        std::fs::write(
            root.join("src/lib.rs"),
            r#"
            pub fn app() -> Router {
                Router::new()
                    .route("/", get(home))
                    .route("/queue/dispatch", post(dispatch))
                    .route("/storage/file", post(upload).get(download))
            }
            "#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/modules/catalog/mod.rs"),
            r#"
            impl Module for CatalogModule {
                fn name(&self) -> &'static str { "catalog" }
                fn prefix(&self) -> &'static str { "/catalog" }
                fn routes_with_app(&self, _app: &App) -> Router {
                    Router::new().route("/products", get(list_products).post(create_product))
                }
            }
            "#,
        )
        .unwrap();

        let routes = scan_routes(root).unwrap();
        for (m, p) in [
            ("GET", "/"),
            ("POST", "/queue/dispatch"),
            ("POST", "/storage/file"),
            ("GET", "/storage/file"),
            ("GET", "/catalog/products"),
            ("POST", "/catalog/products"),
        ] {
            assert!(
                has(&routes, m, p),
                "missing {m} {p}; got {:?}",
                pairs(&routes)
            );
        }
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
        assert_eq!(routes[2].path, "/api/orders/{id}");
    }

    #[test]
    fn test_parse_direct_route_group_and_app_methods() {
        let content = r#"
            let _ = map.get("not_a_route");
            RouteGroup::prefix("/v1")
                .get("/items", list_items)
                .post("/items", create_item)
                .delete("/items/{id}", delete_item);
        "#;
        let mut routes = Vec::new();
        parse_route_calls(content, "api", &mut routes);
        assert!(has(&routes, "GET", "/items"));
        assert!(has(&routes, "POST", "/items"));
        assert!(has(&routes, "DELETE", "/items/{id}"));
        assert!(!has(&routes, "GET", "not_a_route"));
    }
}
