use syathir_core::Result;
#[cfg(any(feature = "database", feature = "redis"))]
use syathir_core::SyathirError;

#[derive(Clone)]
enum OAuthStateBackend {
    Memory(
        std::sync::Arc<
            tokio::sync::RwLock<std::collections::HashMap<String, (String, std::time::Instant)>>,
        >,
    ),
    #[cfg(feature = "database")]
    Database {
        db: std::sync::Arc<syathir_orm::DatabaseConnection>,
        table_name: String,
    },
    #[cfg(feature = "redis")]
    Redis {
        conn: syathir_redis::SharedRedisConn,
        prefix: String,
    },
}

/// Server-side one-time OAuth state + PKCE verifier store with automatic expiry pruning.
/// Supports in-memory (dev), Database, and Redis backends for multi-node deployments.
#[derive(Clone)]
pub struct OAuthStateStore {
    backend: OAuthStateBackend,
}

impl Default for OAuthStateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl OAuthStateStore {
    pub fn new() -> Self {
        Self {
            backend: OAuthStateBackend::Memory(std::sync::Arc::new(tokio::sync::RwLock::new(
                std::collections::HashMap::new(),
            ))),
        }
    }

    /// Create a multi-node database-backed OAuth state store (auto-ensures `auth_oauth_states`).
    #[cfg(feature = "database")]
    pub async fn database(db: std::sync::Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        Self::database_with_options(db, true).await
    }

    /// Create a multi-node database-backed OAuth state store, optionally running DDL to ensure
    /// `auth_oauth_states`.
    #[cfg(feature = "database")]
    pub async fn database_with_options(
        db: std::sync::Arc<syathir_orm::DatabaseConnection>,
        ensure_table: bool,
    ) -> Result<Self> {
        let store = Self {
            backend: OAuthStateBackend::Database {
                db,
                table_name: syathir_core::env_or("AUTH_OAUTH_STATES_TABLE", "auth_oauth_states"),
            },
        };
        if ensure_table {
            store.ensure_table().await?;
        }
        Ok(store)
    }

    /// Create a multi-node Redis-backed OAuth state store.
    #[cfg(feature = "redis")]
    pub fn redis(url: &str) -> Result<Self> {
        let client = redis::Client::open(url).map_err(|e| {
            SyathirError::Config(format!("Invalid Redis URL for OAuthStateStore: {e}"))
        })?;
        let prefix =
            syathir_core::env_or("AUTH_OAUTH_STATE_REDIS_PREFIX", "syathir:auth:oauth_state");
        Ok(Self {
            backend: OAuthStateBackend::Redis {
                conn: syathir_redis::SharedRedisConn::new(client),
                prefix,
            },
        })
    }

