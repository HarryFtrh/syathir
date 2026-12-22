use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, GlobalScope, QueryBuilder};
use crate::sql::IntoParam;

pub struct DbRule;

fn apply_required_scopes<'a, E: DbExec>(
    db: &'a E,
    mut qb: QueryBuilder<'a>,
    scope_cols: &[&str],
) -> Result<QueryBuilder<'a>> {
    let active = db.active_scopes();
    for &col in scope_cols {
        let (_, val) = active
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(col))
            .ok_or(SyathirError::Forbidden)?;
        qb = qb.with_global_scope(GlobalScope::eq_locked(col, val.clone()));
    }
    Ok(qb)
}

impl DbRule {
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

    pub async fn exists_scoped<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        scope_cols: &[&str],
    ) -> Result<bool> {
        let qb = QueryBuilder::new_conn(db.as_query_conn(), table).where_eq(column, value);
        apply_required_scopes(db, qb, scope_cols)?.exists().await
    }

    pub async fn unique<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
    ) -> Result<bool> {
        Ok(!Self::exists(db, table, column, value).await?)
    }

    pub async fn unique_scoped<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        scope_cols: &[&str],
    ) -> Result<bool> {
        Ok(!Self::exists_scoped(db, table, column, value, scope_cols).await?)
    }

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

    pub async fn unique_except_scoped<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        id_column: &str,
        ignore_id: impl IntoParam,
        scope_cols: &[&str],
    ) -> Result<bool> {
        let qb = QueryBuilder::new_conn(db.as_query_conn(), table)
            .where_eq(column, value)
            .where_ne(id_column, ignore_id);
        let taken = apply_required_scopes(db, qb, scope_cols)?.exists().await?;
        Ok(!taken)
    }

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

    pub async fn assert_exists_scoped<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        scope_cols: &[&str],
    ) -> Result<()> {
        if Self::exists_scoped(db, table, column, value, scope_cols).await? {
            Ok(())
        } else {
            Err(SyathirError::Validation(format!(
                "The selected {column} does not exist in {table}."
            )))
        }
    }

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

    pub async fn assert_unique_scoped<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        scope_cols: &[&str],
    ) -> Result<()> {
        if Self::unique_scoped(db, table, column, value, scope_cols).await? {
            Ok(())
        } else {
            Err(SyathirError::Validation(format!(
                "The {column} has already been taken."
            )))
        }
    }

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

    pub async fn assert_unique_except_scoped<E: DbExec>(
        db: &E,
        table: &str,
        column: &str,
        value: impl IntoParam,
        id_column: &str,
        ignore_id: impl IntoParam,
        scope_cols: &[&str],
    ) -> Result<()> {
        if Self::unique_except_scoped(db, table, column, value, id_column, ignore_id, scope_cols)
            .await?
        {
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

        assert!(DbRule::exists(&db, "users", "email", "alice@example.com")
            .await
            .unwrap());
        assert!(
            !DbRule::exists(&db, "users", "email", "charlie@example.com")
                .await
                .unwrap()
        );

        assert!(!DbRule::unique(&db, "users", "email", "alice@example.com")
            .await
            .unwrap());
        assert!(DbRule::unique(&db, "users", "email", "charlie@example.com")
            .await
            .unwrap());

        assert!(
            DbRule::unique_except(&db, "users", "email", "alice@example.com", "id", 1i64)
                .await
                .unwrap()
        );
        assert!(
            !DbRule::unique_except(&db, "users", "email", "bob@example.com", "id", 1i64)
                .await
                .unwrap()
        );

        assert!(
            DbRule::assert_unique(&db, "users", "email", "alice@example.com")
                .await
                .is_err()
        );
        assert!(
            DbRule::assert_exists(&db, "users", "email", "ghost@example.com")
                .await
                .is_err()
        );
        assert!(
            DbRule::assert_exists(&db, "users", "email", "alice@example.com")
                .await
                .is_ok()
        );
    }
}
