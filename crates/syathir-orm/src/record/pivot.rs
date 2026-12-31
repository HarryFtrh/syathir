use std::collections::HashSet;
use std::hash::Hash;

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement, TransactionTrait, Value,
};
use crate::record::FromRowValue;
use crate::sql::IntoParam;
use crate::validate_sql_ident;
use syathir_core::{Result, SyathirError};

/// Result of a `Pivot::sync` or `Pivot::toggle` operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub attached: usize,
    pub detached: usize,
}

/// Many-to-Many pivot table write helper (`attach`, `attach_with`, `detach`, `detach_all`, `sync`,
/// `toggle`, `related_ids`) across PostgreSQL, MySQL, and SQLite.
///
/// ```ignore
/// let pivot = Pivot::new("user_roles", "user_id", "role_id");
/// pivot.attach(&db.conn, user_id, &[1_i64, 2]).await?;
/// let report = pivot.sync(&db.conn, user_id, &[2_i64, 3]).await?;
/// ```
#[derive(Debug, Clone)]
pub struct Pivot {
    table: String,
    owner_col: String,
    related_col: String,
}

impl Pivot {
    pub fn new(
        table: impl Into<String>,
        owner_col: impl Into<String>,
        related_col: impl Into<String>,
    ) -> Self {
        Self {
            table: table.into(),
            owner_col: owner_col.into(),
            related_col: related_col.into(),
        }
    }

    fn validated_idents(&self) -> Result<(&str, &str, &str)> {
        Ok((
            validate_sql_ident(&self.table)?,
            validate_sql_ident(&self.owner_col)?,
            validate_sql_ident(&self.related_col)?,
        ))
    }

    fn placeholder(backend: DatabaseBackend, idx: usize) -> String {
        if backend == DatabaseBackend::Postgres {
            format!("${idx}")
        } else {
            "?".to_string()
        }
    }

