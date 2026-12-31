#![cfg_attr(
    not(any(feature = "sqlite", feature = "postgres", feature = "mysql")),
    allow(unused_variables)
)]
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
#[cfg(any(feature = "sqlite", feature = "postgres", feature = "mysql"))]
use sqlx::{Column, Row as SqlxRow};
use tokio::sync::Mutex;

use crate::db::DbOptions;

/// Enumeration of `DatabaseBackend` variants for driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatabaseBackend {
    Sqlite,
    Postgres,
    MySql,
}

impl DatabaseBackend {
    /// Return the 1-based SQL bind placeholder for this backend (`$1` for Postgres, `?` for SQLite/MySQL).
    pub fn placeholder(self, one_based_index: usize) -> String {
        match self {
            Self::Postgres => format!("${one_based_index}"),
            Self::Sqlite | Self::MySql => "?".to_string(),
        }
    }

    /// Return a comma-separated list of `count` placeholders starting at `start_index` (1-based).
    pub fn placeholders_from(self, start_index: usize, count: usize) -> String {
        if count == 0 {
            return String::new();
        }
        match self {
            Self::Postgres => (start_index..start_index + count)
                .map(|i| format!("${i}"))
                .collect::<Vec<_>>()
                .join(", "),
            Self::Sqlite | Self::MySql => std::iter::repeat_n("?", count)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// Return a comma-separated list of `count` placeholders starting at `$1` / `?`.
    pub fn placeholders(self, count: usize) -> String {
        self.placeholders_from(1, count)
    }

    /// Quote a validated SQL identifier according to the backend dialect
    /// (backticks for MySQL, double-quotes for PostgreSQL and SQLite).
    pub fn quote_ident(self, ident: &str) -> String {
        match self {
            Self::MySql => format!("`{}`", ident.replace('`', "``")),
            Self::Postgres | Self::Sqlite => format!("\"{}\"", ident.replace('"', "\"\"")),
        }
    }

    /// Return the backend's case-insensitive LIKE operator (`ILIKE` for PostgreSQL, `LIKE` otherwise).
    pub fn case_insensitive_like(self) -> &'static str {
        match self {
            Self::Postgres => "ILIKE",
            Self::Sqlite | Self::MySql => "LIKE",
        }
    }

    /// Return the SQL expression for the current timestamp (`NOW()` vs `CURRENT_TIMESTAMP`).
    pub fn now_expr(self) -> &'static str {
        match self {
            Self::Postgres | Self::MySql => "NOW()",
            Self::Sqlite => "CURRENT_TIMESTAMP",
        }
    }
}

/// `DbErr` type for driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbErr(pub String);

impl DbErr {
    pub fn custom(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for DbErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DbErr {}

impl From<sqlx::Error> for DbErr {
    fn from(err: sqlx::Error) -> Self {
        Self(err.to_string())
    }
}

/// Enumeration of `Value` variants for driver.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(Option<bool>),
    TinyInt(Option<i8>),
    SmallInt(Option<i16>),
    Int(Option<i32>),
    BigInt(Option<i64>),
    Float(Option<f32>),
    Double(Option<f64>),
    String(Option<Box<String>>),
    Bytes(Option<Box<Vec<u8>>>),
    Json(Option<Box<serde_json::Value>>),
    DateTime(Option<chrono::DateTime<chrono::Utc>>),
    NaiveDate(Option<chrono::NaiveDate>),
    NaiveDateTime(Option<chrono::NaiveDateTime>),
    Decimal(Option<String>),
    Uuid(Option<uuid::Uuid>),
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(
            self,
            Self::Bool(None)
                | Self::TinyInt(None)
                | Self::SmallInt(None)
                | Self::Int(None)
                | Self::BigInt(None)
                | Self::Float(None)
                | Self::Double(None)
                | Self::String(None)
                | Self::Bytes(None)
                | Self::Json(None)
                | Self::DateTime(None)
                | Self::NaiveDate(None)
                | Self::NaiveDateTime(None)
                | Self::Decimal(None)
                | Self::Uuid(None)
        )
    }
}

