//! Audit Trail & Activity Logging.
//!
//! Provides compliance-ready change tracking (who changed what, old vs new values,
//! actor IP, action, timestamp) satisfying ISO 27001, GDPR, and financial regulations.

use chrono::Utc;
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement};
use crate::FromQueryResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};

/// Standard audit log record.
#[derive(Clone, Debug, Serialize, Deserialize, FromQueryResult)]
#[from_query_result(crate_path = "crate")]
pub struct AuditLog {
    pub id: i64,
    pub actor_id: Option<String>,
    pub actor_ip: Option<String>,
    pub action: String,
    pub auditable_type: String,
    pub auditable_id: String,
    pub old_values: Option<String>,
    pub new_values: Option<String>,
    pub created_at: String,
}

/// Trait implemented by models or entities that participate in automated audit logging.
pub trait Auditable {
    /// Type identifier for the model (e.g. "Product", "Order", "User").
    fn auditable_type() -> &'static str;

    /// Primary key or unique identifier string for the record.
    fn auditable_id(&self) -> String;
}

/// Central audit logging service.
///
/// Pass a transaction as `conn` to make the audit row atomic with the audited change.
///
/// ```no_run
/// # use syathir_orm::{AuditLogger, Db};
/// # async fn demo(db: Db) -> syathir_core::Result<()> {
/// let audit = AuditLogger::new();
/// audit.ensure_table(&db.conn).await?;
/// audit.record(
///     &db.conn,
///     Some("admin-42"),                       // actor_id
///     Some("192.168.1.50"),                   // actor_ip
///     "update",                               // action
///     "Product",                              // auditable_type
///     "prod_42",                              // auditable_id
///     Some(&serde_json::json!({ "price": 1200 })),
///     Some(&serde_json::json!({ "price": 990 })),
/// ).await?;
/// let history = audit.for_entity(&db.conn, "Product", "prod_42").await?;
/// # let _ = history; Ok(()) }
/// ```
#[derive(Clone, Default)]
pub struct AuditLogger;

impl AuditLogger {
    /// Create a new AuditLogger service.
    pub fn new() -> Self {
        Self
    }

