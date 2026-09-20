//! Syathir Shop — modular monolith REST API (users · orders · payments).

use std::path::PathBuf;

use syathir::prelude::*;
use syathir_shop::build_app;

#[tokio::main]
async fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let (router, _state) = build_app(&root).await?;
    let cfg = Config::from_env().unwrap_or_default();
    let addr = cfg.listen_addr();
    serve_router(cfg.app_name, addr, router).await
}
