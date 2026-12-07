//! Pure `sqlx 0.8` database engine for Syathir ORM (zero SeaORM dependency).
//!
//! Provides native multi-backend pooling (`SQLite`, `PostgreSQL`, `MySQL`), ACID transactions,
//! typed parameter binding ([`Value`]), ergonomic row decoding ([`QueryResult`], [`TryGetable`]),
//! and [`ConnectionTrait`] / [`TransactionTrait`].

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use sqlx::{Column, Row as SqlxRow};
use tokio::sync::Mutex;

use crate::db::DbOptions;

/// Supported SQL database engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatabaseBackend {
    Sqlite,
    Postgres,
    MySql,
}

/// Native database error returned by low-level driver methods.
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

/// Typed SQL parameter value bound to prepared statements.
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
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(Some(v))
    }
}
impl From<Option<bool>> for Value {
    fn from(v: Option<bool>) -> Self {
        Self::Bool(v)
    }
}
impl From<i8> for Value {
    fn from(v: i8) -> Self {
        Self::TinyInt(Some(v))
    }
}
impl From<Option<i8>> for Value {
    fn from(v: Option<i8>) -> Self {
        Self::TinyInt(v)
    }
}
impl From<i16> for Value {
    fn from(v: i16) -> Self {
        Self::SmallInt(Some(v))
    }
}
impl From<Option<i16>> for Value {
    fn from(v: Option<i16>) -> Self {
        Self::SmallInt(v)
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Self::Int(Some(v))
    }
}
impl From<Option<i32>> for Value {
    fn from(v: Option<i32>) -> Self {
        Self::Int(v)
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::BigInt(Some(v))
    }
}
impl From<Option<i64>> for Value {
    fn from(v: Option<i64>) -> Self {
        Self::BigInt(v)
    }
}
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
impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Self::Float(Some(v))
    }
}
impl From<Option<f32>> for Value {
    fn from(v: Option<f32>) -> Self {
        Self::Float(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Double(Some(v))
    }
}
impl From<Option<f64>> for Value {
    fn from(v: Option<f64>) -> Self {
        Self::Double(v)
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::String(Some(Box::new(v)))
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
impl From<Option<String>> for Value {
    fn from(v: Option<String>) -> Self {
        Self::String(v.map(Box::new))
    }
}
impl From<Option<&str>> for Value {
    fn from(v: Option<&str>) -> Self {
        Self::String(v.map(|s| Box::new(s.to_owned())))
    }
}
impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Self::Bytes(Some(Box::new(v)))
    }
}
impl From<Option<Vec<u8>>> for Value {
    fn from(v: Option<Vec<u8>>) -> Self {
        Self::Bytes(v.map(Box::new))
    }
}
impl From<serde_json::Value> for Value {
    fn from(v: serde_json::Value) -> Self {
        Self::Json(Some(Box::new(v)))
    }
}
impl From<Option<serde_json::Value>> for Value {
    fn from(v: Option<serde_json::Value>) -> Self {
        Self::Json(v.map(Box::new))
    }
}
impl From<chrono::DateTime<chrono::Utc>> for Value {
    fn from(v: chrono::DateTime<chrono::Utc>) -> Self {
        Self::DateTime(Some(v))
    }
}
impl From<Option<chrono::DateTime<chrono::Utc>>> for Value {
    fn from(v: Option<chrono::DateTime<chrono::Utc>>) -> Self {
        Self::DateTime(v)
    }
}
impl From<chrono::NaiveDate> for Value {
    fn from(v: chrono::NaiveDate) -> Self {
        Self::NaiveDate(Some(v))
    }
}
impl From<Option<chrono::NaiveDate>> for Value {
    fn from(v: Option<chrono::NaiveDate>) -> Self {
        Self::NaiveDate(v)
    }
}
impl From<chrono::NaiveDateTime> for Value {
    fn from(v: chrono::NaiveDateTime) -> Self {
        Self::NaiveDateTime(Some(v))
    }
}
impl From<Option<chrono::NaiveDateTime>> for Value {
    fn from(v: Option<chrono::NaiveDateTime>) -> Self {
        Self::NaiveDateTime(v)
    }
}

/// Parameterized SQL statement ready for execution on any backend.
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

/// Execution metadata returned by write statements (`INSERT`, `UPDATE`, `DELETE`).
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

enum RowInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::sqlite::SqliteRow),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::postgres::PgRow),
    #[cfg(feature = "mysql")]
    MySql(sqlx::mysql::MySqlRow),
}

