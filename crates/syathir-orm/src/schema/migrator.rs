use super::*;

/// Defines a Laravel-style Rust [`Migration`] without `#[async_trait]` boilerplate.
///
/// ```rust,ignore
/// syathir::migration!(CreateProductsTable, "001_create_products_table",
///     up(db) {
///         Schema::create("products", |t| {
///             t.id();
///             t.big_integer("tenant_id").index();
///             t.rls_tenant("tenant_id");
///             t.string_len("sku", 64);
///             t.timestamps();
///         }).run(db).await
///     },
///     down(db) {
///         Schema::drop_if_exists("products").run(db).await
///     }
/// );
/// ```
#[macro_export]
macro_rules! migration {
    ($struct_name:ident, $mig_name:expr, up($up_db:ident) $up_body:block, down($down_db:ident) $down_body:block $(,)?) => {
        pub struct $struct_name;

        #[$crate::async_trait_reexport]
        impl $crate::Migration for $struct_name {
            fn name(&self) -> &'static str {
                $mig_name
            }

            async fn up(&self, $up_db: &$crate::Db) -> $crate::Result<()> $up_body

            async fn down(&self, $down_db: &$crate::Db) -> $crate::Result<()> $down_body
        }
    };
}

/// Trait defining `Migration` behavior for migrator.
#[async_trait]
pub trait Migration: Send + Sync {
    fn name(&self) -> &'static str;

    async fn up(&self, db: &Db) -> Result<()>;

    async fn down(&self, db: &Db) -> Result<()>;
}

/// `RustMigrator` type for migrator.
pub struct RustMigrator {
    migrations: Vec<Box<dyn Migration>>,
    table_name: String,
}

impl Default for RustMigrator {
    fn default() -> Self {
        Self {
            migrations: Vec::new(),
            table_name: syathir_core::env_or("RUST_MIGRATIONS_TABLE", "_syathir_migrations"),
        }
    }
}

