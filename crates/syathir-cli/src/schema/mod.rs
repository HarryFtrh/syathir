pub mod ast;
pub mod codegen;
pub mod diff;
pub mod drift;
pub mod error;
pub mod ir;
pub mod lexer;
pub mod parser;
pub mod sql_audit;
pub mod stubs;
pub mod symbols;
pub mod validate;

#[cfg(test)]
pub mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use codegen::sql::{MySqlDialect, PostgresDialect, SqlDialect, SqliteDialect};
use diff::SchemaDiff;
use ir::Schema;
use stubs::StubManager;

#[derive(Debug, Clone)]
pub struct GeneratorOptions {
    pub dialect: String,
    pub inertia: bool,
    pub factories: bool,
    pub api_only: bool,
    pub modular: bool,
    pub flutter: bool,
    pub sql_migrations: bool,
    pub stubs_dir: Option<PathBuf>,
}

impl Default for GeneratorOptions {
    fn default() -> Self {
        Self {
            dialect: "postgres".to_string(),
            inertia: false,
            factories: true,
            api_only: false,
            modular: true,
            flutter: false,
            sql_migrations: false,
            stubs_dir: None,
        }
    }
}

pub fn check_schema(schema_path: &Path) -> Result<Schema> {
    if !schema_path.exists() {
        bail!("Schema file not found at {}", schema_path.display());
    }

    let content = fs::read_to_string(schema_path)
        .with_context(|| format!("reading schema {}", schema_path.display()))?;

    let file_str = schema_path.display().to_string();

    let ast = parser::parse_str(&content).map_err(|diag| {
        let rendered = diag.with_file(&file_str).render(&content);
        anyhow::anyhow!("Syntax Error:\n{rendered}")
    })?;

    let ir_schema = validate::validate_schema(&ast).map_err(|diagnostics| {
        let mut report = String::new();
        for d in diagnostics {
            report.push_str(&d.with_file(&file_str).render(&content));
            report.push('\n');
        }
        anyhow::anyhow!("Semantic Validation Failed:\n{report}")
    })?;

    Ok(ir_schema)
}

