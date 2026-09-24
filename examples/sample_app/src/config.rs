//! Schema-validated application configuration.
//!
//! Strongly typed, fail-fast at boot, fully extensible with custom app-specific fields.

use serde::{Deserialize, Serialize};
use syathir::prelude::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(flatten)]
    pub app: AppConfig,

    // Define project-specific configuration variables below:
    // pub external_api_key: Option<String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        // Automatically reads and validates standard environment variables (.env)
        let app = AppConfig::from_env()?;

        Ok(Self {
            app,
            // external_api_key: env_or("EXTERNAL_API_KEY", None),
        })
    }
}
