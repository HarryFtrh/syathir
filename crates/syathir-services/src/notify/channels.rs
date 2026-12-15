use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use syathir_core::{Result, SyathirError};
use tokio::sync::RwLock;

use crate::notify::notification::{DatabaseNotification, Notifiable};

#[async_trait]
pub trait DatabaseChannel: Send + Sync {
    async fn store(&self, row: DatabaseNotification) -> Result<()>;
}

#[derive(Default)]
pub struct MemoryDatabase {
    pub rows: RwLock<Vec<DatabaseNotification>>,
}

impl MemoryDatabase {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn for_user(&self, id: &str) -> Vec<DatabaseNotification> {
        self.rows
            .read()
            .await
            .iter()
            .filter(|r| r.notifiable_id == id)
            .cloned()
            .collect()
    }

    pub async fn unread_for_user(&self, id: &str) -> Vec<DatabaseNotification> {
        self.rows
            .read()
            .await
            .iter()
            .filter(|r| r.notifiable_id == id && !r.read)
            .cloned()
            .collect()
    }

    pub async fn mark_as_read(&self, id: &str) -> bool {
        let mut rows = self.rows.write().await;
        if let Some(row) = rows.iter_mut().find(|r| r.id == id) {
            row.read = true;
            true
        } else {
            false
        }
    }
}

#[async_trait]
impl DatabaseChannel for MemoryDatabase {
    async fn store(&self, row: DatabaseNotification) -> Result<()> {
        self.rows.write().await.push(row);
        Ok(())
    }
}

pub struct LogDatabase;

#[async_trait]
impl DatabaseChannel for LogDatabase {
    async fn store(&self, row: DatabaseNotification) -> Result<()> {
        tracing::info!(
            id = %row.id,
            notifiable = %row.notifiable_id,
            data = %row.data,
            "notification stored (log database channel)"
        );
        Ok(())
    }
}

#[cfg(feature = "database-notification")]
#[derive(Clone, Debug)]
pub struct SqlDatabaseChannel {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
}

