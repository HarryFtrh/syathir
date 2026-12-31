use std::collections::HashMap;

use super::super::ir::{Enum, Field, Model, ResolvedType};
use super::super::stubs::StubManager;
use super::sql::to_snake_plural;
use super::{is_model_scope_field, is_sensitive_mass_assign_field, is_sensitive_secret_field};

pub fn render_enum_block(enum_def: &Enum) -> String {
    let name = &enum_def.name;
    let variants = enum_def
        .variants
        .iter()
        .map(|v| format!("    {v},"))
        .collect::<Vec<_>>()
        .join("\n");
    let as_str_arms = enum_def
        .variants
        .iter()
        .map(|v| format!("            Self::{v} => \"{v}\","))
        .collect::<Vec<_>>()
        .join("\n");
    let from_str_arms = enum_def
        .variants
        .iter()
        .map(|v| format!("            \"{v}\" => Ok(Self::{v}),"))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        r#"#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum {name} {{
{variants}
}}

impl {name} {{
    pub const fn as_str(&self) -> &'static str {{
        match self {{
{as_str_arms}
        }}
    }}
}}

impl std::str::FromStr for {name} {{
    type Err = syathir::core::SyathirError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {{
        match s {{
{from_str_arms}
            other => Err(syathir::core::SyathirError::Validation(format!(
                "Invalid {name} variant `{{other}}`"
            ))),
        }}
    }}
}}

impl syathir::orm::FromRowValue for {name} {{
    fn from_row_col(row: &syathir::orm::Row, col: &str) -> syathir::core::Result<Self> {{
        let s = <String as syathir::orm::FromRowValue>::from_row_col(row, col)?;
        s.parse()
    }}
}}

impl syathir::orm::IntoParam for {name} {{
    fn into_param(self) -> syathir::orm::Value {{
        syathir::orm::Value::String(Some(Box::new(self.as_str().to_string())))
    }}
}}"#
    )
}

pub fn generate_enum_rs(enum_def: &Enum) -> String {
    let name = &enum_def.name;
    let body = render_enum_block(enum_def);

    format!(
        r"//! `{name}` enum generated from `schema.syathir`.

use serde::{{Deserialize, Serialize}};

{body}
"
    )
}

