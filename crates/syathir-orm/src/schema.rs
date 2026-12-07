//! Fluent Schema Builder & Rust Migration Runner (`Schema::create`, `Schema::table`).
//!
//! Write concise, cross-database migrations in Rust without memorizing SQLite vs PostgreSQL vs MySQL DDL:
//!
//! ```ignore
//! Schema::create("products", |t| {
//!     t.id();
//!     t.string("sku").unique();
//!     t.string("name");
//!     t.decimal("price", 15, 2).default("0");
//!     t.boolean("active").default("true");
//!     t.foreign_id("category_id").references("categories").cascade_delete();
//!     t.timestamps();
//!     t.soft_deletes();
//! })
//! .run(&db)
//! .await?;
//! ```

use async_trait::async_trait;
use chrono::Utc;
use syathir_core::{Result, SyathirError};

use crate::db::Db;
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement};
use crate::query_builder::{DbExec, QueryConn};
use crate::row_ext::RowExt;
use crate::validate_sql_ident;

#[derive(Debug, Clone)]
enum ColType {
    BigIncrements,
    Uuid,
    String(u32),
    Text,
    Integer,
    BigInteger,
    Decimal(u8, u8),
    Float,
    Boolean,
    Date,
    Timestamp,
    Json,
    Binary,
}

#[derive(Debug, Clone)]
struct ForeignKeyDef {
    ref_table: String,
    ref_col: String,
    on_delete: Option<&'static str>,
}

/// Fluent column definition returned by [`Blueprint`] helper methods (`t.string("sku").unique()`).
#[derive(Debug, Clone)]
pub struct ColumnDef {
    name: String,
    col_type: ColType,
    nullable: bool,
    primary: bool,
    unique: bool,
    indexed: bool,
    default_expr: Option<String>,
    default_now: bool,
    fk: Option<ForeignKeyDef>,
}

impl ColumnDef {
    fn new(name: impl Into<String>, col_type: ColType) -> Self {
        Self {
            name: name.into(),
            col_type,
            nullable: false,
            primary: false,
            unique: false,
            indexed: false,
            default_expr: None,
            default_now: false,
            fk: None,
        }
    }

    /// Allow `NULL` values for this column.
    pub fn nullable(&mut self) -> &mut Self {
        self.nullable = true;
        self
    }

    /// Mark column as `PRIMARY KEY`.
    pub fn primary(&mut self) -> &mut Self {
        self.primary = true;
        self
    }

    /// Add `UNIQUE` constraint to this column.
    pub fn unique(&mut self) -> &mut Self {
        self.unique = true;
        self
    }

    /// Add a single-column index on this column.
    pub fn index(&mut self) -> &mut Self {
        self.indexed = true;
        self
    }

    /// Set a raw SQL default expression (e.g. `"0"`, `"true"`, `"false"`).
    pub fn default(&mut self, expr: impl Into<String>) -> &mut Self {
        self.default_expr = Some(expr.into());
        self
    }

    /// Set a safely single-quoted string literal default (e.g. `"DRAFT"` → `'DRAFT'`).
    pub fn default_str(&mut self, value: &str) -> &mut Self {
        let escaped = value.replace('\\', "\\\\").replace('\'', "''");
        self.default_expr = Some(format!("'{escaped}'"));
        self
    }

    /// Set default value to `CURRENT_TIMESTAMP`.
    pub fn default_now(&mut self) -> &mut Self {
        self.default_now = true;
        self
    }

    /// Add a foreign key referencing `<ref_table>(id)`.
    pub fn references(&mut self, ref_table: impl Into<String>) -> &mut Self {
        self.references_col(ref_table, "id")
    }

    /// Add a foreign key referencing `<ref_table>(<ref_col>)`.
    pub fn references_col(
        &mut self,
        ref_table: impl Into<String>,
        ref_col: impl Into<String>,
    ) -> &mut Self {
        self.fk = Some(ForeignKeyDef {
            ref_table: ref_table.into(),
            ref_col: ref_col.into(),
            on_delete: None,
        });
        self
    }