#[cfg(feature = "database-notification")]
impl SqlDatabaseChannel {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: syathir_core::env_or(
                "NOTIFICATIONS_TABLE",
                syathir_core::config::DEFAULT_NOTIFICATIONS_TABLE_NAME,
            ),
        }
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();

        let _ = syathir_orm::validate_sql_ident(&self.table_name)?;

        if backend == syathir_orm::DatabaseBackend::MySql {
            let create_table_sql = format!(
                "CREATE TABLE IF NOT EXISTS {0} (
                    id VARCHAR(64) PRIMARY KEY,
                    notifiable_id VARCHAR(64) NOT NULL,
                    data TEXT NOT NULL,
                    read INTEGER NOT NULL DEFAULT 0,
                    created_at BIGINT NOT NULL,
                    INDEX idx_{0}_notifiable (notifiable_id, read, created_at)
                )",
                self.table_name
            );
            self.db
                .execute(Statement::from_string(backend, create_table_sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create notification table: {e}"))
                })?;
        } else {
            let create_table_sql = format!(
                "CREATE TABLE IF NOT EXISTS {} (
                    id VARCHAR(64) PRIMARY KEY,
                    notifiable_id VARCHAR(64) NOT NULL,
                    data TEXT NOT NULL,
                    read INTEGER NOT NULL DEFAULT 0,
                    created_at BIGINT NOT NULL
                )",
                self.table_name
            );
            self.db
                .execute(Statement::from_string(backend, create_table_sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create notification table: {e}"))
                })?;

            let index_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{}_notifiable ON {}(notifiable_id, read, created_at)",
                self.table_name, self.table_name
            );
            self.db
                .execute(Statement::from_string(backend, index_sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create notification index: {e}"))
                })?;
        }

        Ok(())
    }

    pub async fn for_user(
        &self,
        notifiable_id: &str,
        limit: u64,
    ) -> Result<Vec<DatabaseNotification>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {table} WHERE notifiable_id = $1 ORDER BY created_at DESC LIMIT $2"
            ),
            _ => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {table} WHERE notifiable_id = ? ORDER BY created_at DESC LIMIT ?"
            ),
        };

        let stmt = Statement::from_sql_and_values(
            backend,
            sql,
            [notifiable_id.to_string().into(), (limit as i64).into()],
        );

        let rows =
            self.db.query_all(stmt).await.map_err(|e| {
                SyathirError::Database(format!("Failed to query notifications: {e}"))
            })?;

        parse_notification_rows(rows)
    }

    pub async fn unread_for_user(
        &self,
        notifiable_id: &str,
        limit: u64,
    ) -> Result<Vec<DatabaseNotification>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {table} WHERE notifiable_id = $1 AND read = 0 ORDER BY created_at DESC LIMIT $2"
            ),
            _ => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {table} WHERE notifiable_id = ? AND read = 0 ORDER BY created_at DESC LIMIT ?"
            ),
        };

        let stmt = Statement::from_sql_and_values(
            backend,
            sql,
            [notifiable_id.to_string().into(), (limit as i64).into()],
        );

        let rows = self.db.query_all(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to query unread notifications: {e}"))
        })?;

        parse_notification_rows(rows)
    }

    pub async fn unread_count(&self, notifiable_id: &str) -> Result<u64> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "SELECT COUNT(*) as count FROM {table} WHERE notifiable_id = $1 AND read = 0"
            ),
            _ => format!(
                "SELECT COUNT(*) as count FROM {table} WHERE notifiable_id = ? AND read = 0"
            ),
        };

        let stmt = Statement::from_sql_and_values(backend, sql, [notifiable_id.to_string().into()]);

        let row = self
            .db
            .query_one(stmt)
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Failed to count unread notifications: {e}"))
            })?
            .ok_or_else(|| SyathirError::Database("Empty count query result".into()))?;

        let count: i64 = row
            .try_get("", "count")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(count as u64)
    }

    pub async fn mark_as_read(&self, id: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("UPDATE {table} SET read = 1 WHERE id = $1")
            }
            _ => format!("UPDATE {table} SET read = 1 WHERE id = ?"),
        };

        let stmt = Statement::from_sql_and_values(backend, sql, [id.to_string().into()]);
        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to mark notification as read: {e}"))
        })?;
        Ok(())
    }

    pub async fn mark_all_as_read(&self, notifiable_id: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "UPDATE {table} SET read = 1 WHERE notifiable_id = $1 AND read = 0"
            ),
            _ => format!(
                "UPDATE {table} SET read = 1 WHERE notifiable_id = ? AND read = 0"
            ),
        };

        let stmt = Statement::from_sql_and_values(backend, sql, [notifiable_id.to_string().into()]);
        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to mark all notifications as read: {e}"))
        })?;
        Ok(())
    }
}

#[cfg(feature = "database-notification")]
#[async_trait]
impl DatabaseChannel for SqlDatabaseChannel {
    async fn store(&self, row: DatabaseNotification) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (id, notifiable_id, data, read, created_at) VALUES ($1, $2, $3, $4, $5)"
            ),
            _ => format!(
                "INSERT INTO {table} (id, notifiable_id, data, read, created_at) VALUES (?, ?, ?, ?, ?)"
            ),
        };

        let data_str = serde_json::to_string(&row.data).map_err(|e| {
            SyathirError::Internal(format!("Failed to serialize notification data: {e}"))
        })?;
        let read_val = if row.read { 1 } else { 0 };

        let stmt = Statement::from_sql_and_values(
            backend,
            sql,
            [
                row.id.into(),
                row.notifiable_id.into(),
                data_str.into(),
                read_val.into(),
                row.created_at.into(),
            ],
        );

        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to store database notification: {e}"))
        })?;
        Ok(())
    }
}

#[cfg(feature = "database-notification")]
fn parse_notification_rows(rows: Vec<syathir_orm::QueryResult>) -> Result<Vec<DatabaseNotification>> {
    let mut results = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row
            .try_get("", "id")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let notifiable_id: String = row
            .try_get("", "notifiable_id")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let data_str: String = row
            .try_get("", "data")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let read_val: i32 = row
            .try_get("", "read")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let created_at: i64 = row
            .try_get("", "created_at")
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let data = serde_json::from_str(&data_str).unwrap_or_else(|e| {
            tracing::warn!(id = %id, error = %e, "Corrupted notification JSON data in database");
            Value::Null
        });

        results.push(DatabaseNotification {
            id,
            notifiable_id,
            data,
            read: read_val != 0,
            created_at,
        });
    }
    Ok(results)
}

