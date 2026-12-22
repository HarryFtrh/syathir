use syathir::orm::Db;
use syathir::prelude::*;
use syathir::seeder::DatabaseSeeder;

#[syathir::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    if let Some(ref url) = config.database.url {
        let db = Db::connect(url).await?;
        let ddl = match db.backend() {
            Backend::Postgres => {
                "CREATE TABLE IF NOT EXISTS products (
                    id BIGSERIAL PRIMARY KEY,
                    name TEXT NOT NULL,
                    price BIGINT NOT NULL,
                    stock BIGINT NOT NULL
                )"
            }
            Backend::MySql => {
                "CREATE TABLE IF NOT EXISTS products (
                    id BIGINT AUTO_INCREMENT PRIMARY KEY,
                    name TEXT NOT NULL,
                    price BIGINT NOT NULL,
                    stock BIGINT NOT NULL
                )"
            }
            Backend::Sqlite => {
                "CREATE TABLE IF NOT EXISTS products (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    price BIGINT NOT NULL,
                    stock BIGINT NOT NULL
                )"
            }
        };
        db.exec(ddl, ()).await?;

        let mut seeder = DatabaseSeeder::new();
        seeder.call::<sample_app::modules::catalog::seeder::ProductSeeder>();
        seeder.run(&db.conn).await?;
        println!("Database seeding completed successfully.");
    } else {
        println!("No DATABASE_URL configured in environment. Skipping database seeding.");
    }
    Ok(())
}
