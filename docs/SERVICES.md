# Services, Drivers, Jobs, Search, Storage & Telemetry

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

All core services below (cache, limiter, queue, schedule, event, mail, notify, storage, search, feature flags, audit sink) are included in the default `services` feature (alongside `http-client` and `telemetry`). External drivers (`redis`, `s3`, `smtp`, `meilisearch`, `opensearch`, `elasticsearch`, `otlp`) are opt-in Cargo features on `syathir`. Each section shows the exact **Cargo feature flag**, **env vars**, and **how to use it**.

### 1. Cache (`services` [default], `redis` [opt-in])

- **Drivers**: `MemoryDriver` (default), `DatabaseCacheDriver` (`_syathir_cache`), `RedisDriver`.
- **Env**: `CACHE_DRIVER=memory|database|redis`, `REDIS_URL=redis://127.0.0.1:6379`.

```rust
use std::time::Duration;
use syathir::prelude::*;

pub async fn get_stats(Extension(cache): Extension<Cache>) -> ApiResult<serde_json::Value> {
    let val: serde_json::Value = cache
        .remember("dashboard:stats", Duration::from_secs(60), || async {
            Ok(json!({ "orders": 120 }))
        })
        .await?;
    ok(val)
}
```

Also includes `TaggedCache`, `SingleFlight` (stampede protection), `swr_cache_control_middleware`, and `CacheFake` for tests.

### 2. Rate Limiter (`services` [default], `redis` [opt-in])

- **Drivers**: `MemoryLimiter` (default), `DatabaseLimiter`, `RedisLimiter`.
- **Middleware**: `rate_limit_middleware` & `tiered_rate_limit_middleware` (`TieredLimiter`, `RateLimitTier`).

```rust
use syathir::prelude::*;

let app = syathir::boot().await?.with_limiter(Limiter::per_minute(100));
```

### 3. Background Queue, Worker & Durable Workflows (`services` [default], `redis` [opt-in])

- **Drivers**: `MemoryQueue`, `DatabaseQueue` (`_syathir_jobs` / `_syathir_jobs_failed`), `RedisQueue`.
- **Env**: `QUEUE_DRIVER=database|redis|memory`.

```rust
use syathir::prelude::*;

#[derive(Serialize, Deserialize)]
pub struct SendInvoiceJob {
    pub invoice_id: i64,
}

#[syathir::job]
impl SendInvoiceJob {
    pub async fn handle(&self) -> syathir::Result<()> {
        tracing::info!(invoice_id = self.invoice_id, "Sending invoice");
        Ok(())
    }
}

// Dispatch:
SendInvoiceJob { invoice_id: 42 }.dispatch_to(&queue).await?;
```

Run worker via CLI:
```bash
syathir queue work --queue default --concurrency 4
syathir queue stats
syathir queue failed
syathir queue retry <job_id>
```

Also includes `JobBatch`, `JobChain`, `WithoutOverlapping`, `ThrottlesExceptions`, `encrypt_payload`, `WorkerSupervisor`, `app.with_queue_dashboard("/_queue", ...)`, and durable `WorkflowRunner` (`DatabaseWorkflowStore` / `MemoryWorkflowStore`).

### 4. Scheduler (`services` [default], `redis` [opt-in])

- **Drivers**: `InMemoryScheduleStore`, `DatabaseScheduleStore`, `DatabaseScheduleLockDriver`, `RedisScheduleLockDriver`.
- **CLI**: `syathir schedule list`, `syathir schedule work`, `syathir schedule run`, `syathir schedule history`, `syathir schedule failed`, `syathir schedule retry <id>`, `syathir schedule prune --days 30`.

```rust
use syathir::prelude::*;

let schedule = Schedule::new().task(Task::cron(
    "cleanup-tokens",
    "0 0 3 * * *",
    job(|| async { Ok(()) }),
));
```

### 5. Event Bus & Transactional Outbox (`services` [default])

- **Types**: `EventBus`, `Event`, `Listener`, `ShouldQueue`, `DatabaseOutbox` (`_syathir_event_outbox`), `EventFake`.
- Use `DatabaseOutbox` inside a DB transaction so domain events are persisted atomically with your business write and dispatched reliably.

### 6. Mail & SMTP (`services` [default], `http-client` [default], `smtp` [opt-in])

- **Drivers**: `SmtpMailer` (via `smtp`), `HttpMailer` (`HttpMailProvider` via `http-client`), plus queued mail (`SendQueuedMailJob`).
- **Env**: `MAIL_DRIVER=log|memory|smtp|resend|postmark|mailgun|http`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` / `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `SMTP_STARTTLS`.

```rust
use syathir::prelude::*;

let msg = Message::to("user@example.com")
    .subject("Welcome to Syathir")
    .html("<h1>Hello!</h1>");

mail.send(msg).await?;
```