/// A single row returned from a SQL query on any supported backend.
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
    /// Extract a typed column value by name (with optional prefix `pre`).
    pub fn try_get<T: TryGetable>(&self, pre: &str, col: &str) -> std::result::Result<T, DbErr> {
        let name = if pre.is_empty() {
            col.to_string()
        } else {
            format!("{pre}{col}")
        };
        T::try_get_by_name(self, &name)
    }

    /// Extract a typed column value by 0-based column index.
    pub fn try_get_by_index<T: TryGetable>(&self, idx: usize) -> std::result::Result<T, DbErr> {
        T::try_get_by_idx(self, idx)
    }

    /// Return `true` if the named column is SQL `NULL`.
    pub fn is_null(&self, col: &str) -> bool {
        is_col_null_by_name(self, col)
    }

    /// Return all column names present in this row.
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
}

/// Trait for deserializing a single column from a [`QueryResult`].
pub trait TryGetable: Sized {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr>;
    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr>;
}

/// Trait for deserializing an entire [`QueryResult`] row into a struct.
pub trait FromQueryResult: Sized {
    fn from_query_result(res: &QueryResult, pre: &str) -> std::result::Result<Self, DbErr>;

    /// Execute a [`Statement`] and deserialize rows into `Self` via `.all(conn)` or `.one(conn)`.
    fn find_by_statement(stmt: Statement) -> StatementFinder<Self> {
        StatementFinder {
            stmt,
            _marker: std::marker::PhantomData,
        }
    }
}

/// Fluent statement executor returned by [`FromQueryResult::find_by_statement`].
pub struct StatementFinder<T> {
    stmt: Statement,
    _marker: std::marker::PhantomData<T>,
}

impl<T: FromQueryResult> StatementFinder<T> {
    pub async fn all<C: ConnectionTrait>(self, conn: &C) -> std::result::Result<Vec<T>, DbErr> {
        let rows = conn.query_all(self.stmt).await?;
        rows.iter()
            .map(|r| T::from_query_result(r, ""))
            .collect()
    }

