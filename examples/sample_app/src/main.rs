use sample_app::config::Config;
use sample_app::try_build_app;
use syathir::prelude::*;

#[syathir::main]
async fn main() -> Result<()> {
    let config = Config::load()?;
    let (app, _context) = try_build_app(config.app).await?;
    app.serve().await
}
