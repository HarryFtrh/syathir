//! Stub template loader and renderer for Syathir scaffolding and code generation.
//!
//! Stubs allow developers to customize generated files without modifying the Syathir compiler.
//! Precedence order:
//! 1. Custom stubs directory passed via `--stubs <dir>`
//! 2. Project local stubs directory: `<project_root>/stubs/`
//! 3. Built-in default stubs embedded via `include_str!`

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

// Vue / Frontend Stubs
const DEFAULT_INDEX_VUE: &str = include_str!("stubs/vue/Index.vue.stub");
const DEFAULT_SHOW_VUE: &str = include_str!("stubs/vue/Show.vue.stub");
const DEFAULT_FORM_VUE: &str = include_str!("stubs/vue/Form.vue.stub");
const DEFAULT_TYPES_TS: &str = include_str!("stubs/vue/types.ts.stub");

// Rust / Backend Stubs
const DEFAULT_MODEL_RS: &str = include_str!("stubs/rust/model.rs.stub");
const DEFAULT_CONTROLLER_RS: &str = include_str!("stubs/rust/controller.rs.stub");
const DEFAULT_REQUEST_RS: &str = include_str!("stubs/rust/request.rs.stub");
const DEFAULT_RESOURCE_RS: &str = include_str!("stubs/rust/resource.rs.stub");
const DEFAULT_MODULE_RS: &str = include_str!("stubs/rust/module.rs.stub");

#[derive(Debug, Clone)]
pub struct StubManager {
    custom_dir: Option<PathBuf>,
    project_root: PathBuf,
}

impl StubManager {
    pub fn new(project_root: impl Into<PathBuf>, custom_dir: Option<PathBuf>) -> Self {
        Self {
            custom_dir,
            project_root: project_root.into(),
        }
    }

    /// Load a stub by relative path (e.g. "vue/Index.vue.stub" or "rust/model.rs.stub").
    pub fn load_stub(&self, rel_path: &str) -> String {
        // 1. Check explicitly specified custom directory
        if let Some(custom) = &self.custom_dir {
            let p = custom.join(rel_path);
            if p.is_file() {
                if let Ok(content) = fs::read_to_string(&p) {
                    return content;
                }
            }
        }

        // 2. Check project_root/stubs/<rel_path>
        let local_p = self.project_root.join("stubs").join(rel_path);
        if local_p.is_file() {
            if let Ok(content) = fs::read_to_string(&local_p) {
                return content;
            }
        }

        // 3. Fallback to embedded default
        match rel_path {
            "vue/Index.vue.stub" => DEFAULT_INDEX_VUE.to_string(),
            "vue/Show.vue.stub" => DEFAULT_SHOW_VUE.to_string(),
            "vue/Form.vue.stub" => DEFAULT_FORM_VUE.to_string(),
            "vue/types.ts.stub" => DEFAULT_TYPES_TS.to_string(),
            "rust/model.rs.stub" => DEFAULT_MODEL_RS.to_string(),
            "rust/controller.rs.stub" => DEFAULT_CONTROLLER_RS.to_string(),
            "rust/request.rs.stub" => DEFAULT_REQUEST_RS.to_string(),
            "rust/resource.rs.stub" => DEFAULT_RESOURCE_RS.to_string(),
            "rust/module.rs.stub" => DEFAULT_MODULE_RS.to_string(),
            _ => String::new(),
        }
    }

    /// Render a template string by replacing `{{ Key }}` placeholders with provided values.
    pub fn render(template: &str, vars: &HashMap<&str, String>) -> String {
        let mut output = template.to_string();
        for (key, val) in vars {
            let pattern = format!("{{{{ {} }}}}", key);
            output = output.replace(&pattern, val);
        }
        output
    }

    /// Publish default stubs to `<target_dir>/` (usually `<project_root>/stubs`).
    pub fn publish_to(&self, target_dir: &Path, force: bool) -> Result<Vec<PathBuf>> {
        let stubs = [
            ("vue/Index.vue.stub", DEFAULT_INDEX_VUE),
            ("vue/Show.vue.stub", DEFAULT_SHOW_VUE),
            ("vue/Form.vue.stub", DEFAULT_FORM_VUE),
            ("vue/types.ts.stub", DEFAULT_TYPES_TS),
            ("rust/model.rs.stub", DEFAULT_MODEL_RS),
            ("rust/controller.rs.stub", DEFAULT_CONTROLLER_RS),
            ("rust/request.rs.stub", DEFAULT_REQUEST_RS),
            ("rust/resource.rs.stub", DEFAULT_RESOURCE_RS),
            ("rust/module.rs.stub", DEFAULT_MODULE_RS),
        ];

        let mut published = Vec::new();
        for (rel_path, content) in stubs {
            let dest = target_dir.join(rel_path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create stub directory: {}", parent.display())
                })?;
            }
            if dest.exists() && !force {
                continue;
            }
            fs::write(&dest, content)
                .with_context(|| format!("Failed to write stub to {}", dest.display()))?;
            published.push(dest);
        }

        Ok(published)
    }
}
