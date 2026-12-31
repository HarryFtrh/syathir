use async_trait::async_trait;
use chrono::Utc;
use syathir_core::{Result, SyathirError};

use crate::db::Db;
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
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
    let mut in_single = false;
    let mut depth: i32 = 0;
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\\' && i + 1 < bytes.len() && (bytes[i + 1] == b'\\' || bytes[i + 1] == b'\'')
            {
                i += 2;
                continue;
            }
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth < 0 {
                        return Err(SyathirError::Validation(format!(
                            "Unbalanced parentheses in SQL {kind} expression"
                        )));
                    }
                }
                b',' if depth == 0 && kind == "DEFAULT" => {
                    return Err(SyathirError::Validation(
                        "Top-level comma is not allowed in SQL DEFAULT expression".into(),
                    ));
                }
                _ => {}
            }
        }
        i += 1;
    }
    if in_single || depth != 0 {
        return Err(SyathirError::Validation(format!(
            "Unclosed string literal or unbalanced parentheses in SQL {kind} expression"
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

/// `ColumnDef` type for schema.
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
        self.default_now = false;
        self.default_literal = None;
        self.default_expr = Some(expr.into());
        self
    }

    pub fn default_str(&mut self, value: &str) -> &mut Self {
        self.default_now = false;
        self.default_expr = None;
        self.default_literal = Some(value.to_string());
        self
    }

    pub fn default_now(&mut self) -> &mut Self {
        self.default_expr = None;
        self.default_literal = None;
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
        if backend != DatabaseBackend::MySql {
            if let Some(ref fk) = self.fk {
                let rt = validate_sql_ident(&fk.ref_table)?;
                let rc = validate_sql_ident(&fk.ref_col)?;
                let mut clause = format!("REFERENCES {rt}({rc})");
                if let Some(action) = fk.on_delete {
                    clause.push_str(&format!(" ON DELETE {action}"));
                }
                parts.push(clause);
            }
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

#[derive(Debug, Clone)]
struct RlsScopeDef {
    column: String,
    scope: String,
}

/// `Blueprint` type for schema.
#[derive(Debug, Default)]
pub struct Blueprint {
    columns: Vec<ColumnDef>,
    checks: Vec<(String, String)>,
    indexes: Vec<IndexDef>,
    fulltext_indexes: Vec<Vec<String>>,
    rls_scopes: Vec<RlsScopeDef>,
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

    /// Enables Fail-Closed PostgreSQL Row-Level Security (RLS) on `column` bound to
    /// `app.current_tenant_id` (no-op on SQLite/MySQL).
    pub fn rls_tenant(&mut self, column: &str) -> &mut Self {
        self.rls_scope(column, "tenant")
    }

    /// Enables Fail-Closed PostgreSQL Row-Level Security (RLS) on `column` bound to
    /// `app.current_<scope>_id` (no-op on SQLite/MySQL).
    pub fn rls_scope(&mut self, column: &str, scope: &str) -> &mut Self {
        self.rls_scopes.push(RlsScopeDef {
            column: column.to_string(),
            scope: scope.to_string(),
        });
        self
    }

    pub fn drop_column(&mut self, name: &str) {
        self.drop_columns.push(name.to_string());
    }

    pub fn rename_column(&mut self, from: &str, to: &str) {
        self.rename_columns.push((from.to_string(), to.to_string()));
    }

    fn push_col(&mut self, col: ColumnDef) -> &mut ColumnDef {
        let idx = self.columns.len();
        self.columns.push(col);
        &mut self.columns[idx]
    }
}

enum SchemaOp {
    Create {
        table: String,
        blueprint: Blueprint,
    },
    Alter {
        table: String,
        blueprint: Blueprint,
    },
    Drop {
        table: String,
        if_exists: bool,
    },
    Rename {
        from: String,
        to: String,
    },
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

mod migrator;
mod statement;

pub use migrator::*;
pub use statement::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blueprint_column_types_multi_dialect() {
        let stmt = Schema::create("all_types", |t| {
            t.id();
            t.uuid("external_id").unique();
            t.string("name");
            t.string_len("code", 32).default_str("A'B");
            t.text("bio").nullable();
            t.integer("age").default("0");
            t.big_integer("views");
            t.decimal("amount", 12, 4);
            t.float("ratio");
            t.boolean("active").default("true");
            t.date("born_on").nullable();
            t.timestamp("verified_at").default_now();
            t.json("meta").nullable();
            t.binary("avatar").nullable();
            t.timestamps();
            t.soft_deletes();
            t.check("age_non_neg", "age >= 0");
        });

        let pg = stmt.to_sql(DatabaseBackend::Postgres).unwrap();
        assert_eq!(pg.len(), 1);
        assert!(pg[0].contains("id BIGSERIAL PRIMARY KEY"));
        assert!(pg[0].contains("external_id UUID NOT NULL UNIQUE"));
        assert!(pg[0].contains("name VARCHAR(255) NOT NULL"));
        assert!(pg[0].contains("code VARCHAR(32) NOT NULL DEFAULT 'A''B'"));
        assert!(pg[0].contains("bio TEXT,"));
        assert!(pg[0].contains("age INTEGER NOT NULL DEFAULT 0"));
        assert!(pg[0].contains("views BIGINT NOT NULL"));
        assert!(pg[0].contains("amount NUMERIC(12, 4) NOT NULL"));
        assert!(pg[0].contains("ratio DOUBLE PRECISION NOT NULL"));
        assert!(pg[0].contains("active BOOLEAN NOT NULL DEFAULT true"));
        assert!(pg[0].contains("born_on DATE,"));
        assert!(pg[0].contains("verified_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP"));
        assert!(pg[0].contains("meta JSONB,"));
        assert!(pg[0].contains("avatar BYTEA,"));
        assert!(pg[0].contains("created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP"));
        assert!(pg[0].contains("updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP"));
        assert!(pg[0].contains("deleted_at TIMESTAMPTZ,"));
        assert!(pg[0].contains("CONSTRAINT age_non_neg CHECK (age >= 0)"));

        let mysql = stmt.to_sql(DatabaseBackend::MySql).unwrap();
        assert_eq!(mysql.len(), 1);
        assert!(mysql[0].contains("id BIGINT AUTO_INCREMENT PRIMARY KEY"));
        assert!(mysql[0].contains("external_id VARCHAR(36) NOT NULL UNIQUE"));
        assert!(mysql[0].contains("name VARCHAR(255) NOT NULL"));
        assert!(mysql[0].contains("code VARCHAR(32) NOT NULL DEFAULT 'A''B'"));
        assert!(mysql[0].contains("amount DECIMAL(12, 4) NOT NULL"));
        assert!(mysql[0].contains("ratio DOUBLE PRECISION NOT NULL"));
        assert!(mysql[0].contains("born_on DATE,"));
        assert!(mysql[0].contains("verified_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP"));
        assert!(mysql[0].contains("meta JSON,"));
        assert!(mysql[0].contains("avatar LONGBLOB,"));

        let sqlite = stmt.to_sql(DatabaseBackend::Sqlite).unwrap();
        assert_eq!(sqlite.len(), 1);
        assert!(sqlite[0].contains("id INTEGER PRIMARY KEY AUTOINCREMENT"));
        assert!(sqlite[0].contains("external_id TEXT NOT NULL UNIQUE"));
        assert!(sqlite[0].contains("name TEXT NOT NULL"));
        assert!(sqlite[0].contains("code TEXT NOT NULL DEFAULT 'A''B'"));
        assert!(sqlite[0].contains("amount NUMERIC(12, 4) NOT NULL"));
        assert!(sqlite[0].contains("ratio REAL NOT NULL"));
        assert!(sqlite[0].contains("born_on TEXT,"));
        assert!(sqlite[0].contains("verified_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP"));
        assert!(sqlite[0].contains("meta TEXT,"));
        assert!(sqlite[0].contains("avatar BLOB,"));
    }

    #[test]
    fn blueprint_foreign_key_constraints_multi_dialect() {
        let stmt = Schema::create("comments", |t| {
            t.id();
            t.foreign_id("post_id").references("posts").cascade_delete();
            t.foreign_id("author_id")
                .references_col("users", "user_id")
                .null_on_delete();
            t.foreign_id("org_id").references("orgs").restrict_delete();
        });

        for backend in [DatabaseBackend::Postgres, DatabaseBackend::Sqlite] {
            let sql = stmt.to_sql(backend).unwrap();
            assert_eq!(sql.len(), 1);
            assert!(
                sql[0].contains("post_id BIGINT NOT NULL REFERENCES posts(id) ON DELETE CASCADE"),
                "backend={backend:?}: {}",
                sql[0]
            );
            assert!(
                sql[0].contains("author_id BIGINT REFERENCES users(user_id) ON DELETE SET NULL"),
                "null_on_delete must make column nullable on {backend:?}: {}",
                sql[0]
            );
            assert!(
                sql[0].contains("org_id BIGINT NOT NULL REFERENCES orgs(id) ON DELETE RESTRICT"),
                "backend={backend:?}: {}",
                sql[0]
            );
        }

        let mysql = stmt.to_sql(DatabaseBackend::MySql).unwrap();
        assert_eq!(mysql.len(), 1);
        assert!(mysql[0].contains("FOREIGN KEY (post_id) REFERENCES posts(id) ON DELETE CASCADE"));
        assert!(mysql[0]
            .contains("FOREIGN KEY (author_id) REFERENCES users(user_id) ON DELETE SET NULL"));
        assert!(mysql[0].contains("FOREIGN KEY (org_id) REFERENCES orgs(id) ON DELETE RESTRICT"));
        assert!(mysql[0].contains("author_id BIGINT,"));
    }

    #[test]
    fn blueprint_composite_unique_and_regular_indexes_multi_dialect() {
        let stmt = Schema::create("memberships", |t| {
            t.id();
            t.big_integer("tenant_id");
            t.string("email");
            t.string("role").index();
            t.unique_index(&["tenant_id", "email"]);
            t.index(&["tenant_id", "role"]);
        });

        for backend in [DatabaseBackend::Postgres, DatabaseBackend::Sqlite] {
            let sql = stmt.to_sql(backend).unwrap();
            assert_eq!(sql.len(), 4);
            assert_eq!(
                sql[1],
                "CREATE INDEX IF NOT EXISTS idx_memberships_role ON memberships (role)"
            );
            assert_eq!(
                sql[2],
                "CREATE UNIQUE INDEX IF NOT EXISTS uq_memberships_tenant_id_email ON memberships (tenant_id, email)"
            );
            assert_eq!(
                sql[3],
                "CREATE INDEX IF NOT EXISTS idx_memberships_tenant_id_role ON memberships (tenant_id, role)"
            );
        }

        let mysql = stmt.to_sql(DatabaseBackend::MySql).unwrap();
        assert_eq!(mysql.len(), 4);
        assert_eq!(
            mysql[1],
            "CREATE INDEX idx_memberships_role ON memberships (role)"
        );
        assert_eq!(
            mysql[2],
            "CREATE UNIQUE INDEX uq_memberships_tenant_id_email ON memberships (tenant_id, email)"
        );
        assert_eq!(
            mysql[3],
            "CREATE INDEX idx_memberships_tenant_id_role ON memberships (tenant_id, role)"
        );
    }

    #[test]
    fn blueprint_drop_and_rename_column_multi_dialect() {
        let stmt = Schema::table("users", |t| {
            t.drop_column("legacy_token");
            t.rename_column("full_name", "display_name");
        });

        for backend in [
            DatabaseBackend::Postgres,
            DatabaseBackend::MySql,
            DatabaseBackend::Sqlite,
        ] {
            let sql = stmt.to_sql(backend).unwrap();
            assert_eq!(
                sql,
                vec![
                    "ALTER TABLE users RENAME COLUMN full_name TO display_name",
                    "ALTER TABLE users DROP COLUMN legacy_token",
                ]
            );
        }
    }

    #[test]
    fn schema_rename_and_drop_table_multi_dialect() {
        let rename = Schema::rename("legacy_orders", "orders");
        let drop = Schema::drop("temp_logs");
        let drop_if_exists = Schema::drop_if_exists("temp_logs");

        for backend in [
            DatabaseBackend::Postgres,
            DatabaseBackend::MySql,
            DatabaseBackend::Sqlite,
        ] {
            assert_eq!(
                rename.to_sql(backend).unwrap(),
                vec!["ALTER TABLE legacy_orders RENAME TO orders"]
            );
            assert_eq!(drop.to_sql(backend).unwrap(), vec!["DROP TABLE temp_logs"]);
            assert_eq!(
                drop_if_exists.to_sql(backend).unwrap(),
                vec!["DROP TABLE IF EXISTS temp_logs"]
            );
        }
    }

    #[test]
    fn blueprint_validation_rejects_empty_table_and_unsafe_default_expr() {
        let empty = Schema::create("empty_tbl", |_| {});
        assert!(empty.to_sql(DatabaseBackend::Postgres).is_err());

        let unsafe_default = Schema::create("bad_tbl", |t| {
            t.integer("x").default("0; DROP TABLE users");
        });
        assert!(unsafe_default.to_sql(DatabaseBackend::Sqlite).is_err());

        let unbalanced = Schema::create("bad_tbl2", |t| {
            t.integer("x").default("coalesce(1, 2");
        });
        assert!(unbalanced.to_sql(DatabaseBackend::Postgres).is_err());
    }

    #[test]
    fn blueprint_rls_tenant_emits_fail_closed_postgres_policy_and_is_noop_on_sqlite() {
        let stmt = Schema::create("products", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.rls_tenant("tenant_id");
            t.string_len("sku", 64);
        });

        let pg = stmt.to_sql(DatabaseBackend::Postgres).unwrap();
        assert!(pg
            .iter()
            .any(|s| s == "ALTER TABLE products ENABLE ROW LEVEL SECURITY"));
        assert!(pg
            .iter()
            .any(|s| s == "ALTER TABLE products FORCE ROW LEVEL SECURITY"));
        assert!(pg
            .iter()
            .any(|s| s == "DROP POLICY IF EXISTS products_tenant_isolation_policy ON products"));
        assert!(pg.iter().any(|s| s.contains(
            "CREATE POLICY products_tenant_isolation_policy ON products FOR ALL USING (tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint)"
        )));

        // UUID tenant column must cast as ::uuid instead of ::bigint on PostgreSQL.
        let uuid_stmt = Schema::create("invoices", |t| {
            t.id();
            t.uuid("tenant_id").index();
            t.rls_tenant("tenant_id");
        });
        let uuid_pg = uuid_stmt.to_sql(DatabaseBackend::Postgres).unwrap();
        assert!(uuid_pg.iter().any(|s| s.contains(
            "tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::uuid"
        )));

        let sqlite = stmt.to_sql(DatabaseBackend::Sqlite).unwrap();
        assert!(!sqlite.iter().any(|s| s.contains("ROW LEVEL SECURITY")));
    }
}
