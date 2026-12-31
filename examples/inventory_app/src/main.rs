use inventory_app::{config, modules, routes};

use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {
    let cfg = config::Config::load()?;
    let app = syathir::boot_with_config(cfg.app).await?;

    let app = app
        .get("/", || async {
            ok(json!({
                "framework": "Syathir",
                "mode": "api",
                "status": "ok"
            }))
        })
        .routes(routes::api::routes());

    let app = app.modules(&[
        &modules::inventory_item::InventoryItemModule,
        &modules::order::OrderModule,
    ]);
    app.run_cli().await
}
