use crate::routes::{scan_routes, RouteEntry};
use crate::*;

const PUBLIC_PREFIXES: &[&str] = &[
    "/healthz",
    "/readyz",
    "/livez",
    "/metrics",
    "/login",
    "/register",
    "/forgot-password",
    "/reset-password",
    "/auth/login",
    "/auth/forgot-password",
    "/auth/reset-password",
    "/auth/refresh",
    "/auth/oauth",
    "/auth/passkeys/login",
    "/.well-known",
    "/openapi",
    "/docs",
    "/build",
    "/assets",
];

fn concrete_path(path: &str) -> String {
    path.split('/')
        .map(|seg| {
            if seg.starts_with(':') || (seg.starts_with('{') && seg.ends_with('}')) {
                "1".to_string()
            } else if seg.starts_with('*') {
                "x".to_string()
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn is_public(route: &RouteEntry) -> bool {
    route.path == "/"
        || route.scope.eq_ignore_ascii_case("internal")
        || PUBLIC_PREFIXES.iter().any(|p| route.path.starts_with(p))
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

pub(crate) fn render_playwright_smoke(routes: &[RouteEntry]) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for r in routes {
        let method = r.method.to_ascii_uppercase();
        if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
            continue;
        }
        let path = concrete_path(&r.path);
        if !seen.insert((method.clone(), path.clone())) {
            continue;
        }
        rows.push(format!(
            "  {{ method: {}, path: {}, source: {}, protected: {} }},",
            js_str(&method),
            js_str(&path),
            js_str(&r.path),
            !is_public(r)
        ));
    }

    format!(
        r#"import {{ test, expect, request as pwRequest }} from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import {{ fileURLToPath }} from "node:url";

type RouteCase = {{ method: string; path: string; source: string; protected: boolean }};
type RbacCase = {{ role: string; method: string; path: string; expect: number; body?: unknown }};
type RbacMatrix = {{ loginPath?: string; credentials: Record<string, {{ email: string; password: string }}>; cases: RbacCase[] }};

const routes: RouteCase[] = [
{rows}
];

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const matrixFile = path.join(__dirname, "rbac.matrix.json");
const matrix: RbacMatrix | null = fs.existsSync(matrixFile)
  ? JSON.parse(fs.readFileSync(matrixFile, "utf8"))
  : null;

const extraPublic = (process.env.E2E_PUBLIC_PREFIXES ?? "").split(",").map((p) => p.trim()).filter(Boolean);
const healthPaths = (process.env.E2E_HEALTH_PATHS ?? "/healthz,/readyz").split(",").map((p) => p.trim()).filter(Boolean);

test.describe("health", () => {{
  for (const p of healthPaths) {{
    test(`GET ${{p}} is healthy`, async ({{ request }}) => {{
      const res = await request.get(p);
      expect(res.status(), `${{p}} status`).toBeLessThan(400);
    }});
  }}
}});

test.describe("routes never 5xx and protected routes fail closed", () => {{
  for (const r of routes) {{
    test(`${{r.method}} ${{r.source}}`, async ({{ request }}) => {{
      const res = await request.fetch(r.path, {{ method: r.method, maxRedirects: 0, failOnStatusCode: false }});
      expect(res.status(), `${{r.method}} ${{r.path}} must not crash`).toBeLessThan(500);
      if (r.protected && !extraPublic.some((p) => r.path.startsWith(p))) {{
        expect([301, 302, 303, 307, 401, 403, 404, 405, 419], `${{r.method}} ${{r.path}} must reject anonymous`).toContain(res.status());
      }}
    }});
  }}
}});

test.describe("rbac matrix", () => {{
  test.skip(!matrix || matrix.cases.length === 0, "fill tests/e2e/rbac.matrix.json to enable");
  const baseURL = process.env.E2E_BASE_URL ?? "http://{default_host}:{default_port}";
  for (const c of matrix?.cases ?? []) {{
    test(`${{c.role}} ${{c.method}} ${{c.path}} -> ${{c.expect}}`, async () => {{
      const ctx = await pwRequest.newContext({{ baseURL }});
      const cred = matrix!.credentials[c.role];
      let csrfHeader: Record<string, string> = {{}};
      if (cred) {{
        const login = await ctx.post(matrix!.loginPath ?? "/auth/login", {{ data: cred }});
        expect(login.status(), `login as ${{c.role}}`).toBeLessThan(400);
        const state = await ctx.storageState();
        const csrfCookie = state.cookies.find((ck) => ck.name === "_syathir_csrf");
        if (csrfCookie) {{
          csrfHeader = {{ "csrf-token": csrfCookie.value }};
        }}
      }}
      const res = await ctx.fetch(c.path, {{ method: c.method, headers: csrfHeader, data: c.body, failOnStatusCode: false, maxRedirects: 0 }});
      expect(res.status()).toBe(c.expect);
      await ctx.dispose();
    }});
  }}
}});
"#,
        default_host = syathir_core::DEFAULT_HOST,
        default_port = syathir_core::DEFAULT_PORT,
        rows = rows.join("\n")
    )
}

const MATRIX_TEMPLATE: &str = r#"{
  "loginPath": "/auth/login",
  "credentials": {
    "admin": { "email": "admin@example.com", "password": "change-me" },
    "staff": { "email": "staff@example.com", "password": "change-me" }
  },
  "cases": []
}
"#;

fn render_playwright_config() -> String {
    format!(
        r#"import {{ defineConfig }} from "@playwright/test";

export default defineConfig({{
  testDir: "./tests/e2e",
  timeout: 30_000,
  use: {{
    baseURL: process.env.E2E_BASE_URL ?? "http://{}:{}",
    extraHTTPHeaders: {{ Accept: "application/json" }},
  }},
}});
"#,
        syathir_core::DEFAULT_HOST,
        syathir_core::DEFAULT_PORT
    )
}

pub(crate) fn make_e2e_cmd(project_root: &Path, output: &Path, force: bool) -> Result<()> {
    let root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let out_file = if output.is_relative() {
        root.join(output)
    } else {
        output.to_path_buf()
    };
    if out_file.exists() && !force {
        bail!(
            "{} already exists (use --force to overwrite)",
            out_file.display()
        );
    }
    let routes = scan_routes(&root)?;
    let dir = out_file.parent().unwrap_or(&root).to_path_buf();
    fs::create_dir_all(&dir)?;
    fs::write(&out_file, render_playwright_smoke(&routes))?;
    println!("  + {} ({} route(s))", out_file.display(), routes.len());

    let matrix = dir.join("rbac.matrix.json");
    if !matrix.exists() {
        fs::write(&matrix, MATRIX_TEMPLATE)?;
        println!("  + {}", matrix.display());
    }
    let config = root.join("playwright.config.ts");
    if !config.exists() {
        fs::write(&config, render_playwright_config())?;
        println!("  + {}", config.display());
    }
    println!(
        "\nRun: npx playwright test   (E2E_BASE_URL=http://{}:{})",
        syathir_core::DEFAULT_HOST,
        syathir_core::DEFAULT_PORT
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(method: &str, path: &str, scope: &str) -> RouteEntry {
        RouteEntry {
            method: method.into(),
            path: path.into(),
            handler: "h".into(),
            scope: scope.into(),
        }
    }

    #[test]
    fn renders_smoke_spec_with_protected_flags() {
        let spec = render_playwright_smoke(&[
            route("GET", "/healthz", "Public"),
            route("GET", "/api/products/:id", "Public"),
            route("DELETE", "/api/products/{id}", "Authenticated"),
            route("GET", "/api/products/{id}", "Public"),
            route("OPTIONS", "/api/x", "Public"),
        ]);
        assert!(spec.contains(
            r#"{ method: "GET", path: "/healthz", source: "/healthz", protected: false },"#
        ));
        assert!(spec.contains(r#"{ method: "GET", path: "/api/products/1", source: "/api/products/:id", protected: true },"#));
        assert!(spec.contains(r#"{ method: "DELETE", path: "/api/products/1", source: "/api/products/{id}", protected: true },"#));
        assert_eq!(
            spec.matches(r#"method: "GET", path: "/api/products/1""#)
                .count(),
            1
        );
        assert!(!spec.contains("/api/x"));
        assert!(spec.contains("rbac.matrix.json"));
        assert!(spec.contains("http://127.0.0.1:8000"));
        assert!(!spec.contains("127.0.0.1:3000"));
    }

    #[test]
    fn make_e2e_writes_spec_matrix_and_config() {
        let dir = std::env::temp_dir().join(format!("syathir_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        make_e2e_cmd(&dir, Path::new("tests/e2e/smoke.spec.ts"), false).unwrap();
        assert!(dir.join("tests/e2e/smoke.spec.ts").exists());
        assert!(dir.join("tests/e2e/rbac.matrix.json").exists());
        assert!(dir.join("playwright.config.ts").exists());
        assert!(make_e2e_cmd(&dir, Path::new("tests/e2e/smoke.spec.ts"), false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
