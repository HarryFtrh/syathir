# HTTP, Routing, Inertia, Views & Ops

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### 1. Routing, Route Groups & Auto-CRUD

```rust
use syathir::prelude::*;

pub fn routes() -> Router {
    RouteGroup::prefix("/api/v1")
        .get("/ping", || async { ok(json!({ "pong": true })) })
        .post("/checkout", checkout)
        .auto_crud::<Order>("/orders") // GET/POST /orders, GET/PUT/DELETE /orders/{id}
        .into_router()
}
```

Standard response helpers: `ok(data)`, `created(data)`, `no_content()`, `bad_request(msg)`, `unauthorized(msg)`, `forbidden(msg)`, `not_found(msg)`, `conflict(msg)`, `unprocessable(errors)`, `internal_error(msg)`.

### 2. Validation (`validation`, default)

```rust
use syathir::prelude::*;

#[derive(Deserialize, Validate)]
pub struct CreateProductReq {
    #[validate(length(min = 2, max = 120))]
    pub name: String,
    #[validate(custom(function = "validate_positive_f64"))]
    pub price: f64,
}

pub async fn store(ValidatedJson(req): ValidatedJson<CreateProductReq>) -> CreatedResult<Value> {
    created(json!({ "name": req.name, "price": req.price }))
}
```

Available extractors: `ValidatedJson<T>`, `ValidatedQuery<T>`, `ValidatedForm<T>`, `ValidatedPath<T>`, `PathId`.

### 3. Modular Monolith (`module`, default)

Group routes, contracts, and domain logic per module:

```rust
use syathir::prelude::*;

pub struct BillingModule;

impl Module for BillingModule {
    fn name(&self) -> &'static str { "billing" }
    fn routes(&self) -> Router {
        Router::new().route("/billing/invoices", get(list_invoices))
    }
}

// In main.rs:
let app = syathir::boot().await?.module(&BillingModule);
```

### 4. Inertia Fullstack (`inertia`, opt-in; SSR: `ssr`)

Render Vue 3, Svelte 5, or React 18 pages directly from Rust handlers with typed props:

```rust
use syathir::prelude::*;

pub async fn dashboard(inertia: Inertia, user: AuthUser) -> impl IntoResponse {
    inertia.render("Dashboard", json!({
        "user": { "id": user.id, "email": user.email },
        "stats": { "orders": 42 }
    }))
}
```

- **Shared props**: attach `InertiaSharedProps` middleware (e.g. `auth.user`, `auth.permissions`, `flash`).
- **CSRF**: Syathir uses RFC 6648 header `csrf-token` + cookie `_syathir_csrf`. Generated Vue/Svelte/React scaffolds automatically wire a `router.on('before', ...)` interceptor to attach `csrf-token` on mutating requests.
- **SSR** (`features = ["ssr"]`): configure `INERTIA_SSR_URL=http://127.0.0.1:13714`.

### 5. Server-Side HTML Templates (included in `inertia`, opt-in)

```rust
use syathir::prelude::*;

pub async fn invoice_html() -> ApiResult<Html<String>> {
    view("invoices/show.html", &json!({ "number": "INV-001" })).map_err(Into::into)
}
```

### 6. Single-Binary Embedded Assets (`EmbeddedAssets`)

Bundle compiled Vite/static assets directly into your Rust binary with automatic MIME detection, SHA-256 `ETag`, `304 Not Modified`, and `immutable` caching for hashed `assets/*`:

```rust
use syathir::{embed_assets, EmbeddedAssets};

let assets: EmbeddedAssets = embed_assets!(
    "favicon.svg" => "../public/favicon.svg",
    "assets/app.js" => "../public/build/assets/app.js",
);

let app = syathir::boot().await?.nest("/static", assets.into_router());
```

### 7. Security & HTTP Utilities (Built-in)

| Utility | Purpose |
|---|---|
| `CsrfProtection` / `CsrfConfig` | Double-submit cookie CSRF guard (`_syathir_csrf` / `csrf-token`) |
| `UrlSigner` / `signed_middleware` | HMAC-signed expiring URLs |
| `WebhookVerifier` / `verify_standard_webhook_middleware` | Standard Webhooks signature & replay guard (`WebhookReplayGuard`) |
| `IdempotencyStore` | Idempotency-Key deduplication for mutating APIs |
| `CsvBuilder` / `XlsxBuilder` / `csv_response` / `xlsx_response` | Streaming CSV & Excel exports |
| `OpenApiBuilder` / `render_swagger_html` / `render_scalar_html` | OpenAPI 3.1 + Swagger / Scalar UI |
| `WebSocketHub` / `BroadcastHub` / `PresenceTracker` | Realtime WebSocket rooms, presence, and SSE (`LastEventId`) |
| `TenantContext` / `SubdomainTenancyConfig` | Multi-tenant & branch/organization scoping |
| `api_version_middleware` | Header/path API versioning |
| `robots_txt_router` / `sitemap_xml_router` | SEO `robots.txt` & `sitemap.xml` |

