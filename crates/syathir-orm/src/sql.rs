use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, FromQueryResult,
    QueryResult, Statement, Value,
};
use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::db::Db;
use crate::row_ext::RowExt;

/// Trait defining `IntoParam` behavior for sql.
pub trait IntoParam {
    fn into_param(self) -> Value;

    /// Null [`Value`] matching this type's SQL representation for `Option<Self>::None`.
    fn null_param() -> Value {
        Value::String(None)
    }
}

impl<T: IntoParam> IntoParam for Option<T> {
    fn into_param(self) -> Value {
        match self {
            Some(v) => v.into_param(),
            None => T::null_param(),
        }
    }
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
impl IntoParam for uuid::Uuid {
    fn into_param(self) -> Value {
        Value::Uuid(Some(self))
    }
    fn null_param() -> Value {
        Value::Uuid(None)
    }
}
impl IntoParam for &uuid::Uuid {
    fn into_param(self) -> Value {
        Value::Uuid(Some(*self))
    }
    fn null_param() -> Value {
        Value::Uuid(None)
    }
}
impl IntoParam for i64 {
    fn into_param(self) -> Value {
        Value::BigInt(Some(self))
    }
    fn null_param() -> Value {
        Value::BigInt(None)
    }
}
impl IntoParam for i32 {
    fn into_param(self) -> Value {
        Value::Int(Some(self))
    }
    fn null_param() -> Value {
        Value::Int(None)
    }
}
impl IntoParam for i16 {
    fn into_param(self) -> Value {
        Value::SmallInt(Some(self))
    }
    fn null_param() -> Value {
        Value::SmallInt(None)
    }
}
impl IntoParam for usize {
    fn into_param(self) -> Value {
        Value::BigInt(Some(self as i64))
    }
    fn null_param() -> Value {
        Value::BigInt(None)
    }
}
impl IntoParam for f64 {
    fn into_param(self) -> Value {
        Value::Double(Some(self))
    }
    fn null_param() -> Value {
        Value::Double(None)
    }
}
impl IntoParam for f32 {
    fn into_param(self) -> Value {
        Value::Float(Some(self))
    }
    fn null_param() -> Value {
        Value::Float(None)
    }
}
impl IntoParam for bool {
    fn into_param(self) -> Value {
        Value::Bool(Some(self))
    }
    fn null_param() -> Value {
        Value::Bool(None)
    }
}
impl IntoParam for serde_json::Value {
    fn into_param(self) -> Value {
        Value::Json(Some(Box::new(self)))
    }
    fn null_param() -> Value {
        Value::Json(None)
    }
}
impl IntoParam for Vec<u8> {
    fn into_param(self) -> Value {
        Value::Bytes(Some(Box::new(self)))
    }
    fn null_param() -> Value {
        Value::Bytes(None)
    }
}
impl IntoParam for chrono::DateTime<chrono::Utc> {
    fn into_param(self) -> Value {
        Value::DateTime(Some(self))
    }
    fn null_param() -> Value {
        Value::DateTime(None)
    }
}
impl IntoParam for chrono::NaiveDate {
    fn into_param(self) -> Value {
        Value::NaiveDate(Some(self))
    }
    fn null_param() -> Value {
        Value::NaiveDate(None)
    }
}
impl IntoParam for chrono::NaiveDateTime {
    fn into_param(self) -> Value {
        Value::NaiveDateTime(Some(self))
    }
    fn null_param() -> Value {
        Value::NaiveDateTime(None)
    }
}

/// Trait defining `IntoParams` behavior for sql.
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

#[macro_export]
macro_rules! params {
    () => {
        ::std::vec::Vec::<$crate::Value>::new()
    };
    ($($val:expr),+ $(,)?) => {
        vec![$($crate::IntoParam::into_param($val)),+]
    };
}

#[macro_export]
macro_rules! fields {
    () => {
        [] as [(&str, $crate::Value); 0]
    };
    ($($col:expr => $val:expr),+ $(,)?) => {
        [$(($col, $crate::IntoParam::into_param($val))),+]
    };
}

/// Builder for constructing `SqlBuilder` in sql.
#[derive(Debug, Clone)]
pub struct SqlBuilder {
    sql: String,
    params: Vec<Value>,
    backend: DatabaseBackend,
}

impl Default for SqlBuilder {
    fn default() -> Self {
        Self {
            sql: String::new(),
            params: Vec::new(),
            backend: DatabaseBackend::Postgres,
        }
    }
}

impl SqlBuilder {
    pub fn new(base: impl Into<String>) -> Self {
        Self::for_backend(DatabaseBackend::Postgres, base)
    }

    pub fn for_backend(backend: DatabaseBackend, base: impl Into<String>) -> Self {
        Self {
            sql: base.into(),
            params: Vec::new(),
            backend,
        }
    }

    pub fn push(&mut self, fragment: &str) -> &mut Self {
        self.sql.push_str(fragment);
        self
    }

    pub fn push_bind<T: IntoParam>(&mut self, val: T) -> &mut Self {
        self.params.push(val.into_param());
        match self.backend {
            DatabaseBackend::Postgres => {
                let idx = self.params.len();
                self.sql.push_str(&format!("${idx}"));
            }
            DatabaseBackend::Sqlite | DatabaseBackend::MySql => {
                self.sql.push('?');
            }
        }
        self
    }

    pub fn push_clause<T: IntoParam>(&mut self, prefix: &str, val: T, suffix: &str) -> &mut Self {
        self.sql.push_str(prefix);
        self.push_bind(val);
        self.sql.push_str(suffix);
        self
    }

