//! Vue 3 SFC and TypeScript code generator for Syathir Inertia.js stack.
//!
//! Generates:
//! - `resources/js/types/<model>.ts`: TypeScript interfaces
//! - `resources/js/Pages/<Model>/Index.vue`: Data table listing with search & actions
//! - `resources/js/Pages/<Model>/Show.vue`: Detailed view card with badges
//! - `resources/js/Pages/<Model>/Form.vue`: Reactive form with validation error binding
//!
//! All generation is powered by overridable stub files managed by [`StubManager`].

use std::collections::HashMap;

use super::super::ir::{Enum, Field, Model, ResolvedType};
use super::super::stubs::StubManager;
use super::rust::to_snake;
use super::sql::to_snake_plural;

/// Helper to convert a PascalCase or snake_case string into Title Case (e.g. "customer_name" -> "Customer Name").
fn to_title(s: &str) -> String {
    let mut words = Vec::new();
    for part in s.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            let capitalized = first.to_uppercase().collect::<String>() + chars.as_str();
            words.push(capitalized);
        }
    }
    words.join(" ")
}

/// Convert a Syathir field type to a TypeScript type string.
fn field_to_ts_type(field: &Field) -> String {
    let base = match &field.field_type {
        ResolvedType::Id
        | ResolvedType::Int
        | ResolvedType::BigInt
        | ResolvedType::Decimal(_)
        | ResolvedType::Double => "number".to_string(),
        ResolvedType::String(_)
        | ResolvedType::Text
        | ResolvedType::DateTime
        | ResolvedType::Uuid => "string".to_string(),
        ResolvedType::Boolean => "boolean".to_string(),
        ResolvedType::Json => "Record<string, unknown>".to_string(),
        ResolvedType::Bytes => "number[]".to_string(),
        ResolvedType::Enum { name, .. } => name.clone(),
    };
    if field.optional {
        format!("{base} | null")
    } else {
        base
    }
}

/// Generate TypeScript interfaces for the model using a [`StubManager`].
pub fn generate_ts_types(model: &Model, enums: &[Enum], manager: &StubManager) -> String {
    let name = &model.name;

    let mut used_enums = Vec::new();
    for f in &model.fields {
        if let ResolvedType::Enum {
            name: enum_name, ..
        } = &f.field_type
        {
            if let Some(e) = enums.iter().find(|e| &e.name == enum_name) {
                if !used_enums
                    .iter()
                    .any(|existing: &&Enum| existing.name == e.name)
                {
                    used_enums.push(e);
                }
            }
        }
    }

    let mut enum_defs = Vec::new();
    for e in used_enums {
        let variants = e
            .variants
            .iter()
            .map(|v| format!("  | '{v}'"))
            .collect::<Vec<_>>()
            .join("\n");
        enum_defs.push(format!("export type {} =\n{};\n", e.name, variants));
    }

    let mut model_fields = Vec::new();
    let mut create_fields = Vec::new();
    let mut update_fields = Vec::new();

    for f in &model.fields {
        let ts_type = field_to_ts_type(f);
        let opt_mark = if f.optional { "?" } else { "" };
        model_fields.push(format!("  {}{}: {};", f.name, opt_mark, ts_type));

        if !f.is_primary
            && f.name != "created_at"
            && f.name != "updated_at"
            && f.name != "deleted_at"
            && f.scope.is_none()
            && f.name != "tenant_id"
            && f.name != "location_id"
        {
            create_fields.push(format!("  {}{}: {};", f.name, opt_mark, ts_type));
            update_fields.push(format!("  {}?: {};", f.name, ts_type));
        }
    }

    let enums_str = if enum_defs.is_empty() {
        String::new()
    } else {
        format!("{}\n", enum_defs.join("\n"))
    };

    let stub = manager.load_stub("vue/types.ts.stub");
    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("EnumDefinitions", enums_str);
    vars.insert("ModelFields", model_fields.join("\n"));
    vars.insert("CreateFields", create_fields.join("\n"));
    vars.insert("UpdateFields", update_fields.join("\n"));

    StubManager::render(&stub, &vars)
}

