# `inventory_app` — CLI-Generated Syathir Modular Monolith Example

This example application was scaffolded **100% through the `syathir` CLI** (`syathir new` + `syathir schema generate`) to demonstrate the real end-to-end developer workflow:

```bash
# 1. Scaffold headless modular-monolith API app
syathir new inventory_app --api

# 2. Define models & tenant scope in schema.syathir, then generate migrations + bounded modules
cd inventory_app
syathir schema generate --dialect sqlite --api --modular

# 3. Run static architecture, schema, SQL drift, and validator extractor checks
syathir check

# 4. Run tests (including RBAC + ScopedDb multi-tenant isolation on CLI-generated CRUD modules)
cargo test

# 5. Extract any module into a standalone gRPC service when needed
syathir split module inventory_item --grpc
```

## Run From the Workspace Root

```bash
cargo test -p inventory_app
cargo run -p syathir-cli --bin syathir -- check --path examples/inventory_app
```
