//! User lookup — plug Syathir ORM / DB behind this trait (auth never imports ORM).

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::Result;
use tokio::sync::RwLock;

use crate::User;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Credentials {
    pub email: String,
    pub password: String,
}

/// Stored user + password material.
#[derive(Clone)]
pub struct UserRecord {
    pub user: User,
    /// Dev/test: plaintext or password hash string.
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

#[async_trait]
pub trait UserProvider: Send + Sync {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>>;
    async fn find_by_id(&self, id: i64) -> Result<Option<User>>;

    async fn verify_password(&self, record: &UserRecord, password: &str) -> Result<bool> {
        Ok(crate::hasher::verify_password_async(
            record.password.clone(),
            password.to_string(),
        )
        .await)
    }

    /// Update user password hash. Default returns false (unsupported).
    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        let _ = (email, new_password_hash);
        Ok(false)
    }
}

/// Constant-time byte slice comparison to mitigate timing side-channel attacks.
///
/// Uses standard audited `subtle::ConstantTimeEq` across SHA-256 digests and input lengths
/// to guarantee execution invariance against compiler optimizations.
pub fn constant_time_compare(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    use subtle::ConstantTimeEq;

    let hash_a = Sha256::digest(a.as_bytes());
    let hash_b = Sha256::digest(b.as_bytes());

    let hashes_equal = hash_a.ct_eq(&hash_b);
    let lens_equal = (a.len() as u64).ct_eq(&(b.len() as u64));

    (hashes_equal & lens_equal).into()
}

/// In-memory users — ideal for tests and early modular monolith demos.
#[derive(Clone, Default)]
pub struct MemoryUserProvider {
    by_email: Arc<RwLock<HashMap<String, UserRecord>>>,
    by_id: Arc<RwLock<HashMap<i64, User>>>,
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
            by_email: Arc::new(RwLock::new(by_email)),
            by_id: Arc::new(RwLock::new(by_id)),
        }
    }

    pub async fn insert(&self, user: User, password: impl Into<String>) {
        let email_key = user.email.trim().to_lowercase();
        let id = user.id;
        let record = UserRecord {
            user: user.clone(),
            password: password.into(),
        };
        self.by_email.write().await.insert(email_key, record);
        self.by_id.write().await.insert(id, user);
    }

    pub async fn count(&self) -> usize {
        self.by_id.read().await.len()
    }
}

#[async_trait]
impl UserProvider for MemoryUserProvider {
    async fn find_by_email(&self, email: &str) -> Result<Option<UserRecord>> {
        let key = email.trim().to_lowercase();
        Ok(self.by_email.read().await.get(&key).cloned())
    }

