//! DatabaseSeeder coordinator and runner.

use crate::seeder::Seeder;
use async_trait::async_trait;
use sea_orm::DatabaseConnection;
use syathir_core::Result;

/// Main Database Seeder registry and runner.
#[derive(Default)]
pub struct DatabaseSeeder {
    seeders: Vec<Box<dyn Seeder>>,
    called_once_names: Vec<String>,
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

    /// Add a seeder to the execution plan only if it has not already been added via `call_once`.
    pub fn call_once<S: Seeder + Default + 'static>(&mut self) -> &mut Self {
        let name = S::default().seeder_name().to_string();
        if !self.called_once_names.contains(&name) {
            self.called_once_names.push(name);
            self.seeders.push(Box::new(S::default()));
        }
        self
    }

    /// Add an explicit seeder instance to the execution plan.
    pub fn register<S: Seeder>(&mut self, seeder: S) -> &mut Self {
        self.seeders.push(Box::new(seeder));
        self
    }

    /// List of registered seeder names in order of execution.
    pub fn seeder_names(&self) -> Vec<&'static str> {
        self.seeders.iter().map(|s| s.seeder_name()).collect()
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
        tracing::info!(count = self.seeders.len(), "Starting database seeders...");
        for seeder in &self.seeders {
            let name = seeder.seeder_name();
            tracing::info!(seeder = %name, "Running seeder...");
            if let Err(e) = seeder.run(db).await {
                tracing::error!(seeder = %name, error = %e, "Seeder execution failed");
                return Err(e);
            }
            tracing::info!(seeder = %name, "Seeder completed successfully.");
        }
        tracing::info!("All database seeders completed successfully.");
        Ok(())
    }

    /// Run registered seeders while reporting progress after each seeder completes.
    pub async fn run_with_progress<F>(&self, db: &DatabaseConnection, mut on_progress: F) -> Result<()>
    where
        F: FnMut(&'static str, usize, usize) + Send,
    {
        let total = self.seeders.len();
        tracing::info!(count = total, "Starting database seeders with progress reporting...");
        for (i, seeder) in self.seeders.iter().enumerate() {
            let name = seeder.seeder_name();
            tracing::info!(seeder = %name, index = i + 1, total = total, "Running seeder...");
            if let Err(e) = seeder.run(db).await {
                tracing::error!(seeder = %name, error = %e, "Seeder execution failed");
                return Err(e);
            }
            on_progress(name, i + 1, total);
        }
        tracing::info!("All database seeders completed successfully.");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct DummySeeder;

    #[async_trait]
    impl Seeder for DummySeeder {
        async fn run(&self, _db: &DatabaseConnection) -> Result<()> {
            Ok(())
        }
        fn seeder_name(&self) -> &'static str {
            "DummySeeder"
        }
    }

    #[derive(Default)]
    struct AnotherSeeder;

    #[async_trait]
    impl Seeder for AnotherSeeder {
        async fn run(&self, _db: &DatabaseConnection) -> Result<()> {
            Ok(())
        }
        fn seeder_name(&self) -> &'static str {
            "AnotherSeeder"
        }
    }

    #[test]
    fn test_call_once_deduplication() {
        let mut seeder = DatabaseSeeder::new();
        seeder.call_once::<DummySeeder>();
        seeder.call_once::<AnotherSeeder>();
        seeder.call_once::<DummySeeder>(); // duplicate, should be skipped

        assert_eq!(seeder.len(), 2);
        assert_eq!(seeder.seeder_names(), vec!["DummySeeder", "AnotherSeeder"]);
    }
}