    /// Set `ON DELETE CASCADE` on this foreign key.
    pub fn cascade_delete(&mut self) -> &mut Self {
        if let Some(ref mut fk) = self.fk {
            fk.on_delete = Some("CASCADE");
        }
        self
    }

    /// Set `ON DELETE SET NULL` on this foreign key (also marks column nullable).
    pub fn null_on_delete(&mut self) -> &mut Self {
        self.nullable = true;
        if let Some(ref mut fk) = self.fk {
            fk.on_delete = Some("SET NULL");
        }
        self
    }

    /// Set `ON DELETE RESTRICT` on this foreign key.
    pub fn restrict_delete(&mut self) -> &mut Self {
        if let Some(ref mut fk) = self.fk {
            fk.on_delete = Some("RESTRICT");
        }
        self
    }

    fn render(&self, backend: DatabaseBackend) -> Result<String> {
        let col = validate_sql_ident(&self.name)?;

        if matches!(self.col_type, ColType::BigIncrements) {
            return Ok(match backend {
                DatabaseBackend::Postgres => format!("{col} BIGSERIAL PRIMARY KEY"),
                DatabaseBackend::Sqlite => format!("{col} INTEGER PRIMARY KEY AUTOINCREMENT"),
                DatabaseBackend::MySql => format!("{col} BIGINT AUTO_INCREMENT PRIMARY KEY"),
            });
        }

        let sql_type = match self.col_type {
            ColType::BigIncrements => unreachable!(),
            ColType::Uuid => match backend {
                DatabaseBackend::Postgres => "UUID".to_string(),
                DatabaseBackend::MySql => "VARCHAR(36)".to_string(),
                DatabaseBackend::Sqlite => "TEXT".to_string(),
            },
            ColType::String(len) => match backend {
                DatabaseBackend::Sqlite => "TEXT".to_string(),
                _ => format!("VARCHAR({len})"),
            },
            ColType::Text => "TEXT".to_string(),
            ColType::Integer => "INTEGER".to_string(),
            ColType::BigInteger => "BIGINT".to_string(),
            ColType::Decimal(p, s) => match backend {
                DatabaseBackend::MySql => format!("DECIMAL({p}, {s})"),
                _ => format!("NUMERIC({p}, {s})"),
            },
            ColType::Float => match backend {
                DatabaseBackend::Sqlite => "REAL".to_string(),
                _ => "DOUBLE PRECISION".to_string(),
            },
            ColType::Boolean => "BOOLEAN".to_string(),
            ColType::Date => match backend {
                DatabaseBackend::Sqlite => "TEXT".to_string(),
                _ => "DATE".to_string(),
            },
            ColType::Timestamp => match backend {
                DatabaseBackend::Postgres => "TIMESTAMPTZ".to_string(),
                DatabaseBackend::MySql => "DATETIME".to_string(),
                DatabaseBackend::Sqlite => "TEXT".to_string(),
            },
            ColType::Json => match backend {
                DatabaseBackend::Postgres => "JSONB".to_string(),
                DatabaseBackend::MySql => "JSON".to_string(),
                DatabaseBackend::Sqlite => "TEXT".to_string(),
            },
            ColType::Binary => match backend {
                DatabaseBackend::Postgres => "BYTEA".to_string(),
                DatabaseBackend::MySql => "LONGBLOB".to_string(),
                DatabaseBackend::Sqlite => "BLOB".to_string(),
            },
        };

        let mut parts = vec![col.to_string(), sql_type];
        if self.primary {
            parts.push("PRIMARY KEY".to_string());
        } else if !self.nullable {
            parts.push("NOT NULL".to_string());
        }
        if self.unique {
            parts.push("UNIQUE".to_string());
        }
        if self.default_now {
            parts.push("DEFAULT CURRENT_TIMESTAMP".to_string());
        } else if let Some(ref expr) = self.default_expr {
            parts.push(format!("DEFAULT {expr}"));
        }
        if let Some(ref fk) = self.fk {
            let rt = validate_sql_ident(&fk.ref_table)?;
            let rc = validate_sql_ident(&fk.ref_col)?;
            let mut clause = format!("REFERENCES {rt}({rc})");
            if let Some(action) = fk.on_delete {
                clause.push_str(&format!(" ON DELETE {action}"));
            }
            parts.push(clause);
        }

        Ok(parts.join(" "))
    }
}

