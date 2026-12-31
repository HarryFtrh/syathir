use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use syathir_core::Result;
#[cfg(any(feature = "database-notification", feature = "http-client"))]
use syathir_core::SyathirError;
use tokio::sync::RwLock;

use crate::notify::notification::{DatabaseNotification, Notifiable};

/// Trait defining `DatabaseChannel` behavior for channels.
#[async_trait]
pub trait DatabaseChannel: Send + Sync {
    async fn store(&self, row: DatabaseNotification) -> Result<()>;
}

/// `MemoryDatabase` type for channels.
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

    /// Admin/internal helper that marks a notification read by ID without checking ownership.
    /// For user-facing endpoints, prefer [`Self::mark_as_read_for_user`] to prevent IDOR.
    pub async fn mark_as_read(&self, id: &str) -> bool {
        let mut rows = self.rows.write().await;
        if let Some(row) = rows.iter_mut().find(|r| r.id == id) {
            row.read = true;
            true
        } else {
            false
        }
    }

    /// Marks a notification as read only if it belongs to `notifiable_id` (IDOR-safe).
    pub async fn mark_as_read_for_user(&self, id: &str, notifiable_id: &str) -> bool {
        let mut rows = self.rows.write().await;
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.id == id && r.notifiable_id == notifiable_id)
        {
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
        const MAX_MEMORY_NOTIFICATIONS: usize = 10_000;
        let mut rows = self.rows.write().await;
        if rows.len() >= MAX_MEMORY_NOTIFICATIONS {
            let overflow = rows.len() + 1 - MAX_MEMORY_NOTIFICATIONS;
            rows.drain(0..overflow);
        }
        rows.push(row);
        Ok(())
    }
}

/// `LogDatabase` type for channels.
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

/// `SqlDatabaseChannel` type for channels.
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
                    `read` INTEGER NOT NULL DEFAULT 0,
                    created_at BIGINT NOT NULL,
                    INDEX idx_{0}_notifiable (notifiable_id, `read`, created_at)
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
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql = format!(
            "SELECT id, notifiable_id, data, {read_col}, created_at FROM {table} WHERE notifiable_id = ? ORDER BY created_at DESC LIMIT ?"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let stmt = Statement::from_sql_and_values(
            backend,
            sql.as_ref(),
            [
                notifiable_id.to_string().into(),
                i64::try_from(limit.max(1)).unwrap_or(i64::MAX).into(),
            ],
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
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql = format!(
            "SELECT id, notifiable_id, data, {read_col}, created_at FROM {table} WHERE notifiable_id = ? AND {read_col} = 0 ORDER BY created_at DESC LIMIT ?"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let stmt = Statement::from_sql_and_values(
            backend,
            sql.as_ref(),
            [
                notifiable_id.to_string().into(),
                i64::try_from(limit.max(1)).unwrap_or(i64::MAX).into(),
            ],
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
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql = format!(
            "SELECT COUNT(*) as count FROM {table} WHERE notifiable_id = ? AND {read_col} = 0"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let stmt = Statement::from_sql_and_values(
            backend,
            sql.as_ref(),
            [notifiable_id.to_string().into()],
        );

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

    /// Admin/internal helper that marks a notification read by ID without checking ownership.
    /// For user-facing endpoints, prefer [`Self::mark_as_read_for_user`] to prevent IDOR.
    pub async fn mark_as_read(&self, id: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql = format!("UPDATE {table} SET {read_col} = 1 WHERE id = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let stmt = Statement::from_sql_and_values(backend, sql.as_ref(), [id.to_string().into()]);
        self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to mark notification as read: {e}"))
        })?;
        Ok(())
    }

    /// Marks a notification as read only if it belongs to `notifiable_id` (IDOR-safe).
    /// Returns `Ok(true)` if a matching notification was updated, `Ok(false)` otherwise.
    pub async fn mark_as_read_for_user(&self, id: &str, notifiable_id: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql =
            format!("UPDATE {table} SET {read_col} = 1 WHERE id = ? AND notifiable_id = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let stmt = Statement::from_sql_and_values(
            backend,
            sql.as_ref(),
            [id.to_string().into(), notifiable_id.to_string().into()],
        );
        let res = self.db.execute(stmt).await.map_err(|e| {
            SyathirError::Database(format!("Failed to mark notification as read: {e}"))
        })?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn mark_all_as_read(&self, notifiable_id: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql =
            format!("UPDATE {table} SET {read_col} = 1 WHERE notifiable_id = ? AND {read_col} = 0");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let stmt = Statement::from_sql_and_values(
            backend,
            sql.as_ref(),
            [notifiable_id.to_string().into()],
        );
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
        let read_col = if backend == syathir_orm::DatabaseBackend::MySql {
            "`read`"
        } else {
            "read"
        };
        let raw_sql = format!(
            "INSERT INTO {table} (id, notifiable_id, data, {read_col}, created_at) VALUES (?, ?, ?, ?, ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let data_str = serde_json::to_string(&row.data).map_err(|e| {
            SyathirError::Internal(format!("Failed to serialize notification data: {e}"))
        })?;
        let read_val = i32::from(row.read);

        let stmt = Statement::from_sql_and_values(
            backend,
            sql.as_ref(),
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
fn parse_notification_rows(
    rows: Vec<syathir_orm::QueryResult>,
) -> Result<Vec<DatabaseNotification>> {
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

mod broadcast;
#[cfg(feature = "http-client")]
mod messaging;
mod webhook;

pub use broadcast::*;
#[cfg(feature = "http-client")]
pub use messaging::*;
pub use webhook::*;