    /// Ensure the `syathir_audit_logs` table exists across Postgres, MySQL, or SQLite.
    pub async fn ensure_table<C: ConnectionTrait>(&self, conn: &C) -> Result<()> {
        let backend = conn.get_database_backend();
        let ddl = match backend {
            DatabaseBackend::Postgres => {
                r#"CREATE TABLE IF NOT EXISTS syathir_audit_logs (
                    id BIGSERIAL PRIMARY KEY,
                    actor_id VARCHAR(128),
                    actor_ip VARCHAR(64),
                    action VARCHAR(64) NOT NULL,
                    auditable_type VARCHAR(128) NOT NULL,
                    auditable_id VARCHAR(128) NOT NULL,
                    old_values JSONB,
                    new_values JSONB,
                    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                );
                CREATE INDEX IF NOT EXISTS idx_audit_auditable ON syathir_audit_logs(auditable_type, auditable_id);
                CREATE INDEX IF NOT EXISTS idx_audit_actor ON syathir_audit_logs(actor_id);"#
            }
            DatabaseBackend::MySql => {
                r#"CREATE TABLE IF NOT EXISTS syathir_audit_logs (
                    id BIGINT AUTO_INCREMENT PRIMARY KEY,
                    actor_id VARCHAR(128),
                    actor_ip VARCHAR(64),
                    action VARCHAR(64) NOT NULL,
                    auditable_type VARCHAR(128) NOT NULL,
                    auditable_id VARCHAR(128) NOT NULL,
                    old_values JSON,
                    new_values JSON,
                    created_at DATETIME(6) NOT NULL,
                    INDEX idx_audit_auditable (auditable_type, auditable_id),
                    INDEX idx_audit_actor (actor_id)
                )"#
            }
            DatabaseBackend::Sqlite => {
                r#"CREATE TABLE IF NOT EXISTS syathir_audit_logs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    actor_id TEXT,
                    actor_ip TEXT,
                    action TEXT NOT NULL,
                    auditable_type TEXT NOT NULL,
                    auditable_id TEXT NOT NULL,
                    old_values TEXT,
                    new_values TEXT,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_audit_auditable ON syathir_audit_logs(auditable_type, auditable_id);
                CREATE INDEX IF NOT EXISTS idx_audit_actor ON syathir_audit_logs(actor_id);"#
            }
        };

        for stmt_str in ddl.split(';') {
            let trimmed = stmt_str.trim();
            if !trimmed.is_empty() {
                let stmt = Statement::from_string(backend, trimmed.to_string());
                conn.execute(stmt)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
            }
        }

        Ok(())
    }

    /// Record an audit event into the database within an active connection or transaction.
    #[allow(clippy::too_many_arguments)]
    pub async fn record<C: ConnectionTrait>(
        &self,
        conn: &C,
        actor_id: Option<&str>,
        actor_ip: Option<&str>,
        action: &str,
        auditable_type: &str,
        auditable_id: &str,
        old_values: Option<&Value>,
        new_values: Option<&Value>,
    ) -> Result<()> {
        let backend = conn.get_database_backend();
        // Postgres binds this as TEXT, so it is cast to TIMESTAMPTZ in SQL below.
        // MySQL DATETIME rejects RFC 3339 offsets, so it receives a naive UTC timestamp.
        let now_str = match backend {
            DatabaseBackend::MySql => Utc::now().format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
            _ => Utc::now().to_rfc3339(),
        };
        let old_str = old_values.map(|v| redact_sensitive_json(v).to_string());
        let new_str = new_values.map(|v| redact_sensitive_json(v).to_string());

        let sql = match backend {
            DatabaseBackend::Postgres => {
                "INSERT INTO syathir_audit_logs (actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7::jsonb, $8::timestamptz)"
            }
            DatabaseBackend::MySql | DatabaseBackend::Sqlite => {
                "INSERT INTO syathir_audit_logs (actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
            }
        };

        let values = vec![
            actor_id.map(|s| s.to_string()).into(),
            actor_ip.map(|s| s.to_string()).into(),
            action.to_string().into(),
            auditable_type.to_string().into(),
            auditable_id.to_string().into(),
            old_str.into(),
            new_str.into(),
            now_str.into(),
        ];

        let stmt = Statement::from_sql_and_values(backend, sql, values);
        conn.execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        Ok(())
    }

    /// Fetch audit history for a specific entity (capped at latest 500 entries to prevent OOM).
    pub async fn for_entity<C: ConnectionTrait>(
        &self,
        conn: &C,
        auditable_type: &str,
        auditable_id: &str,
    ) -> Result<Vec<AuditLog>> {
        let backend = conn.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => {
                "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values::text, new_values::text, created_at::text FROM syathir_audit_logs WHERE auditable_type = $1 AND auditable_id = $2 ORDER BY id DESC LIMIT 500"
            }
            DatabaseBackend::MySql => {
                "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, CAST(old_values AS CHAR) AS old_values, CAST(new_values AS CHAR) AS new_values, CAST(created_at AS CHAR) AS created_at FROM syathir_audit_logs WHERE auditable_type = ? AND auditable_id = ? ORDER BY id DESC LIMIT 500"
            }
            DatabaseBackend::Sqlite => {
                "SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at FROM syathir_audit_logs WHERE auditable_type = ? AND auditable_id = ? ORDER BY id DESC LIMIT 500"
            }
        };

        let values = vec![auditable_type.to_string().into(), auditable_id.to_string().into()];
        let stmt = Statement::from_sql_and_values(backend, sql, values);

        let rows = conn
            .query_all(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let logs: Result<Vec<AuditLog>> = rows
            .iter()
            .map(|r| {
                <AuditLog as crate::driver::FromQueryResult>::from_query_result(r, "")
                    .map_err(|e| SyathirError::Database(e.to_string()))
            })
            .collect();

        logs
    }
}

/// Recursively redact sensitive credential/secret keys before storing audit payloads.
fn redact_sensitive_json(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                let is_sensitive = lower.contains("password")
                    || lower.contains("secret")
                    || lower.contains("token")
                    || lower.contains("api_key")
                    || lower.contains("apikey")
                    || lower.contains("private_key")
                    || lower == "authorization"
                    || lower == "cookie"
                    || lower == "cvv"
                    || lower == "otp"
                    || lower == "pin";
                if is_sensitive {
                    out.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                } else {
                    out.insert(k.clone(), redact_sensitive_json(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_sensitive_json).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_audit_logger_lifecycle() {
        let db = Db::memory().await.unwrap();
        let logger = AuditLogger::new();

        logger.ensure_table(&db.conn).await.unwrap();

        // 1. Log create
        logger
            .record(
                &db.conn,
                Some("user_101"),
                Some("192.168.1.10"),
                "create",
                "Product",
                "prod_42",
                None,
                Some(&json!({ "name": "Mechanical Keyboard", "price": 1200000 })),
            )
            .await
            .unwrap();

        // 2. Log update
        logger
            .record(
                &db.conn,
                Some("user_101"),
                Some("192.168.1.10"),
                "update",
                "Product",
                "prod_42",
                Some(&json!({ "price": 1200000 })),
                Some(&json!({ "price": 990000 })),
            )
            .await
            .unwrap();

        // 3. Query history
        let history = logger.for_entity(&db.conn, "Product", "prod_42").await.unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].action, "update");
        assert_eq!(history[1].action, "create");
        assert_eq!(history[0].actor_id.as_deref(), Some("user_101"));
    }
}