#[derive(Debug, Clone)]
struct IndexDef {
    cols: Vec<String>,
    unique: bool,
}

/// Table schema blueprint passed to [`Schema::create`] and [`Schema::table`].
#[derive(Debug, Default)]
pub struct Blueprint {
    columns: Vec<ColumnDef>,
    indexes: Vec<IndexDef>,
    fulltext_indexes: Vec<Vec<String>>,
    drop_columns: Vec<String>,
    rename_columns: Vec<(String, String)>,
    partition_by: Option<(&'static str, String)>,
}

impl Blueprint {
    /// Add auto-incrementing primary key column named `id`.
    pub fn id(&mut self) -> &mut ColumnDef {
        self.big_increments("id")
    }

    /// Declare PostgreSQL `PARTITION BY RANGE (<column>)` (e.g. monthly audit/ledger partitions).
    pub fn partition_by_range(&mut self, column: &str) -> &mut Self {
        self.partition_by = Some(("RANGE", column.to_string()));
        self
    }

    /// Declare PostgreSQL `PARTITION BY LIST (<column>)`.
    pub fn partition_by_list(&mut self, column: &str) -> &mut Self {
        self.partition_by = Some(("LIST", column.to_string()));
        self
    }

    /// Declare PostgreSQL `PARTITION BY HASH (<column>)`.
    pub fn partition_by_hash(&mut self, column: &str) -> &mut Self {
        self.partition_by = Some(("HASH", column.to_string()));
        self
    }

    /// Add custom-named auto-incrementing primary key column.
    pub fn big_increments(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::BigIncrements))
    }

    /// Add a `UUID` column (`UUID` on PG, `VARCHAR(36)` on MySQL, `TEXT` on SQLite).
    pub fn uuid(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Uuid))
    }

    /// Add a `VARCHAR(255)` string column.
    pub fn string(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::String(255)))
    }

    /// Add a `VARCHAR(len)` string column.
    pub fn string_len(&mut self, name: &str, len: u32) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::String(len)))
    }

    /// Add an unbounded `TEXT` column.
    pub fn text(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Text))
    }

    /// Add a 32-bit `INTEGER` column.
    pub fn integer(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Integer))
    }

    /// Add a 64-bit `BIGINT` column.
    pub fn big_integer(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::BigInteger))
    }

    /// Add a `BIGINT` foreign key column (chain `.references("other_table").cascade_delete()`).
    pub fn foreign_id(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::BigInteger))
    }

    /// Add a fixed-precision decimal column (`NUMERIC(precision, scale)` / `DECIMAL(precision, scale)`).
    pub fn decimal(&mut self, name: &str, precision: u8, scale: u8) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Decimal(precision, scale)))
    }

    /// Add a floating-point column (`DOUBLE PRECISION` / `REAL`).
    pub fn float(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Float))
    }

    /// Add a `BOOLEAN` column.
    pub fn boolean(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Boolean))
    }

    /// Add a `DATE` column.
    pub fn date(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Date))
    }

    /// Add a timestamp column (`TIMESTAMPTZ` on PG, `DATETIME` on MySQL, `TEXT` on SQLite).
    pub fn timestamp(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Timestamp))
    }

    /// Add a JSON column (`JSONB` on PG, `JSON` on MySQL, `TEXT` on SQLite).
    pub fn json(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Json))
    }

    /// Add a binary blob column (`BYTEA` on PG, `LONGBLOB` on MySQL, `BLOB` on SQLite).
    pub fn binary(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Binary))
    }

    /// Add `created_at` and `updated_at` timestamp columns defaulting to `CURRENT_TIMESTAMP`.
    pub fn timestamps(&mut self) {
        self.timestamp("created_at").default_now();
        self.timestamp("updated_at").default_now();
    }

    /// Add a nullable `deleted_at` timestamp column for soft deletes.
    pub fn soft_deletes(&mut self) {
        self.timestamp("deleted_at").nullable();
    }

    /// Add a single or composite index on `cols`.
    pub fn index(&mut self, cols: &[&str]) {
        self.indexes.push(IndexDef {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            unique: false,
        });
    }

    /// Add a single or composite `UNIQUE` index on `cols`.
    pub fn unique_index(&mut self, cols: &[&str]) {
        self.indexes.push(IndexDef {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            unique: true,
        });
    }

    /// Add a Full-Text Search index across `cols`:
    /// - **PostgreSQL**: `GIN (to_tsvector('simple', coalesce(c1, '') || ' ' || ...))`
    /// - **MySQL**: `FULLTEXT INDEX`
    /// - **SQLite**: safe no-op (queries fall back to escaped `LIKE`)
    pub fn fulltext_index(&mut self, cols: &[&str]) {
        if !cols.is_empty() {
            self.fulltext_indexes
                .push(cols.iter().map(|c| (*c).to_string()).collect());
        }
    }

    /// Drop an existing column (used inside [`Schema::table`]).
    pub fn drop_column(&mut self, name: &str) {
        self.drop_columns.push(name.to_string());
    }

    /// Rename an existing column (used inside [`Schema::table`]).
    pub fn rename_column(&mut self, from: &str, to: &str) {
        self.rename_columns.push((from.to_string(), to.to_string()));
    }

    fn push_col(&mut self, col: ColumnDef) -> &mut ColumnDef {
        self.columns.push(col);
        self.columns.last_mut().expect("just pushed")
    }
}

