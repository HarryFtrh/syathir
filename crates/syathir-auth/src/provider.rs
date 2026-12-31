use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::Result;
use tokio::sync::RwLock;

use crate::User;

/// `Credentials` type for provider.
#[derive(Clone, Deserialize, Serialize)]
pub struct Credentials {
    pub email: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("email", &self.email)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// Event or record entry `UserRecord` for provider.
#[derive(Clone)]
pub struct UserRecord {
    pub user: User,

    pub(crate) password: String,
}

impl UserRecord {
    pub fn new(user: User, password: impl Into<String>) -> Self {
        Self {
            user,
            password: password.into(),
        }
    }

    pub fn password(&self) -> &str {
        &self.password
    }
}

/// Trait defining `UserProvider` behavior for provider.
#[async_trait]
pub trait UserProvider: Send + Sync {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>>;
    async fn find_by_id(&self, id: i64) -> Result<Option<User>>;

    async fn verify_password(&self, record: &UserRecord, password: &str) -> Result<bool> {
        Ok(
            crate::hasher::verify_password_async(record.password.clone(), password.to_string())
                .await,
        )
    }

    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        let _ = (email, new_password_hash);
        Ok(false)
    }

    async fn create_user(
        &self,
        name: &str,
        email: &str,
        password_hash: &str,
    ) -> Result<Option<User>> {
        let _ = (name, email, password_hash);
        Ok(None)
    }

    async fn mark_email_verified(&self, email: &str) -> Result<bool> {
        let _ = email;
        Ok(false)
    }
}

pub fn constant_time_compare(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    use subtle::ConstantTimeEq;

    let hash_a = Sha256::digest(a.as_bytes());
    let hash_b = Sha256::digest(b.as_bytes());

    let hashes_equal = hash_a.ct_eq(&hash_b);
    let lens_equal = (a.len() as u64).ct_eq(&(b.len() as u64));

    (hashes_equal & lens_equal).into()
}

#[derive(Default)]
struct MemoryUsersInner {
    by_email: HashMap<String, UserRecord>,
    by_id: HashMap<i64, User>,
}

/// `MemoryUserProvider` type for provider.
#[derive(Clone, Default)]
pub struct MemoryUserProvider {
    inner: Arc<RwLock<MemoryUsersInner>>,
}

impl MemoryUserProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_users(users: impl IntoIterator<Item = (User, impl Into<String>)>) -> Self {
        let mut by_email = HashMap::new();
        let mut by_id = HashMap::new();
        for (user, password) in users {
            by_id.insert(user.id, user.clone());
            by_email.insert(
                user.email.trim().to_lowercase(),
                UserRecord {
                    user,
                    password: password.into(),
                },
            );
        }
        Self {
            inner: Arc::new(RwLock::new(MemoryUsersInner { by_email, by_id })),
        }
    }

    pub async fn insert(&self, user: User, password: impl Into<String>) {
        let email_key = user.email.trim().to_lowercase();
        let id = user.id;
        let record = UserRecord {
            user: user.clone(),
            password: password.into(),
        };
        let mut inner = self.inner.write().await;
        inner.by_email.insert(email_key, record);
        inner.by_id.insert(id, user);
    }

    pub async fn count(&self) -> usize {
        self.inner.read().await.by_id.len()
    }
}

#[async_trait]
impl UserProvider for MemoryUserProvider {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>> {
        let key = email.trim().to_lowercase();
        Ok(self.inner.read().await.by_email.get(&key).cloned())
    }

