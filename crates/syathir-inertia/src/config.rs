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

/// Resolve Vite `<link>` and `<script type="module">` tags automatically.
///
/// 1. Production / built assets: reads `public/build/.vite/manifest.json` (or `public/build/manifest.json`)
///    and emits `<link rel="stylesheet" href="/build/...">` + `<script type="module" src="/build/...">`.
/// 2. Development fallback (when no manifest is built yet): emits Vite HMR dev server tags pointing to
///    `VITE_DEV_SERVER_URL` (default `http://localhost:5173`) for `resources/js/app.tsx` or `resources/js/app.js`.
pub fn resolve_vite_assets() -> String {
    let manifest_paths = [
        std::path::Path::new("public/build/.vite/manifest.json"),
        std::path::Path::new("public/build/manifest.json"),
    ];

    for path in manifest_paths {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Some(tags) = render_tags_from_manifest(&raw) {
                return tags;
            }
        }
    }

    let dev_url = std::env::var("VITE_DEV_SERVER_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://localhost:5173".to_string());

    let entry = if std::path::Path::new("resources/js/app.tsx").exists() {
        "resources/js/app.tsx"
    } else {
        "resources/js/app.js"
    };

    format!(
        r#"<script type="module" src="{dev_url}/@vite/client"></script>
    <script type="module" src="{dev_url}/{entry}"></script>"#
    )
}

/// Parse a Vite manifest JSON string and render `<link>` + `<script>` tags for the entry chunk.
pub fn render_tags_from_manifest(manifest_json: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(manifest_json).ok()?;
    let obj = parsed.as_object()?;

    let entry = obj
        .get("resources/js/app.js")
        .or_else(|| obj.get("resources/js/app.tsx"))
        .or_else(|| {
            obj.values()
                .find(|v| v.get("isEntry").and_then(|b| b.as_bool()) == Some(true))
        })?;

    let mut tags = Vec::new();
    if let Some(css_list) = entry.get("css").and_then(|c| c.as_array()) {
        for css in css_list {
            if let Some(href) = css.as_str() {
                tags.push(format!(
                    r#"<link rel="stylesheet" href="/build/{}">"#,
                    href.trim_start_matches('/')
                ));
            }
        }
    }
    if let Some(file) = entry.get("file").and_then(|f| f.as_str()) {
        tags.push(format!(
            r#"<script type="module" src="/build/{}"></script>"#,
            file.trim_start_matches('/')
        ));
    }

    if tags.is_empty() {
        None
    } else {
        Some(tags.join("\n    "))
    }
}

/// Default clean, modern HTML bootstrap template with automatic `@vite` asset injection.
pub fn default_root_template() -> String {
    r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Syathir App</title>
    @vite
</head>
<body class="font-sans antialiased bg-slate-950 text-slate-100">
    @inertia
</body>
</html>"#
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_tags_from_vite_manifest() {
        let manifest = r#"{
            "resources/js/app.js": {
                "file": "assets/app-abc123.js",
                "src": "resources/js/app.js",
                "isEntry": true,
                "css": ["assets/app-def456.css"]
            }
        }"#;

        let html = render_tags_from_manifest(manifest).expect("manifest should render tags");
        assert!(html.contains(r#"<link rel="stylesheet" href="/build/assets/app-def456.css">"#));
        assert!(html.contains(r#"<script type="module" src="/build/assets/app-abc123.js"></script>"#));
    }
}