enum SchemaOp {
    Create { table: String, blueprint: Blueprint },
    Alter { table: String, blueprint: Blueprint },
    Drop { table: String, if_exists: bool },
    Rename { from: String, to: String },
    CreateRangePartition {
        parent: String,
        partition: String,
        from: String,
        to: String,
    },
    CreateMaterializedView {
        name: String,
        select_sql: String,
    },
    RefreshMaterializedView {
        name: String,
        concurrently: bool,
    },
    DropMaterializedView {
        name: String,
        if_exists: bool,
    },
}

/// Executable DDL operation built via [`Schema::create`], [`Schema::table`], [`Schema::drop`], etc.
pub struct SchemaStatement {
    op: SchemaOp,
}

impl SchemaStatement {
    /// Compile this schema operation into backend-specific SQL DDL statements.
    pub fn to_sql(&self, backend: DatabaseBackend) -> Result<Vec<String>> {
        match &self.op {
            SchemaOp::Create { table, blueprint } => {
                let tbl = validate_sql_ident(table)?;
                if blueprint.columns.is_empty() {
                    return Err(SyathirError::Validation(format!(
                        "Schema::create('{tbl}') requires at least 1 column"
                    )));
                }
                let mut col_defs = Vec::with_capacity(blueprint.columns.len());
                let mut stmts = Vec::new();
                for col in &blueprint.columns {
                    col_defs.push(col.render(backend)?);
                }
                let partition_suffix = match (&blueprint.partition_by, backend) {
                    (Some((strategy, col)), DatabaseBackend::Postgres) => {
                        let c = validate_sql_ident(col)?;
                        format!(" PARTITION BY {strategy} ({c})")
                    }
                    _ => String::new(),
                };
                stmts.push(format!(
                    "CREATE TABLE IF NOT EXISTS {tbl} (\n    {}\n){partition_suffix}",
                    col_defs.join(",\n    ")
                ));
                // Single-column .index() flags
                for col in &blueprint.columns {
                    if col.indexed {
                        let c = validate_sql_ident(&col.name)?;
                        let idx_name = format!("idx_{tbl}_{c}");
                        stmts.push(Self::create_index_sql(backend, false, &idx_name, tbl, &[c]));
                    }
                }
                // Explicit composite/single indexes
                for idx in &blueprint.indexes {
                    if idx.cols.is_empty() {
                        continue;
                    }
                    let mut validated = Vec::with_capacity(idx.cols.len());
                    for c in &idx.cols {
                        validated.push(validate_sql_ident(c)?);
                    }
                    let prefix = if idx.unique { "uq" } else { "idx" };
                    let idx_name = format!("{prefix}_{tbl}_{}", validated.join("_"));
                    stmts.push(Self::create_index_sql(
                        backend,
                        idx.unique,
                        &idx_name,
                        tbl,
                        &validated,
                    ));
                }
                for ft_cols in &blueprint.fulltext_indexes {
                    if let Some(s) = Self::create_fulltext_index_sql(backend, tbl, ft_cols)? {
                        stmts.push(s);
                    }
                }
                Ok(stmts)
            }
            SchemaOp::Alter { table, blueprint } => {
                let tbl = validate_sql_ident(table)?;
                let mut stmts = Vec::new();
                for col in &blueprint.columns {
                    let rendered = col.render(backend)?;
                    stmts.push(format!("ALTER TABLE {tbl} ADD COLUMN {rendered}"));
                    if col.indexed {
                        let c = validate_sql_ident(&col.name)?;
                        let idx_name = format!("idx_{tbl}_{c}");
                        stmts.push(Self::create_index_sql(backend, false, &idx_name, tbl, &[c]));
                    }
                }
                for (from, to) in &blueprint.rename_columns {
                    let f = validate_sql_ident(from)?;
                    let t = validate_sql_ident(to)?;
                    stmts.push(format!("ALTER TABLE {tbl} RENAME COLUMN {f} TO {t}"));
                }
                for col in &blueprint.drop_columns {
                    let c = validate_sql_ident(col)?;
                    stmts.push(format!("ALTER TABLE {tbl} DROP COLUMN {c}"));
                }
                for idx in &blueprint.indexes {
                    if idx.cols.is_empty() {
                        continue;
                    }
                    let mut validated = Vec::with_capacity(idx.cols.len());
                    for c in &idx.cols {
                        validated.push(validate_sql_ident(c)?);
                    }
                    let prefix = if idx.unique { "uq" } else { "idx" };
                    let idx_name = format!("{prefix}_{tbl}_{}", validated.join("_"));
                    stmts.push(Self::create_index_sql(
                        backend,
                        idx.unique,
                        &idx_name,
                        tbl,
                        &validated,
                    ));
                }
                for ft_cols in &blueprint.fulltext_indexes {
                    if let Some(s) = Self::create_fulltext_index_sql(backend, tbl, ft_cols)? {
                        stmts.push(s);
                    }
                }
                Ok(stmts)
            }
            SchemaOp::Drop { table, if_exists } => {
                let tbl = validate_sql_ident(table)?;
                if *if_exists {
                    Ok(vec![format!("DROP TABLE IF EXISTS {tbl}")])
                } else {
                    Ok(vec![format!("DROP TABLE {tbl}")])
                }
            }
            SchemaOp::Rename { from, to } => {
                let f = validate_sql_ident(from)?;
                let t = validate_sql_ident(to)?;
                Ok(vec![format!("ALTER TABLE {f} RENAME TO {t}")])
            }
            SchemaOp::CreateRangePartition {
                parent,
                partition,
                from,
                to,
            } => {
                let p = validate_sql_ident(parent)?;
                let part = validate_sql_ident(partition)?;
                let f = from.replace('\'', "''");
                let t = to.replace('\'', "''");
                Ok(vec![format!(
                    "CREATE TABLE IF NOT EXISTS {part} PARTITION OF {p} FOR VALUES FROM ('{f}') TO ('{t}')"
                )])
            }
            SchemaOp::CreateMaterializedView { name, select_sql } => {
                let v = validate_sql_ident(name)?;
                Ok(vec![format!(
                    "CREATE MATERIALIZED VIEW IF NOT EXISTS {v} AS {select_sql}"
                )])
            }
            SchemaOp::RefreshMaterializedView { name, concurrently } => {
                let v = validate_sql_ident(name)?;
                let conc = if *concurrently { "CONCURRENTLY " } else { "" };
                Ok(vec![format!("REFRESH MATERIALIZED VIEW {conc}{v}")])
            }
            SchemaOp::DropMaterializedView { name, if_exists } => {
                let v = validate_sql_ident(name)?;
                let ie = if *if_exists { "IF EXISTS " } else { "" };
                Ok(vec![format!("DROP MATERIALIZED VIEW {ie}{v}")])
            }
        }
    }

