use crate::driver::DatabaseConnection;
use crate::seeder::Seeder;
use async_trait::async_trait;
use syathir_core::Result;

/// `DatabaseSeeder` type for registry.
#[derive(Default)]
pub struct DatabaseSeeder {
    seeders: Vec<Box<dyn Seeder>>,
}

impl DatabaseSeeder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn call<S: Seeder + Default + 'static>(&mut self) -> &mut Self {
        self.seeders.push(Box::new(S::default()));
        self
    }

    pub fn register<S: Seeder>(&mut self, seeder: S) -> &mut Self {
        self.seeders.push(Box::new(seeder));
        self
    }

    pub fn len(&self) -> usize {
        self.seeders.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seeders.is_empty()
    }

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
}

#[async_trait]
impl Seeder for DatabaseSeeder {
    async fn run(&self, db: &DatabaseConnection) -> Result<()> {
        Self::run(self, db).await
    }

    fn seeder_name(&self) -> &'static str {
        "DatabaseSeeder"
    }
}