#[async_trait]
pub trait WebhookChannel: Send + Sync {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()>;
}

#[async_trait]
pub trait CustomChannel: Send + Sync {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()>;
}

#[derive(Default)]
pub struct MemoryWebhookChannel {
    pub sent: RwLock<Vec<(String, Value)>>,
}

impl MemoryWebhookChannel {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn all(&self) -> Vec<(String, Value)> {
        self.sent.read().await.clone()
    }
}

#[async_trait]
impl WebhookChannel for MemoryWebhookChannel {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()> {
        self.sent.write().await.push((webhook_url.to_string(), payload));
        Ok(())
    }
}

pub struct LogWebhookChannel;

#[async_trait]
impl WebhookChannel for LogWebhookChannel {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()> {
        tracing::info!(
            url = %webhook_url,
            payload = %payload,
            "webhook notification dispatched (log channel)"
        );
        Ok(())
    }
}

#[cfg(feature = "http-client")]
struct SafeWebhookDnsResolver;

#[cfg(feature = "http-client")]
impl reqwest::dns::Resolve for SafeWebhookDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = syathir_core::proxy::resolve_safe_host(&host)
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(feature = "http-client")]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WebhookDeliveryResult {
    pub webhook_id: String,
    pub status: u16,
    pub attempts: usize,
    pub latency_ms: u64,
}

#[cfg(feature = "http-client")]
fn sign_outgoing_standard_webhook(
    secrets: &[String],
    msg_id: &str,
    timestamp: u64,
    payload: &[u8],
) -> Result<String> {
    use base64::Engine;
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;

    let mut parts = Vec::with_capacity(secrets.len());
    for secret in secrets {
        let raw = secret.trim();
        let key_bytes = if let Some(rest) = raw.strip_prefix("whsec_") {
            base64::engine::general_purpose::STANDARD
                .decode(rest)
                .unwrap_or_else(|_| raw.as_bytes().to_vec())
        } else {
            raw.as_bytes().to_vec()
        };
        let mut mac = Hmac::<Sha256>::new_from_slice(&key_bytes)
            .map_err(|e| SyathirError::Validation(format!("Invalid webhook signing secret: {e}")))?;
        mac.update(msg_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b".");
        mac.update(payload);
        let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
        parts.push(format!("v1,{sig}"));
    }
    Ok(parts.join(" "))
}

#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct HttpWebhookChannel {
    client: reqwest::Client,
    timeout: std::time::Duration,
    allow_private_ips: bool,
    signing_secrets: Vec<String>,
    max_retries: usize,
    headers: Vec<(String, String)>,
}