    pub async fn one<C: ConnectionTrait>(
        self,
        conn: &C,
    ) -> std::result::Result<Option<T>, DbErr> {
        let row = conn.query_one(self.stmt).await?;
        match row {
            Some(r) => T::from_query_result(&r, "").map(Some),
            None => Ok(None),
        }
    }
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

/// Decode PostgreSQL 16-byte binary UUID wire format into canonical lowercase hyphenated string.
#[cfg(any(feature = "postgres", test))]
fn decode_pg_uuid_bytes(bytes: &[u8]) -> std::result::Result<String, DbErr> {
    if bytes.len() != 16 {
        return Err(DbErr::custom(format!(
            "Invalid PostgreSQL UUID binary length: {}",
            bytes.len()
        )));
    }
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

/// Decode PostgreSQL binary `NUMERIC` wire format (base-10000 groups) into an exact decimal string
/// with zero floating-point precision loss and full `dscale` preservation.
#[cfg(any(feature = "postgres", test))]
fn decode_pg_numeric_bytes(bytes: &[u8]) -> std::result::Result<String, DbErr> {
    if bytes.len() < 8 {
        return Err(DbErr::custom("Truncated PostgreSQL NUMERIC header"));
    }
    let ndigits = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
    let weight = i16::from_be_bytes([bytes[2], bytes[3]]) as i32;
    let sign = u16::from_be_bytes([bytes[4], bytes[5]]);
    let dscale = u16::from_be_bytes([bytes[6], bytes[7]]) as usize;

    match sign {
        0xC000 => return Ok("NaN".to_string()),
        0xD000 => return Ok("Infinity".to_string()),
        0xF000 => return Ok("-Infinity".to_string()),
        0x0000 | 0x4000 => {}
        other => {
            return Err(DbErr::custom(format!(
                "Unknown PostgreSQL NUMERIC sign flag: 0x{other:04x}"
            )));
        }
    }

    if bytes.len() < 8 + ndigits * 2 {
        return Err(DbErr::custom("Truncated PostgreSQL NUMERIC digits"));
    }

    let mut digits = Vec::with_capacity(ndigits);
    for i in 0..ndigits {
        let off = 8 + i * 2;
        digits.push(u16::from_be_bytes([bytes[off], bytes[off + 1]]));
    }

    let mut out = String::new();
    if sign == 0x4000 {
        out.push('-');
    }

    // Integer part: groups from index 0..=weight
    if ndigits == 0 || weight < 0 {
        out.push('0');
    } else {
        for idx in 0..=(weight as usize) {
            let group = digits.get(idx).copied().unwrap_or(0);
            if idx == 0 {
                out.push_str(&group.to_string());
            } else {
                out.push_str(&format!("{group:04}"));
            }
        }
    }

    // Fractional part: groups after index `weight`, padded/trimmed to `dscale`
    if dscale > 0 {
        out.push('.');
        let mut frac = String::new();
        if weight < -1 {
            let leading_zero_groups = (-weight - 1) as usize;
            for _ in 0..leading_zero_groups {
                if frac.len() >= dscale {
                    break;
                }
                frac.push_str("0000");
            }
        }
        let frac_start = if weight < 0 { 0 } else { (weight + 1) as usize };
        for idx in frac_start..ndigits {
            if frac.len() >= dscale {
                break;
            }
            frac.push_str(&format!("{:04}", digits[idx]));
        }
        while frac.len() < dscale {
            frac.push('0');
        }
        frac.truncate(dscale);
        out.push_str(&frac);
    }

    Ok(out)
}

#[cfg(feature = "postgres")]
fn pg_try_get_string<'r, I>(r: &'r sqlx::postgres::PgRow, idx: I) -> std::result::Result<String, DbErr>
where
    I: sqlx::ColumnIndex<sqlx::postgres::PgRow> + Copy,
{
    use sqlx::{TypeInfo, ValueRef};
    if let Ok(s) = r.try_get::<String, I>(idx) {
        return Ok(s);
    }
    let raw = r.try_get_raw(idx).map_err(DbErr::from)?;
    if raw.is_null() {
        return Err(DbErr::from(sqlx::Error::ColumnDecode {
            index: format!("{:?}", raw.type_info()),
            source: Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "NULL value cannot be decoded as String",
            )),
        }));
    }
    let ty = raw.type_info().name().to_ascii_uppercase();
    match ty.as_str() {
        "UUID" => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(|s| s.to_string())
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => {
                let bytes = raw.as_bytes().map_err(|e| DbErr::custom(e.to_string()))?;
                decode_pg_uuid_bytes(bytes)
            }
        },
        "NUMERIC" => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(|s| s.to_string())
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => {
                let bytes = raw.as_bytes().map_err(|e| DbErr::custom(e.to_string()))?;
                decode_pg_numeric_bytes(bytes)
            }
        },
        "TIMESTAMPTZ" => r
            .try_get::<chrono::DateTime<chrono::Utc>, I>(idx)
            .map(|dt| dt.to_rfc3339())
            .map_err(DbErr::from),
        "TIMESTAMP" => r
            .try_get::<chrono::NaiveDateTime, I>(idx)
            .map(|dt| dt.to_string())
            .map_err(DbErr::from),
        "DATE" => r
            .try_get::<chrono::NaiveDate, I>(idx)
            .map(|d| d.to_string())
            .map_err(DbErr::from),
        "JSON" | "JSONB" => r
            .try_get::<serde_json::Value, I>(idx)
            .map(|v| v.to_string())
            .map_err(DbErr::from),
        "INT8" => r.try_get::<i64, I>(idx).map(|n| n.to_string()).map_err(DbErr::from),
        "INT4" => r.try_get::<i32, I>(idx).map(|n| n.to_string()).map_err(DbErr::from),
        "INT2" => r.try_get::<i16, I>(idx).map(|n| n.to_string()).map_err(DbErr::from),
        "BOOL" => r.try_get::<bool, I>(idx).map(|b| b.to_string()).map_err(DbErr::from),
        _ => match raw.format() {
            sqlx::postgres::PgValueFormat::Text => raw
                .as_str()
                .map(|s| s.to_string())
                .map_err(|e| DbErr::custom(e.to_string())),
            sqlx::postgres::PgValueFormat::Binary => r.try_get::<String, I>(idx).map_err(DbErr::from),
        },
    }
}

