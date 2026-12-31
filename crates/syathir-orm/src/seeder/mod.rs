pub mod factory;
pub mod faker;
pub mod fixtures;
pub mod registry;

pub use factory::{Factory, FactoryInsert};
pub use faker::Faker;
pub use fixtures::{FixtureLoader, FixtureReport, FixtureTable};
pub use registry::DatabaseSeeder;

use crate::driver::DatabaseConnection;
use async_trait::async_trait;
use syathir_core::Result;

/// Trait defining `Seeder` behavior for seeder.
#[async_trait]
pub trait Seeder: Send + Sync + 'static {
    async fn run(&self, db: &DatabaseConnection) -> Result<()>;

    fn seeder_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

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
