//! Orders domain — `pub(crate)` persistence.

use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, Value};
use serde::{Deserialize, Serialize};
use syathir::core::{Result, SyathirError};
use syathir::orm::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    pub id: i64,
    pub user_id: i64,
    pub sku: String,
    pub amount_cents: i64,
    pub status: String,
    pub created_at: String,
}

pub(crate) async fn insert(
    db: &Db,
    user_id: i64,
    sku: &str,
    amount_cents: i64,
) -> Result<Order> {
    let created_at = Utc::now().to_rfc3339();
    let backend = db.conn.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => {
            "INSERT INTO orders (user_id, sku, amount_cents, status, created_at) VALUES ($1, $2, $3, $4, $5) RETURNING id"
        }
        _ => {
            "INSERT INTO orders (user_id, sku, amount_cents, status, created_at) VALUES (?, ?, ?, ?, ?)"
        }
    };
    let stmt = Statement::from_sql_and_values(
        backend,
        sql,
        [
            Value::from(user_id),
            Value::from(sku.to_string()),
            Value::from(amount_cents),
            Value::from("pending".to_string()),
            Value::from(created_at.clone()),
        ],
    );
    let id = if backend == DatabaseBackend::Postgres {
        let row = db
            .conn
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?
            .ok_or_else(|| SyathirError::Database("Insert failed".into()))?;
        row.try_get::<i64>("", "id")
            .map_err(|e| SyathirError::Database(e.to_string()))?
    } else {
        let res = db
            .conn
            .execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        res.last_insert_id() as i64
    };
    Ok(Order {
        id,
        user_id,
        sku: sku.to_string(),
        amount_cents,
        status: "pending".into(),
        created_at,
    })
}

pub(crate) async fn find(db: &Db, id: i64) -> Result<Option<Order>> {
    let backend = db.conn.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => {
            "SELECT id, user_id, sku, amount_cents, status, created_at FROM orders WHERE id = $1"
        }
        _ => {
            "SELECT id, user_id, sku, amount_cents, status, created_at FROM orders WHERE id = ?"
        }
    };
    let stmt = Statement::from_sql_and_values(backend, sql, [Value::from(id)]);
    let row = db
        .conn
        .query_one(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    row.map(|r| row_to_order(backend, &r)).transpose()
}

pub(crate) async fn list_for_user(db: &Db, user_id: i64) -> Result<Vec<Order>> {
    let backend = db.conn.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => {
            "SELECT id, user_id, sku, amount_cents, status, created_at FROM orders WHERE user_id = $1 ORDER BY id DESC"
        }
        _ => {
            "SELECT id, user_id, sku, amount_cents, status, created_at FROM orders WHERE user_id = ? ORDER BY id DESC"
        }
    };
    let stmt = Statement::from_sql_and_values(backend, sql, [Value::from(user_id)]);
    let rows = db
        .conn
        .query_all(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    rows.iter()
        .map(|r| row_to_order(backend, r))
        .collect()
}

pub(crate) async fn mark_paid(db: &Db, id: i64) -> Result<()> {
    let backend = db.conn.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => "UPDATE orders SET status = $1 WHERE id = $2",
        _ => "UPDATE orders SET status = ? WHERE id = ?",
    };
    let stmt = Statement::from_sql_and_values(
        backend,
        sql,
        [Value::from("paid".to_string()), Value::from(id)],
    );
    db.conn
        .execute(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(())
}

fn row_to_order(
    _backend: DatabaseBackend,
    row: &sea_orm::QueryResult,
) -> Result<Order> {
    Ok(Order {
        id: row
            .try_get("", "id")
            .map_err(|e| SyathirError::Database(e.to_string()))?,
        user_id: row
            .try_get("", "user_id")
            .map_err(|e| SyathirError::Database(e.to_string()))?,
        sku: row
            .try_get("", "sku")
            .map_err(|e| SyathirError::Database(e.to_string()))?,
        amount_cents: row
            .try_get("", "amount_cents")
            .map_err(|e| SyathirError::Database(e.to_string()))?,
        status: row
            .try_get("", "status")
            .map_err(|e| SyathirError::Database(e.to_string()))?,
        created_at: row
            .try_get("", "created_at")
            .map_err(|e| SyathirError::Database(e.to_string()))?,
    })
}