impl TryGetable for String {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<String, _>(col).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => pg_try_get_string(r, col),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.try_get::<String, _>(col).map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<String, _>(idx).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => pg_try_get_string(r, idx),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r.try_get::<String, _>(idx).map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}
impl_try_get_direct!(chrono::DateTime<chrono::Utc>);

impl TryGetable for i64 {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<i64, _>(col).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<i64, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(i64::from))
                .or_else(|_| r.try_get::<i16, _>(col).map(i64::from))
                .map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<i64, _>(col)
                .or_else(|_| r.try_get::<i32, _>(col).map(i64::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r.try_get::<i64, _>(idx).map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<i64, _>(idx)
                .or_else(|_| r.try_get::<i32, _>(idx).map(i64::from))
                .or_else(|_| r.try_get::<i16, _>(idx).map(i64::from))
                .map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<i64, _>(idx)
                .or_else(|_| r.try_get::<i32, _>(idx).map(i64::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}

impl TryGetable for f64 {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r
                .try_get::<f64, _>(col)
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as f64))
                .map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<f64, _>(col)
                .or_else(|_| r.try_get::<f32, _>(col).map(f64::from))
                .or_else(|_| r.try_get::<i64, _>(col).map(|v| v as f64))
                .map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<f64, _>(col)
                .or_else(|_| r.try_get::<f32, _>(col).map(f64::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => r
                .try_get::<f64, _>(idx)
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as f64))
                .map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => r
                .try_get::<f64, _>(idx)
                .or_else(|_| r.try_get::<f32, _>(idx).map(f64::from))
                .or_else(|_| r.try_get::<i64, _>(idx).map(|v| v as f64))
                .map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => r
                .try_get::<f64, _>(idx)
                .or_else(|_| r.try_get::<f32, _>(idx).map(f64::from))
                .map_err(DbErr::from),
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}

impl TryGetable for serde_json::Value {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(col) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(col).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        match &row.inner {
            #[cfg(feature = "sqlite")]
            RowInner::Sqlite(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "postgres")]
            RowInner::Postgres(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[cfg(feature = "mysql")]
            RowInner::MySql(r) => {
                if let Ok(v) = r.try_get::<serde_json::Value, _>(idx) {
                    return Ok(v);
                }
                let s = r.try_get::<String, _>(idx).map_err(DbErr::from)?;
                serde_json::from_str(&s).map_err(|e| DbErr::custom(e.to_string()))
            }
            #[allow(unreachable_patterns)]
            _ => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }
}

fn is_col_null_by_name(row: &QueryResult, col: &str) -> bool {
    use sqlx::ValueRef;
    match &row.inner {
        #[cfg(feature = "sqlite")]
        RowInner::Sqlite(r) => r.try_get_raw(col).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "postgres")]
        RowInner::Postgres(r) => r.try_get_raw(col).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "mysql")]
        RowInner::MySql(r) => r.try_get_raw(col).map(|v| v.is_null()).unwrap_or(false),
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

