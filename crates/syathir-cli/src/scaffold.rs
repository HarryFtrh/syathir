//! Application scaffolding and project generation.

use std::fs;
use std::path::{Path, PathBuf};
use anyhow::{bail, Context, Result};
fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if c == '-' {
            out.push('_');
        } else {
            out.push(c);
        }
    }
    out
}

pub fn new_app(name: &str, parent: &Path, frontend: &str, _proxy: &str) -> Result<()> {
    let slug = to_snake(name);
    let root = parent.join(&slug);
    if root.exists() {
        bail!("path already exists: {}", root.display());
    }

    let src = root.join("src");
    fs::create_dir_all(&src).with_context(|| format!("create {}", src.display()))?;

    let is_api = frontend.eq_ignore_ascii_case("api") || frontend.eq_ignore_ascii_case("none");

    let syathir_dep = {
        let mut cur = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut found = None;
        for _ in 0..5 {
            let candidate = cur.join("crates/syathir");
            if candidate.join("Cargo.toml").exists() {
                found = Some(candidate);
                break;
            }
            if !cur.pop() {
                break;
            }
        }
        if let Some(path) = found {
            let abs = path.canonicalize().unwrap_or(path);
            let s = abs.to_string_lossy();
            let clean = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
            if is_api {
                format!(
                    r#"# Lean API-only preset (faster compile — excludes View/Inertia/Mail/Queue/Scout/Storage)
syathir = {{ path = "{clean}", default-features = false, features = ["http", "auth", "database-auth", "orm", "validation", "module", "resource", "cache", "database-cache", "limiter", "database-limiter", "telemetry"] }}
# Switch to full web stack when needed:
# syathir = {{ path = "{clean}" }}"#
                )
            } else {
                format!(
                    r#"syathir = {{ path = "{clean}" }}
# Opt-in external cloud drivers (S3, SMTP, Redis, Meilisearch, Socialite) when needed:
# syathir = {{ path = "{clean}", features = ["full"] }}"#
                )
            }
        } else if is_api {
            r#"# Lean API-only preset (faster compile — excludes View/Inertia/Mail/Queue/Scout/Storage)
syathir = { version = "0.1", default-features = false, features = ["http", "auth", "database-auth", "orm", "validation", "module", "resource", "cache", "database-cache", "limiter", "database-limiter", "telemetry"] }
# Switch to full web stack when needed:
# syathir = "0.1""#
                .to_string()
        } else {
            r#"syathir = "0.1"
# Opt-in external cloud drivers (S3, SMTP, Redis, Meilisearch, Socialite) when needed:
# syathir = { version = "0.1", features = ["full"] }"#
                .to_string()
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
tokio = {{ version = "1", features = ["full"] }}
validator = {{ version = "0.19", features = ["derive"] }}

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

    let welcome_env = if is_api { "false" } else { "true" };
    let env_content = format!(
        r#"# Application & Runtime
APP_NAME={slug}
APP_ENV=local
APP_DEBUG=true
APP_WELCOME_PAGE={welcome_env}
# REQUIRED: Generate with `openssl rand -base64 32` and set before deploying.
APP_KEY=
APP_HOST=127.0.0.1
APP_PORT=8000
LOG_LEVEL=info,syathir=debug

# Security & CORS (includes automatic Kiri `*.kiri.local` HTTPS domains)
# TODO: Replace with your actual frontend origins before deploying to production.
CORS_ALLOWED_ORIGINS=http://localhost:3000,http://localhost:5173,https://*.kiri.local,http://*.kiri.local
CSRF_COOKIE_NAME=_syathir_csrf
CSRF_HEADER_NAME=X-CSRF-Token
TRUST_PROXY_HEADERS=false
LIMITER_DRIVER=memory
RATE_LIMIT_MAX=60
RATE_LIMIT_WINDOW_SECS=60

# Database
DATABASE_URL=postgres://postgres:postgres@localhost:5432/{crate_name}
# DATABASE_READ_URL=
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
# REDIS_URL=redis://127.0.0.1:6379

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

    fs::write(root.join(".env"), &env_content)?;
    fs::write(root.join(".env.example"), &env_content)?;

    fs::write(
        src.join("config.rs"),
        r#"//! Schema-validated application configuration.
//!
//! Strongly typed, fail-fast at boot, fully extensible with custom app-specific fields.

use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub app: AppConfig,

    // Define project-specific configuration variables below:
    // pub external_api_key: Option<String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        // Automatically reads and validates standard environment variables (.env)
        let app = AppConfig::from_env()?;

        Ok(Self {
            app,
            // external_api_key: env_or("EXTERNAL_API_KEY", None),
        })
    }
}
"#,
    )?;

    if is_api {
        fs::write(
            src.join("main.rs"),
            r#"mod config;
mod modules;

use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    // Load typed configuration (.env) and auto-wire DB, DB Auth, Cache, Limiter & Health probes
    let cfg = config::Config::load()?;
    let app = syathir::boot_with_config(cfg.app).await?;

    let app = app.route(
        "/",
        get(|| async {
            Json(serde_json::json!({
                "framework": "Syathir",
                "mode": "api",
                "status": "ok"
            }))
        }),
    );

    // Mount bounded contexts (`syathir add module <name>` or `syathir schema generate --modular`):
    // let app = app.module(&modules::orders::OrdersModule);

    app.run_cli().await
}
"#,
        )?;
    } else {
        fs::write(
            src.join("main.rs"),
            r#"mod config;
mod modules;

use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    // Load typed configuration (.env) and auto-wire DB, Auth, Cache, Queue, Events, Views & Health probes
    let cfg = config::Config::load()?;
    let app = syathir::boot_with_config(cfg.app).await?;

    // Full-stack Inertia pages matching `resources/js/Pages/`:
    let app = app
        .route(
            "/login",
            get(|inertia: Inertia| async move {
                inertia.render("Auth/Login", serde_json::json!({ "canResetPassword": true }))
            }),
        )
        .route(
            "/dashboard",
            get(|AuthUser(user): AuthUser, inertia: Inertia| async move {
                inertia.render(
                    "Dashboard",
                    serde_json::json!({
                        "user": {
                            "id": user.id,
                            "name": user.name,
                            "email": user.email,
                            "role": user.role,
                        }
                    }),
                )
            }),
        );

    // Mount additional custom routes or bounded contexts:
    // let app = app.module(&modules::orders::OrdersModule);

    app.run_cli().await
}
"#,
        )?;
    }

    if !is_api {
        // Views Directory & Welcome Landing Page
        let views_dir = root.join("views");
        fs::create_dir_all(&views_dir)?;
        fs::write(
            views_dir.join("welcome.html"),
            include_str!("../../syathir-view/src/templates/welcome.html"),
        )?;

        // Public Assets Directory (auto-served at /public and root assets fallback)
        let public_dir = root.join("public");
        fs::create_dir_all(public_dir.join("css"))?;
        fs::create_dir_all(public_dir.join("js"))?;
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
        fs::write(
            public_dir.join("robots.txt"),
            "User-agent: *\nAllow: /\n",
        )?;
        fs::write(
            public_dir.join("css/app.css"),
            r#"/* Syathir Framework Global App Styles */
:root {
  --bg: #090d16;
  --card-bg: rgba(17, 24, 39, 0.7);
  --card-border: rgba(255, 255, 255, 0.08);
  --accent-primary: #38bdf8;
  --accent-glow: rgba(56, 189, 248, 0.25);
  --accent-secondary: #818cf8;
  --success: #34d399;
  --warning: #fbbf24;
  --danger: #f87171;
  --text: #f1f5f9;
  --text-muted: #94a3b8;
  --font-sans: 'Plus Jakarta Sans', system-ui, -apple-system, sans-serif;
  --font-mono: 'JetBrains Mono', monospace;
}

body {
  margin: 0;
  padding: 0;
  font-family: var(--font-sans);
  background-color: var(--bg);
  color: var(--text);
  -webkit-font-smoothing: antialiased;
}
"#,
        )?;
        fs::write(
            public_dir.join("js/app.js"),
            "// Syathir Framework Frontend Runtime Helper\nconsole.log(\"[Syathir] Assets loaded.\");\n",
        )?;
    }

    let is_svelte = !is_api && frontend.eq_ignore_ascii_case("svelte");
    let is_react = !is_api && frontend.eq_ignore_ascii_case("react");

    if is_api {
        // API-only preset: skip Vite, Tailwind, and Inertia frontend scaffolding.
    } else if is_svelte {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build"
  }},
  "devDependencies": {{
    "@inertiajs/svelte": "^2.0.0",
    "@sveltejs/vite-plugin-svelte": "^4.0.0",
    "autoprefixer": "^10.4.19",
    "svelte": "^5.0.0",
    "tailwindcss": "^3.4.4",
    "vite": "^5.3.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r#"import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import path from 'path';

export default defineConfig({
  plugins: [svelte()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './resources/js'),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'resources/js/app.js',
    },
  },
});
"#,
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r#"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './views/**/*.html',
    './resources/**/*.{svelte,js,ts}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
