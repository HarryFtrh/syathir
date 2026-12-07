use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use syathir_core::{Result, SyathirError};
use tokio::sync::RwLock;

use crate::notify::notification::{DatabaseNotification, Notifiable};

/// Pluggable database channel store.
#[async_trait]
pub trait DatabaseChannel: Send + Sync {
    async fn store(&self, row: DatabaseNotification) -> Result<()>;
}

/// In-memory database channel (tests).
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

/// Logs database notifications.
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

/// Production SQL-backed database notification channel via Syathir ORM.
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
            table_name: syathir_core::config::DEFAULT_NOTIFICATIONS_TABLE_NAME.into(),
        }
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    /// Construct directly from a [`syathir_orm::Db`] handle.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    /// Automatically ensure the notification table and indexes exist.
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

    /// Fetch notifications for a user, ordered from newest to oldest.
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

    /// Fetch unread notifications for a user, ordered from newest to oldest.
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

    /// Count unread notifications for a user.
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

    /// Mark a notification as read by ID.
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

    /// Mark all notifications as read for a given user.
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

/// Pluggable webhook channel dispatcher.
#[async_trait]
pub trait WebhookChannel: Send + Sync {
    async fn send(&self, webhook_url: &str, payload: Value) -> Result<()>;
}

/// Pluggable custom notification channel.
#[async_trait]
pub trait CustomChannel: Send + Sync {
    async fn send(&self, notifiable: &dyn Notifiable, payload: Value) -> Result<()>;
}

/// In-memory webhook recorder (useful for tests and offline development).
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

/// Log-based webhook channel.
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

/// Custom DNS resolver for webhook `reqwest::Client` that blocks private/reserved IPs at
/// connection time (prevents DNS rebinding TOCTOU and `302 -> *.nip.io` redirect SSRF).
#[cfg(feature = "http-client")]
struct SafeWebhookDnsResolver;

#[cfg(feature = "http-client")]
impl reqwest::dns::Resolve for SafeWebhookDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let mut safe_addrs: Vec<std::net::SocketAddr> = Vec::new();
            for sock in addrs {
                if syathir_core::proxy::is_private_or_reserved_ip(&sock.ip()) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "SSRF protection: webhook host '{host}' resolved to private/reserved IP '{}'",
                            sock.ip()
                        ),
                    )) as Box<dyn std::error::Error + Send + Sync>);
                }
                safe_addrs.push(sock);
            }
            if safe_addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::AddrNotAvailable,
                    format!("SSRF protection: webhook host '{host}' resolved to no addresses"),
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(safe_addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// HTTP-backed webhook dispatcher with customizable client, timeouts, SSRF protection, and payload builders.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct HttpWebhookChannel {
    client: reqwest::Client,
    timeout: std::time::Duration,
    allow_private_ips: bool,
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
        }
    }

    pub fn with_client(client: reqwest::Client) -> Self {
        Self {
            client,
            timeout: std::time::Duration::from_secs(10),
            allow_private_ips: false,
        }
    }

    pub fn with_timeout(timeout: std::time::Duration) -> Self {
        Self {
            client: Self::build_client(timeout, false),
            timeout,
            allow_private_ips: false,
        }
    }

    /// Explicitly allow webhook delivery to private/loopback addresses (default: `false`).
    pub fn allow_private_ips(mut self, allow: bool) -> Self {
        self.allow_private_ips = allow;
        self.client = Self::build_client(self.timeout, allow);
        self
    }

    /// Build a standard Slack incoming webhook JSON payload.
    pub fn slack(text: impl Into<String>) -> Value {
        serde_json::json!({ "text": text.into() })
    }

    /// Build a standard Discord webhook JSON payload (clamped to Discord's 2000-character ceiling).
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
        if !self.allow_private_ips {
            syathir_core::proxy::validate_outbound_url(webhook_url)?;
        }

        let response = self
            .client
            .post(webhook_url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Webhook HTTP request failed: {e}")))?;

        let status = response.status();
        if !status.is_success() {
            let error_body = response.text().await.unwrap_or_default();
            return Err(SyathirError::Internal(format!(
                "Webhook endpoint returned HTTP error {status}: {error_body}"
            )));
        }

        Ok(())
    }
}

