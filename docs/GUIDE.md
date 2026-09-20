# Syathir guide — one happy path

How the framework is meant to be used. Keep it boring.

## 30-second app

```bash
cargo run -p syathir-cli -- new myapp
cd myapp && cargo run
# POST /auth/login   {"email":"dev@localhost","password":"password"}
# GET  /auth/me      Authorization: Bearer …
# POST /auth/logout  Authorization: Bearer …
```

`with_auth(auth)` mounts **`/auth/login`**, **`/auth/me`**, and **`/auth/logout`**.

Tokens are opaque strings. Default `MemoryTokenStore` keeps only a **subject** (user id) in-process — fine for one node. For multiple instances, implement `TokenStore` and pass it with `Auth::with_store`.

## Add a module

```bash
syathir add module orders
# wires `.module(&modules::orders::OrdersModule)` into src/main.rs when possible
```

Each module can implement lifecycle hooks:

```rust
impl Module for OrdersModule {
    fn name(&self) -> &'static str { "orders" }
    fn prefix(&self) -> &'static str { "/orders" }
    fn routes(&self) -> Router { routes::router() }

    fn register(&self, app: &mut App) {
        // provide services / extra routes before mount
        let _ = app;
    }

    fn boot(&self, app: &App) {
        // after routes mounted — read app.services(), schedule jobs, …
        let _ = app;
    }
}
```

## What the framework does

| You write | Framework provides |
|-----------|-------------------|
| `Auth::memory_user(...)` or your `UserProvider` | tokens, `AuthUser` extractor |
| `Auth::with_store(users, tokens)` | swap `TokenStore` (memory → Redis/DB) |
| `.with_auth(auth)` | bearer middleware + auth routes |
| `.layer(...)` / `.with_request_log()` | Tower / request logging middleware |
| `.module(&OrdersModule)` | `register` → routes → `boot` |
| `MemoryQueue` + `Job` | in-process job queue (`queue.drain`) |
| `enqueue(queue, \|\| Job)` | schedule fires → push to queue |
| `EventBus` | in-process typed listeners |
| `app.services()` / `.provide(T)` | typed service registry + HTTP extension |
| `.with_extension(state)` | share `Db` / app state |
| SQL in `migrations/` | `boot_sqlite(root)` connect + migrate |
| `HttpResult<_>` in handlers | uniform JSON errors |

## Typical `main`

```rust
use syathir::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    let auth = Auth::memory_user("dev@localhost", "Dev", "password");

    App::new()
        .route("/", get(home))
        .module(&modules::orders::OrdersModule)
        .with_request_log()
        .with_auth(auth)
        .serve()
        .await
}
```

With a database:

```rust
let db = boot_sqlite(env!("CARGO_MANIFEST_DIR")).await?;
App::new()
    .with_extension(db)
    .with_auth(auth)
    .serve()
    .await
```

## Reference app

```bash
cargo run -p syathir-shop
cargo test -p syathir-shop
```

users · orders · payments · SQLite — login → order → pay → logout. See `examples/shop`.

## Schedule → queue

```rust
use std::sync::Arc;
use std::time::Duration;
use syathir::prelude::*;
use syathir::queue::MemoryQueue;
use syathir::schedule::{job, Schedule, Task};

let q = Arc::new(MemoryQueue::new());
let schedule = Schedule::new().task(Task::every(
    "digest",
    Duration::from_secs(3600),
    enqueue(q.clone(), || DigestEmail),
));
schedule.run_due().await?;
q.drain(32).await?;
```

## Events

```rust
let bus = EventBus::new();
bus.listen(|e: Arc<OrderPaid>| async move {
    tracing::info!(order = e.id, "paid");
    Ok(())
}).await;
bus.dispatch(OrderPaid { id: 1 }).await?;
// optional: app.services().set(bus);
```

## Rules

1. Cross-module: only `crate::modules::<name>::api`.
2. Prefer `shop` / your app over new framework crates.
3. Full index: [README.md](README.md)

Also: [CONVENTIONS](CONVENTIONS.md) · [MODULAR_MONOLITH](MODULAR_MONOLITH.md) · [DATABASE](DATABASE.md)
