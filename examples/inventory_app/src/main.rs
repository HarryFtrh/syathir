use inventory_app::{config, modules, routes};

use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {
    let cfg = config::Config::load()?;
    let app = syathir::boot_with_config(cfg.app).await?;

    let app = app
        .get("/", |inertia: Inertia| async move {
            inertia.render(
                "Welcome",
                json!({
                    "title": "inventory_app",
                    "message": "Precision in Motion"
                }),
            )
        })
        .get("/login", |inertia: Inertia| async move {
            inertia.render("Auth/Login", json!({ "canResetPassword": true }))
        })
        .get(
            "/dashboard",
            |AuthUser(user): AuthUser, inertia: Inertia| async move {
                inertia.render(
                    "Dashboard",
                    json!({
                        "user": {
                            "id": user.id,
                            "name": user.name,
                            "email": user.email,
                            "role": user.role,
                        }
                    }),
                )
            },
        )
        .routes(routes::api::routes());

    let app = app.modules(&[
        &modules::user::UserModule,
        &modules::inventory_item::InventoryItemModule,
        &modules::order::OrderModule,
    ]);
    app.run_cli().await
}