    fn create_index_sql(
        backend: DatabaseBackend,
        unique: bool,
        idx_name: &str,
        table: &str,
        cols: &[&str],
    ) -> String {
        let uq = if unique { "UNIQUE " } else { "" };
        match backend {
            DatabaseBackend::MySql => {
                format!("CREATE {uq}INDEX {idx_name} ON {table} ({})", cols.join(", "))
            }
            _ => format!(
                "CREATE {uq}INDEX IF NOT EXISTS {idx_name} ON {table} ({})",
                cols.join(", ")
            ),
        }
    }

    fn create_fulltext_index_sql(
        backend: DatabaseBackend,
        table: &str,
        cols: &[String],
    ) -> Result<Option<String>> {
        if cols.is_empty() {
            return Ok(None);
        }
        let mut validated = Vec::with_capacity(cols.len());
        for c in cols {
            validated.push(validate_sql_ident(c)?);
        }
        let idx_name = format!("fts_{table}_{}", validated.join("_"));
        match backend {
            DatabaseBackend::Postgres => {
                let expr = validated
                    .iter()
                    .map(|c| format!("coalesce({c}, '')"))
                    .collect::<Vec<_>>()
                    .join(" || ' ' || ");
                Ok(Some(format!(
                    "CREATE INDEX IF NOT EXISTS {idx_name} ON {table} USING gin(to_tsvector('simple', {expr}))"
                )))
            }
            DatabaseBackend::MySql => Ok(Some(format!(
                "CREATE FULLTEXT INDEX {idx_name} ON {table} ({})",
                validated.join(", ")
            ))),
            DatabaseBackend::Sqlite => Ok(None),
        }
    }