fn is_col_null_by_idx(row: &QueryResult, idx: usize) -> bool {
    use sqlx::ValueRef;
    match &row.inner {
        #[cfg(feature = "sqlite")]
        RowInner::Sqlite(r) => r.try_get_raw(idx).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "postgres")]
        RowInner::Postgres(r) => r.try_get_raw(idx).map(|v| v.is_null()).unwrap_or(false),
        #[cfg(feature = "mysql")]
        RowInner::MySql(r) => r.try_get_raw(idx).map(|v| v.is_null()).unwrap_or(false),
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

impl<T: TryGetable> TryGetable for Option<T> {
    fn try_get_by_name(row: &QueryResult, col: &str) -> std::result::Result<Self, DbErr> {
        if is_col_null_by_name(row, col) {
            return Ok(None);
        }
        T::try_get_by_name(row, col).map(Some)
    }

    fn try_get_by_idx(row: &QueryResult, idx: usize) -> std::result::Result<Self, DbErr> {
        if is_col_null_by_idx(row, idx) {
            return Ok(None);
        }
        T::try_get_by_idx(row, idx).map(Some)
    }
}

#[cfg(feature = "sqlite")]
fn bind_sqlite<'q>(
    mut q: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments<'q>>,
    values: &'q [Value],
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments<'q>> {
    for val in values {
        q = match val {
            Value::Bool(v) => q.bind(*v),
            Value::TinyInt(v) => q.bind(v.map(i32::from)),
            Value::SmallInt(v) => q.bind(v.map(i32::from)),
            Value::Int(v) => q.bind(*v),
            Value::BigInt(v) => q.bind(*v),
            Value::Float(v) => q.bind(*v),
            Value::Double(v) => q.bind(*v),
            Value::String(v) => q.bind(v.as_deref().map(String::as_str)),
            Value::Bytes(v) => q.bind(v.as_deref().map(Vec::as_slice)),
            Value::Json(v) => q.bind(v.as_deref().map(|j| j.to_string())),
            Value::DateTime(v) => q.bind(*v),
            Value::NaiveDate(v) => q.bind(*v),
            Value::NaiveDateTime(v) => q.bind(*v),
        };
    }
    q
}

#[cfg(feature = "postgres")]
fn bind_postgres<'q>(
    mut q: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    values: &'q [Value],
) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
    for val in values {
        q = match val {
            Value::Bool(v) => q.bind(*v),
            Value::TinyInt(v) => q.bind(v.map(i16::from)),
            Value::SmallInt(v) => q.bind(*v),
            Value::Int(v) => q.bind(*v),
            Value::BigInt(v) => q.bind(*v),
            Value::Float(v) => q.bind(*v),
            Value::Double(v) => q.bind(*v),
            Value::String(v) => q.bind(v.as_deref().map(String::as_str)),
            Value::Bytes(v) => q.bind(v.as_deref().map(Vec::as_slice)),
            Value::Json(v) => q.bind(v.as_deref()),
            Value::DateTime(v) => q.bind(*v),
            Value::NaiveDate(v) => q.bind(*v),
            Value::NaiveDateTime(v) => q.bind(*v),
        };
    }
    q
}

#[cfg(feature = "mysql")]
fn bind_mysql<'q>(
    mut q: sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>,
    values: &'q [Value],
) -> sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments> {
    for val in values {
        q = match val {
            Value::Bool(v) => q.bind(*v),
            Value::TinyInt(v) => q.bind(*v),
            Value::SmallInt(v) => q.bind(*v),
            Value::Int(v) => q.bind(*v),
            Value::BigInt(v) => q.bind(*v),
            Value::Float(v) => q.bind(*v),
            Value::Double(v) => q.bind(*v),
            Value::String(v) => q.bind(v.as_deref().map(String::as_str)),
            Value::Bytes(v) => q.bind(v.as_deref().map(Vec::as_slice)),
            Value::Json(v) => q.bind(v.as_deref()),
            Value::DateTime(v) => q.bind(*v),
            Value::NaiveDate(v) => q.bind(*v),
            Value::NaiveDateTime(v) => q.bind(*v),
        };
    }
    q
}

