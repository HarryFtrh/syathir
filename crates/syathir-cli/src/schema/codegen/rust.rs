//! Rust code generator for `.syathir` Schema DSL.
//!
//! Consumes the Semantic IR (`ir::Model`) and produces:
//! - Domain models implementing `syathir::orm::Model`
//! - `Create<Model>Request` DTO
//! - `Update<Model>Request` DTO (for partial updates)
//! - `<Model>Resource` transformer implementing `syathir::resource::Resource`
//! - Optional domain `Module` descriptor
//!
//! All generation is powered by overridable stub files managed by [`StubManager`].

use std::collections::HashMap;

use super::super::ir::{Enum, Field, Model, ResolvedType};
use super::super::stubs::StubManager;
use super::sql::to_snake_plural;

pub fn generate_enum_rs(enum_def: &Enum) -> String {
    let name = &enum_def.name;
    let variants = enum_def
        .variants
        .iter()
        .map(|v| format!("    {v},"))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        r#"//! `{name}` enum generated from `schema.syathir`.

use serde::{{Deserialize, Serialize}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum {name} {{
{variants}
}}
"#
    )
}

pub fn generate_model_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let mut fields = Vec::new();

    let (primary_field, primary_type, pk_is_copy) = resolve_primary_key(model, modular);
    for f in &model.fields {
        let rust_type = field_to_rust_type(f, modular);
        if f.name == primary_field {
            if f.is_autoincrement {
                fields.push(format!("    #[pk]\n    pub {}: {},", f.name, rust_type));
            } else {
                fields.push(format!("    #[pk(manual)]\n    pub {}: {},", f.name, rust_type));
            }
        } else {
            fields.push(format!("    pub {}: {},", f.name, rust_type));
        }
    }

    let fields_str = fields.join("\n");
    let primary_field_expr = if pk_is_copy {
        primary_field.clone()
    } else {
        format!("{primary_field}.clone()")
    };

    let mut relations = Vec::new();
    let current_mod = to_snake(&model.name);
    for f in &model.fields {
        if let Some(fk) = &f.foreign_key {
            let target = &fk.target_model_name;
            let rel_fn = to_snake(target);
            let target_mod = to_snake(target);
            let fk_field = &f.name;
            let fk_type = field_to_rust_type(f, modular);
            let fk_expr = if is_field_copy(f) {
                format!("self.{fk_field}")
            } else {
                format!("self.{fk_field}.clone()")
            };
            let is_cross_module = modular && (target_mod != current_mod);

            if is_cross_module {
                relations.push(format!(
                    r#"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    ///
    /// Cross-domain relation: resolve via `{target_mod}` contract interface
    /// (`crate::modules::{target_mod}::api`) rather than direct model memory store.
    pub fn {rel_fn}_id(&self) -> {fk_type} {{
        {fk_expr}
    }}"#
                ));
            } else {
                let target_type = if modular {
                    format!("crate::modules::{target_mod}::models::{target}")
                } else {
                    format!("crate::models::{target_mod}::{target}")
                };
                relations.push(format!(
                    r#"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    pub fn {rel_fn}_id(&self) -> {fk_type} {{
        {fk_expr}
    }}

    /// Resolve belongs-to relation model from a memory store.
    pub async fn {rel_fn}(&self, store: &syathir::orm::MemoryStore<{target_type}>) -> syathir::core::Result<Option<{target_type}>> {{
        store.find(&self.{fk_field}).await
    }}"#
                ));
            }
        }
    }

    let relations_impl = if relations.is_empty() {
        String::new()
    } else {
        format!("\nimpl {name} {{\n{}\n}}\n", relations.join("\n\n"))
    };

    let stub = manager.load_stub("rust/model.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("TableName", to_snake_plural(name));
    vars.insert("ModelFields", fields_str);
    vars.insert("PrimaryKeyField", primary_field_expr.clone());
    vars.insert("PkField", primary_field_expr);
    vars.insert("PkType", primary_type.clone());
    vars.insert("PrimaryKeyType", primary_type);
    vars.insert("RelationsImpl", relations_impl);

    StubManager::render(&stub, &vars)
}

pub fn generate_create_request_rs(model: &Model, manager: &StubManager) -> String {
    generate_request_rs_inner(model, manager, false, false)
}