macro_rules! impl_value_from {
    ($($ty:ty => $variant:ident),* $(,)?) => {
        $(
            impl From<$ty> for Value {
                fn from(v: $ty) -> Self { Self::$variant(Some(v)) }
            }
            impl From<Option<$ty>> for Value {
                fn from(v: Option<$ty>) -> Self { Self::$variant(v) }
            }
        )*
    };
}

macro_rules! impl_value_from_boxed {
    ($($ty:ty => $variant:ident),* $(,)?) => {
        $(
            impl From<$ty> for Value {
                fn from(v: $ty) -> Self { Self::$variant(Some(Box::new(v))) }
            }
            impl From<Option<$ty>> for Value {
                fn from(v: Option<$ty>) -> Self { Self::$variant(v.map(Box::new)) }
            }
        )*
    };
}

impl_value_from!(
    bool => Bool,
    i8 => TinyInt,
    i16 => SmallInt,
    i32 => Int,
    i64 => BigInt,
    f32 => Float,
    f64 => Double,
    chrono::DateTime<chrono::Utc> => DateTime,
    chrono::NaiveDate => NaiveDate,
    chrono::NaiveDateTime => NaiveDateTime,
    uuid::Uuid => Uuid,
);

impl_value_from_boxed!(
    String => String,
    Vec<u8> => Bytes,
    serde_json::Value => Json,
);

impl From<u32> for Value {
    fn from(v: u32) -> Self {
        Self::BigInt(Some(i64::from(v)))
    }
}
impl From<u64> for Value {
    fn from(v: u64) -> Self {
        Self::BigInt(Some(v as i64))
    }
}
impl From<usize> for Value {
    fn from(v: usize) -> Self {
        Self::BigInt(Some(v as i64))
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::String(Some(Box::new(v.to_owned())))
    }
}
impl From<&String> for Value {
    fn from(v: &String) -> Self {
        Self::String(Some(Box::new(v.clone())))
    }
}
impl From<Option<&str>> for Value {
    fn from(v: Option<&str>) -> Self {
        Self::String(v.map(|s| Box::new(s.to_owned())))
    }
}

/// `Statement` type for driver.
#[derive(Debug, Clone)]
pub struct Statement {
    pub db_backend: DatabaseBackend,
    pub sql: String,
    pub values: Vec<Value>,
}

impl Statement {
    pub fn from_sql_and_values<I>(
        db_backend: DatabaseBackend,
        sql: impl Into<String>,
        values: I,
    ) -> Self
    where
        I: IntoIterator<Item = Value>,
    {
        Self {
            db_backend,
            sql: sql.into(),
            values: values.into_iter().collect(),
        }
    }

    pub fn from_string(db_backend: DatabaseBackend, sql: impl Into<String>) -> Self {
        Self {
            db_backend,
            sql: sql.into(),
            values: Vec::new(),
        }
    }
}

/// Response or result type `ExecResult` for driver.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExecResult {
    rows_affected: u64,
    last_insert_id: u64,
}

impl ExecResult {
    pub fn rows_affected(&self) -> u64 {
        self.rows_affected
    }

    pub fn last_insert_id(&self) -> u64 {
        self.last_insert_id
    }
}

#[cfg_attr(
    not(any(feature = "sqlite", feature = "postgres", feature = "mysql")),
    allow(dead_code)
)]
enum RowInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::sqlite::SqliteRow),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::postgres::PgRow),
    #[cfg(feature = "mysql")]
    MySql(sqlx::mysql::MySqlRow),
    #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
    Unsupported,
}

/// Response or result type `QueryResult` for driver.
pub struct QueryResult {
    inner: RowInner,
}