    async fn find_by_id(&self, id: i64) -> Result<Option<User>> {
        Ok(self.inner.read().await.by_id.get(&id).cloned())
    }

    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        let key = email.trim().to_lowercase();
        let mut inner = self.inner.write().await;
        if let Some(record) = inner.by_email.get_mut(&key) {
            record.password = new_password_hash.to_string();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn create_user(
        &self,
        name: &str,
        email: &str,
        password_hash: &str,
    ) -> Result<Option<User>> {
        let key = email.trim().to_lowercase();
        let mut inner = self.inner.write().await;
        if inner.by_email.contains_key(&key) {
            return Err(syathir_core::SyathirError::Validation(
                "Email is already registered".into(),
            ));
        }
        let next_id = inner.by_id.keys().copied().max().unwrap_or(0) + 1;
        let user = User::new(next_id, key.clone(), name.trim());
        inner.by_id.insert(next_id, user.clone());
        inner.by_email.insert(
            key,
            UserRecord {
                user: user.clone(),
                password: password_hash.to_string(),
            },
        );
        Ok(Some(user))
    }

    async fn mark_email_verified(&self, email: &str) -> Result<bool> {
        let key = email.trim().to_lowercase();
        let mut inner = self.inner.write().await;
        let uid = if let Some(record) = inner.by_email.get_mut(&key) {
            let now = chrono::Utc::now();
            record.user.email_verified_at = Some(now);
            Some((record.user.id, now))
        } else {
            None
        };
        if let Some((uid, now)) = uid {
            if let Some(u) = inner.by_id.get_mut(&uid) {
                u.email_verified_at = Some(now);
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[cfg(feature = "database")]
pub const DEFAULT_USER_TABLE: &str = "users";

/// `DatabaseUserProvider` type for provider.
#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseUserProvider {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
    id_column: String,
    email_column: String,
    name_column: String,
    password_column: String,
    role_column: String,
    is_active_column: String,
    default_role: String,
    soft_delete_column: Option<String>,
}

#[cfg(feature = "database")]
impl DatabaseUserProvider {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_USER_TABLE.to_string(),
            id_column: "id".to_string(),
            email_column: "email".to_string(),
            name_column: "name".to_string(),
            password_column: "password".to_string(),
            role_column: "role".to_string(),
            is_active_column: "is_active".to_string(),
            default_role: "user".to_string(),
            soft_delete_column: None,
        }
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    pub fn with_default_role(mut self, role: impl Into<String>) -> Self {
        self.default_role = role.into();
        self
    }

    pub fn with_soft_delete_column(mut self, col: impl Into<String>) -> Self {
        self.soft_delete_column = Some(col.into());
        self
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_columns(
        mut self,
        id_col: impl Into<String>,
        email_col: impl Into<String>,
        name_col: impl Into<String>,
        password_col: impl Into<String>,
        role_col: impl Into<String>,
        is_active_col: impl Into<String>,
    ) -> Self {
        self.id_column = id_col.into();
        self.email_column = email_col.into();
        self.name_column = name_col.into();
        self.password_column = password_col.into();
        self.role_column = role_col.into();
        self.is_active_column = is_active_col.into();
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let id_col = syathir_orm::validate_sql_ident(&self.id_column)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let name_col = syathir_orm::validate_sql_ident(&self.name_column)?;
        let password_col = syathir_orm::validate_sql_ident(&self.password_column)?;
        let role_col = syathir_orm::validate_sql_ident(&self.role_column)?;
        let is_active_col = syathir_orm::validate_sql_ident(&self.is_active_column)?;
        let trimmed_role = self.default_role.trim();
        let default_role_sql = if trimmed_role.is_empty() {
            "user".to_string()
        } else {
            if trimmed_role.len() > 64
                || !trimmed_role
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
            {
                return Err(syathir_core::SyathirError::Validation(format!(
                    "Invalid default_role '{trimmed_role}': only ASCII alphanumeric, '_', '-', ':' allowed"
                )));
            }
            trimmed_role.to_string()
        };

        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {id_col} BIGSERIAL PRIMARY KEY,
                    {email_col} VARCHAR(255) NOT NULL UNIQUE,
                    {name_col} VARCHAR(255) NOT NULL,
                    {password_col} VARCHAR(255) NOT NULL,
                    {role_col} VARCHAR(64) NOT NULL DEFAULT '{default_role_sql}',
                    {is_active_col} BOOLEAN NOT NULL DEFAULT TRUE,
                    email_verified_at TIMESTAMPTZ NULL
                )"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {id_col} BIGINT AUTO_INCREMENT PRIMARY KEY,
                    {email_col} VARCHAR(255) NOT NULL UNIQUE,
                    {name_col} VARCHAR(255) NOT NULL,
                    {password_col} VARCHAR(255) NOT NULL,
                    {role_col} VARCHAR(64) NOT NULL DEFAULT '{default_role_sql}',
                    {is_active_col} BOOLEAN NOT NULL DEFAULT TRUE,
                    email_verified_at DATETIME NULL
                )"
            ),
            _ => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {id_col} INTEGER PRIMARY KEY AUTOINCREMENT,
                    {email_col} TEXT NOT NULL UNIQUE,
                    {name_col} TEXT NOT NULL,
                    {password_col} TEXT NOT NULL,
                    {role_col} TEXT NOT NULL DEFAULT '{default_role_sql}',
                    {is_active_col} INTEGER NOT NULL DEFAULT 1,
                    email_verified_at TEXT NULL
                )"
            ),
        };

        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Failed to create {table} table: {e}"))
            })?;

        Ok(())
    }
}