/// Core async SQL execution trait implemented for [`DatabaseConnection`], [`DatabaseTransaction`],
/// and [`crate::ReplicatedDb`].
#[async_trait]
pub trait ConnectionTrait: Send + Sync {
    fn get_database_backend(&self) -> DatabaseBackend;

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr>;

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr>;

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr>;

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr>;
}

/// Trait for starting an ACID [`DatabaseTransaction`].
#[async_trait]
pub trait TransactionTrait: Send + Sync {
    async fn begin(&self) -> std::result::Result<DatabaseTransaction, DbErr>;
}

#[derive(Clone)]
enum PoolInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::SqlitePool),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool),
}

/// Pooled database connection backed directly by `sqlx`.
#[derive(Clone)]
pub struct DatabaseConnection {
    inner: PoolInner,
}

impl fmt::Debug for DatabaseConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseConnection")
            .field("backend", &self.get_database_backend())
            .finish()
    }
}

impl DatabaseConnection {
    pub(crate) async fn connect_sqlx(
        url: &str,
        opts: &DbOptions,
    ) -> std::result::Result<Self, DbErr> {
        if url.starts_with("sqlite:") {
            #[cfg(feature = "sqlite")]
            {
                let mut pool_opts = sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(opts.max_connections)
                    .min_connections(opts.min_connections)
                    .acquire_timeout(opts.connect_timeout);
                if let Some(idle) = opts.idle_timeout {
                    pool_opts = pool_opts.idle_timeout(idle);
                }
                if let Some(life) = opts.max_lifetime {
                    pool_opts = pool_opts.max_lifetime(life);
                }
                let pool = pool_opts.connect(url).await.map_err(DbErr::from)?;
                return Ok(Self {
                    inner: PoolInner::Sqlite(pool),
                });
            }
            #[cfg(not(feature = "sqlite"))]
            return Err(DbErr::custom("sqlite feature is not enabled"));
        }

        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            #[cfg(feature = "postgres")]
            {
                let mut pool_opts = sqlx::postgres::PgPoolOptions::new()
                    .max_connections(opts.max_connections)
                    .min_connections(opts.min_connections)
                    .acquire_timeout(opts.connect_timeout);
                if let Some(idle) = opts.idle_timeout {
                    pool_opts = pool_opts.idle_timeout(idle);
                }
                if let Some(life) = opts.max_lifetime {
                    pool_opts = pool_opts.max_lifetime(life);
                }
                let pool = pool_opts.connect(url).await.map_err(DbErr::from)?;
                return Ok(Self {
                    inner: PoolInner::Postgres(pool),
                });
            }
            #[cfg(not(feature = "postgres"))]
            return Err(DbErr::custom("postgres feature is not enabled"));
        }

        if url.starts_with("mysql://") || url.starts_with("mariadb://") {
            #[cfg(feature = "mysql")]
            {
                let mut pool_opts = sqlx::mysql::MySqlPoolOptions::new()
                    .max_connections(opts.max_connections)
                    .min_connections(opts.min_connections)
                    .acquire_timeout(opts.connect_timeout);
                if let Some(idle) = opts.idle_timeout {
                    pool_opts = pool_opts.idle_timeout(idle);
                }
                if let Some(life) = opts.max_lifetime {
                    pool_opts = pool_opts.max_lifetime(life);
                }
                let pool = pool_opts.connect(url).await.map_err(DbErr::from)?;
                return Ok(Self {
                    inner: PoolInner::MySql(pool),
                });
            }
            #[cfg(not(feature = "mysql"))]
            return Err(DbErr::custom("mysql feature is not enabled"));
        }

