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

/// Trait defining `FeatureDriver` behavior for feature.
#[async_trait]
pub trait FeatureDriver: Send + Sync {
    async fn get(&self, feature: &str, scope: Option<&str>) -> Option<Value>;

    /// Fetches a feature value while distinguishing missing entries (`Ok(None)`)
    /// from backend driver errors (`Err(msg)`).
    ///
    /// Built-in Redis and Database drivers return `Err` on I/O, query, or decode
    /// errors so [`FeatureManager`] fails closed instead of bypassing the global
    /// kill switch or falling through to dynamic resolvers.
    async fn try_get(&self, feature: &str, scope: Option<&str>) -> Result<Option<Value>, String> {
        Ok(self.get(feature, scope).await)
    }

    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String>;

    async fn purge(&self, feature: &str) -> Result<(), String>;
}

type FeatureScopeMap = HashMap<Option<String>, Value>;

/// Storage or driver implementation `MemoryFeatureDriver` for feature.
#[derive(Default, Clone)]
pub struct MemoryFeatureDriver {
    store: Arc<RwLock<HashMap<String, FeatureScopeMap>>>,
}

impl MemoryFeatureDriver {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl FeatureDriver for MemoryFeatureDriver {
    async fn get(&self, feature: &str, scope: Option<&str>) -> Option<Value> {
        let guard = self.store.read().await;
        guard
            .get(feature)
            .and_then(|scopes| scopes.get(&scope.map(ToOwned::to_owned)))
            .cloned()
    }

    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String> {
        let mut guard = self.store.write().await;
        guard
            .entry(feature.to_string())
            .or_default()
            .insert(scope.map(ToOwned::to_owned), value);
        Ok(())
    }

    async fn purge(&self, feature: &str) -> Result<(), String> {
        let mut guard = self.store.write().await;
        guard.remove(feature);
        Ok(())
    }
}

#[cfg(feature = "redis-feature")]
pub const DEFAULT_REDIS_FEATURE_PREFIX: &str = "syathir:features";

/// Storage or driver implementation `RedisFeatureDriver` for feature.
#[cfg(feature = "redis-feature")]
#[derive(Clone)]
pub struct RedisFeatureDriver {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
}

#[cfg(feature = "redis-feature")]
impl RedisFeatureDriver {
    pub fn connect(redis_url: &str) -> Result<Self, String> {
        let client = redis::Client::open(redis_url)
            .map_err(|_| "Invalid Redis feature driver URL".to_string())?;
        Ok(Self::new(client))
    }

    pub fn new(client: redis::Client) -> Self {
        Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix: DEFAULT_REDIS_FEATURE_PREFIX.to_string(),
        }
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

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
        self.try_get(feature, scope).await.ok().flatten()
    }