    /// Execute all generated DDL statements on `&Db` or `&Tx`.
    pub async fn run<E: DbExec>(self, exec: &E) -> Result<()> {
        let conn = exec.as_query_conn();
        let backend = match conn {
            QueryConn::Db(c) => c.get_database_backend(),
            QueryConn::Tx(t) => t.get_database_backend(),
        };
        let statements = self.to_sql(backend)?;
        for sql in statements {
            let stmt = Statement::from_string(backend, sql);
            match conn {
                QueryConn::Db(c) => c.execute(stmt).await,
                QueryConn::Tx(t) => t.execute(stmt).await,
            }
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }
}

/// Fluent schema facade (`Schema::create`, `Schema::table`, `Schema::drop_if_exists`, `Schema::has_table`).
pub struct Schema;

/// Syathir-native alias for [`Blueprint`] used in `Schema::create` / `Schema::table` closures.
pub type TableBuilder = Blueprint;

impl Schema {
    /// Create a new table using a fluent [`Blueprint`].
    pub fn create(table: impl Into<String>, f: impl FnOnce(&mut Blueprint)) -> SchemaStatement {
        let mut blueprint = Blueprint::default();
        f(&mut blueprint);
        SchemaStatement {
            op: SchemaOp::Create {
                table: table.into(),
                blueprint,
            },
        }
    }

    /// Alter an existing table using a fluent [`Blueprint`].
    pub fn table(table: impl Into<String>, f: impl FnOnce(&mut Blueprint)) -> SchemaStatement {
        let mut blueprint = Blueprint::default();
        f(&mut blueprint);
        SchemaStatement {
            op: SchemaOp::Alter {
                table: table.into(),
                blueprint,
            },
        }
    }