### 8. Resilient HTTP Client (`features = ["http-client"]`)

```rust
use syathir::{HttpClient, CircuitBreaker};

let client = HttpClient::new();
let resp = client.get("https://api.example.com/status").send().await?;
```

Includes `CircuitBreaker` (`CircuitState`) and `HttpFake` for deterministic unit tests.

### 9. Runtime Ops / Actuator Dashboard (`ops_router`)

Built-in lightweight operational dashboard with zero external dependencies and automatic secret redaction (`*SECRET*`, `*PASSWORD*`, `*TOKEN*`, `*KEY*`, `DATABASE_URL`, `REDIS_URL`):

```rust
use syathir::{ops_router, OpsConfig};

let ops = ops_router(
    OpsConfig::new() // reads OPS_TOKEN from env; mandatory in APP_ENV=production
        .with_routes(vec!["GET /api/v1/orders".into()])
);

let app = syathir::boot().await?.nest("/_ops", ops);
```

Endpoints exposed under `/_ops`:
- `GET /_ops/ui` — Built-in HTML dashboard
- `GET /_ops/info` — Framework version, env, PID, OS/arch, uptime
- `GET /_ops/health` — Live `HealthCheckRegistry` report (`200` / `503`)
- `GET /_ops/routes` — Registered routes summary
- `GET /_ops/env` — Relevant `APP_*`/`DB_*`/`CACHE_*` env vars with secrets masked as `***REDACTED***`

### 10. Embedded Protected Ops Dashboard (`ops_dashboard_router`)

Lightweight operational dashboard backed by `OpsDashboardProvider` with constant-time SHA-256 Bearer authentication and `Cache-Control: no-store`:

```rust
use std::sync::Arc;
use syathir::{ops_dashboard_router, OpsDashboardConfig};

let ui = ops_dashboard_router(
    OpsDashboardConfig::new(std::env::var("OPS_TOKEN")?).with_title("ERP Ops"),
    Arc::new(my_provider),
);
let app = syathir::boot().await?.nest("/_ops/dashboard", ui);
// GET /_ops/dashboard | GET /_ops/dashboard/snapshot | POST /_ops/dashboard/dlq/retry
```

### 11. Opt-In GraphQL (`features = ["graphql"]`) & gRPC (`features = ["grpc"]`)

Opt-in transports (excluded from `default` so REST/Inertia builds stay lean):

```rust
// GraphQL (fail-closed: max_depth=10, max_complexity=200, introspection=false, playground=false)
use syathir::{apply_graphql_limits, graphql_router, GraphQlConfig};
let cfg = GraphQlConfig::new().max_depth(10).max_complexity(200);
let schema = apply_graphql_limits(Schema::build(QueryRoot, EmptyMutation, EmptySubscription), &cfg).finish();
let app = syathir::boot().await?.nest("/graphql", graphql_router(schema, cfg));

// gRPC (tonic 0.13 + HTTP/2 keepalive + graceful BackgroundTasks drain)
use syathir::{extract_grpc_scopes, extract_grpc_traceparent, serve_grpc_with_tasks, GrpcServerConfig};
let grpc = GrpcServerConfig::new().server_builder().add_service(my_grpc_svc);
serve_grpc_with_tasks(grpc, "0.0.0.0:50051".parse()?, app_state.tasks.clone(), Duration::from_secs(15)).await?;
```

---

## Bahasa Indonesia

### 1. Routing, Route Group & Auto-CRUD

```rust
use syathir::prelude::*;

pub fn routes() -> Router {
    RouteGroup::prefix("/api/v1")
        .get("/ping", || async { ok(json!({ "pong": true })) })
        .post("/checkout", checkout)
        .auto_crud::<Order>("/orders") // otomatis GET/POST /orders & GET/PUT/DELETE /orders/{id}
        .into_router()
}
```

