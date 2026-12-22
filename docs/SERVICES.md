# Services, Drivers, Jobs, Search, Storage & Telemetry

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

Every service below is modular and opt-in (except `cache`, `limiter`, and `telemetry` which are enabled in `default`). Each section shows the exact **Cargo feature flag**, **env vars**, and **how to use it**.

### 1. Cache (`cache` [default], `database-cache`, `redis-cache`)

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

### 2. Rate Limiter (`limiter` [default], `database-limiter`, `redis-limiter`)

- **Drivers**: `MemoryLimiter` (default), `DatabaseLimiter`, `RedisLimiter`.
- **Middleware**: `rate_limit_middleware` & `tiered_rate_limit_middleware` (`TieredLimiter`, `RateLimitTier`).

```rust
use syathir::prelude::*;

let app = syathir::boot().await?.with_limiter(Limiter::per_minute(100));
```

### 3. Background Queue, Worker & Durable Workflows (`queue`, `database-queue`, `redis-queue`)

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

### 4. Scheduler (`schedule`, `database-schedule`, `redis-schedule`)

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

### 5. Event Bus & Transactional Outbox (`event`, `database-queue`)

- **Types**: `EventBus`, `Event`, `Listener`, `ShouldQueue`, `DatabaseOutbox` (`_syathir_event_outbox`), `EventFake`.
- Use `DatabaseOutbox` inside a DB transaction so domain events are persisted atomically with your business write and dispatched reliably.

### 6. Mail & SMTP (`mail`, `smtp`, `http-client`)

- **Drivers**: `SmtpMailer` (via `smtp`), `HttpMailer` (`HttpMailProvider` via `http-client`), plus queued mail (`SendQueuedMailJob`).
- **Env**: `MAIL_DRIVER=log|memory|smtp|resend|postmark|mailgun|http`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` / `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `SMTP_STARTTLS`.

```rust
use syathir::prelude::*;

let msg = Message::to("user@example.com")
    .subject("Welcome to Syathir")
    .html("<h1>Hello!</h1>");

mail.send(msg).await?;
```

### 7. Notifications (`notify`, `database-notification`, `http-client`)

Multi-channel notifications via `Notifier`:
- **Database**: `SqlDatabaseChannel` (with `database-notification`)
- **Mail**: via `Mail`
- **Webhooks & Chat** (with `http-client`): `HttpWebhookChannel`, `SlackChannel`, `TelegramChannel`, `WhatsAppChannel`

### 8. File Storage & S3 (`storage`, `s3`)

- **Drivers**: `LocalDisk` (`storage/app`), `MemoryDisk`, `S3Driver` (AWS S3 / MinIO / Cloudflare R2), `EncryptedDisk`.
- **Env**: `STORAGE_DISK=local|s3|memory`, `AWS_BUCKET`, `AWS_DEFAULT_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_ENDPOINT`, `AWS_USE_PATH_STYLE_ENDPOINT=true`.

```rust
storage.disk("default")?.put("invoices/inv-1.pdf", bytes).await?;
let data = storage.disk("default")?.get("invoices/inv-1.pdf").await?;
```

Includes `SecureUpload`, `detect_magic_kind` (MIME magic-byte validation), and `ImageWebpMode`.

### 9. Full-Text Search (`search`, `meilisearch`, `opensearch`, `elasticsearch`)

- **Engines**: `DatabaseEngine` (built-in PostgreSQL FTS), `MemoryEngine`, `MeilisearchEngine`, `OpenSearchEngine`, `ElasticsearchEngine`, `SearchFake`.
- **Env**: `SEARCH_DRIVER=memory|database|meilisearch|opensearch|elasticsearch`, `MEILISEARCH_HOST` (or `MEILISEARCH_URL`), `OPENSEARCH_URL`, `ELASTICSEARCH_URL`.
- **CLI**: `syathir search index <name>`, `syathir search flush <name>`.

### 10. Feature Flags (`feature`, `database-feature`, `redis-feature`)

- **Drivers**: `MemoryFeatureDriver`, `DatabaseFeatureDriver`, `RedisFeatureDriver`, `FeatureFake`.

```rust
use syathir::prelude::*;

let user_key = user.id.to_string();
if feature.active_for("new_checkout", user_key.as_str()).await {
    // serve new checkout
}
```

### 11. Audit Trail (`orm` + `audit-sink`)

- DB audit logs via `AuditLogger` & `Auditable` (`syathir::audit::AuditLog`).
- Append-only file sink via `AuditFileSink` (`features = ["audit-sink"]`).

### 12. Internationalization (`i18n`)

- `Translator`, `Locale`, `locale_middleware`, `parse_accept_language`, `format_currency`, `format_number`, `format_int`.

### 13. Telemetry, Metrics, Rotating Log Files & OTLP (`telemetry` [default], `otlp`)

- **Structured logs**: `LOG_FORMAT=pretty|json|compact`, `LOG_LEVEL=info`.
- **Daily rotating file logger** (mirrors stdout to disk, zero extra crates):
  ```env
  LOG_FILE=storage/logs/app.log   # writes storage/logs/app-YYYY-MM-DD.log
  LOG_ROTATE=daily                # set to "none" to disable date suffix
  ```
- **Prometheus metrics**: `metrics_middleware` + `metrics_handler` (`MetricsRegistry`).
- **Request Inspector**: `inspector_middleware` + `inspector_routes` + `inspector_dashboard`.
- **OpenTelemetry (OTLP)** (`features = ["otlp"]`): `OtlpConfig`, `OtlpLayer`, `OtlpExporterHandle`.

