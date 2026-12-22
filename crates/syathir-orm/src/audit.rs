use crate::driver::{ConnectionTrait, DatabaseBackend, Statement};
use crate::FromQueryResult;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};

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

pub trait Auditable {
    fn auditable_type() -> &'static str;

    fn auditable_id(&self) -> String;
}

#[derive(Clone)]
pub struct AuditLogger {
    table_name: String,
    default_limit: u64,
    redacted_keys: Vec<String>,
    redaction_mask: String,
}

impl Default for AuditLogger {
    fn default() -> Self {
        Self::new()
    }
}

impl AuditLogger {
    pub fn new() -> Self {
        Self {
            table_name: syathir_core::env_or("AUDIT_LOG_TABLE", "syathir_audit_logs"),
            default_limit: syathir_core::env_parse("AUDIT_LOG_DEFAULT_LIMIT", 500u64)
                .unwrap_or(500)
                .max(1),
            redacted_keys: vec![
                "password".into(),
                "secret".into(),
                "token".into(),
                "api_key".into(),
                "apikey".into(),
                "private_key".into(),
                "authorization".into(),
                "cookie".into(),
                "cvv".into(),
                "otp".into(),
                "pin".into(),
            ],
            redaction_mask: "[REDACTED]".to_string(),
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub fn with_default_limit(mut self, limit: u64) -> Self {
        self.default_limit = limit.max(1);
        self
    }

    pub fn with_redacted_keys<I, S>(mut self, keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.redacted_keys = keys
            .into_iter()
            .map(|s| s.into().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self
    }

    pub fn with_redaction_mask(mut self, mask: impl Into<String>) -> Self {
        self.redaction_mask = mask.into();
        self
    }

    fn validated_table(&self) -> Result<String> {
        Ok(crate::validate_sql_ident(&self.table_name)?.to_string())
    }

    pub async fn ensure_table<C: ConnectionTrait>(&self, conn: &C) -> Result<()> {
        let table = self.validated_table()?;
        let backend = conn.get_database_backend();
        let ddl = match backend {
            DatabaseBackend::Postgres => {
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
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
                    CREATE INDEX IF NOT EXISTS idx_{table}_auditable ON {table}(auditable_type, auditable_id);
                    CREATE INDEX IF NOT EXISTS idx_{table}_actor ON {table}(actor_id);"
                )
            }
            DatabaseBackend::MySql => {
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        id BIGINT AUTO_INCREMENT PRIMARY KEY,
                        actor_id VARCHAR(128),
                        actor_ip VARCHAR(64),
                        action VARCHAR(64) NOT NULL,
                        auditable_type VARCHAR(128) NOT NULL,
                        auditable_id VARCHAR(128) NOT NULL,
                        old_values JSON,
                        new_values JSON,
                        created_at DATETIME(6) NOT NULL,
                        INDEX idx_{table}_auditable (auditable_type, auditable_id),
                        INDEX idx_{table}_actor (actor_id)
                    )"
                )
            }
            DatabaseBackend::Sqlite => {
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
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
                    CREATE INDEX IF NOT EXISTS idx_{table}_auditable ON {table}(auditable_type, auditable_id);
                    CREATE INDEX IF NOT EXISTS idx_{table}_actor ON {table}(actor_id);"
                )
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
}

#[derive(Debug, Clone, Copy)]
pub struct AuditEntry<'a> {
    pub actor_id: Option<&'a str>,
    pub actor_ip: Option<&'a str>,
    pub action: &'a str,
    pub auditable_type: &'a str,
    pub auditable_id: &'a str,
    pub old_values: Option<&'a Value>,
    pub new_values: Option<&'a Value>,
}

impl AuditLogger {
    pub async fn record<C: ConnectionTrait>(&self, conn: &C, entry: AuditEntry<'_>) -> Result<()> {
        let table = self.validated_table()?;
        let backend = conn.get_database_backend();

        let now_str = match backend {
            DatabaseBackend::MySql => Utc::now().format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
            _ => Utc::now().to_rfc3339(),
        };
        let old_str = entry.old_values.map(|v| {
            redact_sensitive_json_with(v, &self.redacted_keys, &self.redaction_mask).to_string()
        });
        let new_str = entry.new_values.map(|v| {
            redact_sensitive_json_with(v, &self.redacted_keys, &self.redaction_mask).to_string()
        });

        let sql = match backend {
            DatabaseBackend::Postgres => {
                format!("INSERT INTO {table} (actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at) VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7::jsonb, $8::timestamptz)")
            }
            DatabaseBackend::MySql | DatabaseBackend::Sqlite => {
                format!("INSERT INTO {table} (actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            }
        };

        let values = vec![
            entry.actor_id.map(|s| s.to_string()).into(),
            entry.actor_ip.map(|s| s.to_string()).into(),
            entry.action.to_string().into(),
            entry.auditable_type.to_string().into(),
            entry.auditable_id.to_string().into(),
            old_str.into(),
            new_str.into(),
            now_str.into(),
        ];

        let stmt = Statement::from_sql_and_values(backend, &sql, values);
        conn.execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        Ok(())
    }

    pub async fn for_entity<C: ConnectionTrait>(
        &self,
        conn: &C,
        auditable_type: &str,
        auditable_id: &str,
    ) -> Result<Vec<AuditLog>> {
        self.for_entity_limited(conn, auditable_type, auditable_id, self.default_limit)
            .await
    }

    pub async fn for_entity_limited<C: ConnectionTrait>(
        &self,
        conn: &C,
        auditable_type: &str,
        auditable_id: &str,
        limit: u64,
    ) -> Result<Vec<AuditLog>> {
        let table = self.validated_table()?;
        let limit = limit.max(1);
        let backend = conn.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => {
                format!("SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values::text, new_values::text, created_at::text FROM {table} WHERE auditable_type = $1 AND auditable_id = $2 ORDER BY id DESC LIMIT {limit}")
            }
            DatabaseBackend::MySql => {
                format!("SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, CAST(old_values AS CHAR) AS old_values, CAST(new_values AS CHAR) AS new_values, CAST(created_at AS CHAR) AS created_at FROM {table} WHERE auditable_type = ? AND auditable_id = ? ORDER BY id DESC LIMIT {limit}")
            }
            DatabaseBackend::Sqlite => {
                format!("SELECT id, actor_id, actor_ip, action, auditable_type, auditable_id, old_values, new_values, created_at FROM {table} WHERE auditable_type = ? AND auditable_id = ? ORDER BY id DESC LIMIT {limit}")
            }
        };

        let values = vec![
            auditable_type.to_string().into(),
            auditable_id.to_string().into(),
        ];
        let stmt = Statement::from_sql_and_values(backend, &sql, values);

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

fn redact_sensitive_json_with(val: &Value, keys: &[String], mask: &str) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                let is_sensitive = keys.iter().any(|pat| {
                    if matches!(
                        pat.as_str(),
                        "authorization" | "cookie" | "cvv" | "otp" | "pin"
                    ) {
                        lower == *pat
                    } else {
                        lower.contains(pat.as_str())
                    }
                });
                if is_sensitive {
                    out.insert(k.clone(), Value::String(mask.to_string()));
                } else {
                    out.insert(k.clone(), redact_sensitive_json_with(v, keys, mask));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| redact_sensitive_json_with(item, keys, mask))
                .collect(),
        ),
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

        logger
            .record(
                &db.conn,
                AuditEntry {
                    actor_id: Some("user_101"),
                    actor_ip: Some("192.0.2.10"),
                    action: "create",
                    auditable_type: "Product",
                    auditable_id: "prod_42",
                    old_values: None,
                    new_values: Some(&json!({ "name": "Mechanical Keyboard", "price": 1200000 })),
                },
            )
            .await
            .unwrap();

        logger
            .record(
                &db.conn,
                AuditEntry {
                    actor_id: Some("user_101"),
                    actor_ip: Some("192.0.2.10"),
                    action: "update",
                    auditable_type: "Product",
                    auditable_id: "prod_42",
                    old_values: Some(&json!({ "price": 1200000 })),
                    new_values: Some(&json!({ "price": 990000 })),
                },
            )
            .await
            .unwrap();

        let history = logger
            .for_entity(&db.conn, "Product", "prod_42")
            .await
            .unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].action, "update");
        assert_eq!(history[1].action, "create");
        assert_eq!(history[0].actor_id.as_deref(), Some("user_101"));
    }
}
