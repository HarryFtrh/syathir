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

    /// Call a nested sub-seeder only once, checking against an executed seeders tracker.
    async fn call_seeder_once<S: Seeder + Default>(
        &self,
        db: &DatabaseConnection,
        executed: &std::sync::Arc<tokio::sync::Mutex<std::collections::HashSet<String>>>,
    ) -> Result<()>
    where
        Self: Sized,
    {
        let name = S::default().seeder_name().to_string();
        let mut set = executed.lock().await;
        if set.contains(&name) {
            tracing::debug!(seeder = %name, "Skipping already executed sub-seeder");
            return Ok(());
        }
        set.insert(name.clone());
        drop(set);

        let sub = S::default();
        tracing::info!(seeder = %name, "Calling nested sub-seeder (once)...");
        sub.run(db).await
    }
}
