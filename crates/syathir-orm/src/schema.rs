use async_trait::async_trait;
use chrono::Utc;
use syathir_core::{Result, SyathirError};

use crate::db::Db;
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement};
use crate::query_builder::{DbExec, QueryConn};
use crate::row_ext::RowExt;
use crate::validate_sql_ident;

fn validate_ddl_expr(expr: &str, kind: &str) -> Result<()> {
    let trimmed = expr.trim();
    if trimmed.is_empty()
        || trimmed.contains(';')
        || trimmed.contains("--")
        || trimmed.contains("/*")
        || trimmed.contains("*/")
        || trimmed.contains('\0')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid SQL {kind} expression"
        )));
    }
    Ok(())
}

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

#[derive(Debug, Clone)]
pub struct ColumnDef {
    name: String,
    col_type: ColType,
    nullable: bool,
    primary: bool,
    unique: bool,
    indexed: bool,
    default_expr: Option<String>,
    default_literal: Option<String>,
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
            default_literal: None,
            default_now: false,
            fk: None,
        }
    }

    pub fn nullable(&mut self) -> &mut Self {
        self.nullable = true;
        self
    }

    pub fn primary(&mut self) -> &mut Self {
        self.primary = true;
        self
    }

    pub fn unique(&mut self) -> &mut Self {
        self.unique = true;
        self
    }

    pub fn index(&mut self) -> &mut Self {
        self.indexed = true;
        self
    }

    pub fn default(&mut self, expr: impl Into<String>) -> &mut Self {
        self.default_literal = None;
        self.default_expr = Some(expr.into());
        self
    }

    pub fn default_str(&mut self, value: &str) -> &mut Self {
        self.default_expr = None;
        self.default_literal = Some(value.to_string());
        self
    }

    pub fn default_now(&mut self) -> &mut Self {
        self.default_now = true;
        self
    }

    pub fn references(&mut self, ref_table: impl Into<String>) -> &mut Self {
        self.references_col(ref_table, "id")
    }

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

    pub fn cascade_delete(&mut self) -> &mut Self {
        if let Some(ref mut fk) = self.fk {
            fk.on_delete = Some("CASCADE");
        }
        self
    }

    pub fn null_on_delete(&mut self) -> &mut Self {
        self.nullable = true;
        if let Some(ref mut fk) = self.fk {
            fk.on_delete = Some("SET NULL");
        }
        self
    }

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
        } else if let Some(ref lit) = self.default_literal {
            if lit.contains('\0') {
                return Err(SyathirError::Validation(
                    "DEFAULT literal must not contain NUL bytes".into(),
                ));
            }
            let mut escaped = lit.replace('\'', "''");
            if matches!(backend, DatabaseBackend::MySql) {
                escaped = lit.replace('\\', "\\\\").replace('\'', "''");
            }
            parts.push(format!("DEFAULT '{escaped}'"));
        } else if let Some(ref expr) = self.default_expr {
            validate_ddl_expr(expr, "DEFAULT")?;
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
    using: Option<&'static str>,
    where_clause: Option<String>,
}

#[derive(Debug, Default)]
pub struct Blueprint {
    columns: Vec<ColumnDef>,
    checks: Vec<(String, String)>,
    indexes: Vec<IndexDef>,
    fulltext_indexes: Vec<Vec<String>>,
    drop_columns: Vec<String>,
    rename_columns: Vec<(String, String)>,
    partition_by: Option<(&'static str, String)>,
}

impl Blueprint {

    pub fn id(&mut self) -> &mut ColumnDef {
        self.big_increments("id")
    }

    pub fn partition_by_range(&mut self, column: &str) -> &mut Self {
        self.partition_by = Some(("RANGE", column.to_string()));
        self
    }

    pub fn partition_by_list(&mut self, column: &str) -> &mut Self {
        self.partition_by = Some(("LIST", column.to_string()));
        self
    }

    pub fn partition_by_hash(&mut self, column: &str) -> &mut Self {
        self.partition_by = Some(("HASH", column.to_string()));
        self
    }

