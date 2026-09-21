//! Notifications — multi-channel notify.
//!
//! Channels: mail + database (log/memory/sql). Apps plug extra channels.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use syathir_core::{Result, SyathirError};
use syathir_mail::{Mail, Mailable, Message};
use tokio::sync::RwLock;

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Who can receive notifications.
pub trait Notifiable: Send + Sync {
    fn route_notification_for_mail(&self) -> Option<String>;
    fn key(&self) -> String;
}

/// A notification that may fan out to channels.
#[async_trait]
pub trait Notification: Send + Sync {
    fn via(&self) -> Vec<Channel>;

    async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
        let _ = notifiable;
        Ok(None)
    }

    async fn to_database(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
        let _ = notifiable;
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Mail,
    Database,
}

/// Stored database notification row.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DatabaseNotification {
    pub id: String,
    pub notifiable_id: String,
    pub data: Value,
    pub read: bool,
    pub created_at: i64,
}

impl DatabaseNotification {
    pub fn new(notifiable_id: impl Into<String>, data: Value) -> Self {
        Self {
            id: format!("notif-{}", uuid::Uuid::new_v4()),
            notifiable_id: notifiable_id.into(),
            data,
            read: false,
            created_at: current_timestamp_ms() as i64,
        }
    }
}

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

/// Production SQL-backed database notification channel via SeaORM.
#[cfg(feature = "database-channel")]
#[derive(Clone, Debug)]
pub struct SqlDatabaseChannel {
    db: sea_orm::DatabaseConnection,
    table_name: String,
}

#[cfg(feature = "database-channel")]
impl SqlDatabaseChannel {
    pub fn new(db: sea_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: "_syathir_notifications".into(),
        }
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    /// Automatically ensure the notification table and indexes exist.
    pub async fn ensure_table(&self) -> Result<()> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();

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
            .map_err(|e| SyathirError::Database(format!("Failed to create notification table: {e}")))?;

        let index_sql = format!(
            "CREATE INDEX IF NOT EXISTS idx_{}_notifiable ON {}(notifiable_id, read, created_at)",
            self.table_name, self.table_name
        );
        let _ = self.db.execute(Statement::from_string(backend, index_sql)).await;