#[cfg(feature = "http-client")]
impl HttpWebhookChannel {
    fn build_client(timeout: std::time::Duration, allow_private_ips: bool) -> reqwest::Client {
        let mut builder = reqwest::Client::builder().timeout(timeout);
        if !allow_private_ips {
            builder = builder
                .dns_resolver(std::sync::Arc::new(SafeWebhookDnsResolver))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() >= 5 {
                        return attempt.error("Too many webhook redirects");
                    }
                    if let Err(e) = syathir_core::proxy::validate_outbound_url(attempt.url().as_str()) {
                        return attempt.error(e);
                    }
                    attempt.follow()
                }));
        }
        builder.build().unwrap_or_else(|_| reqwest::Client::new())
    }

    pub fn new() -> Self {
        let timeout = std::time::Duration::from_secs(10);
        Self {
            client: Self::build_client(timeout, false),
            timeout,
            allow_private_ips: false,
            signing_secrets: Vec::new(),
            max_retries: 3,
            headers: Vec::new(),
        }
    }

    pub fn with_client(client: reqwest::Client) -> Self {
        Self {
            client,
            timeout: std::time::Duration::from_secs(10),
            allow_private_ips: false,
            signing_secrets: Vec::new(),
            max_retries: 3,
            headers: Vec::new(),
        }
    }

    pub fn with_timeout(timeout: std::time::Duration) -> Self {
        Self {
            client: Self::build_client(timeout, false),
            timeout,
            allow_private_ips: false,
            signing_secrets: Vec::new(),
            max_retries: 3,
            headers: Vec::new(),
        }
    }

    pub fn allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self.client = Self::build_client(self.timeout, allow);
        self
    }

    /// Sign outgoing requests using Standard Webhooks (`webhook-id`, `webhook-timestamp`,
    /// `webhook-signature`). Call multiple times or use `with_signing_secrets` for dual-key rotation.
    pub fn with_signing_secret(mut self, secret: impl Into<String>) -> Self {
        let s = secret.into();
        if !s.trim().is_empty() {
            self.signing_secrets.push(s);
        }
        self
    }

    pub fn with_signing_secrets(mut self, secrets: Vec<String>) -> Self {
        self.signing_secrets = secrets
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        self
    }

    pub fn with_max_retries(mut self, max_retries: usize) -> Self {
        self.max_retries = max_retries.max(1);
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Deliver a JSON webhook payload with optional Standard Webhooks signing, custom headers,
    /// and exponential-backoff retries on transient `429`/`5xx`/network errors.
    pub async fn deliver(
        &self,
        webhook_url: &str,
        payload: &Value,
        event_type: Option<&str>,
    ) -> Result<WebhookDeliveryResult> {
        if !self.allow_private_ips {
            syathir_core::proxy::validate_outbound_url(webhook_url)?;
        }

        let body_bytes = serde_json::to_vec(payload)
            .map_err(|e| SyathirError::Validation(format!("Webhook JSON encode failed: {e}")))?;
        let webhook_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let signature = if !self.signing_secrets.is_empty() {
            Some(sign_outgoing_standard_webhook(
                &self.signing_secrets,
                &webhook_id,
                ts,
                &body_bytes,
            )?)
        } else {
            None
        };

        let started = std::time::Instant::now();
        let max_attempts = self.max_retries.max(1);
        let mut last_err = String::new();

        for attempt in 1..=max_attempts {
            let mut req = self
                .client
                .post(webhook_url)
                .header("Content-Type", "application/json")
                .header("webhook-id", &webhook_id)
                .header("webhook-timestamp", ts.to_string());
            if let Some(ref sig) = signature {
                req = req.header("webhook-signature", sig);
            }
            if let Some(ev) = event_type {
                req = req.header("webhook-event", ev);
            }
            for (k, v) in &self.headers {
                req = req.header(k.as_str(), v.as_str());
            }

            match req.body(body_bytes.clone()).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(WebhookDeliveryResult {
                            webhook_id,
                            status: status.as_u16(),
                            attempts: attempt,
                            latency_ms: started.elapsed().as_millis() as u64,
                        });
                    }
                    let err_body = resp.text().await.unwrap_or_default();
                    let retryable = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
                    last_err = format!("Webhook endpoint returned HTTP {status}: {err_body}");
                    if !retryable || attempt >= max_attempts {
                        return Err(SyathirError::Internal(last_err));
                    }
                }
                Err(e) => {
                    last_err = format!("Webhook HTTP request failed: {e}");
                    if attempt >= max_attempts {
                        return Err(SyathirError::Internal(last_err));
                    }
                }
            }

            let backoff_ms = 150u64.saturating_mul(1u64 << (attempt - 1).min(5));
            tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
        }

        Err(SyathirError::Internal(last_err))
    }

    pub fn slack(text: impl Into<String>) -> Value {
        serde_json::json!({ "text": text.into() })
    }

    pub fn discord(content: impl Into<String>) -> Value {
        let text = content.into();
        let clamped: String = text.chars().take(2000).collect();
        serde_json::json!({ "content": clamped })
    }
}

#[cfg(feature = "http-client")]
impl Default for HttpWebhookChannel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl WebhookChannel for HttpWebhookChannel {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()> {
        self.deliver(webhook_url, &payload, None).await?;
        Ok(())
    }
}

