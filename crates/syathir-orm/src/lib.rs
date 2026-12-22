#![forbid(unsafe_code)]

pub mod audit;
#[cfg(feature = "clickhouse")]
pub mod clickhouse;
#[cfg(feature = "column-encryption")]
pub mod crypto;
pub mod cursor;
mod db;
pub mod ddl_ext;
pub mod decimal;
pub mod driver;
mod migrate;
pub mod outbox;
#[cfg(feature = "postgres")]
pub mod pg_ext;
pub mod profiler;
pub mod query_builder;
pub mod record;
pub mod replicated;
pub mod row_ext;
pub mod rules;
pub mod schema;
pub mod scoped;
pub mod seeder;
pub mod soft_delete;
pub mod sql;

pub use audit::{AuditEntry, AuditLog, AuditLogger, Auditable};
#[cfg(feature = "column-encryption")]
pub use crypto::{
    blind_index, decrypt_field, decrypt_field_with_aad, decrypt_field_with_aad_or_legacy,
    decrypt_field_with_aad_strict, encrypt_field, encrypt_field_with_aad, is_encrypted_field,
    EncryptionKeyring,
};
pub use cursor::{
    build_materialized_prefix_ids_sql, build_prefix_ids_sql_for_backend, CursorDirection,
    CursorPage, CursorPoint, CursorQuery,
};
pub use driver::Value as ParamValue;
pub use driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, DbErr, ExecResult,
    FromQueryResult, QueryResult, Statement, TransactionTrait, TryGetable, Value,
};
#[cfg(feature = "postgres")]
pub use pg_ext::{
    build_copy_from_stdin_sql, pg_copy_csv_in, pg_notify, PgEventListener, PgNotification,
};
pub use profiler::{
    global_query_profiler, normalize_sql_shape, set_global_query_profiler, NPlusOneAlert,
    ProfilerReport, QueryProfiler, QueryRecord,
};
pub use query_builder::{
    max_per_page_limit, DbExec, GlobalScope, KeysetPage, Page, QueryBuilder, SimplePage,
    WhereGroup, MAX_PER_PAGE,
};
pub use record::{
    preload_belongs_to, preload_has_many, preload_many_to_many, preload_morph_many, Column,
    CompatibleParam, EagerSchema, FromRow, FromRowValue, ModelQuery, Pivot, Record, RelationKind,
    RelationSpec, Row, SyncReport,
};
pub use row_ext::RowExt;
pub use rules::DbRule;
pub use schema::{Blueprint, ColumnDef, Migration, RustMigrator, Schema, SchemaStatement};
pub use scoped::{ScopedDb, ScopedTx};
pub use seeder::{DatabaseSeeder, Faker, FixtureLoader, FixtureReport, FixtureTable, Seeder};
pub use soft_delete::{SoftDeletable, SoftDeleteQuery};
pub use sql::{IntoParam, IntoParams, SqlBuilder, SqlExt, Tx};
pub use syathir_core::Result as OrmResult;
pub use syathir_macros::{FromQueryResult, FromRow as FromRowDerive};

pub use chrono;
#[cfg(feature = "clickhouse")]
pub use clickhouse::{
    ClickHouseClient, ClickHouseConfig, ClickHouseDdl, ClickHouseEngine, ClickHouseMigration,
    ClickHouseMigrator, ClickHouseQuery, ClickHouseTableBuilder,
};
pub use db::{
    is_retryable_tx_error, sql_placeholder, Backend, Db, DbManager, DbOptions, IsolationLevel,
    TxOptions,
};
pub use ddl_ext::{
    create_materialized_view_sql, create_range_partition, create_range_partition_sql,
    create_range_partition_table_sql, drop_materialized_view_sql, drop_partition,
    drop_partition_sql, lint_migration_sql, refresh_materialized_view,
    refresh_materialized_view_sql, MigrationWarning,
};
pub use decimal::Decimal;
pub use migrate::{
    boot_database, boot_database_url, boot_sqlite, default_migrator, default_seeder, env_flag,
    resolve_database_url, MigrationFile, MigrationStatus, Migrator, SqlSeeder,
};
#[allow(deprecated)]
pub use outbox::{Outbox, OutboxMessage, OutboxRelayReport};
#[cfg(feature = "postgres")]
#[allow(deprecated)]
pub use pg_ext::{
    build_copy_to_stdout_sql, pg_advisory_lock, pg_advisory_unlock, pg_advisory_xact_lock,
    pg_copy_csv_out, pg_lock_key, pg_try_advisory_lock, pg_try_advisory_xact_lock,
};
pub use replicated::{classify_statement, QueryIntent, ReplicatedDb};
pub use uuid::Uuid;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{de::DeserializeOwned, Serialize};
use syathir_core::{Result, SyathirError};
use tokio::sync::RwLock;

