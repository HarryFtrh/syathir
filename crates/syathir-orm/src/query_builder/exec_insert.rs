use crate::driver::{DatabaseBackend, QueryResult, Statement, Value};
use crate::row_ext::RowExt;
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::types::validate_ident_for_backend;
use super::QueryBuilder;

fn build_conflict_scope_where(
    table: &str,
    backend: DatabaseBackend,
    locked_scopes: &[(&str, &Value)],
    mut next_idx: usize,
    vals: &mut Vec<Value>,
) -> Result<(String, usize)> {
    let mut parts = Vec::new();
    for (scol, sval) in locked_scopes {
        let sc = validate_ident_for_backend(scol, backend)?;
        if sval.is_null() {
            parts.push(format!("{table}.{sc} IS NULL"));
        } else {
            parts.push(format!(
                "{table}.{sc} = {}",
                QueryBuilder::ph(backend, next_idx)
            ));
            vals.push((*sval).clone());
            next_idx += 1;
        }
    }
    let clause = if parts.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", parts.join(" AND "))
    };
    Ok((clause, next_idx))
}

fn append_mysql_locked_scope_conds(
    backend: DatabaseBackend,
    locked_scopes: &[(&str, &Value)],
    conds: &mut Vec<String>,
    vals: &mut Vec<Value>,
) -> Result<()> {
    for (sc, sv) in locked_scopes {
        let sc_ident = validate_ident_for_backend(sc, backend)?;
        if sv.is_null() {
            conds.push(format!("{sc_ident} IS NULL"));
        } else {
            conds.push(format!("{sc_ident} = ?"));
            vals.push((*sv).clone());
        }
    }
    Ok(())
}

