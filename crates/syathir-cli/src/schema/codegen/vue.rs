use std::collections::HashMap;

use super::super::ir::{Enum, Field, Model, ResolvedType};
use super::super::stubs::StubManager;
use super::rust::to_snake;
use super::sql::to_snake_plural;
use super::{
    field_to_ts_type, is_editable_field_for_model, is_model_scope_field, is_sensitive_secret_field,
    resolve_pk_name, to_title,
};

fn resolve_vue_pk_name(model: &Model) -> String {
    resolve_pk_name(model)
}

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
        let ts_type = field_to_ts_type(f, true);
        let opt_mark = if f.optional { "?" } else { "" };
        if !is_sensitive_secret_field(&f.name) {
            model_fields.push(format!("  {}{}: {};", f.name, opt_mark, ts_type));
        }

        if is_editable_field_for_model(model, f) {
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

pub fn generate_vue_index(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);
    let title_plural = to_title(&plural);

    let display_fields: Vec<&Field> = model
        .fields
        .iter()
        .filter(|f| {
            f.name != "deleted_at"
                && !is_model_scope_field(model, f)
                && !is_sensitive_secret_field(&f.name)
        })
        .take(6)
        .collect();

    let mut th_cells = Vec::new();
    let mut td_cells = Vec::new();

    for f in &display_fields {
        let label = to_title(&f.name);
        th_cells.push(format!(
            r#"                <th scope="col" class="whitespace-nowrap px-5 py-3 text-left text-xs font-semibold uppercase tracking-wider text-zinc-400">{label}</th>"#
        ));

        let cell_content = match &f.field_type {
            ResolvedType::Boolean => {
                format!(
                    r#"<span :class="item.{f_name} ? 'border-emerald-400/25 bg-emerald-500/15 text-emerald-300' : 'border-white/10 bg-white/[0.05] text-zinc-400'" class="inline-flex rounded-full border px-2.5 py-0.5 text-xs font-medium">{{{{ item.{f_name} ? 'Yes' : 'No' }}}}</span>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Enum { .. } => {
                format!(
                    r#"<span class="inline-flex rounded-full border border-amber-400/25 bg-amber-500/10 px-2.5 py-0.5 text-xs font-medium text-amber-200">{{{{ item.{f_name} }}}}</span>"#,
                    f_name = f.name
                )
            }
            _ => format!(r"{{{{ item.{f_name} }}}}", f_name = f.name),
        };

        td_cells.push(format!(
            r#"                <td class="whitespace-nowrap px-5 py-3.5 text-sm text-zinc-200">{cell_content}</td>"#
        ));
    }

    let col_count = (display_fields.len() + 1).to_string();
    let stub = manager.load_stub("vue/Index.vue.stub");

    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("ModelSnake", snake);
    vars.insert("Plural", plural);
    vars.insert("PkName", resolve_vue_pk_name(model));
    vars.insert("TitlePlural", title_plural);
    vars.insert("TableHeaders", th_cells.join("\n"));
    vars.insert("TableRowCells", td_cells.join("\n"));
    vars.insert("ColCount", col_count);

    StubManager::render(&stub, &vars)
}

pub fn generate_vue_show(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let mut rows = Vec::new();
    for f in &model.fields {
        if f.name == "deleted_at"
            || is_model_scope_field(model, f)
            || is_sensitive_secret_field(&f.name)
        {
            continue;
        }
        let label = to_title(&f.name);
        let cell = match &f.field_type {
            ResolvedType::Boolean => {
                format!(
                    r#"<span :class="item.{f_name} ? 'border-emerald-400/25 bg-emerald-500/15 text-emerald-300' : 'border-white/10 bg-white/[0.05] text-zinc-400'" class="inline-flex rounded-full border px-2.5 py-0.5 text-xs font-medium">{{{{ item.{f_name} ? 'Yes' : 'No' }}}}</span>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Enum { .. } => {
                format!(
                    r#"<span class="inline-flex rounded-full border border-amber-400/25 bg-amber-500/10 px-2.5 py-0.5 text-xs font-medium text-amber-200">{{{{ item.{f_name} }}}}</span>"#,
                    f_name = f.name
                )
            }
            _ => format!(
                r#"<span class="text-zinc-100">{{{{ item.{f_name} }}}}</span>"#,
                f_name = f.name
            ),
        };

        rows.push(format!(
            r#"          <div class="px-5 py-3.5 sm:grid sm:grid-cols-3 sm:gap-4 sm:px-6">
            <dt class="text-xs font-medium uppercase tracking-wider text-zinc-400">{label}</dt>
            <dd class="mt-1 text-sm sm:col-span-2 sm:mt-0">{cell}</dd>
          </div>"#
        ));
    }

    let stub = manager.load_stub("vue/Show.vue.stub");
    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("ModelSnake", snake);
    vars.insert("Plural", plural);
    vars.insert("PkName", resolve_vue_pk_name(model));
    vars.insert("DetailRows", rows.join("\n"));

    StubManager::render(&stub, &vars)
}

pub fn generate_vue_form(model: &Model, enums: &[Enum], manager: &StubManager) -> String {
    let name = &model.name;
    let snake = to_snake(name);
    let plural = to_snake_plural(name);

    let form_fields: Vec<&Field> = model
        .fields
        .iter()
        .filter(|f| is_editable_field_for_model(model, f))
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
                    .map_or_else(|| "''".to_string(), |v| format!("'{v}'"));
                first_variant
            }
            _ => "''".to_string(),
        };

        form_init_fields.push(format!(
            r"  {f_name}: props.item?.{f_name} ?? {default_val},",
            f_name = f.name
        ));

        let label = to_title(&f.name);
        let input_html = match &f.field_type {
            ResolvedType::Boolean => {
                format!(
                    r#"        <div class="flex items-center gap-2.5">
          <input
            id="{f_name}"
            v-model="form.{f_name}"
            type="checkbox"
            class="h-4 w-4 rounded border-white/20 bg-black/50 accent-amber-400"
          />
          <label for="{f_name}" class="text-sm font-medium text-zinc-300">{label}</label>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Text => {
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <textarea
            id="{f_name}"
            v-model="form.{f_name}"
            rows="3"
            class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-xs text-rose-400">{{{{ form.errors.{f_name} }}}}</p>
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
          <label for="{f_name}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <select
            id="{f_name}"
            v-model="form.{f_name}"
            class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/55 px-3.5 py-2.5 text-sm text-zinc-100 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          >
{options}
          </select>
          <p v-if="form.errors.{f_name}" class="mt-1 text-xs text-rose-400">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Id => {
                let step = if matches!(
                    f.field_type,
                    ResolvedType::Decimal(_) | ResolvedType::Double
                ) {
                    "step=\"0.01\""
                } else {
                    ""
                };
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <input
            id="{f_name}"
            v-model.number="form.{f_name}"
            type="number"
            {step}
            class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-xs text-rose-400">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            ResolvedType::DateTime => {
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <input
            id="{f_name}"
            v-model="form.{f_name}"
            type="datetime-local"
            class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-xs text-rose-400">{{{{ form.errors.{f_name} }}}}</p>
        </div>"#,
                    f_name = f.name
                )
            }
            _ => {
                format!(
                    r#"        <div>
          <label for="{f_name}" class="block text-xs font-medium tracking-wide text-zinc-300">{label}</label>
          <input
            id="{f_name}"
            v-model="form.{f_name}"
            type="text"
            class="mt-1.5 block w-full rounded-xl border border-white/[0.12] bg-black/45 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-500 focus:border-amber-400/60 focus:outline-none focus:ring-2 focus:ring-amber-400/20"
          />
          <p v-if="form.errors.{f_name}" class="mt-1 text-xs text-rose-400">{{{{ form.errors.{f_name} }}}}</p>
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
    vars.insert("PkName", resolve_vue_pk_name(model));
    vars.insert("FormInits", form_init_fields.join("\n"));
    vars.insert("FormInputs", input_elements.join("\n"));

    StubManager::render(&stub, &vars)
}
