//! Ergonomic SQL query helpers (`SqlExt`, `IntoParam`, `IntoParams`, `params![]`, and `Tx`).
//!
//! Eliminates repetitive `Statement::from_sql_and_values(DatabaseBackend::..., ..., vec![Value::...])`
//! boilerplate while remaining 100% compatible with SeaORM & SQLite/PostgreSQL/MySQL backends.

use async_trait::async_trait;
use crate::driver::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, FromQueryResult, QueryResult,
    Statement, Value,
};
use syathir_core::{Result, SyathirError};

use crate::db::Db;
use crate::row_ext::RowExt;

/// Convert a single Rust value into a [`sea_orm::Value`] without manual `Some(Box::new(...))`.
pub trait IntoParam {
    fn into_param(self) -> Value;
}

impl IntoParam for Value {
    fn into_param(self) -> Value {
        self
    }
}
impl IntoParam for String {
    fn into_param(self) -> Value {
        Value::String(Some(Box::new(self)))
    }
}
impl IntoParam for &str {
    fn into_param(self) -> Value {
        Value::String(Some(Box::new(self.to_owned())))
    }
}
impl IntoParam for &String {
    fn into_param(self) -> Value {
        Value::String(Some(Box::new(self.clone())))
    }
}
impl IntoParam for Option<String> {
    fn into_param(self) -> Value {
        Value::String(self.map(Box::new))
    }
}
impl IntoParam for Option<&str> {
    fn into_param(self) -> Value {
        Value::String(self.map(|s| Box::new(s.to_owned())))
    }
}
impl IntoParam for uuid::Uuid {
    fn into_param(self) -> Value {
        Value::String(Some(Box::new(self.to_string())))
    }
}
impl IntoParam for &uuid::Uuid {
    fn into_param(self) -> Value {
        Value::String(Some(Box::new(self.to_string())))
    }
}
impl IntoParam for Option<uuid::Uuid> {
    fn into_param(self) -> Value {
        Value::String(self.map(|u| Box::new(u.to_string())))
    }
}
impl IntoParam for i64 {
    fn into_param(self) -> Value {
        Value::BigInt(Some(self))
    }
}
impl IntoParam for Option<i64> {
    fn into_param(self) -> Value {
        Value::BigInt(self)
    }
}
impl IntoParam for i32 {
    fn into_param(self) -> Value {
        Value::Int(Some(self))
    }
}
impl IntoParam for Option<i32> {
    fn into_param(self) -> Value {
        Value::Int(self)
    }
}
impl IntoParam for i16 {
    fn into_param(self) -> Value {
        Value::SmallInt(Some(self))
    }
}
impl IntoParam for usize {
    fn into_param(self) -> Value {
        Value::BigInt(Some(self as i64))
    }
}
impl IntoParam for f64 {
    fn into_param(self) -> Value {
        Value::Double(Some(self))
    }
}
impl IntoParam for Option<f64> {
    fn into_param(self) -> Value {
        Value::Double(self)
    }
}
impl IntoParam for f32 {
    fn into_param(self) -> Value {
        Value::Float(Some(self))
    }
}
impl IntoParam for bool {
    fn into_param(self) -> Value {
        Value::Bool(Some(self))
    }
}
impl IntoParam for Option<bool> {
    fn into_param(self) -> Value {
        Value::Bool(self)
    }
}
impl IntoParam for Option<i16> {
    fn into_param(self) -> Value {
        Value::SmallInt(self)
    }
}
impl IntoParam for Option<f32> {
    fn into_param(self) -> Value {
        Value::Float(self)
    }
}
impl IntoParam for serde_json::Value {
    fn into_param(self) -> Value {
        Value::String(Some(Box::new(self.to_string())))
    }
}
impl IntoParam for Option<serde_json::Value> {
    fn into_param(self) -> Value {
        Value::String(self.map(|v| Box::new(v.to_string())))
    }
}
impl IntoParam for Vec<u8> {
    fn into_param(self) -> Value {
        Value::Bytes(Some(Box::new(self)))
    }
}
impl IntoParam for Option<Vec<u8>> {
    fn into_param(self) -> Value {
        Value::Bytes(self.map(Box::new))
    }
}
impl IntoParam for chrono::DateTime<chrono::Utc> {
    fn into_param(self) -> Value {
        Value::DateTime(Some(self))
    }
}
impl IntoParam for Option<chrono::DateTime<chrono::Utc>> {
    fn into_param(self) -> Value {
        Value::DateTime(self)
    }
}
impl IntoParam for chrono::NaiveDate {
    fn into_param(self) -> Value {
        Value::NaiveDate(Some(self))
    }
}
impl IntoParam for Option<chrono::NaiveDate> {
    fn into_param(self) -> Value {
        Value::NaiveDate(self)
    }
}
impl IntoParam for chrono::NaiveDateTime {
    fn into_param(self) -> Value {
        Value::NaiveDateTime(Some(self))
    }
}
impl IntoParam for Option<chrono::NaiveDateTime> {
    fn into_param(self) -> Value {
        Value::NaiveDateTime(self)
    }
}

