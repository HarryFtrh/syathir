use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::super::ir::{Field, Model, ResolvedDefault, ResolvedType};
use super::rust::to_snake;
use super::sql::to_snake_plural;
use super::{is_model_scope_field, is_sensitive_secret_field};
use crate::commands::runtime::to_pascal;

/// Generates a Laravel-style Rust Blueprint migration for a schema [`Model`].
pub fn generate_blueprint_migration(model: &Model, all_models: &[Model], stamp: &str) -> String {
    let plural = to_snake_plural(&model.name);
    let struct_name = format!("Create{}Table", to_pascal(&plural));
    let mig_name = format!("{stamp}_create_{plural}_table");

    let mut up_blocks = Vec::new();
    let mut down_blocks = Vec::new();

    up_blocks.push(render_model_create_block(model, &plural));

    let pivot_tables = render_m2m_pivot_blocks(model, all_models, &plural);
    for (pivot_name, block) in pivot_tables {
        up_blocks.push(block);
        down_blocks.push(format!(
            "Schema::drop_if_exists({pivot_name:?}).run(db).await"
        ));
    }

    down_blocks.push(format!("Schema::drop_if_exists({plural:?}).run(db).await"));

    let up_body = join_async_stmts(&up_blocks, "        ");
    let down_body = join_async_stmts(&down_blocks, "        ");

    format!(
        "use syathir::prelude::*;\n\n\
migration!(\n\
    {struct_name},\n\
    {mig_name:?},\n\
    up(db) {{\n\
{up_body}\n\
    }},\n\
    down(db) {{\n\
{down_body}\n\
    }}\n\
);\n"
    )
}

/// Generates a standalone Laravel-style Rust Blueprint migration template for `syathir add migration`.
pub fn generate_empty_blueprint_migration(slug: &str, stamp: &str) -> String {
    let struct_name = {
        let p = to_pascal(slug);
        if p.is_empty() || p.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            format!("Migration{p}")
        } else {
            p
        }
    };
    let mig_name = format!("{stamp}_{slug}");

    let is_create =
        slug.starts_with("create_") && (slug.ends_with("_table") || slug.ends_with("_tables"));

    if is_create {
        let table_name = slug
            .strip_prefix("create_")
            .and_then(|s| {
                s.strip_suffix("_tables")
                    .or_else(|| s.strip_suffix("_table"))
            })
            .unwrap_or(slug);

        format!(
            "use syathir::prelude::*;\n\n\
migration!(\n\
    {struct_name},\n\
    {mig_name:?},\n\
    up(db) {{\n\
        Schema::create({table_name:?}, |t| {{\n\
            t.id();\n\
            t.timestamps();\n\
        }})\n\
        .run(db)\n\
        .await\n\
    }},\n\
    down(db) {{\n\
        Schema::drop_if_exists({table_name:?}).run(db).await\n\
    }}\n\
);\n"
        )
    } else {
        format!(
            "use syathir::prelude::*;\n\n\
migration!(\n\
    {struct_name},\n\
    {mig_name:?},\n\
    up(db) {{\n\
        let _ = db;\n\
        // Schema::table(\"table_name\", |t| {{\n\
        //     t.string(\"column_name\").nullable();\n\
        // }})\n\
        // .run(db)\n\
        // .await\n\
        Ok(())\n\
    }},\n\
    down(db) {{\n\
        let _ = db;\n\
        // Schema::table(\"table_name\", |t| {{\n\
        //     t.drop_column(\"column_name\");\n\
        // }})\n\
        // .run(db)\n\
        // .await\n\
        Ok(())\n\
    }}\n\
);\n"
        )
    }
}

