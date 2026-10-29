//! Database Seeder contract.

use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use syathir_core::Result;

/// Contract for seeding initial or testing data into the database.
#[async_trait]
pub trait Seeder: Send + Sync + 'static {
    /// Execute database seeding logic.
    async fn run(&self, db: &DatabaseConnection) -> Result<()>;

    /// Human-readable name of the seeder.
    fn seeder_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    /// Call a nested sub-seeder, analog to Laravel's `$this->call(SubSeeder::class)`.
    async fn call_seeder<S: Seeder + Default>(&self, db: &DatabaseConnection) -> Result<()>
    where
        Self: Sized,
    {
        let sub = S::default();
        let name = sub.seeder_name();
        tracing::info!(seeder = %name, "Calling nested sub-seeder...");
        sub.run(db).await
    }
}
