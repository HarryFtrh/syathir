# Gap map — yang jarang / tidak ada di framework Rust

Syathir builds **DX layers that are often missing or DIY** in the Rust web ecosystem, then ships them as one kit — not a clone of another framework.

| Layer | Axum | Loco | Actix/Rocket | Gotcha / lain | **Syathir** |
|-------|------|------|--------------|---------------|-------------|
| HTTP core | ✓ | ✓ | ✓ | ✓ | pakai Axum |
| **FormRequest** | DIY | validate only | DIY | DIY | **✓** |
| **Gate / Policy** | DIY | beda model | DIY | DIY | **✓** |
| **API Resource** | DIY | lemah | DIY | — | **✓** |
| **Pipeline** | — | — | — | — | **✓** |
| **Storage::disk** | DIY | terbatas | DIY | terpisah | **✓** |
| **Signed URL** | DIY | — | DIY | — | **✓** |
| **TestClient** `acting_as` / assert JSON | DIY | partial | DIY | partial | **✓** |
| **Scheduler** + CLI | DIY | partial | DIY | partial | **✓** |
| **Factory / Seeder** | DIY | partial | DIY | — | **✓** |
| **SeaORM + SQL migrator** | DIY | code mig | DIY | sea-orm-migration | **✓** |
| **Mail / Notification** | DIY | mail | DIY | — | **✓** |
| **Modular monolith** + `split module` | DIY | — | DIY | — | **✓** |
| **Bearer auth** + `AuthUser` / serve+seed CLI | DIY | ✓ | DIY | — | **✓** |
| **MemoryQueue** / Job + `enqueue` | DIY | ✓ | DIY | DIY | **✓** (Redis later) |
| **EventBus** | DIY | partial | DIY | DIY | **✓** (in-process) |

## Urutan

1. FormRequest + Gate/Policy ✓
2. Resource + Pipeline + Storage + Signed URL ✓
3. Testing + Scheduler + Factory/Seeder ✓
4. SeaORM + real migrations ✓
5. Mail / Notification ✓
6. Modular monolith (`add module` / `split module`) ✓
7. Bearer auth + real serve/seed CLI ✓
8. Queue — **MemoryQueue** + schedule `enqueue` ✓
9. Event bus — **EventBus** (process-local) ✓

Arsitektur: [MODULAR_MONOLITH.md](MODULAR_MONOLITH.md)
