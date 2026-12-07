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
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {} WHERE notifiable_id = $1 ORDER BY created_at DESC LIMIT $2",
                self.table_name
            ),
            _ => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {} WHERE notifiable_id = ? ORDER BY created_at DESC LIMIT ?",
                self.table_name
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
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {} WHERE notifiable_id = $1 AND read = 0 ORDER BY created_at DESC LIMIT $2",
                self.table_name
            ),
            _ => format!(
                "SELECT id, notifiable_id, data, read, created_at FROM {} WHERE notifiable_id = ? AND read = 0 ORDER BY created_at DESC LIMIT ?",
                self.table_name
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
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "SELECT COUNT(*) as count FROM {} WHERE notifiable_id = $1 AND read = 0",
                self.table_name
            ),
            _ => format!(
                "SELECT COUNT(*) as count FROM {} WHERE notifiable_id = ? AND read = 0",
                self.table_name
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
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                format!("UPDATE {} SET read = 1 WHERE id = $1", self.table_name)
            }
            _ => format!("UPDATE {} SET read = 1 WHERE id = ?", self.table_name),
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
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "UPDATE {} SET read = 1 WHERE notifiable_id = $1 AND read = 0",
                self.table_name
            ),
            _ => format!(
                "UPDATE {} SET read = 1 WHERE notifiable_id = ? AND read = 0",
                self.table_name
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
        let backend = self.db.get_database_backend();
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {} (id, notifiable_id, data, read, created_at) VALUES ($1, $2, $3, $4, $5)",
                self.table_name
            ),
            _ => format!(
                "INSERT INTO {} (id, notifiable_id, data, read, created_at) VALUES (?, ?, ?, ?, ?)",
                self.table_name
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

/// HTTP-backed webhook dispatcher with customizable client, timeouts, and payload builders.
#[cfg(feature = "http-client")]
#[derive(Clone)]
pub struct HttpWebhookChannel {
    client: reqwest::Client,
}

#[cfg(feature = "http-client")]
impl HttpWebhookChannel {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }

    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client }
    }

    pub fn with_timeout(timeout: std::time::Duration) -> Self {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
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