        Err(DbErr::custom(format!("Unsupported DATABASE_URL scheme: {url}")))
    }

    /// Gracefully close the underlying connection pool.
    pub async fn close(self) -> std::result::Result<(), DbErr> {
        match self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(p) => p.close().await,
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(p) => p.close().await,
            #[cfg(feature = "mysql")]
            PoolInner::MySql(p) => p.close().await,
        }
        Ok(())
    }
}

#[async_trait]
impl ConnectionTrait for DatabaseConnection {
    fn get_database_backend(&self) -> DatabaseBackend {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(_) => DatabaseBackend::Sqlite,
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(_) => DatabaseBackend::Postgres,
            #[cfg(feature = "mysql")]
            PoolInner::MySql(_) => DatabaseBackend::MySql,
        }
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => {
                let res = bind_sqlite(sqlx::query(&stmt.sql), &stmt.values)
                    .execute(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                let res = bind_postgres(sqlx::query(&stmt.sql), &stmt.values)
                    .execute(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => {
                let res = bind_mysql(sqlx::query(&stmt.sql), &stmt.values)
                    .execute(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => {
                let res = sqlx::raw_sql(sql).execute(pool).await.map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                let res = sqlx::raw_sql(sql).execute(pool).await.map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => {
                let res = sqlx::raw_sql(sql).execute(pool).await.map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => {
                let row = bind_sqlite(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_optional(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(row.map(|r| QueryResult {
                    inner: RowInner::Sqlite(r),
                }))
            }
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                let row = bind_postgres(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_optional(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(row.map(|r| QueryResult {
                    inner: RowInner::Postgres(r),
                }))
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => {
                let row = bind_mysql(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_optional(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(row.map(|r| QueryResult {
                    inner: RowInner::MySql(r),
                }))
            }
        }
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => {
                let rows = bind_sqlite(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_all(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(rows
                    .into_iter()
                    .map(|r| QueryResult {
                        inner: RowInner::Sqlite(r),
                    })
                    .collect())
            }
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                let rows = bind_postgres(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_all(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(rows
                    .into_iter()
                    .map(|r| QueryResult {
                        inner: RowInner::Postgres(r),
                    })
                    .collect())
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => {
                let rows = bind_mysql(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_all(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(rows
                    .into_iter()
                    .map(|r| QueryResult {
                        inner: RowInner::MySql(r),
                    })
                    .collect())
            }
        }
    }
}

enum TxInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::Transaction<'static, sqlx::Sqlite>),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::Transaction<'static, sqlx::Postgres>),
    #[cfg(feature = "mysql")]
    MySql(sqlx::Transaction<'static, sqlx::MySql>),
}

/// Active ACID database transaction backed directly by `sqlx::Transaction`.
///
/// Automatically rolls back when dropped if [`DatabaseTransaction::commit`] was not called.
pub struct DatabaseTransaction {
    backend: DatabaseBackend,
    inner: Arc<Mutex<Option<TxInner>>>,
}

impl fmt::Debug for DatabaseTransaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseTransaction")
            .field("backend", &self.backend)
            .finish()
    }
}

impl DatabaseTransaction {
    /// Commit this transaction atomically.
    pub async fn commit(self) -> std::result::Result<(), DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .take()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => t.commit().await.map_err(DbErr::from),
        }
    }

    /// Roll back this transaction explicitly.
    pub async fn rollback(self) -> std::result::Result<(), DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .take()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => t.rollback().await.map_err(DbErr::from),
        }
    }
}

#[async_trait]
impl TransactionTrait for DatabaseConnection {
    async fn begin(&self) -> std::result::Result<DatabaseTransaction, DbErr> {
        let backend = self.get_database_backend();
        let tx_inner = match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => TxInner::Sqlite(pool.begin().await.map_err(DbErr::from)?),
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => TxInner::Postgres(pool.begin().await.map_err(DbErr::from)?),
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => TxInner::MySql(pool.begin().await.map_err(DbErr::from)?),
        };
        Ok(DatabaseTransaction {
            backend,
            inner: Arc::new(Mutex::new(Some(tx_inner))),
        })
    }
}

#[async_trait]
impl ConnectionTrait for DatabaseTransaction {
    fn get_database_backend(&self) -> DatabaseBackend {
        self.backend
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => {
                let res = bind_sqlite(sqlx::query(&stmt.sql), &stmt.values)
                    .execute(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => {
                let res = bind_postgres(sqlx::query(&stmt.sql), &stmt.values)
                    .execute(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => {
                let res = bind_mysql(sqlx::query(&stmt.sql), &stmt.values)
                    .execute(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => {
                let res = sqlx::Executor::execute(&mut **t, sql)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => {
                let res = sqlx::Executor::execute(&mut **t, sql)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => {
                let res = sqlx::Executor::execute(&mut **t, sql)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => {
                let row = bind_sqlite(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_optional(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(row.map(|r| QueryResult {
                    inner: RowInner::Sqlite(r),
                }))
            }
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => {
                let row = bind_postgres(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_optional(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(row.map(|r| QueryResult {
                    inner: RowInner::Postgres(r),
                }))
            }
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => {
                let row = bind_mysql(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_optional(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(row.map(|r| QueryResult {
                    inner: RowInner::MySql(r),
                }))
            }
        }
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => {
                let rows = bind_sqlite(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_all(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(rows
                    .into_iter()
                    .map(|r| QueryResult {
                        inner: RowInner::Sqlite(r),
                    })
                    .collect())
            }
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => {
                let rows = bind_postgres(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_all(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(rows
                    .into_iter()
                    .map(|r| QueryResult {
                        inner: RowInner::Postgres(r),
                    })
                    .collect())
            }
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => {
                let rows = bind_mysql(sqlx::query(&stmt.sql), &stmt.values)
                    .fetch_all(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(rows
                    .into_iter()
                    .map(|r| QueryResult {
                        inner: RowInner::MySql(r),
                    })
                    .collect())
            }
        }
    }
}

#[cfg(test)]
mod pg_decode_tests {
    use super::*;

    fn pg_num(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(digits.len() as u16).to_be_bytes());
        buf.extend_from_slice(&weight.to_be_bytes());
        buf.extend_from_slice(&sign.to_be_bytes());
        buf.extend_from_slice(&dscale.to_be_bytes());
        for d in digits {
            buf.extend_from_slice(&d.to_be_bytes());
        }
        buf
    }

    #[test]
    fn decodes_pg_uuid_binary_correctly() {
        let raw = [
            0x20, 0x00, 0x00, 0x01, 0x00, 0x00, 0x40, 0x00,
            0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x2a,
        ];
        assert_eq!(
            decode_pg_uuid_bytes(&raw).unwrap(),
            "20000001-0000-4000-8000-00000000002a"
        );
    }

    #[test]
    fn decodes_pg_numeric_binary_exact_precision() {
        // 0.00
        assert_eq!(decode_pg_numeric_bytes(&pg_num(0, 0x0000, 2, &[])).unwrap(), "0.00");
        // 12500.00 -> weight=1, digits=[1, 2500], dscale=2
        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(1, 0x0000, 2, &[1, 2500])).unwrap(),
            "12500.00"
        );
        // -42.75 -> weight=0, sign=0x4000, digits=[42, 7500], dscale=2
        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(0, 0x4000, 2, &[42, 7500])).unwrap(),
            "-42.75"
        );
        // 0.0005 -> weight=-1, digits=[5], dscale=4
        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(-1, 0x0000, 4, &[5])).unwrap(),
            "0.0005"
        );
        // 9999999999999999.99 -> weight=3, digits=[9999, 9999, 9999, 9999, 9900], dscale=2
        assert_eq!(
            decode_pg_numeric_bytes(&pg_num(3, 0x0000, 2, &[9999, 9999, 9999, 9999, 9900])).unwrap(),
            "9999999999999999.99"
        );
        // NaN
        assert_eq!(decode_pg_numeric_bytes(&pg_num(0, 0xC000, 0, &[])).unwrap(), "NaN");
    }
}
