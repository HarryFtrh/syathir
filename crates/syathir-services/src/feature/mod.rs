//! Feature flags and gradual rollout engine for Syathir (Feature-flag).
//!
//! Provides runtime feature toggles, A/B testing, deterministic percentage-based
//! gradual rollouts, scope-based activation (e.g. per-user or per-tenant), and
//! testing fakes (`Feature::fake()`).
//!
//! # Example
//!
//! ```rust
//! use syathir_services::feature::{Feature, FeatureManager};
//!
//! # #[tokio::main(flavor = "current_thread")] async fn main() {
//! let features = FeatureManager::new();
//!
//! // 1. Simple global flag
//! features.activate("new_ui").await;
//! assert!(features.active("new_ui").await);
//!
//! // 2. Deterministic 30% gradual rollout for user IDs
//! features.define_percentage("beta_checkout", 30).await;
//! let is_enabled = features.active_for("beta_checkout", "user_1024").await;
//! # }
//! ```


use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type ResolverFn = Arc<dyn Fn(Option<String>) -> BoxFuture<Value> + Send + Sync>;

/// Pluggable storage driver for feature flag values.
#[async_trait]
pub trait FeatureDriver: Send + Sync {
    /// Retrieve stored feature value for an optional scope (e.g. user ID or tenant).
    async fn get(&self, feature: &str, scope: Option<&str>) -> Option<Value>;
    /// Store a feature value.
    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String>;
    /// Purge stored values for a feature.
    async fn purge(&self, feature: &str) -> Result<(), String>;
}

/// In-memory feature driver for local development and testing.
#[derive(Default, Clone)]
pub struct MemoryFeatureDriver {
    store: Arc<RwLock<HashMap<String, Value>>>,
}

impl MemoryFeatureDriver {
    pub fn new() -> Self {
        Self::default()
    }

    fn key(feature: &str, scope: Option<&str>) -> String {
        match scope {
            Some(s) => format!("{feature}::scope:{s}"),
            None => format!("{feature}::global"),
        }
    }
}

#[async_trait]
impl FeatureDriver for MemoryFeatureDriver {
    async fn get(&self, feature: &str, scope: Option<&str>) -> Option<Value> {
        let guard = self.store.read().await;
        let k = Self::key(feature, scope);
        guard.get(&k).cloned()
    }

    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String> {
        let mut guard = self.store.write().await;
        let k = Self::key(feature, scope);
        guard.insert(k, value);
        Ok(())
    }

    async fn purge(&self, feature: &str) -> Result<(), String> {
        let mut guard = self.store.write().await;
        let prefix = format!("{feature}::");
        guard.retain(|k, _| !k.starts_with(&prefix));
        Ok(())
    }
}

#[cfg(feature = "redis-feature")]
/// Default Redis key prefix for [`RedisFeatureDriver`].
pub const DEFAULT_REDIS_FEATURE_PREFIX: &str = "syathir:features";

#[cfg(feature = "redis-feature")]
/// Distributed Redis driver for feature flags using a Redis Hash per feature
/// (`HGET`/`HSET` for O(1) scoped lookups and `DEL` for O(1) atomic purge without `KEYS *`).
#[derive(Clone)]
pub struct RedisFeatureDriver {
    client: redis::Client,
    prefix: String,
}

#[cfg(feature = "redis-feature")]
impl RedisFeatureDriver {
    /// Connect to Redis from a URL (e.g. `redis://127.0.0.1:6379`).
    pub fn connect(redis_url: &str) -> Result<Self, String> {
        let client = redis::Client::open(redis_url).map_err(|e| e.to_string())?;
        Ok(Self {
            client,
            prefix: DEFAULT_REDIS_FEATURE_PREFIX.to_string(),
        })
    }

    /// Wrap an existing [`redis::Client`].
    pub fn new(client: redis::Client) -> Self {
        Self {
            client,
            prefix: DEFAULT_REDIS_FEATURE_PREFIX.to_string(),
        }
    }