"#,
        )?;
    } else if is_react {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build"
  }},
  "devDependencies": {{
    "@inertiajs/react": "^2.0.0",
    "@types/react": "^18.3.3",
    "@types/react-dom": "^18.3.0",
    "@vitejs/plugin-react": "^4.3.1",
    "autoprefixer": "^10.4.19",
    "react": "^18.3.1",
    "react-dom": "^18.3.1",
    "tailwindcss": "^3.4.4",
    "typescript": "^5.5.0",
    "vite": "^5.3.0"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r#"import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import path from 'path';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './resources/js'),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'resources/js/app.tsx',
    },
  },
});
"#,
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r#"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './views/**/*.html',
    './resources/**/*.{js,ts,jsx,tsx}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
"#,
        )?;
    } else {
        fs::write(
            root.join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "private": true,
  "type": "module",
  "scripts": {{
    "dev": "vite",
    "build": "vite build"
  }},
  "devDependencies": {{
    "@inertiajs/vue3": "^2.0.0",
    "@vitejs/plugin-vue": "^5.0.0",
    "autoprefixer": "^10.4.19",
    "tailwindcss": "^3.4.4",
    "vite": "^5.3.0",
    "vue": "^3.4.30"
  }}
}}
"#
            ),
        )?;

        fs::write(
            root.join("vite.config.js"),
            r#"import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import path from 'path';

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './resources/js'),
    },
  },
  publicDir: false,
  build: {
    outDir: 'public/build',
    manifest: true,
    rollupOptions: {
      input: 'resources/js/app.js',
    },
  },
});
"#,
        )?;

        fs::write(
            root.join("tailwind.config.js"),
            r#"/** @type {import('tailwindcss').Config} */
export default {
  content: [
    './views/**/*.html',
    './resources/**/*.{vue,js,ts,jsx,tsx}',
  ],
  theme: {
    extend: {},
  },
  plugins: [],
};
"#,
        )?;
    }

    if !is_api {
    fs::write(
        root.join("postcss.config.js"),
        r#"export default {
  plugins: {
    tailwindcss: {},
    autoprefixer: {},
  },
};
"#,
    )?;

    let res_js = root.join("resources/js");
    let res_pages = res_js.join("Pages");
    let res_css = root.join("resources/css");
    fs::create_dir_all(&res_js)?;
    fs::create_dir_all(&res_pages)?;
    fs::create_dir_all(&res_css)?;

    fs::write(
        res_css.join("app.css"),
        "@tailwind base;\n@tailwind components;\n@tailwind utilities;\n",
    )?;

    if is_svelte {
        fs::write(
            res_js.join("app.js"),
            r#"import { createInertiaApp } from '@inertiajs/svelte';
import { mount } from 'svelte';
import '../css/app.css';

createInertiaApp({
  resolve: name => {
    const pages = import.meta.glob('./Pages/**/*.svelte', { eager: true });
    return pages[`./Pages/${name}.svelte`];
  },
  setup({ el, App, props }) {
    mount(App, { target: el, props });
  },
});
"#,
        )?;

        fs::write(
            res_pages.join("Welcome.svelte"),
            r#"<script>
  let { title = "Syathir Application", message = "Precision in Motion" } = $props();
  let count = $state(0);
</script>

<svelte:head>
  <title>{title}</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6 selection:bg-rose-500 selection:text-white">
  <div class="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
    <div class="flex items-center space-x-3">
      <div class="h-10 w-10 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-xl text-white shadow-lg shadow-rose-500/20">
        S
      </div>
      <div>
        <h1 class="text-2xl font-bold tracking-tight text-white">{title}</h1>
        <p class="text-xs uppercase tracking-widest text-slate-400 font-semibold">Svelte 5 Runes + Inertia 2.0</p>
      </div>
    </div>

    <p class="text-slate-300 leading-relaxed">
      {message}. High-performance compiled Rust core with zero-cost Svelte client-side reactivity.
    </p>

    <div class="pt-4 border-t border-slate-800 flex items-center justify-between">
      <button
        onclick={() => count++}
        class="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 active:bg-rose-700 text-white font-medium text-sm transition-all duration-150 shadow-lg shadow-rose-600/30"
      >
        Reactive State: Count is {count}
      </button>

      <span class="text-xs text-slate-500 font-mono">
        Zero Virtual DOM Overhead
      </span>
    </div>
  </div>
</div>
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.svelte"),
            r#"<script>
  let { user = { name: "Developer", email: "admin@example.com" } } = $props();

  function csrfHeaders() {
    const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
    return match ? { 'X-CSRF-Token': decodeURIComponent(match[1]) } : {};
  }

  async function logout() {
    await fetch('/auth/logout', {
      method: 'POST',
      credentials: 'same-origin',
      headers: csrfHeaders(),
    });
    window.location.href = '/login';
  }
</script>

<svelte:head>
  <title>Dashboard — Syathir Application</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 text-slate-100">
  <header class="bg-slate-900 border-b border-slate-800">
    <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
      <div class="flex justify-between h-16">
        <div class="flex items-center space-x-3">
          <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
            S
          </div>
          <span class="font-bold text-lg text-white">Syathir</span>
          <span class="text-xs px-2 py-0.5 rounded bg-rose-500/10 text-rose-400 border border-rose-500/20 font-mono">
            Svelte 5 Runes
          </span>
        </div>
        <div class="flex items-center space-x-4">
          <div class="text-right hidden sm:block">
            <p class="text-sm font-medium text-slate-200">{user.name}</p>
            <p class="text-xs text-slate-500">{user.email}</p>
          </div>
          <button
            onclick={logout}
            class="px-3 py-1.5 rounded-lg border border-slate-700 bg-slate-800 hover:bg-slate-700 text-xs text-slate-300 font-medium transition-colors"
          >
            Log out
          </button>
        </div>
      </div>
    </div>
  </header>

  <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
    <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
      <h1 class="text-xl font-bold text-white mb-2">Welcome back, {user.name}!</h1>
      <p class="text-sm text-slate-400">
        You are authenticated inside your Syathir full-stack modular monolith application.
      </p>
    </div>

    <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">HTTP Engine</p>
        <p class="text-2xl font-bold text-white mt-2">Axum 0.8 + Tokio</p>
        <p class="text-xs text-emerald-400 mt-1">Multi-threaded async runtime</p>
      </div>
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Frontend Engine</p>
        <p class="text-2xl font-bold text-white mt-2">Svelte 5 Runes</p>
        <p class="text-xs text-rose-400 mt-1">Fine-grained reactivity, 0 VDOM</p>
      </div>
      <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
        <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Deployment</p>
        <p class="text-2xl font-bold text-white mt-2">Single Binary</p>
        <p class="text-xs text-amber-400 mt-1">Standalone or behind reverse proxy</p>
      </div>
    </div>
  </main>
</div>
"#,
        )?;

        fs::write(
            res_auth.join("Login.svelte"),
            r#"<script>
  let { errors = {}, canResetPassword = true, status = null } = $props();

  let email = $state('');
  let password = $state('');
  let remember = $state(false);
  let submitting = $state(false);

  async function submit(e) {
    e.preventDefault();
    submitting = true;
    try {
      const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
      const headers = { 'Content-Type': 'application/json' };
      if (match) headers['X-CSRF-Token'] = decodeURIComponent(match[1]);
      const response = await fetch('/auth/login', {
        method: 'POST',
        credentials: 'same-origin',
        headers,
        body: JSON.stringify({ email, password, remember_me: remember }),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.detail || data.error || data.message || 'Login failed.');
      }
    } finally {
      submitting = false;
    }
  }
</script>

<svelte:head>
  <title>Login — Syathir Auth</title>
</svelte:head>

<div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
  <div class="sm:mx-auto sm:w-full sm:max-w-md">
    <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
      S
    </div>
    <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
      Sign in to your account
    </h2>
  </div>

  <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
    <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
      {#if status}
        <div class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {status}
        </div>
      {/if}

      <form class="space-y-6" onsubmit={submit}>
        <div>
          <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
          <div class="mt-1">
            <input id="email" type="email" required bind:value={email} class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
          </div>
        </div>

        <div>
          <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
          <div class="mt-1">
            <input id="password" type="password" required bind:value={password} class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
          </div>
        </div>

        <div>
          <button type="submit" disabled={submitting} class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-rose-500 transition-colors disabled:opacity-50">
            {submitting ? 'Signing in...' : 'Sign in'}
          </button>
        </div>
      </form>
    </div>
  </div>
</div>
"#,
        )?;
    } else if is_react {
        let react_app_entry = r#"import React from 'react';
import { createRoot } from 'react-dom/client';
import { createInertiaApp } from '@inertiajs/react';
import '../css/app.css';

createInertiaApp({
  resolve: (name) => {
    const pages = import.meta.glob('./Pages/**/*.tsx', { eager: true });
    return pages[`./Pages/${name}.tsx`];
  },
  setup({ el, App, props }) {
    createRoot(el).render(<App {...props} />);
  },
});
"#;
        fs::write(res_js.join("app.tsx"), react_app_entry)?;
        fs::write(res_js.join("app.js"), react_app_entry)?;

        fs::write(
            res_pages.join("Welcome.tsx"),
            r#"import React, { useState } from 'react';
import { Head } from '@inertiajs/react';

interface WelcomeProps {
  title?: string;
  message?: string;
}

export default function Welcome({
  title = 'Syathir Application',
  message = 'Precision in Motion',
}: WelcomeProps) {
  const [count, setCount] = useState(0);

  return (
    <>
      <Head title={title} />
      <div className="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6">
        <div className="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
          <h1 className="text-2xl font-bold tracking-tight text-white">{title}</h1>
          <p className="text-slate-300 leading-relaxed">{message}</p>
          <button
            type="button"
            onClick={() => setCount((c) => c + 1)}
            className="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 text-white font-medium text-sm"
          >
            Reactive State: Count is {count}
          </button>
        </div>
      </div>
    </>
  );
}
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.tsx"),
            r#"import React from 'react';
import { Head } from '@inertiajs/react';

interface DashboardProps {
  user?: { name: string; email: string };
}

export default function Dashboard({
  user = { name: 'Developer', email: 'admin@example.com' },
}: DashboardProps) {
  return (
    <>
      <Head title="Dashboard — Syathir Application" />
      <div className="min-h-screen bg-slate-950 text-slate-100 p-8">
        <h1 className="text-xl font-bold text-white">Welcome back, {user.name}!</h1>
      </div>
    </>
  );
}
"#,
        )?;

        fs::write(
            res_auth.join("Login.tsx"),
            r#"import React, { useState } from 'react';
import { Head } from '@inertiajs/react';

export default function Login() {
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [submitting, setSubmitting] = useState(false);

  async function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    setSubmitting(true);
    try {
      const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
      if (match) headers['X-CSRF-Token'] = decodeURIComponent(match[1]);
      const response = await fetch('/auth/login', {
        method: 'POST',
        credentials: 'same-origin',
        headers,
        body: JSON.stringify({ email, password }),
      });
      if (response.ok) {
        window.location.href = '/dashboard';
      } else {
        const data = await response.json().catch(() => ({}));
        alert(data.detail || data.error || data.message || 'Login failed.');
      }
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <>
      <Head title="Login — Syathir Auth" />
      <div className="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
        <form onSubmit={handleSubmit} className="max-w-md mx-auto space-y-6 bg-slate-900 p-8 rounded-2xl border border-slate-800">
          <input
            type="email"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
            placeholder="Email address"
            required
          />
          <input
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="Password"
            required
          />
          <button type="submit" disabled={submitting}>
            {submitting ? 'Signing in...' : 'Sign in'}
          </button>
        </form>
      </div>
    </>
  );
}
"#,
        )?;
    } else {
        fs::write(
            res_js.join("app.js"),
            r#"import { createApp, h } from 'vue';
import { createInertiaApp } from '@inertiajs/vue3';
import '../css/app.css';

createInertiaApp({
  resolve: name => {
    const pages = import.meta.glob('./Pages/**/*.vue', { eager: true });
    return pages[`./Pages/${name}.vue`];
  },
  setup({ el, App, props, plugin }) {
    createApp({ render: () => h(App, props) })
      .use(plugin)
      .mount(el);
  },
});
"#,
        )?;

        fs::write(
            res_pages.join("Welcome.vue"),
            r#"<script setup>
import { ref } from 'vue';
import { Head } from '@inertiajs/vue3';

defineProps({
  title: {
    type: String,
    default: 'Syathir Application',
  },
  message: {
    type: String,
    default: 'Precision in Motion',
  },
});

const count = ref(0);
</script>

<template>
  <Head :title="title" />

  <div class="min-h-screen bg-slate-950 text-slate-100 flex flex-col items-center justify-center p-6 selection:bg-rose-500 selection:text-white">
    <div class="max-w-2xl w-full bg-slate-900 border border-slate-800 rounded-2xl p-8 shadow-2xl space-y-6">
      <div class="flex items-center space-x-3">
        <div class="h-10 w-10 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-xl text-white shadow-lg shadow-rose-500/20">
          S
        </div>
        <div>
          <h1 class="text-2xl font-bold tracking-tight text-white">{{ title }}</h1>
          <p class="text-xs uppercase tracking-widest text-slate-400 font-semibold">Vue 3 SFC + Inertia 2.0</p>
        </div>
      </div>

      <p class="text-slate-300 leading-relaxed">
        {{ message }}. Running on high-performance Tokio + Axum + SeaORM with Inertia 2.0 protocol.
      </p>

      <div class="pt-4 border-t border-slate-800 flex items-center justify-between">
        <button
          @click="count++"
          class="px-5 py-2.5 rounded-lg bg-rose-600 hover:bg-rose-500 active:bg-rose-700 text-white font-medium text-sm transition-all duration-150 shadow-lg shadow-rose-600/30"
        >
          Reactive State: Count is {{ count }}
        </button>

        <span class="text-xs text-slate-500 font-mono">
          Single-File Component
        </span>
      </div>
    </div>
  </div>
</template>
"#,
        )?;

        let res_auth = res_pages.join("Auth");
        fs::create_dir_all(&res_auth)?;

        fs::write(
            res_pages.join("Dashboard.vue"),
            r#"<script setup>
defineProps({
  user: {
    type: Object,
    default: () => ({ name: "Developer", email: "admin@example.com" })
  }
});

async function logout() {
  const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
  const headers = match ? { 'X-CSRF-Token': decodeURIComponent(match[1]) } : {};
  await fetch('/auth/logout', { method: 'POST', credentials: 'same-origin', headers });
  window.location.href = '/login';
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 text-slate-100">
    <header class="bg-slate-900 border-b border-slate-800">
      <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
        <div class="flex justify-between h-16">
          <div class="flex items-center space-x-3">
            <div class="h-9 w-9 rounded-lg bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-lg text-white shadow-md shadow-rose-500/20">
              S
            </div>
            <span class="font-bold text-lg text-white">Syathir</span>
            <span class="text-xs px-2 py-0.5 rounded bg-emerald-500/10 text-emerald-400 border border-emerald-500/20 font-mono">
              Vue 3 SFC
            </span>
          </div>
          <div class="flex items-center space-x-4">
            <div class="text-right hidden sm:block">
              <p class="text-sm font-medium text-slate-200">{{ user.name }}</p>
              <p class="text-xs text-slate-500">{{ user.email }}</p>
            </div>
            <button
              class="px-3 py-1.5 rounded-lg border border-slate-700 bg-slate-800 hover:bg-slate-700 text-xs text-slate-300 font-medium transition-colors"
              @click="logout"
            >
              Log out
            </button>
          </div>
        </div>
      </div>
    </header>

    <main class="max-w-7xl mx-auto py-8 px-4 sm:px-6 lg:px-8 space-y-6">
      <div class="bg-slate-900 border border-slate-800 rounded-2xl p-6 shadow-xl">
        <h1 class="text-xl font-bold text-white mb-2">Welcome back, {{ user.name }}!</h1>
        <p class="text-sm text-slate-400">
          You are authenticated inside your Syathir full-stack modular monolith application.
        </p>
      </div>

      <div class="grid grid-cols-1 md:grid-cols-3 gap-6">
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">HTTP Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Axum 0.8 + Tokio</p>
          <p class="text-xs text-emerald-400 mt-1">Multi-threaded async runtime</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Frontend Engine</p>
          <p class="text-2xl font-bold text-white mt-2">Vue 3 SFC</p>
          <p class="text-xs text-emerald-400 mt-1">Composition API + Script Setup</p>
        </div>
        <div class="bg-slate-900 border border-slate-800 rounded-xl p-5">
          <p class="text-xs font-semibold text-slate-400 uppercase tracking-wider">Deployment</p>
          <p class="text-2xl font-bold text-white mt-2">Single Binary</p>
          <p class="text-xs text-amber-400 mt-1">Standalone or behind reverse proxy</p>
        </div>
      </div>
    </main>
  </div>
</template>
"#,
        )?;

        fs::write(
            res_auth.join("Login.vue"),
            r#"<script setup>
import { ref } from 'vue';

defineProps({
  errors: { type: Object, default: () => ({}) },
  canResetPassword: { type: Boolean, default: true },
  status: { type: String, default: null }
});

const email = ref('');
const password = ref('');
const remember = ref(false);
const submitting = ref(false);

async function submit() {
  submitting.value = true;
  try {
    const match = document.cookie.match(/(?:^|;\s*)_syathir_csrf=([^;]+)/);
    const headers = { 'Content-Type': 'application/json' };
    if (match) headers['X-CSRF-Token'] = decodeURIComponent(match[1]);
    const response = await fetch('/auth/login', {
      method: 'POST',
      credentials: 'same-origin',
      headers,
      body: JSON.stringify({ email: email.value, password: password.value, remember_me: remember.value }),
    });
    if (response.ok) {
      window.location.href = '/dashboard';
    } else {
      const data = await response.json().catch(() => ({}));
      alert(data.detail || data.error || data.message || 'Login failed.');
    }
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <div class="min-h-screen bg-slate-950 flex flex-col justify-center py-12 sm:px-6 lg:px-8 text-slate-100">
    <div class="sm:mx-auto sm:w-full sm:max-w-md">
      <div class="mx-auto h-12 w-12 rounded-xl bg-gradient-to-tr from-rose-500 to-orange-400 flex items-center justify-center font-black text-2xl text-white shadow-xl shadow-rose-500/20">
        S
      </div>
      <h2 class="mt-6 text-center text-3xl font-extrabold text-white tracking-tight">
        Sign in to your account
      </h2>
    </div>

    <div class="mt-8 sm:mx-auto sm:w-full sm:max-w-md">
      <div class="bg-slate-900 py-8 px-4 shadow-2xl sm:rounded-2xl sm:px-10 border border-slate-800">
        <div v-if="status" class="mb-4 text-sm font-medium text-emerald-400 bg-emerald-950/50 p-3 rounded-lg border border-emerald-800">
          {{ status }}
        </div>

        <form class="space-y-6" @submit.prevent="submit">
          <div>
            <label for="email" class="block text-sm font-medium text-slate-300">Email address</label>
            <div class="mt-1">
              <input id="email" v-model="email" type="email" required class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
            </div>
          </div>

          <div>
            <label for="password" class="block text-sm font-medium text-slate-300">Password</label>
            <div class="mt-1">
              <input id="password" v-model="password" type="password" required class="appearance-none block w-full px-3 py-2 border border-slate-700 rounded-lg bg-slate-950 text-slate-100 placeholder-slate-500 focus:outline-none focus:ring-2 focus:ring-rose-500 sm:text-sm" />
            </div>
          </div>

          <div>
            <button type="submit" :disabled="submitting" class="w-full flex justify-center py-2.5 px-4 border border-transparent rounded-lg shadow-sm text-sm font-medium text-white bg-rose-600 hover:bg-rose-500 focus:outline-none focus:ring-2 focus:ring-rose-500 transition-colors disabled:opacity-50">
              {{ submitting ? 'Signing in...' : 'Sign in' }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>
"#,
        )?;
    }
    } // end if !is_api

    fs::create_dir_all(src.join("modules"))?;
    fs::write(
        src.join("modules/mod.rs"),
        "// Bounded contexts — `syathir schema generate` or `syathir add module <name>`\n// Cross-module imports: only `crate::modules::<name>::api`.\n",
    )?;

    fs::create_dir_all(root.join("database/migrations"))?;
    fs::write(root.join("database/migrations/.gitkeep"), "")?;
    fs::create_dir_all(root.join("database/seeders"))?;
    fs::write(root.join("database/seeders/.gitkeep"), "")?;
    if !is_api {
        fs::create_dir_all(root.join("public"))?;
        fs::write(root.join("public/.gitkeep"), "")?;
    }

    // Starter schema.syathir showcasing ergonomic DSL features
    fs::write(
        root.join("schema.syathir"),
        r#"// Syathir Schema DSL — Single Source of Truth
// Run `syathir schema generate` or `syathir migrate:diff` to compile.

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

    println!(
        r#"
  ███████╗██╗   ██╗ █████╗ ████████╗██╗  ██╗██╗██████╗ 
  ██╔════╝╚██╗ ██╔╝██╔══██╗╚══██╔══╝██║  ██║██║██╔══██╗
  ███████╗ ╚████╔╝ ███████║   ██║   ███████║██║██████╔╝
  ╚════██║  ╚██╔╝  ██╔══██║   ██║   ██╔══██║██║██╔══██╗
  ███████║   ██║   ██║  ██║   ██║   ██║  ██║██║██║  ██║
  ╚══════╝   ╚═╝   ╚═╝  ╚═╝   ╚═╝   ╚═╝  ╚═╝╚═╝╚═╝  ╚═╝
  Precision in Motion — Modular Web Framework for Rust
"#
    );
    println!(
        " [✓] Created Syathir modular monolith `{}` at {}",
        slug,
        root.display()
    );
    println!(" [✓] Initialized `src/config.rs`, `src/modules/`, and `schema.syathir`\n");
    println!("Next steps:");
    println!("  1. cd {}", slug);
    println!("  2. syathir schema generate            # Compile schema into wired modules in src/modules/ & migrations");
    println!("  3. syathir migrate                    # Apply SQL migrations to DATABASE_URL");
    if !is_api {
        println!("  4. npm install && npm run build       # Build frontend assets into public/build/");
        println!("  5. cargo run                          # Launch HTTP server");
    } else {
        println!("  4. cargo run                          # Launch HTTP server");
    }
    println!("  * Optional: `syathir docker` to generate Dockerfile, Compose & reverse proxy configs.\n");
    Ok(())
}
