//! `.syathir` Schema DSL compiler & code generator.
//!
//! Pipeline:
//!   `schema.syathir` -> Lexer -> Parser -> AST -> Resolver & Validator -> Semantic IR -> Codegen (SQL & Rust)

pub mod ast;
pub mod codegen;
pub mod diff;
pub mod error;
pub mod ir;
pub mod lexer;
pub mod parser;
pub mod stubs;
pub mod symbols;
pub mod validate;

#[cfg(test)]
pub mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use codegen::sql::{PostgresDialect, SqlDialect, SqliteDialect};
use diff::SchemaDiff;
use ir::Schema;
use stubs::StubManager;

/// Configuration options for the Syathir schema code generator.
#[derive(Debug, Clone)]
pub struct GeneratorOptions {
    pub dialect: String,
    pub inertia: bool,
    pub factories: bool,
    pub api_only: bool,
    pub modular: bool,
    pub flutter: bool,
    pub stubs_dir: Option<PathBuf>,
}

impl Default for GeneratorOptions {
    fn default() -> Self {
        Self {
            dialect: "postgres".to_string(),
            inertia: false,
            factories: true,
            api_only: false,
            modular: false,
            flutter: false,
            stubs_dir: None,
        }
    }
}

/// Check a schema file for syntactic and semantic correctness, producing a validated Semantic IR.
pub fn check_schema(schema_path: &Path) -> Result<Schema> {
    if !schema_path.exists() {
        bail!("Schema file not found at {}", schema_path.display());
    }

    let content = fs::read_to_string(schema_path)
        .with_context(|| format!("reading schema {}", schema_path.display()))?;

    let file_str = schema_path.display().to_string();

    // 1. Parse syntax into AST
    let ast = parser::parse_str(&content).map_err(|diag| {
        let rendered = diag.with_file(&file_str).render(&content);
        anyhow::anyhow!("Syntax Error:\n{rendered}")
    })?;

    // 2. Resolve identifiers and validate semantics into Semantic IR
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

/// Generate models, migrations, DTOs, resources, controllers, and optional frontend pages using [`GeneratorOptions`].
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
        _ => Box::new(SqliteDialect),
    };

    let mut generated = Vec::new();
    let migrations_dir = project_root.join("database/migrations");
    fs::create_dir_all(&migrations_dir)?;

    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");

    let stub_manager = StubManager::new(project_root, options.stubs_dir.clone());
    let should_generate_frontend = options.inertia && !options.api_only;
    let use_svelte = is_svelte_project(project_root);
    let use_react = is_react_project(project_root);

    if options.modular {
        let modules_dir = project_root.join("src/modules");
        fs::create_dir_all(&modules_dir)?;
        let mut module_mod_lines = Vec::new();

        if !schema.enums.is_empty() {
            let mut enum_blocks = Vec::new();
            for enum_def in &schema.enums {
                let variants = enum_def
                    .variants
                    .iter()
                    .map(|v| format!("    {v},"))
                    .collect::<Vec<_>>()
                    .join("\n");
                enum_blocks.push(format!(
                    "#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]\npub enum {} {{\n{variants}\n}}",
                    enum_def.name
                ));
            }
            let enums_path = modules_dir.join("enums.rs");
            fs::write(
                &enums_path,
                format!(
                    "//! Shared domain enums generated from `schema.syathir`.\n#![allow(dead_code)]\n\nuse serde::{{Deserialize, Serialize}};\n\n{}\n",
                    enum_blocks.join("\n\n")
                ),
            )?;
            generated.push(enums_path);
            module_mod_lines.push("pub mod enums;".to_string());
        }

        for model in &schema.models {
            let snake = codegen::rust::to_snake(&model.name);
            let plural = codegen::sql::to_snake_plural(&model.name);
            let domain_dir = modules_dir.join(&snake);
            fs::create_dir_all(&domain_dir)?;

            // 1. SQL migration
            let sql = codegen::sql::generate_migration_sql(model, dialect.as_ref());
            let mig_path = migrations_dir.join(format!("{stamp}_create_{plural}_table.sql"));
            fs::write(&mig_path, sql)?;
            generated.push(mig_path);

            // 2. models.rs
            let model_rs = codegen::rust::generate_model_rs(model, &stub_manager, true);
            let model_path = domain_dir.join("models.rs");
            fs::write(&model_path, model_rs)?;
            generated.push(model_path);

            // 3. requests.rs
            let req_content = codegen::rust::generate_combined_requests_rs(model, &stub_manager);
            let req_path = domain_dir.join("requests.rs");
            fs::write(&req_path, req_content)?;
            generated.push(req_path);

            // 4. resources.rs
            let res_rs = codegen::rust::generate_resource_rs(model, &stub_manager, true);
            let res_path = domain_dir.join("resources.rs");
            fs::write(&res_path, res_rs)?;
            generated.push(res_path);

            // 5. controllers.rs
            let ctrl_rs = codegen::rust::generate_controller_rs(model, &stub_manager, true);
            let ctrl_path = domain_dir.join("controllers.rs");
            fs::write(&ctrl_path, ctrl_rs)?;
            generated.push(ctrl_path);

            // 6. mod.rs (Module descriptor)
            let mod_rs = codegen::rust::generate_module_rs(model, &stub_manager);
            let mod_path = domain_dir.join("mod.rs");
            let mod_content = format!(
                "#![allow(unused_imports, dead_code)]\n\npub mod controllers;\npub mod models;\npub mod requests;\npub mod resources;\n\n{mod_rs}\n"
            );
            fs::write(&mod_path, mod_content)?;
            generated.push(mod_path);

            module_mod_lines.push(format!(
                "pub mod {snake};\npub use {snake}::{}Module;",
                model.name
            ));

            // 7. Frontend (Vue 3, Svelte 5, or React)
            if should_generate_frontend {
                let pages_dir = project_root.join(format!("resources/js/Pages/{}", model.name));
                let types_dir = project_root.join("resources/js/types");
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

                    let form_vue =
                        codegen::vue::generate_vue_form(model, &schema.enums, &stub_manager);
                    let form_path = pages_dir.join("Form.vue");
                    fs::write(&form_path, form_vue)?;
                    generated.push(form_path);
                }
            }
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
                    && !module_mod_lines.iter().any(|m| m.lines().any(|ml| ml.trim() == t))
            })
            .map(str::to_string)
            .collect();
        merged_lines.extend(module_mod_lines);
        fs::write(
            &modules_mod_path,
            format!(
                "//! Auto-generated domain modules.\n#![allow(unused_imports, dead_code)]\n\n{}\n",
                merged_lines.join("\n")
            ),
        )?;
        generated.push(modules_mod_path);

        return Ok(generated);
    }

    // Legacy flat MVC layout (`--flat`)
    let models_dir = project_root.join("src/models");
    let requests_dir = project_root.join("src/http/requests");
    let resources_dir = project_root.join("src/resources");
    let controllers_dir = project_root.join("src/http/controllers");
    let factories_dir = project_root.join("src/factories");

    fs::create_dir_all(&models_dir)?;
    fs::create_dir_all(&requests_dir)?;
    fs::create_dir_all(&resources_dir)?;
    fs::create_dir_all(&controllers_dir)?;
    if options.factories {
        fs::create_dir_all(&factories_dir)?;
    }

    let mut model_mod_lines = Vec::new();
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

    for model in &schema.models {
        let snake = codegen::rust::to_snake(&model.name);
        let plural = codegen::sql::to_snake_plural(&model.name);

        // 1. Generate SQL migration
        let sql = codegen::sql::generate_migration_sql(model, dialect.as_ref());
        let mig_path = migrations_dir.join(format!("{stamp}_create_{plural}_table.sql"));
        fs::write(&mig_path, sql)?;
        generated.push(mig_path);

        // 2. Generate Rust Model
        let model_rs = codegen::rust::generate_model_rs(model, &stub_manager, false);
        let model_path = models_dir.join(format!("{snake}.rs"));
        fs::write(&model_path, model_rs)?;
        generated.push(model_path);
        model_mod_lines.push(format!("pub mod {snake};\npub use {snake}::*;"));

        // 3. Generate Create FormRequest
        let create_req_rs = codegen::rust::generate_create_request_rs(model, &stub_manager);
        let create_req_path = requests_dir.join(format!("create_{snake}_request.rs"));
        fs::write(&create_req_path, create_req_rs)?;
        generated.push(create_req_path);
        request_mod_lines.push(format!(
            "pub mod create_{snake}_request;\npub use create_{snake}_request::*;"
        ));

        // 4. Generate Update FormRequest
        let update_req_rs = codegen::rust::generate_update_request_rs(model, &stub_manager);
        let update_req_path = requests_dir.join(format!("update_{snake}_request.rs"));
        fs::write(&update_req_path, update_req_rs)?;
        generated.push(update_req_path);
        request_mod_lines.push(format!(
            "pub mod update_{snake}_request;\npub use update_{snake}_request::*;"
        ));

        // 5. Generate Resource
        let res_rs = codegen::rust::generate_resource_rs(model, &stub_manager, false);
        let res_path = resources_dir.join(format!("{snake}_resource.rs"));
        fs::write(&res_path, res_rs)?;
        generated.push(res_path);
        resource_mod_lines.push(format!(
            "pub mod {snake}_resource;\npub use {snake}_resource::*;"
        ));

        // 6. Generate Controller
        let ctrl_rs = codegen::rust::generate_controller_rs(model, &stub_manager, false);
        let ctrl_path = controllers_dir.join(format!("{snake}_controller.rs"));
        fs::write(&ctrl_path, ctrl_rs)?;
        generated.push(ctrl_path);
        controller_mod_lines.push(format!(
            "pub mod {snake}_controller;\npub use {snake}_controller::*;"
        ));

        // 7. Generate Factory (if enabled)
        if options.factories {
            let factory_rs = codegen::factory::generate_factory_rs(model, &schema.enums);
            let factory_path = factories_dir.join(format!("{snake}_factory.rs"));
            fs::write(&factory_path, factory_rs)?;
            generated.push(factory_path);
            factory_mod_lines.push(format!(
                "pub mod {snake}_factory;\npub use {snake}_factory::*;"
            ));
        }

        // 8. Generate Inertia.js Vue 3 or Svelte 5 components (if enabled and not api-only)
        if should_generate_frontend {
            let pages_dir = project_root.join(format!("resources/js/Pages/{}", model.name));
            let types_dir = project_root.join("resources/js/types");
            fs::create_dir_all(&pages_dir)?;
            fs::create_dir_all(&types_dir)?;

            // Types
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
                // Index.vue
                let index_vue = codegen::vue::generate_vue_index(model, &stub_manager);
                let index_path = pages_dir.join("Index.vue");
                fs::write(&index_path, index_vue)?;
                generated.push(index_path);

                // Show.vue
                let show_vue = codegen::vue::generate_vue_show(model, &stub_manager);
                let show_path = pages_dir.join("Show.vue");
                fs::write(&show_path, show_vue)?;
                generated.push(show_path);

                // Form.vue
                let form_vue =
                    codegen::vue::generate_vue_form(model, &schema.enums, &stub_manager);
                let form_path = pages_dir.join("Form.vue");
                fs::write(&form_path, form_vue)?;
                generated.push(form_path);
            }
        }
    }

    // Auto-export mod.rs files
    let models_mod_path = models_dir.join("mod.rs");
    fs::write(
        &models_mod_path,
        format!(
            "//! Auto-generated domain models and enums.\n#![allow(unused_imports, dead_code)]\n\n{}\n",
            model_mod_lines.join("\n\n")
        ),
    )?;
    generated.push(models_mod_path);

    let requests_mod_path = requests_dir.join("mod.rs");
    fs::write(
        &requests_mod_path,
        format!(
            "//! Auto-generated FormRequest DTOs.\n#![allow(unused_imports, dead_code)]\n\n{}\n",
            request_mod_lines.join("\n\n")
        ),
    )?;
    generated.push(requests_mod_path);

    let resources_mod_path = resources_dir.join("mod.rs");
    fs::write(
        &resources_mod_path,
        format!(
            "//! Auto-generated API resources.\n#![allow(unused_imports, dead_code)]\n\n{}\n",
            resource_mod_lines.join("\n\n")
        ),
    )?;
    generated.push(resources_mod_path);

    let controllers_mod_path = controllers_dir.join("mod.rs");
    fs::write(
        &controllers_mod_path,
        format!(
            "//! Auto-generated RESTful controllers.\n#![allow(unused_imports, dead_code)]\n\n{}\n",
            controller_mod_lines.join("\n\n")
        ),
    )?;
    generated.push(controllers_mod_path);

    let http_mod_path = project_root.join("src/http/mod.rs");
    fs::write(
        &http_mod_path,
        "//! Auto-generated HTTP controllers and FormRequest DTOs.\n#![allow(unused_imports, dead_code)]\n\npub mod controllers;\npub mod requests;\n",
    )?;
    generated.push(http_mod_path);

    if options.factories && !factory_mod_lines.is_empty() {
        let factories_mod_path = factories_dir.join("mod.rs");
        fs::write(
            &factories_mod_path,
            format!(
                "//! Auto-generated Model factories.\n#![allow(unused_imports, dead_code)]\n\n{}\n",
                factory_mod_lines.join("\n\n")
            ),
        )?;
        generated.push(factories_mod_path);
    }

    // Optional Flutter / Dart code generation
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

        // Core Flutter architecture: ApiClient, TokenStorage, AuthState
        let app_name = project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Syathir");

        let api_client_path = flutter_core_dir.join("api_client.dart");
        fs::write(&api_client_path, codegen::flutter::generate_dart_api_client(app_name))?;
        generated.push(api_client_path);

        let token_storage_path = flutter_core_dir.join("token_storage.dart");
        fs::write(&token_storage_path, codegen::flutter::generate_dart_token_storage())?;
        generated.push(token_storage_path);

        let auth_state_path = flutter_core_dir.join("auth_state.dart");
        fs::write(&auth_state_path, codegen::flutter::generate_dart_auth_state())?;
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

            // 1. Dart model
            let model_code = codegen::flutter::generate_dart_model(model);
            let model_path = flutter_models_dir.join(format!("{snake}.dart"));
            fs::write(&model_path, model_code)?;
            generated.push(model_path);

            // 2. Dart API Service
            let service_code = codegen::flutter::generate_dart_service(model);
            let service_path = flutter_services_dir.join(format!("{snake}_service.dart"));
            fs::write(&service_path, service_code)?;
            generated.push(service_path);

            // 3. Flutter Material 3 Screen
            let screen_code = codegen::flutter::generate_flutter_screen(model);
            let screen_path = flutter_screens_dir.join(format!("{snake}_list_screen.dart"));
            fs::write(&screen_path, screen_code)?;
            generated.push(screen_path);
        }
    }

    Ok(generated)
}