    pub fn big_increments(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::BigIncrements))
    }

    pub fn uuid(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Uuid))
    }

    pub fn string(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::String(255)))
    }

    pub fn string_len(&mut self, name: &str, len: u32) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::String(len)))
    }

    pub fn text(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Text))
    }

    pub fn integer(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Integer))
    }

    pub fn big_integer(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::BigInteger))
    }

    pub fn foreign_id(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::BigInteger))
    }

    pub fn decimal(&mut self, name: &str, precision: u8, scale: u8) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Decimal(precision, scale)))
    }

    pub fn float(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Float))
    }

    pub fn boolean(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Boolean))
    }

    pub fn date(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Date))
    }

    pub fn timestamp(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Timestamp))
    }

    pub fn json(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Json))
    }

    pub fn binary(&mut self, name: &str) -> &mut ColumnDef {
        self.push_col(ColumnDef::new(name, ColType::Binary))
    }

    pub fn timestamps(&mut self) {
        self.timestamp("created_at").default_now();
        self.timestamp("updated_at").default_now();
    }

    pub fn soft_deletes(&mut self) {
        self.timestamp("deleted_at").nullable();
    }

    pub fn check(&mut self, name: &str, expr: &str) {
        self.checks.push((name.to_string(), expr.to_string()));
    }

    pub fn index(&mut self, cols: &[&str]) {
        self.indexes.push(IndexDef {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            unique: false,
            using: None,
            where_clause: None,
        });
    }

    pub fn unique_index(&mut self, cols: &[&str]) {
        self.indexes.push(IndexDef {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            unique: true,
            using: None,
            where_clause: None,
        });
    }

    pub fn gin_index(&mut self, col: &str) {
        self.indexes.push(IndexDef {
            cols: vec![col.to_string()],
            unique: false,
            using: Some("GIN"),
            where_clause: None,
        });
    }

    pub fn partial_index(&mut self, cols: &[&str], where_clause: &str) {
        self.indexes.push(IndexDef {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            unique: false,
            using: None,
            where_clause: Some(where_clause.to_string()),
        });
    }

    pub fn unique_partial_index(&mut self, cols: &[&str], where_clause: &str) {
        self.indexes.push(IndexDef {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            unique: true,
            using: None,
            where_clause: Some(where_clause.to_string()),
        });
    }

    pub fn fulltext_index(&mut self, cols: &[&str]) {
        if !cols.is_empty() {
            self.fulltext_indexes
                .push(cols.iter().map(|c| (*c).to_string()).collect());
        }
    }

    pub fn drop_column(&mut self, name: &str) {
        self.drop_columns.push(name.to_string());
    }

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

pub struct SchemaStatement {
    op: SchemaOp,
}

impl SchemaStatement {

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
                for (cname, expr) in &blueprint.checks {
                    let cn = validate_sql_ident(cname)?;
                    validate_ddl_expr(expr, "CHECK")?;
                    col_defs.push(format!("CONSTRAINT {cn} CHECK ({expr})"));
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

                for col in &blueprint.columns {
                    if col.indexed {
                        let c = validate_sql_ident(&col.name)?;
                        let idx_name = format!("idx_{tbl}_{c}");
                        stmts.push(Self::create_index_sql(backend, false, &idx_name, tbl, &[c]));
                    }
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
                    let suffix = match idx.using {
                        Some("GIN") => "_gin",
                        _ => "",
                    };
                    let idx_name = format!("{prefix}_{tbl}_{}{suffix}", validated.join("_"));
                    let mut idx_sql = if matches!(idx.using, Some("GIN"))
                        && backend == DatabaseBackend::Postgres
                    {
                        format!(
                            "CREATE INDEX IF NOT EXISTS {idx_name} ON {tbl} USING GIN ({})",
                            validated.join(", ")
                        )
                    } else {
                        Self::create_index_sql(backend, idx.unique, &idx_name, tbl, &validated)
                    };
                    if let Some(ref wh) = idx.where_clause {
                        validate_ddl_expr(wh, "partial index WHERE")?;
                        if matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
                            idx_sql.push_str(&format!(" WHERE ({wh})"));
                        }
                    }
                    stmts.push(idx_sql);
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
                    let suffix = match idx.using {
                        Some("GIN") => "_gin",
                        _ => "",
                    };
                    let idx_name = format!("{prefix}_{tbl}_{}{suffix}", validated.join("_"));
                    let mut idx_sql = if matches!(idx.using, Some("GIN"))
                        && backend == DatabaseBackend::Postgres
                    {
                        format!(
                            "CREATE INDEX IF NOT EXISTS {idx_name} ON {tbl} USING GIN ({})",
                            validated.join(", ")
                        )
                    } else {
                        Self::create_index_sql(backend, idx.unique, &idx_name, tbl, &validated)
                    };
                    if let Some(ref wh) = idx.where_clause {
                        validate_ddl_expr(wh, "partial index WHERE")?;
                        if matches!(backend, DatabaseBackend::Postgres | DatabaseBackend::Sqlite) {
                            idx_sql.push_str(&format!(" WHERE ({wh})"));
                        }
                    }
                    stmts.push(idx_sql);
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
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "CreateRangePartition is only supported on PostgreSQL".into(),
                    ));
                }
                let p = validate_sql_ident(parent)?;
                let part = validate_sql_ident(partition)?;
                let f = from.replace('\'', "''");
                let t = to.replace('\'', "''");
                Ok(vec![format!(
                    "CREATE TABLE IF NOT EXISTS {part} PARTITION OF {p} FOR VALUES FROM ('{f}') TO ('{t}')"
                )])
            }
            SchemaOp::CreateMaterializedView { name, select_sql } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "CreateMaterializedView is only supported on PostgreSQL".into(),
                    ));
                }
                let v = validate_sql_ident(name)?;
                Ok(vec![format!(
                    "CREATE MATERIALIZED VIEW IF NOT EXISTS {v} AS {select_sql}"
                )])
            }
            SchemaOp::RefreshMaterializedView { name, concurrently } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "RefreshMaterializedView is only supported on PostgreSQL".into(),
                    ));
                }
                let v = validate_sql_ident(name)?;
                let conc = if *concurrently { "CONCURRENTLY " } else { "" };
                Ok(vec![format!("REFRESH MATERIALIZED VIEW {conc}{v}")])
            }
            SchemaOp::DropMaterializedView { name, if_exists } => {
                if backend != DatabaseBackend::Postgres {
                    return Err(SyathirError::Database(
                        "DropMaterializedView is only supported on PostgreSQL".into(),
                    ));
                }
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
                let fts_lang = crate::query_builder::types::configured_fts_language();
                Ok(Some(format!(
                    "CREATE INDEX IF NOT EXISTS {idx_name} ON {table} USING gin(to_tsvector('{fts_lang}', {expr}))"
                )))
            }
            DatabaseBackend::MySql => Ok(Some(format!(
                "CREATE FULLTEXT INDEX {idx_name} ON {table} ({})",
                validated.join(", ")
            ))),
            DatabaseBackend::Sqlite => Ok(None),
        }
    }

    pub async fn run<E: DbExec>(self, exec: &E) -> Result<()> {
        let conn = exec.as_query_conn();
        let backend = match conn {
            QueryConn::Db(c) => c.get_database_backend(),
            QueryConn::Tx(t) => t.get_database_backend(),
            QueryConn::Replicated(r) => r.write().conn.get_database_backend(),
        };
        let statements = self.to_sql(backend)?;
        for sql in statements {
            let stmt = Statement::from_string(backend, sql);
            match conn {
                QueryConn::Db(c) => c.execute(stmt).await,
                QueryConn::Tx(t) => t.execute(stmt).await,
                QueryConn::Replicated(r) => {
                    r.mark_written();
                    r.write().conn.execute(stmt).await
                }
            }
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }
}

