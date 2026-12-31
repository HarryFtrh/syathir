//! Auto-generated Laravel-style Rust migration for `users`.

use async_trait::async_trait;
use syathir::orm::{Migration, Schema};
use syathir::prelude::*;

pub struct CreateUsersTable;

#[async_trait]
impl Migration for CreateUsersTable {
    fn name(&self) -> &'static str {
        "001_create_users_table"
    }

    async fn up(&self, db: &Db) -> Result<()> {
        Schema::create("users", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.string("email").unique();
            t.string_len("name", 100);
            t.string("password");
            t.string_len("role", 64).default_str("User");
            t.boolean("is_active").default("true");
            t.timestamps();
            t.soft_deletes();
        })
        .run(db)
        .await
    }

    async fn down(&self, db: &Db) -> Result<()> {
        Schema::drop_if_exists("users").run(db).await
    }
}
