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

pub fn new_app(name: &str, parent: &Path, frontend: &str, proxy: &str) -> Result<()> {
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

    if !is_api {
        let bin = src.join("bin");
        fs::create_dir_all(&bin)?;

        fs::write(
            bin.join("worker.rs"),
        r#"use std::env;
use std::sync::Arc;
use std::time::Duration;
use syathir::prelude::*;
use syathir::queue::{DatabaseQueue, MemoryQueue, Queue, Worker};

fn parse_arg<T: std::str::FromStr>(args: &[String], long: &str, short: Option<&str>) -> Option<T> {
    args.windows(2)
        .find(|w| w[0] == long || short.is_some_and(|s| w[0] == s))
        .and_then(|w| w[1].parse::<T>().ok())
}

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    let args: Vec<String> = env::args().collect();

    let queue_name = parse_arg::<String>(&args, "--queue", Some("-q"))
        .unwrap_or_else(|| config.queue.default_queue.clone());
    let concurrency = parse_arg::<usize>(&args, "--concurrency", Some("-c")).unwrap_or(1);
    let sleep_ms = parse_arg::<u64>(&args, "--sleep", None).unwrap_or(250);

    println!(
        "Starting Syathir Queue Worker daemon (queue: '{queue_name}', concurrency: {concurrency})..."
    );

    let queue: Arc<dyn Queue> = match config.queue.driver.to_lowercase().as_str() {
        "database" => {
            let db_url = config.database.url.as_deref().unwrap_or("sqlite::memory:");
            let db = syathir::orm::Db::connect(db_url).await?;
            let q = DatabaseQueue::new(db.conn.clone()).with_queue(&queue_name);
            q.ensure_table().await?;
            Arc::new(q)
        }
        _ => Arc::new(MemoryQueue::new()),
    };

    let mut worker = Worker::new(queue).with_sleep_interval(Duration::from_millis(sleep_ms));
    if let Some(max_jobs) = parse_arg::<usize>(&args, "--max-jobs", None) {
        worker = worker.with_max_jobs(max_jobs);
    }
    if let Some(max_time) = parse_arg::<u64>(&args, "--max-time", None) {
        worker = worker.with_max_time(Duration::from_secs(max_time));
    }
    if let Some(memory_mb) = parse_arg::<usize>(&args, "--memory", None) {
        worker = worker.with_max_memory_mb(memory_mb);
    }
    if let Some(timeout_secs) = parse_arg::<u64>(&args, "--timeout", None) {
        worker = worker.with_job_timeout(Duration::from_secs(timeout_secs));
    }
    if let Some(drain_secs) = parse_arg::<u64>(&args, "--drain-timeout", None) {
        worker = worker.with_drain_timeout(Duration::from_secs(drain_secs));
    }

    worker.run_pool(concurrency).await
}
"#,
    )?;

    fs::write(
        bin.join("schedule.rs"),
        r#"use std::env;
use syathir::prelude::*;
use syathir::schedule::{every_minute, job, Schedule, Task};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().collect();
    let action = args.get(1).map(|s| s.as_str()).unwrap_or("run");

    let schedule = Schedule::new().task(Task::cron(
        "heartbeat",
        every_minute(),
        job(|| async {
            println!("Scheduled heartbeat executed.");
            Ok(())
        }),
    ));

    match action {
        "list" => {
            println!("Registered Scheduled Tasks:");
            for (name, trigger) in schedule.describe() {
                println!("  - {name}: {trigger}");
            }
        }
        "run" => {
            let force = args.iter().any(|a| a == "--force");
            let executed = if force {
                schedule.run_all().await?
            } else {
                schedule.run_due().await?
            };
            if executed.is_empty() {
                println!("No tasks were due.");
            } else {
                for task in executed {
                    println!("Executed: {task}");
                }
            }
        }
        "daemon" | "work" => {
            println!("Starting schedule daemon...");
            schedule.spin_intervals().await?;
        }
        other => {
            eprintln!("Unknown action '{other}'. Use 'list', 'run', or 'daemon'.");
        }
    }
    Ok(())
}
"#,
    )?;

    fs::write(
        bin.join("seed.rs"),
        r#"use syathir::orm::Db;
use syathir::prelude::*;
use syathir::seeder::DatabaseSeeder;

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    if let Some(ref url) = config.database.url {
        let db = Db::connect(url).await?;
        let seeder = DatabaseSeeder::new();
        // Register application seeders:
        // seeder.call::<UsersTableSeeder>();
        seeder.run(&db.conn).await?;
        println!("Database seeding completed successfully.");
    } else {
        println!("No DATABASE_URL configured in environment. Skipping database seeding.");
    }
        Ok(())
}
"#,
        )?;
    }

    fs::create_dir_all(src.join("modules"))?;
    fs::write(
        src.join("modules/mod.rs"),
        "// Bounded contexts — `syathir add module <name>`\n// Cross-module imports: only `crate::modules::<name>::api`.\n",
    )?;


    for dir in [
        "migrations",
        "services",
        "storage/app",
        "database",
        "public",
        "deploy/k8s",
    ] {
        fs::create_dir_all(root.join(dir))?;
        fs::write(root.join(dir).join(".gitkeep"), "")?;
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

    // Production Deployment & Anti-Downtime Scaffolding
    fs::write(
        root.join(".dockerignore"),
        r#"target/
**/target/
.git/
.env
*.sqlite
*.sqlite-shm
*.sqlite-wal
"#,
    )?;

    fs::write(
        root.join("Dockerfile"),
        format!(
            r#"# Multi-stage minimal Dockerfile for Syathir (~30MB runtime)
# Stage 1: Build binary
FROM rust:1.85-bookworm AS builder
WORKDIR /app
COPY . .
RUN cargo build --release

# Stage 2: Minimal runtime image
FROM debian:bookworm-slim AS runner
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 wget && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1001 -s /bin/sh syathir
WORKDIR /app

COPY --from=builder --chown=syathir:syathir /app/target/release/{crate_name} /app/server
COPY --chown=syathir:syathir .env /app/.env
COPY --chown=syathir:syathir migrations /app/migrations

USER syathir
# APP_PORT defaults to 8000 — override in docker-compose.yml or .env
ARG APP_PORT=8000
ENV APP_PORT=${{APP_PORT}}
EXPOSE ${{APP_PORT}}
HEALTHCHECK --interval=5s --timeout=3s --retries=3 CMD wget -qO- http://127.0.0.1:${{APP_PORT}}/readyz || exit 1

CMD ["/app/server"]
"#
        ),
    )?;

    // Scaffold all proxy configurations under deploy/proxies/
    let proxy_dir = root.join("deploy/proxies");
    fs::create_dir_all(proxy_dir.join("caddy"))?;
    fs::create_dir_all(proxy_dir.join("traefik"))?;
    fs::create_dir_all(proxy_dir.join("haproxy"))?;
    fs::create_dir_all(proxy_dir.join("nginx"))?;
    fs::create_dir_all(proxy_dir.join("pingora/src"))?;

    // Pingora (Cloudflare 100% Rust Proxy Gateway)
    fs::write(
        proxy_dir.join("pingora/Cargo.toml"),
        r#"[package]
name = "syathir-pingora-gateway"
version = "0.1.0"
edition = "2021"

[dependencies]
async-trait = "0.1"
pingora-core = "0.4"
pingora-proxy = "0.4"
pingora-load-balancing = "0.4"
http = "1.0"
log = "0.4"
env_logger = "0.11"
"#,
    )?;

    fs::write(
        proxy_dir.join("pingora/pingora.toml"),
        r#"# Syathir Pingora Declarative Edge Gateway Configuration
# Semudah Caddyfile, Secepat Rust Pingora!

[gateway]
name = "syathir-gateway"
listen = "0.0.0.0:80"

[upstream]
target = "app:8000"
health_check_path = "/readyz"
health_check_interval_secs = 3

[tls]
enabled = false
cert_path = "/etc/pingora/certs/fullchain.pem"
key_path = "/etc/pingora/certs/privkey.pem"
"#,
    )?;

    fs::write(
        proxy_dir.join("pingora/src/main.rs"),
        r#"use async_trait::async_trait;
use pingora_core::server::Server;
use pingora_core::upstreams::peer::HttpPeer;
use pingora_core::Result;
use pingora_load_balancing::{health_check, selection::RoundRobin, LoadBalancer};
use pingora_proxy::{ProxyHttp, Session};
use std::env;
use std::sync::Arc;

pub struct SyathirLoadBalancer {
    pub lb: Arc<LoadBalancer<RoundRobin>>,
    pub upstream_addr: String,
}

#[async_trait]
impl ProxyHttp for SyathirLoadBalancer {
    type CTX = ();
    fn new_ctx(&self) -> Self::CTX {}

    async fn request_filter(&self, session: &mut Session, _ctx: &mut Self::CTX) -> Result<bool> {
        let path = session.req_header().uri.path();
        if let Some(token) = path.strip_prefix("/.well-known/acme-challenge/") {
            // Validate ACME token format to prevent path traversal (must be non-empty base64url characters)
            if !token.is_empty() && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                let challenge_file = format!("/var/www/acme-challenges/.well-known/acme-challenge/{token}");
                if let Ok(content) = std::fs::read(&challenge_file) {
                    if let Ok(mut header) = pingora_core::http::ResponseHeader::build(200, None) {
                        let _ = header.insert_header("Content-Type", "text/plain");
                        let _ = header.insert_header("Content-Length", content.len().to_string());
                        session.write_response_header(Box::new(header)).await?;
                        session.write_response_body(Some(content.into()), true).await?;
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        _ctx: &mut Self::CTX,
    ) -> Result<Box<HttpPeer>> {
        let upstream = self
            .lb
            .select(b"", 256)
            .ok_or_else(|| pingora_core::Error::new(pingora_core::ErrorType::HTTPStatus(503)))?;
        Ok(Box::new(HttpPeer::new(upstream, false, String::new())))
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut pingora_core::http::ResponseHeader,
        _ctx: &mut Self::CTX,
    ) -> Result<()> {
        upstream_response.insert_header("Server", "Syathir-Pingora-Gateway")?;
        Ok(())
    }
}

fn main() {
    env_logger::init();
    let upstream_addr = env::var("PINGORA_UPSTREAM").unwrap_or_else(|_| "app:8000".to_string());
    let listen_addr = env::var("PINGORA_LISTEN").unwrap_or_else(|_| "0.0.0.0:80".to_string());
    let health_path = env::var("PINGORA_HEALTH_PATH").unwrap_or_else(|_| "/readyz".to_string());
    let health_interval_secs: u64 = env::var("PINGORA_HEALTH_INTERVAL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);

    let mut server = Server::new(None).expect("Failed to initialize Pingora server");
    server.bootstrap();

    let mut upstreams = LoadBalancer::try_from_iter([upstream_addr.as_str()])
        .expect("Failed to initialize upstream cluster");
    let mut hc = health_check::HttpHealthCheck::new("app", false);
    if let Ok(uri) = health_path.parse::<http::Uri>() {
        hc.req.set_uri(uri);
    }
    upstreams.set_health_check(hc);
    upstreams.health_check_frequency = Some(std::time::Duration::from_secs(health_interval_secs));

    let background = health_check::health_check_service(upstreams);
    let lb = background.task();

    let mut proxy_service = pingora_proxy::http_proxy_service(
        &server.configuration,
        SyathirLoadBalancer {
            lb,
            upstream_addr,
        },
    );
    proxy_service.add_tcp(&listen_addr);

    server.add_service(proxy_service);
    server.add_service(background);
    server.run_forever();
}
"#,
    )?;

    fs::write(
        proxy_dir.join("pingora/Dockerfile"),
        r#"FROM rust:1.85-alpine AS builder
RUN apk add --no-cache musl-dev perl make cmake clang llvm-dev gcc g++
WORKDIR /build
COPY Cargo.toml ./
COPY src/ ./src/
RUN cargo build --release

FROM alpine:3.21
RUN apk add --no-cache ca-certificates libgcc
WORKDIR /app
COPY --from=builder /build/target/release/syathir-pingora-gateway /app/gateway
EXPOSE 80 443
CMD ["/app/gateway"]
"#,
    )?;

    let caddyfile_content = r#":80, :443 {
    # Modern Zstandard & Gzip compression
    encode zstd gzip

    # Offload static assets directly from disk
    root * /var/www/public
    file_server

    # Anti-downtime reverse proxy with active health check
    try_files {path} @backend
    @backend {
        reverse_proxy app:8000 {
            # Active probe checking Syathir /readyz
            health_uri /readyz
            health_interval 3s
            health_timeout 2s
            health_status 200
            fail_duration 5s
        }
    }
}
"#;
    fs::write(root.join("Caddyfile"), caddyfile_content)?;
    fs::write(proxy_dir.join("caddy/Caddyfile"), caddyfile_content)?;

    // Traefik configs
    fs::write(
        proxy_dir.join("traefik/traefik.yml"),
        r#"entryPoints:
  web:
    address: ":80"
  websecure:
    address: ":443"

providers:
  docker:
    exposedByDefault: false
    endpoint: "unix:///var/run/docker.sock"
"#,
    )?;

    // HAProxy configs
    fs::write(
        proxy_dir.join("haproxy/haproxy.cfg"),
        r#"global
    log stdout format raw local0
    maxconn 50000

defaults
    log     global
    mode    http
    timeout connect 5s
    timeout client  50s
    timeout server  50s

frontend http_front
    bind *:80
    default_backend syathir_backend

backend syathir_backend
    balance roundrobin
    option httpchk GET /readyz
    http-check expect status 200
    default-server check inter 3s fall 2 rise 2
    server app1 app:8000 check
"#,
    )?;

    // Nginx configs
    fs::write(
        proxy_dir.join("nginx/nginx.conf"),
        r#"events {
    worker_connections 10240;
}

http {
    include       /etc/nginx/mime.types;
    default_type  application/octet-stream;
    sendfile        on;
    gzip            on;

    upstream backend_app {
        server app:8000 max_fails=2 fail_timeout=3s;
    }

    server {
        listen 80;
        server_name localhost;

        location / {
            proxy_pass http://backend_app;
            proxy_http_version 1.1;
            proxy_set_header Upgrade $http_upgrade;
            proxy_set_header Connection "upgrade";
            proxy_set_header Host $host;
            proxy_set_header X-Real-IP $remote_addr;
            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
            proxy_set_header X-Forwarded-Proto $scheme;
        }

        location /public/ {
            alias /var/www/public/;
            expires 30d;
        }
    }
}
"#,
    )?;

    let compose_traefik = format!(
        r#"# Production Stack — Traefik Zero-Downtime Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2
      update_config:
        order: start-first
        failure_action: rollback
        delay: 5s
    labels:
      - "traefik.enable=true"
      - "traefik.http.routers.app.rule=PathPrefix(`/`)"
      - "traefik.http.routers.app.entrypoints=web"
      - "traefik.http.services.app.loadbalancer.server.port=8000"
      - "traefik.http.services.app.loadbalancer.healthcheck.path=/readyz"
      - "traefik.http.services.app.loadbalancer.healthcheck.interval=3s"

  traefik:
    image: traefik:v3.1
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - /var/run/docker.sock:/var/run/docker.sock:ro
      - ./deploy/proxies/traefik/traefik.yml:/etc/traefik/traefik.yml:ro
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
"#
    );

    let compose_haproxy = format!(
        r#"# Production Stack — HAProxy High-Performance Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2

  haproxy:
    image: haproxy:2.9-alpine
    restart: unless-stopped
    ports:
      - "80:80"
    volumes:
      - ./deploy/proxies/haproxy/haproxy.cfg:/usr/local/etc/haproxy/haproxy.cfg:ro
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
"#
    );

    let compose_nginx = format!(
        r#"# Production Stack — Nginx Battle-Tested Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2

  nginx:
    image: nginx:alpine
    restart: unless-stopped
    ports:
      - "80:80"
    volumes:
      - ./deploy/proxies/nginx/nginx.conf:/etc/nginx/nginx.conf:ro
      - ./public:/var/www/public:ro
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
"#
    );

    let compose_caddy = format!(
        r#"# Production Stack — Caddy Zero-Downtime Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2
      update_config:
        order: start-first
        failure_action: rollback
        delay: 5s

  caddy:
    image: caddy:2-alpine
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - ./public:/var/www/public:ro
      - caddy_data:/data
      - caddy_config:/config
    depends_on:
      - app

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
  caddy_data:
  caddy_config:
"#
    );

    let compose_pingora = format!(
        r#"# Production Stack — Cloudflare Pingora (100% Rust) Deployment
services:
  app:
    build:
      context: .
      dockerfile: Dockerfile
    restart: unless-stopped
    environment:
      - APP_ENV=production
      - DATABASE_URL=postgres://syathir:secret@db:5432/{crate_name}
    depends_on:
      db:
        condition: service_healthy
    deploy:
      replicas: 2
      update_config:
        order: start-first
        failure_action: rollback
        delay: 5s

  pingora:
    build:
      context: ./deploy/proxies/pingora
      dockerfile: Dockerfile
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
    environment:
      - PINGORA_UPSTREAM=app:8000
      - APP_DOMAIN=${{APP_DOMAIN:-localhost}}
      - PINGORA_HEALTH_PATH=/readyz
    volumes:
      - certs_data:/etc/pingora/certs:ro
      - acme_challenges:/var/www/acme-challenges:ro
    depends_on:
      - app

  # ACME Zero-Touch Webroot Companion: Otomatis meminta & memperbarui sertifikat Let's Encrypt
  acme:
    image: go-acme/lego:v4.19
    restart: unless-stopped
    entrypoint: /bin/sh
    command: >
      -c 'if [ -z "$$APP_DOMAIN" ] || [ "$$APP_DOMAIN" = "localhost" ]; then
            echo "[ACME] Mode lokal/HTTP aktif. Let'\''s Encrypt tidak dijalankan.";
            sleep infinity;
          else
            echo "[ACME] Mengambil sertifikat SSL via webroot untuk $$APP_DOMAIN...";
            lego --email="$$ACME_EMAIL" --domains="$$APP_DOMAIN" --http.webroot="/var/www/acme-challenges" --accept-tos run;
            while true; do
              sleep 86400;
              lego --email="$$ACME_EMAIL" --domains="$$APP_DOMAIN" --http.webroot="/var/www/acme-challenges" --accept-tos renew;
            done
          fi'
    environment:
      - APP_DOMAIN=${{APP_DOMAIN:-localhost}}
      - ACME_EMAIL=${{ACME_EMAIL:-admin@localhost}}
    volumes:
      - certs_data:/.lego/certificates
      - acme_challenges:/var/www/acme-challenges

  db:
    image: postgres:17-alpine
    restart: unless-stopped
    environment:
      POSTGRES_DB: {crate_name}
      POSTGRES_USER: syathir
      POSTGRES_PASSWORD: secret
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U syathir -d {crate_name}"]
      interval: 5s
      timeout: 3s
      retries: 5

volumes:
  pgdata:
  certs_data:
  acme_challenges:
"#
    );

    // Save standalone compose profiles in deploy/proxies/
    fs::write(proxy_dir.join("traefik/docker-compose.traefik.yml"), &compose_traefik)?;
    fs::write(proxy_dir.join("haproxy/docker-compose.haproxy.yml"), &compose_haproxy)?;
    fs::write(proxy_dir.join("nginx/docker-compose.nginx.yml"), &compose_nginx)?;
    fs::write(proxy_dir.join("caddy/docker-compose.caddy.yml"), &compose_caddy)?;
    fs::write(proxy_dir.join("pingora/docker-compose.pingora.yml"), &compose_pingora)?;

    let docker_compose_content = if proxy.eq_ignore_ascii_case("traefik") {
        compose_traefik
    } else if proxy.eq_ignore_ascii_case("haproxy") {
        compose_haproxy
    } else if proxy.eq_ignore_ascii_case("nginx") {
        compose_nginx
    } else if proxy.eq_ignore_ascii_case("pingora") {
        compose_pingora
    } else {
        compose_caddy
    };

    fs::write(root.join("docker-compose.yml"), docker_compose_content)?;

    fs::write(
        root.join("deploy/k8s/app.yaml"),
        format!(
            r#"# Kubernetes Zero-Downtime Rolling Update Architecture
apiVersion: apps/v1
kind: Deployment
metadata:
  name: {slug}-app
  labels:
    app: {slug}
spec:
  replicas: 2
  strategy:
    type: RollingUpdate
    rollingUpdate:
      maxSurge: 1
      maxUnavailable: 0
  selector:
    matchLabels:
      app: {slug}
  template:
    metadata:
      labels:
        app: {slug}
    spec:
      containers:
        - name: app
          image: {crate_name}:latest
          imagePullPolicy: IfNotPresent
          ports:
            - containerPort: 8000
          lifecycle:
            preStop:
              exec:
                command: ["/bin/sh", "-c", "sleep 5"]
          livenessProbe:
            httpGet:
              path: /healthz
              port: 8000
            initialDelaySeconds: 5
            periodSeconds: 10
          readinessProbe:
            httpGet:
              path: /readyz
              port: 8000
            initialDelaySeconds: 2
            periodSeconds: 3
          resources:
            requests:
              cpu: 50m
              memory: 32Mi
            limits:
              cpu: 500m
              memory: 128Mi
---
apiVersion: v1
kind: Service
metadata:
  name: {slug}-service
spec:
  selector:
    app: {slug}
  ports:
    - protocol: TCP
      port: 80
      targetPort: 8000
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: {slug}-ingress
spec:
  rules:
    - http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: {slug}-service
                port:
                  number: 80
"#
        ),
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
        " [✓] Created Syathir application `{}` at {}",
        slug,
        root.display()
    );
    println!(" [✓] Initialized `src/config.rs` with fail-fast typed configuration");
    println!(" [✓] Initialized `schema.syathir` with `@tenant` Fail-Closed RLS & `@timestamps`");
    println!(" [✓] Initialized Cloudflare Pingora Edge Gateway (100% Rust), Dockerfile, docker-compose.yml & Kubernetes manifests");
    println!(" [✓] Scaffolded modular architecture skeleton\n");
    println!("Next steps:");
    println!("  1. cd {}", slug);
    if is_api {
        println!("  2. syathir schema generate --modular  # Compile schema into wired domain modules & migrations");
    } else {
        println!("  2. syathir schema generate            # Compile schema into models, DTOs & migrations");
    }
    println!("  3. syathir migrate                    # Apply SQL migrations to DATABASE_URL");
    println!("  4. cargo run                          # Launch HTTP server");
    println!(
        "  5. syathir kiri up                    # Launch stack via Kiri (`kiri compose up -d`, or Docker fallback)\n"
    );
    Ok(())
}