pub fn generate_from_schema(
    schema_path: &Path,
    project_root: &Path,
    options: &GeneratorOptions,
) -> Result<Vec<PathBuf>> {
    let schema = check_schema(schema_path)?;

    if schema.models.is_empty() {
        bail!("No models found in {}", schema_path.display());
    }

    let dialect: Box<dyn SqlDialect> = match options.dialect.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" | "pg" => Box::new(PostgresDialect),
        "mysql" | "mariadb" => Box::new(MySqlDialect),
        _ => Box::new(SqliteDialect),
    };

    let mut generated = Vec::new();
    let migrations_dir = project_root.join("db/migrations");
    fs::create_dir_all(&migrations_dir)?;

    let mut existing_migrations = list_existing_migration_names(&migrations_dir);
    let base_time = chrono::Utc::now();
    let ordered_models = order_models_by_fk(&schema.models);

    let stub_manager = StubManager::new(project_root, options.stubs_dir.clone());
    let should_generate_frontend = options.inertia && !options.api_only;
    let use_svelte = is_svelte_project(project_root);
    let use_react = is_react_project(project_root);

    if options.modular {
        let modules_dir = project_root.join("src/modules");
        fs::create_dir_all(&modules_dir)?;
        let mut module_mod_lines = Vec::new();

        if !schema.enums.is_empty() {
            let enum_blocks: Vec<String> = schema
                .enums
                .iter()
                .map(codegen::rust::render_enum_block)
                .collect();
            let enums_path = modules_dir.join("enums.rs");
            fs::write(
                &enums_path,
                format!(
                    "//! Shared domain enums generated from `schema.syathir`.\n\nuse serde::{{Deserialize, Serialize}};\n\n{}\n",
                    enum_blocks.join("\n\n")
                ),
            )?;
            generated.push(enums_path);
            module_mod_lines.push("pub mod enums;".to_string());
        }

        for (idx, model) in ordered_models.iter().enumerate() {
            let stamp = (base_time + chrono::Duration::seconds(idx as i64))
                .format("%Y_%m_%d_%H%M%S")
                .to_string();
            let snake = codegen::rust::to_snake(&model.name);
            let plural = codegen::sql::to_snake_plural(&model.name);
            let domain_dir = modules_dir.join(&snake);
            fs::create_dir_all(&domain_dir)?;

            if !has_existing_table_migration(&existing_migrations, &plural) {
                if options.sql_migrations {
                    let sql = codegen::sql::generate_migration_sql_with_models(
                        model,
                        &schema.models,
                        dialect.as_ref(),
                    );
                    let file_name = format!("{stamp}_create_{plural}_table.sql");
                    let mig_path = migrations_dir.join(&file_name);
                    fs::write(&mig_path, sql)?;
                    existing_migrations.insert(file_name);
                    generated.push(mig_path);
                } else {
                    let bp = codegen::blueprint::generate_blueprint_migration(
                        model,
                        &schema.models,
                        &stamp,
                    );
                    let file_name = format!("{stamp}_create_{plural}_table.rs");
                    let mig_path = migrations_dir.join(&file_name);
                    fs::write(&mig_path, bp)?;
                    existing_migrations.insert(file_name);
                    generated.push(mig_path);
                }
            }

            let model_rs = codegen::rust::generate_model_rs(model, &stub_manager, true);
            let model_path = domain_dir.join("models.rs");
            fs::write(&model_path, model_rs)?;
            generated.push(model_path);

            let req_content = codegen::rust::generate_combined_requests_rs(model, &stub_manager);
            let req_path = domain_dir.join("requests.rs");
            fs::write(&req_path, req_content)?;
            generated.push(req_path);

            let res_rs = codegen::rust::generate_resource_rs(model, &stub_manager, true);
            let res_path = domain_dir.join("resources.rs");
            fs::write(&res_path, res_rs)?;
            generated.push(res_path);

            let repo_rs = codegen::rust::generate_repository_rs(model, &stub_manager, true);
            let repo_path = domain_dir.join("repositories.rs");
            fs::write(&repo_path, repo_rs)?;
            generated.push(repo_path);

            let ctrl_rs = codegen::rust::generate_controller_rs(model, &stub_manager, true);
            let ctrl_path = domain_dir.join("controllers.rs");
            fs::write(&ctrl_path, ctrl_rs)?;
            generated.push(ctrl_path);

            let api_path = domain_dir.join("api.rs");
            if !api_path.exists() {
                fs::write(
                    &api_path,
                    format!(
                        "//! Public bounded-context API for `{snake}` — cross-module imports go ONLY through here.\n\npub use super::models::{};\npub use super::resources::{}Resource;\n",
                        model.name, model.name
                    ),
                )?;
                generated.push(api_path);
            }

            let mod_rs = codegen::rust::generate_module_rs(model, &stub_manager);
            let mod_path = domain_dir.join("mod.rs");
            let mod_content = format!(
                "pub mod api;\n\nmod controllers;\nmod models;\nmod repositories;\nmod requests;\nmod resources;\n\n{mod_rs}\n"
            );
            fs::write(&mod_path, mod_content)?;
            generated.push(mod_path);

            module_mod_lines.push(format!(
                "pub mod {snake};\npub use {snake}::{}Module;",
                model.name
            ));
        }

        let modules_mod_path = modules_dir.join("mod.rs");
        let existing_mod = fs::read_to_string(&modules_mod_path).unwrap_or_default();
        let mut merged_lines: Vec<String> = existing_mod
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty()
                    && !t.starts_with("//!")
                    && !t.starts_with("#![allow(")
                    && !module_mod_lines
                        .iter()
                        .any(|m| m.lines().any(|ml| ml.trim() == t))
            })
            .map(str::to_string)
            .collect();
        merged_lines.extend(module_mod_lines);
        fs::write(
            &modules_mod_path,
            format!(
                "//! Auto-generated domain modules.\n\n{}\n",
                merged_lines.join("\n")
            ),
        )?;
        generated.push(modules_mod_path);
    } else {
        let models_dir = project_root.join("src/models");
        let repositories_dir = project_root.join("src/repositories");
        let requests_dir = project_root.join("src/http/requests");
        let resources_dir = project_root.join("src/resources");
        let controllers_dir = project_root.join("src/http/controllers");
        let factories_dir = project_root.join("src/factories");

        fs::create_dir_all(&models_dir)?;
        fs::create_dir_all(&repositories_dir)?;
        fs::create_dir_all(&requests_dir)?;
        fs::create_dir_all(&resources_dir)?;
        fs::create_dir_all(&controllers_dir)?;
        if options.factories {
            fs::create_dir_all(&factories_dir)?;
        }

        let mut model_mod_lines = Vec::new();
        let mut repo_mod_lines = Vec::new();
        let mut request_mod_lines = Vec::new();
        let mut resource_mod_lines = Vec::new();
        let mut controller_mod_lines = Vec::new();
        let mut factory_mod_lines = Vec::new();

        let mut enum_reexports = Vec::new();
        for enum_def in &schema.enums {
            let snake = codegen::rust::to_snake(&enum_def.name);
            let enum_rs = codegen::rust::generate_enum_rs(enum_def);
            let enum_path = models_dir.join(format!("{snake}.rs"));
            fs::write(&enum_path, enum_rs)?;
            generated.push(enum_path);

            model_mod_lines.push(format!("pub mod {snake};\npub use {snake}::*;"));
            enum_reexports.push(format!("    pub use super::{snake}::*;"));
        }
        if !enum_reexports.is_empty() {
            model_mod_lines.push(format!(
                "pub mod enums {{\n{}\n}}",
                enum_reexports.join("\n")
            ));
        }

        for (idx, model) in ordered_models.iter().enumerate() {
            let stamp = (base_time + chrono::Duration::seconds(idx as i64))
                .format("%Y_%m_%d_%H%M%S")
                .to_string();
            let snake = codegen::rust::to_snake(&model.name);
            let plural = codegen::sql::to_snake_plural(&model.name);

            if !has_existing_table_migration(&existing_migrations, &plural) {
                if options.sql_migrations {
                    let sql = codegen::sql::generate_migration_sql_with_models(
                        model,
                        &schema.models,
                        dialect.as_ref(),
                    );
                    let file_name = format!("{stamp}_create_{plural}_table.sql");
                    let mig_path = migrations_dir.join(&file_name);
                    fs::write(&mig_path, sql)?;
                    existing_migrations.insert(file_name);
                    generated.push(mig_path);
                } else {
                    let bp = codegen::blueprint::generate_blueprint_migration(
                        model,
                        &schema.models,
                        &stamp,
                    );
                    let file_name = format!("{stamp}_create_{plural}_table.rs");
                    let mig_path = migrations_dir.join(&file_name);
                    fs::write(&mig_path, bp)?;
                    existing_migrations.insert(file_name);
                    generated.push(mig_path);
                }
            }

            let model_rs = codegen::rust::generate_model_rs(model, &stub_manager, false);
            let model_path = models_dir.join(format!("{snake}.rs"));
            fs::write(&model_path, model_rs)?;
            generated.push(model_path);
            model_mod_lines.push(format!("pub mod {snake};\npub use {snake}::*;"));

            let create_req_rs = codegen::rust::generate_create_request_rs(model, &stub_manager);
            let create_req_path = requests_dir.join(format!("create_{snake}_request.rs"));
            fs::write(&create_req_path, create_req_rs)?;
            generated.push(create_req_path);
            request_mod_lines.push(format!(
                "pub mod create_{snake}_request;\npub use create_{snake}_request::*;"
            ));

            let update_req_rs = codegen::rust::generate_update_request_rs(model, &stub_manager);
            let update_req_path = requests_dir.join(format!("update_{snake}_request.rs"));
            fs::write(&update_req_path, update_req_rs)?;
            generated.push(update_req_path);
            request_mod_lines.push(format!(
                "pub mod update_{snake}_request;\npub use update_{snake}_request::*;"
            ));

            let res_rs = codegen::rust::generate_resource_rs(model, &stub_manager, false);
            let res_path = resources_dir.join(format!("{snake}_resource.rs"));
            fs::write(&res_path, res_rs)?;
            generated.push(res_path);
            resource_mod_lines.push(format!(
                "pub mod {snake}_resource;\npub use {snake}_resource::*;"
            ));

            let repo_rs = codegen::rust::generate_repository_rs(model, &stub_manager, false);
            let repo_path = repositories_dir.join(format!("{snake}_repository.rs"));
            fs::write(&repo_path, repo_rs)?;
            generated.push(repo_path);
            repo_mod_lines.push(format!(
                "pub mod {snake}_repository;\npub use {snake}_repository::*;"
            ));

            let ctrl_rs = codegen::rust::generate_controller_rs(model, &stub_manager, false);
            let ctrl_path = controllers_dir.join(format!("{snake}_controller.rs"));
            fs::write(&ctrl_path, ctrl_rs)?;
            generated.push(ctrl_path);
            controller_mod_lines.push(format!(
                "pub mod {snake}_controller;\npub use {snake}_controller::*;"
            ));

            if options.factories {
                let factory_rs = codegen::factory::generate_factory_rs(model, &schema.enums);
                let factory_path = factories_dir.join(format!("{snake}_factory.rs"));
                fs::write(&factory_path, factory_rs)?;
                generated.push(factory_path);
                factory_mod_lines.push(format!(
                    "pub mod {snake}_factory;\npub use {snake}_factory::*;"
                ));
            }
        }

        let models_mod_path = models_dir.join("mod.rs");
        fs::write(
            &models_mod_path,
            format!(
                "//! Auto-generated domain models and enums.\n\n{}\n",
                model_mod_lines.join("\n\n")
            ),
        )?;
        generated.push(models_mod_path);

        let requests_mod_path = requests_dir.join("mod.rs");
        fs::write(
            &requests_mod_path,
            format!(
                "//! Auto-generated FormRequest DTOs.\n\n{}\n",
                request_mod_lines.join("\n\n")
            ),
        )?;
        generated.push(requests_mod_path);

        let resources_mod_path = resources_dir.join("mod.rs");
        fs::write(
            &resources_mod_path,
            format!(
                "//! Auto-generated API resources.\n\n{}\n",
                resource_mod_lines.join("\n\n")
            ),
        )?;
        generated.push(resources_mod_path);

        let repositories_mod_path = repositories_dir.join("mod.rs");
        fs::write(
            &repositories_mod_path,
            format!(
                "//! Auto-generated typed repositories.\n\n{}\n",
                repo_mod_lines.join("\n\n")
            ),
        )?;
        generated.push(repositories_mod_path);

        let controllers_mod_path = controllers_dir.join("mod.rs");
        fs::write(
            &controllers_mod_path,
            format!(
                "//! Auto-generated RESTful controllers.\n\n{}\n",
                controller_mod_lines.join("\n\n")
            ),
        )?;
        generated.push(controllers_mod_path);

        let http_mod_path = project_root.join("src/http/mod.rs");
        fs::write(
        &http_mod_path,
        "//! Auto-generated HTTP controllers and FormRequest DTOs.\n\npub mod controllers;\npub mod requests;\n",
    )?;
        generated.push(http_mod_path);

        if options.factories && !factory_mod_lines.is_empty() {
            let factories_mod_path = factories_dir.join("mod.rs");
            fs::write(
                &factories_mod_path,
                format!(
                    "//! Auto-generated Model factories.\n\n{}\n",
                    factory_mod_lines.join("\n\n")
                ),
            )?;
            generated.push(factories_mod_path);
        }

        let main_rs = project_root.join("src/main.rs");
        if main_rs.exists() {
            if let Ok(mut src) = fs::read_to_string(&main_rs) {
                let mut mods = vec!["models", "repositories", "resources", "http"];
                if options.factories && !factory_mod_lines.is_empty() {
                    mods.push("factories");
                }
                let mut added = Vec::new();
                for m in mods {
                    let decl = format!("mod {m};");
                    let pub_decl = format!("pub mod {m};");
                    if !src.contains(&decl) && !src.contains(&pub_decl) {
                        added.push(decl);
                    }
                }
                if !added.is_empty() {
                    src = format!("{}\n{}", added.join("\n"), src);
                    let _ = fs::write(&main_rs, src);
                }
            }
        }
    }

    if !options.sql_migrations {
        let mod_rs = codegen::blueprint::write_migrations_mod_rs(&migrations_dir)?;
        generated.push(mod_rs);
        let _ = codegen::blueprint::ensure_migrations_mounted_in_lib_rs(project_root)?;
    }

    if should_generate_frontend {
        for model in &schema.models {
            let snake = codegen::rust::to_snake(&model.name);
            let pages_dir = project_root.join(format!("web/pages/{}", model.name));
            let types_dir = project_root.join("web/types");
            fs::create_dir_all(&pages_dir)?;
            fs::create_dir_all(&types_dir)?;

            let ts_types = codegen::vue::generate_ts_types(model, &schema.enums, &stub_manager);
            let ts_path = types_dir.join(format!("{snake}.ts"));
            fs::write(&ts_path, ts_types)?;
            generated.push(ts_path);

            if use_react {
                let index_tsx = codegen::react::generate_react_index(model);
                let index_path = pages_dir.join("Index.tsx");
                fs::write(&index_path, index_tsx)?;
                generated.push(index_path);

                let show_tsx = codegen::react::generate_react_show(model);
                let show_path = pages_dir.join("Show.tsx");
                fs::write(&show_path, show_tsx)?;
                generated.push(show_path);

                let form_tsx = codegen::react::generate_react_form(model, &schema.enums);
                let form_path = pages_dir.join("Form.tsx");
                fs::write(&form_path, form_tsx)?;
                generated.push(form_path);
            } else if use_svelte {
                let index_svelte = codegen::svelte::generate_svelte_index(model);
                let index_path = pages_dir.join("Index.svelte");
                fs::write(&index_path, index_svelte)?;
                generated.push(index_path);

                let show_svelte = codegen::svelte::generate_svelte_show(model);
                let show_path = pages_dir.join("Show.svelte");
                fs::write(&show_path, show_svelte)?;
                generated.push(show_path);

                let form_svelte = codegen::svelte::generate_svelte_form(model);
                let form_path = pages_dir.join("Form.svelte");
                fs::write(&form_path, form_svelte)?;
                generated.push(form_path);
            } else {
                let index_vue = codegen::vue::generate_vue_index(model, &stub_manager);
                let index_path = pages_dir.join("Index.vue");
                fs::write(&index_path, index_vue)?;
                generated.push(index_path);

                let show_vue = codegen::vue::generate_vue_show(model, &stub_manager);
                let show_path = pages_dir.join("Show.vue");
                fs::write(&show_path, show_vue)?;
                generated.push(show_path);

                let form_vue = codegen::vue::generate_vue_form(model, &schema.enums, &stub_manager);
                let form_path = pages_dir.join("Form.vue");
                fs::write(&form_path, form_vue)?;
                generated.push(form_path);
            }
        }
    }

    if options.flutter || is_flutter_project(project_root) {
        let flutter_base = if project_root.join("mobile/pubspec.yaml").exists() {
            project_root.join("mobile/lib")
        } else if project_root.join("flutter/pubspec.yaml").exists() {
            project_root.join("flutter/lib")
        } else if project_root.join("pubspec.yaml").exists() {
            project_root.join("lib")
        } else {
            project_root.join("mobile/lib")
        };

        let flutter_core_dir = flutter_base.join("core");
        let flutter_models_dir = flutter_base.join("models");
        let flutter_services_dir = flutter_base.join("services");
        let flutter_screens_dir = flutter_base.join("screens");

        fs::create_dir_all(&flutter_core_dir)?;
        fs::create_dir_all(&flutter_models_dir)?;
        fs::create_dir_all(&flutter_services_dir)?;
        fs::create_dir_all(&flutter_screens_dir)?;

        let app_name = project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Syathir");

        let api_client_path = flutter_core_dir.join("api_client.dart");
        fs::write(
            &api_client_path,
            codegen::flutter::generate_dart_api_client(app_name),
        )?;
        generated.push(api_client_path);

        let token_storage_path = flutter_core_dir.join("token_storage.dart");
        fs::write(
            &token_storage_path,
            codegen::flutter::generate_dart_token_storage(),
        )?;
        generated.push(token_storage_path);

        let auth_state_path = flutter_core_dir.join("auth_state.dart");
        fs::write(
            &auth_state_path,
            codegen::flutter::generate_dart_auth_state(),
        )?;
        generated.push(auth_state_path);

        for enum_def in &schema.enums {
            let snake = codegen::rust::to_snake(&enum_def.name);
            let code = codegen::flutter::generate_dart_enum(enum_def);
            let path = flutter_models_dir.join(format!("{snake}_enum.dart"));
            fs::write(&path, code)?;
            generated.push(path);
        }

        for model in &schema.models {
            let snake = codegen::rust::to_snake(&model.name);

            let model_code = codegen::flutter::generate_dart_model(model);
            let model_path = flutter_models_dir.join(format!("{snake}.dart"));
            fs::write(&model_path, model_code)?;
            generated.push(model_path);

            let service_code = codegen::flutter::generate_dart_service(model);
            let service_path = flutter_services_dir.join(format!("{snake}_service.dart"));
            fs::write(&service_path, service_code)?;
            generated.push(service_path);

            let screen_code = codegen::flutter::generate_flutter_screen(model);
            let screen_path = flutter_screens_dir.join(format!("{snake}_list_screen.dart"));
            fs::write(&screen_path, screen_code)?;
            generated.push(screen_path);
        }
    }

    // Generate an idempotent SQL seeder under `db/seeders/` (executed by `syathir db seed`
    // and `syathir db setup`) if no seeder exists yet.
    if !ordered_models.is_empty() {
        let seeders_dir = project_root.join("db/seeders");
        fs::create_dir_all(&seeders_dir)?;
        let initial_seeder = seeders_dir.join("0001_initial_seed.sql");
        if !initial_seeder.exists() {
            let mut perms = Vec::new();
            for model in &ordered_models {
                let plural = codegen::sql::to_snake_plural(&model.name);
                for action in ["read", "create", "update", "delete"] {
                    perms.push(format!("--   {plural}:{action}"));
                }
            }
            let seeder_sql = format!(
                "-- seeder: 0001_initial_seed\n\
                 -- Run with: syathir db seed (or syathir db setup)\n\
                 -- Create the first Argon2id admin account with: syathir auth create-admin\n\
                 --\n\
                 -- Generated RBAC permissions for your schema models:\n\
                 {}\n\
                 SELECT 1;\n",
                perms.join("\n")
            );
            fs::write(&initial_seeder, seeder_sql)?;
            generated.push(initial_seeder);
        }
    }

    Ok(generated)
}

