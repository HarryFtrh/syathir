//! Inertia application-wide server configuration.

use std::sync::Arc;

/// Global configuration for Inertia.js protocol adapter.
#[derive(Debug, Clone)]
pub struct InertiaConfig {
    /// Server asset version. Sent in `X-Inertia-Version` response headers.
    pub version: String,
    /// Root HTML template used for initial cold browser visits.
    pub root_template: String,
    /// Whether SSR (Server-Side Rendering) is enabled.
    pub ssr_enabled: bool,
    /// URL of the Node/Inertia SSR server (default: `http://127.0.0.1:13714/render`).
    pub ssr_url: String,
}

pub const DEFAULT_INERTIA_VERSION: &str = syathir_core::config::DEFAULT_INERTIA_VERSION;
pub const DEFAULT_SSR_URL: &str = "http://127.0.0.1:13714/render";

impl Default for InertiaConfig {
    fn default() -> Self {
        Self {
            version: syathir_core::env_or("INERTIA_VERSION", DEFAULT_INERTIA_VERSION),
            root_template: default_root_template(),
            ssr_enabled: syathir_core::env_bool("INERTIA_SSR_ENABLED", false),
            ssr_url: syathir_core::env_or("INERTIA_SSR_URL", DEFAULT_SSR_URL),
        }
    }
}

impl InertiaConfig {
    /// Create a new configuration with a specific server asset version.
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            root_template: default_root_template(),
            ssr_enabled: syathir_core::env_bool("INERTIA_SSR_ENABLED", false),
            ssr_url: syathir_core::env_or("INERTIA_SSR_URL", DEFAULT_SSR_URL),
        }
    }

    /// Set a custom root HTML template containing `@inertia` placeholder.
    pub fn with_root_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = template.into();
        self
    }

    /// Enable or disable SSR rendering gateway.
    pub fn with_ssr(mut self, enabled: bool) -> Self {
        self.ssr_enabled = enabled;
        self
    }

    /// Set custom SSR server endpoint URL.
    pub fn with_ssr_url(mut self, url: impl Into<String>) -> Self {
        self.ssr_url = url.into();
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
