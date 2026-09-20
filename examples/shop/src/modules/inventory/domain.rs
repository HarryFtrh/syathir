//! Domain model and persistence for warehouse inventory.

use sea_orm::{ConnectionTrait, DbErr, Statement};
use serde::{Deserialize, Serialize};
use syathir::core::{Result, SyathirError};
use syathir::orm::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockItem {
    pub id: i64,
    pub sku: String,
    pub quantity: i64,
}

pub async fn get_stock(db: &Db, sku: &str) -> Result<Option<StockItem>> {
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "SELECT id, sku, quantity FROM inventory WHERE sku = $1",
        [sku.into()],
    );
    let row = db.conn.query_one(stmt).await.map_err(|e: DbErr| SyathirError::Database(e.to_string()))?;
    let Some(r) = row else {
        return Ok(None);
    };
    Ok(Some(StockItem {
        id: r.try_get("", "id").map_err(|e| SyathirError::Database(e.to_string()))?,
        sku: r.try_get("", "sku").map_err(|e| SyathirError::Database(e.to_string()))?,
        quantity: r.try_get("", "quantity").map_err(|e| SyathirError::Database(e.to_string()))?,
    }))
}

pub async fn set_stock(db: &Db, sku: &str, quantity: i64) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "INSERT INTO inventory (sku, quantity, updated_at) VALUES ($1, $2, $3)
         ON CONFLICT(sku) DO UPDATE SET quantity = $2, updated_at = $3",
        [sku.into(), quantity.into(), now.into()],
    );
    db.conn.execute(stmt).await.map_err(|e: DbErr| SyathirError::Database(e.to_string()))?;
    Ok(())
}

pub async fn reserve(db: &Db, sku: &str, qty: i64) -> Result<()> {
    let item = get_stock(db, sku)
        .await?
        .ok_or_else(|| SyathirError::NotFound(format!("inventory for sku `{sku}`")))?;

    if item.quantity < qty {
        return Err(SyathirError::Conflict(format!(
            "insufficient stock for sku `{sku}` (available: {}, requested: {})",
            item.quantity, qty
        )));
    }

    let now = chrono::Utc::now().to_rfc3339();
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "UPDATE inventory SET quantity = quantity - $1, updated_at = $2 WHERE sku = $3 AND quantity >= $1",
        [qty.into(), now.into(), sku.into()],
    );
    let res = db.conn.execute(stmt).await.map_err(|e: DbErr| SyathirError::Database(e.to_string()))?;
    if res.rows_affected() == 0 {
        return Err(SyathirError::Conflict(format!(
            "failed to reserve stock for `{sku}` due to concurrent contention"
        )));
    }
    Ok(())
}

pub async fn release(db: &Db, sku: &str, qty: i64) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "UPDATE inventory SET quantity = quantity + $1, updated_at = $2 WHERE sku = $3",
        [qty.into(), now.into(), sku.into()],
    );
    db.conn.execute(stmt).await.map_err(|e: DbErr| SyathirError::Database(e.to_string()))?;
    Ok(())
}