Helper response bawaan: `ok(data)`, `created(data)`, `no_content()`, `bad_request(msg)`, `unauthorized(msg)`, `forbidden(msg)`, `not_found(msg)`, `conflict(msg)`, `unprocessable(errors)`, `internal_error(msg)`.

### 2. Validasi Input (`validation`, default)

```rust
use syathir::prelude::*;

#[derive(Deserialize, Validate)]
pub struct CreateProductReq {
    #[validate(length(min = 2, max = 120))]
    pub name: String,
    #[validate(custom(function = "validate_positive_f64"))]
    pub price: f64,
}

pub async fn store(ValidatedJson(req): ValidatedJson<CreateProductReq>) -> CreatedResult<Value> {
    created(json!({ "name": req.name, "price": req.price }))
}
```

Extractor tersedia: `ValidatedJson<T>`, `ValidatedQuery<T>`, `ValidatedForm<T>`, `ValidatedPath<T>`, `PathId`.

### 3. Modular Monolith (`module`, default)

Kelompokkan route, contract, dan logic per domain modul:

```rust
use syathir::prelude::*;

pub struct BillingModule;

impl Module for BillingModule {
    fn name(&self) -> &'static str { "billing" }
    fn routes(&self) -> Router {
        Router::new().route("/billing/invoices", get(list_invoices))
    }
}

// Di main.rs:
let app = syathir::boot().await?.module(&BillingModule);
```

### 4. Inertia Fullstack (`inertia`, opt-in; SSR: `ssr`)

Render halaman Vue 3, Svelte 5, atau React 18 langsung dari handler Rust dengan props bertipe:

```rust
use syathir::prelude::*;

pub async fn dashboard(inertia: Inertia, user: AuthUser) -> impl IntoResponse {
    inertia.render("Dashboard", json!({
        "user": { "id": user.id, "email": user.email },
        "stats": { "orders": 42 }
    }))
}
```

- **Shared props**: pasang middleware `InertiaSharedProps` (misal `auth.user`, `auth.permissions`, `flash`).
- **CSRF**: Syathir memakai header standar RFC 6648 `csrf-token` + cookie `_syathir_csrf`. Scaffold Vue/Svelte/React sudah otomatis memasang interceptor `router.on('before', ...)` agar token selalu ikut di request POST/PUT/PATCH/DELETE.
- **SSR** (`features = ["ssr"]`): set `INERTIA_SSR_URL=http://127.0.0.1:13714`.

### 5. Template HTML Server-Side (termasuk dalam `inertia`, opt-in)

```rust
use syathir::prelude::*;

pub async fn invoice_html() -> ApiResult<Html<String>> {
    view("invoices/show.html", &json!({ "number": "INV-001" })).map_err(Into::into)
}
```

### 6. Single-Binary Embedded Assets (`EmbeddedAssets`)

Tanam aset statis/hasil build Vite langsung ke dalam satu binary Rust — lengkap dengan deteksi MIME, SHA-256 `ETag`, `304 Not Modified`, dan cache `immutable` untuk file di `assets/*`:

```rust
use syathir::{embed_assets, EmbeddedAssets};

let assets: EmbeddedAssets = embed_assets!(
    "favicon.svg" => "../public/favicon.svg",
    "assets/app.js" => "../public/build/assets/app.js",
);

let app = syathir::boot().await?.nest("/static", assets.into_router());
```

### 7. Utilitas HTTP & Keamanan Bawaan

| Utilitas | Fungsi |
|---|---|
| `CsrfProtection` / `CsrfConfig` | Proteksi CSRF double-submit cookie (`_syathir_csrf` / `csrf-token`) |
| `UrlSigner` / `signed_middleware` | URL bertanda tangan HMAC dengan masa berlaku |
| `WebhookVerifier` / `verify_standard_webhook_middleware` | Verifikasi signature Standard Webhooks + anti-replay (`WebhookReplayGuard`) |
| `IdempotencyStore` | Deduplikasi request mutasi pakai header `Idempotency-Key` |
| `CsvBuilder` / `XlsxBuilder` / `csv_response` / `xlsx_response` | Export CSV & Excel langsung dari handler |
| `OpenApiBuilder` / `render_swagger_html` / `render_scalar_html` | OpenAPI 3.1 + dokumentasi UI Swagger / Scalar |
| `WebSocketHub` / `BroadcastHub` / `PresenceTracker` | WebSocket room, presence, dan SSE (`LastEventId`) |
| `TenantContext` / `SubdomainTenancyConfig` | Scoping multi-tenant / cabang / organisasi |
| `api_version_middleware` | Versioning API via header atau path |
| `robots_txt_router` / `sitemap_xml_router` | Generator `robots.txt` & `sitemap.xml` |

