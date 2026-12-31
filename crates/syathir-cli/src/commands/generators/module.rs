use super::*;

fn detect_inertia_frontend(root: &Path) -> Option<&'static str> {
    for candidate in [root.join("package.json"), root.join("web/package.json")] {
        let Ok(pkg) = fs::read_to_string(&candidate) else {
            continue;
        };
        if pkg.contains("@inertiajs/vue3") || pkg.contains("\"vue\"") {
            return Some("vue");
        }
        if pkg.contains("@inertiajs/svelte") || pkg.contains("\"svelte\"") {
            return Some("svelte");
        }
        if pkg.contains("@inertiajs/react") || pkg.contains("\"react\"") {
            return Some("react");
        }
    }
    None
}

pub(crate) fn add_module(name: &str, root: &Path) -> Result<()> {
    let slug = to_snake(name);
    let pascal = to_pascal(&slug);
    let type_name = format!("{pascal}Module");
    let mod_dir = root.join("src/modules").join(&slug);
    if mod_dir.exists() {
        bail!("already exists: {}", mod_dir.display());
    }
    fs::create_dir_all(&mod_dir)?;

    fs::write(
        mod_dir.join("mod.rs"),
        format!(
            r#"pub mod api;

mod controllers;
mod models;
mod repositories;
mod requests;
mod resources;
mod services;

use syathir::prelude::*;

define_module!(
    {type_name},
    "{slug}",
    "/{slug}",
    Router::new().route("/", get(controllers::{pascal}Controller::index))
);
"#
        ),
    )?;

    fs::write(
        mod_dir.join("api.rs"),
        format!(
            r#"pub use super::models::{pascal}Summary;
use syathir::core::Result;

pub async fn status() -> Result<{pascal}Summary> {{
    Ok({pascal}Summary {{
        module: "{slug}".to_string(),
        status: "ok".to_string(),
    }})
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("models.rs"),
        format!(
            r"//! `{pascal}` domain models.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct {pascal}Summary {{
    pub module: String,
    pub status: String,
}}
"
        ),
    )?;

    fs::write(
        mod_dir.join("repositories.rs"),
        format!(
            r#"//! `{pascal}` typed repositories backed by `DbExec` & `Record`.

use syathir::orm::DbExec;
use syathir::prelude::*;

use super::models::{pascal}Summary;

pub struct {pascal}Repository;

impl {pascal}Repository {{
    pub async fn summary<E: DbExec>(_exec: &E) -> Result<{pascal}Summary> {{
        Ok({pascal}Summary {{
            module: "{slug}".to_string(),
            status: "ok".to_string(),
        }})
    }}
}}
"#
        ),
    )?;

    fs::write(
        mod_dir.join("services.rs"),
        format!(
            r"//! `{pascal}` domain service layer.

use syathir::orm::DbExec;
use syathir::prelude::*;

use super::models::{pascal}Summary;
use super::repositories::{pascal}Repository;

pub struct {pascal}Service;

impl {pascal}Service {{
    pub async fn summary<E: DbExec>(exec: &E) -> Result<{pascal}Summary> {{
        {pascal}Repository::summary(exec).await
    }}
}}
"
        ),
    )?;

    fs::write(
        mod_dir.join("controllers.rs"),
        format!(
            r"//! `{pascal}` HTTP controllers.

use syathir::prelude::*;

use super::resources::{pascal}SummaryResource;
use super::services::{pascal}Service;

pub struct {pascal}Controller;

impl {pascal}Controller {{
    pub async fn index(db: Db) -> ApiResult {{
        let summary = {pascal}Service::summary(&db).await?;
        ok({pascal}SummaryResource::one(&summary))
    }}
}}
"
        ),
    )?;

    fs::write(
        mod_dir.join("requests.rs"),
        format!(
            r"//! `{pascal}` request DTOs.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{{FormRequest, Validate}};

#[allow(dead_code)]
#[derive(Debug, Deserialize, Validate)]
pub struct {pascal}FilterRequest {{
    pub q: Option<String>,
}}

#[async_trait]
impl FormRequest for {pascal}FilterRequest {{
    async fn authorize(&self) -> bool {{
        true
    }}
}}
"
        ),
    )?;

    fs::write(
        mod_dir.join("resources.rs"),
        format!(
            r#"//! `{pascal}` API response transformers.

use syathir::resource::{{Resource, ResourceObject}};

use super::models::{pascal}Summary;

pub struct {pascal}SummaryResource;

impl Resource for {pascal}SummaryResource {{
    type Model = {pascal}Summary;

    fn to_object(model: &Self::Model) -> ResourceObject {{
        ResourceObject::new()
            .put("module", &model.module)
            .put("status", &model.status)
    }}
}}
"#
        ),
    )?;

    if let Some(frontend) = detect_inertia_frontend(root) {
        let pages_dir = root.join("web/pages").join(&pascal);
        fs::create_dir_all(&pages_dir)?;
        match frontend {
            "vue" => {
                fs::write(
                    pages_dir.join("Index.vue"),
                    format!(
                        r#"<script setup>
import {{ Head }} from '@inertiajs/vue3';

defineProps({{
  module: {{ type: String, default: '{slug}' }},
}});
</script>

<template>
  <Head title="{pascal}" />
  <main class="p-6">
    <h1 class="text-2xl font-semibold">{pascal}</h1>
  </main>
</template>
"#
                    ),
                )?;
            }
            "svelte" => {
                fs::write(
                    pages_dir.join("Index.svelte"),
                    format!(
                        r#"<script>
  let {{ module = '{slug}' }} = $props();
</script>

<main class="p-6">
  <h1 class="text-2xl font-semibold">{pascal} ({{module}})</h1>
</main>
"#
                    ),
                )?;
            }
            "react" => {
                fs::write(
                    pages_dir.join("Index.tsx"),
                    format!(
                        r#"import React from 'react';
import {{ Head }} from '@inertiajs/react';

export default function Index() {{
  return (
    <>
      <Head title="{pascal}" />
      <main className="p-6">
        <h1 className="text-2xl font-semibold">{pascal}</h1>
      </main>
    </>
  );
}}
"#
                    ),
                )?;
            }
            _ => {}
        }
    }

    let modules_mod = root.join("src/modules/mod.rs");
    if !modules_mod.exists() {
        fs::create_dir_all(root.join("src/modules"))?;
        fs::write(
            &modules_mod,
            "// Bounded contexts — cross-module imports only via `::api`.\n",
        )?;
    }
    let mut mods = fs::read_to_string(&modules_mod)?;
    let decl = format!("pub mod {slug};");
    if !mods.contains(&decl) {
        if !mods.ends_with('\n') {
            mods.push('\n');
        }
        mods.push_str(&format!("{decl}\n"));
        fs::write(&modules_mod, mods)?;
    }

    let wired = wire_module_into_main(root, &slug, &type_name)?;
    println!("Added module {}", mod_dir.display());
    if wired {
        println!("  Wired into src/main.rs (.modules(&[&modules::{slug}::{type_name}]))");
    } else {
        println!("  Mount manually: .modules(&[&modules::{slug}::{type_name}])");
    }
    println!("  Import: use crate::modules::{slug}::api;");
    println!("  Split:  syathir split module {slug}");
    Ok(())
}

pub(crate) fn wire_module_into_main(root: &Path, slug: &str, type_name: &str) -> Result<bool> {
    let main_path = root.join("src/main.rs");
    if !main_path.exists() {
        return Ok(false);
    }
    let mut src = fs::read_to_string(&main_path)?;
    let module_ref = format!("&modules::{slug}::{type_name}");

    if src.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with("//") && trimmed.contains(&module_ref)
    }) {
        return Ok(true);
    }

    // Prefer appending into an existing `.modules(&[...])` slice so two-phase boot
    // and dependency validation always run across all mounted modules.
    if let Some(start) = src.find(".modules(&[") {
        let after = start + ".modules(&[".len();
        if let Some(rel_end) = src[after..].find("])") {
            let end = after + rel_end;
            let existing = src[after..end].trim();
            let insertion = if existing.is_empty() {
                module_ref.clone()
            } else if existing.ends_with(',') {
                format!(" {module_ref}")
            } else {
                format!(", {module_ref}")
            };
            src.insert_str(end, &insertion);
            src = src.replace("::{config, routes};", "::{config, modules, routes};");
            fs::write(&main_path, src)?;
            return Ok(true);
        }
    }

    let scaffold_let_comment = format!("// let app = app.module({module_ref});");
    let generic_let_comment = "// let app = app.module(&modules::example::ExampleModule);";
    let live_let = format!("let app = app.modules(&[{module_ref}]);");
    if src.contains(&scaffold_let_comment) {
        src = src.replace(&scaffold_let_comment, &live_let);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if src.contains(generic_let_comment) {
        src = src.replace(generic_let_comment, &live_let);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    let commented = format!("// .module({module_ref})");
    let generic_comment = "// .module(&modules::example::ExampleModule)";
    let live = format!(".modules(&[{module_ref}])");
    if src.contains(&commented) {
        src = src.replace(&commented, &live);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if src.contains(generic_comment) {
        src = src.replace(generic_comment, &live);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    if let Some(pos) = src
        .find("    app.run_cli()")
        .or_else(|| src.find("    app.serve()"))
    {
        let insert = format!("    let app = app.modules(&[{module_ref}]);\n");
        src.insert_str(pos, &insert);
        src = src.replace("::{config, routes};", "::{config, modules, routes};");
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    let insert = format!("        .modules(&[{module_ref}])\n");
    if let Some(pos) = src.find(".with_auth(") {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }
    if let Some(pos) = src.find(".run_cli()").or_else(|| src.find(".serve()")) {
        src.insert_str(pos, &insert);
        fs::write(&main_path, src)?;
        return Ok(true);
    }

    Ok(false)
}
