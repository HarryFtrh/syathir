mod dx;
mod frontend;
mod ui_kit;
mod vexa;
mod vue_kit;

use crate::commands::runtime::to_snake;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

struct RootCleanupGuard {
    root: Option<PathBuf>,
}

impl RootCleanupGuard {
    fn new(root: PathBuf) -> Self {
        Self { root: Some(root) }
    }

    fn disarm(&mut self) {
        self.root = None;
    }
}

impl Drop for RootCleanupGuard {
    fn drop(&mut self) {
        if let Some(ref root) = self.root {
            let _ = fs::remove_dir_all(root);
        }
    }
}

#[cfg(test)]
pub fn new_app(name: &str, parent: &Path, frontend: &str) -> Result<()> {
    new_app_with_options(name, parent, frontend, false)
}

pub fn new_app_with_options(
    name: &str,
    parent: &Path,
    frontend: &str,
    vexa_ui: bool,
) -> Result<()> {
    let vexa_ui_template = if vexa_ui {
        Some(vexa::VexaTemplate::from_inertia_frontend(frontend)?)
    } else {
        None
    };

    let input_path = Path::new(name);
    let (effective_parent, base_name) = if name.contains('/') || name.contains('\\') {
        let fname = input_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Invalid project path: `{name}`"))?;
        let p = match input_path.parent() {
            Some(par) if !par.as_os_str().is_empty() => {
                if par.is_absolute() {
                    par.to_path_buf()
                } else {
                    parent.join(par)
                }
            }
            _ => parent.to_path_buf(),
        };
        (p, fname)
    } else {
        (parent.to_path_buf(), name)
    };
    let slug = to_snake(base_name);
    let root = effective_parent.join(&slug);
    if root.exists() {
        bail!("path already exists: {}", root.display());
    }

    let src = root.join("src");
    fs::create_dir_all(&src).with_context(|| format!("create {}", src.display()))?;
    let mut root_guard = RootCleanupGuard::new(root.clone());

    let is_api = frontend.eq_ignore_ascii_case("api") || frontend.eq_ignore_ascii_case("none");
    let vexa_template = vexa::VexaTemplate::from_frontend(frontend);
    let is_inertia = !is_api && vexa_template.is_none();

    let (syathir_dep, syathir_dev_dep) = {
        let local_opt = std::env::var("SYATHIR_LOCAL_PATH")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"));
        let found = match local_opt.as_deref() {
            Some("1" | "true" | "auto") => {
                let mut cur = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let mut detected = None;
                for _ in 0..5 {
                    let candidate = cur.join("crates/syathir");
                    if candidate.join("Cargo.toml").exists() {
                        detected = Some(candidate);
                        break;
                    }
                    if !cur.pop() {
                        break;
                    }
                }
                detected
            }
            Some(explicit) => Some(PathBuf::from(explicit)),
            None => None,
        };
        if let Some(path) = found {
            let abs = path.canonicalize().unwrap_or(path);
            let s = abs.to_string_lossy();
            let clean = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
            let main_dep = if !is_inertia {
                format!(
                    r#"# Batteries-included PostgreSQL-first API / ERP stack (Auth, Services, Documents)
syathir = {{ path = "{clean}" }}
# Add external drivers or Inertia UI only when needed:
# syathir = {{ path = "{clean}", features = ["inertia", "redis", "s3", "smtp"] }}"#
                )
            } else {
                format!(
                    r#"syathir = {{ path = "{clean}", features = ["inertia"] }}
# Opt-in external cloud drivers (S3, SMTP, Redis, Meilisearch, OAuth) when needed:
# syathir = {{ path = "{clean}", features = ["inertia", "redis", "s3", "smtp"] }}"#
                )
            };
            let dev_dep =
                format!(r#"syathir = {{ path = "{clean}", features = ["testing", "sqlite"] }}"#);
            (main_dep, dev_dep)
        } else {
            let ver = env!("CARGO_PKG_VERSION");
            let main_dep = if !is_inertia {
                format!(
                    r#"# Batteries-included PostgreSQL-first API / ERP stack (Auth, Services, Documents)
syathir = "{ver}"
# Add external drivers or Inertia UI only when needed:
# syathir = {{ version = "{ver}", features = ["inertia", "redis", "s3", "smtp"] }}"#
                )
            } else {
                format!(
                    r#"syathir = {{ version = "{ver}", features = ["inertia"] }}
# Opt-in external cloud drivers (S3, SMTP, Redis, Meilisearch, OAuth) when needed:
# syathir = {{ version = "{ver}", features = ["inertia", "redis", "s3", "smtp"] }}"#
                )
            };
            let dev_dep =
                format!(r#"syathir = {{ version = "{ver}", features = ["testing", "sqlite"] }}"#);
            (main_dep, dev_dep)
        }
    };

    let crate_name = slug.replace('-', "_");
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
default-run = "{crate_name}"

[dependencies]
{syathir_dep}
async-trait = "0.1"
chrono = {{ version = "0.4", features = ["serde"] }}
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"
tokio = {{ version = "1", features = ["rt-multi-thread", "macros", "signal"] }}
validator = {{ version = "0.21", features = ["derive"] }}

[dev-dependencies]
{syathir_dev_dep}

# Keep target/ directory small and link times fast
[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false

[profile.test]
debug = "line-tables-only"

[profile.test.package."*"]
debug = false

[profile.release]
strip = "symbols"
lto = "thin"
codegen-units = 1
"#
        ),
    )?;

    let welcome_env = if is_inertia { "true" } else { "false" };
    let pg_pass = generate_secret_hex(16)?;
    let redis_pass = generate_secret_hex(16)?;
    let mut app_key_bytes = [0u8; 32];
    getrandom::fill(&mut app_key_bytes).map_err(|e| anyhow::anyhow!("CSPRNG failed: {e}"))?;
    let app_key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, app_key_bytes);
    let env_content = format!(
        r#"# Application & Runtime
APP_NAME={slug}
APP_ENV=local
APP_DEBUG=true
APP_WELCOME_PAGE={welcome_env}
APP_KEY=base64:{app_key}
APP_HOST=127.0.0.1
APP_PORT=8000
LOG_LEVEL=info,syathir=debug
# Optional file logging (stdout is always enabled; set any path, e.g. /var/log/app/syathir.log or storage/logs/syathir.log)
# LOG_FILE=storage/logs/syathir.log
# LOG_ROTATE=daily

# Security & CORS
# TODO: Replace with your actual frontend origins before deploying to production.
CORS_ALLOWED_ORIGINS=http://localhost:3000,http://localhost:5173
CSRF_COOKIE_NAME=_syathir_csrf
CSRF_HEADER_NAME=csrf-token
TRUST_PROXY_HEADERS=false
LIMITER_DRIVER=memory
RATE_LIMIT_MAX=60
RATE_LIMIT_WINDOW_SECS=60

# Database
# Use a dedicated non-superuser role (NOSUPERUSER NOBYPASSRLS) so PostgreSQL FORCE ROW LEVEL SECURITY is enforced.
POSTGRES_USER=syathir_app
POSTGRES_PASSWORD={pg_pass}
POSTGRES_DB={crate_name}
DATABASE_URL=postgres://syathir_app:{pg_pass}@localhost:5432/{crate_name}
# DATABASE_REPLICA_URL=postgres://syathir_app:{pg_pass}@localhost:5433/{crate_name}
DB_MAX_CONNECTIONS=10
DB_MIN_CONNECTIONS=1
DB_CONNECT_TIMEOUT=8
DB_LOGGING=false

# ClickHouse Analytics (optional — only needed if using syathir-orm ClickHouse driver)
# TODO: Replace with your actual ClickHouse URL before enabling.
# CLICKHOUSE_URL=http://localhost:8123
# CLICKHOUSE_DB=default
# CLICKHOUSE_USER=default
# CLICKHOUSE_PASSWORD=

# Authentication & Throttle
AUTH_TOKEN_TTL_SECS=2592000
AUTH_THROTTLE_MAX_ATTEMPTS=5
AUTH_THROTTLE_WINDOW_SECS=60
AUTH_THROTTLE_LOCKOUT_SECS=900

# Queue & Cache
QUEUE_NAME=default
QUEUE_MAX_RETRIES=3
QUEUE_BACKOFF_MS=100
CACHE_DRIVER=memory
CACHE_PREFIX={slug}_cache
REDIS_PASSWORD={redis_pass}
# REDIS_URL=redis://:{redis_pass}@127.0.0.1:6379/0

# Storage
STORAGE_DISK=local
STORAGE_ROOT=storage/app
# AWS_ACCESS_KEY_ID=
# AWS_SECRET_ACCESS_KEY=
# AWS_REGION=us-east-1
# AWS_BUCKET=

# Mail
MAIL_DRIVER=log
# TODO: Set to a real address from your domain before enabling SMTP.
MAIL_FROM_ADDRESS=no-reply@example.localhost
MAIL_FROM_NAME="{slug}"
"#
    );

    let env_example = env_content
        .replace(&format!("base64:{app_key}"), "")
        .replace(&pg_pass, "CHANGE_ME")
        .replace(&redis_pass, "CHANGE_ME");

    crate::env_crypto::write_private_file(&root.join(".env"), env_content.as_bytes())?;
    fs::write(root.join(".env.example"), &env_example)?;
    fs::write(
        root.join(".gitignore"),
        concat!(
            "# Rust / Cargo\n",
            "/target\n",
            "\n",
            "# Environment & Secrets\n",
            ".env\n",
            ".env.*\n",
            "!.env.example\n",
            "!.env.enc\n",
            "!.env.encrypted\n",
            "\n",
            "# Frontend / Node / pnpm / Vite\n",
            "node_modules/\n",
            "public/build/\n",
            "dist/\n",
            ".svelte-kit/\n",
            ".vite/\n",
            ".eslintcache\n",
            "coverage/\n",
            "npm-debug.log*\n",
            "pnpm-debug.log*\n",
            "\n",
            "# Local Databases & Storage\n",
            "*.sqlite\n",
            "*.sqlite-shm\n",
            "*.sqlite-wal\n",
            "storage/logs/\n",
            "storage/app/\n",
            "\n",
            "# OS / Editor\n",
            ".DS_Store\n",
            "Thumbs.db\n",
        ),
    )?;

    fs::create_dir_all(root.join("config"))?;
    fs::write(
        root.join("config/default.toml"),
        format!(
            r#"# Layered base configuration (overridden by config/{{APP_ENV}}.toml and .env / OS env).
[server]
name = "{slug}"
host = "127.0.0.1"
port = 8000
log_level = "info,syathir=debug"

[database]
max_connections = 10
min_connections = 1
connect_timeout = 8

[security]
csrf_cookie_name = "_syathir_csrf"
csrf_header_name = "csrf-token"

[cache]
driver = "memory"
prefix = "{slug}_cache"
"#
        ),
    )?;

    fs::write(
        src.join("config.rs"),
        r#"//! Schema-validated application configuration.

use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub app: AppConfig,

}

impl Config {
    pub fn load() -> Result<Self> {
        let app = AppConfig::load_layered(".").or_else(|_| AppConfig::from_env())?;

        Ok(Self {
            app,
        })
    }
}
"#,
    )?;

    let routes_dir = src.join("routes");
    fs::create_dir_all(&routes_dir)?;
    fs::write(routes_dir.join("mod.rs"), "pub mod api;\n")?;
    fs::write(
        routes_dir.join("api.rs"),
        r#"//! Application API routes mounted under `/api/v1`.

use syathir::prelude::*;

pub fn routes() -> RouteGroup {
    RouteGroup::prefix("/api/v1")
        .get("/status", status)
}

async fn status() -> ApiResult {
    ok(json!({
        "framework": "Syathir",
        "version": syathir::VERSION,
        "status": "ok"
    }))
}
"#,
    )?;

    let crate_ident = crate_name.clone();
    fs::write(
        src.join("lib.rs"),
        "pub mod config;\n#[path = \"../db/migrations/mod.rs\"]\npub mod migrations;\npub mod modules;\npub mod routes;\n",
    )?;

    if !is_inertia {
        fs::write(
            src.join("main.rs"),
            format!(
                r#"use {crate_ident}::{{config, routes}};

use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {{
    let cfg = config::Config::load()?;
    let app = syathir::boot_with_config(cfg.app).await?;

    let app = app
        .get("/", || async {{
            ok(json!({{
                "framework": "Syathir",
                "mode": "api",
                "status": "ok"
            }}))
        }})
        .routes(routes::api::routes());

    app.run_cli().await
}}
"#
            ),
        )?;
    } else {
        fs::write(
            src.join("main.rs"),
            format!(
                r#"use {crate_ident}::{{config, routes}};

use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {{
    let cfg = config::Config::load()?;
    let app = syathir::boot_with_config(cfg.app).await?;

    let app = app
        .get("/", |inertia: Inertia| async move {{
            inertia.render(
                "Welcome",
                json!({{
                    "title": "{slug}",
                    "message": "Precision in Motion"
                }}),
            )
        }})
        .get("/login", |inertia: Inertia| async move {{
            inertia.render("Auth/Login", json!({{ "canResetPassword": true }}))
        }})
        .get("/dashboard", |AuthUser(user): AuthUser, inertia: Inertia| async move {{
            inertia.render(
                "Dashboard",
                json!({{
                    "user": {{
                        "id": user.id,
                        "name": user.name,
                        "email": user.email,
                        "role": user.role,
                    }}
                }}),
            )
        }})
        .routes(routes::api::routes());

    app.run_cli().await
}}
"#
            ),
        )?;
    }

    if is_inertia {
        let public_dir = root.join("public");
        fs::create_dir_all(&public_dir)?;
        fs::write(
            public_dir.join("favicon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32">
  <defs>
    <linearGradient id="syathir-grad" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#38bdf8" />
      <stop offset="100%" stop-color="#818cf8" />
    </linearGradient>
  </defs>
  <rect width="32" height="32" rx="8" fill="#090d16"/>
  <path d="M8 22L16 6L24 22L16 18L8 22Z" fill="url(#syathir-grad)"/>
  <circle cx="16" cy="14" r="2.5" fill="#ffffff" />
</svg>
"##,
        )?;
        fs::write(public_dir.join("robots.txt"), "User-agent: *\nAllow: /\n")?;
    }

    let is_svelte = is_inertia && frontend.eq_ignore_ascii_case("svelte");
    let is_react = is_inertia && frontend.eq_ignore_ascii_case("react");

    if is_api {
    } else if let Some(template) = vexa_template {
        vexa::clone_vexa_template(template, &root.join("web"))?;
    } else if is_svelte {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{slug}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build",
    "lint": "eslint web",
    "lint:fix": "eslint web --fix",
    "format": "prettier --write \"web/**/*.{{js,ts,svelte,css}}\"",
    "format:check": "prettier --check \"web/**/*.{{js,ts,svelte,css}}\"",
    "typecheck": "svelte-check --tsconfig ./tsconfig.json",
    "knip": "knip"
  }},
  "devDependencies": {{
    "@eslint/js": "^9.18.0",
    "@inertiajs/svelte": "^2.0.0",
    "@sveltejs/vite-plugin-svelte": "^4.0.0",
    "autoprefixer": "^10.4.19",
    "eslint": "^9.18.0",
    "globals": "^16.0.0",
    "eslint-plugin-svelte": "^2.46.0",
    "knip": "^5.43.0",
    "prettier": "^3.4.2",
    "prettier-plugin-svelte": "^3.3.2",
    "svelte": "^5.0.0",
    "svelte-check": "^4.1.0",
    "tailwindcss": "^3.4.4",
    "typescript": "^5.7.0",
    "typescript-eslint": "^8.20.0",
    "vite": "^5.3.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r"import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { fileURLToPath, URL } from 'node:url';

export default defineConfig({
  plugins: [svelte()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./web', import.meta.url)),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'web/app.js',
    },
  },
});
",
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './web/**/*.{svelte,js,ts}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
",
        )?;
    } else if is_react {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{slug}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build",
    "lint": "eslint web",
    "lint:fix": "eslint web --fix",
    "format": "prettier --write \"web/**/*.{{js,ts,jsx,tsx,css}}\"",
    "format:check": "prettier --check \"web/**/*.{{js,ts,jsx,tsx,css}}\"",
    "typecheck": "tsc --noEmit",
    "knip": "knip"
  }},
  "devDependencies": {{
    "@eslint/js": "^9.18.0",
    "@inertiajs/react": "^2.0.0",
    "@types/react": "^18.3.3",
    "@types/react-dom": "^18.3.0",
    "@vitejs/plugin-react": "^4.3.1",
    "autoprefixer": "^10.4.19",
    "eslint": "^9.18.0",
    "globals": "^16.0.0",
    "eslint-plugin-react-hooks": "^5.1.0",
    "knip": "^5.43.0",
    "prettier": "^3.4.2",
    "react": "^18.3.1",
    "react-dom": "^18.3.1",
    "tailwindcss": "^3.4.4",
    "typescript": "^5.7.0",
    "typescript-eslint": "^8.20.0",
    "vite": "^5.3.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r"import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath, URL } from 'node:url';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./web', import.meta.url)),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'web/app.tsx',
    },
  },
});
",
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './web/**/*.{js,ts,jsx,tsx}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
",
        )?;
    } else {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{slug}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build",
    "lint": "eslint web",
    "lint:fix": "eslint web --fix",
    "format": "prettier --write \"web/**/*.{{js,ts,vue,css}}\"",
    "format:check": "prettier --check \"web/**/*.{{js,ts,vue,css}}\"",
    "typecheck": "vue-tsc --noEmit",
    "knip": "knip"
  }},
  "devDependencies": {{
    "@eslint/js": "^9.18.0",
    "@inertiajs/vue3": "^2.0.0",
    "@vitejs/plugin-vue": "^5.0.0",
    "autoprefixer": "^10.4.19",
    "eslint": "^9.18.0",
    "globals": "^16.0.0",
    "eslint-plugin-vue": "^9.32.0",
    "knip": "^5.43.0",
    "prettier": "^3.4.2",
    "tailwindcss": "^3.4.4",
    "typescript": "^5.7.0",
    "typescript-eslint": "^8.20.0",
    "vite": "^5.3.0",
    "vue": "^3.4.30",
    "vue-tsc": "^2.2.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r"import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import { fileURLToPath, URL } from 'node:url';

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./web', import.meta.url)),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'web/app.js',
    },
  },
});
",
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './web/**/*.{vue,js,ts,jsx,tsx}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
",
        )?;
    }

    if is_inertia {
        frontend::scaffold_frontend_pages(&root, is_svelte, is_react)?;
        if let Some(ui_template) = vexa_ui_template {
            vexa::pull_vexa_ui_into_inertia(ui_template, &root, &slug)?;
        }
        dx::write_inertia_tooling(&root, is_svelte, is_react, vexa_ui_template.is_some())?;
    }
    dx::write_workspace_dx(&root, is_api, is_svelte, is_react, vexa_template)?;

    fs::create_dir_all(src.join("modules"))?;
    fs::write(
        src.join("modules/mod.rs"),
        "// Bounded contexts — `syathir schema generate` or `syathir add module <name>`\n// Cross-module imports: only `crate::modules::<name>::api`.\n",
    )?;

    let migrations_dir = root.join("db/migrations");
    fs::create_dir_all(&migrations_dir)?;
    let mig_ts = chrono::Utc::now().format("%Y_%m_%d_%H%M%S").to_string();
    let users_mig_id = format!("{mig_ts}_create_users_table");
    let users_mig_file = format!("{users_mig_id}.rs");
    fs::write(
        migrations_dir.join(&users_mig_file),
        format!(
            r#"use syathir::prelude::*;

migration!(
    CreateUsersTable,
    "{users_mig_id}",
    up(db) {{
        Schema::create("users", |t| {{
            t.id();
            t.big_integer("tenant_id").index();
            t.rls_tenant("tenant_id");

            t.string("email").unique();
            t.string_len("name", 100);
            t.string("password").default_str("");
            t.string_len("role", 50).default_str("User");
            t.boolean("is_active").default("true");

            t.timestamps();
            t.soft_deletes();
        }})
        .run(db)
        .await
    }},
    down(db) {{
        Schema::drop_if_exists("users").run(db).await
    }}
);
"#
        ),
    )?;
    crate::schema::codegen::blueprint::write_migrations_mod_rs(&migrations_dir)?;

    let seeders_dir = root.join("db/seeders");
    fs::create_dir_all(&seeders_dir)?;
    fs::write(
        seeders_dir.join("0001_initial_seed.sql"),
        format!(
            r"-- Idempotent starter seeder for `{slug}`.
-- Run with: `syathir db seed`
--
-- Security note: Do NOT hardcode plaintext passwords or admin accounts in SQL seeders.
-- Provision admin accounts securely (Argon2id) via:
--   syathir auth create-admin --email admin@example.com --name &quot;Admin&quot; --role Admin
--
-- Add idempotent reference/lookup data below using `ON CONFLICT DO NOTHING`.
SELECT 1;
"
        )
        .replace("&quot;", "\""),
    )?;
    fs::create_dir_all(root.join("tests"))?;
    fs::write(
        root.join("tests/integration_test.rs"),
        r#"use syathir::prelude::*;
use syathir::testing::TestClient;

#[tokio::test]
async fn http_health_and_csrf_cookie_middleware_smoke() {
    let mut cfg = AppConfig::default();
    cfg.database.url = Some("sqlite::memory:".to_string());

    let app = App::boot_with_config(cfg)
        .await
        .expect("app boots with in-memory sqlite")
        .get("/api/v1/smoke", || async { ok(json!({ "status": "ok" })) });

    let client = TestClient::new(app.into_router());
    client
        .get("/api/v1/smoke")
        .await
        .assert_ok()
        .assert_json_path("data.status", &json!("ok"));
}
"#,
    )?;
    if is_inertia {
        fs::create_dir_all(root.join("public"))?;
        fs::write(
            root.join("public/favicon.svg"),
            include_str!("templates/favicon.svg"),
        )?;
    }

    let pkg_ver = env!("CARGO_PKG_VERSION");
    fs::write(
        root.join("AGENTS.md"),
        format!(
            r#"# {slug} — Syathir v{pkg_ver} Agent & Engineering Guide

## Architecture & Conventions
- **Modular Monolith**: Organize domain slices under `src/modules/<domain>/` (`mod.rs`, `api.rs`, `controllers.rs`, `models.rs`, `repositories.rs`, `requests.rs`, `resources.rs`, `services.rs`). Never import another module's private internal layers — communicate only via `api.rs`, `Contract<T>`, or `EventBus`/`DatabaseOutbox`. Verify with `syathir check`.
- **Frontend Modes & Client Integration**:
  - **Inertia (`--frontend vue|svelte|react`)**: all pages live under the single canonical `web/pages/` directory (never create `src/modules/*/pages/`). Add `--vexa-ui` (with `vue` or `svelte`) to selectively pull Vexa `styles/` + 65 `V*` components + Tailwind CSS v4 into `web/`.
  - **Vexa SPA + API (`--frontend vexa-vue|vexa-svelte`)**: pure API Rust backend (no `inertia`) + Vexa SPA in `web/` (`web/src/views/` or `web/src/routes/`).
  - **External SPA / Axios / `fetch` (`--api`)**: set `withCredentials: true`, `xsrfCookieName: '_syathir_csrf'`, `xsrfHeaderName: 'csrf-token'` (RFC 6648), and allow the frontend origin in `CORS_ALLOWED_ORIGINS`.
- **Zero Unsafe**: Keep `#![forbid(unsafe_code)]`.
- **Layered Config**: Defaults live in `config/default.toml`, overridden by `config/{{APP_ENV}}.toml` and `.env` / OS environment variables (`AppConfig::load_layered(".")`).
- **Database & Seeding**:
  - Default database is PostgreSQL (`sqlx 0.9`).
  - Query API passes `&db` first: `Model::query(&db).where_eq(Model::COL_ID, id).paginate(1, 20).await?`. Use generated `Model::COL_*`, `Model::C_*`, `Model::COLUMNS`, and `escape_like_prefix()` for prefix `LIKE` queries.
  - Rust Blueprint migrations live in `db/migrations/YYYY_MM_DD_HHMMSS_*.rs` and are registered in `db/migrations/mod.rs` (generate with `syathir add migration <name>`, or pass `--sql` only when raw SQL is needed); transactional SQL seeders live in `db/seeders/*.sql`.
  - Sync RBAC roles/permissions with typed `syathir::auth::RbacSeeder` (0 raw SQL) and provision admin accounts with `syathir auth create-admin` (Argon2id, zero plaintext credentials in repo).
- **Async & Graceful Shutdown**:
  - Use `hash_password_async` / `verify_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`, and `UploadedFile::validate_max_size_async` in async handlers.
  - Spawn background tasks via `state.spawn_background(...)` and mount `AuditFileSink` via `app.with_audit_sink(sink)` for automatic graceful drain on `SIGTERM`.
- **Security**:
  - CSRF uses RFC 6648 header `csrf-token` and cookie `_syathir_csrf`.
  - `DB_AUTO_ENSURE_TABLES` defaults to `false` in production; run `syathir db init-system && syathir db migrate`.
  - Hyper Slowloris & drain env vars: `HTTP_HEADER_READ_TIMEOUT_SECS` (10), `HTTP_MAX_CONNECTIONS` (4096), `HTTP_PRE_DRAIN_DELAY_MS` (0; set 2000-5000 in K8s).
- **CLI Commands** (space-separated): `syathir dev`, `syathir check`, `syathir docs`, `syathir db setup|migrate|seed|init-system`, `syathir auth create-admin`, `syathir add <kind> <name> -m <module>`, `syathir schema generate|admin|diff|drift`, `syathir split module <name> [--grpc]`, `syathir doctor`.
- **Testing**: Use `syathir::testing::TestClient` (with `.acting_as(User::new(id, email, name))`, `.with_csrf(...)`) and `syathir::testing::refresh_database("db/migrations")`.
"#
        ),
    )?;

    fs::create_dir_all(root.join(".agents/skills/syathir"))?;
    fs::write(
        root.join(".agents/skills/syathir/SKILL.md"),
        format!(
            r"---
name: syathir
description: >-
  Project runbook and framework reference for {slug} built on Syathir v{pkg_ver}.
  Activate when creating modules, routes, models, migrations, auth/RBAC, background
  jobs, or debugging this Syathir application.
---

# {slug} — Syathir v{pkg_ver} Skill

1. Read `AGENTS.md` in the project root for local conventions and CLI commands.
2. Run `syathir docs` (or inspect embedded docs via `syathir-cli`) to browse all 10 official framework guides (`GETTING_STARTED`, `ARCHITECTURE`, `CONVENTIONS`, `HTTP_AND_INERTIA`, `DATABASE`, `AUTH_AND_RBAC`, `SERVICES`, `CLI_AND_CODEGEN`, `SCHEMA_SPEC`, `TESTING`).
3. Enforce modular boundaries with `syathir check`, security/hygiene with `syathir doctor`, and formatting/lints with `cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings`.
4. Use `Model::COL_*` / `Model::C_*` / `Model::COLUMNS` & `Model::verify_schema(&db)` from `#[derive(Record)]`, `QueryBuilder::where_col_eq`, `App::route_layer` for matched-route middleware, `state.spawn_background(...)` for tracked background tasks, enterprise primitives (`ServiceCircuitBreaker`, `DistributedLock`, `StateMachine`, `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, `ops_dashboard_router`), opt-in `graphql`/`grpc` features, and async helpers (`hash_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`) in handlers.
5. Audit every production change against all **15 engineering classes**: (1) Race/Deadlock, (2) Big-O Time/Space/Query Plan/Concurrency & Lock Contention, (3) OOM/FD/Task Leaks, (4) Panic/Overflow, (5) Security (Auth/RLS/SQLi/SSRF/Crypto/Upload), (6) N+1 SQL/Redis/HTTP, (7) Tokio Async-Blocking/Pool Starvation, (8) Cross-Engine SQL Mismatch, (9) Async Cancel/Drop-Safety, (10) Idempotency/Retry-Storm/Thundering-Herd, (11) Graceful Drain/Zero-Downtime Migrations, (12) Monotonic/Server Clock Skew, (13) Observability/Cardinality Hygiene, (14) Supply-Chain/Feature-Matrix builds, and (15) Anti Tumpang Tindih / No Overlapping Features (single canonical path per concern, e.g. `web/pages/` for Inertia pages and `db/migrations/` for Rust Blueprint migrations).
6. **Never skip post-feature review**: any newly added module or refactor must undergo an independent line-by-line review and cross-engine/boundary tests (Postgres UUID/`TIMESTAMPTZ` vs SQLite/MySQL `DATETIME`, whitespace trimming on tokens/IDs, zero-amount probes, `--all-targets --all-features` + minimal feature builds) before commit.
7. Know framework boundaries upfront: terminate TLS & HTTP/2/3 at a reverse proxy (Caddy/Nginx/Cloudflare/ALB) in front of `App::serve()`, add app-level Kafka/NATS if streaming millions of events/sec, and implement thin vendor payment adapters using `PaymentWebhookVerifier`.
"
        ),
    )?;

    fs::write(
        root.join("schema.syathir"),
        r#"// Syathir Schema DSL — Single Source of Truth

enum Role {
    Admin,
    User,
    Auditor
}

model User {
    id
    @tenant
    email     string @unique @email
    name      string(100)
    password  string
    role      Role   @default("User")
    is_active bool   @default(true)

    @timestamps
    @soft_deletes
}
"#,
    )?;

    // Initialize a clean git repository if git is installed (best-effort, never fails scaffold)
    let _ = std::process::Command::new("git")
        .arg("init")
        .current_dir(&root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    println!(
        r"
  ███████╗██╗   ██╗ █████╗ ████████╗██╗  ██╗██╗██████╗
  ██╔════╝╚██╗ ██╔╝██╔══██╗╚══██╔══╝██║  ██║██║██╔══██╗
  ███████╗ ╚████╔╝ ███████║   ██║   ███████║██║██████╔╝
  ╚════██║  ╚██╔╝  ██╔══██║   ██║   ██╔══██║██║██╔══██╗
  ███████║   ██║   ██║  ██║   ██║   ██║  ██║██║██║  ██║
  ╚══════╝   ╚═╝   ╚═╝  ╚═╝   ╚═╝   ╚═╝  ╚═╝╚═╝╚═╝  ╚═╝
  Precision in Motion — Modular Web Framework for Rust
"
    );
    println!(
        " [✓] Created Syathir modular monolith `{}` at {}",
        slug,
        root.display()
    );
    println!(" [✓] Initialized `config/default.toml`, `src/config.rs`, `src/modules/`, and `schema.syathir`");
    if let Some(template) = vexa_template {
        println!(
            " [✓] Cloned `{}` (`{}` branch) into `web/`",
            template.display_name(),
            template.branch()
        );
    } else if let Some(ui_template) = vexa_ui_template {
        println!(
            " [✓] Pulled `{}` UI components & Tailwind v4 styles into `web/`",
            ui_template.display_name()
        );
    }
    println!();
    println!("Next steps:");
    println!("  1. cd {slug}");
    println!(
        "  2. syathir db init-system             # Generate PostgreSQL system tables migration"
    );
    println!("  3. syathir db setup                   # Apply SQL migrations & seeders");
    println!("  4. syathir auth create-admin          # Create first admin account (Argon2id)");
    if vexa_template.is_some() {
        println!("  5. cd web && npm install && npm run dev  # Start Vexa frontend dev server");
        println!("  6. cargo run                             # Launch HTTP server");
    } else if !is_api {
        println!(
            "  5. npm install && npm run build       # Build frontend assets into public/build/"
        );
        println!("  6. cargo run                          # Launch HTTP server");
    } else {
        println!("  5. cargo run                          # Launch HTTP server");
    }
    println!(
        "  * Security check: run `syathir doctor` (checks .env git hygiene & cargo-audit CVEs).\n"
    );
    root_guard.disarm();
    Ok(())
}

pub(crate) fn generate_secret_hex(num_bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("CSPRNG failed: {e}"))?;
    let mut hex = String::with_capacity(num_bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}