### 7. Notifications (`services` [default], `http-client` [default])

Multi-channel notifications via `Notifier`:
- **Database**: `SqlDatabaseChannel` (included in `services` [default])
- **Mail**: via `Mail`
- **Webhooks & Chat** (with `http-client`): `HttpWebhookChannel`, `SlackChannel`, `TelegramChannel`, `WhatsAppChannel`

### 8. File Storage & S3 (`services` [default], `s3` [opt-in])

- **Drivers**: `LocalDisk` (`storage/app`), `MemoryDisk`, `S3Driver` (AWS S3 / MinIO / Cloudflare R2), `EncryptedDisk`.
- **Env**: `STORAGE_DISK=local|s3|memory`, `AWS_BUCKET`, `AWS_DEFAULT_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_ENDPOINT`, `AWS_USE_PATH_STYLE_ENDPOINT=true`.

```rust
storage.disk("default")?.put("invoices/inv-1.pdf", bytes).await?;
let data = storage.disk("default")?.get("invoices/inv-1.pdf").await?;
```

Includes `SecureUpload`, `detect_magic_kind` (MIME magic-byte validation), and `ImageWebpMode`.

### 9. Full-Text Search (`services` [default], `meilisearch`, `opensearch`, `elasticsearch` [opt-in])

- **Engines**: `DatabaseEngine` (built-in PostgreSQL FTS), `MemoryEngine`, `MeilisearchEngine`, `OpenSearchEngine`, `ElasticsearchEngine`, `SearchFake`.
- **Env**: `SEARCH_DRIVER=memory|database|meilisearch|opensearch|elasticsearch`, `MEILISEARCH_HOST` (or `MEILISEARCH_URL`), `OPENSEARCH_URL`, `ELASTICSEARCH_URL`.
- **CLI**: `syathir search index <name>`, `syathir search flush <name>`.

### 10. Feature Flags (`services` [default], `redis` [opt-in])

- **Drivers**: `MemoryFeatureDriver`, `DatabaseFeatureDriver`, `RedisFeatureDriver`, `FeatureFake`.

```rust
use syathir::prelude::*;

let user_key = user.id.to_string();
if feature.active_for("new_checkout", user_key.as_str()).await {
    // serve new checkout
}
```

### 11. Audit Trail (`orm` + `services` [default])

- DB audit logs via `AuditLogger` & `Auditable` (`syathir::audit::AuditLog`).
- Append-only file sink via `AuditFileSink` (included in `services` [default]).

### 12. Internationalization (`i18n`, always enabled)

- `Translator`, `Locale`, `locale_middleware`, `parse_accept_language`, `format_currency`, `format_number`, `format_int`.

### 13. Telemetry, Metrics, Rotating Log Files & OTLP (`telemetry` [default], `otlp` [opt-in])

- **Structured logs**: `LOG_FORMAT=pretty|json|compact`, `LOG_LEVEL=info`.
- **Daily rotating file logger** (mirrors stdout to disk, zero extra crates):
  ```env
  LOG_FILE=storage/logs/app.log   # writes storage/logs/app-YYYY-MM-DD.log
  LOG_ROTATE=daily                # set to "none" to disable date suffix
  ```
- **Prometheus metrics**: `metrics_middleware` + `metrics_handler` (`MetricsRegistry`).
- **Request Inspector**: `inspector_middleware` + `inspector_routes` + `inspector_dashboard`.
- **OpenTelemetry (OTLP)** (`features = ["otlp"]`): `OtlpConfig`, `OtlpLayer`, `OtlpExporterHandle`.

### 14. Enterprise Primitives v3.2.0 (`services` [default])

- **Service Circuit Breaker**: `ServiceCircuitBreaker` & `CircuitBreakerRegistry` (`Closed → Open → HalfOpen`, single-probe gate, drop-safe cancellation guard, `max_entries = 1_024`).
- **Generic `DistributedLock`**: `DistributedLock::with_lease(key, ttl, |token| ...)` with fencing tokens, automatic heartbeat renewal, and automatic abort (`tokio::select!`) on lease loss. Supports `MemoryLockBackend` and `ScheduleLockAdapter` (Postgres/MySQL/SQLite/Redis).
- **State Machine & Approval Chain**: `StateMachine<S, Ctx>` (per-transition guards + `TransitionAudit`) and `ApprovalChain` (`ApprovalStep`, `min_approvals` quorum, role validation, SLA breach detection).
- **Data Retention & Auto-Archival**: `RetentionRunner` + `RetentionRule` for chunked `DELETE` (Postgres `CAST($1 AS TIMESTAMPTZ)` / epoch ms) and optional NDJSON archival to S3/LocalDisk `storage::Driver`.
- **SaaS Entitlements & Payment Webhooks**: `EntitlementManager`, `Plan`, `QuotaLimit`, `UsageReport`, `MemoryEntitlementStore`, and `PaymentWebhookVerifier` + `PaymentEvent` traits for Stripe/Midtrans/Xendit adapters.