impl RustMigrator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    #[allow(clippy::should_implement_trait)]
    pub fn add<M: Migration + 'static>(mut self, migration: M) -> Self {
        self.migrations.push(Box::new(migration));
        self
    }

    fn validated_table(&self) -> Result<String> {
        Ok(validate_sql_ident(&self.table_name)?.to_string())
    }

    async fn ensure_tracking_table(&self, db: &Db) -> Result<()> {
        let table = self.validated_table()?;
        let backend = db.conn.get_database_backend();
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                name VARCHAR(255) PRIMARY KEY,
                batch INTEGER NOT NULL,
                applied_at VARCHAR(64) NOT NULL
            )"
        );
        db.conn
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    fn lock_key(&self) -> i64 {
        crate::fnv1a_i64(&format!("syathir_rust_migrate:{}", self.table_name))
    }

    pub async fn up(&self, db: &Db) -> Result<Vec<String>> {
        let lock_key = self.lock_key();
        let lock = crate::migrate::acquire_migration_lock(db, lock_key).await?;
        let res = self.up_unlocked(db).await;
        lock.release().await;
        res
    }

    async fn up_unlocked(&self, db: &Db) -> Result<Vec<String>> {
        self.ensure_tracking_table(db).await?;
        let table = self.validated_table()?;
        let backend = db.conn.get_database_backend();
        let rows = db
            .conn
            .query_all(Statement::from_string(
                backend,
                format!("SELECT name, batch FROM {table}"),
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let mut applied_names = std::collections::HashSet::new();
        let mut max_batch: i32 = 0;
        for r in rows {
            if let Some(n) = r.str("name") {
                applied_names.insert(n);
            }
            if let Some(b) = r.i32("batch") {
                max_batch = max_batch.max(b);
            }
        }

        let next_batch = max_batch + 1;
        let mut ran = Vec::new();
        for m in &self.migrations {
            if applied_names.contains(m.name()) {
                continue;
            }
            m.up(db).await?;
            let ins_sql = if backend == DatabaseBackend::Postgres {
                format!("INSERT INTO {table} (name, batch, applied_at) VALUES ($1, $2, $3)")
            } else {
                format!("INSERT INTO {table} (name, batch, applied_at) VALUES (?, ?, ?)")
            };
            db.conn
                .execute(Statement::from_sql_and_values(
                    backend,
                    &ins_sql,
                    [
                        m.name().to_string().into(),
                        next_batch.into(),
                        Utc::now().to_rfc3339().into(),
                    ],
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            ran.push(m.name().to_string());
        }
        Ok(ran)
    }

    pub async fn down(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        let lock_key = self.lock_key();
        let lock = crate::migrate::acquire_migration_lock(db, lock_key).await?;
        let res = self.down_unlocked(db, steps).await;
        lock.release().await;
        res
    }

    async fn down_unlocked(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        self.ensure_tracking_table(db).await?;
        let table = self.validated_table()?;
        let backend = db.conn.get_database_backend();
        let mut rolled = Vec::new();

        for _ in 0..steps {
            let max_row = db
                .conn
                .query_one(Statement::from_string(
                    backend,
                    format!("SELECT MAX(batch) AS max_batch FROM {table}"),
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let Some(batch) = max_row.and_then(|r| r.i32("max_batch")) else {
                break;
            };

            let sel_sql = if backend == DatabaseBackend::Postgres {
                format!("SELECT name FROM {table} WHERE batch = $1")
            } else {
                format!("SELECT name FROM {table} WHERE batch = ?")
            };
            let rows = db
                .conn
                .query_all(Statement::from_sql_and_values(
                    backend,
                    &sel_sql,
                    [batch.into()],
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let batch_names: std::collections::HashSet<String> =
                rows.iter().filter_map(|r| r.str("name")).collect();

            let registered_names: std::collections::HashSet<&str> =
                self.migrations.iter().map(|m| m.name()).collect();
            let mut missing: Vec<String> = batch_names
                .iter()
                .filter(|name| !registered_names.contains(name.as_str()))
                .cloned()
                .collect();
            if !missing.is_empty() {
                missing.sort();
                return Err(SyathirError::Validation(format!(
                    "Cannot roll back migration batch {batch}: unregistered migration(s): {}",
                    missing.join(", ")
                )));
            }

            let mut rolled_in_batch = 0usize;
            for m in self.migrations.iter().rev() {
                if !batch_names.contains(m.name()) {
                    continue;
                }
                m.down(db).await?;
                let del_sql = if backend == DatabaseBackend::Postgres {
                    format!("DELETE FROM {table} WHERE name = $1")
                } else {
                    format!("DELETE FROM {table} WHERE name = ?")
                };
                db.conn
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &del_sql,
                        [m.name().to_string().into()],
                    ))
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                rolled.push(m.name().to_string());
                rolled_in_batch += 1;
            }
            if rolled_in_batch == 0 {
                break;
            }
        }
        Ok(rolled)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    struct CreateCategories;
    #[async_trait]
    impl Migration for CreateCategories {
        fn name(&self) -> &'static str {
            "20261206_01_create_categories"
        }
        async fn up(&self, db: &Db) -> Result<()> {
            Schema::create("categories", |t| {
                t.id();
                t.string("name").unique();
                t.timestamps();
            })
            .run(db)
            .await
        }
        async fn down(&self, db: &Db) -> Result<()> {
            Schema::drop_if_exists("categories").run(db).await
        }
    }

    struct CreateProducts;
    #[async_trait]
    impl Migration for CreateProducts {
        fn name(&self) -> &'static str {
            "20261206_02_create_products"
        }
        async fn up(&self, db: &Db) -> Result<()> {
            Schema::create("products", |t| {
                t.id();
                t.string_len("sku", 64).unique().index();
                t.string("name");
                t.decimal("price", 15, 2).default("0");
                t.integer("stock").default("0");
                t.boolean("active").default("true");
                t.foreign_id("category_id")
                    .references("categories")
                    .cascade_delete();
                t.timestamps();
                t.soft_deletes();
                t.index(&["active", "category_id"]);
            })
            .run(db)
            .await
        }
        async fn down(&self, db: &Db) -> Result<()> {
            Schema::drop_if_exists("products").run(db).await
        }
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn schema_blueprint_create_alter_and_rust_migrator() {
        let db = Db::memory().await.unwrap();

        let pg_sql = Schema::create("products", |t| {
            t.id();
            t.string("sku").unique();
            t.json("meta").nullable();
            t.timestamps();
        })
        .to_sql(DatabaseBackend::Postgres)
        .unwrap();
        assert!(pg_sql[0].contains("BIGSERIAL PRIMARY KEY"));
        assert!(pg_sql[0].contains("JSONB"));
        assert!(pg_sql[0].contains("TIMESTAMPTZ"));

        let migrator = RustMigrator::new()
            .add(CreateCategories)
            .add(CreateProducts);
        let applied = migrator.up(&db).await.unwrap();
        assert_eq!(applied.len(), 2);
        assert!(Schema::has_table(&db, "categories").await.unwrap());
        assert!(Schema::has_table(&db, "products").await.unwrap());

        assert!(migrator.up(&db).await.unwrap().is_empty());

        Schema::table("products", |t| {
            t.string("barcode").nullable().index();
        })
        .run(&db)
        .await
        .unwrap();

        let rolled = migrator.down(&db, 1).await.unwrap();
        assert_eq!(rolled.len(), 2);
        assert!(!Schema::has_table(&db, "products").await.unwrap());
        assert!(!Schema::has_table(&db, "categories").await.unwrap());
    }
}