    async fn try_get(&self, feature: &str, scope: Option<&str>) -> Result<Option<Value>, String> {
        let hash_key = self.hash_key(feature);
        let field = Self::scope_field(scope);
        let raw: Option<String> = self
            .conn
            .exec_with_retry(|mut conn| {
                let hash_key = hash_key.clone();
                let field = field.clone();
                async move {
                    redis::cmd("HGET")
                        .arg(&hash_key)
                        .arg(&field)
                        .query_async(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| e.to_string())?;
        match raw {
            Some(s) => serde_json::from_str(&s)
                .map(Some)
                .map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }

    async fn set(&self, feature: &str, scope: Option<&str>, value: Value) -> Result<(), String> {
        let hash_key = self.hash_key(feature);
        let field = Self::scope_field(scope);
        let serialized = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        self.conn
            .exec_with_retry(|mut conn| {
                let hash_key = hash_key.clone();
                let field = field.clone();
                let serialized = serialized.clone();
                async move {
                    redis::cmd("HSET")
                        .arg(&hash_key)
                        .arg(&field)
                        .arg(&serialized)
                        .query_async::<()>(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| e.to_string())
    }

    async fn purge(&self, feature: &str) -> Result<(), String> {
        let hash_key = self.hash_key(feature);
        self.conn
            .exec_with_retry(|mut conn| {
                let hash_key = hash_key.clone();
                async move {
                    redis::cmd("DEL")
                        .arg(&hash_key)
                        .query_async::<()>(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(feature = "database-feature")]
pub const DEFAULT_FEATURE_TABLE: &str = "features";

/// Storage or driver implementation `DatabaseFeatureDriver` for feature.
#[cfg(feature = "database-feature")]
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

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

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
        self.try_get(feature, scope).await.ok().flatten()
    }

    async fn try_get(&self, feature: &str, scope: Option<&str>) -> Result<Option<Value>, String> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name).map_err(|e| e.to_string())?;
        let backend = self.db.get_database_backend();
        let scope_str = match scope {
            None => "global".to_string(),
            Some(s) => format!("scope:{s}"),
        };
        let raw_sql = format!("SELECT value FROM {table} WHERE name = ? AND scope = ? LIMIT 1");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        let opt_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [feature.to_string().into(), scope_str.into()],
            ))
            .await
            .map_err(|e| format!("Failed to read feature from database: {e}"))?;

        let Some(row) = opt_row else {
            return Ok(None);
        };
        let raw_val: String = row
            .try_get("", "value")
            .map_err(|e| format!("Failed to decode feature value column: {e}"))?;
        serde_json::from_str(&raw_val)
            .map(Some)
            .map_err(|e| format!("Failed to parse feature JSON value: {e}"))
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

        let raw_sql = match backend {
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT INTO {table} (name, scope, value) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE value = VALUES(value)"
            ),
            _ => format!(
                "INSERT INTO {table} (name, scope, value) VALUES (?, ?, ?) \
                 ON CONFLICT (name, scope) DO UPDATE SET value = EXCLUDED.value"
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [
                    feature.to_string().into(),
                    scope_str.clone().into(),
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
        let raw_sql = format!("DELETE FROM {table} WHERE name = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [feature.to_string().into()],
            ))
            .await
            .map_err(|e| format!("Failed to purge feature in database: {e}"))?;

        Ok(())
    }
}

/// `FeatureManager` type for feature.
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
    pub fn new() -> Self {
        Self {
            driver: Arc::new(MemoryFeatureDriver::new()),
            resolvers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn with_driver(driver: Arc<dyn FeatureDriver>) -> Self {
        Self {
            driver,
            resolvers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    #[cfg(feature = "database-feature")]
    pub fn database(db: syathir_orm::DatabaseConnection) -> Self {
        Self::with_driver(Arc::new(DatabaseFeatureDriver::new(db)))
    }

    #[cfg(feature = "database-feature")]
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::database(db.conn.clone())
    }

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

                let num = u32::from_be_bytes([result[0], result[1], result[2], result[3]]);
                let bucket = (num % 100) as u8;
                json!(bucket < pct)
            }
        })
        .await;
    }

    pub async fn active(&self, feature: &str) -> bool {
        self.active_for(feature, None).await
    }

    pub async fn active_for<'a>(&self, feature: &str, scope: impl Into<Option<&'a str>>) -> bool {
        let sc = scope.into();
        let val = self.value_for(feature, sc).await;
        match val {
            Some(Value::Bool(b)) => b,
            Some(Value::Null) | None => false,
            Some(Value::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    i != 0
                } else if let Some(u) = n.as_u64() {
                    u != 0
                } else {
                    n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan())
                }
            }
            Some(Value::String(s)) => !s.is_empty() && s != "false" && s != "0",
            Some(_) => true,
        }
    }

    pub async fn value_for<'a>(
        &self,
        feature: &str,
        scope: impl Into<Option<&'a str>>,
    ) -> Option<Value> {
        let sc = scope.into();

        // Global kill-switch: explicit `deactivate(feature)` (`false` at global scope)
        // takes precedence over scoped overrides and dynamic resolvers so operators can kill a flag immediately.
        // Fail closed (`false`) if the driver returns an error so outages cannot bypass the kill switch.
        let global_val = if sc.is_some() {
            match self.driver.try_get(feature, None).await {
                Ok(Some(Value::Bool(false))) => return Some(Value::Bool(false)),
                Ok(val) => val,
                Err(err) => {
                    tracing::error!(
                        feature = %feature,
                        scope = ?sc,
                        error = %err,
                        "Feature driver error while checking global kill switch; failing closed"
                    );
                    return Some(Value::Bool(false));
                }
            }
        } else {
            None
        };

        match self.driver.try_get(feature, sc).await {
            Ok(Some(stored)) => return Some(stored),
            Ok(None) => {}
            Err(err) => {
                tracing::error!(
                    feature = %feature,
                    scope = ?sc,
                    error = %err,
                    "Feature driver error while reading feature flag; failing closed"
                );
                return Some(Value::Bool(false));
            }
        }

        let resolver = {
            let guard = self.resolvers.read().await;
            guard.get(feature).cloned()
        };

        if let Some(res) = resolver {
            let computed = res(sc.map(std::string::ToString::to_string)).await;
            return Some(computed);
        }

        if sc.is_some() {
            return global_val;
        }

        None
    }

    pub async fn try_activate(&self, feature: &str) -> syathir_core::Result<()> {
        self.try_set_value(feature, None, json!(true)).await
    }

    pub async fn try_activate_for(&self, feature: &str, scope: &str) -> syathir_core::Result<()> {
        self.try_set_value(feature, Some(scope), json!(true)).await
    }

    pub async fn try_deactivate(&self, feature: &str) -> syathir_core::Result<()> {
        self.try_set_value(feature, None, json!(false)).await
    }

    pub async fn try_deactivate_for(&self, feature: &str, scope: &str) -> syathir_core::Result<()> {
        self.try_set_value(feature, Some(scope), json!(false)).await
    }

    pub async fn try_set_value<'a>(
        &self,
        feature: &str,
        scope: impl Into<Option<&'a str>>,
        value: Value,
    ) -> syathir_core::Result<()> {
        self.driver
            .set(feature, scope.into(), value)
            .await
            .map_err(syathir_core::SyathirError::Database)
    }