pub struct Schema;

impl Schema {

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

    pub fn drop(table: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Drop {
                table: table.into(),
                if_exists: false,
            },
        }
    }

    pub fn drop_if_exists(table: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Drop {
                table: table.into(),
                if_exists: true,
            },
        }
    }

    pub fn rename(from: impl Into<String>, to: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::Rename {
                from: from.into(),
                to: to.into(),
            },
        }
    }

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

    pub fn drop_materialized_view(name: impl Into<String>) -> SchemaStatement {
        SchemaStatement {
            op: SchemaOp::DropMaterializedView {
                name: name.into(),
                if_exists: true,
            },
        }
    }

    pub async fn has_table<E: DbExec>(exec: &E, table: &str) -> Result<bool> {
        let tbl = validate_sql_ident(table)?;
        let conn = exec.as_query_conn();
        let backend = match conn {
            QueryConn::Db(c) => c.get_database_backend(),
            QueryConn::Tx(t) => t.get_database_backend(),
            QueryConn::Replicated(r) => r.write().conn.get_database_backend(),
        };
        let (sql, vals) = match backend {
            DatabaseBackend::Sqlite => (
                "SELECT 1 AS ok FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
                vec![tbl.to_string().into()],
            ),
            DatabaseBackend::Postgres => (
                "SELECT 1 AS ok FROM information_schema.tables WHERE table_schema = current_schema() AND table_name = $1 LIMIT 1",
                vec![tbl.to_string().into()],
            ),
            DatabaseBackend::MySql => (
                "SELECT 1 AS ok FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ? LIMIT 1",
                vec![tbl.to_string().into()],
            ),
        };
        let stmt = Statement::from_sql_and_values(backend, sql, vals);
        let row = match conn {
            QueryConn::Db(c) => c.query_one(stmt).await,
            QueryConn::Tx(t) => t.query_one(stmt).await,
            QueryConn::Replicated(r) => r.read().conn.query_one(stmt).await,
        }
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(row.is_some())
    }
}

#[async_trait]
pub trait Migration: Send + Sync {

    fn name(&self) -> &'static str;

    async fn up(&self, db: &Db) -> Result<()>;

    async fn down(&self, db: &Db) -> Result<()>;
}

pub struct RustMigrator {
    migrations: Vec<Box<dyn Migration>>,
    table_name: String,
}

impl Default for RustMigrator {
    fn default() -> Self {
        Self {
            migrations: Vec::new(),
            table_name: "_syathir_migrations".to_string(),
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
        crate::migrate::release_migration_lock(lock, lock_key).await;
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
        crate::migrate::release_migration_lock(lock, lock_key).await;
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