/// Scans `migrations_dir` for all `*.rs` migration files (excluding `mod.rs`), sorts them
/// by filename, and regenerates `migrations_dir/mod.rs`.
pub fn write_migrations_mod_rs(migrations_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(migrations_dir)?;

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(migrations_dir)?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == "mod.rs" || !name.ends_with(".rs") {
            continue;
        }
        entries.push((name.to_string(), path));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut mod_decls = Vec::new();
    let mut registrations = Vec::new();
    let mut used_idents = HashSet::new();

    for (filename, path) in &entries {
        let stem = filename.trim_end_matches(".rs");
        let base_ident = format!("m_{}", sanitize_ident(stem));
        let mut mod_ident = base_ident.clone();
        let mut suffix = 2usize;
        while !used_idents.insert(mod_ident.clone()) {
            mod_ident = format!("{base_ident}_{suffix}");
            suffix += 1;
        }
        let content = fs::read_to_string(path).unwrap_or_default();
        let struct_name = extract_migration_struct(&content)
            .unwrap_or_else(|| derive_struct_name_from_filename(stem));

        mod_decls.push(format!("#[path = {filename:?}]\nmod {mod_ident};"));
        registrations.push((mod_ident, struct_name));
    }

    let mut out = String::from("//! Auto-generated Rust Blueprint migrations registry.\n\n");
    if !mod_decls.is_empty() {
        out.push_str(&mod_decls.join("\n"));
        out.push_str("\n\n");
    }
    out.push_str("use syathir::prelude::*;\n\n");

    out.push_str("pub fn migrator() -> RustMigrator {\n");
    if registrations.is_empty() {
        out.push_str("    RustMigrator::new()\n");
    } else {
        out.push_str("    RustMigrator::new()\n");
        for (mod_ident, struct_name) in &registrations {
            out.push_str(&format!("        .add({mod_ident}::{struct_name})\n"));
        }
    }
    out.push_str("}\n\n");

    out.push_str("pub fn all() -> Vec<Box<dyn Migration>> {\n");
    if registrations.is_empty() {
        out.push_str("    Vec::new()\n");
    } else {
        out.push_str("    vec![\n");
        for (mod_ident, struct_name) in &registrations {
            out.push_str(&format!("        Box::new({mod_ident}::{struct_name}),\n"));
        }
        out.push_str("    ]\n");
    }
    out.push_str("}\n");

    let mod_rs_path = migrations_dir.join("mod.rs");
    fs::write(&mod_rs_path, out)?;
    Ok(mod_rs_path)
}

/// Ensures `src/lib.rs` mounts `db/migrations/mod.rs` as `pub mod migrations;`.
/// Returns `Ok(true)` if `src/lib.rs` was modified, `Ok(false)` if unchanged or absent.
pub fn ensure_migrations_mounted_in_lib_rs(project_root: &Path) -> Result<bool> {
    let lib_rs = project_root.join("src/lib.rs");
    if !lib_rs.exists() {
        return Ok(false);
    }

    let content = fs::read_to_string(&lib_rs)?;
    if content.contains("mod migrations;") {
        return Ok(false);
    }

    let mount_block = "#[path = \"../db/migrations/mod.rs\"]\npub mod migrations;\n";
    let updated = if content.ends_with('\n') || content.is_empty() {
        format!("{content}{mount_block}")
    } else {
        format!("{content}\n{mount_block}")
    };
    fs::write(&lib_rs, updated)?;
    Ok(true)
}