---

## Bahasa Indonesia

Semua service inti di bawah ini (cache, limiter, queue, schedule, event, mail, notify, storage, search, feature flags, audit sink) sudah termasuk dalam feature default `services` (bersama `http-client` dan `telemetry`). Driver infrastruktur eksternal (`redis`, `s3`, `smtp`, `meilisearch`, `opensearch`, `elasticsearch`, `otlp`) bersifat opt-in pada Cargo feature `syathir`. Tiap bagian mencantumkan **Cargo feature flag**, **env var**, dan **cara pakainya**.

### 1. Cache (`services` [default], `redis` [opt-in])

- **Driver**: `MemoryDriver` (default), `DatabaseCacheDriver` (`_syathir_cache`), `RedisDriver`.
- **Env**: `CACHE_DRIVER=memory|database|redis`, `REDIS_URL=redis://127.0.0.1:6379`.

```rust
use std::time::Duration;
use syathir::prelude::*;

pub async fn get_stats(Extension(cache): Extension<Cache>) -> ApiResult<serde_json::Value> {
    let val: serde_json::Value = cache
        .remember("dashboard:stats", Duration::from_secs(60), || async {
            Ok(json!({ "orders": 120 }))
        })
        .await?;
    ok(val)
}
```

Tersedia juga `TaggedCache`, `SingleFlight` (anti cache-stampede), `swr_cache_control_middleware`, dan `CacheFake` untuk test.

### 2. Rate Limiter (`services` [default], `redis` [opt-in])

- **Driver**: `MemoryLimiter` (default), `DatabaseLimiter`, `RedisLimiter`.
- **Middleware**: `rate_limit_middleware` & `tiered_rate_limit_middleware` (`TieredLimiter`, `RateLimitTier`).

```rust
use syathir::prelude::*;

let app = syathir::boot().await?.with_limiter(Limiter::per_minute(100));
```

### 3. Background Queue, Worker & Durable Workflow (`services` [default], `redis` [opt-in])

- **Driver**: `MemoryQueue`, `DatabaseQueue` (`_syathir_jobs` / `_syathir_jobs_failed`), `RedisQueue`.
- **Env**: `QUEUE_DRIVER=database|redis|memory`.

```rust
use syathir::prelude::*;

#[derive(Serialize, Deserialize)]
pub struct SendInvoiceJob {
    pub invoice_id: i64,
}

#[syathir::job]
impl SendInvoiceJob {
    pub async fn handle(&self) -> syathir::Result<()> {
        tracing::info!(invoice_id = self.invoice_id, "Mengirim invoice");
        Ok(())
    }
}

// Kirim ke antrean:
SendInvoiceJob { invoice_id: 42 }.dispatch_to(&queue).await?;
```

Jalankan worker lewat CLI:
```bash
syathir queue work --queue default --concurrency 4
syathir queue stats
syathir queue failed
syathir queue retry <job_id>
```

Mendukung `JobBatch`, `JobChain`, `WithoutOverlapping`, `ThrottlesExceptions`, `encrypt_payload`, `WorkerSupervisor`, `app.with_queue_dashboard("/_queue", ...)`, dan `WorkflowRunner` (`DatabaseWorkflowStore` / `MemoryWorkflowStore`).

### 4. Scheduler (`services` [default], `redis` [opt-in])

- **Driver**: `InMemoryScheduleStore`, `DatabaseScheduleStore`, `DatabaseScheduleLockDriver`, `RedisScheduleLockDriver`.
- **CLI**: `syathir schedule list`, `syathir schedule work`, `syathir schedule run`, `syathir schedule history`, `syathir schedule failed`, `syathir schedule retry <id>`, `syathir schedule prune --days 30`.

### 5. Event Bus & Transactional Outbox (`services` [default])

- **Tipe**: `EventBus`, `Event`, `Listener`, `ShouldQueue`, `DatabaseOutbox` (`_syathir_event_outbox`), `EventFake`.
- Gunakan `DatabaseOutbox` di dalam transaksi DB agar domain event tersimpan atomik bersama perubahan data bisnis.

### 6. Mail & SMTP (`services` [default], `http-client` [default], `smtp` [opt-in])

- **Driver**: `SmtpMailer` (`smtp`), `HttpMailer` (`http-client`), serta antrean email (`SendQueuedMailJob`).
- **Env**: `MAIL_DRIVER=log|memory|smtp|resend|postmark|mailgun|http`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` / `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `SMTP_STARTTLS`.

### 7. Notifikasi (`services` [default], `http-client` [default])