    /// Fetch all related IDs currently attached to `owner_id`.
    pub async fn related_ids<O, R>(&self, conn: &DatabaseConnection, owner_id: O) -> Result<Vec<R>>
    where
        O: IntoParam,
        R: FromRowValue,
    {
        let (table, owner_col, related_col) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let p1 = Self::placeholder(backend, 1);
        let sql = format!("SELECT {related_col} FROM {table} WHERE {owner_col} = {p1}");
        let rows = conn
            .query_all(Statement::from_sql_and_values(
                backend,
                &sql,
                [owner_id.into_param()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot related_ids failed: {e}")))?;

        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(R::from_row_col(row, related_col)?);
        }
        Ok(out)
    }

    /// Idempotently attach one or more `related_ids` to `owner_id` (ignores duplicates).
    /// Returns the number of newly inserted rows.
    pub async fn attach<O, R>(
        &self,
        conn: &DatabaseConnection,
        owner_id: O,
        related_ids: &[R],
    ) -> Result<usize>
    where
        O: IntoParam + Clone,
        R: IntoParam + Clone,
    {
        if related_ids.is_empty() {
            return Ok(0);
        }
        let (table, owner_col, related_col) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let mut inserted = 0usize;
        for chunk in related_ids.chunks(250) {
            let mut tuples = Vec::with_capacity(chunk.len());
            let mut vals = Vec::with_capacity(chunk.len() * 2);
            for (idx, rel) in chunk.iter().enumerate() {
                let p1 = Self::placeholder(backend, idx * 2 + 1);
                let p2 = Self::placeholder(backend, idx * 2 + 2);
                tuples.push(format!("({p1}, {p2})"));
                vals.push(owner_id.clone().into_param());
                vals.push(rel.clone().into_param());
            }
            let values_sql = tuples.join(", ");
            let sql = match backend {
                DatabaseBackend::Postgres | DatabaseBackend::Sqlite => format!(
                    "INSERT INTO {table} ({owner_col}, {related_col}) VALUES {values_sql} ON CONFLICT DO NOTHING"
                ),
                DatabaseBackend::MySql => format!(
                    "INSERT IGNORE INTO {table} ({owner_col}, {related_col}) VALUES {values_sql}"
                ),
            };
            let res = conn
                .execute(Statement::from_sql_and_values(backend, &sql, vals))
                .await
                .map_err(|e| SyathirError::Database(format!("Pivot attach failed: {e}")))?;
            inserted += res.rows_affected() as usize;
        }
        Ok(inserted)
    }

    /// Attach a single `related_id` to `owner_id` along with extra pivot columns (e.g. `role`, `sort_order`).
    pub async fn attach_with<O, R>(
        &self,
        conn: &DatabaseConnection,
        owner_id: O,
        related_id: R,
        extra: &[(&str, Value)],
    ) -> Result<bool>
    where
        O: IntoParam,
        R: IntoParam,
    {
        let (table, owner_col, related_col) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let mut cols = vec![owner_col, related_col];
        let mut vals = vec![owner_id.into_param(), related_id.into_param()];
        for (col, val) in extra {
            cols.push(validate_sql_ident(col)?);
            vals.push(val.clone());
        }
        let placeholders: Vec<String> = (1..=cols.len())
            .map(|i| Self::placeholder(backend, i))
            .collect();
        let col_list = cols.join(", ");
        let ph_list = placeholders.join(", ");
        let sql = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                format!(
                    "INSERT INTO {table} ({col_list}) VALUES ({ph_list}) ON CONFLICT DO NOTHING"
                )
            }
            DatabaseBackend::MySql => {
                format!("INSERT IGNORE INTO {table} ({col_list}) VALUES ({ph_list})")
            }
        };
        let res = conn
            .execute(Statement::from_sql_and_values(backend, &sql, vals))
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot attach_with failed: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    /// Detach specific `related_ids` from `owner_id`. Returns rows removed.
    pub async fn detach<O, R>(
        &self,
        conn: &DatabaseConnection,
        owner_id: O,
        related_ids: &[R],
    ) -> Result<usize>
    where
        O: IntoParam + Clone,
        R: IntoParam + Clone,
    {
        if related_ids.is_empty() {
            return Ok(0);
        }
        let (table, owner_col, related_col) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let p1 = Self::placeholder(backend, 1);
        let mut deleted = 0usize;
        for chunk in related_ids.chunks(500) {
            let placeholders: Vec<String> = (0..chunk.len())
                .map(|i| Self::placeholder(backend, i + 2))
                .collect();
            let in_list = placeholders.join(", ");
            let sql = format!(
                "DELETE FROM {table} WHERE {owner_col} = {p1} AND {related_col} IN ({in_list})"
            );
            let mut vals = Vec::with_capacity(chunk.len() + 1);
            vals.push(owner_id.clone().into_param());
            for rel in chunk {
                vals.push(rel.clone().into_param());
            }
            let res = conn
                .execute(Statement::from_sql_and_values(backend, &sql, vals))
                .await
                .map_err(|e| SyathirError::Database(format!("Pivot detach failed: {e}")))?;
            deleted += res.rows_affected() as usize;
        }
        Ok(deleted)
    }

    /// Detach ALL related rows for `owner_id`. Returns rows removed.
    pub async fn detach_all<O>(&self, conn: &DatabaseConnection, owner_id: O) -> Result<usize>
    where
        O: IntoParam,
    {
        let (table, owner_col, _) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let p1 = Self::placeholder(backend, 1);
        let sql = format!("DELETE FROM {table} WHERE {owner_col} = {p1}");
        let res = conn
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [owner_id.into_param()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot detach_all failed: {e}")))?;
        Ok(res.rows_affected() as usize)
    }

    /// Transactionally synchronize `owner_id`'s pivot rows to match `desired_ids` exactly
    /// (detaching removed IDs and attaching new IDs).
    pub async fn sync<O, R>(
        &self,
        conn: &DatabaseConnection,
        owner_id: O,
        desired_ids: &[R],
    ) -> Result<SyncReport>
    where
        O: IntoParam + Clone,
        R: IntoParam + FromRowValue + Eq + Hash + Clone,
    {
        let (table, owner_col, related_col) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let txn = conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot sync tx begin failed: {e}")))?;

        let p1 = Self::placeholder(backend, 1);
        let lock_suffix = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => " FOR UPDATE",
            DatabaseBackend::Sqlite => "",
        };
        let sel_sql =
            format!("SELECT {related_col} FROM {table} WHERE {owner_col} = {p1}{lock_suffix}");
        let rows = txn
            .query_all(Statement::from_sql_and_values(
                backend,
                &sel_sql,
                [owner_id.clone().into_param()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot sync read failed: {e}")))?;

        let mut existing = HashSet::with_capacity(rows.len());
        for row in &rows {
            existing.insert(R::from_row_col(row, related_col)?);
        }
        let desired: HashSet<R> = desired_ids.iter().cloned().collect();

        let to_detach: Vec<R> = existing.difference(&desired).cloned().collect();
        let mut detached = 0usize;
        for chunk in to_detach.chunks(500) {
            let placeholders: Vec<String> = (0..chunk.len())
                .map(|i| Self::placeholder(backend, i + 2))
                .collect();
            let in_list = placeholders.join(", ");
            let del_sql = format!(
                "DELETE FROM {table} WHERE {owner_col} = {p1} AND {related_col} IN ({in_list})"
            );
            let mut vals = Vec::with_capacity(chunk.len() + 1);
            vals.push(owner_id.clone().into_param());
            for rem in chunk {
                vals.push(rem.clone().into_param());
            }
            let res = txn
                .execute(Statement::from_sql_and_values(backend, &del_sql, vals))
                .await
                .map_err(|e| SyathirError::Database(format!("Pivot sync detach failed: {e}")))?;
            detached += res.rows_affected() as usize;
        }

        let to_attach: Vec<R> = desired.difference(&existing).cloned().collect();
        let mut attached = 0usize;
        for chunk in to_attach.chunks(250) {
            let mut tuples = Vec::with_capacity(chunk.len());
            let mut vals = Vec::with_capacity(chunk.len() * 2);
            for (idx, add) in chunk.iter().enumerate() {
                let pa = Self::placeholder(backend, idx * 2 + 1);
                let pb = Self::placeholder(backend, idx * 2 + 2);
                tuples.push(format!("({pa}, {pb})"));
                vals.push(owner_id.clone().into_param());
                vals.push(add.clone().into_param());
            }
            let values_sql = tuples.join(", ");
            let ins_sql = match backend {
                DatabaseBackend::Postgres | DatabaseBackend::Sqlite => format!(
                    "INSERT INTO {table} ({owner_col}, {related_col}) VALUES {values_sql} ON CONFLICT DO NOTHING"
                ),
                DatabaseBackend::MySql => format!(
                    "INSERT IGNORE INTO {table} ({owner_col}, {related_col}) VALUES {values_sql}"
                ),
            };
            let res = txn
                .execute(Statement::from_sql_and_values(backend, &ins_sql, vals))
                .await
                .map_err(|e| SyathirError::Database(format!("Pivot sync attach failed: {e}")))?;
            attached += res.rows_affected() as usize;
        }

        txn.commit()
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot sync commit failed: {e}")))?;
        Ok(SyncReport { attached, detached })
    }

    /// Transactionally toggle each ID in `ids`: detach if currently attached, attach if not.
    pub async fn toggle<O, R>(
        &self,
        conn: &DatabaseConnection,
        owner_id: O,
        ids: &[R],
    ) -> Result<SyncReport>
    where
        O: IntoParam + Clone,
        R: IntoParam + FromRowValue + Eq + Hash + Clone,
    {
        if ids.is_empty() {
            return Ok(SyncReport::default());
        }
        let (table, owner_col, related_col) = self.validated_idents()?;
        let backend = conn.get_database_backend();
        let txn = conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot toggle tx begin failed: {e}")))?;

        let p1 = Self::placeholder(backend, 1);
        let lock_suffix = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => " FOR UPDATE",
            DatabaseBackend::Sqlite => "",
        };
        let sel_sql =
            format!("SELECT {related_col} FROM {table} WHERE {owner_col} = {p1}{lock_suffix}");
        let rows = txn
            .query_all(Statement::from_sql_and_values(
                backend,
                &sel_sql,
                [owner_id.clone().into_param()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot toggle read failed: {e}")))?;

        let mut current = HashSet::with_capacity(rows.len());
        for row in &rows {
            current.insert(R::from_row_col(row, related_col)?);
        }

        let mut to_detach = Vec::new();
        let mut to_attach = Vec::new();
        let mut seen = HashSet::with_capacity(ids.len());
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if current.contains(id) {
                to_detach.push(id.clone());
            } else {
                to_attach.push(id.clone());
            }
        }

        let mut detached = 0usize;
        for chunk in to_detach.chunks(500) {
            let placeholders: Vec<String> = (0..chunk.len())
                .map(|i| Self::placeholder(backend, i + 2))
                .collect();
            let in_list = placeholders.join(", ");
            let del_sql = format!(
                "DELETE FROM {table} WHERE {owner_col} = {p1} AND {related_col} IN ({in_list})"
            );
            let mut vals = Vec::with_capacity(chunk.len() + 1);
            vals.push(owner_id.clone().into_param());
            for id in chunk {
                vals.push(id.clone().into_param());
            }
            let res = txn
                .execute(Statement::from_sql_and_values(backend, &del_sql, vals))
                .await
                .map_err(|e| SyathirError::Database(format!("Pivot toggle detach failed: {e}")))?;
            detached += res.rows_affected() as usize;
        }

        let mut attached = 0usize;
        for chunk in to_attach.chunks(250) {
            let mut tuples = Vec::with_capacity(chunk.len());
            let mut vals = Vec::with_capacity(chunk.len() * 2);
            for (idx, id) in chunk.iter().enumerate() {
                let pa = Self::placeholder(backend, idx * 2 + 1);
                let pb = Self::placeholder(backend, idx * 2 + 2);
                tuples.push(format!("({pa}, {pb})"));
                vals.push(owner_id.clone().into_param());
                vals.push(id.clone().into_param());
            }
            let values_sql = tuples.join(", ");
            let ins_sql = match backend {
                DatabaseBackend::Postgres | DatabaseBackend::Sqlite => format!(
                    "INSERT INTO {table} ({owner_col}, {related_col}) VALUES {values_sql} ON CONFLICT DO NOTHING"
                ),
                DatabaseBackend::MySql => format!(
                    "INSERT IGNORE INTO {table} ({owner_col}, {related_col}) VALUES {values_sql}"
                ),
            };
            let res = txn
                .execute(Statement::from_sql_and_values(backend, &ins_sql, vals))
                .await
                .map_err(|e| SyathirError::Database(format!("Pivot toggle attach failed: {e}")))?;
            attached += res.rows_affected() as usize;
        }
        txn.commit()
            .await
            .map_err(|e| SyathirError::Database(format!("Pivot toggle commit failed: {e}")))?;
        Ok(SyncReport { attached, detached })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_pivot_attach_sync_toggle_detach_and_extra_columns() {
        let db = crate::Db::memory().await.unwrap();
        db.conn
            .execute(Statement::from_string(
                DatabaseBackend::Sqlite,
                "CREATE TABLE user_roles (
                    user_id INTEGER NOT NULL,
                    role_id INTEGER NOT NULL,
                    granted_by TEXT,
                    PRIMARY KEY (user_id, role_id)
                )",
            ))
            .await
            .unwrap();

        let pivot = Pivot::new("user_roles", "user_id", "role_id");

        assert_eq!(
            pivot.attach(&db.conn, 10_i64, &[1_i64, 2]).await.unwrap(),
            2
        );
        // Idempotent duplicate attach
        assert_eq!(
            pivot.attach(&db.conn, 10_i64, &[2_i64, 3]).await.unwrap(),
            1
        );

        let mut ids: Vec<i64> = pivot.related_ids(&db.conn, 10_i64).await.unwrap();
        ids.sort();
        assert_eq!(ids, vec![1, 2, 3]);

        // Sync to [2, 4] -> detach 1,3; attach 4
        let rep = pivot.sync(&db.conn, 10_i64, &[2_i64, 4]).await.unwrap();
        assert_eq!(
            rep,
            SyncReport {
                attached: 1,
                detached: 2
            }
        );

        // Toggle [2, 5] -> detach 2, attach 5
        let tog = pivot.toggle(&db.conn, 10_i64, &[2_i64, 5]).await.unwrap();
        assert_eq!(
            tog,
            SyncReport {
                attached: 1,
                detached: 1
            }
        );

        let mut ids: Vec<i64> = pivot.related_ids(&db.conn, 10_i64).await.unwrap();
        ids.sort();
        assert_eq!(ids, vec![4, 5]);

        // Attach with extra pivot column
        assert!(pivot
            .attach_with(
                &db.conn,
                10_i64,
                6_i64,
                &[("granted_by", Value::from("admin"))]
            )
            .await
            .unwrap());

        assert_eq!(pivot.detach(&db.conn, 10_i64, &[4_i64]).await.unwrap(), 1);
        assert_eq!(pivot.detach_all(&db.conn, 10_i64).await.unwrap(), 2);
        assert!(pivot
            .related_ids::<_, i64>(&db.conn, 10_i64)
            .await
            .unwrap()
            .is_empty());
    }
}