/// Generate `Index.vue` data table listing page using a [`StubManager`].
pub fn generate_vue_index(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);

    let display_fields: Vec<&Field> = model
        .fields
        .iter()
        .filter(|f| f.name != "deleted_at")
        .take(6)
        .collect();

    let mut th_cells = Vec::new();
    let mut td_cells = Vec::new();

    for f in &display_fields {
        let label = to_title(&f.name);
        th_cells.push(format!(
            r#"                <th scope="col" class="px-6 py-3 text-left text-xs font-semibold text-gray-600 uppercase tracking-wider">{label}</th>"#
        ));

        let cell_content = match &f.field_type {
            ResolvedType::Boolean => {
                format!(
                    r#"<span :class="item.{f_name} ? 'bg-green-100 text-green-800' : 'bg-gray-100 text-gray-800'" class="px-2 inline-flex text-xs leading-5 font-semibold rounded-full">{{{{ item.{f_name} ? 'Yes' : 'No' }}}}</span>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Enum { .. } => {
                format!(
                    r#"<span class="px-2.5 py-0.5 rounded-full text-xs font-medium bg-blue-100 text-blue-800">{{{{ item.{f_name} }}}}</span>"#,
                    f_name = f.name
                )
            }
            _ => format!(r#"{{{{ item.{f_name} }}}}"#, f_name = f.name),
        };

        td_cells.push(format!(
            r#"                <td class="px-6 py-4 whitespace-nowrap text-sm text-gray-700">{cell_content}</td>"#
        ));
    }

    let col_count = (display_fields.len() + 1).to_string();
    let stub = manager.load_stub("vue/Index.vue.stub");

    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("ModelSnake", snake);
    vars.insert("Plural", plural);
    vars.insert("TitlePlural", title_plural);
    vars.insert("TableHeaders", th_cells.join("\n"));
    vars.insert("TableRowCells", td_cells.join("\n"));
    vars.insert("ColCount", col_count);

    StubManager::render(&stub, &vars)
}

/// Generate `Show.vue` detail page using a [`StubManager`].
pub fn generate_vue_show(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let mut rows = Vec::new();
    for f in &model.fields {
        let label = to_title(&f.name);
        let cell = match &f.field_type {
            ResolvedType::Boolean => {
                format!(
                    r#"<span :class="item.{f_name} ? 'bg-green-100 text-green-800' : 'bg-gray-100 text-gray-800'" class="px-2 inline-flex text-xs leading-5 font-semibold rounded-full">{{{{ item.{f_name} ? 'Yes' : 'No' }}}}</span>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Enum { .. } => {
                format!(
                    r#"<span class="px-2.5 py-0.5 rounded-full text-xs font-medium bg-blue-100 text-blue-800">{{{{ item.{f_name} }}}}</span>"#,
                    f_name = f.name
                )
            }
            _ => format!(
                r#"<span class="text-gray-900">{{{{ item.{f_name} }}}}</span>"#,
                f_name = f.name
            ),
        };

        rows.push(format!(
            r#"          <div class="py-3 sm:grid sm:grid-cols-3 sm:gap-4 sm:px-6">
            <dt class="text-sm font-medium text-gray-500">{label}</dt>
            <dd class="mt-1 text-sm sm:col-span-2 sm:mt-0">{cell}</dd>
          </div>"#
        ));
    }

    let stub = manager.load_stub("vue/Show.vue.stub");
    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("ModelSnake", snake);
    vars.insert("Plural", plural);
    vars.insert("DetailRows", rows.join("\n"));

    StubManager::render(&stub, &vars)
}

/// Generate `Form.vue` create/edit form page using a [`StubManager`].
pub fn generate_vue_form(model: &Model, enums: &[Enum], manager: &StubManager) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let form_fields: Vec<&Field> = model
        .fields
        .iter()
        .filter(|f| {
            !f.is_primary
                && f.name != "created_at"
                && f.name != "updated_at"
                && f.name != "deleted_at"
                && f.scope.is_none()
                && f.name != "tenant_id"
                && f.name != "location_id"
        })
        .collect();

    let mut form_init_fields = Vec::new();
    let mut input_elements = Vec::new();

    for f in &form_fields {
        let default_val = match &f.field_type {
            ResolvedType::Boolean => "false".to_string(),
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Id => "0".to_string(),
            ResolvedType::Json => "{}".to_string(),
            ResolvedType::Bytes => "[]".to_string(),
            ResolvedType::Enum {
                name: enum_name, ..
            } => {
                let first_variant = enums
                    .iter()
                    .find(|e| &e.name == enum_name)
                    .and_then(|e| e.variants.first())
                    .map(|v| format!("'{v}'"))
                    .unwrap_or_else(|| "''".to_string());
                first_variant
            }
            _ => "''".to_string(),
        };

        form_init_fields.push(format!(
            r#"  {f_name}: props.item?.{f_name} ?? {default_val},"#,
            f_name = f.name
        ));

        let label = to_title(&f.name);
        let input_html = match &f.field_type {
            ResolvedType::Boolean => {
                format!(
                    r#"        <div class="flex items-center gap-3">
          <input
            id="{f_name}"
            v-model="form.{f_name}"
            type="checkbox"
            class="h-4 w-4 rounded border-gray-300 text-indigo-600 focus:ring-indigo-500"
          />
          <label for="{f_name}" class="text-sm font-medium text-gray-700">{label}</label>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Text => {
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-sm font-medium text-gray-700">{label}</label>
          <textarea
            id="{f_name}"
            v-model="form.{f_name}"
            rows="3"
            class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-sm text-red-600">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Enum {
                name: enum_name, ..
            } => {
                let options = enums
                    .iter()
                    .find(|e| &e.name == enum_name)
                    .map(|e| {
                        e.variants
                            .iter()
                            .map(|v| format!(r#"            <option value="{v}">{v}</option>"#))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();

                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-sm font-medium text-gray-700">{label}</label>
          <select
            id="{f_name}"
            v-model="form.{f_name}"
            class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          >
{options}
          </select>
          <p v-if="form.errors.{f_name}" class="mt-1 text-sm text-red-600">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Id => {
                let step = if matches!(f.field_type, ResolvedType::Decimal(_) | ResolvedType::Double) {
                    "step=\"0.01\""
                } else {
                    ""
                };
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-sm font-medium text-gray-700">{label}</label>
          <input
            id="{f_name}"
            v-model.number="form.{f_name}"
            type="number"
            {step}
            class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-sm text-red-600">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::DateTime => {
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-sm font-medium text-gray-700">{label}</label>
          <input
            id="{f_name}"
            v-model="form.{f_name}"
            type="datetime-local"
            class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-sm text-red-600">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            _ => {
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-sm font-medium text-gray-700">{label}</label>
          <input
            id="{f_name}"
            v-model="form.{f_name}"
            type="text"
            class="mt-1 block w-full rounded-lg border-gray-300 shadow-sm focus:border-indigo-500 focus:ring-indigo-500 sm:text-sm px-3 py-2 border"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-sm text-red-600">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
        };

        input_elements.push(input_html);
    }

    let stub = manager.load_stub("vue/Form.vue.stub");
    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("ModelSnake", snake);
    vars.insert("Plural", plural);
    vars.insert("FormInits", form_init_fields.join("\n"));
    vars.insert("FormInputs", input_elements.join("\n"));

    StubManager::render(&stub, &vars)
}
