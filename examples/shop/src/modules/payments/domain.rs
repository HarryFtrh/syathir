//! Payments domain — `pub(crate)` persistence.

use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, Value};
use serde::{Deserialize, Serialize};
use syathir::core::{Result, SyathirError};
use syathir::orm::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Payment {
    pub id: i64,
    pub order_id: i64,
    pub user_id: i64,
    pub amount_cents: i64,
    pub status: String,
    pub created_at: String,
}

pub(crate) async fn insert(
    db: &Db,
    order_id: i64,
    user_id: i64,
    amount_cents: i64,
) -> Result<Payment> {
    let created_at = Utc::now().to_rfc3339();
    let backend = db.conn.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => {
            "INSERT INTO payments (order_id, user_id, amount_cents, status, created_at) VALUES ($1, $2, $3, $4, $5) RETURNING id"
        }
        _ => {
            "INSERT INTO payments (order_id, user_id, amount_cents, status, created_at) VALUES (?, ?, ?, ?, ?)"
        }
    };
    let stmt = Statement::from_sql_and_values(
        backend,
        sql,
        [
            Value::from(order_id),
            Value::from(user_id),
            Value::from(amount_cents),
            Value::from("captured".to_string()),
            Value::from(created_at.clone()),
        ],
    );
    let id = if backend == DatabaseBackend::Postgres {
        let row = db
            .conn
            .query_one(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?
            .ok_or_else(|| SyathirError::Database("Insert payment failed".into()))?;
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
    Ok(Payment {
        id,
        order_id,
        user_id,
        amount_cents,
        status: "captured".into(),
        created_at,
    })
}