impl QueryBuilder<'_> {
    pub async fn insert_many(self, columns: &[&str], rows: &[Vec<Value>]) -> Result<u64> {
        self.enforce_locked_insert_rows(columns, rows)?;
        if rows.is_empty() {
            return Ok(0);
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "insert_many requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident_for_backend(c, backend)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "insert_many row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES {}",
            cols.join(", "),
            groups.join(", ")
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Bulk-insert multiple rows and return all inserted rows via `RETURNING *` (PostgreSQL & SQLite).
    pub async fn insert_many_returning_rows(
        self,
        columns: &[&str],
        rows: &[Vec<Value>],
    ) -> Result<Vec<QueryResult>> {
        self.enforce_locked_insert_rows(columns, rows)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "insert_many_returning_rows requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        if backend == DatabaseBackend::MySql {
            return Err(SyathirError::Validation(
                "insert_many_returning_rows is not supported on MySQL".into(),
            ));
        }
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident_for_backend(c, backend)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "insert_many_returning_rows row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES {} RETURNING *",
            cols.join(", "),
            groups.join(", ")
        );
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    /// Bulk-upsert multiple rows in a single SQL statement across PostgreSQL, SQLite, and MySQL.
    pub async fn upsert_many(
        self,
        columns: &[&str],
        rows: &[Vec<Value>],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        self.enforce_locked_insert_rows(columns, rows)?;
        if rows.is_empty() {
            return Ok(0);
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "upsert_many requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident_for_backend(c, backend)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "upsert_many row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                if conflict_cols.is_empty() {
                    return Err(SyathirError::Validation(
                        "upsert_many requires at least 1 conflict column on Postgres/SQLite".into(),
                    ));
                }
                let mut ccols = Vec::with_capacity(conflict_cols.len());
                for c in conflict_cols {
                    ccols.push(validate_ident_for_backend(c, backend)?);
                }
                if update_cols.is_empty() {
                    format!(
                        "INSERT INTO {table} ({}) VALUES {} ON CONFLICT ({}) DO NOTHING",
                        cols.join(", "),
                        groups.join(", "),
                        ccols.join(", ")
                    )
                } else {
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident_for_backend(u, backend)?;
                        sets.push(format!("{uc} = EXCLUDED.{uc}"));
                    }
                    let (conflict_where, _next_idx) = build_conflict_scope_where(
                        &table,
                        backend,
                        &self.locked_eq_scopes(),
                        idx,
                        &mut vals,
                    )?;
                    format!(
                        "INSERT INTO {table} ({}) VALUES {} ON CONFLICT ({}) DO UPDATE SET {}{conflict_where}",
                        cols.join(", "),
                        groups.join(", "),
                        ccols.join(", "),
                        sets.join(", ")
                    )
                }
            }
            DatabaseBackend::MySql => {
                if update_cols.is_empty() {
                    format!(
                        "INSERT IGNORE INTO {table} ({}) VALUES {}",
                        cols.join(", "),
                        groups.join(", ")
                    )
                } else {
                    let locked_scopes = self.locked_eq_scopes();
                    let mut scope_guards = Vec::with_capacity(locked_scopes.len());
                    for (sc, _) in &locked_scopes {
                        let sc_ident = validate_ident_for_backend(sc, backend)?;
                        scope_guards.push(format!("{sc_ident} <=> VALUES({sc_ident})"));
                    }
                    let guard_expr = scope_guards.join(" AND ");
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident_for_backend(u, backend)?;
                        if guard_expr.is_empty() {
                            sets.push(format!("{uc} = VALUES({uc})"));
                        } else {
                            sets.push(format!("{uc} = IF({guard_expr}, VALUES({uc}), {uc})"));
                        }
                    }
                    format!(
                        "INSERT INTO {table} ({}) VALUES {} ON DUPLICATE KEY UPDATE {}",
                        cols.join(", "),
                        groups.join(", "),
                        sets.join(", ")
                    )
                }
            }
        };
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Bulk-update multiple rows by key in a single atomic SQL statement (`CASE key WHEN ... THEN ... END`).
    ///
    /// Each entry in `rows` is `(key_value, values_matching_update_cols)`.
    pub async fn update_many(
        self,
        key_col: &str,
        update_cols: &[&str],
        rows: &[(Value, Vec<Value>)],
    ) -> Result<u64> {
        self.reject_unsupported_write_clauses("update_many")?;
        self.check_scope_error()?;
        for (scope_col, _) in self.locked_eq_scopes() {
            if update_cols.iter().any(|c| {
                c.rsplit('.')
                    .next()
                    .unwrap_or(c)
                    .trim()
                    .eq_ignore_ascii_case(scope_col)
            }) {
                return Err(SyathirError::Forbidden);
            }
        }
        if rows.is_empty() {
            return Ok(0);
        }
        if update_cols.is_empty() {
            return Err(SyathirError::Validation(
                "update_many requires at least 1 update column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let key_ident = validate_ident_for_backend(key_col, backend)?;
        let mut col_idents = Vec::with_capacity(update_cols.len());
        for c in update_cols {
            col_idents.push(validate_ident_for_backend(c, backend)?);
        }
        for (_, row_vals) in rows {
            if row_vals.len() != update_cols.len() {
                return Err(SyathirError::Validation(format!(
                    "update_many row value count {} does not match update_cols count {}",
                    row_vals.len(),
                    update_cols.len()
                )));
            }
        }

        let mut vals = Vec::with_capacity(rows.len() * (update_cols.len() * 2 + 1));
        let mut idx = 1usize;
        let mut sets = Vec::with_capacity(col_idents.len());
        for (col_idx, col_ident) in col_idents.iter().enumerate() {
            let mut cases = Vec::with_capacity(rows.len());
            for (key_val, row_vals) in rows {
                let k_ph = Self::ph(backend, idx);
                vals.push(key_val.clone());
                idx += 1;
                let v_ph = Self::ph(backend, idx);
                vals.push(row_vals[col_idx].clone());
                idx += 1;
                cases.push(format!("WHEN {k_ph} THEN {v_ph}"));
            }
            sets.push(format!(
                "{col_ident} = CASE {key_ident} {} ELSE {col_ident} END",
                cases.join(" ")
            ));
        }

        let mut in_phs = Vec::with_capacity(rows.len());
        for (key_val, _) in rows {
            in_phs.push(Self::ph(backend, idx));
            vals.push(key_val.clone());
            idx += 1;
        }
        let (extra_where, extra_vals) = self.build_where(backend, idx)?;
        vals.extend(extra_vals);

        let where_clause = if extra_where.is_empty() {
            format!(" WHERE {key_ident} IN ({})", in_phs.join(", "))
        } else {
            let trimmed = extra_where
                .trim_start()
                .strip_prefix("WHERE ")
                .unwrap_or(&extra_where);
            format!(
                " WHERE {key_ident} IN ({}) AND ({trimmed})",
                in_phs.join(", ")
            )
        };

        let sql = format!("UPDATE {table} SET {}{where_clause}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn upsert(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident_for_backend(col, backend)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }

        let sql = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                if conflict_cols.is_empty() {
                    return Err(SyathirError::Validation(
                        "Upsert requires at least 1 conflict column on Postgres/SQLite".into(),
                    ));
                }
                let mut ccols = Vec::with_capacity(conflict_cols.len());
                for c in conflict_cols {
                    ccols.push(validate_ident_for_backend(c, backend)?);
                }
                if update_cols.is_empty() {
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO NOTHING",
                        cols.join(", "),
                        phs.join(", "),
                        ccols.join(", ")
                    )
                } else {
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident_for_backend(u, backend)?;
                        sets.push(format!("{uc} = EXCLUDED.{uc}"));
                    }
                    let (conflict_where, _next_idx) = build_conflict_scope_where(
                        &table,
                        backend,
                        &self.locked_eq_scopes(),
                        fields.len() + 1,
                        &mut vals,
                    )?;
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}{conflict_where}",
                        cols.join(", "),
                        phs.join(", "),
                        ccols.join(", "),
                        sets.join(", ")
                    )
                }
            }
            DatabaseBackend::MySql => {
                if update_cols.is_empty() {
                    format!(
                        "INSERT IGNORE INTO {table} ({}) VALUES ({})",
                        cols.join(", "),
                        phs.join(", ")
                    )
                } else {
                    let locked_scopes = self.locked_eq_scopes();
                    let mut scope_guards = Vec::with_capacity(locked_scopes.len());
                    for (sc, _) in &locked_scopes {
                        let sc_ident = validate_ident_for_backend(sc, backend)?;
                        scope_guards.push(format!("{sc_ident} <=> VALUES({sc_ident})"));
                    }
                    let guard_expr = scope_guards.join(" AND ");
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident_for_backend(u, backend)?;
                        if guard_expr.is_empty() {
                            sets.push(format!("{uc} = VALUES({uc})"));
                        } else {
                            sets.push(format!("{uc} = IF({guard_expr}, VALUES({uc}), {uc})"));
                        }
                    }
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON DUPLICATE KEY UPDATE {}",
                        cols.join(", "),
                        phs.join(", "),
                        sets.join(", ")
                    )
                }
            }
        };

        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn insert(self, fields: &[(&str, Value)]) -> Result<u64> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Insert requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident_for_backend(col, backend)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            cols.join(", "),
            phs.join(", ")
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn insert_returning_id(self, fields: &[(&str, Value)], pk_col: &str) -> Result<i64> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Insert requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let pk = validate_ident_for_backend(pk_col, backend)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident_for_backend(col, backend)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }

        if backend == DatabaseBackend::Postgres {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({}) RETURNING {pk}",
                cols.join(", "),
                phs.join(", ")
            );
            let row = self
                .conn
                .query_one(Statement::from_sql_and_values(backend, sql, vals))
                .await?
                .ok_or_else(|| SyathirError::Database("INSERT RETURNING returned no row".into()))?;
            let trimmed_pk = pk_col.trim();
            let pk_alias = trimmed_pk.rsplit('.').next().unwrap_or(trimmed_pk);
            row.i64(pk_alias)
                .ok_or_else(|| SyathirError::Database(format!("Failed to decode returning `{pk}`")))
        } else {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                cols.join(", "),
                phs.join(", ")
            );
            let res = self
                .conn
                .execute(Statement::from_sql_and_values(backend, sql, vals))
                .await?;
            Ok(res.last_insert_id() as i64)
        }
    }

    pub async fn insert_returning_row(self, fields: &[(&str, Value)]) -> Result<QueryResult> {
        self.insert_returning_row_with_pk(fields, "id").await
    }

    /// Inserts a row and returns the inserted record, using `pk_col` to re-fetch
    /// on backends without `RETURNING *` (e.g. MySQL with a custom primary key column).
    pub async fn insert_returning_row_with_pk(
        self,
        fields: &[(&str, Value)],
        pk_col: &str,
    ) -> Result<QueryResult> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Insert requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let pk = validate_ident_for_backend(pk_col, backend)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident_for_backend(col, backend)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        if backend == DatabaseBackend::MySql {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                cols.join(", "),
                phs.join(", ")
            );
            let res = self
                .conn
                .execute(Statement::from_sql_and_values(backend, sql, vals.clone()))
                .await?;
            let last_id = res.last_insert_id();
            let locked_scopes = self.locked_eq_scopes();
            if last_id > 0 {
                let mut conds = vec![format!("{pk} = ?")];
                let mut fetch_vals = vec![(last_id as i64).into_param()];
                for (scope_col, expected) in &locked_scopes {
                    let s_ident = validate_ident_for_backend(scope_col, backend)?;
                    if expected.is_null() {
                        conds.push(format!("{s_ident} IS NULL"));
                    } else {
                        conds.push(format!("{s_ident} = ?"));
                        fetch_vals.push((*expected).clone());
                    }
                }
                let fetch_sql = format!(
                    "SELECT * FROM {table} WHERE {} LIMIT 1",
                    conds.join(" AND ")
                );
                if let Some(row) = self
                    .conn
                    .query_one(Statement::from_sql_and_values(
                        backend, fetch_sql, fetch_vals,
                    ))
                    .await?
                {
                    return Ok(row);
                }
            }
            // When last_insert_id() == 0 (e.g. non-autoincrement/UUID PK), only re-select
            // deterministically if the explicit PK column is supplied and non-null.
            if let Some((_, pk_val)) = fields.iter().find(|(col, val)| {
                let unqualified = col.rsplit('.').next().unwrap_or(col);
                unqualified.eq_ignore_ascii_case(pk_col) && !val.is_null()
            }) {
                let mut conds = vec![format!("{pk} = ?")];
                let mut fetch_vals = vec![pk_val.clone()];
                for (scope_col, expected) in &locked_scopes {
                    let s_ident = validate_ident_for_backend(scope_col, backend)?;
                    if expected.is_null() {
                        conds.push(format!("{s_ident} IS NULL"));
                    } else {
                        conds.push(format!("{s_ident} = ?"));
                        fetch_vals.push((*expected).clone());
                    }
                }
                let fetch_sql = format!(
                    "SELECT * FROM {table} WHERE {} LIMIT 1",
                    conds.join(" AND ")
                );
                return self
                    .conn
                    .query_one(Statement::from_sql_and_values(
                        backend, fetch_sql, fetch_vals,
                    ))
                    .await?
                    .ok_or_else(|| {
                        SyathirError::Database(
                            "MySQL insert could not re-select inserted row".into(),
                        )
                    });
            }
            return Err(SyathirError::Database(
                "MySQL insert returned last_insert_id=0 without an explicit primary key; cannot deterministically re-select inserted row".into(),
            ));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({}) RETURNING *",
            cols.join(", "),
            phs.join(", ")
        );
        self.conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?
            .ok_or_else(|| SyathirError::Database("INSERT RETURNING * returned no row".into()))
    }

    pub async fn upsert_returning_row(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<Option<QueryResult>> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 field".into(),
            ));
        }
        if conflict_cols.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 conflict column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident_for_backend(&self.table, backend)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident_for_backend(col, backend)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let mut ccols = Vec::with_capacity(conflict_cols.len());
        for c in conflict_cols {
            ccols.push(validate_ident_for_backend(c, backend)?);
        }
        if backend == DatabaseBackend::MySql {
            let locked_scopes = self.locked_eq_scopes();
            let res = if update_cols.is_empty() {
                let sql = format!(
                    "INSERT IGNORE INTO {table} ({}) VALUES ({})",
                    cols.join(", "),
                    phs.join(", ")
                );
                let res = self
                    .conn
                    .execute(Statement::from_sql_and_values(backend, sql, vals))
                    .await?;
                if res.rows_affected() == 0 {
                    return Ok(None);
                }
                res
            } else {
                let mut scope_guards = Vec::with_capacity(locked_scopes.len());
                for (sc, _) in &locked_scopes {
                    let sc_ident = validate_ident_for_backend(sc, backend)?;
                    scope_guards.push(format!("{sc_ident} <=> VALUES({sc_ident})"));
                }
                let guard_expr = scope_guards.join(" AND ");
                let mut sets = Vec::with_capacity(update_cols.len());
                for u in update_cols {
                    let uc = validate_ident_for_backend(u, backend)?;
                    if guard_expr.is_empty() {
                        sets.push(format!("{uc} = VALUES({uc})"));
                    } else {
                        sets.push(format!("{uc} = IF({guard_expr}, VALUES({uc}), {uc})"));
                    }
                }
                let sql = format!(
                    "INSERT INTO {table} ({}) VALUES ({}) ON DUPLICATE KEY UPDATE {}",
                    cols.join(", "),
                    phs.join(", "),
                    sets.join(", ")
                );
                self.conn
                    .execute(Statement::from_sql_and_values(backend, sql, vals))
                    .await?
            };

            let mut conds = Vec::new();
            let mut fetch_vals = Vec::new();
            let mut all_conflict_matched = !conflict_cols.is_empty();
            for c in conflict_cols {
                let c_ident = validate_ident_for_backend(c, backend)?;
                let c_unqualified = c.rsplit('.').next().unwrap_or(c);
                match fields.iter().find(|(col_name, _)| {
                    col_name
                        .rsplit('.')
                        .next()
                        .unwrap_or(col_name)
                        .eq_ignore_ascii_case(c_unqualified)
                }) {
                    Some((_, val)) if !val.is_null() => {
                        conds.push(format!("{c_ident} = ?"));
                        fetch_vals.push(val.clone());
                    }
                    _ => {
                        all_conflict_matched = false;
                        break;
                    }
                }
            }
            if all_conflict_matched {
                append_mysql_locked_scope_conds(
                    backend,
                    &locked_scopes,
                    &mut conds,
                    &mut fetch_vals,
                )?;
                let fetch_sql = format!(
                    "SELECT * FROM {table} WHERE {} LIMIT 1",
                    conds.join(" AND ")
                );
                if let Some(row) = self
                    .conn
                    .query_one(Statement::from_sql_and_values(
                        backend, fetch_sql, fetch_vals,
                    ))
                    .await?
                {
                    return Ok(Some(row));
                }
            }
            let last_id = res.last_insert_id();
            if last_id > 0 {
                let mut id_conds = vec!["id = ?".to_string()];
                let mut id_vals = vec![(last_id as i64).into_param()];
                append_mysql_locked_scope_conds(
                    backend,
                    &locked_scopes,
                    &mut id_conds,
                    &mut id_vals,
                )?;
                let fetch_sql = format!(
                    "SELECT * FROM {table} WHERE {} LIMIT 1",
                    id_conds.join(" AND ")
                );
                return self
                    .conn
                    .query_one(Statement::from_sql_and_values(backend, fetch_sql, id_vals))
                    .await;
            }
            return Ok(None);
        }
        let sql = if update_cols.is_empty() {
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO NOTHING RETURNING *",
                cols.join(", "),
                phs.join(", "),
                ccols.join(", ")
            )
        } else {
            let mut sets = Vec::with_capacity(update_cols.len());
            for u in update_cols {
                let uc = validate_ident_for_backend(u, backend)?;
                sets.push(format!("{uc} = EXCLUDED.{uc}"));
            }
            let (conflict_where, _next_idx) = build_conflict_scope_where(
                &table,
                backend,
                &self.locked_eq_scopes(),
                fields.len() + 1,
                &mut vals,
            )?;
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}{conflict_where} RETURNING *",
                cols.join(", "),
                phs.join(", "),
                ccols.join(", "),
                sets.join(", ")
            )
        };
        self.conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_and_mysql_scope_helpers_use_is_null_for_null_values() {
        let null_scope = Value::String(None);
        let tenant_scope = 7i64.into_param();
        let scopes = vec![("org_id", &null_scope), ("tenant_id", &tenant_scope)];

        let mut pg_vals = Vec::new();
        let (pg_where, next_idx) = build_conflict_scope_where(
            "\"docs\"",
            DatabaseBackend::Postgres,
            &scopes,
            3,
            &mut pg_vals,
        )
        .unwrap();
        assert_eq!(
            pg_where,
            " WHERE \"docs\".org_id IS NULL AND \"docs\".tenant_id = $3"
        );
        assert_eq!(next_idx, 4);
        assert_eq!(pg_vals, vec![tenant_scope.clone()]);

        let mut conds = Vec::new();
        let mut mysql_vals = Vec::new();
        append_mysql_locked_scope_conds(
            DatabaseBackend::MySql,
            &scopes,
            &mut conds,
            &mut mysql_vals,
        )
        .unwrap();
        assert_eq!(conds, vec!["org_id IS NULL", "tenant_id = ?"]);
        assert_eq!(mysql_vals, vec![tenant_scope]);
    }
}