/// Detect whether the target project uses Svelte (via `package.json` inspecting `"svelte"`).
pub fn is_svelte_project(project_root: &Path) -> bool {
    let pkg_path = project_root.join("package.json");
    if let Ok(content) = fs::read_to_string(pkg_path) {
        let lower = content.to_ascii_lowercase();
        lower.contains("\"svelte\"") || lower.contains("@inertiajs/svelte")
    } else {
        false
    }
}

/// Detect whether the target project uses React (via `package.json` inspecting `"react"`).
pub fn is_react_project(project_root: &Path) -> bool {
    let pkg_path = project_root.join("package.json");
    if let Ok(content) = fs::read_to_string(pkg_path) {
        let lower = content.to_ascii_lowercase();
        lower.contains("\"react\"") || lower.contains("@inertiajs/react")
    } else {
        false
    }
}

/// Detect whether the target project has a Flutter/Dart application (via `pubspec.yaml`).
pub fn is_flutter_project(project_root: &Path) -> bool {
    project_root.join("pubspec.yaml").exists()
        || project_root.join("mobile/pubspec.yaml").exists()
        || project_root.join("flutter/pubspec.yaml").exists()
}

/// Export OpenAPI 3.1 JSON specification from `schema.syathir`.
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

/// Generate incremental migration by diffing current schema against `.syathir.lock`.
/// Saves the new migration file to `migrations/` and updates `.syathir.lock`.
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
        _ => Box::new(SqliteDialect),
    };

    let migrations_dir = project_root.join("database/migrations");
    fs::create_dir_all(&migrations_dir)?;

    let name = migration_name
        .map(codegen::rust::to_snake)
        .unwrap_or_else(|| "schema_evolution".to_string());
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let file_name = format!("{stamp}_{name}.sql");
    let file_path = migrations_dir.join(&file_name);

    let sql =
        codegen::migration::generate_diff_migration_sql(&schema_diff, &name, dialect.as_ref());

    fs::write(&file_path, sql)?;

    // Update lock file with the new validated schema
    let serialized = serde_json::to_string_pretty(&new_schema)?;
    fs::write(&lock_path, serialized)?;

    Ok((file_path, schema_diff))
}
