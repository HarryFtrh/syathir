use syathir::orm::Db;
use syathir::prelude::*;
use syathir::seeder::DatabaseSeeder;

#[tokio::main]
async fn main() -> Result<()> {
    let config = AppConfig::from_env()?;
    if let Some(ref url) = config.database.url {
        let db = Db::connect(url).await?;
        let backend = db.conn.get_database_backend();
        let schema = sea_orm::Schema::new(backend);
        let mut create_table =
            schema.create_table_from_entity(sample_app::modules::catalog::entity::Entity);
        create_table.if_not_exists();
        db.conn
            .execute(backend.build(&create_table))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let mut seeder = DatabaseSeeder::new();
        seeder.call::<sample_app::modules::catalog::seeder::ProductSeeder>();
        seeder.run(&db.conn).await?;
        println!("Database seeding completed successfully.");
    } else {
        println!("No DATABASE_URL configured in environment. Skipping database seeding.");
    }
    Ok(())
}
