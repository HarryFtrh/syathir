//! Payments domain — `pub(crate)` persistence.

use chrono::Utc;
use sea_orm::{ConnectionTrait, Statement, Value};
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
    let stmt = Statement::from_sql_and_values(
        backend,
        "INSERT INTO payments (order_id, user_id, amount_cents, status, created_at) VALUES (?, ?, ?, ?, ?)",
        [
            Value::from(order_id),
            Value::from(user_id),
            Value::from(amount_cents),
            Value::from("captured".to_string()),
            Value::from(created_at.clone()),
        ],
    );
    let res = db
        .conn
        .execute(stmt)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(Payment {
        id: res.last_insert_id() as i64,
        order_id,
        user_id,
        amount_cents,
        status: "captured".into(),
        created_at,
    })
}