fn render_model_create_block(model: &Model, table_name: &str) -> String {
    let is_composite = model.primary_keys.len() > 1;
    let has_timestamps_pair = has_standard_timestamps(model);
    let has_soft_deletes = has_standard_soft_delete(model);

    let mut lines = Vec::new();
    let mut checks = Vec::new();

    for field in &model.fields {
        if has_timestamps_pair && (field.name == "created_at" || field.name == "updated_at") {
            continue;
        }
        if has_soft_deletes && field.name == "deleted_at" {
            continue;
        }

        let is_pk_field = model.primary_keys.contains(&field.name) || field.is_primary;
        lines.push(render_field_stmt(model, field, is_composite, is_pk_field));

        if let Some(check_expr) = &field.check_expr {
            let chk_name = format!("chk_{table_name}_{}", field.name);
            checks.push(format!("t.check({chk_name:?}, {check_expr:?});"));
        }
        if let ResolvedType::Enum { variants, .. } = &field.field_type {
            if !variants.is_empty() {
                let quoted: Vec<String> = variants
                    .iter()
                    .map(|v| format!("'{}'", v.replace('\'', "''")))
                    .collect();
                let chk_name = format!("chk_{table_name}_{}_enum", field.name);
                let expr = format!("{} IN ({})", field.name, quoted.join(", "));
                checks.push(format!("t.check({chk_name:?}, {expr:?});"));
            }
        }
    }

    if has_timestamps_pair {
        lines.push("t.timestamps();".to_string());
    }
    if has_soft_deletes {
        lines.push("t.soft_deletes();".to_string());
    }

    for rls_line in render_rls_lines(model) {
        lines.push(rls_line);
    }

    if is_composite {
        let cols = format_str_slice(&model.primary_keys);
        lines.push(format!("t.unique_index(&[{cols}]);"));
    }

    for u_cols in &model.composite_uniques {
        let cols = format_str_slice(u_cols);
        lines.push(format!("t.unique_index(&[{cols}]);"));
    }

    for idx_cols in &model.composite_indexes {
        let cols = format_str_slice(idx_cols);
        lines.push(format!("t.index(&[{cols}]);"));
    }

    lines.extend(checks);

    let body = lines
        .into_iter()
        .map(|l| format!("            {l}"))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        "Schema::create({table_name:?}, |t| {{\n\
{body}\n\
        }})\n\
        .run(db)\n\
        .await"
    )
}

fn render_field_stmt(
    model: &Model,
    field: &Field,
    is_composite: bool,
    is_pk_field: bool,
) -> String {
    let name = &field.name;

    if matches!(field.field_type, ResolvedType::Id)
        && field.is_primary
        && !is_composite
        && field.is_autoincrement
    {
        return if name == "id" {
            "t.id();".to_string()
        } else {
            format!("t.big_increments({name:?});")
        };
    }

    let mut stmt = match &field.field_type {
        ResolvedType::Id => format!("t.big_integer({name:?})"),
        ResolvedType::Uuid => format!("t.uuid({name:?})"),
        ResolvedType::String(Some(len)) if *len != 255 => {
            format!("t.string_len({name:?}, {len})")
        }
        ResolvedType::String(_) => format!("t.string({name:?})"),
        ResolvedType::Text => format!("t.text({name:?})"),
        ResolvedType::Int => format!("t.integer({name:?})"),
        ResolvedType::BigInt => {
            if field.foreign_key.is_some() {
                format!("t.foreign_id({name:?})")
            } else {
                format!("t.big_integer({name:?})")
            }
        }
        ResolvedType::Decimal(prec) => {
            let (p, s) = prec.unwrap_or((12, 2));
            format!("t.decimal({name:?}, {p}, {s})")
        }
        ResolvedType::Double => format!("t.float({name:?})"),
        ResolvedType::Boolean => format!("t.boolean({name:?})"),
        ResolvedType::DateTime => format!("t.timestamp({name:?})"),
        ResolvedType::Json => format!("t.json({name:?})"),
        ResolvedType::Bytes => format!("t.binary({name:?})"),
        ResolvedType::Enum { .. } => format!("t.string_len({name:?}, 50)"),
    };

    if field.is_primary && !is_composite {
        stmt.push_str(".primary()");
    } else if field.optional && !is_pk_field {
        stmt.push_str(".nullable()");
    }

    if field.is_unique && !field.is_primary && !is_composite {
        stmt.push_str(".unique()");
    }

    if (field.is_indexed || field.scope.is_some() || is_model_scope_field(model, field))
        && !is_pk_field
        && !field.is_unique
    {
        stmt.push_str(".index()");
    }

    if let Some(def_val) = &field.default_value {
        match def_val {
            ResolvedDefault::Now => stmt.push_str(".default_now()"),
            ResolvedDefault::Integer(i) => stmt.push_str(&format!(".default(\"{i}\")")),
            ResolvedDefault::Float(f) => stmt.push_str(&format!(".default(\"{f}\")")),
            ResolvedDefault::Boolean(b) => stmt.push_str(&format!(".default(\"{b}\")")),
            ResolvedDefault::String(s) => stmt.push_str(&format!(".default_str({s:?})")),
            ResolvedDefault::Null => {
                if !field.optional && !is_pk_field {
                    stmt.push_str(".nullable()");
                }
                stmt.push_str(".default(\"NULL\")");
            }
            ResolvedDefault::Uuid => {
                // Avoid PostgreSQL-only `gen_random_uuid()` in multi-dialect Blueprint defaults;
                // application code generates UUIDs in Rust.
            }
        }
    } else if !field.optional
        && !is_pk_field
        && is_sensitive_secret_field(&field.name)
        && matches!(
            field.field_type,
            ResolvedType::String(_) | ResolvedType::Text
        )
    {
        stmt.push_str(".default_str(\"\")");
    }

    if let Some(fk) = &field.foreign_key {
        let ref_table = to_snake_plural(&fk.target_model_name);
        if fk.target_field_name == "id" {
            stmt.push_str(&format!(".references({ref_table:?})"));
        } else {
            stmt.push_str(&format!(
                ".references_col({ref_table:?}, {:?})",
                fk.target_field_name
            ));
        }
        if let Some(on_delete) = &fk.on_delete {
            let norm = on_delete.trim().replace('_', " ").to_ascii_uppercase();
            match norm.as_str() {
                "CASCADE" => stmt.push_str(".cascade_delete()"),
                "SET NULL" => stmt.push_str(".null_on_delete()"),
                "RESTRICT" => stmt.push_str(".restrict_delete()"),
                _ => {}
            }
        }
    }

    stmt.push(';');
    stmt
}

