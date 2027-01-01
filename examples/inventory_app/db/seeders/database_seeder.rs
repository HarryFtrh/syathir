use async_trait::async_trait;
use syathir::prelude::*;

/// Root application database seeder (Laravel-style `DatabaseSeeder`).
///
/// Provision initial admin credentials securely via `syathir auth create-admin`,
/// and invoke domain sub-seeders here via `self.call_seeder::<YourSeeder>(db).await?`.
#[derive(Default)]
pub struct AppDatabaseSeeder;

#[async_trait]
impl Seeder for AppDatabaseSeeder {
    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {
        // Example:
        // self.call_seeder::<super::role_seeder::RoleSeeder>(_db).await?;
        Ok(())
    }

    fn seeder_name(&self) -> &'static str {
        "AppDatabaseSeeder"
    }
}
