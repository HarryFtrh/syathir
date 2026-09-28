//! Inertia application-wide server configuration.

use std::sync::Arc;

/// Global configuration for Inertia.js protocol adapter.
#[derive(Debug, Clone)]
pub struct InertiaConfig {
    /// Server asset version. Sent in `X-Inertia-Version` response headers.
    pub version: String,
    /// Root HTML template used for initial cold browser visits.
    pub root_template: String,
}

pub const DEFAULT_INERTIA_VERSION: &str = syathir_core::config::DEFAULT_INERTIA_VERSION;

impl Default for InertiaConfig {
    fn default() -> Self {
        Self {
            version: syathir_core::env_or("INERTIA_VERSION", DEFAULT_INERTIA_VERSION),
            root_template: default_root_template(),
        }
    }
}

impl InertiaConfig {
    /// Create a new configuration with a specific server asset version.
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            root_template: default_root_template(),
        }
    }

    /// Set a custom root HTML template containing `@inertia` placeholder.
    pub fn with_root_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = template.into();
        self
    }

    /// Wrap into an `Arc` for Axum Extension sharing.
    pub fn into_arc(self) -> Arc<Self> {
        Arc::new(self)
    }
}

/// Default clean, modern HTML bootstrap template.
pub fn default_root_template() -> String {
    r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Syathir App</title>
</head>
<body class="font-sans antialiased bg-gray-50 text-gray-900">
    @inertia
</body>
</html>"#
        .to_string()
}
