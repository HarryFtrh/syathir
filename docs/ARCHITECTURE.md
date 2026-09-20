# Syathir Architecture Guide

Syathir is an opinionated modular web framework for Rust designed specifically for production-grade systems following the **Modular Monolith First** architecture. Syathir enforces clear domain boundaries (*bounded contexts*), strict transactional consistency, and optional kernel-level multi-tenant isolation, while providing an evolutionary path towards distributed services when organizational or infrastructure scale demands it.

---

## 1. Architectural Paradigms

### A. Spaghetti Monolith (Anti-Pattern)
Monolithic structures without defined domain boundaries: modules query each other's internal tables directly, domain logic leaks into HTTP handlers, and refactoring carries wide regression risks across the codebase.

### B. Modular Monolith (Syathir Core Foundation)
A single deployment unit, single binary process, and single consolidated database, with explicit in-process domain boundaries:

```text
                    Syathir Application (Process)
                                  │
       ┌──────────────────────────┼──────────────────────────┐
       ▼                          ▼                          ▼
  Auth Module                Billing Module             Catalog Module
(Bounded Context)          (Bounded Context)          (Bounded Context)
       │                          │                          │
       └──────────────────────────┼──────────────────────────┘
                                  ▼
                        PostgreSQL 17 Database
```

- **Cross-Module Communication**: Direct in-memory function invocation via public `api.rs` or in-process event bus (`EventBus`). Latency is sub-microsecond ($< 1\ \mu\text{s}$) with zero network overhead.
- **Data Consistency**: Full ACID transactions (`BEGIN ... COMMIT`) spanning domain modules without distributed transaction complexity or dual-write anomalies.
- **Infrastructure Efficiency**: Single self-contained binary, minimal memory footprint (~20–50 MB RAM), and a unified database connection pool.

### C. Microservices (Targeted Extraction Path)
Each domain is deployed as an independent binary with isolated databases and dedicated delivery pipelines:

```text
                           API Gateway / Ingress
                                     │
         ┌───────────────────────────┼───────────────────────────┐
         ▼                           ▼                           ▼
    Auth Service               Billing Service             Catalog Service
  (Syathir Binary)            (Syathir Binary)            (Syathir Binary)
         │                           │                           │
      Auth DB                     Billing DB                  Catalog DB
```

- **Communication**: Network hops via HTTP/REST or gRPC; asynchronous event brokers for decoupled workflows.
- **Trade-offs**: Network latency ($5\text{--}20\text{ ms}$), partial failure modes (*network partitions*), container orchestration overhead, and eventual consistency patterns (Sagas).

---

## 2. Architecture Comparison Matrix

| Aspect | Modular Monolith (Syathir) | Microservices |
|---|---|---|
| **Deployment Units** | 1 standalone binary | Multiple services & repositories |
| **Cross-Domain Communication** | In-process call / In-memory EventBus | HTTP / gRPC / Remote Event Broker |
| **Communication Latency** | **$< 1\ \mu\text{s}$ (In-memory zero-cost)** | $5\text{--}20\text{ ms}$ (Network hop + serialization) |
| **Transactional Integrity** | **ACID Transactions (Database Engine)** | Eventual Consistency / Sagas |
| **Debugging & Observability** | Single stack trace & unified Tokio spans | Distributed tracing (OpenTelemetry) |
| **Multi-Tenancy Support** | **Opt-in via `@tenant` PostgreSQL RLS** | Database-per-service / Manual scoping |
| **Infrastructure Overhead** | Minimal & centralized (~30MB image) | High (Multi-container & node clusters) |
| **Recommended Lifecycle** | **Default from day 1 to high scale** | When organizational team boundaries require release autonomy |

---

## 3. Syathir Design Primitives

Syathir provides built-in abstractions to maintain architectural integrity:

### 1. Bounded Context (`syathir_module::Module`)
Each domain implements the `Module` trait with a structured lifecycle:

```rust
use syathir::module::Module;
use syathir::prelude::*;

pub struct BillingModule;

impl Module for BillingModule {
    fn name(&self) -> &'static str { "billing" }
    fn prefix(&self) -> &'static str { "/billing" }
    fn routes(&self) -> Router { routes::router() }

    fn register(&self, app: &mut App) {
        // Register dependency injection & service container entries
    }

    fn boot(&self, app: &App) {
        // Post-boot hooks, event listeners, background schedule registrations
    }
}
```

### 2. Strict Cross-Module Boundaries
To prevent coupling between domain modules:
- **FORBIDDEN**: Importing internal models or private implementations of other modules (`use crate::modules::catalog::models::*`).
- **REQUIRED**: Cross-module communication occurs **only** through the public contract `crate::modules::<name>::api`:
  ```rust
  // Access through catalog module public API contract
  use crate::modules::catalog::api as catalog_api;

  let product = catalog_api::get_product(&db, product_id).await?;
  ```

### 3. Event-Driven Architecture (`syathir_core::events::EventBus`)
Modules can publish domain events without direct dependencies on consumers:
```rust
// Billing module publishes domain event
event_bus.publish(InvoicePaid { invoice_id: 101, tenant_id: 1, amount: 250.0 });

// Other modules handle event independently with zero bidirectional coupling
```

### 4. Optional Multi-Tenancy (Opt-In via `@tenant`)
By default, Syathir operates as a standard single-tenant web application. For SaaS applications requiring tenant isolation within a shared database, the framework provides hardware-level isolation via the `@tenant` directive:
```sql
ALTER TABLE invoices ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoices FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation_policy ON invoices
    USING (tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint);
```
This is fully opt-in and triggered only when models are annotated with `@tenant` and requests extract `TenantContext`.

---

## 4. Evolutionary Path: Monolith $\rightarrow$ Microservice (`syathir split`)

When a specific module requires independent horizontal scaling or resource isolation, it can be extracted without rewriting business logic:

```bash
syathir split module billing
```

Extraction workflow:
1. The module directory is copied into `services/<name>` as a standalone crate with its own server binary.
2. The public contract in `api.rs` is backed by an RPC/HTTP client facade.
3. Other monolith modules continue calling the same interface functions with zero business logic disruption.

---

## 5. Core Architectural Tenets

- **Type-Safety & Zero-Cost Abstraction**: Eradicate runtime overhead and state bugs at compile time.
- **Strict Bounded Contexts**: Prevent spaghetti architecture without paying premature distributed system penalties.
- **Native Fullstack DX**: Seamless Inertia.js protocol integration without glue code.
- **Architectural Flexibility**: Move with monolithic speed without being locked out of future service extraction.