/// Telegram Bot API notification channel (`sendMessage` over HTTPS).
///
/// Supports direct `.send_message(chat_id, text)` calls and integration via [`CustomChannel`]
/// (expects `payload["chat_id"]` and `payload["text"]`, or falls back to `default_chat_id`).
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
    /// Create a new Telegram Bot channel from a BotFather token.
    pub fn new(bot_token: impl Into<String>) -> Result<Self> {
        let token = bot_token.into();
        if token.trim().is_empty() {
            return Err(SyathirError::Config(
                "TelegramChannel bot_token cannot be empty".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Ok(Self {
            bot_token: token,
            default_chat_id: None,
            api_base: "https://api.telegram.org".to_string(),
            parse_mode: Some("HTML".to_string()),
            client,
        })
    }

    /// Set a default chat/group ID used when `payload["chat_id"]` is omitted.
    pub fn with_default_chat_id(mut self, chat_id: impl Into<String>) -> Self {
        self.default_chat_id = Some(chat_id.into());
        self
    }

    /// Set parse mode (`"HTML"`, `"MarkdownV2"`, or `None` for plain text).
    pub fn with_parse_mode(mut self, mode: Option<&str>) -> Self {
        self.parse_mode = mode.map(str::to_string);
        self
    }

    /// Override the Telegram API base URL (for testing or local Bot API servers).
    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into().trim_end_matches('/').to_string();
        self
    }

    /// Build the Telegram `sendMessage` JSON payload.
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

    /// Send a message directly to a Telegram `chat_id`.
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

/// Meta WhatsApp Business Cloud API (WABA) notification channel.
///
/// Supports direct `.send_text(phone, body)` and `.send_template(phone, name, lang, params)`
/// as well as [`CustomChannel`] dispatch.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct WhatsAppChannel {
    phone_number_id: String,
    access_token: String,
    api_base: String,
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl WhatsAppChannel {
    /// Create a new WhatsApp Cloud API channel from your Meta `phone_number_id` and bearer token.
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
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Ok(Self {
            phone_number_id: pid,
            access_token: tok,
            api_base: "https://graph.facebook.com/v21.0".to_string(),
            client,
        })
    }

    /// Override the Graph API base URL (for testing or version pinning).
    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = base.into().trim_end_matches('/').to_string();
        self
    }

    /// Build a WhatsApp Cloud API text message payload.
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

    /// Build a WhatsApp Cloud API approved template message payload.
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

    /// Send a plain WhatsApp text message (within the 24-hour customer service window).
    pub async fn send_text(&self, to_phone: &str, body: &str) -> Result<()> {
        self.post_payload(Self::build_text_payload(to_phone, body))
            .await
    }

    /// Send a Meta-approved WhatsApp template message (e.g. OTP, invoice reminder, shipping update).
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
                .unwrap_or("id");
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

#[cfg(all(test, feature = "http-client"))]
mod messaging_channel_tests {
    use super::*;

    #[test]
    fn telegram_and_whatsapp_payload_builders_work() {
        assert!(TelegramChannel::new("").is_err());
        let tg = TelegramChannel::new("123456:ABC").unwrap();
        let tp = tg.build_payload("-100999", "<b>Invoice #1</b> paid");
        assert_eq!(tp["chat_id"], "-100999");
        assert_eq!(tp["parse_mode"], "HTML");

        assert!(WhatsAppChannel::new("", "tok").is_err());
        let wa_txt = WhatsAppChannel::build_text_payload("6281234567890", "Halo ERP!");
        assert_eq!(wa_txt["messaging_product"], "whatsapp");
        assert_eq!(wa_txt["to"], "6281234567890");
        assert_eq!(wa_txt["text"]["body"], "Halo ERP!");

        let wa_tpl = WhatsAppChannel::build_template_payload(
            "6281234567890",
            "invoice_reminder",
            "id",
            &["INV-2026-001", "Rp 1.500.000"],
        );
        assert_eq!(wa_tpl["template"]["name"], "invoice_reminder");
        assert_eq!(wa_tpl["template"]["components"][0]["parameters"][1]["text"], "Rp 1.500.000");
    }
}