#[async_trait]
pub trait Model: Serialize + DeserializeOwned + Clone + Send + Sync + Sized {
    type Key: Send + Sync + Clone + Eq + std::hash::Hash;

    fn key(&self) -> Self::Key;
}

#[async_trait]
pub trait Factory: Send + Sync {
    type Model: Model;

    fn definition(&self) -> Self::Model;

    fn with_state(&self, patch: impl FnOnce(&mut Self::Model)) -> Self::Model
    where
        Self: Sized,
    {
        let mut model = self.definition();
        patch(&mut model);
        model
    }

    async fn make(&self) -> Self::Model {
        self.definition()
    }

    async fn create(&self, store: &MemoryStore<Self::Model>) -> Result<Self::Model> {
        let model = self.make().await;
        store.insert(model).await
    }

    async fn create_many(
        &self,
        store: &MemoryStore<Self::Model>,
        n: usize,
    ) -> Result<Vec<Self::Model>> {
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.create(store).await?);
        }
        Ok(out)
    }
}

#[derive(Clone)]
pub struct MemoryStore<T: Model> {
    rows: Arc<RwLock<HashMap<T::Key, T>>>,
}

impl<T: Model> Default for MemoryStore<T> {
    fn default() -> Self {
        Self {
            rows: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl<T: Model> MemoryStore<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn insert(&self, model: T) -> Result<T> {
        let key = model.key();
        self.rows.write().await.insert(key, model.clone());
        Ok(model)
    }

    pub async fn find(&self, key: &T::Key) -> Result<Option<T>> {
        Ok(self.rows.read().await.get(key).cloned())
    }

    pub async fn all(&self) -> Vec<T> {
        self.rows.read().await.values().cloned().collect()
    }

    pub async fn delete(&self, key: &T::Key) -> Result<bool> {
        Ok(self.rows.write().await.remove(key).is_some())
    }

    pub async fn count(&self) -> usize {
        self.rows.read().await.len()
    }

    pub async fn find_by<F>(&self, predicate: F) -> Option<T>
    where
        F: Fn(&T) -> bool,
    {
        self.rows
            .read()
            .await
            .values()
            .find(|item| predicate(item))
            .cloned()
    }

    pub async fn filter<F>(&self, predicate: F) -> Vec<T>
    where
        F: Fn(&T) -> bool,
    {
        self.rows
            .read()
            .await
            .values()
            .filter(|item| predicate(item))
            .cloned()
            .collect()
    }

    pub async fn clear(&self) {
        self.rows.write().await.clear();
    }
}

pub(crate) fn fnv1a_i64(input: &str) -> i64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash as i64
}

pub(crate) fn redact_url_credentials_with(url: &str, replacement: &str) -> String {
    let trimmed = url.trim();
    if let Some(scheme_end) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_end + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            let prefix = &trimmed[..scheme_end + 3];
            let rest = &after_scheme[at_pos + 1..];
            return format!("{prefix}{replacement}@{rest}");
        }
    }
    trimmed.to_string()
}

/// Redact userinfo credentials (`user:pass@`) from a database connection URL while keeping query `@` parameters intact.
pub fn redact_database_url(url: &str) -> String {
    redact_url_credentials_with(url, "***")
}