pub fn generate_update_request_rs(model: &Model, manager: &StubManager) -> String {
    generate_request_rs_inner(model, manager, true, false)
}

fn generate_request_rs_inner(
    model: &Model,
    manager: &StubManager,
    is_update: bool,
    modular: bool,
) -> String {
    let name = &model.name;
    let req_name = if is_update {
        format!("Update{name}Request")
    } else {
        format!("Create{name}Request")
    };
    let (fields, regex_statics) = build_request_fields_and_statics(model, is_update, modular);

    let stub = manager.load_stub("rust/request.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("RequestName", req_name);
    vars.insert("RequestFields", fields.join("\n"));

    let rendered = StubManager::render(&stub, &vars);
    inject_regex_statics(rendered, &regex_statics)
}

/// Generate a combined `requests.rs` module containing both `Create<Model>Request` and
/// `Update<Model>Request` without duplicate inner doc comments, imports, or regex statics.
pub fn generate_combined_requests_rs(model: &Model, manager: &StubManager) -> String {
    let create_rs = generate_request_rs_inner(model, manager, false, true);
    let update_rs = generate_request_rs_inner(model, manager, true, true);

    let stripped_update: Vec<&str> = update_rs
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("//!")
                && trimmed != "use async_trait::async_trait;"
                && trimmed != "use serde::Deserialize;"
                && trimmed != "use syathir::validation::{FormRequest, Validate};"
                && trimmed != "use validator::Validate;"
        })
        .collect();

    let update_body = stripped_update.join("\n").trim().to_string();
    format!("{}\n\n{}\n", create_rs.trim_end(), update_body)
}

fn build_request_fields_and_statics(
    model: &Model,
    is_update: bool,
    modular: bool,
) -> (Vec<String>, Vec<String>) {
    let mut fields = Vec::new();
    let mut regex_statics = Vec::new();

    for f in &model.fields {
        // Skip autoincrement primary keys, timestamps, and scope fields in input DTO
        if f.is_primary
            || f.name == "created_at"
            || f.name == "updated_at"
            || f.name == "deleted_at"
            || f.scope.is_some()
            || f.name == "tenant_id"
            || f.name == "location_id"
        {
            continue;
        }

        if let Some(ref pat) = f.regex_pattern {
            let static_name = if is_update {
                format!("RE_UPDATE_{}", f.name.to_ascii_uppercase())
            } else {
                format!("RE_{}", f.name.to_ascii_uppercase())
            };
            regex_statics.push(format!(
                "static {static_name}: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new({pat:?}).expect(\"valid regex\"));"
            ));
        }

        let rust_type = if is_update {
            let base_type = field_base_rust_type(f, modular);
            format!("Option<{base_type}>")
        } else {
            field_to_rust_type(f, modular)
        };
        let validates = build_validation_attributes(f, is_update);

        if !validates.is_empty() {
            let attr = validates.join(", ");
            fields.push(format!(
                "    #[validate({attr})]\n    pub {}: {},",
                f.name, rust_type
            ));
        } else {
            fields.push(format!("    pub {}: {},", f.name, rust_type));
        }
    }

    (fields, regex_statics)
}

fn inject_regex_statics(rendered: String, regex_statics: &[String]) -> String {
    if regex_statics.is_empty() {
        return rendered;
    }
    let statics_block = format!("{}\n\n", regex_statics.join("\n"));
    if let Some(pos) = rendered.find("#[derive(") {
        let mut out = rendered;
        out.insert_str(pos, &statics_block);
        out
    } else {
        format!("{statics_block}{rendered}")
    }
}

