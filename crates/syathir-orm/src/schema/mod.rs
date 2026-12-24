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