Notifikasi multi-channel lewat `Notifier`:
- **Database**: `SqlDatabaseChannel` (termasuk dalam `services` [default])
- **Email**: lewat `Mail`
- **Webhook & Chat** (`http-client`): `HttpWebhookChannel`, `SlackChannel`, `TelegramChannel`, `WhatsAppChannel`

### 8. File Storage & S3 (`services` [default], `s3` [opt-in])

- **Driver**: `LocalDisk` (`storage/app`), `MemoryDisk`, `S3Driver` (AWS S3 / MinIO / Cloudflare R2), `EncryptedDisk`.
- **Env**: `STORAGE_DISK=local|s3|memory`, `AWS_BUCKET`, `AWS_DEFAULT_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_ENDPOINT`, `AWS_USE_PATH_STYLE_ENDPOINT=true`.
- Dilengkapi `SecureUpload`, `detect_magic_kind` (validasi magic-byte file upload), dan `ImageWebpMode`.

### 9. Full-Text Search (`services` [default], `meilisearch`, `opensearch`, `elasticsearch` [opt-in])

- **Engine**: `DatabaseEngine` (FTS PostgreSQL bawaan), `MemoryEngine`, `MeilisearchEngine`, `OpenSearchEngine`, `ElasticsearchEngine`, `SearchFake`.
- **Env**: `SEARCH_DRIVER=memory|database|meilisearch|opensearch|elasticsearch`, `MEILISEARCH_HOST` (atau `MEILISEARCH_URL`), `OPENSEARCH_URL`, `ELASTICSEARCH_URL`.
- **CLI**: `syathir search index <name>`, `syathir search flush <name>`.

### 10. Feature Flags (`services` [default], `redis` [opt-in])

- **Driver**: `MemoryFeatureDriver`, `DatabaseFeatureDriver`, `RedisFeatureDriver`, `FeatureFake`.

### 11. Audit Trail (`orm` + `services` [default])

- Log audit DB via `AuditLogger` & `Auditable` (`syathir::audit::AuditLog`).
- Log audit file append-only via `AuditFileSink` (termasuk dalam `services` [default]).

### 12. Internasionalisasi / i18n (`i18n`, selalu aktif)

- `Translator`, `Locale`, `locale_middleware`, `parse_accept_language`, `format_currency`, `format_number`, `format_int`.

### 13. Telemetry, Metrics, Rotasi Log Harian & OTLP (`telemetry` [default], `otlp` [opt-in])

- **Log terstruktur**: `LOG_FORMAT=pretty|json|compact`, `LOG_LEVEL=info`.
- **Rotasi file log harian** (otomatis duplikasi stdout ke file, tanpa crate tambahan):
  ```env
  LOG_FILE=storage/logs/app.log   # menulis ke storage/logs/app-YYYY-MM-DD.log
  LOG_ROTATE=daily                # ubah ke "none" jika tidak ingin akhiran tanggal
  ```
- **Prometheus metrics**: `metrics_middleware` + `metrics_handler` (`MetricsRegistry`).
- **Request Inspector**: `inspector_middleware` + `inspector_routes` + `inspector_dashboard`.
- **OpenTelemetry (OTLP)** (`features = ["otlp"]`): `OtlpConfig`, `OtlpLayer`, `OtlpExporterHandle`.

### 14. Primitif Enterprise v3.2.0 (`services` [default])

- **Service Circuit Breaker**: `ServiceCircuitBreaker` & `CircuitBreakerRegistry` (`Closed → Open → HalfOpen`, single-probe gate, drop-safe cancellation guard, `max_entries = 1_024`).
- **Generic `DistributedLock`**: `DistributedLock::with_lease(key, ttl, |token| ...)` dengan fencing token, auto-heartbeat renewal, dan auto-abort (`tokio::select!`) bila lease hilang. Mendukung `MemoryLockBackend` dan `ScheduleLockAdapter` (Postgres/MySQL/SQLite/Redis).
- **State Machine & Approval Chain**: `StateMachine<S, Ctx>` (guard per transisi + `TransitionAudit`) dan `ApprovalChain` (`ApprovalStep`, quorum `min_approvals`, validasi role, deteksi SLA breach).
- **Data Retention & Auto-Archival**: `RetentionRunner` + `RetentionRule` untuk chunked `DELETE` (Postgres `CAST($1 AS TIMESTAMPTZ)` / epoch ms) dan arsip NDJSON opsional ke S3/LocalDisk `storage::Driver`.
- **SaaS Entitlement & Payment Webhooks**: `EntitlementManager`, `Plan`, `QuotaLimit`, `UsageReport`, `MemoryEntitlementStore`, serta trait `PaymentWebhookVerifier` + `PaymentEvent` untuk adapter Stripe/Midtrans/Xendit.