    /// Drop a table (`DROP TABLE table`).
    pub fn drop(table: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Drop {
                table: table.into(),
                if_exists: false,
            },
        }
    }

    /// Drop a table if it exists (`DROP TABLE IF EXISTS table`).
    pub fn drop_if_exists(table: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Drop {
                table: table.into(),
                if_exists: true,
            },
        }
    }

    /// Rename a table (`ALTER TABLE from RENAME TO to`).
    pub fn rename(from: impl Into<String>, to: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Rename {
                from: from.into(),
                to: to.into(),
            },
        }
    }

    /// Create a PostgreSQL range partition child table
    /// (`CREATE TABLE IF NOT EXISTS <partition> PARTITION OF <parent> FOR VALUES FROM ('<from>') TO ('<to>')`).
    pub fn create_range_partition(
        parent: impl Into<String>,
        partition: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::CreateRangePartition {
                parent: parent.into(),
                partition: partition.into(),
                from: from.into(),
                to: to.into(),
            },
        }
    }

    /// Create a PostgreSQL Materialized View (`CREATE MATERIALIZED VIEW IF NOT EXISTS <name> AS <select_sql>`).
    pub fn create_materialized_view(
        name: impl Into<String>,
        select_sql: impl Into<String>,
    ) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::CreateMaterializedView {
                name: name.into(),
                select_sql: select_sql.into(),
            },
        }
    }

    /// Refresh a PostgreSQL Materialized View (`REFRESH MATERIALIZED VIEW [CONCURRENTLY] <name>`).
    pub fn refresh_materialized_view(
        name: impl Into<String>,
        concurrently: bool,
    ) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::RefreshMaterializedView {
                name: name.into(),
                concurrently,
            },
        }
    }

    /// Drop a PostgreSQL Materialized View (`DROP MATERIALIZED VIEW IF EXISTS <name>`).
    pub fn drop_materialized_view(name: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::DropMaterializedView {
                name: name.into(),
                if_exists: true,
            },
        }
    }

    /// Check whether `table` exists in the database.
    pub async fn has_table<E: DbExec>(exec: &E, table: &str) -> Result<bool> {
        let tbl = validate_sql_ident(table)?;
        let conn = exec.as_query_conn();
        let backend = match conn {
            QueryConn::Db(c) => c.get_database_backend(),
            QueryConn::Tx(t) => t.get_database_backend(),
        };
        let (sql, vals) = match backend {
            DatabaseBackend::Sqlite => (
                "SELECT 1 AS ok FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
                vec![tbl.to_string().into()],
            ),
            DatabaseBackend::Postgres => (
                "SELECT 1 AS ok FROM information_schema.tables WHERE table_schema = 'public' AND table_name = $1 LIMIT 1",
                vec![tbl.to_string().into()],
            ),
            DatabaseBackend::MySql => (
                "SELECT 1 AS ok FROM information_schema.tables WHERE table_name = ? LIMIT 1",
                vec![tbl.to_string().into()],
            ),
        };
        let stmt = Statement::from_sql_and_values(backend, sql, vals);
        let row = match conn {
            QueryConn::Db(c) => c.query_one(stmt).await,
            QueryConn::Tx(t) => t.query_one(stmt).await,
        }
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(row.is_some())
    }
}

/// Trait for writing migrations directly in Rust using [`Schema`] blueprints.
#[async_trait]
pub trait Migration: Send + Sync {
    /// Unique migration name (e.g. `"20261206_01_create_products"`).
    fn name(&self) -> &'static str;

    /// Apply this migration.
    async fn up(&self, db: &Db) -> Result<()>;

    /// Roll back this migration.
    async fn down(&self, db: &Db) -> Result<()>;
}

/// Runs Rust [`Migration`] structs with batch tracking in `_syathir_migrations`.
#[derive(Default)]
pub struct RustMigrator {
    migrations: Vec<Box<dyn Migration>>,
}