#[cfg(feature = "database")]
fn decode_email_verified_at(
    row: &syathir_orm::QueryResult,
) -> Option<chrono::DateTime<chrono::Utc>> {
    if let Ok(Some(dt)) =
        row.try_get::<Option<chrono::DateTime<chrono::Utc>>>("", "email_verified_at")
    {
        return Some(dt);
    }
    if let Ok(Some(ndt)) = row.try_get::<Option<chrono::NaiveDateTime>>("", "email_verified_at") {
        return Some(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
            ndt,
            chrono::Utc,
        ));
    }
    if let Ok(Some(s)) = row.try_get::<Option<String>>("", "email_verified_at") {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.with_timezone(&chrono::Utc));
        }
        if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S")
            .or_else(|_| chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f"))
        {
            return Some(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
                ndt,
                chrono::Utc,
            ));
        }
    }
    None
}

#[cfg(feature = "database")]
fn decode_is_active(row: &syathir_orm::QueryResult, col: &str) -> bool {
    if let Ok(b) = row.try_get::<bool>("", col) {
        b
    } else if let Ok(i) = row.try_get::<i64>("", col) {
        i != 0
    } else if let Ok(i) = row.try_get::<i32>("", col) {
        i != 0
    } else if let Ok(i) = row.try_get::<i16>("", col) {
        i != 0
    } else if let Ok(i) = row.try_get::<i8>("", col) {
        i != 0
    } else {
        false
    }
}

