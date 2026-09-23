//! DatabaseSeeder coordinator and runner.

use crate::seeder::Seeder;
use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use syathir_core::Result;

/// Main Database Seeder registry and runner.
#[derive(Default)]
pub struct DatabaseSeeder {
    seeders: Vec<Box<dyn Seeder>>,
}

impl DatabaseSeeder {
    /// Create a new empty database seeder runner.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a seeder to the execution plan.
    pub fn call<S: Seeder + Default + 'static>(&mut self) -> &mut Self {
        self.seeders.push(Box::new(S::default()));
        self
    }

    /// Add an explicit seeder instance to the execution plan.
    pub fn register<S: Seeder>(&mut self, seeder: S) -> &mut Self {
        self.seeders.push(Box::new(seeder));
        self
    }

    /// Number of registered seeders.
    pub fn len(&self) -> usize {
        self.seeders.len()
    }

    /// Check if no seeders are registered.
    pub fn is_empty(&self) -> bool {
        self.seeders.is_empty()
    }

    /// Run all registered seeders sequentially.
    pub async fn run(&self, db: &DatabaseConnection) -> Result<()> {
        for seeder in &self.seeders {
            tracing::info!(seeder = seeder.seeder_name(), "Seeding database...");
            seeder.run(db).await?;
            tracing::info!(seeder = seeder.seeder_name(), "Seeded successfully.");
        }
        Ok(())
    }
}

#[async_trait]
impl Seeder for DatabaseSeeder {
    async fn run(&self, db: &DatabaseConnection) -> Result<()> {
        DatabaseSeeder::run(self, db).await
    }

    fn seeder_name(&self) -> &'static str {
        "DatabaseSeeder"
    }
}