pub fn generate_model_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let mut fields = Vec::new();

    let has_soft_deletes = model.fields.iter().any(|f| f.name == "deleted_at");
    let has_created_at = model.fields.iter().any(|f| f.name == "created_at");
    let has_updated_at = model.fields.iter().any(|f| f.name == "updated_at");
    let mut extra_model_attrs = String::new();
    if has_soft_deletes {
        extra_model_attrs.push_str("#[soft_delete]\n");
    }
    match (has_created_at, has_updated_at) {
        (true, true) => extra_model_attrs.push_str("#[timestamps]\n"),
        (true, false) => extra_model_attrs.push_str("#[timestamps(updated = \"\")]\n"),
        (false, true) => extra_model_attrs.push_str("#[timestamps(created = \"\")]\n"),
        (false, false) => {}
    }

    let (primary_field, primary_type, pk_is_copy) = resolve_primary_key(model, modular);
    for f in &model.fields {
        let rust_type = field_to_rust_type(f, modular);
        let mut attrs = Vec::new();
        if f.name == primary_field {
            if f.is_autoincrement {
                attrs.push("    #[pk]".to_string());
            } else {
                attrs.push("    #[pk(manual)]".to_string());
            }
        }
        if let Some(ref scope_name) = f.scope {
            attrs.push(format!("    #[scope(\"{scope_name}\")]"));
        } else if is_model_scope_field(model, f) {
            attrs.push("    #[scope(\"tenant\")]".to_string());
        }
        if f.name == "created_at" || f.name == "deleted_at" {
            attrs.push("    #[skip_insert]".to_string());
            attrs.push("    #[skip_update]".to_string());
        } else if f.name == "updated_at" {
            attrs.push("    #[skip_insert]".to_string());
        }
        if attrs.is_empty() {
            fields.push(format!("    pub {}: {},", f.name, rust_type));
        } else {
            fields.push(format!(
                "{}\n    pub {}: {},",
                attrs.join("\n"),
                f.name,
                rust_type
            ));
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
    let mut fk_target_counts: HashMap<&str, usize> = HashMap::new();
    for f in &model.fields {
        if let Some(fk) = &f.foreign_key {
            *fk_target_counts
                .entry(fk.target_model_name.as_str())
                .or_insert(0) += 1;
        }
    }
    let mut used_rel_fns: std::collections::HashSet<String> = std::collections::HashSet::new();
    for f in &model.fields {
        if let Some(fk) = &f.foreign_key {
            let target = &fk.target_model_name;
            let fk_field = &f.name;
            let base_rel = if fk_target_counts.get(target.as_str()).copied().unwrap_or(0) > 1 {
                to_snake(fk_field.strip_suffix("_id").unwrap_or(fk_field))
            } else {
                to_snake(target)
            };
            let rel_fn = if used_rel_fns.insert(base_rel.clone()) {
                base_rel
            } else {
                let mut candidate = to_snake(fk_field);
                let mut suffix = 2usize;
                while !used_rel_fns.insert(candidate.clone()) {
                    candidate = format!("{}_{suffix}", to_snake(fk_field));
                    suffix += 1;
                }
                candidate
            };
            let target_mod = to_snake(target);
            let fk_type = field_to_rust_type(f, modular);
            let fk_expr = if is_field_copy(f) {
                format!("self.{fk_field}")
            } else {
                format!("self.{fk_field}.clone()")
            };
            let is_cross_module = modular && (target_mod != current_mod);

            if is_cross_module {
                relations.push(format!(
                    r"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    pub fn {rel_fn}_id(&self) -> {fk_type} {{
        {fk_expr}
    }}"
                ));
            } else {
                let target_type = if modular {
                    format!("crate::modules::{target_mod}::models::{target}")
                } else {
                    format!("crate::models::{target_mod}::{target}")
                };
                let lookup_expr = if f.optional {
                    format!(
                        "        match &self.{fk_field} {{\n            Some(id) => store.find(id).await,\n            None => Ok(None),\n        }}"
                    )
                } else {
                    format!("        store.find(&self.{fk_field}).await")
                };
                relations.push(format!(
                    r"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    pub fn {rel_fn}_id(&self) -> {fk_type} {{
        {fk_expr}
    }}

    pub async fn {rel_fn}(&self, store: &syathir::orm::MemoryStore<{target_type}>) -> syathir::core::Result<Option<{target_type}>> {{
{lookup_expr}
    }}"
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
    vars.insert("ExtraModelAttrs", extra_model_attrs);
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
        let skip_pk = f.is_primary
            && (is_update || f.is_autoincrement || matches!(f.field_type, ResolvedType::Uuid));
        if skip_pk
            || is_sensitive_mass_assign_field(&f.name)
            || f.name == "created_at"
            || f.name == "updated_at"
            || f.name == "deleted_at"
            || is_model_scope_field(model, f)
        {
            continue;
        }

        if let Some(ref pat) = f.regex_pattern {
            let fn_name = if is_update {
                format!("validate_re_update_{}", f.name)
            } else {
                format!("validate_re_{}", f.name)
            };
            let static_name = if is_update {
                format!("RE_UPDATE_{}", f.name.to_ascii_uppercase())
            } else {
                format!("RE_{}", f.name.to_ascii_uppercase())
            };
            regex_statics.push(format!(
                r#"fn {fn_name}(value: &str) -> std::result::Result<(), syathir::validation::ValidationError> {{
    static {static_name}: std::sync::OnceLock<Option<syathir::validation::Regex>> = std::sync::OnceLock::new();
    syathir::validation::validate_regex_once(value, &{static_name}, {pat:?}, "regex")
}}"#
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
        if f.name == "deleted_at" || is_sensitive_secret_field(&f.name) {
            continue;
        }
        let f_name = &f.name;
        let is_copy = matches!(
            f.field_type,
            ResolvedType::Id
                | ResolvedType::Int
                | ResolvedType::BigInt
                | ResolvedType::Double
                | ResolvedType::Boolean
                | ResolvedType::DateTime
                | ResolvedType::Uuid
                | ResolvedType::Enum { .. }
        );
        if is_copy {
            puts.push(format!(r#"            .put("{f_name}", model.{f_name})"#));
        } else {
            puts.push(format!(r#"            .put("{f_name}", &model.{f_name})"#));
        }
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

pub fn generate_repository_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let repo_name = format!("{name}Repository");
    let model_module = to_snake(name);
    let (primary_field, primary_type, _) = resolve_primary_key(model, modular);
    let pk_const = primary_field.to_ascii_uppercase();

    let (model_import, create_import, update_import) = if modular {
        (
            format!("use super::models::{name};"),
            format!("use super::requests::Create{name}Request;"),
            format!("use super::requests::Update{name}Request;"),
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
        )
    };

    let mut insert_lines = Vec::new();
    let mut update_lines = Vec::new();

    for f in &model.fields {
        let col = &f.name;
        let col_upper = col.to_ascii_uppercase();
        if f.is_primary {
            if !f.is_autoincrement && matches!(f.field_type, ResolvedType::Uuid) {
                insert_lines.push(format!(
                    "        fields.push(({name}::COL_{col_upper}, syathir::orm::Uuid::new_v4().into_param()));"
                ));
            } else if !f.is_autoincrement {
                insert_lines.push(format!(
                    "        fields.push(({name}::COL_{col_upper}, payload.{col}.into_param()));"
                ));
            }
            continue;
        }
        if col == "created_at"
            || col == "updated_at"
            || col == "deleted_at"
            || is_sensitive_mass_assign_field(col)
            || is_model_scope_field(model, f)
        {
            continue;
        }

        if f.optional {
            insert_lines.push(format!(
                "        if let Some(v) = payload.{col} {{ fields.push(({name}::COL_{col_upper}, v.into_param())); }}"
            ));
        } else {
            insert_lines.push(format!(
                "        fields.push(({name}::COL_{col_upper}, payload.{col}.into_param()));"
            ));
        }
        update_lines.push(format!(
            "        if let Some(v) = payload.{col} {{ fields.push(({name}::COL_{col_upper}, v.into_param())); }}"
        ));
    }

    let stub = manager.load_stub("rust/repository.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("RepositoryName", repo_name);
    vars.insert("ModelName", name.clone());
    vars.insert("ModelImport", model_import);
    vars.insert("CreateRequestImport", create_import);
    vars.insert("UpdateRequestImport", update_import);
    vars.insert("PkType", primary_type);
    vars.insert("PkConst", pk_const);
    vars.insert("RepoInsertFields", insert_lines.join("\n"));
    vars.insert("RepoUpdateFields", update_lines.join("\n"));

    StubManager::render(&stub, &vars)
}

pub fn generate_controller_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let ctrl_name = format!("{name}Controller");
    let repo_name = format!("{name}Repository");
    let res_name = format!("{name}Resource");
    let model_module = to_snake(name);

    let (create_import, update_import, repo_import, resource_import) = if modular {
        (
            format!("use super::requests::Create{name}Request;"),
            format!("use super::requests::Update{name}Request;"),
            format!("use super::repositories::{repo_name};"),
            format!("use super::resources::{res_name};"),
        )
    } else {
        (
            format!(
                "use crate::http::requests::create_{model_module}_request::Create{name}Request;"
            ),
            format!(
                "use crate::http::requests::update_{model_module}_request::Update{name}Request;"
            ),
            format!("use crate::repositories::{model_module}_repository::{repo_name};"),
            format!("use crate::resources::{res_name};"),
        )
    };

    let (_, primary_type, _) = resolve_primary_key(model, modular);
    let has_scope = model.is_scoped();
    let db_extractor_type = if has_scope {
        "ScopedDb".to_string()
    } else {
        "Db".to_string()
    };
    let path_id_param = if primary_type == "i64" {
        "PathId(id): PathId".to_string()
    } else {
        format!("Path(id): Path<{primary_type}>")
    };

    let stub = manager.load_stub("rust/controller.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ControllerName", ctrl_name);
    vars.insert("ModelName", name.clone());
    vars.insert("RepositoryName", repo_name);
    vars.insert("ResourceName", res_name);
    vars.insert("CreateRequestImport", create_import);
    vars.insert("UpdateRequestImport", update_import);
    vars.insert("RepositoryImport", repo_import);
    vars.insert("ResourceImport", resource_import);
    vars.insert("DbExtractorType", db_extractor_type);
    vars.insert("PathIdParam", path_id_param);
    vars.insert("ResourceSlug", to_snake_plural(name));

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
        format!("controllers::{name}Controller::router()"),
    );

    StubManager::render(&stub, &vars)
}

fn build_validation_attributes(f: &Field, is_update: bool) -> Vec<String> {
    let mut validates = Vec::new();
    let is_str = matches!(f.field_type, ResolvedType::String(_) | ResolvedType::Text);
    let is_float = matches!(
        f.field_type,
        ResolvedType::Double | ResolvedType::Decimal(_)
    );

    if is_str {
        let mut len_parts = Vec::new();
        if let Some(min) = f.min_val {
            len_parts.push(format!("min = {min}"));
        }
        if let Some(max) = f.max_len {
            len_parts.push(format!("max = {max}"));
        }
        if len_parts.is_empty() && !is_update && !f.optional {
            len_parts.push("min = 1".to_string());
        }
        if !len_parts.is_empty() {
            validates.push(format!("length({})", len_parts.join(", ")));
        }
    } else {
        let mut range_parts = Vec::new();
        if let Some(min) = f.min_val {
            if is_float {
                range_parts.push(format!("min = {min}.0"));
            } else {
                range_parts.push(format!("min = {min}"));
            }
        } else if f.foreign_key.is_some()
            && matches!(
                f.field_type,
                ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt
            )
        {
            range_parts.push("min = 1".to_string());
        }
        if let Some(max) = f.max_len {
            if is_float {
                range_parts.push(format!("max = {max}.0"));
            } else {
                range_parts.push(format!("max = {max}"));
            }
        }
        if !range_parts.is_empty() {
            validates.push(format!("range({})", range_parts.join(", ")));
        }
        if is_float {
            validates.push(
                "custom(function = \"syathir::validation::validate_finite_f64\")".to_string(),
            );
        }
    }
    if f.is_email {
        validates.push("email".to_string());
    }
    if f.regex_pattern.is_some() {
        let fn_name = if is_update {
            format!("validate_re_update_{}", f.name)
        } else {
            format!("validate_re_{}", f.name)
        };
        validates.push(format!("custom(function = \"{fn_name}\")"));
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
    crate::commands::runtime::to_snake(s)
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
        ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt => "i64".to_string(),
        ResolvedType::String(_) | ResolvedType::Text => "String".to_string(),
        ResolvedType::Decimal(_) | ResolvedType::Double => "f64".to_string(),
        ResolvedType::Boolean => "bool".to_string(),
        ResolvedType::DateTime => "chrono::DateTime<chrono::Utc>".to_string(),
        ResolvedType::Uuid => "syathir::orm::Uuid".to_string(),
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