fn list_existing_migration_names(migrations_dir: &Path) -> std::collections::HashSet<String> {
    fs::read_dir(migrations_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

fn has_existing_table_migration(
    existing: &std::collections::HashSet<String>,
    plural: &str,
) -> bool {
    let rs_suffix = format!("_create_{plural}_table.rs");
    let sql_suffix = format!("_create_{plural}_table.sql");
    existing
        .iter()
        .any(|s| s.ends_with(&rs_suffix) || s.ends_with(&sql_suffix))
}

fn any_package_json_contains(project_root: &Path, needles: &[&str]) -> bool {
    for rel in ["package.json", "web/package.json"] {
        let pkg_path = project_root.join(rel);
        if let Ok(content) = fs::read_to_string(pkg_path) {
            let lower = content.to_ascii_lowercase();
            if needles.iter().any(|needle| lower.contains(needle)) {
                return true;
            }
        }
    }
    false
}

pub fn is_svelte_project(project_root: &Path) -> bool {
    any_package_json_contains(project_root, &["\"svelte\"", "@inertiajs/svelte"])
}

pub fn is_react_project(project_root: &Path) -> bool {
    any_package_json_contains(project_root, &["\"react\"", "@inertiajs/react"])
}

pub fn is_flutter_project(project_root: &Path) -> bool {
    project_root.join("pubspec.yaml").exists()
        || project_root.join("mobile/pubspec.yaml").exists()
        || project_root.join("flutter/pubspec.yaml").exists()
}

pub fn export_openapi_spec(
    schema_path: &Path,
    title: &str,
    version: &str,
) -> Result<serde_json::Value> {
    let schema = check_schema(schema_path)?;
    Ok(codegen::openapi::generate_openapi_spec(
        &schema, title, version,
    ))
}

pub fn generate_migration_diff(
    schema_path: &Path,
    project_root: &Path,
    migration_name: Option<&str>,
    dialect_name: &str,
) -> Result<(PathBuf, SchemaDiff)> {
    let new_schema = check_schema(schema_path)?;

    let lock_path = project_root.join(".syathir.lock");
    let old_schema: Schema = if lock_path.exists() {
        let lock_data = fs::read_to_string(&lock_path)
            .with_context(|| format!("reading lock file {}", lock_path.display()))?;
        serde_json::from_str(&lock_data).with_context(|| {
            format!(
                "Corrupted `.syathir.lock` at {}: invalid JSON. Refusing to fallback to empty schema to prevent destructive migrations. Please restore from git or delete lockfile if intentionally resetting.",
                lock_path.display()
            )
        })?
    } else {
        Schema::default()
    };

    let schema_diff = diff::diff_schemas(&old_schema, &new_schema);
    if schema_diff.is_empty() {
        bail!("No schema changes detected compared to `.syathir.lock`.");
    }

    let dialect: Box<dyn SqlDialect> = match dialect_name.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" | "pg" => Box::new(PostgresDialect),
        "mysql" | "mariadb" => Box::new(MySqlDialect),
        _ => Box::new(SqliteDialect),
    };

    let name =
        migration_name.map_or_else(|| "schema_evolution".to_string(), codegen::rust::to_snake);
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        bail!(
            "Invalid migration name `{name}`: only ASCII alphanumeric, `_`, and `-` characters are allowed"
        );
    }
    let sql =
        codegen::migration::generate_diff_migration_sql(&schema_diff, &name, dialect.as_ref());

    if !codegen::migration::has_executable_ddl(&sql) {
        bail!(
            "Schema changes were detected compared to `.syathir.lock`, but no executable DDL statements could be generated for dialect `{}` (refusing to write an empty migration or advance `.syathir.lock`).",
            dialect.name()
        );
    }

    let migrations_dir = project_root.join("db/migrations");
    fs::create_dir_all(&migrations_dir)?;

    let stamp = chrono::Utc::now().format("%Y_%m_%d_%H%M%S");
    let file_name = format!("{stamp}_{name}.sql");
    let file_path = migrations_dir.join(&file_name);

    fs::write(&file_path, sql)?;

    let serialized = serde_json::to_string_pretty(&new_schema)?;
    fs::write(&lock_path, serialized)?;

    Ok((file_path, schema_diff))
}