---

## Bahasa Indonesia

Semua service di bawah ini bersifat modular dan opt-in (kecuali `cache`, `limiter`, dan `telemetry` yang sudah aktif di `default`). Tiap bagian mencantumkan **Cargo feature flag**, **env var**, dan **cara pakainya**.

### 1. Cache (`cache` [default], `database-cache`, `redis-cache`)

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

### 2. Rate Limiter (`limiter` [default], `database-limiter`, `redis-limiter`)

- **Driver**: `MemoryLimiter` (default), `DatabaseLimiter`, `RedisLimiter`.
- **Middleware**: `rate_limit_middleware` & `tiered_rate_limit_middleware` (`TieredLimiter`, `RateLimitTier`).

```rust
use syathir::prelude::*;

let app = syathir::boot().await?.with_limiter(Limiter::per_minute(100));
```

### 3. Background Queue, Worker & Durable Workflow (`queue`, `database-queue`, `redis-queue`)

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

### 4. Scheduler (`schedule`, `database-schedule`, `redis-schedule`)

- **Driver**: `InMemoryScheduleStore`, `DatabaseScheduleStore`, `DatabaseScheduleLockDriver`, `RedisScheduleLockDriver`.
- **CLI**: `syathir schedule list`, `syathir schedule work`, `syathir schedule run`, `syathir schedule history`, `syathir schedule failed`, `syathir schedule retry <id>`, `syathir schedule prune --days 30`.

### 5. Event Bus & Transactional Outbox (`event`, `database-queue`)

- **Tipe**: `EventBus`, `Event`, `Listener`, `ShouldQueue`, `DatabaseOutbox` (`_syathir_event_outbox`), `EventFake`.
- Gunakan `DatabaseOutbox` di dalam transaksi DB agar domain event tersimpan atomik bersama perubahan data bisnis.

### 6. Mail & SMTP (`mail`, `smtp`, `http-client`)

- **Driver**: `SmtpMailer` (`smtp`), `HttpMailer` (`http-client`), serta antrean email (`SendQueuedMailJob`).
- **Env**: `MAIL_DRIVER=log|memory|smtp|resend|postmark|mailgun|http`, `SMTP_HOST`, `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM` / `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `SMTP_STARTTLS`.

### 7. Notifikasi (`notify`, `database-notification`, `http-client`)

Notifikasi multi-channel lewat `Notifier`:
- **Database**: `SqlDatabaseChannel` (`database-notification`)
- **Email**: lewat `Mail`
- **Webhook & Chat** (`http-client`): `HttpWebhookChannel`, `SlackChannel`, `TelegramChannel`, `WhatsAppChannel`

### 8. File Storage & S3 (`storage`, `s3`)

- **Driver**: `LocalDisk` (`storage/app`), `MemoryDisk`, `S3Driver` (AWS S3 / MinIO / Cloudflare R2), `EncryptedDisk`.
- **Env**: `STORAGE_DISK=local|s3|memory`, `AWS_BUCKET`, `AWS_DEFAULT_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_ENDPOINT`, `AWS_USE_PATH_STYLE_ENDPOINT=true`.
- Dilengkapi `SecureUpload`, `detect_magic_kind` (validasi magic-byte file upload), dan `ImageWebpMode`.

### 9. Full-Text Search (`search`, `meilisearch`, `opensearch`, `elasticsearch`)

- **Engine**: `DatabaseEngine` (FTS PostgreSQL bawaan), `MemoryEngine`, `MeilisearchEngine`, `OpenSearchEngine`, `ElasticsearchEngine`, `SearchFake`.
- **Env**: `SEARCH_DRIVER=memory|database|meilisearch|opensearch|elasticsearch`, `MEILISEARCH_HOST` (atau `MEILISEARCH_URL`), `OPENSEARCH_URL`, `ELASTICSEARCH_URL`.
- **CLI**: `syathir search index <name>`, `syathir search flush <name>`.

### 10. Feature Flags (`feature`, `database-feature`, `redis-feature`)

- **Driver**: `MemoryFeatureDriver`, `DatabaseFeatureDriver`, `RedisFeatureDriver`, `FeatureFake`.

### 11. Audit Trail (`orm` + `audit-sink`)

- Log audit DB via `AuditLogger` & `Auditable` (`syathir::audit::AuditLog`).
- Log audit file append-only via `AuditFileSink` (`features = ["audit-sink"]`).

### 12. Internasionalisasi / i18n (`i18n`)

- `Translator`, `Locale`, `locale_middleware`, `parse_accept_language`, `format_currency`, `format_number`, `format_int`.

### 13. Telemetry, Metrics, Rotasi Log Harian & OTLP (`telemetry` [default], `otlp`)

- **Log terstruktur**: `LOG_FORMAT=pretty|json|compact`, `LOG_LEVEL=info`.
- **Rotasi file log harian** (otomatis duplikasi stdout ke file, tanpa crate tambahan):
  ```env
  LOG_FILE=storage/logs/app.log   # menulis ke storage/logs/app-YYYY-MM-DD.log
  LOG_ROTATE=daily                # ubah ke "none" jika tidak ingin akhiran tanggal
  ```
- **Prometheus metrics**: `metrics_middleware` + `metrics_handler` (`MetricsRegistry`).
- **Request Inspector**: `inspector_middleware` + `inspector_routes` + `inspector_dashboard`.
- **OpenTelemetry (OTLP)** (`features = ["otlp"]`): `OtlpConfig`, `OtlpLayer`, `OtlpExporterHandle`.
