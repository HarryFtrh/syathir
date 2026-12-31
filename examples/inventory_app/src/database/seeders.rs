//! Auto-generated idempotent database seeder (`users` + resource permissions).

use syathir::prelude::*;

pub const DEFAULT_PERMISSIONS: &[&str] = &[
    "users:read",
    "users:create",
    "users:update",
    "users:delete",
    "inventory_items:read",
    "inventory_items:create",
    "inventory_items:update",
    "inventory_items:delete",
    "orders:read",
    "orders:create",
    "orders:update",
    "orders:delete",
];

/// Seeds the initial admin account (idempotent) without any raw SQL.
pub async fn seed_all(db: &Db) -> Result<()> {
    let existing = db
        .table("users")
        .where_eq("email", "admin@example.com")
        .count()
        .await?;
    if existing == 0 {
        let initial_pw =
            std::env::var("ADMIN_INITIAL_PASSWORD").unwrap_or_else(|_| "ChangeMe123!".to_string());
        let password_hash = hash_password_async(initial_pw).await?;
        let now = chrono::Utc::now().to_rfc3339();
        db.table("users")
            .insert(&[
                ("tenant_id", 1_i64.into_param()),
                ("email", "admin@example.com".to_string().into_param()),
                ("name", "System Admin".to_string().into_param()),
                ("password", password_hash.into_param()),
                ("role", "Admin".to_string().into_param()),
                ("is_active", true.into_param()),
                ("created_at", now.clone().into_param()),
                ("updated_at", now.into_param()),
            ])
            .await?;
    }
    Ok(())
}