        Ok(())
    }

    /// Fetch notifications for a user, ordered from newest to oldest.
    pub async fn for_user(&self, notifiable_id: &str, limit: u64) -> Result<Vec<DatabaseNotification>> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!(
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

        let rows = self
            .db
            .query_all(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to query notifications: {e}")))?;

        let mut results = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.try_get("", "id").map_err(|e| SyathirError::Database(e.to_string()))?;
            let notifiable_id: String = row.try_get("", "notifiable_id").map_err(|e| SyathirError::Database(e.to_string()))?;
            let data_str: String = row.try_get("", "data").map_err(|e| SyathirError::Database(e.to_string()))?;
            let read_val: i32 = row.try_get("", "read").map_err(|e| SyathirError::Database(e.to_string()))?;
            let created_at: i64 = row.try_get("", "created_at").map_err(|e| SyathirError::Database(e.to_string()))?;

            let data = serde_json::from_str(&data_str).unwrap_or(Value::Null);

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

    /// Fetch unread notifications for a user, ordered from newest to oldest.
    pub async fn unread_for_user(&self, notifiable_id: &str, limit: u64) -> Result<Vec<DatabaseNotification>> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!(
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

        let rows = self
            .db
            .query_all(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to query unread notifications: {e}")))?;

        let mut results = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.try_get("", "id").map_err(|e| SyathirError::Database(e.to_string()))?;
            let notifiable_id: String = row.try_get("", "notifiable_id").map_err(|e| SyathirError::Database(e.to_string()))?;
            let data_str: String = row.try_get("", "data").map_err(|e| SyathirError::Database(e.to_string()))?;
            let read_val: i32 = row.try_get("", "read").map_err(|e| SyathirError::Database(e.to_string()))?;
            let created_at: i64 = row.try_get("", "created_at").map_err(|e| SyathirError::Database(e.to_string()))?;

            let data = serde_json::from_str(&data_str).unwrap_or(Value::Null);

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

    /// Count unread notifications for a user.
    pub async fn unread_count(&self, notifiable_id: &str) -> Result<u64> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!(
                "SELECT COUNT(*) as count FROM {} WHERE notifiable_id = $1 AND read = 0",
                self.table_name
            ),
            _ => format!(
                "SELECT COUNT(*) as count FROM {} WHERE notifiable_id = ? AND read = 0",
                self.table_name
            ),
        };

        let stmt = Statement::from_sql_and_values(
            backend,
            sql,
            [notifiable_id.to_string().into()],
        );

        let row = self
            .db
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to count unread notifications: {e}")))?
            .ok_or_else(|| SyathirError::Database("Empty count query result".into()))?;

        let count: i64 = row.try_get("", "count").map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(count as u64)
    }

    /// Mark a notification as read by ID.
    pub async fn mark_as_read(&self, id: &str) -> Result<()> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!(
                "UPDATE {} SET read = 1 WHERE id = $1",
                self.table_name
            ),
            _ => format!(
                "UPDATE {} SET read = 1 WHERE id = ?",
                self.table_name
            ),
        };

        let stmt = Statement::from_sql_and_values(backend, sql, [id.to_string().into()]);
        self.db.execute(stmt).await.map_err(|e| SyathirError::Database(format!("Failed to mark notification as read: {e}")))?;
        Ok(())
    }

    /// Mark all notifications as read for a given user.
    pub async fn mark_all_as_read(&self, notifiable_id: &str) -> Result<()> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!(
                "UPDATE {} SET read = 1 WHERE notifiable_id = $1 AND read = 0",
                self.table_name
            ),
            _ => format!(
                "UPDATE {} SET read = 1 WHERE notifiable_id = ? AND read = 0",
                self.table_name
            ),
        };

        let stmt = Statement::from_sql_and_values(backend, sql, [notifiable_id.to_string().into()]);
        self.db.execute(stmt).await.map_err(|e| SyathirError::Database(format!("Failed to mark all notifications as read: {e}")))?;
        Ok(())
    }
}

#[cfg(feature = "database-channel")]
#[async_trait]
impl DatabaseChannel for SqlDatabaseChannel {
    async fn store(&self, row: DatabaseNotification) -> Result<()> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let sql = match backend {
            sea_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {} (id, notifiable_id, data, read, created_at) VALUES ($1, $2, $3, $4, $5)",
                self.table_name
            ),
            _ => format!(
                "INSERT INTO {} (id, notifiable_id, data, read, created_at) VALUES (?, ?, ?, ?, ?)",
                self.table_name
            ),
        };

        let data_str = serde_json::to_string(&row.data)
            .unwrap_or_else(|_| "{}".to_string());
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

        self.db
            .execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to store database notification: {e}")))?;
        Ok(())
    }
}

/// Dispatcher — `Notification::send(user, n)`.
#[derive(Clone)]
pub struct Notifier {
    mail: Option<Mail>,
    database: Option<Arc<dyn DatabaseChannel>>,
}

impl Notifier {
    pub fn new() -> Self {
        Self {
            mail: Some(Mail::log()),
            database: Some(Arc::new(LogDatabase)),
        }
    }

    pub fn with_mail(mut self, mail: Mail) -> Self {
        self.mail = Some(mail);
        self
    }

    pub fn with_database(mut self, db: Arc<dyn DatabaseChannel>) -> Self {
        self.database = Some(db);
        self
    }

    #[cfg(feature = "database-channel")]
    pub fn with_sql_database(mut self, db: sea_orm::DatabaseConnection) -> Self {
        self.database = Some(Arc::new(SqlDatabaseChannel::new(db)));
        self
    }

