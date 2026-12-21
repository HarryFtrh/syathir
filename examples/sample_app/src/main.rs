use sample_app::build_app;
use sample_app::config::Config;
use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {
    let config = Config::load()?;
    let (app, _context) = build_app(config.app).await;
    app.serve().await
}