/// Convert a tuple or `Vec<Value>` into SQL query parameters.
pub trait IntoParams {
    fn into_params(self) -> Vec<Value>;
}

impl IntoParams for () {
    fn into_params(self) -> Vec<Value> {
        Vec::new()
    }
}

impl IntoParams for Vec<Value> {
    fn into_params(self) -> Vec<Value> {
        self
    }
}

macro_rules! impl_into_params_tuple {
    ($(($($name:ident : $idx:tt),+)),* $(,)?) => {
        $(
            impl<$($name: IntoParam),+> IntoParams for ($($name,)+) {
                fn into_params(self) -> Vec<Value> {
                    vec![$(self.$idx.into_param()),+]
                }
            }
        )*
    };
}

impl_into_params_tuple!(
    (A: 0),
    (A: 0, B: 1),
    (A: 0, B: 1, C: 2),
    (A: 0, B: 1, C: 2, D: 3),
    (A: 0, B: 1, C: 2, D: 3, E: 4),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10),
    (A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10, L: 11),
);

/// Build a `Vec<sea_orm::Value>` from any number of heterogeneous parameters.
///
/// # Example
/// ```ignore
/// db.exec("INSERT INTO items (code, name, qty) VALUES ($1, $2, $3)", params!["A1", "Tape", 10]).await?;
/// ```
#[macro_export]
macro_rules! params {
    () => {
        ::std::vec::Vec::<$crate::Value>::new()
    };
    ($($val:expr),+ $(,)?) => {
        vec![$($crate::IntoParam::into_param($val)),+]
    };
}

/// Build a stack-allocated `[(&str, Value); N]` array of column-value pairs without repetitive
/// `.into_param()` boilerplate. Coerces directly to `&[(&str, Value)]` via `&fields!{ ... }`.
///
/// # Example
/// ```ignore
/// Product::create(&db, &fields! {
///     Product::COL_SKU => "LKB-48",
///     Product::COL_NAME => "Lakban Bening",
///     "is_active" => true,
/// }).await?;
/// ```
#[macro_export]
macro_rules! fields {
    () => {
        [] as [(&str, $crate::Value); 0]
    };
    ($($col:expr => $val:expr),+ $(,)?) => {
        [$(($col, $crate::IntoParam::into_param($val))),+]
    };
}

/// Ergonomic ACID transaction wrapper around [`DatabaseTransaction`].
/// Automatically rolls back if dropped without calling [`Tx::commit`].
pub struct Tx(pub DatabaseTransaction);

impl Tx {
    /// Start a fluent [`crate::QueryBuilder`] scoped to `table` inside this transaction.
    pub fn table(&self, table: impl Into<String>) -> crate::query_builder::QueryBuilder<'_> {
        crate::query_builder::QueryBuilder::new_conn(
            crate::query_builder::QueryConn::Tx(&self.0),
            table,
        )
    }

    /// Commit this transaction atomically.
    pub async fn commit(self) -> Result<()> {
        self.0
            .commit()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    /// Explicitly roll back this transaction.
    pub async fn rollback(self) -> Result<()> {
        self.0
            .rollback()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }
}

impl std::ops::Deref for Tx {
    type Target = DatabaseTransaction;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// High-DX SQL query & execution helpers implemented for [`Db`], [`Tx`], [`DatabaseConnection`], and [`DatabaseTransaction`].
#[async_trait]
pub trait SqlExt {
    /// Execute a write statement (`INSERT`, `UPDATE`, `DELETE`) and return `rows_affected`.
    async fn exec<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<u64>;

    /// Query at most one raw [`QueryResult`] row.
    async fn query_one<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<Option<QueryResult>>;

    /// Query all raw [`QueryResult`] rows.
    async fn query_all<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<Vec<QueryResult>>;

    /// Fetch an optional typed model implementing [`FromQueryResult`].
    async fn fetch_optional<T, P>(&self, sql: &str, params: P) -> Result<Option<T>>
    where
        T: FromQueryResult + Send,
        P: IntoParams + Send;

    /// Fetch a required typed model implementing [`FromQueryResult`], returning [`SyathirError::NotFound`] if missing.
    async fn fetch_one<T, P>(&self, sql: &str, params: P) -> Result<T>
    where
        T: FromQueryResult + Send,
        P: IntoParams + Send;

    /// Fetch all rows deserialized into typed models implementing [`FromQueryResult`].
    async fn fetch_all<T, P>(&self, sql: &str, params: P) -> Result<Vec<T>>
    where
        T: FromQueryResult + Send,
        P: IntoParams + Send;

    /// Query a single `i64` column (defaults to `"id"` or the named column). Useful for `RETURNING id` or `COUNT(*) AS id`.
    async fn query_id<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<Option<i64>> {
        let row = self.query_one(sql, params).await?;
        Ok(row.and_then(|r| r.i64("id")))
    }