fn render_rls_lines(model: &Model) -> Vec<String> {
    if !model.is_scoped() {
        return Vec::new();
    }

    let scoped = model.scoped_fields();
    if !scoped.is_empty() {
        return scoped
            .into_iter()
            .map(|f| {
                let scope_name = to_snake(f.scope.as_deref().unwrap_or("tenant"));
                if scope_name == "tenant" || scope_name == "tenant_id" {
                    format!("t.rls_tenant({:?});", f.name)
                } else {
                    format!("t.rls_scope({:?}, {:?});", f.name, scope_name)
                }
            })
            .collect();
    }

    let mut lines = Vec::new();
    let tenant_field = model
        .fields
        .iter()
        .find(|f| matches!(f.name.as_str(), "tenant_id" | "org_id" | "account_id"));
    match tenant_field {
        Some(tf) if tf.name == "tenant_id" => {
            lines.push("t.rls_tenant(\"tenant_id\");".to_string());
        }
        Some(tf) => lines.push(format!("t.rls_scope({:?}, {:?});", tf.name, tf.name)),
        None => lines.push("t.rls_tenant(\"tenant_id\");".to_string()),
    }

    if model.fields.iter().any(|f| f.name == "location_id") {
        lines.push("t.rls_scope(\"location_id\", \"location\");".to_string());
    }

    lines
}