    async fn find_by_id(&self, id: i64) -> Result<Option<User>> {
        Ok(self.by_id.read().await.get(&id).cloned())
    }

    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        let key = email.trim().to_lowercase();
        let mut by_email = self.by_email.write().await;
        if let Some(record) = by_email.get_mut(&key) {
            record.password = new_password_hash.to_string();
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[cfg(feature = "database")]
pub const DEFAULT_USER_TABLE: &str = "users";

#[cfg(feature = "database")]
/// Database user provider backed by Syathir ORM connection for SQL databases.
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
}

#[cfg(feature = "database")]
impl DatabaseUserProvider {
    /// Create new `DatabaseUserProvider` with default column names.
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
        }
    }

    /// Set custom users table name.
    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    /// Construct directly from a [`syathir_orm::Db`] handle.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    /// Set custom column names.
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

    /// Ensure users table exists in database (convenience helper for test environments).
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

        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {id_col} BIGSERIAL PRIMARY KEY,
                    {email_col} VARCHAR(255) NOT NULL UNIQUE,
                    {name_col} VARCHAR(255) NOT NULL,
                    {password_col} VARCHAR(255) NOT NULL,
                    {role_col} VARCHAR(64) NOT NULL DEFAULT 'user',
                    {is_active_col} BOOLEAN NOT NULL DEFAULT TRUE
                )"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {id_col} BIGINT AUTO_INCREMENT PRIMARY KEY,
                    {email_col} VARCHAR(255) NOT NULL UNIQUE,
                    {name_col} VARCHAR(255) NOT NULL,
                    {password_col} VARCHAR(255) NOT NULL,
                    {role_col} VARCHAR(64) NOT NULL DEFAULT 'user',
                    {is_active_col} BOOLEAN NOT NULL DEFAULT TRUE
                )"
            ),
            _ => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {id_col} INTEGER PRIMARY KEY AUTOINCREMENT,
                    {email_col} TEXT NOT NULL UNIQUE,
                    {name_col} TEXT NOT NULL,
                    {password_col} TEXT NOT NULL,
                    {role_col} TEXT NOT NULL DEFAULT 'user',
                    {is_active_col} INTEGER NOT NULL DEFAULT 1
                )"
            ),
        };

        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| syathir_core::SyathirError::Database(format!("Failed to create {table} table: {e}")))?;

        Ok(())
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
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!(
                "SELECT {id_col}, {email_col}, {name_col}, {password_col}, {role_col}, {is_active_col} FROM {table} WHERE LOWER({email_col}) = LOWER($1) LIMIT 1"
            )
        } else {
            format!(
                "SELECT {id_col}, {email_col}, {name_col}, {password_col}, {role_col}, {is_active_col} FROM {table} WHERE LOWER({email_col}) = LOWER(?) LIMIT 1"
            )
        };

        let opt_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &sql,
                [email.trim().to_string().into()],
            ))
            .await
            .map_err(|e| syathir_core::SyathirError::Database(format!("Database user lookup error: {e}")))?;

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
            .try_get("", &self.role_column)
            .unwrap_or_default();

        // Fail-closed: NULL or unreadable `is_active` defaults to `false`.
        let is_active = if let Ok(b) = row.try_get::<bool>("", &self.is_active_column) {
            b
        } else if let Ok(i) = row.try_get::<i64>("", &self.is_active_column) {
            i != 0
        } else if let Ok(i) = row.try_get::<i32>("", &self.is_active_column) {
            i != 0
        } else if let Ok(i) = row.try_get::<i16>("", &self.is_active_column) {
            i != 0
        } else if let Ok(i) = row.try_get::<i8>("", &self.is_active_column) {
            i != 0
        } else {
            false
        };

        let mut user = User::new(id, user_email, name);
        user.role = role.clone();
        user.roles = vec![role];
        user.is_active = is_active;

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
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!(
                "SELECT {id_col}, {email_col}, {name_col}, {role_col}, {is_active_col} FROM {table} WHERE {id_col} = $1 LIMIT 1"
            )
        } else {
            format!(
                "SELECT {id_col}, {email_col}, {name_col}, {role_col}, {is_active_col} FROM {table} WHERE {id_col} = ? LIMIT 1"
            )
        };

        let opt_row = self
            .db
            .query_one(Statement::from_sql_and_values(backend, &sql, [id.into()]))
            .await
            .map_err(|e| syathir_core::SyathirError::Database(format!("Database user find_by_id error: {e}")))?;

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
            .try_get("", &self.role_column)
            .unwrap_or_default();

        // Fail-closed: NULL or unreadable `is_active` defaults to `false`.
        let is_active = if let Ok(b) = row.try_get::<bool>("", &self.is_active_column) {
            b
        } else if let Ok(i) = row.try_get::<i64>("", &self.is_active_column) {
            i != 0
        } else if let Ok(i) = row.try_get::<i32>("", &self.is_active_column) {
            i != 0
        } else if let Ok(i) = row.try_get::<i16>("", &self.is_active_column) {
            i != 0
        } else if let Ok(i) = row.try_get::<i8>("", &self.is_active_column) {
            i != 0
        } else {
            false
        };

        let mut user = User::new(user_id, user_email, name);
        user.role = role.clone();
        user.roles = vec![role];
        user.is_active = is_active;

        Ok(Some(user))
    }

    async fn update_password(&self, email: &str, new_password_hash: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let password_col = syathir_orm::validate_sql_ident(&self.password_column)?;
        let email_col = syathir_orm::validate_sql_ident(&self.email_column)?;
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!("UPDATE {table} SET {password_col} = $1 WHERE LOWER({email_col}) = LOWER($2)")
        } else {
            format!("UPDATE {table} SET {password_col} = ? WHERE LOWER({email_col}) = LOWER(?)")
        };

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [
                    new_password_hash.to_string().into(),
                    email.trim().to_string().into(),
                ],
            ))
            .await
            .map_err(|e| syathir_core::SyathirError::Database(format!("Failed to update user password: {e}")))?;

        Ok(res.rows_affected() > 0)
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
            "INSERT INTO users (email, name, password, role, is_active) VALUES ('dev@syathir.dev', 'Developer', 'hashed_pass_123', 'admin', 1)",
        ))
        .await
        .unwrap();

        // 1. find_by_email (case-insensitive)
        let record = provider.find_by_email("DEV@SYATHIR.DEV").await.unwrap().expect("User should exist");
        assert_eq!(record.user.email, "dev@syathir.dev");
        assert_eq!(record.user.name, "Developer");
        assert_eq!(record.user.role, "admin");
        assert!(record.user.is_active);
        assert_eq!(record.password(), "hashed_pass_123");

        // 2. find_by_id
        let user = provider.find_by_id(record.user.id).await.unwrap().expect("User should be found by id");
        assert_eq!(user.email, "dev@syathir.dev");

        // 3. update_password
        let updated = provider.update_password("dev@syathir.dev", "new_hashed_secret").await.unwrap();
        assert!(updated);
        let record_updated = provider.find_by_email("dev@syathir.dev").await.unwrap().unwrap();
        assert_eq!(record_updated.password(), "new_hashed_secret");

        // Non-existent user
        assert!(provider.find_by_email("ghost@syathir.dev").await.unwrap().is_none());
        assert!(provider.find_by_id(99999).await.unwrap().is_none());
    }
}