### 8. HTTP Client (`features = ["http-client"]`)

```rust
use syathir::{HttpClient, CircuitBreaker};

let client = HttpClient::new();
let resp = client.get("https://api.example.com/status").send().await?;
```

Dilengkapi `CircuitBreaker` dan `HttpFake` untuk unit test tanpa akses jaringan.

### 9. Runtime Ops / Actuator Dashboard (`ops_router`)

Dashboard operasional bawaan tanpa dependensi tambahan, dengan sensor otomatis untuk semua env sensitif (`*SECRET*`, `*PASSWORD*`, `*TOKEN*`, `*KEY*`, `DATABASE_URL`, `REDIS_URL`):

```rust
use syathir::{ops_router, OpsConfig};

let ops = ops_router(
    OpsConfig::new() // baca OPS_TOKEN dari env; wajib di APP_ENV=production
        .with_routes(vec!["GET /api/v1/orders".into()])
);

let app = syathir::boot().await?.nest("/_ops", ops);
```

### 10. Embedded Protected Ops Dashboard (`ops_dashboard_router`)

Endpoint operasional ringan berbasis `OpsDashboardProvider` dengan autentikasi Bearer constant-time SHA-256 dan header `Cache-Control: no-store`:

```rust
use std::sync::Arc;
use syathir::{ops_dashboard_router, OpsDashboardConfig};

let ui = ops_dashboard_router(
    OpsDashboardConfig::new(std::env::var("OPS_TOKEN")?).with_title("ERP Ops"),
    Arc::new(my_provider),
);
let app = syathir::boot().await?.nest("/_ops/dashboard", ui);
// GET /_ops/dashboard | GET /_ops/dashboard/snapshot | POST /_ops/dashboard/dlq/retry
```

### 11. Opt-In GraphQL (`features = ["graphql"]`) & gRPC (`features = ["grpc"]`)

Aktifkan hanya jika dibutuhkan (tidak masuk `default` agar build REST/Inertia tetap ramping):

```rust
// GraphQL (fail-closed: max_depth=10, max_complexity=200, introspection=false, playground=false)
use syathir::{apply_graphql_limits, graphql_router, GraphQlConfig};
let cfg = GraphQlConfig::new().max_depth(10).max_complexity(200);
let schema = apply_graphql_limits(Schema::build(QueryRoot, EmptyMutation, EmptySubscription), &cfg).finish();
let app = syathir::boot().await?.nest("/graphql", graphql_router(schema, cfg));

// gRPC (tonic 0.13 + HTTP/2 keepalive + graceful BackgroundTasks drain)
use syathir::{extract_grpc_scopes, extract_grpc_traceparent, serve_grpc_with_tasks, GrpcServerConfig};
let grpc = GrpcServerConfig::new().server_builder().add_service(my_grpc_svc);
serve_grpc_with_tasks(grpc, "0.0.0.0:50051".parse()?, app_state.tasks.clone(), Duration::from_secs(15)).await?;
```

Endpoint yang tersedia di `/_ops`:
- `GET /_ops/ui` — Dashboard HTML bawaan
- `GET /_ops/info` — Versi framework, env, PID, OS/arch, uptime
- `GET /_ops/health` — Laporan `HealthCheckRegistry` (`200` / `503`)
- `GET /_ops/routes` — Ringkasan route terdaftar
- `GET /_ops/env` — Variabel `APP_*`/`DB_*`/`CACHE_*` dengan nilai rahasia otomatis disensor jadi `***REDACTED***`

### 12. Integrasi SPA / Axios / `fetch` / `vexaClient` (Mode `--api` & `--frontend vexa-*`)

Untuk frontend SPA terpisah (atau monorepo `--frontend vexa-vue|vexa-svelte`), backend Syathir melayani REST API JSON standar (`/api/v1/*`) dengan CORS & CSRF RFC 6648 (`_syathir_csrf` + `csrf-token`):

```ts
import axios from 'axios';

export const api = axios.create({
  baseURL: import.meta.env.VITE_API_URL ?? 'http://127.0.0.1:8000',
  withCredentials: true,
  xsrfCookieName: '_syathir_csrf',
  xsrfHeaderName: 'csrf-token',
});
```

Pastikan origin frontend (mis. `http://localhost:5173`) terdaftar di `CORS_ALLOWED_ORIGINS` pada `.env` Syathir.