    #[cfg(feature = "database")]
    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::ConnectionTrait;
        let OAuthStateBackend::Database { db, table_name } = &self.backend else {
            return Ok(());
        };
        let tbl = syathir_orm::validate_sql_ident(table_name)?;
        let backend = db.get_database_backend();
        let ddl = match backend {
            syathir_orm::DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {tbl} (\
                    state_key VARCHAR(255) PRIMARY KEY, \
                    code_verifier TEXT NOT NULL, \
                    expires_at_ms BIGINT NOT NULL, \
                    INDEX idx_{tbl}_expires (expires_at_ms)\
                )"
            ),
            _ => format!(
                "CREATE TABLE IF NOT EXISTS {tbl} (\
                    state_key TEXT PRIMARY KEY, \
                    code_verifier TEXT NOT NULL, \
                    expires_at_ms BIGINT NOT NULL\
                )"
            ),
        };
        db.execute_unprepared(&ddl)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        if backend != syathir_orm::DatabaseBackend::MySql {
            let idx_ddl =
                format!("CREATE INDEX IF NOT EXISTS idx_{tbl}_expires ON {tbl} (expires_at_ms)");
            db.execute_unprepared(&idx_ddl)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }

    /// Persist an OAuth state + PKCE verifier entry, returning an error if the backing store fails.
    pub async fn try_store(&self, state: &str, code_verifier: &str, ttl_secs: u64) -> Result<()> {
        let ttl = ttl_secs.max(60);
        match &self.backend {
            OAuthStateBackend::Memory(entries) => {
                let max_states = syathir_core::env_parse("AUTH_OAUTH_MAX_STATES", 10_000usize)
                    .unwrap_or(10_000)
                    .max(16);
                let now = std::time::Instant::now();
                let mut map = entries.write().await;
                if map.len() >= max_states {
                    map.retain(|_, (_, exp)| *exp > now);
                }
                if map.len() >= max_states {
                    let evict_count = (max_states / 10).max(1);
                    let mut by_exp: Vec<(String, std::time::Instant)> =
                        map.iter().map(|(k, (_, exp))| (k.clone(), *exp)).collect();
                    if evict_count < by_exp.len() {
                        by_exp.select_nth_unstable_by_key(evict_count, |(_, exp)| *exp);
                    }
                    for (k, _) in by_exp.into_iter().take(evict_count) {
                        map.remove(&k);
                    }
                }
                let expires_at = now
                    .checked_add(std::time::Duration::from_secs(ttl))
                    .or_else(|| now.checked_add(std::time::Duration::from_secs(86_400 * 365)))
                    .unwrap_or(now);
                map.insert(state.to_string(), (code_verifier.to_string(), expires_at));
                Ok(())
            }
            #[cfg(feature = "database")]
            OAuthStateBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name)?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let exp_ms = now_ms
                    .saturating_add(i64::try_from(ttl).unwrap_or(i64::MAX).saturating_mul(1000));
                let del_exp = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!("DELETE FROM {tbl} WHERE expires_at_ms <= ?"),
                )
                .into_owned();
                let _ = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        del_exp,
                        vec![now_ms.into()],
                    ))
                    .await;
                let raw_sql = match backend {
                    syathir_orm::DatabaseBackend::MySql => format!(
                        "REPLACE INTO {tbl} (state_key, code_verifier, expires_at_ms) VALUES (?, ?, ?)"
                    ),
                    _ => format!(
                        "INSERT INTO {tbl} (state_key, code_verifier, expires_at_ms) VALUES (?, ?, ?) \
                         ON CONFLICT (state_key) DO UPDATE SET code_verifier = EXCLUDED.code_verifier, expires_at_ms = EXCLUDED.expires_at_ms"
                    ),
                };
                let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql).into_owned();
                db.execute(Statement::from_sql_and_values(
                    backend,
                    sql,
                    vec![
                        state.to_string().into(),
                        code_verifier.to_string().into(),
                        exp_ms.into(),
                    ],
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
                Ok(())
            }
            #[cfg(feature = "redis")]
            OAuthStateBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let key = format!("{prefix}:{state}");
                conn.exec_with_retry(|mut c| {
                    let key = key.clone();
                    async move { c.set_ex::<_, _, ()>(key, code_verifier, ttl).await }
                })
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Redis OAuth state store failed: {e}"))
                })?;
                Ok(())
            }
        }
    }

    pub async fn store(&self, state: &str, code_verifier: &str, ttl_secs: u64) {
        if let Err(err) = self.try_store(state, code_verifier, ttl_secs).await {
            tracing::error!(error = %err, "Failed to persist OAuth state");
        }
    }

    /// Peek the value associated with an unexpired state key without consuming it.
    pub async fn peek(&self, state: &str) -> Option<String> {
        match &self.backend {
            OAuthStateBackend::Memory(entries) => {
                let now = std::time::Instant::now();
                let map = entries.read().await;
                map.get(state)
                    .filter(|(_, exp)| *exp > now)
                    .map(|(verifier, _)| verifier.clone())
            }
            #[cfg(feature = "database")]
            OAuthStateBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let sel_sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "SELECT code_verifier FROM {tbl} WHERE state_key = ? AND expires_at_ms > ?"
                    ),
                )
                .into_owned();
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sel_sql,
                        vec![state.to_string().into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                row.try_get::<String>("", "code_verifier").ok()
            }
            #[cfg(feature = "redis")]
            OAuthStateBackend::Redis { conn, prefix } => {
                let key = format!("{prefix}:{state}");
                conn.exec_with_retry(|mut c| {
                    let key = key.clone();
                    async move {
                        redis::cmd("GET")
                            .arg(&key)
                            .query_async::<Option<String>>(&mut c)
                            .await
                    }
                })
                .await
                .ok()
                .flatten()
            }
        }
    }

    pub async fn consume(&self, state: &str) -> Option<String> {
        match &self.backend {
            OAuthStateBackend::Memory(entries) => {
                let now = std::time::Instant::now();
                let mut map = entries.write().await;
                map.remove(state)
                    .and_then(|(verifier, exp)| (exp > now).then_some(verifier))
            }
            #[cfg(feature = "database")]
            OAuthStateBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let sel_sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "SELECT code_verifier FROM {tbl} WHERE state_key = ? AND expires_at_ms > ?"
                    ),
                )
                .into_owned();
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sel_sql,
                        vec![state.to_string().into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                let verifier: String = row.try_get("", "code_verifier").ok()?;
                let del_sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!("DELETE FROM {tbl} WHERE state_key = ?"),
                )
                .into_owned();
                let res = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        del_sql,
                        vec![state.to_string().into()],
                    ))
                    .await
                    .ok()?;
                if res.rows_affected() == 0 {
                    return None;
                }
                Some(verifier)
            }
            #[cfg(feature = "redis")]
            OAuthStateBackend::Redis { conn, prefix } => {
                let key = format!("{prefix}:{state}");
                conn.exec_no_retry(|mut c| {
                    let key = key.clone();
                    async move {
                        redis::cmd("GETDEL")
                            .arg(&key)
                            .query_async::<Option<String>>(&mut c)
                            .await
                    }
                })
                .await
                .ok()
                .flatten()
            }
        }
    }
}
