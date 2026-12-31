//! Schema-validated application configuration.

use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub app: AppConfig,
}

impl Config {
    pub fn load() -> Result<Self> {
        let app = AppConfig::load_layered(".").or_else(|_| AppConfig::from_env())?;

        Ok(Self { app })
    }
}