impl RustMigrator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a [`Migration`] to be executed in registration order.
    #[allow(clippy::should_implement_trait)]
    pub fn add<M: Migration + 'static>(mut self, migration: M) -> Self {
        self.migrations.push(Box::new(migration));
        self
    }

    async fn ensure_tracking_table(db: &Db) -> Result<()> {
        let backend = db.conn.get_database_backend();
        let sql = "CREATE TABLE IF NOT EXISTS _syathir_migrations (
            name VARCHAR(255) PRIMARY KEY,
            batch INTEGER NOT NULL,
            applied_at VARCHAR(64) NOT NULL
        )";
        db.conn
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    /// Run all pending Rust migrations and return the list of newly applied migration names.
    pub async fn up(&self, db: &Db) -> Result<Vec<String>> {
        Self::ensure_tracking_table(db).await?;
        let backend = db.conn.get_database_backend();
        let rows = db
            .conn
            .query_all(Statement::from_string(
                backend,
                "SELECT name, batch FROM _syathir_migrations",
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
                "INSERT INTO _syathir_migrations (name, batch, applied_at) VALUES ($1, $2, $3)"
            } else {
                "INSERT INTO _syathir_migrations (name, batch, applied_at) VALUES (?, ?, ?)"
            };
            db.conn
                .execute(Statement::from_sql_and_values(
                    backend,
                    ins_sql,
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

    /// Roll back the last `steps` migration batches and return the rolled-back migration names.
    pub async fn down(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        Self::ensure_tracking_table(db).await?;
        let backend = db.conn.get_database_backend();
        let mut rolled = Vec::new();

        for _ in 0..steps {
            let max_row = db
                .conn
                .query_one(Statement::from_string(
                    backend,
                    "SELECT MAX(batch) AS max_batch FROM _syathir_migrations",
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let Some(batch) = max_row.and_then(|r| r.i32("max_batch")) else {
                break;
            };

            let sel_sql = if backend == DatabaseBackend::Postgres {
                "SELECT name FROM _syathir_migrations WHERE batch = $1"
            } else {
                "SELECT name FROM _syathir_migrations WHERE batch = ?"
            };
            let rows = db
                .conn
                .query_all(Statement::from_sql_and_values(
                    backend,
                    sel_sql,
                    [batch.into()],
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let batch_names: std::collections::HashSet<String> =
                rows.iter().filter_map(|r| r.str("name")).collect();

            for m in self.migrations.iter().rev() {
                if !batch_names.contains(m.name()) {
                    continue;
                }
                m.down(db).await?;
                let del_sql = if backend == DatabaseBackend::Postgres {
                    "DELETE FROM _syathir_migrations WHERE name = $1"
                } else {
                    "DELETE FROM _syathir_migrations WHERE name = ?"
                };
                db.conn
                    .execute(Statement::from_sql_and_values(
                        backend,
                        del_sql,
                        [m.name().to_string().into()],
                    ))
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                rolled.push(m.name().to_string());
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

    #[tokio::test]
    async fn schema_blueprint_create_alter_and_rust_migrator() {
        let db = Db::memory().await.unwrap();

        // Check PostgreSQL DDL output too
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

        // Run RustMigrator up/down
        let migrator = RustMigrator::new()
            .add(CreateCategories)
            .add(CreateProducts);
        let applied = migrator.up(&db).await.unwrap();
        assert_eq!(applied.len(), 2);
        assert!(Schema::has_table(&db, "categories").await.unwrap());
        assert!(Schema::has_table(&db, "products").await.unwrap());

        // Idempotent second run
        assert!(migrator.up(&db).await.unwrap().is_empty());

        // Alter table (add column)
        Schema::table("products", |t| {
            t.string("barcode").nullable().index();
        })
        .run(&db)
        .await
        .unwrap();

        // Rollback batch
        let rolled = migrator.down(&db, 1).await.unwrap();
        assert_eq!(rolled.len(), 2);
        assert!(!Schema::has_table(&db, "products").await.unwrap());
        assert!(!Schema::has_table(&db, "categories").await.unwrap());
    }
}