    pub async fn try_purge(&self, feature: &str) -> syathir_core::Result<()> {
        self.driver
            .purge(feature)
            .await
            .map_err(syathir_core::SyathirError::Database)
    }

    pub async fn activate(&self, feature: &str) {
        self.set_value(feature, None, json!(true)).await;
    }

    pub async fn activate_for(&self, feature: &str, scope: &str) {
        self.set_value(feature, Some(scope), json!(true)).await;
    }

    pub async fn deactivate(&self, feature: &str) {
        self.set_value(feature, None, json!(false)).await;
    }

    pub async fn deactivate_for(&self, feature: &str, scope: &str) {
        self.set_value(feature, Some(scope), json!(false)).await;
    }

    pub async fn set_value<'a>(
        &self,
        feature: &str,
        scope: impl Into<Option<&'a str>>,
        value: Value,
    ) {
        if let Err(err) = self.try_set_value(feature, scope, value).await {
            tracing::error!(feature = %feature, error = %err, "Failed to persist feature flag value");
        }
    }

    pub async fn purge(&self, feature: &str) {
        if let Err(err) = self.try_purge(feature).await {
            tracing::error!(feature = %feature, error = %err, "Failed to purge feature flag");
        }
    }

    pub fn fake() -> FeatureFake {
        FeatureFake::new()
    }
}

