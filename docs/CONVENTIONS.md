# Syathir conventions

Opinionated app kit for teams who want clear conventions on **Axum**.
Not trying to win framework wars — just a clear kit.

Default architecture: **modular monolith** — one deploy, strict modules,
split to a service only when scale demands it.
See [MODULAR_MONOLITH.md](MODULAR_MONOLITH.md).

## Diff vs typical Rust stacks

Syathir fills gaps — full map: [GAPS.md](GAPS.md).

| Typical Rust | Syathir |
|--------------|---------|
| Validate extractor only | **FormRequest** + authorize |
| Raw `Serialize` | **API Resource** + `when` |
| Ad-hoc middleware chains | **Pipeline** |
| Manual `std::fs` / S3 SDK | **Storage::disk** |
| DIY HMAC links | **Signed URL** |
| Flat `src/` forever | **Modules** + later `split` |

## App layout (`syathir new`)

```
src/
  main.rs
  modules/           # bounded contexts (users, orders, payments)
    <name>/
      mod.rs         # Module impl
      api.rs         # ONLY cross-module surface
      domain.rs      # pub(crate) internals
      routes.rs
  http/
    controllers/
    requests/
    middleware/
  models/
  policies/
  jobs/
services/            # scaffolds from `syathir split module`
migrations/
.env
```

## Modules

```rust
App::new()
    .module(&modules::users::UsersModule)
    .module(&modules::payments::PaymentsModule)
    .serve()
    .await?;
```

- Other modules: `use crate::modules::payments::api;`
- Never import `domain` / `routes` across modules
- Later: `syathir split module payments` → `services/payments/`

## Form request

```rust
#[derive(Deserialize, Validate)]
struct StorePost { #[validate(length(min = 1))] title: String }

#[async_trait]
impl FormRequest for StorePost {
    async fn authorize(&self) -> bool { true }
}

async fn store(FormReq(req): FormReq<StorePost>) { /* ... */ }
```

- `authorize` → `false` ⇒ **403**
- validate fail ⇒ **422** `{ success, message, errors: { field: [...] } }`

## CLI

```bash
syathir new blog
syathir add module payments
syathir add module users
syathir add controller Post
syathir migrate
syathir split module payments   # when scale demands it
```

## Focus

CLI DX · clear folders · modular monolith · docs — not feature parity with every framework under the sun.