    /// Query a single named `String` column from the first row.
    async fn query_str<P: IntoParams + Send>(&self, sql: &str, col: &str, params: P) -> Result<Option<String>> {
        let row = self.query_one(sql, params).await?;
        Ok(row.and_then(|r| r.str(col)))
    }
}

async fn exec_conn<C: ConnectionTrait>(conn: &C, sql: &str, params: Vec<Value>) -> Result<u64> {
    let stmt = Statement::from_sql_and_values(conn.get_database_backend(), sql, params);
    let res = conn
        .execute(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(res.rows_affected())
}

async fn query_one_conn<C: ConnectionTrait>(
    conn: &C,
    sql: &str,
    params: Vec<Value>,
) -> Result<Option<QueryResult>> {
    let stmt = Statement::from_sql_and_values(conn.get_database_backend(), sql, params);
    conn.query_one(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))
}

async fn query_all_conn<C: ConnectionTrait>(
    conn: &C,
    sql: &str,
    params: Vec<Value>,
) -> Result<Vec<QueryResult>> {
    let stmt = Statement::from_sql_and_values(conn.get_database_backend(), sql, params);
    conn.query_all(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))
}

macro_rules! impl_sql_ext {
    ($ty:ty, $s:ident => $conn:expr) => {
        #[async_trait]
        impl SqlExt for $ty {
            async fn exec<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<u64> {
                let $s = self;
                exec_conn($conn, sql, params.into_params()).await
            }

            async fn query_one<P: IntoParams + Send>(
                &self,
                sql: &str,
                params: P,
            ) -> Result<Option<QueryResult>> {
                let $s = self;
                query_one_conn($conn, sql, params.into_params()).await
            }

            async fn query_all<P: IntoParams + Send>(
                &self,
                sql: &str,
                params: P,
            ) -> Result<Vec<QueryResult>> {
                let $s = self;
                query_all_conn($conn, sql, params.into_params()).await
            }

            async fn fetch_optional<T, P>(&self, sql: &str, params: P) -> Result<Option<T>>
            where
                T: FromQueryResult + Send,
                P: IntoParams + Send,
            {
                let $s = self;
                let row = query_one_conn($conn, sql, params.into_params()).await?;
                match row {
                    Some(r) => T::from_query_result(&r, "")
                        .map(Some)
                        .map_err(|e| SyathirError::Database(e.to_string())),
                    None => Ok(None),
                }
            }

            async fn fetch_one<T, P>(&self, sql: &str, params: P) -> Result<T>
            where
                T: FromQueryResult + Send,
                P: IntoParams + Send,
            {
                self.fetch_optional(sql, params)
                    .await?
                    .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
            }

            async fn fetch_all<T, P>(&self, sql: &str, params: P) -> Result<Vec<T>>
            where
                T: FromQueryResult + Send,
                P: IntoParams + Send,
            {
                let $s = self;
                let rows = query_all_conn($conn, sql, params.into_params()).await?;
                rows.iter()
                    .map(|r| T::from_query_result(r, "").map_err(|e| SyathirError::Database(e.to_string())))
                    .collect()
            }
        }
    };
}

impl_sql_ext!(Db, s => &s.conn);
impl_sql_ext!(Tx, s => &s.0);
impl_sql_ext!(DatabaseConnection, s => s);
impl_sql_ext!(DatabaseTransaction, s => s);

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[derive(Debug, crate::FromQueryResult, PartialEq)]
    #[from_query_result(crate_path = "crate")]
    struct Item {
        id: i64,
        name: String,
        active: bool,
    }

    #[tokio::test]
    async fn sql_ext_crud_and_tx_ergonomics() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, active BOOLEAN NOT NULL)",
            (),
        )
        .await
        .unwrap();

        let tx = db.begin().await.unwrap();
        tx.exec("INSERT INTO items (name, active) VALUES (?, ?)", ("Lakban", true))
            .await
            .unwrap();
        tx.exec("INSERT INTO items (name, active) VALUES (?, ?)", params!["PE Foam", false])
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let items: Vec<Item> = db.fetch_all("SELECT id, name, active FROM items ORDER BY id", ()).await.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Lakban");
        assert!(items[0].active);

        let one: Item = db.fetch_one("SELECT id, name, active FROM items WHERE id = ?", (1_i64,)).await.unwrap();
        assert_eq!(one.name, "Lakban");

        let affected = db.exec("UPDATE items SET name = ? WHERE id = ?", ("Lakban Bening", 1_i64)).await.unwrap();
        assert_eq!(affected, 1);

        let missing = db.fetch_one::<Item, _>("SELECT id, name, active FROM items WHERE id = ?", (999_i64,)).await;
        assert!(matches!(missing, Err(SyathirError::NotFound(_))));
    }
}