    pub async fn send<N: Notification>(&self, notifiable: &dyn Notifiable, n: N) -> Result<()> {
        for channel in n.via() {
            match channel {
                Channel::Mail => {
                    if let Some(mail) = &self.mail {
                        if let Some(msg) = n.to_mail(notifiable).await? {
                            mail.raw(msg).await?;
                        }
                    }
                }
                Channel::Database => {
                    if let Some(db) = &self.database {
                        let data = n
                            .to_database(notifiable)
                            .await?
                            .unwrap_or_else(|| json!({}));
                        db.store(DatabaseNotification::new(notifiable.key(), data))
                            .await?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Default for Notifier {
    fn default() -> Self {
        Self::new()
    }
}

/// Wrap a [`Message`] as a one-off mailable (used internally / apps).
pub struct RawMail(pub Message);

#[async_trait]
impl Mailable for RawMail {
    async fn envelope(&self) -> Result<Message> {
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syathir_mail::MemoryMailer;

    struct User {
        id: i64,
        email: String,
    }

    impl Notifiable for User {
        fn route_notification_for_mail(&self) -> Option<String> {
            Some(self.email.clone())
        }
        fn key(&self) -> String {
            self.id.to_string()
        }
    }

    struct InvoicePaid {
        amount: i64,
    }

    #[async_trait]
    impl Notification for InvoicePaid {
        fn via(&self) -> Vec<Channel> {
            vec![Channel::Mail, Channel::Database]
        }

        async fn to_mail(&self, notifiable: &dyn Notifiable) -> Result<Option<Message>> {
            let to = notifiable.route_notification_for_mail().unwrap();
            Ok(Some(
                Message::to(to)
                    .subject("Invoice paid")
                    .body(format!("Amount: {}", self.amount)),
            ))
        }

        async fn to_database(&self, notifiable: &dyn Notifiable) -> Result<Option<Value>> {
            let _ = notifiable;
            Ok(Some(json!({ "amount": self.amount, "type": "invoice_paid" })))
        }
    }

    #[tokio::test]
    async fn fans_out_mail_and_database() {
        let mail_store = MemoryMailer::new();
        let db_store = MemoryDatabase::new();
        let notifier = Notifier::new()
            .with_mail(Mail::memory(mail_store.clone()))
            .with_database(db_store.clone());

        let user = User {
            id: 7,
            email: "u@x.com".into(),
        };
        notifier
            .send(&user, InvoicePaid { amount: 4200 })
            .await
            .unwrap();

        assert!(mail_store.assert_sent_to("u@x.com").await);
        let rows = db_store.for_user("7").await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].data["amount"], 4200);
    }

    #[tokio::test]
    async fn test_memory_database_unread_and_mark_as_read() {
        let db = MemoryDatabase::new();
        let notif1 = DatabaseNotification::new("user-1", json!({"event": "welcome"}));
        let id1 = notif1.id.clone();
        let notif2 = DatabaseNotification::new("user-1", json!({"event": "promo"}));

        db.store(notif1).await.unwrap();
        db.store(notif2).await.unwrap();

        assert_eq!(db.for_user("user-1").await.len(), 2);
        assert_eq!(db.unread_for_user("user-1").await.len(), 2);

        assert!(db.mark_as_read(&id1).await);
        assert_eq!(db.unread_for_user("user-1").await.len(), 1);
    }

    #[cfg(feature = "database-channel")]
    #[tokio::test]
    async fn test_sql_database_channel_crud_and_counts() {
        let db_conn = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let channel = SqlDatabaseChannel::new(db_conn.conn);
        channel.ensure_table().await.unwrap();

        let notif1 = DatabaseNotification::new("user-42", json!({"title": "Order Placed"}));
        let id1 = notif1.id.clone();
        let notif2 = DatabaseNotification::new("user-42", json!({"title": "Order Shipped"}));

        channel.store(notif1).await.unwrap();
        channel.store(notif2).await.unwrap();

        let all = channel.for_user("user-42", 10).await.unwrap();
        assert_eq!(all.len(), 2);

        let unread_count = channel.unread_count("user-42").await.unwrap();
        assert_eq!(unread_count, 2);

        channel.mark_as_read(&id1).await.unwrap();
        let unread = channel.unread_for_user("user-42", 10).await.unwrap();
        assert_eq!(unread.len(), 1);
        assert_eq!(channel.unread_count("user-42").await.unwrap(), 1);

        channel.mark_all_as_read("user-42").await.unwrap();
        assert_eq!(channel.unread_count("user-42").await.unwrap(), 0);
    }
}