    pub fn build(self) -> (String, Vec<Value>) {
        (self.sql, self.params)
    }
}

/// `Tx` type for sql.
pub struct Tx(pub DatabaseTransaction);

impl Tx {
    pub fn table(&self, table: impl Into<String>) -> crate::query_builder::QueryBuilder<'_> {
        crate::query_builder::QueryBuilder::new_conn(
            crate::query_builder::QueryConn::Tx(&self.0),
            table,
        )
    }

    pub async fn fetch_all_as<T: FromQueryResult + Send>(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<Vec<T>> {
        self.fetch_all(sql, params).await
    }

    pub async fn fetch_one_as<T: FromQueryResult + Send>(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<T> {
        self.fetch_one(sql, params).await
    }

    pub async fn fetch_opt_as<T: FromQueryResult + Send>(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<Option<T>> {
        self.fetch_optional(sql, params).await
    }

    pub async fn savepoint(&self, name: &str) -> Result<()> {
        self.0
            .savepoint(name)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    pub async fn release_savepoint(&self, name: &str) -> Result<()> {
        self.0
            .release_savepoint(name)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    pub async fn rollback_to_savepoint(&self, name: &str) -> Result<()> {
        self.0
            .rollback_to_savepoint(name)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    /// Execute an async block inside a named SQL `SAVEPOINT` (auto-releases on `Ok`, auto-rolls back on `Err`).
    pub async fn with_savepoint<T, Fut>(&self, name: &str, fut: Fut) -> Result<T>
    where
        Fut: std::future::Future<Output = Result<T>>,
    {
        self.savepoint(name).await?;
        match fut.await {
            Ok(val) => {
                self.release_savepoint(name).await?;
                Ok(val)
            }
            Err(err) => {
                let _ = self.rollback_to_savepoint(name).await;
                let _ = self.release_savepoint(name).await;
                Err(err)
            }
        }
    }

    pub async fn commit(self) -> Result<()> {
        self.0
            .commit()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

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

/// Trait defining `SqlExt` behavior for sql.
#[async_trait]
pub trait SqlExt {
    async fn exec<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<u64>;

    async fn query_one<P: IntoParams + Send>(
        &self,
        sql: &str,
        params: P,
    ) -> Result<Option<QueryResult>>;

    async fn query_all<P: IntoParams + Send>(
        &self,
        sql: &str,
        params: P,
    ) -> Result<Vec<QueryResult>>;

    async fn fetch_optional<T, P>(&self, sql: &str, params: P) -> Result<Option<T>>
    where
        T: FromQueryResult + Send,
        P: IntoParams + Send;

    async fn fetch_one<T, P>(&self, sql: &str, params: P) -> Result<T>
    where
        T: FromQueryResult + Send,
        P: IntoParams + Send;

    async fn fetch_all<T, P>(&self, sql: &str, params: P) -> Result<Vec<T>>
    where
        T: FromQueryResult + Send,
        P: IntoParams + Send;

    async fn query_id<P: IntoParams + Send>(&self, sql: &str, params: P) -> Result<Option<i64>> {
        let row = self.query_one(sql, params).await?;
        Ok(row.and_then(|r| r.i64("id")))
    }

    async fn query_str<P: IntoParams + Send>(
        &self,
        sql: &str,
        col: &str,
        params: P,
    ) -> Result<Option<String>> {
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
                    .map(|r| {
                        T::from_query_result(r, "")
                            .map_err(|e| SyathirError::Database(e.to_string()))
                    })
                    .collect()
            }
        }
    };
}

impl_sql_ext!(Db, s => &s.conn);
impl_sql_ext!(crate::replicated::ReplicatedDb, s => s);
impl_sql_ext!(Tx, s => &s.0);
impl_sql_ext!(DatabaseConnection, s => s);
impl_sql_ext!(DatabaseTransaction, s => s);

#[cfg(test)]
mod sql_builder_tests {
    use super::*;

    #[test]
    fn sql_builder_emits_backend_specific_placeholders() {
        let mut pg = SqlBuilder::new("SELECT * FROM users WHERE name = ");
        pg.push_bind("alice").push(" AND age > ").push_bind(30_i32);
        let (pg_sql, pg_params) = pg.build();
        assert_eq!(pg_sql, "SELECT * FROM users WHERE name = $1 AND age > $2");
        assert_eq!(pg_params.len(), 2);

        let mut sqlite =
            SqlBuilder::for_backend(DatabaseBackend::Sqlite, "SELECT * FROM users WHERE name = ");
        sqlite
            .push_bind("alice")
            .push(" AND age > ")
            .push_bind(30_i32);
        let (sqlite_sql, sqlite_params) = sqlite.build();
        assert_eq!(sqlite_sql, "SELECT * FROM users WHERE name = ? AND age > ?");
        assert_eq!(sqlite_params.len(), 2);
    }
}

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
        tx.exec(
            "INSERT INTO items (name, active) VALUES (?, ?)",
            ("Widget", true),
        )
        .await
        .unwrap();
        tx.exec(
            "INSERT INTO items (name, active) VALUES (?, ?)",
            params!["PE Foam", false],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let items: Vec<Item> = db
            .fetch_all("SELECT id, name, active FROM items ORDER BY id", ())
            .await
            .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Widget");
        assert!(items[0].active);

        let one: Item = db
            .fetch_one("SELECT id, name, active FROM items WHERE id = ?", (1_i64,))
            .await
            .unwrap();
        assert_eq!(one.name, "Widget");

        let affected = db
            .exec(
                "UPDATE items SET name = ? WHERE id = ?",
                ("Widget Pro", 1_i64),
            )
            .await
            .unwrap();
        assert_eq!(affected, 1);

        let missing = db
            .fetch_one::<Item, _>(
                "SELECT id, name, active FROM items WHERE id = ?",
                (999_i64,),
            )
            .await;
        assert!(matches!(missing, Err(SyathirError::NotFound(_))));
    }
}