fn render_m2m_pivot_blocks(
    model: &Model,
    all_models: &[Model],
    source_table: &str,
) -> Vec<(String, String)> {
    model
        .many_to_many
        .iter()
        .map(|m2m| {
            let pivot_name = m2m.pivot_table.clone().unwrap_or_else(|| {
                let mut parts = [
                    to_snake_plural(&model.name),
                    to_snake_plural(&m2m.target_model),
                ];
                parts.sort();
                parts.join("_")
            });
            let source_col = format!("{}_id", to_snake(&model.name));
            let target_col = format!("{}_id", to_snake(&m2m.target_model));
            let target_table = to_snake_plural(&m2m.target_model);
            let target_model = all_models.iter().find(|m| m.name == m2m.target_model);

            let (source_pk, source_ty) = resolve_pk_col_and_blueprint_fn(model);
            let (target_pk, target_ty) = target_model.map_or_else(
                || ("id".to_string(), "big_integer"),
                resolve_pk_col_and_blueprint_fn,
            );

            let is_scoped = model.is_scoped() || target_model.is_some_and(Model::is_scoped);

            let mut lines = Vec::new();
            let mut pk_cols = Vec::new();

            if is_scoped {
                let mut seen = HashSet::new();
                for m in [Some(model), target_model].into_iter().flatten() {
                    for sf in m.scoped_fields() {
                        if seen.insert(sf.name.clone()) {
                            let col_fn = blueprint_fn_for_type(&sf.field_type);
                            lines.push(format!("t.{col_fn}({:?}).index();", sf.name));
                            let scope_name = to_snake(sf.scope.as_deref().unwrap_or("tenant"));
                            if scope_name == "tenant" || scope_name == "tenant_id" {
                                lines.push(format!("t.rls_tenant({:?});", sf.name));
                            } else {
                                lines
                                    .push(format!("t.rls_scope({:?}, {:?});", sf.name, scope_name));
                            }
                            pk_cols.push(sf.name.clone());
                        }
                    }
                }
                if pk_cols.is_empty() {
                    lines.push("t.big_integer(\"tenant_id\").index();".to_string());
                    lines.push("t.rls_tenant(\"tenant_id\");".to_string());
                    pk_cols.push("tenant_id".to_string());
                }
            }

            let source_ref = if source_pk == "id" {
                format!(".references({source_table:?}).cascade_delete()")
            } else {
                format!(".references_col({source_table:?}, {source_pk:?}).cascade_delete()")
            };
            let target_ref = if target_pk == "id" {
                format!(".references({target_table:?}).cascade_delete()")
            } else {
                format!(".references_col({target_table:?}, {target_pk:?}).cascade_delete()")
            };

            lines.push(format!("t.{source_ty}({source_col:?}){source_ref};"));
            lines.push(format!("t.{target_ty}({target_col:?}){target_ref};"));
            pk_cols.push(source_col);
            pk_cols.push(target_col);

            let cols = format_str_slice(&pk_cols);
            lines.push(format!("t.unique_index(&[{cols}]);"));

            let body = lines
                .into_iter()
                .map(|l| format!("            {l}"))
                .collect::<Vec<_>>()
                .join("\n");

            let block = format!(
                "Schema::create({pivot_name:?}, |t| {{\n\
{body}\n\
        }})\n\
        .run(db)\n\
        .await"
            );
            (pivot_name, block)
        })
        .collect()
}

fn has_standard_timestamps(model: &Model) -> bool {
    let has_created = model.fields.iter().any(|f| {
        f.name == "created_at"
            && matches!(f.field_type, ResolvedType::DateTime)
            && !f.optional
            && !f.is_primary
            && !f.is_unique
            && !f.is_indexed
            && f.check_expr.is_none()
            && f.scope.is_none()
            && f.foreign_key.is_none()
    });
    let has_updated = model.fields.iter().any(|f| {
        f.name == "updated_at"
            && matches!(f.field_type, ResolvedType::DateTime)
            && !f.optional
            && !f.is_primary
            && !f.is_unique
            && !f.is_indexed
            && f.check_expr.is_none()
            && f.scope.is_none()
            && f.foreign_key.is_none()
    });
    has_created && has_updated
}

fn has_standard_soft_delete(model: &Model) -> bool {
    model.fields.iter().any(|f| {
        f.name == "deleted_at"
            && matches!(f.field_type, ResolvedType::DateTime)
            && f.optional
            && !f.is_primary
            && !f.is_unique
            && !f.is_indexed
            && f.check_expr.is_none()
            && f.scope.is_none()
            && f.foreign_key.is_none()
    })
}

fn resolve_pk_col_and_blueprint_fn(model: &Model) -> (String, &'static str) {
    let pk_field = model.primary_field().or_else(|| {
        model
            .primary_keys
            .first()
            .and_then(|pk_name| model.fields.iter().find(|f| &f.name == pk_name))
    });
    let Some(f) = pk_field else {
        return ("id".to_string(), "big_integer");
    };
    (f.name.clone(), blueprint_fn_for_type(&f.field_type))
}

fn blueprint_fn_for_type(ty: &ResolvedType) -> &'static str {
    match ty {
        ResolvedType::Uuid => "uuid",
        ResolvedType::String(_) => "string",
        ResolvedType::Int => "integer",
        _ => "big_integer",
    }
}

