use std::sync::Arc;

/// Configuration options for `InertiaConfig` in config.
#[derive(Debug, Clone)]
pub struct InertiaConfig {
    pub version: String,

    pub root_template: String,

    pub ssr_enabled: bool,

    pub ssr_url: String,
}

pub const DEFAULT_INERTIA_VERSION: &str = syathir_core::config::DEFAULT_INERTIA_VERSION;
pub const DEFAULT_VITE_DEV_URL: &str = "http://localhost:5173";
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
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            root_template: default_root_template(),
            ssr_enabled: syathir_core::env_bool("INERTIA_SSR_ENABLED", false),
            ssr_url: syathir_core::env_or("INERTIA_SSR_URL", DEFAULT_SSR_URL),
        }
    }

    pub fn with_root_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = template.into();
        self
    }

    pub fn with_ssr(mut self, enabled: bool) -> Self {
        self.ssr_enabled = enabled;
        self
    }

    pub fn with_ssr_url(mut self, url: impl Into<String>) -> Self {
        self.ssr_url = url.into();
        self
    }

    pub fn into_arc(self) -> Arc<Self> {
        Arc::new(self)
    }
}

pub fn resolve_vite_assets() -> String {
    static CACHED_MANIFEST_TAGS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let cacheable = syathir_core::is_production_like();
    if cacheable {
        if let Some(cached) = CACHED_MANIFEST_TAGS.get() {
            return cached.clone();
        }
    }

    let manifest_paths = [
        std::path::Path::new("public/build/.vite/manifest.json"),
        std::path::Path::new("public/build/manifest.json"),
    ];

    for path in manifest_paths {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Some(tags) = render_tags_from_manifest(&raw) {
                if cacheable {
                    let _ = CACHED_MANIFEST_TAGS.set(tags.clone());
                }
                return tags;
            }
        }
    }

    let dev_url = std::env::var("VITE_DEV_SERVER_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_VITE_DEV_URL.to_string());

    let entry = if std::path::Path::new("web/app.tsx").exists() {
        "web/app.tsx"
    } else if std::path::Path::new("web/app.js").exists() {
        "web/app.js"
    } else if std::path::Path::new("resources/js/app.tsx").exists() {
        "resources/js/app.tsx"
    } else {
        "web/app.js"
    };

    let safe_dev_url = crate::security::escape_html(&dev_url);
    let fallback = format!(
        r#"<script type="module" src="{safe_dev_url}/@vite/client"></script>
    <script type="module" src="{safe_dev_url}/{entry}"></script>"#
    );
    if cacheable {
        let _ = CACHED_MANIFEST_TAGS.set(fallback.clone());
    }
    fallback
}

pub fn render_tags_from_manifest(manifest_json: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(manifest_json).ok()?;
    let obj = parsed.as_object()?;

    let entry = obj
        .get("web/app.js")
        .or_else(|| obj.get("web/app.tsx"))
        .or_else(|| obj.get("resources/js/app.js"))
        .or_else(|| obj.get("resources/js/app.tsx"))
        .or_else(|| {
            obj.values()
                .find(|v| v.get("isEntry").and_then(serde_json::Value::as_bool) == Some(true))
        })?;

    let mut tags = Vec::new();
    if let Some(css_list) = entry.get("css").and_then(|c| c.as_array()) {
        for css in css_list {
            if let Some(href) = css.as_str() {
                let safe_href = crate::security::escape_html(href.trim_start_matches('/'));
                tags.push(format!(
                    r#"<link rel="stylesheet" href="/build/{safe_href}">"#
                ));
            }
        }
    }
    if let Some(file) = entry.get("file").and_then(|f| f.as_str()) {
        let safe_file = crate::security::escape_html(file.trim_start_matches('/'));
        tags.push(format!(
            r#"<script type="module" src="/build/{safe_file}"></script>"#
        ));
    }

    if tags.is_empty() {
        None
    } else {
        Some(tags.join("\n    "))
    }
}

pub fn default_root_template() -> String {
    let app_name = crate::security::escape_html(&syathir_core::ServerConfig::default().name);
    let favicon_svg = "data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20viewBox%3D%270%200%2064%2064%27%3E%3Crect%20width%3D%2764%27%20height%3D%2764%27%20rx%3D%2716%27%20fill%3D%27%2307090F%27%2F%3E%3Ccircle%20cx%3D%2732%27%20cy%3D%2732%27%20r%3D%2724%27%20fill%3D%27none%27%20stroke%3D%27%23F59E0B%27%20stroke-width%3D%272%27%20opacity%3D%270.55%27%2F%3E%3Crect%20x%3D%2719%27%20y%3D%2719%27%20width%3D%2726%27%20height%3D%2726%27%20rx%3D%272%27%20fill%3D%27none%27%20stroke%3D%27%23FDE68A%27%20stroke-width%3D%272.6%27%2F%3E%3Crect%20x%3D%2719%27%20y%3D%2719%27%20width%3D%2726%27%20height%3D%2726%27%20rx%3D%272%27%20transform%3D%27rotate(45%2032%2032)%27%20fill%3D%27none%27%20stroke%3D%27%23F59E0B%27%20stroke-width%3D%272.6%27%2F%3E%3Ccircle%20cx%3D%2732%27%20cy%3D%2732%27%20r%3D%274.5%27%20fill%3D%27%23FEF3C7%27%2F%3E%3C%2Fsvg%3E";
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{app_name}</title>
    <link rel="icon" type="image/svg+xml" href="{favicon_svg}">
    @inertiaHead
    @vite
</head>
<body class="font-sans antialiased bg-[#040509] text-slate-100">
    @inertia
</body>
</html>"#
    )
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
        assert!(
            html.contains(r#"<script type="module" src="/build/assets/app-abc123.js"></script>"#)
        );
    }
}
