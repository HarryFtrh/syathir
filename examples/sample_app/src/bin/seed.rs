use syathir::orm::Db;
use syathir::prelude::*;
use syathir::seeder::DatabaseSeeder;

#[syathir::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    if let Some(ref url) = config.database.url {
        let db = Db::connect(url).await?;
        db.exec(
            "CREATE TABLE IF NOT EXISTS products (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                price BIGINT NOT NULL,
                stock BIGINT NOT NULL
            )",
            (),
        )
        .await?;

        let mut seeder = DatabaseSeeder::new();
        seeder.call::<sample_app::modules::catalog::seeder::ProductSeeder>();
        seeder.run(&db.conn).await?;
        println!("Database seeding completed successfully.");
    } else {
        println!("No DATABASE_URL configured in environment. Skipping database seeding.");
    }
    Ok(())
}
