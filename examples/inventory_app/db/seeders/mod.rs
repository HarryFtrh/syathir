// Auto-maintained by Syathir CLI — registers all Rust seeders in `db/seeders/`.
pub mod database_seeder;

use syathir::prelude::*;

/// Returns the application's [`DatabaseSeeder`] registry.
pub fn seeder() -> DatabaseSeeder {
    let mut registry = DatabaseSeeder::new();
    registry.call::<database_seeder::AppDatabaseSeeder>();
    registry
}

/// Runs all registered application seeders against `db`.
pub async fn run(db: &DatabaseConnection) -> Result<()> {
    seeder().run(db).await
}