    /// Customize the Redis key prefix (default: `"syathir:features"`).
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Compute the Redis Hash key for a feature name.
    pub fn hash_key(&self, feature: &str) -> String {
        format!("{}:{feature}", self.prefix)
    }

    fn scope_field(scope: Option<&str>) -> String {
        match scope {
            None => "global".to_string(),
            Some(s) => format!("scope:{s}"),
        }
    }
}

#[cfg(feature = "redis-feature")]
#[async_trait]
impl FeatureDriver for RedisFeatureDriver {
    async fn get(&self, feature: &str, scope: Option<&str>) -> Option<Value> {
        let mut conn = self.client.get_multiplexed_async_connection().await.ok()?;
        let raw: Option<String> = redis::cmd("HGET")
            .arg(self.hash_key(feature))
            .arg(Self::scope_field(scope))
            .query_async(&mut conn)
            .await
            .ok()?;
        raw.and_then(|s| serde_json::from_str(&s).ok())
    }

    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| e.to_string())?;
        let serialized = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        redis::cmd("HSET")
            .arg(self.hash_key(feature))
            .arg(Self::scope_field(scope))
            .arg(serialized)
            .query_async::<()>(&mut conn)
            .await
            .map_err(|e| e.to_string())
    }

    async fn purge(&self, feature: &str) -> Result<(), String> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| e.to_string())?;
        redis::cmd("DEL")
            .arg(self.hash_key(feature))
            .query_async::<()>(&mut conn)
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(feature = "database-feature")]
pub const DEFAULT_FEATURE_TABLE: &str = "features";

#[cfg(feature = "database-feature")]
/// Persistent database driver for feature flags via Syathir ORM.
#[derive(Clone)]
pub struct DatabaseFeatureDriver {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
}

#[cfg(feature = "database-feature")]
impl DatabaseFeatureDriver {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_FEATURE_TABLE.to_string(),
        }
    }

    /// Construct directly from a [`syathir_orm::Db`] handle.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    /// Ensure the features table exists.
    pub async fn ensure_table(&self) -> Result<(), String> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name).map_err(|e| e.to_string())?;
        let backend = self.db.get_database_backend();
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                name VARCHAR(255) NOT NULL,
                scope VARCHAR(255) NOT NULL DEFAULT 'global',
                value TEXT NOT NULL,
                PRIMARY KEY (name, scope)
            )"
        );
        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| format!("Failed to create {table} table: {e}"))?;
        Ok(())
    }
}

#[cfg(feature = "database-feature")]
#[async_trait]
impl FeatureDriver for DatabaseFeatureDriver {
    async fn get(&self, feature: &str, scope: Option<&str>) -> Option<Value> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name).ok()?;
        let backend = self.db.get_database_backend();
        let scope_str = match scope {
            None => "global".to_string(),
            Some(s) => format!("scope:{s}"),
        };
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!("SELECT value FROM {table} WHERE name = $1 AND scope = $2 LIMIT 1")
        } else {
            format!("SELECT value FROM {table} WHERE name = ? AND scope = ? LIMIT 1")
        };

        let opt_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &sql,
                [feature.to_string().into(), scope_str.to_string().into()],
            ))
            .await
            .ok()?;

        let row = opt_row?;
        let raw_val: String = row.try_get("", "value").ok()?;
        serde_json::from_str(&raw_val).ok()
    }

    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name).map_err(|e| e.to_string())?;
        let backend = self.db.get_database_backend();
        let scope_str = match scope {
            None => "global".to_string(),
            Some(s) => format!("scope:{s}"),
        };
        let val_str = serde_json::to_string(&value).map_err(|e| e.to_string())?;

        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (name, scope, value) VALUES ($1, $2, $3) \
                 ON CONFLICT (name, scope) DO UPDATE SET value = EXCLUDED.value"
            ),
            syathir_orm::DatabaseBackend::Sqlite => format!(
                "INSERT INTO {table} (name, scope, value) VALUES (?, ?, ?) \
                 ON CONFLICT (name, scope) DO UPDATE SET value = EXCLUDED.value"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT INTO {table} (name, scope, value) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE value = VALUES(value)"
            ),
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [
                    feature.to_string().into(),
                    scope_str.to_string().into(),
                    val_str.into(),
                ],
            ))
            .await
            .map_err(|e| format!("Failed to set feature in database: {e}"))?;

        Ok(())
    }

    async fn purge(&self, feature: &str) -> Result<(), String> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name).map_err(|e| e.to_string())?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!("DELETE FROM {table} WHERE name = $1")
        } else {
            format!("DELETE FROM {table} WHERE name = ?")
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [feature.to_string().into()],
            ))
            .await
            .map_err(|e| format!("Failed to purge feature in database: {e}"))?;

        Ok(())
    }
}

