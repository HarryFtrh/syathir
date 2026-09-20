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

/// Parse, validate, and generate SQL migrations and Rust files from `schema.syathir`.
pub fn generate_from_schema(
    schema_path: &Path,
    project_root: &Path,
    dialect_name: &str,
) -> Result<Vec<PathBuf>> {
    let schema = check_schema(schema_path)?;

    if schema.models.is_empty() {
        bail!("No models found in {}", schema_path.display());
    }

    let dialect: Box<dyn SqlDialect> = match dialect_name.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" | "pg" => Box::new(PostgresDialect),
        _ => Box::new(SqliteDialect),
    };

    let mut generated = Vec::new();
    let migrations_dir = project_root.join("migrations");
    let models_dir = project_root.join("src/models");
    let requests_dir = project_root.join("src/http/requests");
    let resources_dir = project_root.join("src/resources");
    let controllers_dir = project_root.join("src/http/controllers");

    fs::create_dir_all(&migrations_dir)?;
    fs::create_dir_all(&models_dir)?;
    fs::create_dir_all(&requests_dir)?;
    fs::create_dir_all(&resources_dir)?;
    fs::create_dir_all(&controllers_dir)?;

    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");

    let mut model_mod_lines = Vec::new();
    let mut request_mod_lines = Vec::new();
    let mut resource_mod_lines = Vec::new();
    let mut controller_mod_lines = Vec::new();

    for enum_def in &schema.enums {
        let snake = codegen::rust::to_snake(&enum_def.name);
        let enum_rs = codegen::rust::generate_enum_rs(enum_def);
        let enum_path = models_dir.join(format!("{snake}.rs"));
        fs::write(&enum_path, enum_rs)?;
        generated.push(enum_path);

        model_mod_lines.push(format!("pub mod {snake};\npub use {snake}::*;"));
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
        let model_rs = codegen::rust::generate_model_rs(model);
        let model_path = models_dir.join(format!("{snake}.rs"));
        fs::write(&model_path, model_rs)?;
        generated.push(model_path);
        model_mod_lines.push(format!("pub mod {snake};\npub use {snake}::*;"));

        // 3. Generate Create FormRequest
        let create_req_rs = codegen::rust::generate_create_request_rs(model);
        let create_req_path = requests_dir.join(format!("create_{snake}_request.rs"));
        fs::write(&create_req_path, create_req_rs)?;
        generated.push(create_req_path);
        request_mod_lines.push(format!("pub mod create_{snake}_request;\npub use create_{snake}_request::*;"));

        // 4. Generate Update FormRequest
        let update_req_rs = codegen::rust::generate_update_request_rs(model);
        let update_req_path = requests_dir.join(format!("update_{snake}_request.rs"));
        fs::write(&update_req_path, update_req_rs)?;
        generated.push(update_req_path);
        request_mod_lines.push(format!("pub mod update_{snake}_request;\npub use update_{snake}_request::*;"));

        // 5. Generate Resource
        let res_rs = codegen::rust::generate_resource_rs(model);
        let res_path = resources_dir.join(format!("{snake}_resource.rs"));
        fs::write(&res_path, res_rs)?;
        generated.push(res_path);
        resource_mod_lines.push(format!("pub mod {snake}_resource;\npub use {snake}_resource::*;"));

        // 6. Generate Controller
        let ctrl_rs = codegen::rust::generate_controller_rs(model);
        let ctrl_path = controllers_dir.join(format!("{snake}_controller.rs"));
        fs::write(&ctrl_path, ctrl_rs)?;
        generated.push(ctrl_path);
        controller_mod_lines.push(format!("pub mod {snake}_controller;\npub use {snake}_controller::*;"));
    }

    // Auto-export mod.rs files
    let models_mod_path = models_dir.join("mod.rs");
    fs::write(&models_mod_path, format!("//! Auto-generated domain models and enums.\n\n{}\n", model_mod_lines.join("\n\n")))?;
    generated.push(models_mod_path);

    let requests_mod_path = requests_dir.join("mod.rs");
    fs::write(&requests_mod_path, format!("//! Auto-generated FormRequest DTOs.\n\n{}\n", request_mod_lines.join("\n\n")))?;
    generated.push(requests_mod_path);

    let resources_mod_path = resources_dir.join("mod.rs");
    fs::write(&resources_mod_path, format!("//! Auto-generated API resources.\n\n{}\n", resource_mod_lines.join("\n\n")))?;
    generated.push(resources_mod_path);

    let controllers_mod_path = controllers_dir.join("mod.rs");
    fs::write(&controllers_mod_path, format!("//! Auto-generated RESTful controllers.\n\n{}\n", controller_mod_lines.join("\n\n")))?;
    generated.push(controllers_mod_path);

    Ok(generated)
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
        serde_json::from_str(&lock_data).unwrap_or_default()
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

    let migrations_dir = project_root.join("migrations");
    fs::create_dir_all(&migrations_dir)?;

    let name = migration_name
        .map(codegen::rust::to_snake)
        .unwrap_or_else(|| "schema_evolution".to_string());
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    let file_name = format!("{stamp}_{name}.sql");
    let file_path = migrations_dir.join(&file_name);

    let sql = codegen::migration::generate_diff_migration_sql(
        &schema_diff,
        &name,
        dialect.as_ref(),
    );

    fs::write(&file_path, sql)?;

    // Update lock file with the new validated schema
    let serialized = serde_json::to_string_pretty(&new_schema)?;
    fs::write(&lock_path, serialized)?;

    Ok((file_path, schema_diff))
}