pub fn generate_resource_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let res_name = format!("{name}Resource");
    let model_module = to_snake(name);

    let mut puts = Vec::new();
    for f in &model.fields {
        if matches!(
            f.name.as_str(),
            "deleted_at" | "password" | "password_hash" | "remember_token"
        ) {
            continue;
        }
        let f_name = &f.name;
        puts.push(format!(r#"            .put("{f_name}", &model.{f_name})"#));
    }
    let puts_str = puts.join("\n");

    let model_import = if modular {
        format!("use super::models::{name};")
    } else {
        format!("use crate::models::{model_module}::{name};")
    };

    let stub = manager.load_stub("rust/resource.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ResourceName", res_name);
    vars.insert("ModelName", name.clone());
    vars.insert("ModelImport", model_import);
    vars.insert("ResourcePuts", puts_str);

    StubManager::render(&stub, &vars)
}

pub fn generate_controller_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let ctrl_name = format!("{name}Controller");
    let res_name = format!("{name}Resource");
    let model_module = to_snake(name);
    let table_name = to_snake_plural(name);

    let (model_import, create_import, update_import, resource_import) = if modular {
        (
            format!("use super::models::{name};"),
            format!("use super::requests::Create{name}Request;"),
            format!("use super::requests::Update{name}Request;"),
            format!("use super::resources::{res_name};"),
        )
    } else {
        (
            format!("use crate::models::{model_module}::{name};"),
            format!(
                "use crate::http::requests::create_{model_module}_request::Create{name}Request;"
            ),
            format!(
                "use crate::http::requests::update_{model_module}_request::Update{name}Request;"
            ),
            format!("use crate::resources::{res_name};"),
        )
    };

    let (primary_field, primary_type, _) = resolve_primary_key(model, modular);
    let has_soft_deletes = model.fields.iter().any(|f| f.name == "deleted_at");

    let mut select_cols: Vec<String> = Vec::new();
    let mut row_to_json_lines: Vec<String> = Vec::new();
    let mut insert_lines: Vec<String> = Vec::new();
    let mut update_lines: Vec<String> = Vec::new();

    for f in &model.fields {
        let col = &f.name;
        let is_hidden = matches!(
            col.as_str(),
            "deleted_at" | "password" | "password_hash" | "remember_token"
        );

        if !is_hidden {
            select_cols.push(col.clone());
            let getter = match &f.field_type {
                ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt => {
                    format!(
                        r#"        if let Ok(v) = row.try_get::<Option<i64>>("", "{col}") {{ map.insert("{col}".to_string(), serde_json::json!(v)); }}"#
                    )
                }
                ResolvedType::Decimal(_) | ResolvedType::Double => {
                    format!(
                        r#"        if let Ok(v) = row.try_get::<Option<f64>>("", "{col}") {{ map.insert("{col}".to_string(), serde_json::json!(v)); }}"#
                    )
                }
                ResolvedType::Boolean => {
                    format!(
                        r#"        if let Ok(v) = row.try_get::<Option<bool>>("", "{col}").or_else(|_| row.try_get::<Option<i64>>("", "{col}").map(|o| o.map(|n| n != 0))) {{ map.insert("{col}".to_string(), serde_json::json!(v)); }}"#
                    )
                }
                ResolvedType::Json => {
                    format!(
                        r#"        if let Ok(v) = row.try_get::<Option<serde_json::Value>>("", "{col}") {{ map.insert("{col}".to_string(), v.unwrap_or(serde_json::Value::Null)); }}"#
                    )
                }
                _ => {
                    format!(
                        r#"        if let Ok(v) = row.try_get::<Option<String>>("", "{col}") {{ map.insert("{col}".to_string(), serde_json::json!(v)); }}"#
                    )
                }
            };
            row_to_json_lines.push(getter);
        }

        // Insert & Update bindings
        if f.is_primary || col == "created_at" || col == "updated_at" || col == "deleted_at" {
            continue;
        }
        if f.scope.is_some() || col == "tenant_id" || col == "location_id" {
            insert_lines.push(format!(
                r#"        cols.push("{col}"); values.push(Value::from(scope_{col}_val.clone()));"#
            ));
            continue;
        }

        let is_password = matches!(col.as_str(), "password" | "password_hash");
        let is_enum = matches!(&f.field_type, ResolvedType::Enum { .. });

        // Insert expression from `payload.<col>`
        if is_password {
            if f.optional {
                insert_lines.push(format!(
                    r#"        if let Some(raw_pw) = payload.{col} {{ let hashed = syathir::auth::hash_password(&raw_pw).map_err(|e| ApiError::internal(e.to_string()))?; cols.push("{col}"); values.push(Value::from(hashed)); }}"#
                ));
            } else {
                insert_lines.push(format!(
                    r#"        let hashed_{col} = syathir::auth::hash_password(&payload.{col}).map_err(|e| ApiError::internal(e.to_string()))?; cols.push("{col}"); values.push(Value::from(hashed_{col}));"#
                ));
            }
        } else if is_enum {
            if f.optional {
                insert_lines.push(format!(
                    r#"        if let Some(v) = payload.{col} {{ let s = serde_json::to_value(&v).ok().and_then(|j| j.as_str().map(str::to_string)).unwrap_or_else(|| format!("{{v:?}}")); cols.push("{col}"); values.push(Value::from(s)); }}"#
                ));
            } else {
                insert_lines.push(format!(
                    r#"        let enum_{col} = serde_json::to_value(&payload.{col}).ok().and_then(|j| j.as_str().map(str::to_string)).unwrap_or_else(|| format!("{{:?}}", payload.{col})); cols.push("{col}"); values.push(Value::from(enum_{col}));"#
                ));
            }
        } else if matches!(&f.field_type, ResolvedType::DateTime) {
            if f.optional {
                insert_lines.push(format!(
                    r#"        if let Some(v) = payload.{col} {{ cols.push("{col}"); values.push(Value::from(v.to_rfc3339())); }}"#
                ));
            } else {
                insert_lines.push(format!(
                    r#"        cols.push("{col}"); values.push(Value::from(payload.{col}.to_rfc3339()));"#
                ));
            }
        } else if matches!(&f.field_type, ResolvedType::Uuid) {
            if f.optional {
                insert_lines.push(format!(
                    r#"        if let Some(v) = payload.{col} {{ cols.push("{col}"); values.push(Value::from(v.to_string())); }}"#
                ));
            } else {
                insert_lines.push(format!(
                    r#"        cols.push("{col}"); values.push(Value::from(payload.{col}.to_string()));"#
                ));
            }
        } else if f.optional {
            insert_lines.push(format!(
                r#"        if let Some(v) = payload.{col} {{ cols.push("{col}"); values.push(Value::from(v)); }}"#
            ));
        } else {
            insert_lines.push(format!(
                r#"        cols.push("{col}"); values.push(Value::from(payload.{col}));"#
            ));
        }

        // Update expression from `payload.<col>` (always Option<T> in UpdateRequest)
        if is_password {
            update_lines.push(format!(
                r#"        if let Some(raw_pw) = payload.{col} {{ let hashed = syathir::auth::hash_password(&raw_pw).map_err(|e| ApiError::internal(e.to_string()))?; let ph = Self::placeholder(backend, values.len() + 1); sets.push(format!("{col} = {{ph}}")); values.push(Value::from(hashed)); }}"#
            ));
        } else if is_enum {
            update_lines.push(format!(
                r#"        if let Some(v) = payload.{col} {{ let s = serde_json::to_value(&v).ok().and_then(|j| j.as_str().map(str::to_string)).unwrap_or_else(|| format!("{{v:?}}")); let ph = Self::placeholder(backend, values.len() + 1); sets.push(format!("{col} = {{ph}}")); values.push(Value::from(s)); }}"#
            ));
        } else if matches!(&f.field_type, ResolvedType::DateTime) {
            update_lines.push(format!(
                r#"        if let Some(v) = payload.{col} {{ let ph = Self::placeholder(backend, values.len() + 1); sets.push(format!("{col} = {{ph}}")); values.push(Value::from(v.to_rfc3339())); }}"#
            ));
        } else if matches!(&f.field_type, ResolvedType::Uuid) {
            update_lines.push(format!(
                r#"        if let Some(v) = payload.{col} {{ let ph = Self::placeholder(backend, values.len() + 1); sets.push(format!("{col} = {{ph}}")); values.push(Value::from(v.to_string())); }}"#
            ));
        } else {
            update_lines.push(format!(
                r#"        if let Some(v) = payload.{col} {{ let ph = Self::placeholder(backend, values.len() + 1); sets.push(format!("{col} = {{ph}}")); values.push(Value::from(v)); }}"#
            ));
        }
    }

    let soft_delete_where = if has_soft_deletes {
        " WHERE deleted_at IS NULL"
    } else {
        ""
    };
    let soft_delete_and = if has_soft_deletes {
        " AND deleted_at IS NULL"
    } else {
        ""
    };
    let delete_sql_template = if has_soft_deletes {
        format!(
            "UPDATE {table_name} SET deleted_at = CURRENT_TIMESTAMP WHERE {primary_field} = {{ph}} AND deleted_at IS NULL"
        )
    } else {
        format!("DELETE FROM {table_name} WHERE {primary_field} = {{ph}}")
    };

    // Collect all scope columns (tenant_id, location_id, or any @scope-annotated column)
    let scope_fields: Vec<(&str, &str, bool)> = model
        .fields
        .iter()
        .filter(|f| f.scope.is_some() || f.name == "tenant_id" || f.name == "location_id")
        .map(|f| {
            let marker = match f.name.as_str() {
                "location_id" => "LocationScope",
                "branch_id" => "BranchScope",
                "organization_id" | "org_id" => "OrganizationScope",
                "workspace_id" => "WorkspaceScope",
                _ => "TenantScope",
            };
            let is_numeric = matches!(
                f.field_type,
                ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt
            );
            (f.name.as_str(), marker, is_numeric)
        })
        .collect();
    let select_cols_joined = select_cols.join(", ");

    let (
        tenant_extractor_param,
        tenant_extractor_store_param,
        tenant_id_resolve,
        index_query_block,
        show_query_block,
        update_where_block,
        destroy_query_block,
    ) = if !scope_fields.is_empty() {
        let mut ext_params = String::new();
        let mut ext_store_params = String::new();
        let mut resolve_lines = String::new();

        for (col, marker, is_numeric) in &scope_fields {
            ext_params.push_str(&format!(
                ", scope_{col}: syathir::http::scope::ScopeContext<syathir::http::scope::{marker}>"
            ));
            ext_store_params.push_str(&format!(
                "        scope_{col}: syathir::http::scope::ScopeContext<syathir::http::scope::{marker}>,\n"
            ));
            if *is_numeric {
                resolve_lines.push_str(&format!(
                    "        let scope_{col}_val: i64 = scope_{col}.id.parse().map_err(|_| ApiError::forbidden(\"Invalid {col} scope\"))?;\n"
                ));
            } else {
                resolve_lines.push_str(&format!(
                    "        let scope_{col}_val: String = scope_{col}.id.clone();\n"
                ));
            }
        }

        // Build index WHERE clauses for all scope columns
        let mut idx_phs = Vec::new();
        let mut idx_conds = Vec::new();
        let mut idx_vals = Vec::new();
        for (i, (col, _, _)) in scope_fields.iter().enumerate() {
            let ph_idx = i + 1;
            idx_phs.push(format!("        let s_ph_{i} = Self::placeholder(backend, {ph_idx});"));
            idx_conds.push(format!("{col} = {{s_ph_{i}}}"));
            idx_vals.push(format!("Value::from(scope_{col}_val.clone())"));
        }
        let idx_blk = format!(
            "{}\n        let sql = format!(\"SELECT {select_cols_joined} FROM {table_name} WHERE {}{soft_delete_and} ORDER BY {primary_field} DESC LIMIT 100\");\n        let rows = db.query_all(&sql, vec![{}]).await?;\n",
            idx_phs.join("\n"),
            idx_conds.join(" AND "),
            idx_vals.join(", ")
        );

        // Build show / destroy WHERE clauses (pk is $1, scopes are $2..$N+1)
        let mut sd_phs = Vec::new();
        let mut sd_conds = Vec::new();
        let mut sd_vals = vec!["Value::from(id)".to_string()];
        for (i, (col, _, _)) in scope_fields.iter().enumerate() {
            let ph_idx = i + 2;
            sd_phs.push(format!("        let s_ph_{i} = Self::placeholder(backend, {ph_idx});"));
            sd_conds.push(format!("{col} = {{s_ph_{i}}}"));
            sd_vals.push(format!("Value::from(scope_{col}_val.clone())"));
        }
        let show_blk = format!(
            "{}\n        let sql = format!(\"SELECT {select_cols_joined} FROM {table_name} WHERE {primary_field} = {{ph}} AND {}{soft_delete_and} LIMIT 1\");\n        let bind_values = vec![{}];\n",
            sd_phs.join("\n"),
            sd_conds.join(" AND "),
            sd_vals.join(", ")
        );
        let del_blk = if has_soft_deletes {
            format!(
                "{}\n        let sql = format!(\"UPDATE {table_name} SET deleted_at = CURRENT_TIMESTAMP WHERE {primary_field} = {{ph}} AND {} AND deleted_at IS NULL\");\n        let bind_values = vec![{}];\n",
                sd_phs.join("\n"),
                sd_conds.join(" AND "),
                sd_vals.join(", ")
            )
        } else {
            format!(
                "{}\n        let sql = format!(\"DELETE FROM {table_name} WHERE {primary_field} = {{ph}} AND {}\");\n        let bind_values = vec![{}];\n",
                sd_phs.join("\n"),
                sd_conds.join(" AND "),
                sd_vals.join(", ")
            )
        };

        // Build update WHERE clauses (push each scope value after `id`)
        let mut upd_push = Vec::new();
        let mut upd_conds = Vec::new();
        for (i, (col, _, _)) in scope_fields.iter().enumerate() {
            upd_push.push(format!(
                "        let s_ph_{i} = Self::placeholder(backend, values.len() + 1);\n        values.push(Value::from(scope_{col}_val.clone()));"
            ));
            upd_conds.push(format!("{col} = {{s_ph_{i}}}"));
        }
        let upd_blk = format!(
            "{}\n        let sql = format!(\"UPDATE {table_name} SET {{}} WHERE {primary_field} = {{id_ph}} AND {}{soft_delete_and}\", sets.join(\", \"));\n",
            upd_push.join("\n"),
            upd_conds.join(" AND ")
        );

        (
            ext_params,
            ext_store_params,
            resolve_lines,
            idx_blk,
            show_blk,
            upd_blk,
            del_blk,
        )
    } else {
        let idx_blk = format!(
            "        let sql = \"SELECT {select_cols_joined} FROM {table_name}{soft_delete_where} ORDER BY {primary_field} DESC LIMIT 100\";\n        let rows = db.query_all(sql, ()).await?;\n"
        );
        let show_blk = format!(
            "        let sql = format!(\"SELECT {select_cols_joined} FROM {table_name} WHERE {primary_field} = {{ph}}{soft_delete_and} LIMIT 1\");\n        let bind_values = vec![Value::from(id)];\n"
        );
        let upd_blk = format!(
            "        let sql = format!(\"UPDATE {table_name} SET {{}} WHERE {primary_field} = {{id_ph}}{soft_delete_and}\", sets.join(\", \"));\n"
        );
        let del_blk = format!(
            "        let sql = format!(\"{delete_sql_template}\");\n        let bind_values = vec![Value::from(id)];\n"
        );
        (
            String::new(),
            String::new(),
            String::new(),
            idx_blk,
            show_blk,
            upd_blk,
            del_blk,
        )
    };

    let stub = manager.load_stub("rust/controller.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ControllerName", ctrl_name);
    vars.insert("ModelName", name.clone());
    vars.insert("ResourceName", res_name);
    vars.insert("ModelImport", model_import);
    vars.insert("CreateRequestImport", create_import);
    vars.insert("UpdateRequestImport", update_import);
    vars.insert("ResourceImport", resource_import);
    vars.insert("PkType", primary_type.clone());
    vars.insert("PrimaryKeyType", primary_type);
    vars.insert("PkField", primary_field.clone());
    vars.insert("PrimaryKeyField", primary_field);
    vars.insert("TableName", table_name.clone());
    vars.insert("SelectColumns", select_cols_joined);
    vars.insert("RowToJsonFields", row_to_json_lines.join("\n"));
    vars.insert("InsertBindBlock", insert_lines.join("\n"));
    vars.insert("UpdateBindBlock", update_lines.join("\n"));
    vars.insert("SoftDeleteWhere", soft_delete_where.to_string());
    vars.insert("SoftDeleteAnd", soft_delete_and.to_string());
    vars.insert("DeleteSqlTemplate", delete_sql_template);
    vars.insert("TenantExtractorParam", tenant_extractor_param);
    vars.insert("TenantExtractorStoreParam", tenant_extractor_store_param);
    vars.insert("TenantIdResolve", tenant_id_resolve);
    vars.insert("IndexQueryBlock", index_query_block);
    vars.insert("ShowQueryBlock", show_query_block);
    vars.insert("UpdateWhereBlock", update_where_block);
    vars.insert("DestroyQueryBlock", destroy_query_block);

    StubManager::render(&stub, &vars)
}