impl fmt::Debug for QueryResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryResult")
            .field("columns", &self.column_names())
            .finish()
    }
}

impl QueryResult {
    pub fn try_get<T: TryGetable>(&self, pre: &str, col: &str) -> std::result::Result<T, DbErr> {
        let name = if pre.is_empty() {
            col.to_string()
        } else {
            format!("{pre}{col}")
        };
        T::try_get_by_name(self, &name)
    }

    pub fn try_get_by_index<T: TryGetable>(&self, idx: usize) -> std::result::Result<T, DbErr> {
        T::try_get_by_idx(self, idx)
    }

    pub fn is_null(&self, col: &str) -> bool {
        is_col_null_by_name(self, col)
    }

    pub fn column_names(&self) -> Vec<String> {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.columns().iter().map(|c| c.name().to_string()).collect(),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r.columns().iter().map(|c| c.name().to_string()).collect(),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.columns().iter().map(|c| c.name().to_string()).collect(),
            #[allow(unreachable_patterns)]
            _ => Vec::new(),
        }
    }

    pub fn column_type_name(&self, col: &str) -> Option<String> {
        #[cfg(any(feature = "sqlite", feature = "postgres", feature = "mysql"))]
        use sqlx::TypeInfo;
        match &self.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r
                .columns()
                .iter()
                .find(|c| c.name() == col)
                .map(|c| c.type_info().name().to_string()),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .columns()
                .iter()
                .find(|c| c.name() == col)
                .map(|c| c.type_info().name().to_string()),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .columns()
                .iter()
                .find(|c| c.name() == col)
                .map(|c| c.type_info().name().to_string()),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }
}

/// Trait defining `TryGetable` behavior for driver.
pub trait TryGetable: Sized {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr>;
    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr>;
}

/// Trait defining `FromQueryResult` behavior for driver.
pub trait FromQueryResult: Sized {
    fn from_query_result(res: &QueryResult, pre: &str) -> std::result::Result<Self, DbErr>;
}

macro_rules! impl_try_get_direct {
    ($ty:ty) => {
        impl TryGetable for $ty {
            fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
                match &row.inner {
                    #[cfg(feature = "sqlite")]
                    RowInner::Sqlite(r) => r.try_get::<$ty, _>(col).map_err(DbErr::from),
                    #[cfg(feature = "postgres")]
                    RowInner::Postgres(r) => r.try_get::<$ty, _>(col).map_err(DbErr::from),
                    #[cfg(feature = "mysql")]
                    RowInner::MySql(r) => r.try_get::<$ty, _>(col).map_err(DbErr::from),
                    #[allow(unreachable_patterns)]
                    _ => Err(DbErr::custom("No SQL backend feature enabled")),
                }
            }

            fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
                match &row.inner {
                    #[cfg(feature = "sqlite")]
                    RowInner::Sqlite(r) => r.try_get::<$ty, _>(idx).map_err(DbErr::from),
                    #[cfg(feature = "postgres")]
                    RowInner::Postgres(r) => r.try_get::<$ty, _>(idx).map_err(DbErr::from),
                    #[cfg(feature = "mysql")]
                    RowInner::MySql(r) => r.try_get::<$ty, _>(idx).map_err(DbErr::from),
                    #[allow(unreachable_patterns)]
                    _ => Err(DbErr::custom("No SQL backend feature enabled")),
                }
            }
        }
    };
}

impl_try_get_direct!(bool);
impl_try_get_direct!(i8);
impl_try_get_direct!(i16);
impl_try_get_direct!(i32);
impl_try_get_direct!(f32);
impl_try_get_direct!(Vec<u8>);
impl_try_get_direct!(chrono::NaiveDate);
impl_try_get_direct!(chrono::NaiveDateTime);

mod connection;
mod decode;
#[cfg(test)]
mod tests;

use decode::is_col_null_by_name;

pub use connection::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, MySqlNamedLockGuard, TransactionTrait,
};
