use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, QueryResult, Statement,
    TransactionTrait, Value,
};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::types::validate_ident_for_backend;
use super::{LockMode, QueryBuilder, QueryConn};

fn build_mysql_id_and_scope_clause(
    backend: DatabaseBackend,
    id_col: &str,
    ids: &[Value],
    locked_scopes: &[(&str, &Value)],
) -> Result<(String, Vec<Value>)> {
    let id_phs: Vec<&str> = std::iter::repeat_n("?", ids.len()).collect();
    let mut sql = format!("WHERE {id_col} IN ({})", id_phs.join(", "));
    let mut params = ids.to_vec();
    for (scol, sval) in locked_scopes {
        let sc = validate_ident_for_backend(scol, backend)?;
        if sval.is_null() {
            sql.push_str(&format!(" AND {sc} IS NULL"));
        } else {
            sql.push_str(&format!(" AND {sc} = ?"));
            params.push((*sval).clone());
        }
    }
    Ok((sql, params))
}

impl QueryBuilder<'_> {
    pub(super) fn reject_unsupported_write_clauses(&self, op: &str) -> Result<()> {
        if self.limit_val.is_some() || self.offset_val.is_some() {
            return Err(SyathirError::Database(format!(
                "`{op}` does not support LIMIT/OFFSET clauses; fetch target IDs first and filter with `where_in`"
            )));
        }
        if !self.joins.is_empty() || !self.lateral_joins.is_empty() {
            return Err(SyathirError::Database(format!(
                "`{op}` does not support JOIN clauses; use a subquery or fetch target IDs first"
            )));
        }
        if !self.ctes.is_empty() {
            return Err(SyathirError::Database(format!(
                "`{op}` does not support WITH (CTE) clauses"
            )));
        }
        Ok(())
    }

    pub async fn increment(self, col: &str, amount: i64) -> Result<u64> {
        self.reject_unsupported_write_clauses("increment")?;
        self.enforce_not_locked_scope_col(col)?;
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let c = validate_ident_for_backend(col, backend)?;
        let mut vals = vec![amount.into_param()];
        let (where_sql, where_vals) = self.build_where(backend, 2)?;
        vals.extend(where_vals);
        let sql = format!(
            "UPDATE {table} SET {c} = {c} + {}{where_sql}",
            Self::ph(backend, 1)
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn decrement(self, col: &str, amount: i64) -> Result<u64> {
        self.reject_unsupported_write_clauses("decrement")?;
        self.enforce_not_locked_scope_col(col)?;
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let c = validate_ident_for_backend(col, backend)?;
        let mut vals = vec![amount.into_param()];
        let (where_sql, where_vals) = self.build_where(backend, 2)?;
        vals.extend(where_vals);
        let sql = format!(
            "UPDATE {table} SET {c} = {c} - {}{where_sql}",
            Self::ph(backend, 1)
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn update(self, fields: &[(&str, Value)]) -> Result<u64> {
        self.reject_unsupported_write_clauses("update")?;
        self.enforce_locked_update_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Update requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut sets = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident_for_backend(col, backend)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {}{where_sql}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Optimistic-locking update: requires `version_col = expected_version` and atomically increments
    /// `version_col = version_col + 1`. Returns `SyathirError::Conflict` (`409`) if 0 rows matched.
    pub async fn update_versioned(
        mut self,
        version_col: &str,
        expected_version: i64,
        fields: &[(&str, Value)],
    ) -> Result<u64> {
        self.reject_unsupported_write_clauses("update_versioned")?;
        self.enforce_locked_update_fields(fields)?;
        self.enforce_not_locked_scope_col(version_col)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "update_versioned requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let vcol = validate_ident_for_backend(version_col, backend)?;
        self = self
            .group_existing_wheres()
            .where_eq(version_col, expected_version);

        let mut sets = Vec::with_capacity(fields.len() + 1);
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident_for_backend(col, backend)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        sets.push(format!("{vcol} = {vcol} + 1"));
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {}{where_sql}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        let affected = res.rows_affected();
        if affected == 0 {
            return Err(SyathirError::Conflict(format!(
                "Optimistic lock conflict on `{table}`: expected `{version_col}` = {expected_version}"
            )));
        }
        Ok(affected)
    }

    async fn run_mysql_update_returning_in_tx(
        &self,
        tx: &DatabaseTransaction,
        table: &str,
        sets: &[String],
        set_vals: Vec<Value>,
    ) -> Result<Vec<QueryResult>> {
        let mut tx_qb = self.clone_with_conn(QueryConn::Tx(tx));
        if !matches!(
            tx_qb.lock_mode,
            Some(LockMode::ForUpdate | LockMode::ForUpdateSkipLocked | LockMode::ForUpdateNowait)
        ) {
            tx_qb.lock_mode = Some(LockMode::ForUpdate);
        }
        let pre_rows = tx_qb.rows_ref().await?;
        if pre_rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut ids = Vec::with_capacity(pre_rows.len());
        for r in &pre_rows {
            let id_val = if let Ok(id) = r.try_get::<i64>("", "id") {
                id.into_param()
            } else if let Ok(id) = r.try_get::<String>("", "id") {
                id.into_param()
            } else {
                return Err(SyathirError::Database(
                    "update_returning_rows on MySQL requires an `id` column (integer or string)"
                        .into(),
                ));
            };
            ids.push(id_val);
        }
        let id_col = validate_ident_for_backend("id", DatabaseBackend::MySql)?;
        let locked_scopes = self.locked_eq_scopes();
        let mut updated_rows = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(500) {
            let (id_where, id_params) = build_mysql_id_and_scope_clause(
                DatabaseBackend::MySql,
                &id_col,
                chunk,
                &locked_scopes,
            )?;
            let mut update_vals = set_vals.clone();
            update_vals.extend(id_params.clone());
            let update_sql = format!("UPDATE {table} SET {} {id_where}", sets.join(", "));
            tx.execute(Statement::from_sql_and_values(
                DatabaseBackend::MySql,
                update_sql,
                update_vals,
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
            let fetch_sql = format!("SELECT * FROM {table} {id_where}");
            let mut batch = tx
                .query_all(Statement::from_sql_and_values(
                    DatabaseBackend::MySql,
                    fetch_sql,
                    id_params,
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            updated_rows.append(&mut batch);
        }
        Ok(updated_rows)
    }

    pub async fn update_returning_rows(self, fields: &[(&str, Value)]) -> Result<Vec<QueryResult>> {
        self.reject_unsupported_write_clauses("update_returning_rows")?;
        self.enforce_locked_update_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Update requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut sets = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident_for_backend(col, backend)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        if backend == DatabaseBackend::MySql {
            return match self.conn {
                QueryConn::Tx(tx) => {
                    self.run_mysql_update_returning_in_tx(tx, &table, &sets, vals)
                        .await
                }
                QueryConn::Db(c) => {
                    let tx = c
                        .begin()
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    match self
                        .run_mysql_update_returning_in_tx(&tx, &table, &sets, vals)
                        .await
                    {
                        Ok(rows) => {
                            tx.commit()
                                .await
                                .map_err(|e| SyathirError::Database(e.to_string()))?;
                            Ok(rows)
                        }
                        Err(err) => {
                            let _ = tx.rollback().await;
                            Err(err)
                        }
                    }
                }
                QueryConn::Replicated(r) => {
                    r.mark_written();
                    let tx = r
                        .write()
                        .conn
                        .begin()
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    match self
                        .run_mysql_update_returning_in_tx(&tx, &table, &sets, vals)
                        .await
                    {
                        Ok(rows) => {
                            tx.commit()
                                .await
                                .map_err(|e| SyathirError::Database(e.to_string()))?;
                            Ok(rows)
                        }
                        Err(err) => {
                            let _ = tx.rollback().await;
                            Err(err)
                        }
                    }
                }
            };
        }
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!(
            "UPDATE {table} SET {}{where_sql} RETURNING *",
            sets.join(", ")
        );
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
        self.reject_unsupported_write_clauses("soft_delete")?;
        self.enforce_not_locked_scope_col(deleted_col)?;
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let col = validate_ident_for_backend(deleted_col, backend)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("UPDATE {table} SET {col} = CURRENT_TIMESTAMP{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn restore(self, deleted_col: &str) -> Result<u64> {
        self.reject_unsupported_write_clauses("restore")?;
        self.enforce_not_locked_scope_col(deleted_col)?;
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let col = validate_ident_for_backend(deleted_col, backend)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("UPDATE {table} SET {col} = NULL{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn delete(self) -> Result<u64> {
        self.reject_unsupported_write_clauses("delete")?;
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("DELETE FROM {table}{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_id_and_scope_clause_uses_is_null_for_null_locked_scopes() {
        let ids = vec![1i64.into_param(), 2i64.into_param()];
        let null_scope = Value::String(None);
        let tenant_scope = 42i64.into_param();
        let scopes = vec![("org_id", &null_scope), ("tenant_id", &tenant_scope)];

        let (sql, params) =
            build_mysql_id_and_scope_clause(DatabaseBackend::MySql, "`id`", &ids, &scopes).unwrap();

        assert_eq!(
            sql,
            "WHERE `id` IN (?, ?) AND org_id IS NULL AND tenant_id = ?"
        );
        assert_eq!(params.len(), 3);
        assert_eq!(params[2], tenant_scope);
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn update_returning_rows_honors_null_locked_scope() {
        let db = crate::Db::memory().await.unwrap();
        crate::SqlExt::exec(
            &db,
            "CREATE TABLE docs (id INTEGER PRIMARY KEY, org_id TEXT NULL, title TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        crate::SqlExt::exec(
            &db,
            "INSERT INTO docs (id, org_id, title) VALUES (1, NULL, 'old'), (2, 'acme', 'other')",
            (),
        )
        .await
        .unwrap();

        let rows = db
            .table("docs")
            .with_global_scope(crate::GlobalScope::eq_locked("org_id", Value::String(None)))
            .update_returning_rows(&[("title", "updated".into_param())])
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].try_get::<i64>("", "id").unwrap(), 1);
        assert_eq!(rows[0].try_get::<String>("", "title").unwrap(), "updated");
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn update_versioned_groups_or_wheres_against_precedence_bypass() {
        let db = crate::Db::memory().await.unwrap();
        crate::SqlExt::exec(
            &db,
            "CREATE TABLE items (id INTEGER PRIMARY KEY, status TEXT NOT NULL, version INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap();
        crate::SqlExt::exec(
            &db,
            "INSERT INTO items (id, status, version) VALUES (1, 'draft', 1), (2, 'review', 2)",
            (),
        )
        .await
        .unwrap();

        let affected = db
            .table("items")
            .where_eq("status", "draft")
            .or_where_eq("status", "review")
            .update_versioned("version", 2, &[("status", "published".into_param())])
            .await
            .unwrap();
        assert_eq!(affected, 1);

        let rows = db.table("items").order_asc("id").rows().await.unwrap();
        assert_eq!(rows[0].try_get::<String>("", "status").unwrap(), "draft");
        assert_eq!(rows[0].try_get::<i64>("", "version").unwrap(), 1);
        assert_eq!(
            rows[1].try_get::<String>("", "status").unwrap(),
            "published"
        );
        assert_eq!(rows[1].try_get::<i64>("", "version").unwrap(), 3);
    }
}