pub fn generate_module_rs(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let module_struct = format!("{name}Module");

    let stub = manager.load_stub("rust/module.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ModuleName", name.clone());
    vars.insert("ModuleStructName", module_struct);
    vars.insert("ModuleSlug", plural);
    vars.insert(
        "ModuleRouterCall",
        format!("controllers::{}Controller::router()", name),
    );

    StubManager::render(&stub, &vars)
}

fn build_validation_attributes(f: &Field, is_update: bool) -> Vec<String> {
    let mut validates = Vec::new();
    let is_str = matches!(f.field_type, ResolvedType::String(_) | ResolvedType::Text);

    if is_str {
        if let Some(max) = f.max_len {
            validates.push(format!("length(max = {max})"));
        }
        if let Some(min) = f.min_val {
            validates.push(format!("length(min = {min})"));
        }
    } else {
        if let Some(min) = f.min_val {
            validates.push(format!("range(min = {min})"));
        }
        if let Some(max) = f.max_len {
            validates.push(format!("range(max = {max})"));
        }
    }
    if f.is_email {
        validates.push("email".to_string());
    }
    if f.regex_pattern.is_some() {
        let static_name = if is_update {
            format!("RE_UPDATE_{}", f.name.to_ascii_uppercase())
        } else {
            format!("RE_{}", f.name.to_ascii_uppercase())
        };
        validates.push(format!("regex(path = *{static_name})"));
    }
    if !is_update && !f.optional && is_str && f.max_len.is_none() && f.min_val.is_none() {
        validates.push("length(min = 1)".to_string());
    }

    validates
}

