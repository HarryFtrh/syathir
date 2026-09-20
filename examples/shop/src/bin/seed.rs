//! `cargo run -p syathir-shop --bin seed`

use std::path::PathBuf;

use syathir::prelude::*;
use syathir_shop::seed::{self, DEMO_EMAIL, DEMO_PASSWORD};

#[tokio::main]
async fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let shop = seed::boot(&root).await?;
    println!(
        "Shop ready. Users: {}. Login {} / {}",
        shop.users.count().await,
        DEMO_EMAIL,
        DEMO_PASSWORD
    );
    Ok(())
}