#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct TelegramChannel {
    bot_token: String,
    default_chat_id: Option<String>,
    api_base: String,
    parse_mode: Option<String>,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl TelegramChannel {

    pub fn new(bot_token: impl Into<String>) -> Result<Self> {
        let token = bot_token.into();
        if token.trim().is_empty() {
            return Err(SyathirError::Config(
                "TelegramChannel bot_token cannot be empty".into(),
            ));
        }
        let client = HttpWebhookChannel::build_client(std::time::Duration::from_secs(10), false);
        Ok(Self {
            bot_token: token,
            default_chat_id: None,
            api_base: syathir_core::env_or("TELEGRAM_API_BASE", "https://api.telegram.org")
                .trim_end_matches('/')
                .to_string(),
            parse_mode: Some("HTML".to_string()),
            client,
        })
    }

    pub fn with_default_chat_id(mut self, chat_id: impl Into<String>) -> Self {
        self.default_chat_id = Some(chat_id.into());
        self
    }

    pub fn with_parse_mode(mut self, mode: Option<&str>) -> Self {
        self.parse_mode = mode.map(str::to_string);
        self
    }

    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into().trim_end_matches('/').to_string();
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.client = HttpWebhookChannel::build_client(timeout, false);
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    pub fn build_payload(&self, chat_id: &str, text: &str) -> Value {
        let mut body = serde_json::json!({
            "chat_id": chat_id,
            "text": text,
        });
        if let Some(ref mode) = self.parse_mode {
            body["parse_mode"] = serde_json::json!(mode);
        }
        body
    }

    pub async fn send_message(&self, chat_id: &str, text: &str) -> Result<()> {
        let url = format!("{}/bot{}/sendMessage", self.api_base, self.bot_token);
        let resp = self
            .client
            .post(&url)
            .json(&self.build_payload(chat_id, text))
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Telegram request failed: {}", e.without_url())))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(SyathirError::Internal(format!(
                "Telegram API returned HTTP {status}: {err_body}"
            )));
        }
        Ok(())
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl CustomChannel for TelegramChannel {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let chat_id = payload
            .get("chat_id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or_else(|| self.default_chat_id.clone())
            .unwrap_or_else(|| notifiable.key());
        let text = payload
            .get("text")
            .and_then(|v| v.as_str())
            .or_else(|| payload.get("message").and_then(|v| v.as_str()))
            .unwrap_or("");
        self.send_message(&chat_id, text).await
    }
}