#[cfg(feature = "database")]
#[async_trait]
impl UserProvider for DatabaseUserProvider {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let id_col = syathir_orm::validate_sql_ident(&self.id_column)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let name_col = syathir_orm::validate_sql_ident(&self.name_column)?;
        let password_col = syathir_orm::validate_sql_ident(&self.password_column)?;
        let role_col = syathir_orm::validate_sql_ident(&self.role_column)?;
        let is_active_col = syathir_orm::validate_sql_ident(&self.is_active_column)?;
        let deleted_filter = match self.soft_delete_column.as_deref() {
            Some(col) => {
                let c = syathir_orm::validate_sql_ident(col)?;
                format!(" AND {c} IS NULL")
            }
            None => String::new(),
        };
        let raw_verified = format!(
            "SELECT {id_col}, {email_col}, {name_col}, {password_col}, {role_col}, {is_active_col}, email_verified_at FROM {table} WHERE LOWER({email_col}) = LOWER(?){deleted_filter} LIMIT 1"
        );
        let sql_with_verified = syathir_orm::rewrite_placeholders(backend, &raw_verified);
        let opt_row = match self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sql_with_verified.as_ref(),
                [email.trim().to_string().into()],
            ))
            .await
        {
            Ok(r) => r,
            Err(_) => {
                let raw_legacy = format!(
                    "SELECT {id_col}, {email_col}, {name_col}, {password_col}, {role_col}, {is_active_col} FROM {table} WHERE LOWER({email_col}) = LOWER(?){deleted_filter} LIMIT 1"
                );
                let sql_legacy = syathir_orm::rewrite_placeholders(backend, &raw_legacy);
                self.db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sql_legacy.as_ref(),
                        [email.trim().to_string().into()],
                    ))
                    .await
                    .map_err(|e| {
                        syathir_core::SyathirError::Database(format!(
                            "Database user lookup error: {e}"
                        ))
                    })?
            }
        };

        let Some(row) = opt_row else {
            return Ok(None);
        };

        let id: i64 = row
            .try_get("", &self.id_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let user_email: String = row
            .try_get("", &self.email_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let name: String = row
            .try_get("", &self.name_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let password: String = row
            .try_get("", &self.password_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let role: String = row
            .try_get::<String>("", &self.role_column)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                row.try_get::<i64>("", &self.role_column)
                    .ok()
                    .map(|id| id.to_string())
            })
            .unwrap_or_else(|| self.default_role.clone());

        let is_active = decode_is_active(&row, &self.is_active_column);

        let mut user = User::new(id, user_email, name);
        user.role.clone_from(&role);
        user.roles = vec![role];
        user.is_active = is_active;
        user.email_verified_at = decode_email_verified_at(&row);

        Ok(Some(UserRecord::new(user, password)))
    }

    async fn find_by_id(&self, id: i64) -> Result<Option<User>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let id_col = syathir_orm::validate_sql_ident(&self.id_column)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let name_col = syathir_orm::validate_sql_ident(&self.name_column)?;
        let role_col = syathir_orm::validate_sql_ident(&self.role_column)?;
        let is_active_col = syathir_orm::validate_sql_ident(&self.is_active_column)?;
        let deleted_filter = match self.soft_delete_column.as_deref() {
            Some(col) => {
                let c = syathir_orm::validate_sql_ident(col)?;
                format!(" AND {c} IS NULL")
            }
            None => String::new(),
        };
        let raw_verified = format!(
            "SELECT {id_col}, {email_col}, {name_col}, {role_col}, {is_active_col}, email_verified_at FROM {table} WHERE {id_col} = ?{deleted_filter} LIMIT 1"
        );
        let sql_with_verified = syathir_orm::rewrite_placeholders(backend, &raw_verified);
        let opt_row = match self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sql_with_verified.as_ref(),
                [id.into()],
            ))
            .await
        {
            Ok(r) => r,
            Err(_) => {
                let raw_legacy = format!(
                    "SELECT {id_col}, {email_col}, {name_col}, {role_col}, {is_active_col} FROM {table} WHERE {id_col} = ?{deleted_filter} LIMIT 1"
                );
                let sql_legacy = syathir_orm::rewrite_placeholders(backend, &raw_legacy);
                self.db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sql_legacy.as_ref(),
                        [id.into()],
                    ))
                    .await
                    .map_err(|e| {
                        syathir_core::SyathirError::Database(format!(
                            "Database user find_by_id error: {e}"
                        ))
                    })?
            }
        };

        let Some(row) = opt_row else {
            return Ok(None);
        };

        let user_id: i64 = row
            .try_get("", &self.id_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let user_email: String = row
            .try_get("", &self.email_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let name: String = row
            .try_get("", &self.name_column)
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let role: String = row
            .try_get::<String>("", &self.role_column)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                row.try_get::<i64>("", &self.role_column)
                    .ok()
                    .map(|id| id.to_string())
            })
            .unwrap_or_else(|| self.default_role.clone());

        let is_active = decode_is_active(&row, &self.is_active_column);

        let mut user = User::new(user_id, user_email, name);
        user.role.clone_from(&role);
        user.roles = vec![role];
        user.is_active = is_active;
        user.email_verified_at = decode_email_verified_at(&row);

        Ok(Some(user))
    }

    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let password_col = syathir_orm::validate_sql_ident(&self.password_column)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let soft_del_clause = match self.soft_delete_column.as_deref() {
            Some(col) => format!(" AND {} IS NULL", syathir_orm::validate_sql_ident(col)?),
            None => String::new(),
        };
        let raw = format!(
            "UPDATE {table} SET {password_col} = ? WHERE LOWER({email_col}) = LOWER(?){soft_del_clause}"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [
                    new_password_hash.to_string().into(),
                    email.trim().to_string().into(),
                ],
            ))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Failed to update user password: {e}"))
            })?;

        Ok(res.rows_affected() > 0)
    }

    async fn create_user(
        &self,
        name: &str,
        email: &str,
        password_hash: &str,
    ) -> Result<Option<User>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let clean_email = email.trim().to_lowercase();
        if self.find_by_email(&clean_email).await?.is_some() {
            return Err(syathir_core::SyathirError::Validation(
                "Email is already registered".into(),
            ));
        }
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let name_col = syathir_orm::validate_sql_ident(&self.name_column)?;
        let password_col = syathir_orm::validate_sql_ident(&self.password_column)?;
        let role_col = syathir_orm::validate_sql_ident(&self.role_column)?;
        let raw = format!(
            "INSERT INTO {table} ({email_col}, {name_col}, {password_col}, {role_col}) VALUES (?, ?, ?, ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [
                    clean_email.clone().into(),
                    name.trim().to_string().into(),
                    password_hash.to_string().into(),
                    self.default_role.clone().into(),
                ],
            ))
            .await
            .map_err(|e| {
                let msg = e.to_string();
                let lower = msg.to_ascii_lowercase();
                if lower.contains("unique constraint")
                    || lower.contains("duplicate key")
                    || lower.contains("duplicate entry")
                    || lower.contains("23505")
                    || lower.contains("1062")
                {
                    syathir_core::SyathirError::Validation("Email is already registered".into())
                } else {
                    syathir_core::SyathirError::Database(format!("Failed to create user: {msg}"))
                }
            })?;

        Ok(self.find_by_email(&clean_email).await?.map(|r| r.user))
    }

    async fn mark_email_verified(&self, email: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let soft_del_clause = match self.soft_delete_column.as_deref() {
            Some(col) => format!(" AND {} IS NULL", syathir_orm::validate_sql_ident(col)?),
            None => String::new(),
        };
        let raw = format!(
            "UPDATE {table} SET email_verified_at = CURRENT_TIMESTAMP WHERE LOWER({email_col}) = LOWER(?){soft_del_clause}"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        match self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [email.trim().to_string().into()],
            ))
            .await
        {
            Ok(res) => Ok(res.rows_affected() > 0),
            Err(e) => {
                tracing::warn!(error = %e, "DatabaseUserProvider::mark_email_verified failed (ensure `email_verified_at` column exists)");
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "database")]
    use super::*;

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_database_user_provider_lifecycle() {
        use syathir_orm::{ConnectionTrait, Statement};
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let provider = DatabaseUserProvider::new(db.clone());
        provider.ensure_table().await.unwrap();

        db.execute(Statement::from_string(
            db.get_database_backend(),
            "INSERT INTO users (email, name, password, role, is_active) VALUES ('dev@example.localhost', 'Developer', 'hashed_pass_123', 'admin', 1)",
        ))
        .await
        .unwrap();

        let record = provider
            .find_by_email("DEV@EXAMPLE.LOCALHOST")
            .await
            .unwrap()
            .expect("User should exist");
        assert_eq!(record.user.email, "dev@example.localhost");
        assert_eq!(record.user.name, "Developer");
        assert_eq!(record.user.role, "admin");
        assert!(record.user.is_active);
        assert_eq!(record.password(), "hashed_pass_123");

        let user = provider
            .find_by_id(record.user.id)
            .await
            .unwrap()
            .expect("User should be found by id");
        assert_eq!(user.email, "dev@example.localhost");

        let updated = provider
            .update_password("dev@example.localhost", "new_hashed_secret")
            .await
            .unwrap();
        assert!(updated);
        let record_updated = provider
            .find_by_email("dev@example.localhost")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record_updated.password(), "new_hashed_secret");

        assert!(provider
            .find_by_email("ghost@example.localhost")
            .await
            .unwrap()
            .is_none());
        assert!(provider.find_by_id(99999).await.unwrap().is_none());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_database_user_provider_create_duplicate_password_and_deactivate() {
        use syathir_orm::{ConnectionTrait, Statement};
        let db = syathir_orm::Db::memory().await.unwrap();
        let provider = DatabaseUserProvider::from_db(&db);
        provider.ensure_table().await.unwrap();

        // Create user
        let created = provider
            .create_user("  Alice Example  ", "  Alice@Example.COM ", "hash_v1")
            .await
            .unwrap()
            .expect("created user should be returned");
        assert_eq!(created.email, "alice@example.com");
        assert_eq!(created.name, "Alice Example");
        assert_eq!(created.role, "user");
        assert!(created.is_active);

        // Find by email (case-insensitive)
        let found = provider
            .find_by_email("ALICE@EXAMPLE.COM")
            .await
            .unwrap()
            .expect("user should be found case-insensitively");
        assert_eq!(found.user.id, created.id);
        assert_eq!(found.password(), "hash_v1");

        // Duplicate email error (including different case)
        let dup_err = provider
            .create_user("Alice Clone", "ALICE@example.com", "hash_dup")
            .await
            .unwrap_err();
        assert!(
            matches!(dup_err, syathir_core::SyathirError::Validation(_)),
            "expected Validation error on duplicate email, got: {dup_err:?}"
        );

        // Update password (existing vs non-existent)
        assert!(provider
            .update_password("ALICE@example.com", "hash_v2")
            .await
            .unwrap());
        assert!(!provider
            .update_password("nobody@example.com", "hash_v2")
            .await
            .unwrap());
        let after_pw = provider
            .find_by_email("alice@example.com")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after_pw.password(), "hash_v2");

        // Deactivate user in DB and verify find_by_email + find_by_id reflect is_active == false
        db.conn
            .execute(Statement::from_sql_and_values(
                db.conn.get_database_backend(),
                "UPDATE users SET is_active = 0 WHERE id = ?",
                [created.id.into()],
            ))
            .await
            .unwrap();

        let deactivated_record = provider
            .find_by_email("alice@example.com")
            .await
            .unwrap()
            .expect("deactivated user should still be retrievable");
        assert!(!deactivated_record.user.is_active);

        let deactivated_by_id = provider
            .find_by_id(created.id)
            .await
            .unwrap()
            .expect("deactivated user should be retrievable by id");
        assert!(!deactivated_by_id.is_active);
    }
}