/// Feature Flag Manager coordinating drivers and resolution logic.
#[derive(Clone)]
pub struct FeatureManager {
    driver: Arc<dyn FeatureDriver>,
    resolvers: Arc<RwLock<HashMap<String, ResolverFn>>>,
}

impl Default for FeatureManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FeatureManager {
    /// Create a feature manager with an in-memory driver.
    pub fn new() -> Self {
        Self {
            driver: Arc::new(MemoryFeatureDriver::new()),
            resolvers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Create with a custom storage driver.
    pub fn with_driver(driver: Arc<dyn FeatureDriver>) -> Self {
        Self {
            driver,
            resolvers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    #[cfg(feature = "database-feature")]
    /// Create a feature manager backed by a database connection.
    pub fn database(db: syathir_orm::DatabaseConnection) -> Self {
        Self::with_driver(Arc::new(DatabaseFeatureDriver::new(db)))
    }

    #[cfg(feature = "database-feature")]
    /// Create a feature manager directly from a [`syathir_orm::Db`] handle.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::database(db.conn.clone())
    }

    /// Define a feature with a custom asynchronous resolver closure.
    pub async fn define<F, Fut>(&self, name: impl Into<String>, resolver: F)
    where
        F: Fn(Option<String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Value> + Send + 'static,
    {
        let wrapped: ResolverFn = Arc::new(move |scope| {
            let fut = resolver(scope);
            Box::pin(fut)
        });
        let mut guard = self.resolvers.write().await;
        guard.insert(name.into(), wrapped);
    }

    /// Define a deterministic percentage rollout (0 - 100) using SHA-256 hashing.
    ///
    /// The same scope identifier (e.g. `user_123`) will consistently receive
    /// the exact same boolean result across all calls and nodes.
    pub async fn define_percentage(&self, name: impl Into<String>, percentage: u8) {
        let pct = percentage.min(100);
        let feature_name = name.into();
        let fname_clone = feature_name.clone();

        self.define(feature_name, move |scope| {
            let f_name = fname_clone.clone();
            async move {
                let s = scope.unwrap_or_else(|| "default".to_string());
                let hash_input = format!("{f_name}:{s}");
                let mut hasher = Sha256::new();
                hasher.update(hash_input.as_bytes());
                let result = hasher.finalize();
                // Take first 4 bytes as u32
                let num = u32::from_be_bytes([result[0], result[1], result[2], result[3]]);
                let bucket = (num % 100) as u8;
                json!(bucket < pct)
            }
        })
        .await;
    }

    /// Check if a global feature is active.
    pub async fn active(&self, feature: &str) -> bool {
        self.active_for(feature, None).await
    }

    /// Check if a feature is active for a given scope (user ID, tenant, etc.).
    pub async fn active_for<'a>(&self, feature: &str, scope: impl Into<Option<&'a str>>) -> bool {
        let sc = scope.into();
        let val = self.value_for(feature, sc).await;
        match val {
            Some(Value::Bool(b)) => b,
            Some(Value::Null) | None => false,
            Some(Value::Number(n)) => n.as_i64().map(|v| v != 0).unwrap_or(false),
            Some(Value::String(s)) => !s.is_empty() && s != "false" && s != "0",
            Some(_) => true,
        }
    }

    /// Retrieve the resolved feature value (supports variants like `"v1"`, `"v2"`).
    pub async fn value_for<'a>(&self, feature: &str, scope: impl Into<Option<&'a str>>) -> Option<Value> {
        let sc = scope.into();
        // 1. Check if an explicit override is stored in driver
        if let Some(stored) = self.driver.get(feature, sc).await {
            return Some(stored);
        }

        // 2. Check if a dynamic resolver is registered
        let resolver = {
            let guard = self.resolvers.read().await;
            guard.get(feature).cloned()
        };

        if let Some(res) = resolver {
            let computed = res(sc.map(|s| s.to_string())).await;
            return Some(computed);
        }

        // 3. Fallback to global value if scope was provided
        if sc.is_some() {
            return self.driver.get(feature, None).await;
        }

        None
    }

    /// Manually activate a feature globally.
    pub async fn activate(&self, feature: &str) {
        let _ = self.driver.set(feature, None, json!(true)).await;
    }

    /// Manually activate a feature for a specific scope.
    pub async fn activate_for(&self, feature: &str, scope: &str) {
        let _ = self.driver.set(feature, Some(scope), json!(true)).await;
    }

    /// Manually deactivate a feature globally.
    pub async fn deactivate(&self, feature: &str) {
        let _ = self.driver.set(feature, None, json!(false)).await;
    }

    /// Manually deactivate a feature for a specific scope.
    pub async fn deactivate_for(&self, feature: &str, scope: &str) {
        let _ = self.driver.set(feature, Some(scope), json!(false)).await;
    }

    /// Set an explicit custom value (variant) for a feature.
    pub async fn set_value<'a>(&self, feature: &str, scope: impl Into<Option<&'a str>>, value: Value) {
        let _ = self.driver.set(feature, scope.into(), value).await;
    }

    /// Purge stored state for a feature.
    pub async fn purge(&self, feature: &str) {
        let _ = self.driver.purge(feature).await;
    }

    /// Create a testing fake.
    pub fn fake() -> FeatureFake {
        FeatureFake::new()
    }
}

/// Testing fake for feature flags with assertions.
pub struct FeatureFake {
    manager: FeatureManager,
}

impl Default for FeatureFake {
    fn default() -> Self {
        Self::new()
    }
}

impl FeatureFake {
    pub fn new() -> Self {
        Self {
            manager: FeatureManager::new(),
        }
    }

