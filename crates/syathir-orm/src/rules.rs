//! Database-backed validation rules (`unique`, `exists`) for Syathir ORM.
//!
//! Works uniformly on `&Db` and `&Tx` across PostgreSQL, MySQL, and SQLite via [`DbExec`].
//!
//! # Example
//! ```ignore
//! DbRule::assert_unique(&db, "users", "email", &payload.email).await?;
//! DbRule::assert_unique_except(&db, "users", "email", &payload.email, "id", user.id).await?;
//! DbRule::assert_exists(&db, "warehouses", "id", payload.warehouse_id).await?;
//! ```

use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, QueryBuilder};
use crate::sql::IntoParam;

/// Cross-backend database validation helpers (`unique` / `exists`).
pub struct DbRule;

impl DbRule {
    /// Returns `true` if at least one row exists where `table.column = value`.
    pub async fn exists<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
    ) -> Result<bool> {
        QueryBuilder::new_conn(db.as_query_conn(), table)
            .where_eq(column, value)
            .exists()
            .await
    }

    /// Returns `true` if NO row exists where `table.column = value`.
    pub async fn unique<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
    ) -> Result<bool> {
        Ok(!Self::exists(db, table, column, value).await?)
    }

    /// Returns `true` if NO row exists where `table.column = value` AND `id_column != ignore_id`.
    ///
    /// Useful on `PUT`/`PATCH` update handlers so a record does not conflict with itself.
    pub async fn unique_except<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        id_column: &str,
        ignore_id: impl IntoParam,
    ) -> Result<bool> {
        let taken = QueryBuilder::new_conn(db.as_query_conn(), table)
            .where_eq(column, value)
            .where_ne(id_column, ignore_id)
            .exists()
            .await?;
        Ok(!taken)
    }

    /// Assert that `table.column = value` exists; otherwise returns `SyathirError::Validation` (HTTP 422).
    pub async fn assert_exists<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
    ) -> Result<()> {
        if Self::exists(db, table, column, value).await? {
            Ok(())
        } else {
            Err(SyathirError::Validation(format!(
                "The selected {column} does not exist in {table}."
            )))
        }
    }

    /// Assert that `table.column = value` is unique; otherwise returns `SyathirError::Validation` (HTTP 422).
    pub async fn assert_unique<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
    ) -> Result<()> {
        if Self::unique(db, table, column, value).await? {
            Ok(())
        } else {
            Err(SyathirError::Validation(format!(
                "The {column} has already been taken."
            )))
        }
    }

    /// Assert that `table.column = value` is unique excluding `id_column = ignore_id`;
    /// otherwise returns `SyathirError::Validation` (HTTP 422).
    pub async fn assert_unique_except<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        id_column: &str,
        ignore_id: impl IntoParam,
    ) -> Result<()> {
        if Self::unique_except(db, table, column, value, id_column, ignore_id).await? {
            Ok(())
        } else {
            Err(SyathirError::Validation(format!(
                "The {column} has already been taken."
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Db, SqlExt};

    #[tokio::test]
    async fn db_rule_unique_and_exists_work_on_sqlite() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE)",
            (),
        )
        .await
        .unwrap();
        db.exec(
            "INSERT INTO users (id, email) VALUES (1, 'alice@example.com'), (2, 'bob@example.com')",
            (),
        )
        .await
        .unwrap();

        assert!(DbRule::exists(&db, "users", "email", "alice@example.com").await.unwrap());
        assert!(!DbRule::exists(&db, "users", "email", "charlie@example.com").await.unwrap());

        assert!(!DbRule::unique(&db, "users", "email", "alice@example.com").await.unwrap());
        assert!(DbRule::unique(&db, "users", "email", "charlie@example.com").await.unwrap());

        // Same user updating their own email is allowed; colliding with bob is rejected
        assert!(DbRule::unique_except(&db, "users", "email", "alice@example.com", "id", 1i64).await.unwrap());
        assert!(!DbRule::unique_except(&db, "users", "email", "bob@example.com", "id", 1i64).await.unwrap());

        assert!(DbRule::assert_unique(&db, "users", "email", "alice@example.com").await.is_err());
        assert!(DbRule::assert_exists(&db, "users", "email", "ghost@example.com").await.is_err());
        assert!(DbRule::assert_exists(&db, "users", "email", "alice@example.com").await.is_ok());
    }
}