pub async fn migrate(app_root: impl AsRef<std::path::Path>) -> Result<Vec<String>> {
    let root = app_root.as_ref();
    let url = resolve_database_url(root)?;
    let db = Db::connect(&url).await?;
    default_migrator(root).up(&db).await
}

pub async fn rollback(app_root: impl AsRef<std::path::Path>, steps: u32) -> Result<Vec<String>> {
    let root = app_root.as_ref();
    let url = resolve_database_url(root)?;
    let db = Db::connect(&url).await?;
    default_migrator(root).down(&db, steps).await
}

pub async fn migration_status(
    app_root: impl AsRef<std::path::Path>,
) -> Result<Vec<MigrationStatus>> {
    let root = app_root.as_ref();
    let url = resolve_database_url(root)?;
    let db = Db::connect(&url).await?;
    default_migrator(root).status(&db).await
}

pub fn validate_sql_ident(name: &str) -> Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(SyathirError::Config(format!(
            "Invalid SQL identifier '{name}': only ASCII alphanumeric and underscore characters are permitted."
        )));
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use std::sync::atomic::{AtomicI64, Ordering};

    fn next_id() -> i64 {
        static SEQ: AtomicI64 = AtomicI64::new(1);
        SEQ.fetch_add(1, Ordering::SeqCst)
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct User {
        id: i64,
        email: String,
    }

    impl Model for User {
        type Key = i64;
        fn key(&self) -> i64 {
            self.id
        }
    }

    struct UserFactory;
    #[async_trait]
    impl Factory for UserFactory {
        type Model = User;
        fn definition(&self) -> User {
            User {
                id: next_id(),
                email: format!("user{}@example.com", next_id()),
            }
        }
    }

    #[tokio::test]
    async fn factory_creates_in_memory() {
        let store = MemoryStore::<User>::new();
        let u = UserFactory.create(&store).await.unwrap();
        assert_eq!(store.count().await, 1);
        assert!(store.find(&u.id).await.unwrap().is_some());

        let found = store.find_by(|usr| usr.email == u.email).await;
        assert!(found.is_some());
        assert_eq!(found.unwrap().id, u.id);

        let filtered = store.filter(|usr| usr.email.contains("@example.com")).await;
        assert_eq!(filtered.len(), 1);

        store.clear().await;
        assert_eq!(store.count().await, 0);
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn nested_eager_with_resolves_items_and_product() {
        let db = Db::memory().await.unwrap();
        SqlExt::exec(
            &db,
            "CREATE TABLE products (id INTEGER PRIMARY KEY, sku TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        SqlExt::exec(
            &db,
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, code TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        SqlExt::exec(
            &db,
            "CREATE TABLE order_items (id INTEGER PRIMARY KEY, order_id INTEGER NOT NULL, product_id INTEGER NOT NULL, qty INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap();

        SqlExt::exec(
            &db,
            "INSERT INTO products (id, sku) VALUES (10, 'SKU-001')",
            (),
        )
        .await
        .unwrap();
        SqlExt::exec(
            &db,
            "INSERT INTO orders (id, code) VALUES (1, 'SO-001')",
            (),
        )
        .await
        .unwrap();
        SqlExt::exec(
            &db,
            "INSERT INTO order_items (id, order_id, product_id, qty) VALUES (100, 1, 10, 5)",
            (),
        )
        .await
        .unwrap();

        let schema = EagerSchema::new()
            .has_many("orders", "items", "order_items", "order_id", "id")
            .belongs_to("order_items", "product", "products", "product_id", "id");

        let rows = QueryBuilder::new(&db.conn, "orders").rows().await.unwrap();
        let hydrated = record::resolve_eager_relations(
            &db,
            &schema,
            "orders",
            rows,
            &["items.product".to_string()],
        )
        .await
        .unwrap();

        assert_eq!(hydrated.len(), 1);
        assert_eq!(hydrated[0]["code"], "SO-001");
        assert_eq!(hydrated[0]["items"][0]["qty"], 5);
        assert_eq!(hydrated[0]["items"][0]["product"]["sku"], "SKU-001");
    }
}