    pub fn manager(&self) -> &FeatureManager {
        &self.manager
    }

    pub async fn activate(&self, feature: &str) {
        self.manager.activate(feature).await;
    }

    pub async fn activate_for(&self, feature: &str, scope: &str) {
        self.manager.activate_for(feature, scope).await;
    }

    pub async fn deactivate(&self, feature: &str) {
        self.manager.deactivate(feature).await;
    }

    pub async fn deactivate_for(&self, feature: &str, scope: &str) {
        self.manager.deactivate_for(feature, scope).await;
    }

    pub async fn set_value<'a>(&self, feature: &str, scope: impl Into<Option<&'a str>>, value: Value) {
        self.manager.set_value(feature, scope, value).await;
    }

    pub async fn assert_active(&self, feature: &str) {
        let is_active = self.manager.active(feature).await;
        assert!(
            is_active,
            "Expected feature [{feature}] to be active, but it was inactive."
        );
    }

    pub async fn assert_active_for(&self, feature: &str, scope: &str) {
        let is_active = self.manager.active_for(feature, scope).await;
        assert!(
            is_active,
            "Expected feature [{feature}] to be active for scope [{scope}], but it was inactive."
        );
    }

    pub async fn assert_not_active(&self, feature: &str) {
        let is_active = self.manager.active(feature).await;
        assert!(
            !is_active,
            "Expected feature [{feature}] to be inactive, but it was active."
        );
    }

    pub async fn assert_not_active_for(&self, feature: &str, scope: &str) {
        let is_active = self.manager.active_for(feature, scope).await;
        assert!(
            !is_active,
            "Expected feature [{feature}] to be inactive for scope [{scope}], but it was active."
        );
    }
}

/// Static convenience façade.
pub struct Feature;

impl Feature {
    /// Create a new in-memory FeatureManager.
    pub fn manager() -> FeatureManager {
        FeatureManager::new()
    }