/// Topologically orders models so referenced parent tables are created before
/// child tables that declare foreign keys pointing to them (Kahn's algorithm).
/// Self-references are ignored and any cyclic remainder preserves declaration order.
fn order_models_by_fk(models: &[ir::Model]) -> Vec<&ir::Model> {
    use std::collections::{HashMap, HashSet, VecDeque};

    let n = models.len();
    let name_to_idx: HashMap<&str, usize> = models
        .iter()
        .enumerate()
        .map(|(i, m)| (m.name.as_str(), i))
        .collect();

    let mut indegree = vec![0usize; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];

    for (child_idx, model) in models.iter().enumerate() {
        let mut seen_parents = HashSet::new();
        for field in &model.fields {
            if let Some(ref fk) = field.foreign_key {
                if let Some(&parent_idx) = name_to_idx.get(fk.target_model_name.as_str()) {
                    if parent_idx != child_idx && seen_parents.insert(parent_idx) {
                        dependents[parent_idx].push(child_idx);
                        indegree[child_idx] += 1;
                    }
                }
            }
        }
    }

    let mut queue: VecDeque<usize> = indegree
        .iter()
        .enumerate()
        .filter_map(|(i, &deg)| (deg == 0).then_some(i))
        .collect();
    let mut ordered_indices = Vec::with_capacity(n);
    let mut emitted = vec![false; n];

    while let Some(idx) = queue.pop_front() {
        ordered_indices.push(idx);
        emitted[idx] = true;
        for &child in &dependents[idx] {
            indegree[child] -= 1;
            if indegree[child] == 0 {
                queue.push_back(child);
            }
        }
    }

    // Fallback for any mutually-cyclic tables: append in original declaration order.
    for (idx, &done) in emitted.iter().enumerate() {
        if !done {
            ordered_indices.push(idx);
        }
    }

    ordered_indices.into_iter().map(|i| &models[i]).collect()
}