fn resolve_primary_key(model: &Model, modular: bool) -> (String, String, bool) {
    let pk_field = model.primary_field().or_else(|| {
        model
            .primary_keys
            .first()
            .and_then(|pk_name| model.fields.iter().find(|f| &f.name == pk_name))
    });
    if let Some(f) = pk_field {
        (
            f.name.clone(),
            field_base_rust_type(f, modular),
            is_field_copy(f),
        )
    } else {
        ("id".to_string(), "i64".to_string(), true)
    }
}

fn is_field_copy(f: &Field) -> bool {
    if f.optional {
        return matches!(
            f.field_type,
            ResolvedType::Id
                | ResolvedType::Int
                | ResolvedType::BigInt
                | ResolvedType::Decimal(_)
                | ResolvedType::Double
                | ResolvedType::Boolean
                | ResolvedType::DateTime
                | ResolvedType::Uuid
                | ResolvedType::Enum { .. }
        );
    }
    matches!(
        f.field_type,
        ResolvedType::Id
            | ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Boolean
            | ResolvedType::DateTime
            | ResolvedType::Uuid
            | ResolvedType::Enum { .. }
    )
}

pub fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn field_to_rust_type(f: &Field, modular: bool) -> String {
    let base = field_base_rust_type(f, modular);
    if f.optional {
        format!("Option<{base}>")
    } else {
        base
    }
}

fn field_base_rust_type(f: &Field, modular: bool) -> String {
    match &f.field_type {
        ResolvedType::Id => "i64".to_string(),
        ResolvedType::String(_) | ResolvedType::Text => "String".to_string(),
        ResolvedType::Int | ResolvedType::BigInt => "i64".to_string(),
        ResolvedType::Decimal(_) | ResolvedType::Double => "f64".to_string(),
        ResolvedType::Boolean => "bool".to_string(),
        ResolvedType::DateTime => "chrono::DateTime<chrono::Utc>".to_string(),
        ResolvedType::Uuid => "uuid::Uuid".to_string(),
        ResolvedType::Json => "serde_json::Value".to_string(),
        ResolvedType::Bytes => "Vec<u8>".to_string(),
        ResolvedType::Enum { name, .. } => {
            if modular {
                format!("crate::modules::enums::{name}")
            } else {
                format!("crate::models::enums::{name}")
            }
        }
    }
}