    /// Create a testing fake.
    pub fn fake() -> FeatureFake {
        FeatureFake::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_feature_global_and_scoped_flags() {
        let mgr = FeatureManager::new();

        // Initially inactive
        assert!(!mgr.active("billing_v2").await);

        // Activate globally
        mgr.activate("billing_v2").await;
        assert!(mgr.active("billing_v2").await);

        // Scoped overrides
        mgr.deactivate_for("billing_v2", "tenant_blocked").await;
        assert!(!mgr.active_for("billing_v2", "tenant_blocked").await);
        assert!(mgr.active_for("billing_v2", "tenant_allowed").await);
    }

    #[tokio::test]
    async fn test_feature_percentage_rollout_determinism() {
        let mgr = FeatureManager::new();
        mgr.define_percentage("canary_release", 50).await;

        // User A must always evaluate identically
        let user_a_first = mgr.active_for("canary_release", "user_100").await;
        let user_a_second = mgr.active_for("canary_release", "user_100").await;
        assert_eq!(user_a_first, user_a_second);

        // Percentage boundaries
        let mgr100 = FeatureManager::new();
        mgr100.define_percentage("all_on", 100).await;
        assert!(mgr100.active_for("all_on", "any_user").await);

        let mgr0 = FeatureManager::new();
        mgr0.define_percentage("all_off", 0).await;
        assert!(!mgr0.active_for("all_off", "any_user").await);
    }

    #[tokio::test]
    async fn test_feature_fake_assertions() {
        let fake = FeatureFake::new();

        fake.activate("dark_mode").await;
        fake.assert_active("dark_mode").await;
        fake.assert_not_active("light_mode").await;

        fake.activate_for("ai_search", "user_pro").await;
        fake.assert_active_for("ai_search", "user_pro").await;
        fake.assert_not_active_for("ai_search", "user_free").await;
    }

    #[cfg(feature = "database-feature")]
    #[tokio::test]
    async fn test_database_feature_driver_lifecycle() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let driver = DatabaseFeatureDriver::new(db.clone());
        driver.ensure_table().await.unwrap();

        let mgr = FeatureManager::database(db);

        // Global flag
        assert!(!mgr.active("beta_editor").await);
        mgr.activate("beta_editor").await;
        assert!(mgr.active("beta_editor").await);

        // Scoped flag
        mgr.activate_for("new_checkout", "user_premium").await;
        assert!(mgr.active_for("new_checkout", "user_premium").await);
        assert!(!mgr.active_for("new_checkout", "user_regular").await);

        // Purge
        mgr.purge("beta_editor").await;
        assert!(!mgr.active("beta_editor").await);
    }

    #[tokio::test]
    async fn test_deactivate_and_purge_scoped_flags() {
        let mgr = FeatureManager::new();
        mgr.activate("promo_banner").await;
        assert!(mgr.active("promo_banner").await);

        mgr.deactivate("promo_banner").await;
        assert!(!mgr.active("promo_banner").await);

        mgr.activate_for("beta_api", "tenant_a").await;
        mgr.activate_for("beta_api", "tenant_b").await;
        assert!(mgr.active_for("beta_api", "tenant_a").await);
        assert!(mgr.active_for("beta_api", "tenant_b").await);

        mgr.purge("beta_api").await;
        assert!(!mgr.active_for("beta_api", "tenant_a").await);
        assert!(!mgr.active_for("beta_api", "tenant_b").await);
    }

    #[cfg(feature = "redis-feature")]
    #[test]
    fn test_redis_feature_driver_key_format_and_validation() {
        let drv = RedisFeatureDriver::connect("redis://127.0.0.1:6379")
            .unwrap()
            .with_prefix("erp:flags");
        assert_eq!(drv.hash_key("new_pos"), "erp:flags:new_pos");
        assert!(RedisFeatureDriver::connect("not-a-valid-url").is_err());
    }
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for FeatureManager {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<FeatureManager>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "FeatureManager extension missing — call app.with_feature_flags(features)",
        ))
    }
}