/// `FeatureFake` type for feature.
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

    pub async fn try_activate(&self, feature: &str) -> syathir_core::Result<()> {
        self.manager.try_activate(feature).await
    }

    pub async fn try_activate_for(&self, feature: &str, scope: &str) -> syathir_core::Result<()> {
        self.manager.try_activate_for(feature, scope).await
    }

    pub async fn try_deactivate(&self, feature: &str) -> syathir_core::Result<()> {
        self.manager.try_deactivate(feature).await
    }

    pub async fn try_deactivate_for(&self, feature: &str, scope: &str) -> syathir_core::Result<()> {
        self.manager.try_deactivate_for(feature, scope).await
    }

    pub async fn try_set_value<'a>(
        &self,
        feature: &str,
        scope: impl Into<Option<&'a str>>,
        value: Value,
    ) -> syathir_core::Result<()> {
        self.manager.try_set_value(feature, scope, value).await
    }

    pub async fn try_purge(&self, feature: &str) -> syathir_core::Result<()> {
        self.manager.try_purge(feature).await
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

    pub async fn set_value<'a>(
        &self,
        feature: &str,
        scope: impl Into<Option<&'a str>>,
        value: Value,
    ) {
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

/// `Feature` type for feature.
pub struct Feature;

impl Feature {
    pub fn manager() -> FeatureManager {
        FeatureManager::new()
    }

    pub fn fake() -> FeatureFake {
        FeatureFake::new()
    }
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for FeatureManager {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "FeatureManager extension missing — call app.with_feature_flags(features)",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_feature_global_and_scoped_flags() {
        let mgr = FeatureManager::new();

        assert!(!mgr.active("billing_v2").await);

        mgr.activate("billing_v2").await;
        assert!(mgr.active("billing_v2").await);

        mgr.deactivate_for("billing_v2", "tenant_blocked").await;
        assert!(!mgr.active_for("billing_v2", "tenant_blocked").await);
        assert!(mgr.active_for("billing_v2", "tenant_allowed").await);
    }

    #[tokio::test]
    async fn test_feature_percentage_rollout_determinism() {
        let mgr = FeatureManager::new();
        mgr.define_percentage("canary_release", 50).await;

        let user_a_first = mgr.active_for("canary_release", "user_100").await;
        let user_a_second = mgr.active_for("canary_release", "user_100").await;
        assert_eq!(user_a_first, user_a_second);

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

        assert!(!mgr.active("beta_editor").await);
        mgr.activate("beta_editor").await;
        assert!(mgr.active("beta_editor").await);

        mgr.activate_for("new_checkout", "user_premium").await;
        assert!(mgr.active_for("new_checkout", "user_premium").await);
        assert!(!mgr.active_for("new_checkout", "user_regular").await);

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
            .with_prefix("app:flags");
        assert_eq!(drv.hash_key("new_pos"), "app:flags:new_pos");
        assert!(RedisFeatureDriver::connect("not-a-valid-url").is_err());
    }

    #[cfg(feature = "database-feature")]
    #[tokio::test]
    async fn test_database_feature_try_methods_propagate_errors() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let mgr = FeatureManager::database(db);
        assert!(mgr.try_activate("missing_table").await.is_err());
        assert!(mgr.try_purge("missing_table").await.is_err());
    }

    #[tokio::test]
    async fn test_driver_error_fails_closed_for_kill_switch_and_resolver() {
        struct FailingFeatureDriver;
        #[async_trait]
        impl FeatureDriver for FailingFeatureDriver {
            async fn get(&self, _feature: &str, _scope: Option<&str>) -> Option<Value> {
                None
            }
            async fn try_get(
                &self,
                _feature: &str,
                _scope: Option<&str>,
            ) -> Result<Option<Value>, String> {
                Err("backend unavailable".into())
            }
            async fn set(
                &self,
                _feature: &str,
                _scope: Option<&str>,
                _value: Value,
            ) -> Result<(), String> {
                Err("backend unavailable".into())
            }
            async fn purge(&self, _feature: &str) -> Result<(), String> {
                Err("backend unavailable".into())
            }
        }

        let mgr = FeatureManager::with_driver(Arc::new(FailingFeatureDriver));
        mgr.define("guarded", |_scope| async { json!(true) }).await;

        assert!(!mgr.active("guarded").await);
        assert!(!mgr.active_for("guarded", "tenant_a").await);
        assert_eq!(
            mgr.value_for("guarded", "tenant_a").await,
            Some(Value::Bool(false))
        );
    }

    #[cfg(feature = "database-feature")]
    #[tokio::test]
    async fn test_database_feature_error_fails_closed_against_resolver() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let mgr = FeatureManager::database(db);
        mgr.define("guarded", |_scope| async { json!(true) }).await;
        assert!(!mgr.active("guarded").await);
        assert!(!mgr.active_for("guarded", "tenant_a").await);
    }

    #[tokio::test]
    async fn test_feature_float_and_u64_truthiness() {
        let mgr = FeatureManager::new();
        mgr.set_value("f_zero", None, json!(0.0)).await;
        mgr.set_value("f_neg_zero", None, json!(-0.0)).await;
        mgr.set_value("f_pos", None, json!(0.5)).await;
        mgr.set_value("f_neg", None, json!(-0.25)).await;
        mgr.set_value("u_max", None, json!(u64::MAX)).await;

        assert!(!mgr.active("f_zero").await);
        assert!(!mgr.active("f_neg_zero").await);
        assert!(mgr.active("f_pos").await);
        assert!(mgr.active("f_neg").await);
        assert!(mgr.active("u_max").await);
    }

    #[tokio::test]
    async fn test_purge_does_not_delete_prefix_sibling_features() {
        let mgr = FeatureManager::new();
        mgr.activate("billing").await;
        mgr.activate_for("billing", "t1").await;
        mgr.activate("billing::v2").await;
        mgr.activate_for("billing::v2", "t1").await;

        mgr.purge("billing").await;

        assert!(!mgr.active("billing").await);
        assert!(!mgr.active_for("billing", "t1").await);
        assert!(mgr.active("billing::v2").await);
        assert!(mgr.active_for("billing::v2", "t1").await);
    }
}
