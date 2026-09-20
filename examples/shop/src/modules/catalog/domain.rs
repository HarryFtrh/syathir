//! Domain model and persistence for catalog products.

use sea_orm::{ConnectionTrait, DbErr, Statement};
use serde::{Deserialize, Serialize};
use syathir::core::Result;
use syathir::orm::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub name: String,
    pub price_cents: i64,
    pub description: String,
}

pub async fn find_by_sku(db: &Db, sku: &str) -> Result<Option<Product>> {
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "SELECT id, sku, name, price_cents, description FROM products WHERE sku = $1",
        [sku.into()],
    );
    let row = db.conn.query_one(stmt).await.map_err(|e: DbErr| syathir::core::SyathirError::Database(e.to_string()))?;
    let Some(r) = row else {
        return Ok(None);
    };
    Ok(Some(Product {
        id: r.try_get("", "id").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
        sku: r.try_get("", "sku").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
        name: r.try_get("", "name").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
        price_cents: r.try_get("", "price_cents").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
        description: r.try_get("", "description").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
    }))
}

pub async fn list_all(db: &Db) -> Result<Vec<Product>> {
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "SELECT id, sku, name, price_cents, description FROM products ORDER BY id ASC",
        [],
    );
    let rows = db.conn.query_all(stmt).await.map_err(|e: DbErr| syathir::core::SyathirError::Database(e.to_string()))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(Product {
            id: r.try_get("", "id").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
            sku: r.try_get("", "sku").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
            name: r.try_get("", "name").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
            price_cents: r.try_get("", "price_cents").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
            description: r.try_get("", "description").map_err(|e| syathir::core::SyathirError::Database(e.to_string()))?,
        });
    }
    Ok(out)
}

pub async fn insert_product(db: &Db, sku: &str, name: &str, price_cents: i64, description: &str) -> Result<Product> {
    let now = chrono::Utc::now().to_rfc3339();
    let stmt = Statement::from_sql_and_values(
        db.conn.get_database_backend(),
        "INSERT INTO products (sku, name, price_cents, description, created_at) VALUES ($1, $2, $3, $4, $5)",
        [sku.into(), name.into(), price_cents.into(), description.into(), now.into()],
    );
    let res = db.conn.execute(stmt).await.map_err(|e: DbErr| syathir::core::SyathirError::Database(e.to_string()))?;
    let id = res.last_insert_id() as i64;
    Ok(Product {
        id,
        sku: sku.to_string(),
        name: name.to_string(),
        price_cents,
        description: description.to_string(),
    })
}
