use async_trait::async_trait;
use sea_orm::{Database, DatabaseConnection};
use syathir_core::Result;
use syathir_orm::seeder::{DatabaseSeeder, Seeder};

#[derive(Default)]
struct RoleSeeder;

#[async_trait]
impl Seeder for RoleSeeder {
    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {
        // Mock seeding roles
        Ok(())
    }

    fn seeder_name(&self) -> &'static str {
        "RoleSeeder"
    }
}

#[derive(Default)]
struct AdminUserSeeder;

#[async_trait]
impl Seeder for AdminUserSeeder {
    async fn run(&self, _db: &DatabaseConnection) -> Result<()> {
        // Mock seeding admin
        Ok(())
    }

    fn seeder_name(&self) -> &'static str {
        "AdminUserSeeder"
    }
}

#[tokio::test]
async fn test_database_seeder_registry() {
    let mut db_seeder = DatabaseSeeder::new();
    db_seeder.call::<RoleSeeder>();
    db_seeder.call::<AdminUserSeeder>();

    assert_eq!(db_seeder.len(), 2);
    assert!(!db_seeder.is_empty());

    // Connect to in-memory sqlite
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let result = db_seeder.run(&db).await;
    assert!(result.is_ok());
}

#[derive(Default)]
struct RootSeeder;

#[async_trait]
impl Seeder for RootSeeder {
    async fn run(&self, db: &DatabaseConnection) -> Result<()> {
        self.call_seeder::<RoleSeeder>(db).await?;
        self.call_seeder::<AdminUserSeeder>(db).await?;
        Ok(())
    }
}

#[tokio::test]
async fn test_nested_seeder_call() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let root = RootSeeder;
    let res = root.run(&db).await;
    assert!(res.is_ok());
}