#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct WhatsAppChannel {
    phone_number_id: String,
    access_token: String,
    api_base: String,
    default_language: String,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl WhatsAppChannel {

    pub fn new(
        phone_number_id: impl Into<String>,
        access_token: impl Into<String>,
    ) -> Result<Self> {
        let pid = phone_number_id.into();
        let tok = access_token.into();
        if pid.trim().is_empty() || tok.trim().is_empty() {
            return Err(SyathirError::Config(
                "WhatsAppChannel requires non-empty phone_number_id and access_token".into(),
            ));
        }
        let client = HttpWebhookChannel::build_client(std::time::Duration::from_secs(15), false);
        Ok(Self {
            phone_number_id: pid,
            access_token: tok,
            api_base: syathir_core::env_or("WHATSAPP_API_BASE", "https://graph.facebook.com/v21.0")
                .trim_end_matches('/')
                .to_string(),
            default_language: syathir_core::env_or("APP_LOCALE", "en"),
            client,
        })
    }

    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into().trim_end_matches('/').to_string();
        self
    }

    pub fn with_default_language(mut self, lang: impl Into<String>) -> Self {
        self.default_language = lang.into();
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.client = HttpWebhookChannel::build_client(timeout, false);
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    pub fn build_text_payload(to_phone: &str, body: &str) -> Value {
        serde_json::json!({
            "messaging_product": "whatsapp",
            "recipient_type": "individual",
            "to": to_phone,
            "type": "text",
            "text": {
                "preview_url": false,
                "body": body,
            }
        })
    }

    pub fn build_template_payload(
        to_phone: &str,
        template_name: &str,
        language_code: &str,
        body_params: &[&str],
    ) -> Value {
        let mut tpl = serde_json::json!({
            "name": template_name,
            "language": { "code": language_code },
        });
        if !body_params.is_empty() {
            let params: Vec<Value> = body_params
                .iter()
                .map(|p| serde_json::json!({ "type": "text", "text": p }))
                .collect();
            tpl["components"] = serde_json::json!([{
                "type": "body",
                "parameters": params,
            }]);
        }
        serde_json::json!({
            "messaging_product": "whatsapp",
            "to": to_phone,
            "type": "template",
            "template": tpl,
        })
    }

    async fn post_payload(&self, payload: Value) -> Result<()> {
        let url = format!("{}/{}/messages", self.api_base, self.phone_number_id);
        let resp = self
            .client
            .post(&url)
            .bearer_auth(&self.access_token)
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("WhatsApp API request failed: {e}")))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(SyathirError::Internal(format!(
                "WhatsApp API returned HTTP {status}: {err_body}"
            )));
        }
        Ok(())
    }

    pub async fn send_text(&self, to_phone: &str, body: &str) -> Result<()> {
        self.post_payload(Self::build_text_payload(to_phone, body))
            .await
    }

    pub async fn send_template(
        &self,
        to_phone: &str,
        template_name: &str,
        language_code: &str,
        body_params: &[&str],
    ) -> Result<()> {
        self.post_payload(Self::build_template_payload(
            to_phone,
            template_name,
            language_code,
            body_params,
        ))
        .await
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl CustomChannel for WhatsAppChannel {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let to = payload
            .get("to")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| notifiable.key());
        if let Some(tpl) = payload.get("template").and_then(|v| v.as_str()) {
            let lang = payload
                .get("language")
                .and_then(|v| v.as_str())
                .unwrap_or(&self.default_language);
            let params_owned: Vec<String> = payload
                .get("params")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let refs: Vec<&str> = params_owned.iter().map(String::as_str).collect();
            self.send_template(&to, tpl, lang, &refs).await
        } else {
            let text = payload
                .get("text")
                .and_then(|v| v.as_str())
                .or_else(|| payload.get("body").and_then(|v| v.as_str()))
                .unwrap_or("");
            self.send_text(&to, text).await
        }
    }
}

#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct SlackChannel {
    webhook_url: String,
    default_channel: Option<String>,
    username: Option<String>,
    icon_emoji: Option<String>,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl SlackChannel {
    pub fn new(webhook_url: impl Into<String>) -> Result<Self> {
        let url = webhook_url.into().trim().to_string();
        if url.is_empty() || (!url.starts_with("https://") && !url.starts_with("http://")) {
            return Err(SyathirError::Config(
                "SlackChannel requires a valid http(s):// webhook_url".into(),
            ));
        }
        let client = HttpWebhookChannel::build_client(std::time::Duration::from_secs(15), false);
        Ok(Self {
            webhook_url: url,
            default_channel: None,
            username: None,
            icon_emoji: None,
            client,
        })
    }

    pub fn from_env() -> Result<Self> {
        let url = std::env::var("SLACK_WEBHOOK_URL").map_err(|_| {
            SyathirError::Config("SLACK_WEBHOOK_URL environment variable is not set".into())
        })?;
        Self::new(url)
    }

    pub fn with_channel(mut self, channel: impl Into<String>) -> Self {
        let ch = channel.into();
        if !ch.trim().is_empty() {
            self.default_channel = Some(ch);
        }
        self
    }

    pub fn with_username(mut self, username: impl Into<String>) -> Self {
        let u = username.into();
        if !u.trim().is_empty() {
            self.username = Some(u);
        }
        self
    }

    pub fn with_icon_emoji(mut self, emoji: impl Into<String>) -> Self {
        let e = emoji.into();
        if !e.trim().is_empty() {
            self.icon_emoji = Some(e);
        }
        self
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.client = HttpWebhookChannel::build_client(timeout, false);
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    pub fn build_payload(&self, text: &str, blocks: Option<Value>, channel_override: Option<&str>) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("text".into(), Value::String(text.to_string()));
        if let Some(b) = blocks {
            obj.insert("blocks".into(), b);
        }
        if let Some(ch) = channel_override.or(self.default_channel.as_deref()) {
            obj.insert("channel".into(), Value::String(ch.to_string()));
        }
        if let Some(ref u) = self.username {
            obj.insert("username".into(), Value::String(u.clone()));
        }
        if let Some(ref e) = self.icon_emoji {
            obj.insert("icon_emoji".into(), Value::String(e.clone()));
        }
        Value::Object(obj)
    }

    pub async fn send_message(&self, text: &str, blocks: Option<Value>) -> Result<()> {
        let payload = self.build_payload(text, blocks, None);
        self.post_payload(payload).await
    }

    async fn post_payload(&self, payload: Value) -> Result<()> {
        let resp = self
            .client
            .post(&self.webhook_url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Slack webhook request failed: {e}")))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(SyathirError::Internal(format!(
                "Slack webhook returned HTTP {status}: {err_body}"
            )));
        }
        Ok(())
    }
}

