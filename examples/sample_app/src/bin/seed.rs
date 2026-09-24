use syathir::orm::Db;
use syathir::prelude::*;
use syathir::seeder::DatabaseSeeder;

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    if let Some(ref url) = config.database.url {
        let db = Db::connect(url).await?;
        let seeder = DatabaseSeeder::new();
        // Register application seeders:
        // seeder.call::<UsersTableSeeder>();
        seeder.run(&db.conn).await?;
        println!("Database seeding completed successfully.");
    } else {
        println!("No DATABASE_URL configured in environment. Skipping database seeding.");
    }
    Ok(())
}
