use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, GlobalScope, QueryBuilder};
use crate::sql::IntoParam;

/// Database validation rules (`exists`, `unique`, `unique_except`) that automatically
/// enforce active isolation scopes from [`DbExec`].
///
/// # PostgreSQL Row-Level Security (RLS)
/// For PostgreSQL tables protected by RLS policies (`current_setting('app.current_<scope>_id')`),
/// pass a [`crate::ScopedTx`] obtained from [`crate::ScopedDb::transaction`] so `SET LOCAL`
/// session variables are active alongside the application-level `GlobalScope` predicates.
pub struct DbRule;

fn scope_key_to_column(key: &str) -> String {
    if key.ends_with("_id") {
        key.to_string()
    } else {
        format!("{key}_id")
    }
}

fn apply_active_scopes<'a, E: DbExec>(db: &'a E, mut qb: QueryBuilder<'a>) -> QueryBuilder<'a> {
    for (k, v) in db.active_scopes() {
        let col = scope_key_to_column(k);
        let val = if db.is_string_scope(k) {
            crate::Value::from(v.trim().to_string())
        } else {
            crate::scoped::parse_scope_value(v)
        };
        qb = qb.with_global_scope(GlobalScope::eq_locked(col, val));
    }
    qb
}

fn apply_required_scopes<'a, E: DbExec>(
    db: &'a E,
    mut qb: QueryBuilder<'a>,
    scope_cols: &[&str],
) -> Result<QueryBuilder<'a>> {
    if scope_cols.is_empty() {
        return Err(SyathirError::Validation(
            "DbRule scoped check requires at least one scope column".into(),
        ));
    }
    let active = db.active_scopes();
    let mut bound_indices = Vec::with_capacity(scope_cols.len());
    for &col in scope_cols {
        let (idx, (matched_k, val)) = active
            .iter()
            .enumerate()
            .find(|(_, (k, _))| {
                k.eq_ignore_ascii_case(col)
                    || col
                        .strip_suffix("_id")
                        .is_some_and(|base| k.eq_ignore_ascii_case(base))
                    || k.strip_suffix("_id")
                        .is_some_and(|base| col.eq_ignore_ascii_case(base))
            })
            .ok_or(SyathirError::Forbidden)?;
        bound_indices.push(idx);
        let bound = if db.is_string_scope(matched_k) || db.is_string_scope(col) {
            crate::Value::from(val.trim().to_string())
        } else {
            crate::scoped::parse_scope_value(val)
        };
        qb = qb.with_global_scope(GlobalScope::eq_locked(col, bound));
    }
    for (idx, (k, v)) in active.iter().enumerate() {
        if bound_indices.contains(&idx) {
            continue;
        }
        let col = scope_key_to_column(k);
        let val = if db.is_string_scope(k) {
            crate::Value::from(v.trim().to_string())
        } else {
            crate::scoped::parse_scope_value(v)
        };
        qb = qb.with_global_scope(GlobalScope::eq_locked(col, val));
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
        let qb = QueryBuilder::new_conn(db.as_query_conn(), table).where_eq(column, value);
        apply_active_scopes(db, qb).exists().await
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
        let qb = QueryBuilder::new_conn(db.as_query_conn(), table)
            .where_eq(column, value)
            .where_ne(id_column, ignore_id);
        let taken = apply_active_scopes(db, qb).exists().await?;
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

#[cfg(all(test, feature = "sqlite"))]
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

    #[tokio::test]
    async fn db_rule_propagates_scoped_db_tenant_and_fails_closed_on_empty_scope_cols() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, tenant_id INTEGER NOT NULL, email TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        db.exec(
            "INSERT INTO users (id, tenant_id, email) VALUES (1, 1, 'alice@example.com'), (2, 2, 'bob@example.com')",
            (),
        )
        .await
        .unwrap();

        let t1 = db.for_tenant("1").unwrap();
        let t2 = db.for_tenant("2").unwrap();

        assert!(DbRule::exists(&t1, "users", "email", "alice@example.com")
            .await
            .unwrap());
        assert!(!DbRule::exists(&t2, "users", "email", "alice@example.com")
            .await
            .unwrap());

        assert!(!DbRule::unique(&t1, "users", "email", "alice@example.com")
            .await
            .unwrap());
        assert!(DbRule::unique(&t2, "users", "email", "alice@example.com")
            .await
            .unwrap());

        assert!(
            DbRule::unique_except(&t1, "users", "email", "alice@example.com", "id", 1i64)
                .await
                .unwrap()
        );
        assert!(
            DbRule::unique_except(&t1, "users", "email", "bob@example.com", "id", 1i64)
                .await
                .unwrap()
        );
        assert!(
            !DbRule::unique_except(&t2, "users", "email", "bob@example.com", "id", 99i64)
                .await
                .unwrap()
        );

        // apply_required_scopes must match base scope name ("tenant" -> "tenant_id") and bind typed value
        assert!(
            DbRule::exists_scoped(&t1, "users", "email", "alice@example.com", &["tenant_id"])
                .await
                .unwrap()
        );
        assert!(
            !DbRule::exists_scoped(&t2, "users", "email", "alice@example.com", &["tenant_id"])
                .await
                .unwrap()
        );

        // Empty scope_cols must fail closed with Validation error
        let err = DbRule::exists_scoped(&t1, "users", "email", "alice@example.com", &[])
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
    }
}