fn format_str_slice(cols: &[String]) -> String {
    cols.iter()
        .map(|c| format!("{c:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_async_stmts(blocks: &[String], indent: &str) -> String {
    let last_idx = blocks.len().saturating_sub(1);
    blocks
        .iter()
        .enumerate()
        .map(|(idx, block)| {
            let mut rendered = block
                .lines()
                .enumerate()
                .map(|(line_idx, line)| {
                    if line_idx == 0 {
                        format!("{indent}{line}")
                    } else {
                        line.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            if idx < last_idx {
                rendered.push_str("?;");
            }
            rendered
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sanitize_ident(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn extract_migration_struct(content: &str) -> Option<String> {
    let code_only: String = content
        .lines()
        .map(|line| line.split_once("//").map_or(line, |(code, _)| code))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(pos) = code_only.find("migration!(") {
        let rest = &code_only[pos + "migration!(".len()..];
        let trimmed = rest.trim_start();
        let ident: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !ident.is_empty() {
            return Some(ident);
        }
    }
    if let Some(pos) = code_only.find("pub struct ") {
        let rest = &code_only[pos + "pub struct ".len()..];
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !ident.is_empty() {
            return Some(ident);
        }
    }
    None
}

fn derive_struct_name_from_filename(stem: &str) -> String {
    let stripped = stem
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == '_')
        .trim_start_matches('_');
    let p = to_pascal(if stripped.is_empty() { stem } else { stripped });
    if p.is_empty() {
        "Migration".to_string()
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{
        generate_from_schema, is_react_project, is_svelte_project, parser, validate,
        GeneratorOptions,
    };

    #[test]
    fn blueprint_generates_tenant_rls_secret_default_timestamps_soft_deletes() {
        let src = r#"
            model User {
                id
                @tenant
                email string @unique
                name string(100)
                password string
                role string(64) @default("User")
                is_active boolean @default(true)
                @timestamps
                @softDeletes
                @unique(tenant_id, email)
                @index(tenant_id, role)
            }
        "#;
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();
        let code = generate_blueprint_migration(&ir.models[0], &ir.models, "2027_01_01_051200");

        assert!(code.contains("CreateUsersTable,"));
        assert!(code.contains("\"2027_01_01_051200_create_users_table\","));
        assert!(code.contains("Schema::create(\"users\", |t| {"));
        assert!(code.contains("t.id();"));
        assert!(code.contains("t.big_integer(\"tenant_id\").index();"));
        assert!(code.contains("t.rls_tenant(\"tenant_id\");"));
        assert!(code.contains("t.string(\"email\").unique();"));
        assert!(code.contains("t.string_len(\"name\", 100);"));
        assert!(code.contains("t.string(\"password\").default_str(\"\");"));
        assert!(code.contains("t.string_len(\"role\", 64).default_str(\"User\");"));
        assert!(code.contains("t.boolean(\"is_active\").default(\"true\");"));
        assert!(code.contains("t.timestamps();"));
        assert!(code.contains("t.soft_deletes();"));
        assert!(code.contains("t.unique_index(&[\"tenant_id\", \"email\"]);"));
        assert!(code.contains("t.index(&[\"tenant_id\", \"role\"]);"));
        assert!(code.contains("Schema::drop_if_exists(\"users\").run(db).await"));
    }

    #[test]
    fn blueprint_generates_custom_rls_scope_and_foreign_key() {
        let src = r#"
            scope organization
            model Organization {
                id id @primary @autoincrement
                name string(120)
            }
            model Project {
                id id @primary @autoincrement
                organization_id bigint @scope(organization) @references(Organization.id, on_delete="cascade")
                budget decimal(14, 2) @default(0)
                meta json?
                payload bytes?
            }
        "#;
        let ast = parser::parse_str(src).unwrap();
        let ir = validate::validate_schema(&ast).unwrap();
        let code = generate_blueprint_migration(&ir.models[1], &ir.models, "2027_01_01_051201");

        assert!(code.contains("t.foreign_id(\"organization_id\").index().references(\"organizations\").cascade_delete();"));
        assert!(code.contains("t.rls_scope(\"organization_id\", \"organization\");"));
        assert!(code.contains("t.decimal(\"budget\", 14, 2).default(\"0\");"));
        assert!(code.contains("t.json(\"meta\").nullable();"));
        assert!(code.contains("t.binary(\"payload\").nullable();"));
    }

    #[test]
    fn write_migrations_mod_rs_and_mount_in_lib_rs() {
        let dir = tempfile::tempdir().unwrap();
        let mig_dir = dir.path().join("db/migrations");
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&mig_dir).unwrap();
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("lib.rs"),
            "pub mod config;\npub mod modules;\n",
        )
        .unwrap();

        let mig1 = generate_empty_blueprint_migration("create_users_table", "2027_01_01_051200");
        let mig2 = generate_empty_blueprint_migration("create_orders_table", "2027_01_01_051201");
        fs::write(
            mig_dir.join("2027_01_01_051200_create_users_table.rs"),
            mig1,
        )
        .unwrap();
        fs::write(
            mig_dir.join("2027_01_01_051201_create_orders_table.rs"),
            mig2,
        )
        .unwrap();

        let mod_path = write_migrations_mod_rs(&mig_dir).unwrap();
        let mod_src = fs::read_to_string(&mod_path).unwrap();
        assert!(mod_src.contains("#[path = \"2027_01_01_051200_create_users_table.rs\"]"));
        assert!(mod_src.contains("#[path = \"2027_01_01_051201_create_orders_table.rs\"]"));
        assert!(mod_src.contains("pub fn migrator() -> RustMigrator"));
        assert!(mod_src.contains("pub fn all() -> Vec<Box<dyn Migration>>"));
        assert!(mod_src.contains("CreateUsersTable"));
        assert!(mod_src.contains("CreateOrdersTable"));

        assert!(ensure_migrations_mounted_in_lib_rs(dir.path()).unwrap());
        assert!(!ensure_migrations_mounted_in_lib_rs(dir.path()).unwrap());
        let lib_src = fs::read_to_string(src_dir.join("lib.rs")).unwrap();
        assert!(lib_src.contains("#[path = \"../db/migrations/mod.rs\"]\npub mod migrations;\n"));
    }

    #[test]
    fn generate_from_schema_defaults_to_blueprint_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let schema_path = dir.path().join("schema.syathir");
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "pub mod modules;\n").unwrap();
        fs::write(
            &schema_path,
            "model Product {\n    id\n    sku string(64) @unique\n    @timestamps\n}\n",
        )
        .unwrap();

        let opts = GeneratorOptions::default();
        generate_from_schema(&schema_path, dir.path(), &opts).unwrap();

        let rs_migs: Vec<_> = fs::read_dir(dir.path().join("db/migrations"))
            .unwrap()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.ends_with("_create_products_table.rs")
            })
            .collect();
        assert_eq!(rs_migs.len(), 1);
        assert!(dir.path().join("db/migrations/mod.rs").exists());

        // Re-running generate_from_schema must NOT create a duplicate migration!
        generate_from_schema(&schema_path, dir.path(), &opts).unwrap();
        let rs_migs_after: Vec<_> = fs::read_dir(dir.path().join("db/migrations"))
            .unwrap()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.ends_with("_create_products_table.rs")
            })
            .collect();
        assert_eq!(rs_migs_after.len(), 1);
    }

    #[test]
    fn vexa_web_package_json_detection_works() {
        let svelte_dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(svelte_dir.path().join("web")).unwrap();
        fs::write(
            svelte_dir.path().join("web/package.json"),
            r#"{"dependencies": {"svelte": "^5.0.0"}}"#,
        )
        .unwrap();
        assert!(is_svelte_project(svelte_dir.path()));
        assert!(!is_react_project(svelte_dir.path()));

        let react_dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(react_dir.path().join("web")).unwrap();
        fs::write(
            react_dir.path().join("web/package.json"),
            r#"{"dependencies": {"react": "^19.0.0"}}"#,
        )
        .unwrap();
        assert!(is_react_project(react_dir.path()));
        assert!(!is_svelte_project(react_dir.path()));
    }
}
