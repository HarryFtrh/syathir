//! Laravel-style Rust migration (`Schema::create` + `Blueprint` + `RustMigrator`)
//! and idempotent seeder codegen from `schema.syathir`.

use super::super::ir::{Model, ResolvedDefault, ResolvedType};
use super::rust::to_snake;
use super::sql::to_snake_plural;

pub fn generate_rust_migration_rs(model: &Model, order_index: usize) -> String {
    let table_name = to_snake_plural(&model.name);
    let struct_name = format!("Create{}Table", plural_pascal(&model.name));
    let mig_name = format!("{:03}_create_{table_name}_table", order_index + 1);

    let has_timestamps = model.fields.iter().any(|f| f.name == "created_at")
        && model.fields.iter().any(|f| f.name == "updated_at");
    let has_soft_deletes = model.fields.iter().any(|f| f.name == "deleted_at");

    let mut lines = Vec::new();
    for field in &model.fields {
        if has_timestamps && (field.name == "created_at" || field.name == "updated_at") {
            continue;
        }
        if has_soft_deletes && field.name == "deleted_at" {
            continue;
        }

        let name = &field.name;
        if field.is_primary && matches!(field.field_type, ResolvedType::Id) && name == "id" {
            lines.push("            t.id();".to_string());
            continue;
        }

        let mut stmt = match &field.field_type {
            ResolvedType::Id => format!(r#"            t.big_increments("{name}")"#),
            ResolvedType::Int => format!(r#"            t.integer("{name}")"#),
            ResolvedType::BigInt => format!(r#"            t.big_integer("{name}")"#),
            ResolvedType::String(Some(len)) => {
                format!(r#"            t.string_len("{name}", {len})"#)
            }
            ResolvedType::String(None) => format!(r#"            t.string("{name}")"#),
            ResolvedType::Text => format!(r#"            t.text("{name}")"#),
            ResolvedType::Boolean => format!(r#"            t.boolean("{name}")"#),
            ResolvedType::Double => format!(r#"            t.float("{name}")"#),
            ResolvedType::Decimal(Some((p, s))) => {
                format!(r#"            t.decimal("{name}", {p}, {s})"#)
            }
            ResolvedType::Decimal(None) => format!(r#"            t.decimal("{name}", 18, 2)"#),
            ResolvedType::DateTime => format!(r#"            t.timestamp("{name}")"#),
            ResolvedType::Uuid => format!(r#"            t.uuid("{name}")"#),
            ResolvedType::Json => format!(r#"            t.json("{name}")"#),
            ResolvedType::Bytes => format!(r#"            t.binary("{name}")"#),
            ResolvedType::Enum { .. } => format!(r#"            t.string_len("{name}", 64)"#),
        };

        if field.is_primary {
            stmt.push_str(".primary()");
        }
        if field.optional {
            stmt.push_str(".nullable()");
        }
        if field.is_unique && !field.is_primary {
            stmt.push_str(".unique()");
        } else if (field.is_indexed || field.scope.is_some()) && !field.is_primary {
            stmt.push_str(".index()");
        }
        if let Some(def) = &field.default_value {
            match def {
                ResolvedDefault::Integer(v) => stmt.push_str(&format!(r#".default("{v}")"#)),
                ResolvedDefault::Float(v) => stmt.push_str(&format!(r#".default("{v}")"#)),
                ResolvedDefault::Boolean(v) => stmt.push_str(&format!(r#".default("{v}")"#)),
                ResolvedDefault::String(s) => {
                    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
                    stmt.push_str(&format!(r#".default_str("{escaped}")"#));
                }
                ResolvedDefault::Now => stmt.push_str(".default_now()"),
                ResolvedDefault::Null | ResolvedDefault::Uuid => {}
            }
        }
        stmt.push(';');
        lines.push(stmt);
    }

    if has_timestamps {
        lines.push("            t.timestamps();".to_string());
    }
    if has_soft_deletes {
        lines.push("            t.soft_deletes();".to_string());
    }

    let body = lines.join("\n");
    format!(
        r#"//! Auto-generated Laravel-style Rust migration for `{table_name}`.

use async_trait::async_trait;
use syathir::orm::{{Migration, Schema}};
use syathir::prelude::*;

pub struct {struct_name};

#[async_trait]
impl Migration for {struct_name} {{
    fn name(&self) -> &'static str {{
        "{mig_name}"
    }}

    async fn up(&self, db: &Db) -> Result<()> {{
        Schema::create("{table_name}", |t| {{
{body}
        }})
        .run(db)
        .await
    }}

    async fn down(&self, db: &Db) -> Result<()> {{
        Schema::drop_if_exists("{table_name}").run(db).await
    }}
}}
"#
    )
}

pub fn generate_rust_migrator_mod_rs(models: &[&Model]) -> String {
    let mut mod_decls = Vec::new();
    let mut adds = Vec::new();

    for (idx, model) in models.iter().enumerate() {
        let plural = to_snake_plural(&model.name);
        let mod_name = format!("m{:03}_create_{plural}_table", idx + 1);
        let struct_name = format!("Create{}Table", plural_pascal(&model.name));
        mod_decls.push(format!("mod {mod_name};"));
        adds.push(format!("        .add({mod_name}::{struct_name})"));
    }

    let mods = mod_decls.join("\n");
    let chain = adds.join("\n");
    format!(
        r"//! Auto-generated `RustMigrator` registry (`Schema::create` + `Blueprint`).
//!
//! Runs identically on PostgreSQL, SQLite, and MySQL with zero raw SQL.

{mods}

use syathir::orm::RustMigrator;

pub fn migrator() -> RustMigrator {{
    RustMigrator::new()
{chain}
}}
"
    )
}

pub fn generate_seeder_rs(models: &[&Model]) -> String {
    let user_model = models.iter().find(|m| m.name == "User");
    let has_user_tenant = user_model
        .is_some_and(|m| m.is_tenant_scoped || m.fields.iter().any(|f| f.name == "tenant_id"));
    let has_user_role = user_model.is_some_and(|m| m.fields.iter().any(|f| f.name == "role"));
    let has_user_active =
        user_model.is_some_and(|m| m.fields.iter().any(|f| f.name == "is_active"));
    let has_user_timestamps = user_model.is_some_and(|m| {
        m.fields.iter().any(|f| f.name == "created_at")
            && m.fields.iter().any(|f| f.name == "updated_at")
    });

    let user_seed_block = if user_model.is_some() {
        let mut fields = vec![
            r#"            ("email", "admin@example.com".to_string().into_param()),"#.to_string(),
            r#"            ("name", "System Admin".to_string().into_param()),"#.to_string(),
            r#"            ("password", password_hash.into_param()),"#.to_string(),
        ];
        if has_user_tenant {
            fields.insert(
                0,
                r#"            ("tenant_id", 1_i64.into_param()),"#.to_string(),
            );
        }
        if has_user_role {
            fields.push(r#"            ("role", "Admin".to_string().into_param()),"#.to_string());
        }
        if has_user_active {
            fields.push(r#"            ("is_active", true.into_param()),"#.to_string());
        }
        if has_user_timestamps {
            fields.push(r#"            ("created_at", now.clone().into_param()),"#.to_string());
            fields.push(r#"            ("updated_at", now.into_param()),"#.to_string());
        }
        let field_lines = fields.join("\n");
        let now_decl = if has_user_timestamps {
            "    let now = chrono::Utc::now().to_rfc3339();\n"
        } else {
            ""
        };
        format!(
            r#"    let existing = db
        .table("users")
        .where_eq("email", "admin@example.com")
        .count()
        .await?;
    if existing == 0 {{
        let initial_pw = std::env::var("ADMIN_INITIAL_PASSWORD")
            .unwrap_or_else(|_| "ChangeMe123!".to_string());
        let password_hash = hash_password_async(initial_pw).await?;
{now_decl}        db.table("users")
            .insert(&[
{field_lines}
            ])
            .await?;
    }}
"#
        )
    } else {
        "    let _ = db;\n".to_string()
    };

    let mut perm_lines = Vec::new();
    for m in models {
        let plural = to_snake_plural(&m.name);
        for action in ["read", "create", "update", "delete"] {
            perm_lines.push(format!(r#"        "{plural}:{action}","#));
        }
    }
    let perms = perm_lines.join("\n");

    format!(
        r"//! Auto-generated idempotent database seeder (`users` + resource permissions).

use syathir::prelude::*;

pub const DEFAULT_PERMISSIONS: &[&str] = &[
{perms}
];

/// Seeds the initial admin account (idempotent) without any raw SQL.
pub async fn seed_all(db: &Db) -> Result<()> {{
{user_seed_block}    Ok(())
}}
"
    )
}

fn plural_pascal(model_name: &str) -> String {
    let plural = to_snake_plural(model_name);
    plural
        .split('_')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

pub fn migration_module_filename(model: &Model, order_index: usize) -> String {
    let plural = to_snake_plural(&model.name);
    format!("m{:03}_create_{plural}_table.rs", order_index + 1)
}

#[allow(dead_code)]
fn _keep_snake_import(name: &str) -> String {
    to_snake(name)
}