#[cfg(feature = "http-client")]
#[async_trait]
impl CustomChannel for SlackChannel {
    async fn send(&self, _notifiable: &dyn Notifiable, payload: Value) -> Result<()> {
        let text = payload
            .get("text")
            .and_then(|v| v.as_str())
            .or_else(|| payload.get("message").and_then(|v| v.as_str()))
            .unwrap_or("");
        let blocks = payload.get("blocks").cloned();
        let ch = payload.get("channel").and_then(|v| v.as_str());
        self.post_payload(self.build_payload(text, blocks, ch)).await
    }
}

#[cfg(all(test, feature = "http-client"))]
mod messaging_channel_tests {
    use super::*;

    #[test]
    fn telegram_whatsapp_and_slack_payload_builders_work() {
        assert!(TelegramChannel::new("").is_err());
        let tg = TelegramChannel::new("123456:ABC").unwrap();
        let tp = tg.build_payload("-100999", "<b>Invoice #1</b> paid");
        assert_eq!(tp["chat_id"], "-100999");
        assert_eq!(tp["parse_mode"], "HTML");

        assert!(WhatsAppChannel::new("", "tok").is_err());
        let wa_txt = WhatsAppChannel::build_text_payload("15550100123", "Hello World!");
        assert_eq!(wa_txt["messaging_product"], "whatsapp");
        assert_eq!(wa_txt["to"], "15550100123");
        assert_eq!(wa_txt["text"]["body"], "Hello World!");

        let wa_tpl = WhatsAppChannel::build_template_payload(
            "15550100123",
            "invoice_reminder",
            "en",
            &["INV-2026-001", "$150.00"],
        );
        assert_eq!(wa_tpl["template"]["name"], "invoice_reminder");
        assert_eq!(wa_tpl["template"]["components"][0]["parameters"][1]["text"], "$150.00");

        assert!(SlackChannel::new("not-a-url").is_err());
        let slack = SlackChannel::new("https://hooks.slack.com/services/T00/B00/XXX")
            .unwrap()
            .with_channel("#alerts")
            .with_username("SyathirBot")
            .with_icon_emoji(":rocket:");
        let sp = slack.build_payload(
            "Deployment succeeded",
            Some(serde_json::json!([{ "type": "section", "text": { "type": "mrkdwn", "text": "*OK*" } }])),
            None,
        );
        assert_eq!(sp["text"], "Deployment succeeded");
        assert_eq!(sp["channel"], "#alerts");
        assert_eq!(sp["username"], "SyathirBot");
        assert_eq!(sp["icon_emoji"], ":rocket:");
        assert_eq!(sp["blocks"][0]["type"], "section");

        let sigs = sign_outgoing_standard_webhook(
            &["whsec_c2VjcmV0MQ==".to_string(), "whsec_c2VjcmV0Mg==".to_string()],
            "msg_123",
            1_700_000_000,
            br#"{"ok":true}"#,
        )
        .unwrap();
        let parts: Vec<&str> = sigs.split_whitespace().collect();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].starts_with("v1,"));
        assert!(parts[1].starts_with("v1,"));
        assert_ne!(parts[0], parts[1]);
    }
}
