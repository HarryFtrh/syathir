use std::path::Path;

use syathir::prelude::*;

#[tokio::main]
async fn main() -> syathir::Result<()> {
    let cfg = AppConfig::load_layered(Path::new(".")).unwrap_or_default();
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "sqlite:./data/inventory.sqlite?mode=rwc".to_string());

    if let Some(sqlite_path) = db_url
        .strip_prefix("sqlite:")
        .and_then(|rest| rest.split('?').next())
        .filter(|p| !p.is_empty() && *p != ":memory:")
    {
        if let Some(parent) = Path::new(sqlite_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
    }

    let db = Db::connect(&db_url).await?;
    let outbox = inventory_app::initialize_database(&db).await?;
    let lock = syathir::DistributedLock::memory();

    App::with_config(cfg)
        .with_database(db)
        .with_extension(lock)
        .with_extension(outbox)
        .module(&inventory_app::modules::inventory::InventoryModule)
        .module(&inventory_app::modules::orders::OrdersModule)
        .serve()
        .await
}
